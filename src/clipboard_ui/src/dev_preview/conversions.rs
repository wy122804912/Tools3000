//! Offline clipboard conversions. Never execute a command, open a URL or read @files.
use super::{build_json_preview, DetectedFormat, StructuredPreview, UrlParamEntry};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, SecondsFormat, TimeZone, Utc};
use serde_json::{json, Value};

pub(super) fn convert(text: &str) -> Option<StructuredPreview> {
    if text
        .get(..4)
        .is_some_and(|s| s.eq_ignore_ascii_case("curl"))
    {
        return curl(text);
    }
    if let Some(time) = parse_time(text) {
        let local = time
            .with_timezone(&Local)
            .to_rfc3339_opts(SecondsFormat::AutoSi, true);
        let utc = time.to_rfc3339_opts(SecondsFormat::AutoSi, true);
        let seconds = time.timestamp().to_string();
        let millis = time.timestamp_millis().to_string();
        let date = time.with_timezone(&Local);
        let url_params = [
            ("Local", local),
            ("UTC", utc),
            ("Unix s", seconds),
            ("Unix ms", millis),
            ("Local", date.format("%Y-%m-%d %H:%M:%S").to_string()),
            ("Local", date.format("%Y-%m-%d %H-%M-%S").to_string()),
            ("Local", date.format("%Y/%m/%d %H:%M:%S").to_string()),
            ("Local", date.format("%Y-%m-%d %H:%M:%S%.3f").to_string()),
            ("Local", date.format("%Y年%m月%d日 %H时%M分%S秒").to_string()),
            ("Local", date.format("%Y%m%d%H%M%S").to_string()),
        ]
        .into_iter()
        .map(|(key, value)| UrlParamEntry {
            key: key.into(),
            value,
        })
        .collect::<Vec<_>>();
        let formatted_text = url_params.iter().map(|p| format!("{:<8}{}",p.key,p.value)).collect::<Vec<_>>().join("\n");
        return Some(StructuredPreview {
            format: DetectedFormat::UnixTime,
            formatted_text,
            minified_json: None,
            json_paths: Vec::new(),
            url_params,
        });
    }
    jwt(text)
}

fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    if text.len() > 48 {
        return None;
    }
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.bytes().all(|b| b.is_ascii_digit()) {
        return match digits.len() {
            10 => DateTime::from_timestamp(text.parse().ok()?, 0),
            14 => Local.from_local_datetime(&NaiveDateTime::parse_from_str(text, "%Y%m%d%H%M%S").ok()?).single().map(|dt| dt.to_utc()),
            13 => DateTime::from_timestamp_millis(text.parse().ok()?),
            _ if text == "0" => DateTime::from_timestamp(0, 0),
            _ => None,
        };
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(text) {
        return Some(dt.to_utc());
    }
    let text = text.replace('/', "-").replace('T', " ");
    let local = NaiveDateTime::parse_from_str(&text, "%Y-%m-%d %H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(&text, "%Y-%m-%d %H-%M-%S"))
        .or_else(|_| NaiveDateTime::parse_from_str(&text, "%Y年%m月%d日 %H时%M分%S秒"))
        .or_else(|_| NaiveDateTime::parse_from_str(&text, "%Y-%m-%d %H:%M"))
        .or_else(|_| {
            NaiveDate::parse_from_str(&text, "%Y-%m-%d")
                .map(|date| date.and_time(chrono::NaiveTime::MIN))
        })
        .ok()?;
    Local
        .from_local_datetime(&local)
        .single()
        .map(|dt| dt.to_utc())
}

fn jwt(text: &str) -> Option<StructuredPreview> {
    let text = text
        .strip_prefix("Authorization:")
        .unwrap_or(text)
        .trim_start();
    let token = if text
        .get(..7)
        .is_some_and(|s| s.eq_ignore_ascii_case("bearer "))
    {
        text[7..].trim_start()
    } else {
        text
    };
    let mut parts = token.split('.');
    let header = parts.next()?;
    let payload = parts.next()?;
    let signature = parts.next()?;
    if parts.next().is_some()
        || !signature
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let decode = |part: &str| -> Option<Value> {
        let bytes = URL_SAFE_NO_PAD.decode(part.trim_end_matches('=')).ok()?;
        serde_json::from_slice(&bytes).ok()
    };
    let header = decode(header)?;
    header.get("alg")?.as_str()?;
    let payload = decode(payload)?;
    payload.as_object()?;
    let mut result = json!({"header": header, "payload": payload, "signatureVerified": false});
    for key in ["iat", "nbf", "exp"] {
        if let Some(time) = result["payload"][key]
            .as_i64()
            .and_then(|s| DateTime::from_timestamp(s, 0))
        {
            result["UTC"][key] = json!(time.to_rfc3339_opts(SecondsFormat::Secs, true));
        }
    }
    Some(build_json_preview(DetectedFormat::Jwt, &result))
}

fn curl(text: &str) -> Option<StructuredPreview> {
    let input = text.replace("\r\n", "\n");
    let mut args = shlex::Shlex::new(&input);
    let command = args.next()?.to_ascii_lowercase();
    if !matches!(command.as_str(), "curl" | "curl.exe") {
        return None;
    }
    let mut url = None;
    let mut method = None;
    let mut headers = Vec::new();
    let mut body = Vec::new();
    let mut options = Vec::new();
    while let Some(arg) = args.next() {
        let (name, attached) = if arg.starts_with("--") {
            arg.split_once('=')
                .map_or((arg.as_str(), None), |(k, v)| (k, Some(v)))
        } else if arg.len() > 2
            && matches!(arg.get(..2), Some("-H" | "-X" | "-d" | "-b" | "-A" | "-e"))
        {
            (&arg[..2], Some(&arg[2..]))
        } else {
            (arg.as_str(), None)
        };
        let mut value = || attached.map(str::to_owned).or_else(|| args.next());
        match name {
            // A Bash backslash-newline between arguments can yield an empty shlex word.
            // Empty values explicitly attached to options are consumed separately.
            "" => continue,
            "-X" | "--request" => method = Some(value()?),
            "-H" | "--header" => headers.push(value()?),
            "-b" | "--cookie" => headers.push(format!("Cookie: {}", value()?)),
            "-A" | "--user-agent" => headers.push(format!("User-Agent: {}", value()?)),
            "-e" | "--referer" => headers.push(format!("Referer: {}", value()?)),
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" | "--json"
            | "--data-urlencode" => body.push(value()?),
            "-I" | "--head" => method = Some("HEAD".into()),
            "-G" | "--get" => method = Some("GET".into()),
            "--url" if url.is_none() => url = Some(value()?),
            _ if arg.starts_with('-') => options.push(arg),
            _ if url.is_none() => url = Some(arg),
            _ => return None,
        }
    }
    let url = url?;
    if args.had_error || !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    let method = method.unwrap_or_else(|| if body.is_empty() { "GET" } else { "POST" }.into());
    let mut result = json!({"url":url,"method":method,"headers":headers,"options":options});
    if !body.is_empty() {
        let raw = body.join("&");
        result["body"] = serde_json::from_str(&raw).unwrap_or(Value::String(raw));
    }
    Some(build_json_preview(DetectedFormat::Curl, &result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev_preview::analyze;

    #[test]
    fn offline_curl() {
        let preview = analyze(
            "curl 'https://example.org?a=1' \\\r\n -H 'X-Flag: yes' --data-raw '{\"ok\":true}'",
        )
        .unwrap();
        assert_eq!(preview.format, DetectedFormat::Curl);
        let data: Value = serde_json::from_str(&preview.formatted_text).unwrap();
        assert_eq!(data["method"], "POST");
        assert_eq!(data["body"]["ok"], true);
        assert_eq!(data["headers"][0], "X-Flag: yes");
        assert!(curl("curl https://example.org '").is_none());
        assert!(curl("curl file:///test").is_none());
    }

    #[test]
    fn jwt_is_never_trusted() {
        let token = format!(
            "Bearer {}.{}.abc",
            URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256"}"#),
            URL_SAFE_NO_PAD.encode(br#"{"exp":1700000000}"#)
        );
        let preview = analyze(&token).unwrap();
        let data: Value = serde_json::from_str(&preview.formatted_text).unwrap();
        assert_eq!(data["signatureVerified"], false);
        assert_eq!(data["UTC"]["exp"], "2023-11-14T22:13:20Z");
        assert!(jwt("bad.bad.bad").is_none());
    }

    #[test]
    fn time_both_ways() {
        for text in ["1700000000", "1700000000000", "2023-11-15T06:13:20+08:00"] {
            let p = analyze(text).unwrap();
            assert_eq!(p.url_params[1].value, "2023-11-14T22:13:20Z");
            assert_eq!(p.url_params[3].value, "1700000000000");
        }
        assert_eq!(
            parse_time("2023-11-14T22:13:20.123Z"),
            parse_time("1700000000123")
        );
        let date = analyze("2026-12-24 12-34-56").unwrap();
        for field in &date.url_params[4..] {
            assert_eq!(parse_time(&field.value), parse_time("2026年12月24日 12时34分56秒"));
        }
        assert!(parse_time("2026-02-29").is_none());
        assert!(parse_time("2024/02/29 12:00:00").is_some());
    }
}

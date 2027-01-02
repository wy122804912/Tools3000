//! Heuristic clipboard detector shown as a non-intrusive banner when opening the toolbox.
use super::{cron, Tool};

pub const MAX_DETECT_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedClipboard {
    pub tool: Tool,
    pub label_key: &'static str,
    pub text: String,
}

pub fn detect(raw: &str) -> Option<DetectedClipboard> {
    if raw.is_empty() || raw.len() > MAX_DETECT_BYTES {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.as_bytes().get(..4).is_some_and(|b| b.eq_ignore_ascii_case(b"curl"))
        && trimmed.as_bytes().get(4).is_some_and(|b| b.is_ascii_whitespace())
    {
        return Some(DetectedClipboard {
            tool: Tool::Curl,
            label_key: "devToolboxCurl.name",
            text: trimmed.to_string(),
        });
    }
    if (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        if serde_json::from_str::<serde_json::Value>(trimmed).is_ok() {
            return Some(DetectedClipboard {
                tool: Tool::Json,
                label_key: "devToolboxWindow.json",
                text: trimmed.to_string(),
            });
        }
    }
    if is_jwt_or_bearer(trimmed) {
        return Some(DetectedClipboard {
            tool: Tool::Token,
            label_key: "devToolboxSecurity.tokenParser",
            text: trimmed.to_string(),
        });
    }
    if (trimmed.len() == 10 || trimmed.len() == 13) && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Some(DetectedClipboard {
            tool: Tool::Time,
            label_key: "devToolboxWindow.unix",
            text: trimmed.to_string(),
        });
    }
    if cron::looks_like_cron(trimmed) {
        return Some(DetectedClipboard {
            tool: Tool::Cron,
            label_key: "devToolboxBackend.cron",
            text: trimmed.to_string(),
        });
    }
    None
}

fn is_jwt_or_bearer(t: &str) -> bool {
    if t.len() >= 10 && t.as_bytes().get(..7).is_some_and(|b| b.eq_ignore_ascii_case(b"bearer ")) {
        return true;
    }
    if t.starts_with("eyJ") && !t.contains(char::is_whitespace) {
        let mut dots = t.split('.');
        return dots.next().is_some_and(|a| a.len() >= 8)
            && dots.next().is_some_and(|b| b.len() >= 8)
            && dots.next().is_some_and(|c| c.len() >= 8)
            && dots.next().is_none();
    }
    false
}

pub fn parse_tool_name(name: &str) -> Option<Tool> {
    match name.trim().to_ascii_lowercase().as_str() {
        "json" => Some(Tool::Json),
        "table" => Some(Tool::Table),
        "diff" => Some(Tool::Diff),
        "curl" => Some(Tool::Curl),
        "cron" => Some(Tool::Cron),
        "regex" => Some(Tool::Regex),
        "backend_convert" | "backendconvert" => Some(Tool::BackendConvert),
        "calculator" => Some(Tool::Calculator),
        "statistics" => Some(Tool::Statistics),
        "delimiter" => Some(Tool::Delimiter),
        "sets" => Some(Tool::Sets),
        "text" => Some(Tool::Text),
        "time" => Some(Tool::Time),
        "image" => Some(Tool::Image),
        "qr" => Some(Tool::Qr),
        "token" => Some(Tool::Token),
        "password" => Some(Tool::Password),
        "hosts" => Some(Tool::Hosts),
        "env" => Some(Tool::Env),
        _ => None,
    }
}

pub fn detect_tool_for_open(raw: &str, explicit_tool: &str) -> Tool {
    if !explicit_tool.trim().is_empty() && !explicit_tool.eq_ignore_ascii_case("auto") {
        if let Some(tool) = parse_tool_name(explicit_tool) {
            return tool;
        }
    }
    if let Some(det) = detect(raw) {
        return det.tool;
    }
    let trimmed = raw.trim();
    if trimmed.len() <= MAX_DETECT_BYTES && trimmed.contains("\\\"") {
        if let Ok(serde_json::Value::String(inner)) = serde_json::from_str::<serde_json::Value>(trimmed) {
            let inner_t = inner.trim();
            if ((inner_t.starts_with('{') && inner_t.ends_with('}'))
                || (inner_t.starts_with('[') && inner_t.ends_with(']')))
                && serde_json::from_str::<serde_json::Value>(inner_t).is_ok()
            {
                return Tool::Json;
            }
        }
    }
    Tool::Text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_curl_json_token_timestamp_and_cron() {
        assert_eq!(detect("curl https://example.com").unwrap().tool, Tool::Curl);
        assert_eq!(detect(r#"{"a":1}"#).unwrap().tool, Tool::Json);
        assert_eq!(detect("1734931200").unwrap().tool, Tool::Time);
        assert_eq!(detect("1734931200000").unwrap().tool, Tool::Time);
        assert_eq!(detect("*/5 * * * *").unwrap().tool, Tool::Cron);
        assert_eq!(
            detect("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTYifQ.abcdef123456").unwrap().tool,
            Tool::Token
        );
        assert!(detect("normal plain text").is_none());
    }

    #[test]
    fn detect_tool_for_open_supports_explicit_escaped_json_and_fallback() {
        assert_eq!(detect_tool_for_open("anything", "regex"), Tool::Regex);
        assert_eq!(detect_tool_for_open("curl -X POST https://a.test", "auto"), Tool::Curl);
        assert_eq!(
            detect_tool_for_open(r#""{\"ok\":true,\"n\":1}""#, "auto"),
            Tool::Json
        );
        assert_eq!(detect_tool_for_open("hello world", "auto"), Tool::Text);
    }

    #[test]
    fn handles_multibyte_utf8_text_without_panicking() {
        assert!(detect("现在工具箱打不开了").is_none());
        assert!(detect("中文测试内容").is_none());
        assert!(detect("こんにちは世界").is_none());
    }
}

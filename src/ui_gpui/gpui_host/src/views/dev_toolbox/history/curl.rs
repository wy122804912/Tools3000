//! Portable cURL snapshots. Only the first line is encoded as JSON. Keeping
//! the original command and response verbatim avoids double-escaping JSON,
//! preserves line breaks for search and lets us charge their actual byte size.
use super::{engine::HttpResponse, Deserialize, Serialize, INVALID_BODY, MAX_INPUT_BYTES};

pub(super) const MAX_STORED: usize = 2 * MAX_INPUT_BYTES + 64 * 1024;

#[derive(Serialize, Deserialize)]
struct Metadata<'a> {
    command_bytes: usize,
    method: &'a str,
    host: &'a str,
    status: u16,
    elapsed_ms: u64,
}

pub(super) fn summary(http: &HttpResponse) -> String {
    // Never derive the index summary from the original URL, body or headers.
    let method = match http.method.as_str() {
        name @ ("GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS") => name,
        _ => "HTTP",
    };
    let host = if http
        .host
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '[' | ']' | ':'))
    {
        http.host.chars().take(72).collect::<String>()
    } else {
        String::new()
    };
    format!("{method} {host} · HTTP {}", http.status)
}

pub(super) fn encode(command: &str, http: &HttpResponse) -> Result<Vec<u8>, String> {
    if command.len() > MAX_INPUT_BYTES || http.body.len() > MAX_INPUT_BYTES {
        return Err("Entry exceeds history size limit".into());
    }
    let header = Metadata {
        command_bytes: command.len(),
        method: &http.method,
        host: &http.host,
        status: http.status,
        elapsed_ms: http.elapsed_ms,
    };
    let mut bytes = serde_json::to_vec(&header).map_err(|_| INVALID_BODY)?;
    bytes.reserve(2 + command.len() + http.body.len());
    bytes.push(b'\n');
    bytes.extend_from_slice(command.as_bytes());
    bytes.push(b'\n');
    bytes.extend_from_slice(http.body.as_bytes());
    Ok(bytes)
}

pub(super) fn decode(bytes: &[u8]) -> Result<(String, HttpResponse), String> {
    let text = std::str::from_utf8(bytes).map_err(|_| INVALID_BODY)?;
    let (header, text) = text.split_once('\n').ok_or(INVALID_BODY)?;
    let meta: Metadata<'_> = serde_json::from_str(header).map_err(|_| INVALID_BODY)?;
    let (command, body) = text
        .split_at_checked(meta.command_bytes)
        .ok_or(INVALID_BODY)?;
    let body = body.strip_prefix('\n').ok_or(INVALID_BODY)?;
    if command.len() > MAX_INPUT_BYTES || body.len() > MAX_INPUT_BYTES {
        return Err(INVALID_BODY.into());
    }
    Ok((
        command.to_owned(),
        HttpResponse {
            method: meta.method.into(),
            host: meta.host.into(),
            status: meta.status,
            elapsed_ms: meta.elapsed_ms,
            body: body.to_owned(),
        },
    ))
}

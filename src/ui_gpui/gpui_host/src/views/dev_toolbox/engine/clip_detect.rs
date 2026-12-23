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
    fn handles_multibyte_utf8_text_without_panicking() {
        assert!(detect("现在工具箱打不开了").is_none());
        assert!(detect("中文测试内容").is_none());
        assert!(detect("こんにちは世界").is_none());
    }
}

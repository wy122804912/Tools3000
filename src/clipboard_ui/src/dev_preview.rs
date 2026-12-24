// ─────────────────────────────────────────────────────────────────────────────
// dev_preview.rs — 剪贴板预览面板结构化格式嗅探、美化、压缩、转义与 JSONPath 提取
//                  本地离线解析，仅在选中单条详情时按需调用。
// ─────────────────────────────────────────────────────────────────────────────

mod conversions;

use serde_json::Value;

pub const MAX_PREVIEW_PARSE_BYTES: usize = 512 * 1024;
pub const MAX_JSON_PATHS: usize = 200;
pub const MAX_URL_PARAMS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedFormat {
    Json,
    EscapedJson,
    Sql,
    Xml,
    UrlQuery,
    Jwt,
    Curl,
    UnixTime,
}

impl DetectedFormat {
    pub fn badge_label(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::EscapedJson => "JSON*",
            Self::Sql => "SQL",
            Self::Xml => "XML",
            Self::UrlQuery => "URL",
            Self::Curl => "cURL → JSON",
            Self::Jwt => "JWT",
            Self::UnixTime => "Unix ⇄ ISO 8601",
        }
    }

    pub fn is_json(self) -> bool {
        matches!(self, Self::Json | Self::EscapedJson | Self::Curl | Self::Jwt)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonPathEntry {
    pub path: String,
    pub value_preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlParamEntry {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredPreview {
    pub format: DetectedFormat,
    pub formatted_text: String,
    pub minified_json: Option<String>,
    pub json_paths: Vec<JsonPathEntry>,
    pub url_params: Vec<UrlParamEntry>,
}

pub fn analyze(input: &str) -> Option<StructuredPreview> {
    if input.is_empty() || input.len() > MAX_PREVIEW_PARSE_BYTES {
        return None;
    }
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. 标准 JSON
    if (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
            return Some(build_json_preview(DetectedFormat::Json, &value));
        }
    }

    if let Some(preview) = conversions::convert(trimmed) {
        return Some(preview);
    }

    // 2. 转义 JSON（外层为 JSON 字符串包裹的 JSON，或裸露 \"key\": 片段）
    if trimmed.contains("\\\"") {
        if let Some(value) = try_parse_escaped_json(trimmed) {
            return Some(build_json_preview(DetectedFormat::EscapedJson, &value));
        }
    }

    // 3. MyBatis 日志 SQL 还原或普通 SQL
    if let Some(sql) = try_format_mybatis_sql(trimmed) {
        return Some(StructuredPreview {
            format: DetectedFormat::Sql,
            formatted_text: sql,
            minified_json: None,
            json_paths: Vec::new(),
            url_params: Vec::new(),
        });
    }
    if looks_like_sql(trimmed) {
        return Some(StructuredPreview {
            format: DetectedFormat::Sql,
            formatted_text: format_sql(trimmed),
            minified_json: None,
            json_paths: Vec::new(),
            url_params: Vec::new(),
        });
    }

    // 4. XML / HTML 片段
    if looks_like_xml(trimmed) {
        let formatted = format_xml(trimmed);
        return Some(StructuredPreview {
            format: DetectedFormat::Xml,
            formatted_text: formatted,
            minified_json: None,
            json_paths: Vec::new(),
            url_params: Vec::new(),
        });
    }

    // 5. URL Query 参数
    if let Some(params) = try_parse_url_query(trimmed) {
        if !params.is_empty() {
            let formatted = params
                .iter()
                .map(|p| format!("{} = {}", p.key, p.value))
                .collect::<Vec<_>>()
                .join("\n");
            return Some(StructuredPreview {
                format: DetectedFormat::UrlQuery,
                formatted_text: formatted,
                minified_json: None,
                json_paths: Vec::new(),
                url_params: params,
            });
        }
    }

    if ["http://", "https://", "www.", "ftp://", "http%3a", "https%3a", "ftp%3a"].iter().any(|scheme| {
        trimmed.get(..scheme.len()).is_some_and(|s| s.eq_ignore_ascii_case(scheme))
    }) || (trimmed.contains('%') && url_transform(trimmed, true).is_some()) {
        return Some(StructuredPreview {
            format: DetectedFormat::UrlQuery,
            formatted_text: url_transform(trimmed, true).unwrap_or_else(|| trimmed.to_string()),
            minified_json: None,
            json_paths: vec![],
            url_params: vec![],
        });
    }
    None
}

/// Percent encoding for entire links. A literal '+' stays a plus (not form input).
pub fn url_transform(text: &str, decode: bool) -> Option<String> {
    if !decode {
        use std::fmt::Write;
        let mut out = String::with_capacity(text.len());
        for b in text.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-'|b'_'|b'.'|b'~') {
                out.push(b as char);
            } else {
                write!(out, "%{b:02X}").unwrap();
            }
        }
        return Some(out);
    }
    let mut raw = text.bytes();
    let mut out = Vec::with_capacity(text.len());
    while let Some(b) = raw.next() {
        let byte = if b == b'%' {
            hex_val(raw.next()?)? * 16 + hex_val(raw.next()?)?
        } else { b };
        if byte == 0 { return None; }
        out.push(byte);
    }
    String::from_utf8(out).ok()
}

pub fn escape_text(input: &str) -> String {
    serde_json::to_string(input).unwrap_or_else(|_| input.to_string())
}

pub fn unescape_text(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        if let Ok(unwrapped) = serde_json::from_str::<String>(trimmed) {
            return unwrapped;
        }
    }
    let wrapped = format!("\"{}\"", input.replace('\r', "\\r").replace('\n', "\\n"));
    if let Ok(unwrapped) = serde_json::from_str::<String>(&wrapped) {
        return unwrapped;
    }
    input
        .replace("\\\"", "\"")
        .replace("\\n", "\n")
        .replace("\\r", "\r")
        .replace("\\t", "\t")
        .replace("\\\\", "\\")
}

pub fn minify_json_text(input: &str) -> Option<String> {
    if input.len() > MAX_PREVIEW_PARSE_BYTES {
        return None;
    }
    let trimmed = input.trim();
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        return serde_json::to_string(&val).ok();
    }
    if let Some(val) = try_parse_escaped_json(trimmed) {
        return serde_json::to_string(&val).ok();
    }
    None
}

fn build_json_preview(format: DetectedFormat, value: &Value) -> StructuredPreview {
    let formatted_text = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
    let minified_json = serde_json::to_string(value).ok();
    let mut json_paths = Vec::new();
    collect_json_paths(value, "$", &mut json_paths);
    StructuredPreview {
        format,
        formatted_text,
        minified_json,
        json_paths,
        url_params: Vec::new(),
    }
}

fn try_parse_escaped_json(trimmed: &str) -> Option<Value> {
    if trimmed.starts_with('"') && trimmed.ends_with('"') {
        if let Ok(inner) = serde_json::from_str::<String>(trimmed) {
            let inner_t = inner.trim();
            if (inner_t.starts_with('{') && inner_t.ends_with('}'))
                || (inner_t.starts_with('[') && inner_t.ends_with(']'))
            {
                if let Ok(val) = serde_json::from_str::<Value>(inner_t) {
                    return Some(val);
                }
            }
        }
    }
    let unescaped = unescape_text(trimmed);
    let u = unescaped.trim();
    if (u.starts_with('{') && u.ends_with('}')) || (u.starts_with('[') && u.ends_with(']')) {
        return serde_json::from_str::<Value>(u).ok();
    }
    None
}

fn is_simple_ident(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_' || first == '$') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn collect_json_paths(value: &Value, current: &str, out: &mut Vec<JsonPathEntry>) {
    if out.len() >= MAX_JSON_PATHS {
        return;
    }
    match value {
        Value::Object(map) => {
            if current != "$" && out.len() < MAX_JSON_PATHS {
                out.push(JsonPathEntry {
                    path: current.to_string(),
                    value_preview: format!("{{{} keys}}", map.len()),
                });
            }
            for (k, v) in map {
                if out.len() >= MAX_JSON_PATHS {
                    break;
                }
                let child = if is_simple_ident(k) {
                    format!("{current}.{k}")
                } else {
                    let escaped = k.replace('\\', "\\\\").replace('\'', "\\'");
                    format!("{current}['{escaped}']")
                };
                collect_json_paths(v, &child, out);
            }
        }
        Value::Array(arr) => {
            if out.len() < MAX_JSON_PATHS {
                out.push(JsonPathEntry {
                    path: current.to_string(),
                    value_preview: format!("[{} items]", arr.len()),
                });
            }
            for (i, item) in arr.iter().enumerate() {
                if out.len() >= MAX_JSON_PATHS {
                    break;
                }
                let child = format!("{current}[{i}]");
                collect_json_paths(item, &child, out);
            }
        }
        scalar => {
            let preview = match scalar {
                Value::String(s) => truncate_chars(&format!("\"{s}\""), 48),
                other => truncate_chars(&other.to_string(), 48),
            };
            out.push(JsonPathEntry {
                path: current.to_string(),
                value_preview: preview,
            });
        }
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}...")
    } else {
        prefix
    }
}

fn looks_like_sql(trimmed: &str) -> bool {
    let upper = trimmed.to_ascii_uppercase();
    let prefixes = [
        "SELECT ", "SELECT\n", "SELECT\t",
        "INSERT ", "INSERT\n",
        "UPDATE ", "UPDATE\n",
        "DELETE ", "DELETE\n",
        "WITH ", "CREATE ", "ALTER ", "DROP ",
    ];
    if !prefixes.iter().any(|p| upper.starts_with(p)) {
        return false;
    }
    upper.contains(" FROM ")
        || upper.contains(" INTO ")
        || upper.contains(" SET ")
        || upper.contains(" TABLE ")
        || upper.contains(" VALUES")
        || upper.contains("\nFROM ")
}

fn try_format_mybatis_sql(trimmed: &str) -> Option<String> {
    let prep_idx = trimmed.find("Preparing:")?;
    let param_idx = trimmed.find("Parameters:")?;
    if param_idx <= prep_idx {
        return None;
    }
    let prep_slice = &trimmed[prep_idx + "Preparing:".len()..param_idx];
    let sql_template = prep_slice
        .lines()
        .next()
        .unwrap_or(prep_slice)
        .trim();
    if sql_template.is_empty() {
        return None;
    }
    let param_line = trimmed[param_idx + "Parameters:".len()..]
        .lines()
        .next()
        .unwrap_or("")
        .trim();
    let params = parse_mybatis_params(param_line);
    let mut filled = String::with_capacity(sql_template.len() + param_line.len());
    let mut pi = 0usize;
    let mut in_single = false;
    for ch in sql_template.chars() {
        if ch == '\'' {
            in_single = !in_single;
            filled.push(ch);
        } else if ch == '?' && !in_single && pi < params.len() {
            filled.push_str(&params[pi]);
            pi += 1;
        } else {
            filled.push(ch);
        }
    }
    Some(format_sql(&filled))
}

fn parse_mybatis_params(raw: &str) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for part in raw.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if p.eq_ignore_ascii_case("null") {
            out.push("NULL".to_string());
            continue;
        }
        if let (Some(lp), Some(rp)) = (p.rfind('('), p.rfind(')')) {
            if rp > lp && rp == p.len() - 1 {
                let val = p[..lp].trim();
                let ty = p[lp + 1..rp].trim().to_ascii_lowercase();
                let numeric_or_bool = matches!(
                    ty.as_str(),
                    "integer"
                        | "int"
                        | "long"
                        | "short"
                        | "byte"
                        | "double"
                        | "float"
                        | "bigdecimal"
                        | "biginteger"
                        | "boolean"
                        | "bool"
                );
                if numeric_or_bool {
                    out.push(val.to_string());
                } else {
                    out.push(format!("'{}'", val.replace('\'', "''")));
                }
                continue;
            }
        }
        out.push(format!("'{}'", p.replace('\'', "''")));
    }
    out
}

pub fn format_sql(sql: &str) -> String {
    let major_keywords = [
        "LEFT OUTER JOIN",
        "RIGHT OUTER JOIN",
        "FULL OUTER JOIN",
        "LEFT JOIN",
        "RIGHT JOIN",
        "INNER JOIN",
        "CROSS JOIN",
        "ORDER BY",
        "GROUP BY",
        "UNION ALL",
        "UNION",
        "SELECT",
        "FROM",
        "WHERE",
        "HAVING",
        "LIMIT",
        "OFFSET",
        "VALUES",
        "SET",
        "AND",
        "OR",
    ];
    let bytes = sql.as_bytes();
    let mut out = String::with_capacity(sql.len() + 64);
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut paren_depth = 0usize;

    while i < bytes.len() {
        let ch = sql[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();

        if ch == '\'' && !in_double {
            in_single = !in_single;
            out.push(ch);
            i += ch_len;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            out.push(ch);
            i += ch_len;
            continue;
        }
        if !in_single && !in_double {
            if ch == '(' {
                paren_depth += 1;
                out.push(ch);
                i += ch_len;
                continue;
            }
            if ch == ')' {
                paren_depth = paren_depth.saturating_sub(1);
                out.push(ch);
                i += ch_len;
                continue;
            }
            if ch.is_ascii_whitespace() {
                if !out.is_empty() && !out.ends_with([' ', '\n']) {
                    out.push(' ');
                }
                i += ch_len;
                continue;
            }
            if paren_depth == 0 {
                let prev_boundary = i == 0
                    || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_';
                if prev_boundary {
                    let rest = &sql[i..];
                    let mut matched: Option<&str> = None;
                    for kw in major_keywords {
                        if rest.len() >= kw.len()
                            && rest.is_char_boundary(kw.len())
                            && rest[..kw.len()].eq_ignore_ascii_case(kw)
                        {
                            let after = rest.as_bytes().get(kw.len()).copied();
                            let next_boundary = after
                                .map(|b| !b.is_ascii_alphanumeric() && b != b'_')
                                .unwrap_or(true);
                            if next_boundary {
                                matched = Some(kw);
                                break;
                            }
                        }
                    }
                    if let Some(kw) = matched {
                        let trimmed_end = out.trim_end_matches(' ').len();
                        out.truncate(trimmed_end);
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                        if matches!(kw, "AND" | "OR") {
                            out.push_str("  ");
                        }
                        out.push_str(kw);
                        i += kw.len();
                        continue;
                    }
                }
            }
        }
        out.push(ch);
        i += ch_len;
    }
    out.trim().to_string()
}

fn looks_like_xml(trimmed: &str) -> bool {
    if !trimmed.starts_with('<') || !trimmed.ends_with('>') {
        return false;
    }
    let has_tag = trimmed.contains("</") || trimmed.contains("/>");
    let not_comparison = !trimmed.starts_with("<<") && !trimmed.starts_with("< ");
    has_tag && not_comparison
}

pub fn format_xml(xml: &str) -> String {
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_tag = false;
    for ch in xml.chars() {
        if ch == '<' {
            if !cur.trim().is_empty() {
                tokens.push(cur.trim().to_string());
            }
            cur.clear();
            in_tag = true;
            cur.push(ch);
        } else if ch == '>' && in_tag {
            cur.push(ch);
            tokens.push(cur.clone());
            cur.clear();
            in_tag = false;
        } else {
            cur.push(ch);
        }
    }
    if !cur.trim().is_empty() {
        tokens.push(cur.trim().to_string());
    }

    let mut out = String::with_capacity(xml.len() + 64);
    let mut indent = 0usize;
    let mut i = 0usize;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok.starts_with("</") {
            indent = indent.saturating_sub(1);
            push_indent(&mut out, indent);
            out.push_str(tok);
            out.push('\n');
        } else if tok.starts_with("<?") || tok.starts_with("<!") || tok.ends_with("/>") {
            push_indent(&mut out, indent);
            out.push_str(tok);
            out.push('\n');
        } else if tok.starts_with('<') {
            // 简单单行合并：<tag>text</tag>
            if i + 2 < tokens.len()
                && !tokens[i + 1].starts_with('<')
                && tokens[i + 2].starts_with("</")
            {
                push_indent(&mut out, indent);
                out.push_str(tok);
                out.push_str(&tokens[i + 1]);
                out.push_str(&tokens[i + 2]);
                out.push('\n');
                i += 3;
                continue;
            }
            push_indent(&mut out, indent);
            out.push_str(tok);
            out.push('\n');
            indent += 1;
        } else {
            push_indent(&mut out, indent);
            out.push_str(tok);
            out.push('\n');
        }
        i += 1;
    }
    out.trim_end().to_string()
}

fn push_indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn try_parse_url_query(trimmed: &str) -> Option<Vec<UrlParamEntry>> {
    if trimmed.contains('\n') || trimmed.contains('\r') || trimmed.contains(' ') {
        return None;
    }
    let query = if let Some(qpos) = trimmed.find('?') {
        let rest = &trimmed[qpos + 1..];
        rest.split('#').next().unwrap_or(rest)
    } else if trimmed.contains('=') && (trimmed.contains('&') || trimmed.contains('%')) {
        trimmed.split('#').next().unwrap_or(trimmed)
    } else {
        return None;
    };
    if query.is_empty() || !query.contains('=') {
        return None;
    }
    let mut params = Vec::new();
    for pair in query.split('&') {
        if pair.is_empty() || params.len() >= MAX_URL_PARAMS {
            continue;
        }
        let (k, v) = pair.split_once('=')?;
        if k.is_empty() || k.len() > 128 {
            return None;
        }
        params.push(UrlParamEntry {
            key: percent_decode_query(k),
            value: percent_decode_query(v),
        });
    }
    if params.is_empty() {
        None
    } else {
        Some(params)
    }
}

fn percent_decode_query(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_formats_json_with_paths() {
        let p = analyze(r#"{"code":0,"data":{"items":[{"id":123,"name":"demo"}]}}"#).unwrap();
        assert_eq!(p.format, DetectedFormat::Json);
        assert!(p.formatted_text.contains("\n  \"code\": 0"));
        assert_eq!(
            p.minified_json.as_deref(),
            Some(r#"{"code":0,"data":{"items":[{"id":123,"name":"demo"}]}}"#)
        );
        assert!(p.json_paths.iter().any(|e| e.path == "$.data.items[0].id" && e.value_preview == "123"));
    }

    #[test]
    fn detects_escaped_json() {
        let raw = r#""{\"user\":\"alice\",\"ok\":true}""#;
        let p = analyze(raw).unwrap();
        assert_eq!(p.format, DetectedFormat::EscapedJson);
        assert!(p.formatted_text.contains("\"user\": \"alice\""));
    }

    #[test]
    fn reconstructs_mybatis_sql_params() {
        let log = "Preparing: SELECT id, name FROM users WHERE id = ? AND name = ?\nParameters: 1001(Long), alice(String)";
        let p = analyze(log).unwrap();
        assert_eq!(p.format, DetectedFormat::Sql);
        assert!(p.formatted_text.contains("SELECT id, name"));
        assert!(p.formatted_text.contains("id = 1001"));
        assert!(p.formatted_text.contains("name = 'alice'"));
    }

    #[test]
    fn formats_plain_sql_and_xml() {
        let sql = analyze("select a,b from orders where a=1 and b=2 order by a desc").unwrap();
        assert_eq!(sql.format, DetectedFormat::Sql);
        assert!(sql.formatted_text.contains("\nFROM orders"));
        assert!(sql.formatted_text.contains("\n  AND b=2"));

        let xml = analyze("<root><item id=\"1\">hi</item><empty/></root>").unwrap();
        assert_eq!(xml.format, DetectedFormat::Xml);
        assert!(xml.formatted_text.contains("\n  <item id=\"1\">hi</item>"));
        assert!(xml.formatted_text.contains("\n  <empty/>"));
    }

    #[test]
    fn link_conversions_are_strict_and_reversible() {
        let link = "https://example.org/路径 1+2";
        let encoded = url_transform(link, false).unwrap();
        assert!(encoded.ends_with("%201%2B2"));
        for text in [link, &encoded] {
            assert_eq!(analyze(text).unwrap().format, DetectedFormat::UrlQuery);
        }
        assert_eq!(url_transform(&encoded, true).as_deref(), Some(link));
        assert_eq!(url_transform("+", true).as_deref(), Some("+"));
        for invalid in ["%", "%FF", "%Q0", "%00"] {
            assert!(url_transform(invalid, true).is_none());
        }
    }

    #[test]
    fn parses_url_query_params() {
        let u = analyze("https://example.com/api?name=hello%20world&page=2&lang=zh").unwrap();
        assert_eq!(u.format, DetectedFormat::UrlQuery);
        assert_eq!(u.url_params.len(), 3);
        assert_eq!(u.url_params[0].key, "name");
        assert_eq!(u.url_params[0].value, "hello world");
    }

    #[test]
    fn skips_oversized_and_plain_text() {
        let big = format!("\"{}\"", "a".repeat(MAX_PREVIEW_PARSE_BYTES + 16));
        assert!(analyze(&big).is_none());
        assert!(analyze("just a normal sentence").is_none());
    }

    #[test]
    fn escape_and_unescape_roundtrip() {
        let src = "line1\n\"quoted\"";
        let esc = escape_text(src);
        assert_eq!(unescape_text(&esc), src);
    }
}

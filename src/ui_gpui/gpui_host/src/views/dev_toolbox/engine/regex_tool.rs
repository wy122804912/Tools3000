//! Offline Regex tester backed by the `regex` crate (linear-time, ReDoS-safe).
use regex::RegexBuilder;

pub const MAX_MATCH_ROWS: usize = 500;

pub const REGEX_TEMPLATES: &[(&str, &str, &str)] = &[
    ("traceId", r"(?i)\b(?:trace[_-]?id|request[_-]?id)\s*[:=]\s*([a-f0-9-]{8,64})", "traceId"),
    ("IPv4", r"\b(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)\b", "IPv4"),
    ("DateTime", r"\b\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}:\d{2}(?:\.\d{1,6})?\b", "DateTime"),
    ("CN Phone", r"\b1[3-9]\d{9}\b", "CN Phone"),
    ("Email", r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b", "Email"),
    ("URL", r#"https?://[^\s"'<>]+"#, "URL"),
    ("Java Ex", r"\b(?:[a-z_][\w]*\.)+[A-Z][\w]*(?:Exception|Error)\b", "Java Exception"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegexMatchRow {
    pub index: usize,
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub full: String,
    pub groups: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RegexResult {
    pub total_matches: usize,
    pub truncated: bool,
    pub matches: Vec<RegexMatchRow>,
    pub replaced_text: String,
    pub error: Option<String>,
}

pub fn run_regex(
    pattern: &str,
    case_insensitive: bool,
    multi_line: bool,
    dot_matches_newline: bool,
    text: &str,
    replacement: &str,
) -> RegexResult {
    if pattern.is_empty() {
        return RegexResult {
            error: Some("Enter a regular expression".to_string()),
            ..Default::default()
        };
    }
    let re = match RegexBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .multi_line(multi_line)
        .dot_matches_new_line(dot_matches_newline)
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            return RegexResult {
                error: Some(format!("Invalid regex: {e}")),
                ..Default::default()
            };
        }
    };

    let mut matches = Vec::new();
    let mut total_matches = 0usize;
    let mut truncated = false;
    for caps in re.captures_iter(text) {
        let Some(m) = caps.get(0) else { continue };
        total_matches += 1;
        if matches.len() < MAX_MATCH_ROWS {
            let line = text[..m.start()].bytes().filter(|&b| b == b'\n').count() + 1;
            let groups = caps
                .iter()
                .skip(1)
                .map(|g| g.map_or(String::new(), |x| x.as_str().to_string()))
                .collect();
            matches.push(RegexMatchRow {
                index: total_matches,
                line,
                start: m.start(),
                end: m.end(),
                full: m.as_str().to_string(),
                groups,
            });
        } else {
            truncated = true;
        }
    }

    let replaced_text = if replacement.is_empty() {
        String::new()
    } else {
        re.replace_all(text, replacement).into_owned()
    };

    RegexResult {
        total_matches,
        truncated,
        matches,
        replaced_text,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_groups_and_replaces() {
        let res = run_regex(
            r"user=(\w+),id=(\d+)",
            false,
            true,
            false,
            "ok user=alice,id=10\nok user=bob,id=20",
            "$1#$2",
        );
        assert!(res.error.is_none());
        assert_eq!(res.total_matches, 2);
        assert_eq!(res.matches[0].line, 1);
        assert_eq!(res.matches[0].groups, vec!["alice", "10"]);
        assert_eq!(res.matches[1].line, 2);
        assert_eq!(res.replaced_text, "ok alice#10\nok bob#20");
    }

    #[test]
    fn reports_invalid_pattern() {
        let res = run_regex("[unclosed", false, false, false, "abc", "");
        assert!(res.error.is_some());
    }
}

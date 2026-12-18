//! Parse the grammar directly, copying original tokens instead of materializing
//! a map or floating point values. Pretty printing only normalizes optional
//! slash escapes in HTTP(S) URL values. Compaction preserves all escapes.
use super::{Options, ToolError};

const MAX_DEPTH: usize = 128;
const MAX_OUTPUT: usize = 128 * 1024 * 1024;

pub(super) fn format(input: &str, options: Options) -> Result<String, ToolError> {
    let indent = match (options.pretty, options.indent) {
        (false, _) => "",
        (true, 0) => "\t",
        (true, 4) => "    ",
        _ => "  ",
    };
    let mut parser = Parser {
        input,
        pos: if input.starts_with('\u{feff}') { 3 } else { 0 },
        output: String::with_capacity(input.len().min(MAX_OUTPUT)),
        indent,
    };
    parser.value(0)?;
    parser.space();
    if parser.pos != input.len() {
        return Err(parser.error("Unexpected content after JSON value"));
    }
    Ok(parser.output)
}

fn starts_with_web_url(s: &str) -> bool {
    fn slash(s: &str) -> Option<&str> {
        s.strip_prefix('/').or_else(|| s.strip_prefix(r"\/"))
    }

    ["http:", "https:"].iter().any(|scheme| {
        s.split_at_checked(scheme.len())
            .is_some_and(|(prefix, rest)| {
                prefix.eq_ignore_ascii_case(scheme) && slash(rest).and_then(slash).is_some()
            })
    })
}

struct Parser<'a> {
    input: &'a str,
    pos: usize,
    output: String,
    indent: &'static str,
}

impl Parser<'_> {
    fn error(&self, message: &str) -> ToolError {
        ToolError::at(self.input, self.pos, message)
    }

    fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.pos).copied()
    }

    fn eat(&mut self, ch: u8) -> bool {
        if self.peek() == Some(ch) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn space(&mut self) {
        while let Some(b' ' | b'\t' | b'\r' | b'\n') = self.peek() {
            self.pos += 1;
        }
    }

    fn check_size(&self, extra: usize) -> Result<(), ToolError> {
        if self.output.len() + extra > MAX_OUTPUT {
            return Err(self.error("Formatted JSON exceeds the size limit"));
        }
        Ok(())
    }

    fn line_break(&mut self, depth: usize) -> Result<(), ToolError> {
        if !self.indent.is_empty() {
            self.check_size(1 + depth * self.indent.len())?;
            self.output.push('\n');
            for _ in 0..depth {
                self.output.push_str(self.indent);
            }
        }
        Ok(())
    }

    fn value(&mut self, depth: usize) -> Result<(), ToolError> {
        self.space();
        let start = self.pos;
        match self.peek() {
            Some(b'[' | b'{') => return self.collection(depth),
            Some(b'"') => return self.string(true),
            Some(b'-' | b'0'..=b'9') => self.number()?,
            Some(b't' | b'f' | b'n') => {
                let literal = match self.peek() {
                    Some(b't') => "true",
                    Some(b'f') => "false",
                    _ => "null",
                };
                for ch in literal.bytes() {
                    if !self.eat(ch) {
                        return Err(self.error("Invalid JSON literal"));
                    }
                }
            }
            _ => return Err(self.error("Expected a JSON value")),
        }
        self.copy_span(start, self.pos)
    }

    fn copy_span(&mut self, start: usize, end: usize) -> Result<(), ToolError> {
        self.check_size(end - start)?;
        self.output.push_str(&self.input[start..end]);
        Ok(())
    }

    fn collection(&mut self, depth: usize) -> Result<(), ToolError> {
        if depth >= MAX_DEPTH {
            return Err(self.error("JSON nesting exceeds the limit"));
        }
        let object = self.peek() == Some(b'{');
        let close = if object { b'}' } else { b']' };
        self.output.push(if object { '{' } else { '[' });
        self.pos += 1;
        self.space();
        if !self.eat(close) {
            loop {
                self.line_break(depth + 1)?;
                if object {
                    if self.peek() != Some(b'"') {
                        return Err(self.error("Expected a quoted property name"));
                    }
                    self.string(false)?;
                    self.check_size(2)?;
                    self.space();
                    if !self.eat(b':') {
                        return Err(self.error("Expected ':' after property name"));
                    }
                    self.output.push(':');
                    if !self.indent.is_empty() {
                        self.output.push(' ');
                    }
                }
                self.value(depth + 1)?;
                self.space();
                if self.eat(close) {
                    break;
                }
                if !self.eat(b',') {
                    return Err(self.error(if object {
                        "Expected ',' or '}'"
                    } else {
                        "Expected ',' or ']'"
                    }));
                }
                self.output.push(',');
                self.space();
            }
            self.line_break(depth)?;
        }
        self.check_size(1)?;
        self.output.push(close as char);
        Ok(())
    }

    fn string(&mut self, is_value: bool) -> Result<(), ToolError> {
        let mut start = self.pos;
        self.pos += 1; // opening quote
        let readable_url =
            is_value && !self.indent.is_empty() && starts_with_web_url(&self.input[self.pos..]);
        while let Some(ch) = self.peek() {
            match ch {
                b'"' => {
                    self.pos += 1;
                    return self.copy_span(start, self.pos);
                }
                b'\\' => {
                    self.pos += 1;
                    match self.peek() {
                        Some(b'/') if readable_url => {
                            // Only skip the escape marker, never a literal backslash (\\).
                            self.copy_span(start, self.pos - 1)?;
                            start = self.pos;
                            self.pos += 1;
                        }
                        Some(b'u') => {
                            self.pos += 1;
                            for _ in 0..4 {
                                if !self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                                    return Err(self.error("Expected four hexadecimal digits"));
                                }
                                self.pos += 1;
                            }
                        }
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                            self.pos += 1
                        }
                        _ => return Err(self.error("Invalid JSON escape")),
                    }
                }
                0..=31 => return Err(self.error("Unescaped control character in JSON string")),
                _ => self.pos += 1,
            }
        }
        Err(self.error("Unterminated JSON string"))
    }

    fn digits(&mut self) -> Result<(), ToolError> {
        let start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.pos == start {
            return Err(self.error("Expected a decimal digit"));
        }
        Ok(())
    }

    fn number(&mut self) -> Result<(), ToolError> {
        self.eat(b'-');
        if !self.eat(b'0') {
            self.digits()?;
        }
        if self.eat(b'.') {
            self.digits()?;
        }
        if self.eat(b'e') || self.eat(b'E') {
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            self.digits()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_urls_only_normalize_optional_slash_escapes_in_values() {
        let source = r#"{"https:\/\/key":["https:\/\/example.invalid\/image\/a.png?t=123","HTTP:/\/x\/a","https://x\/a\\\/b\u4E2D","text\/more","https:\\/\\/literal","C:\\files\\a"]}"#;
        let pretty = format(source, Options::default()).unwrap();
        assert!(pretty.contains(r#""https:\/\/key":"#));
        assert!(pretty.contains(r#""https://example.invalid/image/a.png?t=123""#));
        assert!(pretty.contains(r#""HTTP://x/a""#));
        assert!(pretty.contains(r#""https://x/a\\/b\u4E2D""#));
        assert!(pretty.contains(r#""text\/more""#));
        assert!(pretty.contains(r#""https:\\/\\/literal""#));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&pretty).unwrap(),
            serde_json::from_str::<serde_json::Value>(source).unwrap()
        );
        assert_eq!(format(&pretty, Options::default()).unwrap(), pretty);
        let compact = Options {
            pretty: false,
            ..Default::default()
        };
        assert_eq!(format(source, compact).unwrap(), source);
    }

    #[test]
    fn preserves_order_repeated_keys_escapes_and_numbers() {
        let source = r#"{"z":-0.00e+012,"z":123456789012345678901234567890123456789,"a":["\u4E2D\/ \t\"{},",true,false,null,{},[]]}"#;
        for indent in [0, 2, 4] {
            let options = Options {
                indent,
                ..Default::default()
            };
            let formatted = format(source, options).unwrap();
            let token = if indent == 0 {
                "\t".to_owned()
            } else {
                " ".repeat(indent as usize)
            };
            assert!(formatted.starts_with(&format!("{{\n{token}\"z\": -0.00e+012,")));
            assert_eq!(format(&formatted, options).unwrap(), formatted);
            assert_eq!(
                format(
                    &formatted,
                    Options {
                        pretty: false,
                        ..options
                    }
                )
                .unwrap(),
                source
            );
        }
        assert_eq!(
            format("\u{feff} 1e9999 ", Options::default()).unwrap(),
            "1e9999"
        );
    }

    #[test]
    fn invalid_json_has_exact_character_position_and_byte_range() {
        let s = "{\r\n  \"中🙂\": ]}";
        let error = format(s, Options::default()).unwrap_err();
        assert_eq!((error.line, error.column), (2, 9));
        assert_eq!(&s[error.range], "]");
        for bad in [
            "",
            "[1,]",
            "{\"x\":1,}",
            "{a:2}",
            "0 2",
            "1e-",
            "truee",
            "01",
            "-01",
            "1.",
            "\"\n\"",
            r#""\u123z""#,
            r#""\a""#,
            "[}",
        ] {
            assert!(format(bad, Options::default()).is_err(), "accepted {bad}");
        }
        let deep = format!("{}{}", "[".repeat(MAX_DEPTH + 1), "]".repeat(MAX_DEPTH + 1));
        assert!(format(&deep, Options::default()).is_err());
    }
}

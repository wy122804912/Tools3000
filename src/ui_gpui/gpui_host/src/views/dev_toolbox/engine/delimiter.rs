use super::{Output, Request, ToolError};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitBy {
    #[default]
    Auto,
    Lines,
    Tab,
    Space,
    Comma,
    Pipe,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum JoinWith {
    #[default]
    SqlIn,
    Pipe,
    Comma,
    Lines,
    Tab,
    Custom,
}

// 只对整列以 Markdown 硬换行复制的编号移除续行标记，保留路径和普通文本中的反斜杠。
fn continued_ids(text: &str) -> bool {
    let mut lines = text
        .trim()
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .peekable();
    let mut continued = false;
    while let Some(line) = lines.next() {
        let id = if lines.peek().is_some() {
            let Some(id) = line.strip_suffix('\\') else {
                return false;
            };
            continued = true;
            id
        } else {
            line
        };
        if !id.bytes().any(|b| b.is_ascii_digit())
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return false;
        }
    }
    continued
}

pub(super) fn convert(request: &Request) -> Result<Output, ToolError> {
    let source = request.options.split_by;
    let target = request.options.join_with;
    let sql = target == JoinWith::SqlIn;
    let separator = match target {
        JoinWith::SqlIn => ", ",
        JoinWith::Pipe => "|",
        JoinWith::Comma => ",",
        JoinWith::Lines => "\n",
        JoinWith::Tab => "\t",
        JoinWith::Custom => {
            if request.delimiter.is_empty() {
                return Err(ToolError::new("请输入自定义分隔符"));
            }
            if request.delimiter.chars().count() > 256 {
                return Err(ToolError::new("自定义分隔符最多 256 个字符"));
            }
            &request.delimiter
        }
    };
    let text = &request.input;
    let continued = source == SplitBy::Auto && text.contains('\\') && continued_ids(text);
    let mut output = String::new();
    let mut item_count = 0;
    if sql {
        output.push_str("IN (");
    }
    for raw in text.split(|c: char| match source {
        SplitBy::Auto => c.is_whitespace(),
        SplitBy::Lines => matches!(c, '\r' | '\n'),
        SplitBy::Tab => c == '\t',
        SplitBy::Space => c == ' ' || c == '　',
        SplitBy::Comma => matches!(c, ',' | '，'),
        SplitBy::Pipe => c == '|',
    }) {
        let item = raw.trim();
        if item.is_empty() {
            continue;
        }
        let item = if continued {
            item.trim_end_matches('\\')
        } else {
            item
        };
        if output.len() + separator.len() + 2 * item.len() + 3 > 64 * 1024 * 1024 {
            return Err(ToolError::new("转换结果过大"));
        }
        if item_count != 0 {
            output.push_str(separator);
        }
        if sql {
            output.push('\'');
            for c in item.chars() {
                if c == '\'' {
                    output.push(c);
                }
                output.push(c);
            }
            output.push('\'');
        } else {
            output.push_str(item);
        }
        item_count += 1;
    }
    if item_count == 0 {
        return Err(ToolError::new("请输入需要转换的内容"));
    }
    if sql {
        output.push(')');
    }
    Ok(Output {
        output,
        item_count,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn convert_text(
        text: &str,
        how: SplitBy,
        to: JoinWith,
        custom: &str,
    ) -> Result<Output, ToolError> {
        let mut request = Request::default();
        request.input = text.into();
        request.options.split_by = how;
        request.options.join_with = to;
        request.delimiter = custom.into();
        convert(&request)
    }
    #[test]
    fn sql_in_preserves_duplicates_leading_zeroes_and_escapes_quotes() {
        let out = convert_text(
            "\r\n 001a\t O'Neil  001a \r\n 😀\n",
            SplitBy::Auto,
            JoinWith::SqlIn,
            "",
        )
        .unwrap();
        assert_eq!(out.output, "IN ('001a', 'O''Neil', '001a', '😀')");
        assert_eq!(out.item_count, 4);
        let sample="20000101000003t00000000aa3\\\r\n20000101000002t00000000aa2\\\n20000101000001t00000000aa1\\\n20000101000000t00000000aa0";
        let result = convert_text(sample, SplitBy::Auto, JoinWith::SqlIn, "").unwrap();
        assert_eq!(result.output,"IN ('20000101000003t00000000aa3', '20000101000002t00000000aa2', '20000101000001t00000000aa1', '20000101000000t00000000aa0')");
    }
    #[test]
    fn explicit_delimiters_allow_spaces_and_unicode() {
        for (text, from, to, sep, want) in [
            (
                " A B \r\nC\n\n",
                SplitBy::Lines,
                JoinWith::Custom,
                " :: ",
                "A B :: C",
            ),
            ("x\t\ty\tz", SplitBy::Tab, JoinWith::Pipe, "", "x|y|z"),
            ("a  b　c", SplitBy::Space, JoinWith::Comma, "", "a,b,c"),
            ("a|b", SplitBy::Pipe, JoinWith::Lines, "", "a\nb"),
            ("a，b,c", SplitBy::Comma, JoinWith::Tab, "", "a\tb\tc"),
            ("a b", SplitBy::Auto, JoinWith::Custom, "🌟", "a🌟b"),
            ("C:\\\nD:\\", SplitBy::Auto, JoinWith::Pipe, "", "C:\\|D:\\"),
        ] {
            assert_eq!(convert_text(text, from, to, sep).unwrap().output, want);
        }
        assert!(convert_text("x y", SplitBy::Auto, JoinWith::Custom, "").is_err());
        assert!(convert_text("x y", SplitBy::Auto, JoinWith::Custom, &"a".repeat(257)).is_err());
        assert!(convert_text("  \n \t", SplitBy::Auto, JoinWith::SqlIn, "").is_err());
    }
}

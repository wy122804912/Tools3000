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

pub(super) fn items<'a>(request: &Request, text: &'a str) -> Result<Vec<&'a str>, ToolError> {
    let source = request.options.split_by;
    let continued = source == SplitBy::Auto && text.contains('\\') && continued_ids(text);
    let mut values = Vec::new();
    for raw in text.split(|c: char| match source {
        SplitBy::Auto => c.is_whitespace(),
        SplitBy::Lines => matches!(c, '\r' | '\n'),
        SplitBy::Tab => c == '\t',
        SplitBy::Space => c == ' ' || c == '　',
        SplitBy::Comma => matches!(c, ',' | '，'),
        SplitBy::Pipe => c == '|',
    }) {
        let item = if request.options.list.keep_spaces {
            raw
        } else {
            raw.trim()
        };
        if item.is_empty() {
            continue;
        }
        if values.len() >= 1_000_000 {
            return Err(ToolError::new("每组最多支持 100 万项"));
        }
        values.push(if continued {
            item.trim_end_matches('\\')
        } else {
            item
        });
    }
    Ok(values)
}

pub(super) fn reorder(request: &Request, values: &mut Vec<&str>, unique: bool) {
    use super::sets::Order;
    if unique || request.options.list.dedup {
        let mut seen = std::collections::HashSet::new();
        values.retain(|v| seen.insert(*v));
    }
    match request.options.list.order {
        Order::Original => {}
        Order::Ascending => values.sort_unstable(),
        Order::Descending => values.sort_unstable_by(|a, b| b.cmp(a)),
    }
}

pub(super) fn convert(request: &Request) -> Result<Output, ToolError> {
    let (custom, prefix, suffix, _) = super::sets::decode(&request.delimiter);
    let mut values = items(request, &request.input)?;
    reorder(request, &mut values, false);
    render(request, values, &custom, &prefix, &suffix, false)
}

pub(super) fn render(
    request: &Request,
    values: Vec<&str>,
    custom: &str,
    prefix: &str,
    suffix: &str,
    allow_empty: bool,
) -> Result<Output, ToolError> {
    if prefix.chars().count() > 256 || suffix.chars().count() > 256 {
        return Err(ToolError::new("前后缀各最多 256 个字符"));
    }
    let sql = request.options.join_with == JoinWith::SqlIn;
    let separator = match request.options.join_with {
        JoinWith::SqlIn => ", ",
        JoinWith::Pipe => "|",
        JoinWith::Comma => ",",
        JoinWith::Lines => "\n",
        JoinWith::Tab => "\t",
        JoinWith::Custom => {
            if custom.is_empty() {
                return Err(ToolError::new("请输入自定义分隔符"));
            }
            if custom.chars().count() > 256 {
                return Err(ToolError::new("自定义分隔符最多 256 个字符"));
            }
            custom
        }
    };
    if values.is_empty() {
        return if allow_empty {
            Ok(Output::default())
        } else {
            Err(ToolError::new("请输入需要转换的内容"))
        };
    }
    let item_count = values.len();
    let mut output = String::new();
    if sql {
        output.push_str("IN (");
    }
    for (index, item) in values.into_iter().enumerate() {
        if output.len() + separator.len() + 2 * (prefix.len() + item.len() + suffix.len()) + 3
            > 64 * 1024 * 1024
        {
            return Err(ToolError::new("转换结果过大"));
        }
        if index > 0 {
            output.push_str(separator);
        }
        if sql {
            output.push('\'');
        }
        for part in [prefix, item, suffix] {
            if sql && part.contains('\'') {
                output.push_str(&part.replace('\'', "''"));
            } else {
                output.push_str(part);
            }
        }
        if sql {
            output.push('\'');
        }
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
mod list_tests {
    use super::super::sets::{encode, Order};
    use super::*;
    #[test]
    fn transforms_before_sql_quoting() {
        let mut req = Request::default();
        req.input = " z ,a,a ".into();
        req.options.split_by = SplitBy::Comma;
        req.options.list.dedup = true;
        req.options.list.order = Order::Ascending;
        req.delimiter = encode(String::new(), "P'", "!", "");
        assert_eq!(convert(&req).unwrap().output, "IN ('P''a!', 'P''z!')");
        req.options.list.keep_spaces = true;
        req.options.list.order = Order::Descending;
        req.options.join_with = JoinWith::Pipe;
        req.delimiter.clear();
        assert_eq!(convert(&req).unwrap().output, "a |a| z ");
    }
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

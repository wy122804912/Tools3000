//! Stable set operations. Reuse delimiter splitting and formatting, including SQL quoting.
use super::{delimiter, Output, Request, ToolError, MAX_INPUT_BYTES};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operation {
    #[default]
    Intersection,
    Union,
    LeftOnly,
    RightOnly,
    Symmetric,
    RepeatLeft,
    RepeatRight,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Order {
    #[default]
    Original,
    Ascending,
    Descending,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ListOptions {
    pub operation: Operation,
    pub order: Order,
    pub dedup: bool,
    pub keep_spaces: bool,
}

// Legacy custom delimiters were plain strings. The NUL header cannot be typed in
// the single-line control. B stays unescaped even for large multiline inputs.
const HEADER: &str = "\0list1:";
pub fn encode(custom: String, prefix: &str, suffix: &str, b: &str) -> String {
    if prefix.is_empty() && suffix.is_empty() && b.is_empty() && !custom.starts_with(HEADER) {
        return custom;
    }
    let fields = serde_json::to_string(&(custom, prefix, suffix)).expect("only strings");
    format!("{HEADER}{fields}\n{b}")
}

pub fn decode(encoded: &str) -> (String, String, String, &str) {
    if let Some((fields, b)) = encoded
        .strip_prefix(HEADER)
        .and_then(|v| v.split_once('\n'))
    {
        if let Ok((custom, prefix, suffix)) = serde_json::from_str(fields) {
            return (custom, prefix, suffix, b);
        }
    }
    (encoded.to_owned(), String::new(), String::new(), "")
}

// History stores both inputs as a single UTF-8 body, keeping B out of the index.
pub fn pack_body(request: &Request) -> Vec<u8> {
    format!(
        "{}\n{}{}",
        request.input.len(),
        request.input,
        request.delimiter
    )
    .into_bytes()
}

pub fn restore_body(request: &mut Request) -> Result<(), String> {
    const INVALID: &str = "集合历史数据无效";
    let (size, content) = request.input.split_once('\n').ok_or(INVALID)?;
    let len = size.parse::<usize>().map_err(|_| INVALID)?;
    let (a, extra) = content.split_at_checked(len).ok_or(INVALID)?;
    request.delimiter = extra.to_owned();
    request.input = a.to_owned();
    Ok(())
}

fn repeats<'a>(values: &[&'a str]) -> HashSet<&'a str> {
    let mut seen = HashSet::new();
    values
        .iter()
        .copied()
        .filter(|value| !seen.insert(*value))
        .collect()
}

pub(super) fn convert(request: &Request) -> Result<Output, ToolError> {
    let (custom, prefix, suffix, right) = decode(&request.delimiter);
    if right.len() > MAX_INPUT_BYTES {
        return Err(ToolError::new("集合 B 不能超过 10 MiB"));
    }
    let mut a = delimiter::items(request, &request.input)?;
    let mut b = delimiter::items(request, right)?;
    if a.is_empty() && b.is_empty() {
        return Err(ToolError::new("请输入需要转换的内容"));
    }
    use Operation::*;
    let op = request.options.list.operation;
    let mut result = match op {
        RepeatLeft | RepeatRight => {
            let mut source = if op == RepeatLeft { a } else { b };
            let duplicate = repeats(&source);
            source.retain(|v| duplicate.contains(v));
            source
        }
        Union => {
            a.append(&mut b);
            a
        }
        Intersection | LeftOnly | RightOnly | Symmetric => {
            let right = b.iter().copied().collect::<HashSet<_>>();
            if matches!(op, RightOnly | Symmetric) {
                let left = a.iter().copied().collect::<HashSet<_>>();
                b.retain(|v| !left.contains(v));
            }
            if op == RightOnly {
                b
            } else {
                a.retain(|v| right.contains(v) == (op == Intersection));
                if op == Symmetric {
                    a.append(&mut b);
                }
                a
            }
        }
    };
    delimiter::reorder(request, &mut result, true);
    delimiter::render(request, result, &custom, &prefix, &suffix, true)
}

#[cfg(test)]
mod tests {
    use super::super::JoinWith;
    use super::*;
    #[test]
    fn stable_sets_and_history() {
        use Operation::*;
        for (operation, expected) in [
            (Intersection, "b|猫"),
            (Union, "b|a|猫|d|c"),
            (LeftOnly, "a"),
            (RightOnly, "d|c"),
            (Symmetric, "a|d|c"),
            (RepeatLeft, "b"),
            (RepeatRight, "c"),
        ] {
            let mut req = Request::default();
            req.input = "b\na\n猫\nb".into();
            req.delimiter = encode(String::new(), "", "", "猫 b d c c");
            req.options.list.operation = operation;
            req.options.join_with = JoinWith::Pipe;
            req.input = String::from_utf8(pack_body(&req)).unwrap();
            req.delimiter.clear();
            restore_body(&mut req).unwrap();
            assert_eq!(convert(&req).unwrap().output, expected);
        }
    }
    #[test]
    fn empty_intersection_never_emits_invalid_sql() {
        let mut req = Request::default();
        req.input = "a".into();
        req.delimiter = encode(String::new(), "", "", "b");
        let result = convert(&req).unwrap();
        assert_eq!(result.item_count, 0);
        assert!(result.output.is_empty());
    }
}

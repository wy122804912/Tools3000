//! Line-level diff engine with optional semantic JSON key-order normalization
//! and inline character highlight ranges.
use serde_json::Value;
use std::collections::BTreeMap;
use std::ops::Range;

pub const MAX_LCS_LINES: usize = 2000;
pub const MAX_TOTAL_LINES: usize = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    Equal,
    Added,
    Removed,
    Modified,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffRow {
    pub kind: DiffKind,
    pub left_line: Option<usize>,
    pub right_line: Option<usize>,
    pub left_text: String,
    pub right_text: String,
    pub left_highlights: Vec<Range<usize>>,
    pub right_highlights: Vec<Range<usize>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiffResult {
    pub rows: Vec<DiffRow>,
    pub added: usize,
    pub removed: usize,
    pub modified: usize,
    pub json_mode_available: bool,
    pub json_normalized: bool,
    pub degraded: bool,
}

pub fn can_parse_both_json(left: &str, right: &str) -> bool {
    let lt = left.trim();
    let rt = right.trim();
    !lt.is_empty()
        && !rt.is_empty()
        && serde_json::from_str::<Value>(lt).is_ok()
        && serde_json::from_str::<Value>(rt).is_ok()
}

pub fn compute_diff(left: &str, right: &str, ignore_json_key_order: bool) -> DiffResult {
    let left_json = serde_json::from_str::<Value>(left.trim()).ok();
    let right_json = serde_json::from_str::<Value>(right.trim()).ok();
    let json_mode_available = left_json.is_some() && right_json.is_some();

    let (norm_left, norm_right, json_normalized) =
        if ignore_json_key_order && json_mode_available {
            let l = normalize_json_value(left_json.as_ref().unwrap());
            let r = normalize_json_value(right_json.as_ref().unwrap());
            (
                serde_json::to_string_pretty(&l).unwrap_or_else(|_| left.to_string()),
                serde_json::to_string_pretty(&r).unwrap_or_else(|_| right.to_string()),
                true,
            )
        } else {
            (left.to_string(), right.to_string(), false)
        };

    let l_lines: Vec<&str> = split_lines(&norm_left);
    let r_lines: Vec<&str> = split_lines(&norm_right);

    let degraded = l_lines.len() > MAX_LCS_LINES
        || r_lines.len() > MAX_LCS_LINES
        || l_lines.len().saturating_mul(r_lines.len()) > 2_000_000
        || l_lines.len() > MAX_TOTAL_LINES
        || r_lines.len() > MAX_TOTAL_LINES;

    let raw_ops = if degraded {
        diff_fallback_by_prefix_suffix(&l_lines, &r_lines)
    } else {
        diff_lcs(&l_lines, &r_lines)
    };

    let mut rows = pair_modifications(raw_ops);
    let (mut added, mut removed, mut modified) = (0usize, 0usize, 0usize);
    for row in &mut rows {
        match row.kind {
            DiffKind::Equal => {}
            DiffKind::Added => added += 1,
            DiffKind::Removed => removed += 1,
            DiffKind::Modified => {
                modified += 1;
                let (lh, rh) = inline_diff_ranges(&row.left_text, &row.right_text);
                row.left_highlights = lh;
                row.right_highlights = rh;
            }
        }
    }

    DiffResult {
        rows,
        added,
        removed,
        modified,
        json_mode_available,
        json_normalized,
        degraded,
    }
}

fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.lines().collect()
    }
}

fn normalize_json_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut sorted: BTreeMap<String, Value> = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k.clone(), normalize_json_value(v));
            }
            let mut out = serde_json::Map::with_capacity(sorted.len());
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(normalize_json_value).collect()),
        other => other.clone(),
    }
}

#[derive(Clone, Debug)]
enum RawOp {
    Equal(usize, usize, String),
    Removed(usize, String),
    Added(usize, String),
}

fn diff_lcs(a: &[&str], b: &[&str]) -> Vec<RawOp> {
    let mut prefix = 0usize;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (a.len() - prefix)
        && suffix < (b.len() - prefix)
        && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mut ops = Vec::with_capacity(a.len().max(b.len()));
    for i in 0..prefix {
        ops.push(RawOp::Equal(i + 1, i + 1, a[i].to_string()));
    }

    let mid_a = &a[prefix..a.len() - suffix];
    let mid_b = &b[prefix..b.len() - suffix];
    let n = mid_a.len();
    let m = mid_b.len();

    if n == 0 {
        for (j, line) in mid_b.iter().enumerate() {
            ops.push(RawOp::Added(prefix + j + 1, (*line).to_string()));
        }
    } else if m == 0 {
        for (i, line) in mid_a.iter().enumerate() {
            ops.push(RawOp::Removed(prefix + i + 1, (*line).to_string()));
        }
    } else if n.saturating_mul(m) > 2_000_000 {
        ops.extend(diff_positional_offset(mid_a, mid_b, prefix, prefix));
    } else {
        let cols = m + 1;
        let mut dp = vec![0u32; (n + 1) * cols];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                dp[i * cols + j] = if mid_a[i] == mid_b[j] {
                    dp[(i + 1) * cols + (j + 1)] + 1
                } else {
                    dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while i < n && j < m {
            if mid_a[i] == mid_b[j] {
                ops.push(RawOp::Equal(
                    prefix + i + 1,
                    prefix + j + 1,
                    mid_a[i].to_string(),
                ));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
                ops.push(RawOp::Removed(prefix + i + 1, mid_a[i].to_string()));
                i += 1;
            } else {
                ops.push(RawOp::Added(prefix + j + 1, mid_b[j].to_string()));
                j += 1;
            }
        }
        while i < n {
            ops.push(RawOp::Removed(prefix + i + 1, mid_a[i].to_string()));
            i += 1;
        }
        while j < m {
            ops.push(RawOp::Added(prefix + j + 1, mid_b[j].to_string()));
            j += 1;
        }
    }

    let tail_a_start = a.len() - suffix;
    let tail_b_start = b.len() - suffix;
    for k in 0..suffix {
        ops.push(RawOp::Equal(
            tail_a_start + k + 1,
            tail_b_start + k + 1,
            a[tail_a_start + k].to_string(),
        ));
    }
    ops
}

fn diff_fallback_by_prefix_suffix(a: &[&str], b: &[&str]) -> Vec<RawOp> {
    let mut prefix = 0usize;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (a.len() - prefix)
        && suffix < (b.len() - prefix)
        && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let mut ops = Vec::with_capacity(a.len().max(b.len()));
    for i in 0..prefix {
        ops.push(RawOp::Equal(i + 1, i + 1, a[i].to_string()));
    }
    let mid_a = &a[prefix..a.len() - suffix];
    let mid_b = &b[prefix..b.len() - suffix];
    ops.extend(diff_positional_offset(mid_a, mid_b, prefix, prefix));
    let tail_a_start = a.len() - suffix;
    let tail_b_start = b.len() - suffix;
    for k in 0..suffix {
        ops.push(RawOp::Equal(
            tail_a_start + k + 1,
            tail_b_start + k + 1,
            a[tail_a_start + k].to_string(),
        ));
    }
    ops
}

fn diff_positional_offset(
    mid_a: &[&str],
    mid_b: &[&str],
    off_a: usize,
    off_b: usize,
) -> Vec<RawOp> {
    let mut ops = Vec::with_capacity(mid_a.len().max(mid_b.len()));
    let max_len = mid_a.len().max(mid_b.len());
    for k in 0..max_len {
        match (mid_a.get(k), mid_b.get(k)) {
            (Some(la), Some(lb)) if la == lb => {
                ops.push(RawOp::Equal(off_a + k + 1, off_b + k + 1, (*la).to_string()));
            }
            (Some(la), Some(lb)) => {
                ops.push(RawOp::Removed(off_a + k + 1, (*la).to_string()));
                ops.push(RawOp::Added(off_b + k + 1, (*lb).to_string()));
            }
            (Some(la), None) => ops.push(RawOp::Removed(off_a + k + 1, (*la).to_string())),
            (None, Some(lb)) => ops.push(RawOp::Added(off_b + k + 1, (*lb).to_string())),
            (None, None) => {}
        }
    }
    ops
}

fn pair_modifications(ops: Vec<RawOp>) -> Vec<DiffRow> {
    let mut rows = Vec::with_capacity(ops.len());
    let mut i = 0usize;
    while i < ops.len() {
        match &ops[i] {
            RawOp::Equal(ln, rn, text) => {
                rows.push(DiffRow {
                    kind: DiffKind::Equal,
                    left_line: Some(*ln),
                    right_line: Some(*rn),
                    left_text: text.clone(),
                    right_text: text.clone(),
                    left_highlights: Vec::new(),
                    right_highlights: Vec::new(),
                });
                i += 1;
            }
            RawOp::Removed(..) => {
                let mut rem = Vec::new();
                while i < ops.len() {
                    if let RawOp::Removed(ln, text) = &ops[i] {
                        rem.push((*ln, text.clone()));
                        i += 1;
                    } else {
                        break;
                    }
                }
                let mut add = Vec::new();
                while i < ops.len() {
                    if let RawOp::Added(rn, text) = &ops[i] {
                        add.push((*rn, text.clone()));
                        i += 1;
                    } else {
                        break;
                    }
                }
                let paired = rem.len().min(add.len());
                for k in 0..paired {
                    rows.push(DiffRow {
                        kind: DiffKind::Modified,
                        left_line: Some(rem[k].0),
                        right_line: Some(add[k].0),
                        left_text: rem[k].1.clone(),
                        right_text: add[k].1.clone(),
                        left_highlights: Vec::new(),
                        right_highlights: Vec::new(),
                    });
                }
                for (ln, text) in rem.into_iter().skip(paired) {
                    rows.push(DiffRow {
                        kind: DiffKind::Removed,
                        left_line: Some(ln),
                        right_line: None,
                        left_text: text,
                        right_text: String::new(),
                        left_highlights: Vec::new(),
                        right_highlights: Vec::new(),
                    });
                }
                for (rn, text) in add.into_iter().skip(paired) {
                    rows.push(DiffRow {
                        kind: DiffKind::Added,
                        left_line: None,
                        right_line: Some(rn),
                        left_text: String::new(),
                        right_text: text,
                        left_highlights: Vec::new(),
                        right_highlights: Vec::new(),
                    });
                }
            }
            RawOp::Added(rn, text) => {
                rows.push(DiffRow {
                    kind: DiffKind::Added,
                    left_line: None,
                    right_line: Some(*rn),
                    left_text: String::new(),
                    right_text: text.clone(),
                    left_highlights: Vec::new(),
                    right_highlights: Vec::new(),
                });
                i += 1;
            }
        }
    }
    rows
}

fn inline_diff_ranges(left: &str, right: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let l_chars: Vec<(usize, char)> = left.char_indices().collect();
    let r_chars: Vec<(usize, char)> = right.char_indices().collect();
    let mut prefix = 0usize;
    while prefix < l_chars.len()
        && prefix < r_chars.len()
        && l_chars[prefix].1 == r_chars[prefix].1
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (l_chars.len() - prefix)
        && suffix < (r_chars.len() - prefix)
        && l_chars[l_chars.len() - 1 - suffix].1 == r_chars[r_chars.len() - 1 - suffix].1
    {
        suffix += 1;
    }
    let l_start = l_chars.get(prefix).map_or(left.len(), |(i, _)| *i);
    let l_end = if suffix == 0 {
        left.len()
    } else {
        l_chars[l_chars.len() - suffix].0
    };
    let r_start = r_chars.get(prefix).map_or(right.len(), |(i, _)| *i);
    let r_end = if suffix == 0 {
        right.len()
    } else {
        r_chars[r_chars.len() - suffix].0
    };
    let lh = if l_start < l_end {
        vec![l_start..l_end]
    } else {
        Vec::new()
    };
    let rh = if r_start < r_end {
        vec![r_start..r_end]
    } else {
        Vec::new()
    };
    (lh, rh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_texts_produce_zero_changes() {
        let res = compute_diff("a\nb\nc", "a\nb\nc", false);
        assert_eq!(res.added, 0);
        assert_eq!(res.removed, 0);
        assert_eq!(res.modified, 0);
        assert_eq!(res.rows.len(), 3);
        assert!(res.rows.iter().all(|r| r.kind == DiffKind::Equal));
    }

    #[test]
    fn detects_added_removed_and_modified_with_inline_ranges() {
        let res = compute_diff("line1\nhello world\nold", "line1\nhello rust\nold\nextra", false);
        assert_eq!(res.modified, 1);
        assert_eq!(res.added, 1);
        assert_eq!(res.removed, 0);
        let mod_row = res.rows.iter().find(|r| r.kind == DiffKind::Modified).unwrap();
        assert!(!mod_row.left_highlights.is_empty());
        assert!(!mod_row.right_highlights.is_empty());
        assert_eq!(&mod_row.left_text[mod_row.left_highlights[0].clone()], "world");
        assert_eq!(&mod_row.right_text[mod_row.right_highlights[0].clone()], "rust");
    }

    #[test]
    fn semantic_json_ignores_key_order() {
        let l = r#"{"b":2,"a":1,"nested":{"y":true,"x":false}}"#;
        let r = r#"{"nested":{"x":false,"y":true},"a":1,"b":2}"#;
        let res = compute_diff(l, r, true);
        assert!(res.json_mode_available);
        assert!(res.json_normalized);
        assert_eq!(res.added, 0);
        assert_eq!(res.removed, 0);
        assert_eq!(res.modified, 0);
    }

    #[test]
    fn large_input_triggers_degraded_fallback_safely() {
        let l: String = (0..4100).map(|i| format!("line-{i}\n")).collect();
        let r: String = (0..4100)
            .map(|i| {
                if i == 2000 {
                    "changed\n".to_string()
                } else {
                    format!("line-{i}\n")
                }
            })
            .collect();
        let res = compute_diff(&l, &r, false);
        assert!(res.degraded);
        assert_eq!(res.modified, 1);
    }
}

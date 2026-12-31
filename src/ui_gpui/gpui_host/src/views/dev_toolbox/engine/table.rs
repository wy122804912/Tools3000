//! JSON records / quoted CSV / spreadsheet TSV. Never parse IDs as floats.
use super::{json, Options};
use crate::i18n::tr_zh_str;

pub(in super::super) fn labels(template: &str, values: &[&dyn std::fmt::Display]) -> String {
    let text = tr_zh_str(template);
    let mut parts = text.split("{}");
    let mut result = parts.next().unwrap_or_default().to_owned();
    for (value, suffix) in values.iter().zip(parts) {
        result.push_str(&value.to_string());
        result.push_str(suffix);
    }
    result
}
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

const MAX_CELLS: usize = 500_000;
const MAX_OUT: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Csv,
    Excel,
    Sql,
    Column(usize),
}

#[derive(Debug)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<Option<Cell>>>,
    pub total: usize,
    pub source: String,
}

#[derive(Debug)]
pub struct Cell {
    pub text: String,
    quoted: bool,
}

fn string(text: &str) -> Result<String, String> {
    serde_json::from_str(text).map_err(|e| e.to_string())
}

// Split validated compact JSON only at the requested nesting level.
// Keeping raw tokens preserves source key order and arbitrary numeric precision.
fn parts(s: &str, sep: u8) -> impl Iterator<Item = &str> {
    let mut depth = 0;
    let mut inside = false;
    let mut escaped = false;
    let mut start = 0;
    s.bytes()
        .chain([sep])
        .enumerate()
        .filter_map(move |(i, b)| {
            if escaped {
                escaped = false;
            } else if inside && b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                inside = !inside;
            } else if !inside {
                match b {
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => depth -= 1,
                    _ if depth == 0 && b == sep && !s.is_empty() => {
                        let token = &s[start..i];
                        start = i + 1;
                        return Some(token);
                    }
                    _ => {}
                }
            }
            None
        })
}

fn fields(obj: &str) -> Result<Vec<(String, &str)>, String> {
    if !obj.starts_with('{') {
        return Err("需要 JSON 对象数组，每行一个对象".into());
    }
    let mut keys = HashSet::new();
    let mut result = Vec::new();
    for pair in parts(&obj[1..obj.len() - 1], b',') {
        let mut split = parts(pair, b':');
        let key = string(split.next().ok_or("缺少字段")?)?;
        if !keys.insert(key.clone()) {
            return Err(tr_zh_str("重复字段 {key}，请先调整").replace("{key}", &key));
        }
        result.push((key, split.next().ok_or("缺少值")?));
    }
    Ok(result)
}

fn records(raw: &str) -> Result<Table, String> {
    let compact = json::format(
        raw,
        Options {
            pretty: false,
            ..Default::default()
        },
    )
    .map_err(|e| format!("{} ({}:{})", e.message, e.line, e.column))?;
    let mut data = compact.as_str();
    let mut source = "JSON".to_string();
    // Unwrap common API responses. Never silently discard sibling fields on export.
    if data.starts_with('{') {
        for _ in 0..3 {
            let items = fields(data)?;
            let Some((name, nested)) = ["records", "rows", "items", "list", "data", "result"]
                .iter()
                .find_map(|k| {
                    items
                        .iter()
                        .find(|(name, v)| name == k && (v.starts_with("[{") || v.starts_with('{')))
                })
            else {
                break;
            };
            source.push('.');
            source.push_str(name);
            data = nested;
            if data.starts_with('[') {
                break;
            }
        }
        if !data.starts_with('[') {
            data = &compact;
            source = "JSON".into();
        }
    }
    let mut table = Table {
        headers: vec![],
        rows: vec![],
        total: 0,
        source,
    };
    let mut indices = HashMap::new();
    let mut push = |obj: &str| -> Result<(), String> {
        let mut row = vec![];
        if (table.rows.len() + 1) * table.headers.len().max(1) > MAX_CELLS {
            return Err("表格超过 50 万个单元格".into());
        }
        for (name, value) in fields(obj)? {
            let i = *indices.entry(name.clone()).or_insert_with(|| {
                table.headers.push(name);
                table.headers.len() - 1
            });
            if (table.rows.len() + 1) * table.headers.len() > MAX_CELLS {
                return Err("表格超过 50 万个单元格".into());
            }
            if i >= row.len() {
                row.resize_with(i + 1, || None);
            }
            let quoted = value.starts_with('"');
            row[i] = Some(Cell {
                text: if quoted { string(value)? } else { value.into() },
                quoted,
            });
        }
        table.rows.push(row);
        Ok(())
    };
    if data.starts_with('[') {
        for obj in parts(&data[1..data.len() - 1], b',') {
            push(obj)?;
        }
    } else {
        push(data)?;
    }
    Ok(table)
}

fn delimited(raw: &str) -> Result<Table, String> {
    let mut table = Table {
        headers: vec![],
        rows: vec![],
        total: 0,
        source: String::new(),
    };
    let mut sep = None;
    let mut chars = raw.chars().peekable();
    while chars.peek().is_some() {
        let mut row = Vec::new();
        loop {
            let mut text = String::new();
            if chars.next_if_eq(&'"').is_some() {
                loop {
                    match chars.next() {
                        None => {
                            return Err(labels(
                                "第 {} 条记录引号未闭合",
                                &[&(table.rows.len() + 1)],
                            ))
                        }
                        Some('"') if chars.next_if_eq(&'"').is_none() => break,
                        Some(c) => text.push(c),
                    }
                }
            } else {
                while let Some(&c) = chars.peek() {
                    if matches!(c, '\r' | '\n') || sep.map_or(matches!(c, ',' | '\t'), |s| s == c) {
                        break;
                    }
                    text.push(c);
                    chars.next();
                }
            }
            row.push(text);
            if row.len() * (table.rows.len() + 1) > MAX_CELLS {
                return Err("表格超过 50 万个单元格".into());
            }
            match chars.next() {
                Some('\r') => {
                    chars.next_if_eq(&'\n');
                    break;
                }
                Some('\n') | None => break,
                Some(c @ (',' | '\t')) if *sep.get_or_insert(c) == c => (),
                _ => return Err("引号后应为分隔符或换行".into()),
            }
        }
        if row.len() == 1 && row[0].is_empty() && table.headers.len() != 1 {
            continue;
        }
        if table.headers.is_empty() {
            if row.iter().any(|s| s.trim().is_empty())
                || row.iter().collect::<HashSet<_>>().len() != row.len()
            {
                return Err("首行需要非空且唯一的列名".into());
            }
            table.headers = row;
        } else {
            if row.len() != table.headers.len() {
                return Err(labels(
                    "第 {} 条数据有 {} 列，应为 {} 列",
                    &[&(table.rows.len() + 1), &row.len(), &table.headers.len()],
                ));
            }
            table.rows.push(
                row.into_iter()
                    .map(|text| Some(Cell { text, quoted: true }))
                    .collect(),
            );
        }
    }
    table.source = if sep == Some('\t') { "TSV" } else { "CSV" }.into();
    Ok(table)
}

fn csv(out: &mut String, text: &str, sep: char) {
    if text.contains([sep, '"', '\r', '\n']) {
        out.push('"');
        out.push_str(&text.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(text);
    }
}

impl Table {
    pub fn parse(raw: &str, filter: &str) -> Result<Self, String> {
        if raw.len() > 10 * 1024 * 1024 {
            return Err("输入超过 10 MiB".into());
        }
        let raw = raw.trim_start_matches('\u{feff}');
        let mut table = if raw.trim_start().starts_with(['[', '{']) {
            records(raw)?
        } else {
            delimited(raw)?
        };
        if table.headers.is_empty() {
            return Err("没有可展示的字段".into());
        }
        table.total = table.rows.len();
        if !filter.is_empty() {
            let query = filter.to_lowercase();
            table.rows.retain(|r| {
                r.iter()
                    .flatten()
                    .any(|c| c.text.to_lowercase().contains(&query))
            });
        }
        Ok(table)
    }

    pub fn stats(&self, col: usize) -> String {
        let mut sum = 0.;
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        let mut n = 0;
        for v in self
            .rows
            .iter()
            .filter_map(|r| r.get(col)?.as_ref()?.text.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
        {
            sum += v;
            min = min.min(v);
            max = max.max(v);
            n += 1;
        }
        if n == 0 {
            return tr_zh_str("无数值");
        }
        tr_zh_str("数值 {n}   合计 ≈ {sum}   平均 ≈ {}   最小 {min}   最大 {max}")
            .replace("{n}", &n.to_string())
            .replace("{sum}", &sum.to_string())
            .replace("{}", &(sum / n as f64).to_string())
            .replace("{min}", &min.to_string())
            .replace("{max}", &max.to_string())
    }

    pub fn workbook(&self) -> Result<Vec<u8>, rust_xlsxwriter::XlsxError> {
        use rust_xlsxwriter::{Format as Style, Workbook};
        let mut book = Workbook::new();
        let sheet = book.add_worksheet();
        let heading = Style::new().set_bold().set_background_color(0xDDEBF7u32);
        sheet.set_freeze_panes(1, 0)?;
        for (i, name) in self.headers.iter().enumerate() {
            // Excel rejects the first column past XFD before the u16 cast can wrap.
            sheet.write_string_with_format(0, i as u16, name, &heading)?;
            sheet.set_column_width(i as u16, 20)?;
        }
        for (row, cells) in self.rows.iter().enumerate() {
            for (col, cell) in cells.iter().enumerate() {
                let Some(cell) = cell else { continue };
                let r = row as u32 + 1;
                let c = col as u16;
                let text = cell.text.as_str();
                // Keep large IDs exact. Never interpret strings as Excel formulas.
                let numeric = (!cell.quoted
                    && text.chars().filter(char::is_ascii_digit).count() <= 15)
                    .then(|| text.parse::<f64>().ok())
                    .flatten()
                    .filter(|n| n.is_finite());
                if let Some(n) = numeric {
                    sheet.write_number(r, c, n)?;
                } else if !cell.quoted && matches!(text, "true" | "false") {
                    sheet.write_boolean(r, c, text == "true")?;
                } else if cell.quoted || text != "null" {
                    sheet.write_string(r, c, text)?;
                }
            }
        }
        sheet.autofilter(
            0,
            0,
            self.rows.len() as u32,
            (self.headers.len() - 1) as u16,
        )?;
        book.save_to_buffer()
    }

    pub fn render(&self, fmt: Format, name: &str) -> Result<String, String> {
        let mut out = String::new();
        let sep = if fmt == Format::Csv { ',' } else { '\t' };
        let headings: Vec<_> = self
            .headers
            .iter()
            .map(|key| match fmt {
                Format::Sql => format!("`{}`", key.replace('`', "``")),
                Format::Json => serde_json::to_string(key).unwrap(),
                _ => key.clone(),
            })
            .collect();
        match fmt {
            Format::Sql => {
                if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                    return Err("请输入表名，仅限字母、数字和下划线".into());
                }
                if self.rows.is_empty() {
                    return Err("没有可导出的数据".into());
                }
                write!(
                    out,
                    "INSERT INTO `{name}` ({}) VALUES\n",
                    headings.join(", ")
                )
                .unwrap();
            }
            Format::Json => out.push('['),
            Format::Csv | Format::Excel => {
                for (i, k) in headings.iter().enumerate() {
                    if i > 0 {
                        out.push(sep)
                    }
                    csv(&mut out, k, sep);
                }
            }
            _ => (),
        }
        for (idx, row) in self.rows.iter().enumerate() {
            match fmt {
                Format::Column(c) => {
                    if idx > 0 {
                        out.push('\n')
                    }
                    if let Some(Some(cell)) = row.get(c) {
                        out.push_str(&cell.text);
                    }
                    continue;
                }
                Format::Json => {
                    if idx > 0 {
                        out.push(',')
                    }
                    out.push_str("\n  {");
                }
                Format::Sql => {
                    if idx > 0 {
                        out.push_str(",\n")
                    }
                    out.push('(');
                }
                _ => out.push_str("\r\n"),
            }
            let mut first = true;
            for (i, key) in headings.iter().enumerate() {
                if out.len() > MAX_OUT {
                    return Err("转换结果超过 32 MiB".into());
                }
                let cell = row.get(i).and_then(Option::as_ref);
                if fmt == Format::Json && cell.is_none() {
                    continue;
                }
                if !first {
                    if matches!(fmt, Format::Json | Format::Sql) {
                        out.push_str(", ")
                    } else {
                        out.push(sep)
                    }
                }
                first = false;
                let Some(cell) = cell else {
                    if fmt == Format::Sql {
                        out.push_str("NULL")
                    }
                    continue;
                };
                let v = &cell.text;
                match fmt {
                    Format::Json => {
                        out.push_str(key);
                        out.push_str(": ");
                        if cell.quoted {
                            out.push_str(&serde_json::to_string(v).unwrap())
                        } else {
                            out.push_str(v)
                        }
                    }
                    Format::Sql => {
                        if !cell.quoted && !v.starts_with(['[', '{']) {
                            out.push_str(v)
                        } else if v.contains(['\\', '\0']) {
                            // MySQL-safe across NO_BACKSLASH_ESCAPES settings.
                            out.push_str("CONVERT(X'");
                            for byte in v.as_bytes() {
                                write!(out, "{byte:02X}").unwrap()
                            }
                            out.push_str("' USING utf8mb4)");
                        } else {
                            out.push('\'');
                            out.push_str(&v.replace('\'', "''"));
                            out.push('\'');
                        }
                    }
                    _ => csv(&mut out, v, sep),
                }
            }
            match fmt {
                Format::Json => out.push('}'),
                Format::Sql => out.push(')'),
                _ => (),
            }
        }
        match fmt {
            Format::Json => out.push_str("\n]"),
            Format::Sql => out.push(';'),
            _ => (),
        }
        if out.len() > MAX_OUT {
            return Err("转换结果超过 32 MiB".into());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_preserves_numbers_nested_objects_and_order() {
        let t = Table::parse(
            r#"{"data":{"records":[{"z":12345678901234567890123,"a":{"v":"x,y:z"}},{"a":null}]}}"#,
            "",
        )
        .unwrap();
        assert_eq!(t.headers, ["z", "a"]);
        assert_eq!(t.source, "JSON.data.records");
        assert_eq!(
            t.render(Format::Json, "").unwrap(),
            "[\n  {\"z\": 12345678901234567890123, \"a\": {\"v\":\"x,y:z\"}},\n  {\"a\": null}\n]"
        );
    }
    #[test]
    fn table_quoted_csv_round_trip_and_excel() {
        let t = Table::parse("id,name\r\n001,\"a,\"\"b\"\"\nc\"\r\n", "").unwrap();
        let t2 = Table::parse(&t.render(Format::Excel, "").unwrap(), "").unwrap();
        assert_eq!(
            t2.render(Format::Csv, "").unwrap(),
            "id,name\r\n001,\"a,\"\"b\"\"\nc\""
        );
        assert_eq!(t2.render(Format::Column(0), "").unwrap(), "001");
    }
    #[test]
    fn table_xlsx_handles_ids_and_untrusted_strings() {
        let table = Table::parse(
            r#"[{"id":12345678901234567890,"code":"001","note":"=1+1","amount":1.25}]"#,
            "",
        )
        .unwrap();
        let data = table.workbook().unwrap();
        assert!(data.starts_with(b"PK"));
        assert!(data.windows(24).any(|s| s == b"xl/worksheets/sheet1.xml"));
    }

    #[test]
    fn table_filter_and_errors() {
        let t = Table::parse("id\tname\n1\tO'Neil\n2\t张三", "neil").unwrap();
        assert_eq!(t.rows.len(), 1);
        assert_eq!(t.total, 2);
        assert!(t.render(Format::Sql, "user").unwrap().contains("'O''Neil'"));
        assert!(t.render(Format::Sql, "bad;").is_err());
        for input in ["a,b\n1", "a,a\n1,2", "a\n\"bad", r#"[{"a":1,"a":2}]"#] {
            assert!(Table::parse(input, "").is_err());
        }
    }
}

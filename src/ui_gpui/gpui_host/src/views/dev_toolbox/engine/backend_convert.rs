//! Backend format conversions: PHP serialize/print_r/var_dump, Java Lombok toString,
//! URL query -> JSON, JSON <-> YAML <-> .properties, and batch naming-case conversion.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConvertMode {
    #[default]
    AutoToJson,
    PhpSerializeToJson,
    PhpDumpToJson,
    JavaToStringToJson,
    UrlQueryToJson,
    JsonToYaml,
    YamlToJson,
    JsonToProperties,
    PropertiesToJson,
    YamlToProperties,
    PropertiesToYaml,
    ToSnakeCase,
    ToCamelCase,
    ToPascalCase,
    ToUpperSnakeCase,
    ToKebabCase,
}

impl ConvertMode {
    pub const ALL: [ConvertMode; 16] = [
        Self::AutoToJson,
        Self::PhpSerializeToJson,
        Self::PhpDumpToJson,
        Self::JavaToStringToJson,
        Self::UrlQueryToJson,
        Self::JsonToYaml,
        Self::YamlToJson,
        Self::JsonToProperties,
        Self::PropertiesToJson,
        Self::YamlToProperties,
        Self::PropertiesToYaml,
        Self::ToSnakeCase,
        Self::ToCamelCase,
        Self::ToPascalCase,
        Self::ToUpperSnakeCase,
        Self::ToKebabCase,
    ];

    pub fn short_label(self) -> &'static str {
        match self {
            Self::AutoToJson => "Auto→JSON",
            Self::PhpSerializeToJson => "PHP ser→JSON",
            Self::PhpDumpToJson => "var_dump→JSON",
            Self::JavaToStringToJson => "Lombok→JSON",
            Self::UrlQueryToJson => "Query→JSON",
            Self::JsonToYaml => "JSON→YAML",
            Self::YamlToJson => "YAML→JSON",
            Self::JsonToProperties => "JSON→.props",
            Self::PropertiesToJson => ".props→JSON",
            Self::YamlToProperties => "YAML→.props",
            Self::PropertiesToYaml => ".props→YAML",
            Self::ToSnakeCase => "snake_case",
            Self::ToCamelCase => "camelCase",
            Self::ToPascalCase => "PascalCase",
            Self::ToUpperSnakeCase => "UPPER_SNAKE",
            Self::ToKebabCase => "kebab-case",
        }
    }
}

pub fn convert(input: &str, mode: ConvertMode) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Input is empty".to_string());
    }
    match mode {
        ConvertMode::AutoToJson => auto_to_json(trimmed),
        ConvertMode::PhpSerializeToJson => {
            let v = parse_php_serialize(trimmed)?;
            pretty_json(&v)
        }
        ConvertMode::PhpDumpToJson => {
            let v = parse_php_dump(trimmed)?;
            pretty_json(&v)
        }
        ConvertMode::JavaToStringToJson => {
            let v = parse_java_tostring(trimmed)?;
            pretty_json(&v)
        }
        ConvertMode::UrlQueryToJson => {
            let v = parse_url_query_json(trimmed)?;
            pretty_json(&v)
        }
        ConvertMode::JsonToYaml => {
            let v: Value = serde_json::from_str(trimmed).map_err(|e| format!("Invalid JSON: {e}"))?;
            Ok(json_to_yaml(&v, 0))
        }
        ConvertMode::YamlToJson => {
            let v = parse_yaml(trimmed)?;
            pretty_json(&v)
        }
        ConvertMode::JsonToProperties => {
            let v: Value = serde_json::from_str(trimmed).map_err(|e| format!("Invalid JSON: {e}"))?;
            Ok(json_to_properties(&v))
        }
        ConvertMode::PropertiesToJson => {
            let v = parse_properties(trimmed);
            pretty_json(&v)
        }
        ConvertMode::YamlToProperties => {
            let v = parse_yaml(trimmed)?;
            Ok(json_to_properties(&v))
        }
        ConvertMode::PropertiesToYaml => {
            let v = parse_properties(trimmed);
            Ok(json_to_yaml(&v, 0))
        }
        ConvertMode::ToSnakeCase => Ok(transform_identifiers(input, NamingCase::Snake)),
        ConvertMode::ToCamelCase => Ok(transform_identifiers(input, NamingCase::Camel)),
        ConvertMode::ToPascalCase => Ok(transform_identifiers(input, NamingCase::Pascal)),
        ConvertMode::ToUpperSnakeCase => Ok(transform_identifiers(input, NamingCase::UpperSnake)),
        ConvertMode::ToKebabCase => Ok(transform_identifiers(input, NamingCase::Kebab)),
    }
}

fn pretty_json(v: &Value) -> Result<String, String> {
    serde_json::to_string_pretty(v).map_err(|e| e.to_string())
}

fn auto_to_json(trimmed: &str) -> Result<String, String> {
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return pretty_json(&v);
    }
    if trimmed.starts_with("a:")
        || trimmed.starts_with("O:")
        || trimmed.starts_with("s:")
        || trimmed.starts_with("i:")
        || trimmed.starts_with("b:")
        || trimmed.starts_with("d:")
        || trimmed == "N;"
    {
        if let Ok(v) = parse_php_serialize(trimmed) {
            return pretty_json(&v);
        }
    }
    if trimmed.contains("=>") && (trimmed.contains("array(") || trimmed.contains("Array") || trimmed.contains('[')) {
        if let Ok(v) = parse_php_dump(trimmed) {
            return pretty_json(&v);
        }
    }
    if let (Some(lp), true) = (trimmed.find('('), trimmed.ends_with(')')) {
        if lp > 0 && trimmed[..lp].chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
            if let Ok(v) = parse_java_tostring(trimmed) {
                return pretty_json(&v);
            }
        }
    }
    if trimmed.contains('=') && (trimmed.contains('&') || trimmed.contains('?')) && !trimmed.contains('\n') {
        if let Ok(v) = parse_url_query_json(trimmed) {
            return pretty_json(&v);
        }
    }
    Err("Unrecognized format; pick a specific conversion mode".to_string())
}

// ── PHP serialize parser ─────────────────────────────────────────────────────
struct PhpSer<'a> {
    s: &'a [u8],
    pos: usize,
}

impl<'a> PhpSer<'a> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.pos).copied()
    }
    fn expect(&mut self, b: u8) -> Result<(), String> {
        if self.peek() == Some(b) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("PHP serialize syntax error at byte {}", self.pos))
        }
    }
    fn read_until(&mut self, delim: u8) -> Result<&'a str, String> {
        let start = self.pos;
        while self.pos < self.s.len() && self.s[self.pos] != delim {
            self.pos += 1;
        }
        if self.pos >= self.s.len() {
            return Err("Unexpected end of PHP serialize input".to_string());
        }
        let slice = std::str::from_utf8(&self.s[start..self.pos])
            .map_err(|_| "Invalid UTF-8 in PHP serialize".to_string())?;
        self.pos += 1;
        Ok(slice)
    }
    fn parse_string_body(&mut self) -> Result<String, String> {
        let len: usize = self
            .read_until(b':')?
            .parse()
            .map_err(|_| "Invalid PHP string length".to_string())?;
        self.expect(b'"')?;
        let end = self
            .pos
            .checked_add(len)
            .filter(|&e| e <= self.s.len())
            .ok_or_else(|| "PHP string length out of range".to_string())?;
        let text = String::from_utf8_lossy(&self.s[self.pos..end]).into_owned();
        self.pos = end;
        self.expect(b'"')?;
        Ok(text)
    }
    fn parse_value(&mut self) -> Result<Value, String> {
        let tag = self.peek().ok_or_else(|| "Unexpected EOF".to_string())?;
        self.pos += 1;
        match tag {
            b'N' => {
                self.expect(b';')?;
                Ok(Value::Null)
            }
            b'b' => {
                self.expect(b':')?;
                let v = self.read_until(b';')?;
                Ok(Value::Bool(v != "0"))
            }
            b'i' => {
                self.expect(b':')?;
                let v: i64 = self
                    .read_until(b';')?
                    .parse()
                    .map_err(|_| "Invalid PHP integer".to_string())?;
                Ok(Value::Number(Number::from(v)))
            }
            b'd' => {
                self.expect(b':')?;
                let f: f64 = self
                    .read_until(b';')?
                    .parse()
                    .map_err(|_| "Invalid PHP float".to_string())?;
                Ok(Number::from_f64(f).map_or(Value::Null, Value::Number))
            }
            b's' => {
                self.expect(b':')?;
                let text = self.parse_string_body()?;
                self.expect(b';')?;
                Ok(Value::String(text))
            }
            b'a' => {
                self.expect(b':')?;
                self.parse_kv_block()
            }
            b'O' => {
                self.expect(b':')?;
                let _class_name = self.parse_string_body()?;
                self.expect(b':')?;
                self.parse_kv_block()
            }
            other => Err(format!("Unsupported PHP serialize type '{}'", other as char)),
        }
    }
    fn parse_kv_block(&mut self) -> Result<Value, String> {
        let count: usize = self
            .read_until(b':')?
            .parse()
            .map_err(|_| "Invalid PHP array count".to_string())?;
        self.expect(b'{')?;
        let mut entries: Vec<(Value, Value)> = Vec::with_capacity(count.min(4096));
        for _ in 0..count {
            let k = self.parse_value()?;
            let v = self.parse_value()?;
            entries.push((k, v));
        }
        self.expect(b'}')?;
        let is_list = entries
            .iter()
            .enumerate()
            .all(|(idx, (k, _))| k.as_u64() == Some(idx as u64));
        if is_list {
            Ok(Value::Array(entries.into_iter().map(|(_, v)| v).collect()))
        } else {
            let mut map = Map::new();
            for (k, v) in entries {
                let key = match k {
                    Value::String(s) => s.trim_start_matches('\0').to_string(),
                    other => other.to_string(),
                };
                map.insert(key, v);
            }
            Ok(Value::Object(map))
        }
    }
}

pub fn parse_php_serialize(input: &str) -> Result<Value, String> {
    let mut parser = PhpSer {
        s: input.trim().as_bytes(),
        pos: 0,
    };
    parser.parse_value()
}

// ── PHP var_dump / print_r / array() parser ──────────────────────────────────
pub fn parse_php_dump(input: &str) -> Result<Value, String> {
    let mut map = Map::new();
    for line in input.lines() {
        let t = line.trim();
        if let Some((raw_k, raw_v)) = t.split_once("=>") {
            let k = raw_k
                .trim()
                .trim_matches(|c| c == '[' || c == ']' || c == '\'' || c == '"')
                .to_string();
            let v = parse_php_scalar(raw_v.trim().trim_end_matches(','));
            if !k.is_empty() && !raw_v.trim().starts_with("array(") && raw_v.trim() != "Array" {
                map.insert(k, v);
            }
        }
    }
    if map.is_empty() {
        return Err("No PHP key => value entries found".to_string());
    }
    Ok(Value::Object(map))
}

fn parse_php_scalar(raw: &str) -> Value {
    if raw.eq_ignore_ascii_case("null") {
        return Value::Null;
    }
    if let Some(rest) = raw.strip_prefix("int(").and_then(|s| s.strip_suffix(')')) {
        if let Ok(n) = rest.parse::<i64>() {
            return Value::Number(Number::from(n));
        }
    }
    if let Some(rest) = raw.strip_prefix("float(").and_then(|s| s.strip_suffix(')')) {
        if let Ok(f) = rest.parse::<f64>() {
            return Number::from_f64(f).map_or(Value::Null, Value::Number);
        }
    }
    if let Some(rest) = raw.strip_prefix("bool(").and_then(|s| s.strip_suffix(')')) {
        return Value::Bool(rest.eq_ignore_ascii_case("true"));
    }
    if raw.starts_with("string(") {
        if let Some(q1) = raw.find('"') {
            if let Some(q2) = raw.rfind('"') {
                if q2 > q1 {
                    return Value::String(raw[q1 + 1..q2].to_string());
                }
            }
        }
    }
    parse_loose_scalar(raw.trim_matches(|c| c == '\'' || c == '"'))
}

// ── Java Lombok toString() parser ────────────────────────────────────────────
pub fn parse_java_tostring(input: &str) -> Result<Value, String> {
    let trimmed = input.trim();
    let (v, _) = parse_java_node(trimmed)?;
    Ok(v)
}

fn parse_java_node(s: &str) -> Result<(Value, usize), String> {
    let t = s.trim_start();
    let lead = s.len() - t.len();
    if t.starts_with('[') {
        let (arr, used) = parse_java_list(t)?;
        return Ok((arr, lead + used));
    }
    if let Some(lp) = t.find('(') {
        let before = &t[..lp];
        if !before.is_empty()
            && !before.contains(',')
            && !before.contains('=')
            && before.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        {
            let mut map = Map::new();
            let mut idx = lp + 1;
            let bytes = t.as_bytes();
            while idx < bytes.len() {
                while idx < bytes.len() && (bytes[idx].is_ascii_whitespace() || bytes[idx] == b',') {
                    idx += 1;
                }
                if idx < bytes.len() && bytes[idx] == b')' {
                    idx += 1;
                    break;
                }
                let eq_rel = t[idx..].find('=').ok_or_else(|| "Expected '=' in Lombok toString".to_string())?;
                let key = t[idx..idx + eq_rel].trim().to_string();
                idx += eq_rel + 1;
                while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
                    idx += 1;
                }
                let val_slice = &t[idx..];
                let (val, consumed) = parse_java_value(val_slice)?;
                map.insert(key, val);
                idx += consumed;
            }
            return Ok((Value::Object(map), lead + idx));
        }
    }
    let (val, consumed) = parse_java_value(t)?;
    Ok((val, lead + consumed))
}

fn parse_java_list(t: &str) -> Result<(Value, usize), String> {
    let bytes = t.as_bytes();
    let mut idx = 1usize; // skip '['
    let mut out = Vec::new();
    while idx < bytes.len() {
        while idx < bytes.len() && (bytes[idx].is_ascii_whitespace() || bytes[idx] == b',') {
            idx += 1;
        }
        if idx < bytes.len() && bytes[idx] == b']' {
            idx += 1;
            break;
        }
        let (v, used) = parse_java_value(&t[idx..])?;
        out.push(v);
        idx += used;
    }
    Ok((Value::Array(out), idx))
}

fn parse_java_value(t: &str) -> Result<(Value, usize), String> {
    if t.starts_with('[') {
        return parse_java_list(t);
    }
    let mut depth_paren = 0usize;
    let mut depth_brack = 0usize;
    let mut has_nested_paren = false;
    for (i, ch) in t.char_indices() {
        match ch {
            '(' => {
                depth_paren += 1;
                has_nested_paren = true;
            }
            ')' => {
                if depth_paren == 0 && depth_brack == 0 {
                    let raw = t[..i].trim();
                    if has_nested_paren {
                        let (v, _) = parse_java_node(raw)?;
                        return Ok((v, i));
                    }
                    return Ok((parse_loose_scalar(raw), i));
                }
                depth_paren = depth_paren.saturating_sub(1);
                if depth_paren == 0 && depth_brack == 0 && has_nested_paren {
                    let raw = &t[..=i];
                    let (v, _) = parse_java_node(raw)?;
                    return Ok((v, i + 1));
                }
            }
            '[' => depth_brack += 1,
            ']' => {
                if depth_brack == 0 && depth_paren == 0 {
                    return Ok((parse_loose_scalar(t[..i].trim()), i));
                }
                depth_brack = depth_brack.saturating_sub(1);
            }
            ',' if depth_paren == 0 && depth_brack == 0 => {
                let raw = t[..i].trim();
                return Ok((parse_loose_scalar(raw), i));
            }
            _ => {}
        }
    }
    Ok((parse_loose_scalar(t.trim()), t.len()))
}

fn parse_loose_scalar(raw: &str) -> Value {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("null") {
        Value::Null
    } else if s.eq_ignore_ascii_case("true") {
        Value::Bool(true)
    } else if s.eq_ignore_ascii_case("false") {
        Value::Bool(false)
    } else if let Ok(n) = s.parse::<i64>() {
        Value::Number(Number::from(n))
    } else if let Ok(f) = s.parse::<f64>() {
        Number::from_f64(f).map_or_else(|| Value::String(s.to_string()), Value::Number)
    } else {
        let unq = if (s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')) {
            if s.len() >= 2 { &s[1..s.len() - 1] } else { s }
        } else {
            s
        };
        Value::String(unq.to_string())
    }
}

// ── URL Query -> JSON ────────────────────────────────────────────────────────
pub fn parse_url_query_json(input: &str) -> Result<Value, String> {
    let q = input
        .find('?')
        .map_or(input, |i| &input[i + 1..])
        .split('#')
        .next()
        .unwrap_or(input);
    let mut map = Map::new();
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let dk = percent_encoding::percent_decode_str(&k.replace('+', " "))
            .decode_utf8_lossy()
            .into_owned();
        let dv = percent_encoding::percent_decode_str(&v.replace('+', " "))
            .decode_utf8_lossy()
            .into_owned();
        map.insert(dk, Value::String(dv));
    }
    if map.is_empty() {
        return Err("No query parameters found".to_string());
    }
    Ok(Value::Object(map))
}

// ── JSON <-> YAML ────────────────────────────────────────────────────────────
pub fn json_to_yaml(value: &Value, indent: usize) -> String {
    let pad = "  ".repeat(indent);
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => format_yaml_string(s),
        Value::Array(arr) if arr.is_empty() => "[]".to_string(),
        Value::Array(arr) => arr
            .iter()
            .map(|item| match item {
                Value::Object(_) | Value::Array(_) => {
                    let sub = json_to_yaml(item, indent + 1);
                    let trimmed = sub.trim_start();
                    format!("{pad}- {trimmed}")
                }
                _ => format!("{pad}- {}", json_to_yaml(item, 0)),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(map) if map.is_empty() => "{}".to_string(),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| match v {
                Value::Object(m) if !m.is_empty() => {
                    format!("{pad}{k}:\n{}", json_to_yaml(v, indent + 1))
                }
                Value::Array(a) if !a.is_empty() => {
                    format!("{pad}{k}:\n{}", json_to_yaml(v, indent + 1))
                }
                _ => format!("{pad}{k}: {}", json_to_yaml(v, 0)),
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn format_yaml_string(s: &str) -> String {
    let needs_quote = s.is_empty()
        || s.contains(':')
        || s.contains('#')
        || s.contains('\n')
        || s.starts_with(' ')
        || s.ends_with(' ')
        || matches!(s, "true" | "false" | "null" | "~")
        || s.parse::<f64>().is_ok();
    if needs_quote {
        serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
    } else {
        s.to_string()
    }
}

pub fn parse_yaml(input: &str) -> Result<Value, String> {
    let lines: Vec<(usize, &str)> = input
        .lines()
        .filter_map(|line| {
            let stripped = line.trim_end();
            let trimmed = stripped.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                None
            } else {
                Some((stripped.len() - trimmed.len(), trimmed))
            }
        })
        .collect();
    if lines.is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let (v, _) = parse_yaml_block(&lines, 0, lines[0].0);
    Ok(v)
}

fn parse_yaml_block(lines: &[(usize, &str)], start: usize, base_indent: usize) -> (Value, usize) {
    if start >= lines.len() {
        return (Value::Null, start);
    }
    if lines[start].1.starts_with("- ") {
        let mut arr = Vec::new();
        let mut i = start;
        while i < lines.len() && lines[i].0 == base_indent && lines[i].1.starts_with("- ") {
            let rest = lines[i].1[2..].trim();
            if rest.is_empty() && i + 1 < lines.len() && lines[i + 1].0 > base_indent {
                let (child, next_i) = parse_yaml_block(lines, i + 1, lines[i + 1].0);
                arr.push(child);
                i = next_i;
            } else {
                arr.push(parse_loose_scalar(rest));
                i += 1;
            }
        }
        (Value::Array(arr), i)
    } else {
        let mut map = Map::new();
        let mut i = start;
        while i < lines.len() && lines[i].0 == base_indent {
            let line = lines[i].1;
            if let Some((k, raw_v)) = line.split_once(':') {
                let key = k.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
                let val_str = raw_v.trim();
                if val_str.is_empty() && i + 1 < lines.len() && lines[i + 1].0 > base_indent {
                    let (child, next_i) = parse_yaml_block(lines, i + 1, lines[i + 1].0);
                    map.insert(key, child);
                    i = next_i;
                } else {
                    map.insert(key, parse_loose_scalar(val_str));
                    i += 1;
                }
            } else {
                i += 1;
            }
        }
        (Value::Object(map), i)
    }
}

// ── JSON <-> .properties ─────────────────────────────────────────────────────
pub fn json_to_properties(value: &Value) -> String {
    let mut lines = Vec::new();
    flatten_props(value, "", &mut lines);
    lines.join("\n")
}

fn flatten_props(v: &Value, prefix: &str, out: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                let p = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten_props(child, &p, out);
            }
        }
        Value::Array(arr) => {
            for (i, child) in arr.iter().enumerate() {
                let p = format!("{prefix}[{i}]");
                flatten_props(child, &p, out);
            }
        }
        Value::Null => out.push(format!("{prefix}=")),
        Value::Bool(b) => out.push(format!("{prefix}={b}")),
        Value::Number(n) => out.push(format!("{prefix}={n}")),
        Value::String(s) => out.push(format!("{prefix}={s}")),
    }
}

pub fn parse_properties(input: &str) -> Value {
    let mut root = BTreeMap::<String, Value>::new();
    for line in input.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with('!') {
            continue;
        }
        let split = t.find('=').or_else(|| t.find(':'));
        let Some(pos) = split else { continue };
        let key = t[..pos].trim();
        let val = t[pos + 1..].trim();
        if !key.is_empty() {
            insert_dotted(&mut root, key, parse_loose_scalar(val));
        }
    }
    let mut map = Map::new();
    for (k, v) in root {
        map.insert(k, v);
    }
    Value::Object(map)
}

fn insert_dotted(target: &mut BTreeMap<String, Value>, path: &str, val: Value) {
    if let Some((head, tail)) = path.split_once('.') {
        let entry = target
            .entry(head.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        if let Value::Object(map) = entry {
            let mut sub: BTreeMap<String, Value> = map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            insert_dotted(&mut sub, tail, val);
            map.clear();
            for (k, v) in sub {
                map.insert(k, v);
            }
        }
    } else {
        target.insert(path.to_string(), val);
    }
}

// ── Naming case conversion ───────────────────────────────────────────────────
#[derive(Clone, Copy)]
enum NamingCase {
    Snake,
    Camel,
    Pascal,
    UpperSnake,
    Kebab,
}

fn split_words(token: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = token.chars().collect();
    for i in 0..chars.len() {
        let c = chars[i];
        if c == '_' || c == '-' || c == ' ' {
            if !cur.is_empty() {
                words.push(cur.to_ascii_lowercase());
                cur.clear();
            }
            continue;
        }
        if i > 0 && c.is_ascii_uppercase() {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            if prev.is_ascii_lowercase() || prev.is_ascii_digit() || (prev.is_ascii_uppercase() && next_lower) {
                if !cur.is_empty() {
                    words.push(cur.to_ascii_lowercase());
                    cur.clear();
                }
            }
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        words.push(cur.to_ascii_lowercase());
    }
    words
}

fn format_words(words: &[String], case: NamingCase) -> String {
    if words.is_empty() {
        return String::new();
    }
    let cap = |w: &str| {
        let mut ch = w.chars();
        match ch.next() {
            Some(f) => format!("{}{}", f.to_ascii_uppercase(), ch.as_str()),
            None => String::new(),
        }
    };
    match case {
        NamingCase::Snake => words.join("_"),
        NamingCase::UpperSnake => words.iter().map(|w| w.to_ascii_uppercase()).collect::<Vec<_>>().join("_"),
        NamingCase::Kebab => words.join("-"),
        NamingCase::Pascal => words.iter().map(|w| cap(w)).collect::<Vec<_>>().join(""),
        NamingCase::Camel => {
            let mut out = words[0].clone();
            for w in &words[1..] {
                out.push_str(&cap(w));
            }
            out
        }
    }
}

fn transform_identifiers(input: &str, case: NamingCase) -> String {
    input
        .lines()
        .map(|line| {
            let t = line.trim();
            if t.is_empty() {
                String::new()
            } else {
                format_words(&split_words(t), case)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_php_serialize_to_json() {
        let ser = r#"a:3:{s:2:"id";i:42;s:4:"name";s:5:"alice";s:2:"ok";b:1;}"#;
        let out = convert(ser, ConvertMode::PhpSerializeToJson).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["id"], 42);
        assert_eq!(v["name"], "alice");
        assert_eq!(v["ok"], true);
    }

    #[test]
    fn converts_php_dump_and_java_lombok_to_json() {
        let dump = "array(2) {\n  [\"id\"]=> int(7)\n  [\"tag\"]=> string(3) \"vip\"\n}";
        let dv: Value = serde_json::from_str(&convert(dump, ConvertMode::PhpDumpToJson).unwrap()).unwrap();
        assert_eq!(dv["id"], 7);
        assert_eq!(dv["tag"], "vip");

        let lombok = "OrderDTO(id=101, paid=true, items=[a, b], user=User(name=bob))";
        let jv: Value = serde_json::from_str(&convert(lombok, ConvertMode::JavaToStringToJson).unwrap()).unwrap();
        assert_eq!(jv["id"], 101);
        assert_eq!(jv["paid"], true);
        assert_eq!(jv["items"][0], "a");
        assert_eq!(jv["user"]["name"], "bob");
    }

    #[test]
    fn converts_json_yaml_properties_and_naming_cases() {
        let json = r#"{"server":{"port":8080,"host":"localhost"}}"#;
        let yaml = convert(json, ConvertMode::JsonToYaml).unwrap();
        assert!(yaml.contains("port: 8080"));
        let back: Value = serde_json::from_str(&convert(&yaml, ConvertMode::YamlToJson).unwrap()).unwrap();
        assert_eq!(back["server"]["port"], 8080);

        let props = convert(json, ConvertMode::JsonToProperties).unwrap();
        assert!(props.contains("server.port=8080"));
        let pback: Value = serde_json::from_str(&convert(&props, ConvertMode::PropertiesToJson).unwrap()).unwrap();
        assert_eq!(pback["server"]["port"], 8080);

        assert_eq!(convert("orderItemId", ConvertMode::ToSnakeCase).unwrap(), "order_item_id");
        assert_eq!(convert("order_item_id", ConvertMode::ToCamelCase).unwrap(), "orderItemId");
        assert_eq!(convert("order_item_id", ConvertMode::ToPascalCase).unwrap(), "OrderItemId");
        assert_eq!(convert("orderItemId", ConvertMode::ToUpperSnakeCase).unwrap(), "ORDER_ITEM_ID");
        assert_eq!(convert("orderItemId", ConvertMode::ToKebabCase).unwrap(), "order-item-id");
    }
}

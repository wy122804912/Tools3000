use super::*;
use serde_json::Value;

#[derive(Serialize, Deserialize, Default)]
pub(super) struct Item {
    pub id: String,
    pub description: String,
    pub secret: String,
    #[serde(default)]
    pub category: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub totp: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub hidden: bool,
}
impl Drop for Item {
    fn drop(&mut self) {
        self.secret.zeroize();
        self.totp.zeroize();
    }
}
const BAD: &str = "导入文件格式无效。请使用 UTF-8 的 CSV 或 JSON 文件。";
const TITLE: &[&str] = &[
    "description",
    "title",
    "name",
    "label",
    "描述",
    "标题",
    "名称",
    "账号用途",
    "备注",
];
const SECRET: &[&str] = &[
    "secret",
    "password",
    "pass",
    "pwd",
    "login_password",
    "密码",
    "口令",
];
const USER: &[&str] = &[
    "username",
    "user",
    "account",
    "login_username",
    "用户名",
    "账号",
    "账户",
];
const URL: &[&str] = &["url", "uri", "website", "login_uri", "网址", "链接"];
const CATEGORY: &[&str] = &["category", "folder", "group", "tag", "分类", "分组", "标签"];
const PINNED: &[&str] = &["pinned", "favorite", "fav", "置顶", "收藏"];
const HIDDEN: &[&str] = &["hidden", "archived", "隐藏"];
const TOTP: &[&str] = &[
    "totp",
    "otp",
    "otpauth",
    "login_totp",
    "2fa",
    "mfa",
    "动态码",
    "二步验证",
];
fn flag(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "y" | "是"
    )
}
fn title(desc: &str, url: &str, user: &str) -> String {
    let mut base = desc.trim();
    if base.is_empty() {
        let authority = url
            .split_once("://")
            .map_or(url, |(_, x)| x)
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default();
        base = authority.rsplit('@').next().unwrap_or_default();
    }
    let user = user.trim();
    if base.is_empty() {
        user.to_owned()
    } else if !user.is_empty() && base != user {
        format!("{base} ({user})")
    } else {
        base.to_owned()
    }
}
fn item<'a>(get: impl Fn(&[&str]) -> &'a str) -> Item {
    let user = get(USER).trim();
    Item {
        id: String::new(),
        description: title(get(TITLE), get(URL), user),
        secret: get(SECRET).into(),
        category: get(CATEGORY).into(),
        username: user.into(),
        totp: get(TOTP).trim().into(),
        pinned: flag(get(PINNED)),
        hidden: flag(get(HIDDEN)),
    }
}
fn wipe(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(wipe),
        Value::Object(values) => values.values_mut().for_each(wipe),
        Value::String(v) => v.zeroize(),
        _ => (),
    }
}
fn json(text: &str) -> Result<Vec<Item>> {
    let mut doc: Value = serde_json::from_str(text).map_err(|_| BAD)?;
    let rows = doc
        .as_array()
        .or_else(|| doc["entries"].as_array())
        .or_else(|| doc["items"].as_array());
    let parsed = rows.filter(|r| r.len() <= 5000).map(|rows| {
        rows.iter()
            .map(|row| {
                let field = |keys: &[&str]| {
                    keys.iter()
                        .find_map(|k| match &row[*k] {
                            Value::String(s) if !s.is_empty() => Some(s.clone()),
                            Value::Bool(b) => Some(b.to_string()),
                            Value::Number(n) if n.is_i64() || n.is_u64() => Some(n.to_string()),
                            _ => None,
                        })
                        .unwrap_or_default()
                };
                let desc = if doc.get("entries").is_some() {
                    field(&[
                        "description",
                        "name",
                        "title",
                        "label",
                        "描述",
                        "标题",
                        "名称",
                        "账号用途",
                        "备注",
                    ])
                } else {
                    field(TITLE)
                };
                let hidden = flag(&field(HIDDEN));
                let user = field(USER);
                let mut out = Item {
                    id: String::new(),
                    description: title(&desc, &field(URL), &user),
                    category: field(CATEGORY),
                    username: user.trim().to_owned(),
                    totp: field(TOTP).trim().to_owned(),
                    secret: field(SECRET),
                    pinned: !hidden && flag(&field(PINNED)),
                    hidden,
                };
                if let Some(login) = row.get("login") {
                    let login_user = login["username"].as_str().unwrap_or_default().trim();
                    out.description = title(
                        row["name"].as_str().unwrap_or_default(),
                        login["uris"][0]["uri"].as_str().unwrap_or_default(),
                        login_user,
                    );
                    out.username = login_user.to_owned();
                    out.secret = login["password"].as_str().unwrap_or_default().to_owned();
                    if let Some(t) = login["totp"].as_str() {
                        out.totp = t.trim().to_owned();
                    }
                    out.category = doc["folders"]
                        .as_array()
                        .and_then(|folders| folders.iter().find(|f| f["id"] == row["folderId"]))
                        .and_then(|f| f["name"].as_str())
                        .unwrap_or_default()
                        .to_owned();
                }
                out
            })
            .collect()
    });
    wipe(&mut doc);
    parsed.ok_or(BAD)
}
fn parse(text: &str) -> Result<Vec<Item>> {
    let text = text.trim_start_matches('\u{feff}');
    if text.trim_start().starts_with(['[', '{']) {
        return json(text);
    }
    let mut csv = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let mut rows = csv.records();
    let first = rows.next().ok_or(BAD)?.map_err(|_| BAD)?;
    let header = first
        .iter()
        .any(|column| SECRET.contains(&column.trim().to_ascii_lowercase().as_str()));
    let mut result = Vec::new();
    let mut add = |row: &csv::StringRecord| -> Result<()> {
        if result.len() >= 5000 {
            return Err(BAD);
        }
        if header {
            result.push(item(|keys| {
                first
                    .iter()
                    .position(|c| keys.contains(&c.trim().to_ascii_lowercase().as_str()))
                    .and_then(|i| row.get(i))
                    .unwrap_or_default()
            }));
        } else {
            if row.len() != first.len() || !matches!(row.len(), 2 | 3) {
                return Err(BAD);
            }
            let mut out = Item::default();
            if row.len() == 3 {
                out.category = row[0].to_owned()
            }
            out.description = row[row.len() - 2].to_owned();
            out.secret = row[row.len() - 1].to_owned();
            result.push(out);
        }
        Ok(())
    };
    if !header {
        add(&first)?
    }
    for row in rows {
        add(&row.map_err(|_| BAD)?)?
    }
    Ok(result)
}
pub(super) fn load(path: &Path) -> Result<Vec<Item>> {
    auth::require()?;
    let bytes = read_file(path, 4 * 1024 * 1024)?;
    let items = parse(std::str::from_utf8(&bytes).map_err(|_| BAD)?)?;
    if items.is_empty() {
        return Err(BAD);
    }
    Ok(items)
}
fn category<'a>(row: &'a Item, fallback: &'a str) -> &'a str {
    if row.category.trim().is_empty() {
        fallback.trim()
    } else {
        row.category.trim()
    }
}
pub(super) fn preview(rows: &[Item], fallback: &str) -> Result<String> {
    let mut labels = Vec::new();
    let mut count = 0;
    for row in rows {
        let cat = category(row, fallback);
        if !valid(&row.description, cat, &row.secret) {
            continue;
        }
        count += 1;
        if !row.hidden && labels.len() < 5 {
            let label = if cat.is_empty() {
                row.description.clone()
            } else {
                format!("[{cat}] {}", row.description)
            };
            labels.push(label.chars().take(66).collect::<String>());
        }
    }
    if count == 0 {
        return Err("没有符合要求的记录。请核对描述、分类和密码列。");
    }
    let mut text = format!(
        "候选记录 {count} 条，异常 {} 条。重复记录将跳过。",
        rows.len() - count
    );
    if !fallback.is_empty() {
        text.push_str(&format!("\n未分类条目将归入「{fallback}」。"))
    }
    if !labels.is_empty() {
        text.push_str("\n\n预览（不显示隐藏项）\n");
        text.push_str(&labels.join("\n"))
    }
    text.push_str("\n\n确认导入？请妥善处理原明文文件。");
    Ok(text)
}
pub(super) fn merge(items: Vec<Item>, fallback: &str, strict: bool) -> Result<String> {
    change(|rows, key| {
        let mut seen = rows
            .iter()
            .map(|e| (e.description.clone(), e.match_tag.clone()))
            .collect::<HashSet<_>>();
        let mut added = Vec::new();
        let (mut duplicated, mut skipped) = (0, 0);
        for r in &items {
            let cat = category(r, fallback);
            if !valid(&r.description, cat, &r.secret) {
                skipped += 1;
                continue;
            }
            let match_tag = tag(key, &r.secret);
            if !seen.insert((r.description.clone(), match_tag.clone())) {
                duplicated += 1;
                continue;
            }
            if rows.len() + added.len() >= 5000 {
                skipped += 1;
                continue;
            }
            let username = r.username.trim();
            if !valid_username(username, &r.secret) {
                skipped += 1;
                continue;
            }
            let totp_encrypted = if r.totp.trim().is_empty() {
                String::new()
            } else {
                let Ok(clean_totp) = totp::validate_raw(&r.totp) else {
                    skipped += 1;
                    continue;
                };
                dpapi_protect_utf8(&clean_totp).map_err(|_| IO_ERROR)?
            };
            added.push(Entry {
                description: r.description.clone(),
                category: cat.to_owned(),
                username: username.to_owned(),
                totp_encrypted,
                pinned: r.pinned && !r.hidden,
                hidden: r.hidden,
                encrypted: dpapi_protect_utf8(&r.secret).map_err(|_| IO_ERROR)?,
                match_tag,
            });
        }
        if strict && skipped != 0 {
            return Err("备份包含不兼容条目或超出容量，未做任何改动。");
        }
        if added.is_empty() {
            return Err("没有可导入的新条目。");
        }
        let msg = format!(
            "新增 {} 条，重复 {duplicated} 条，无效 {skipped} 条。",
            added.len()
        );
        rows.splice(..0, added);
        Ok(msg)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_does_not_publish_hidden_or_invalid_rows() {
        let rows = parse(
            "描述,密码,隐藏\nnormal,fixture-a,0\nhidden,fixture-b,1\nraw-fixture-c,fixture-c,0",
        )
        .unwrap();
        let msg = preview(&rows, "工作").unwrap();
        assert!(msg.contains("[工作] normal"));
        assert!(!msg.contains("hidden") && !msg.contains("fixture"));
    }
    #[test]
    fn csv_and_json() {
        let row=parse(r#"{"entries":[{"name":"web","title":"other","password":"example-a","favorite":true}]}"#).unwrap();
        assert_eq!(row[0].description, "web");
        assert!(row[0].pinned);
        let row =
            parse(r#"[{"描述":"site","账号":123,"口令":"example-b","隐藏":true,"置顶":true}]"#)
                .unwrap();
        assert_eq!(row[0].description, "site (123)");
        assert!(row[0].hidden && !row[0].pinned);
        let csv = parse("分类,描述,密码,置顶\r\n工作,邮箱,\"demo,only\",是").unwrap();
        assert_eq!(csv[0].category, "工作");
        assert!(csv[0].pinned);
        assert_eq!(csv[0].secret, "demo,only");
        let data =
            parse(r#"{"entries":[{"description":"测试","secret":"demo-only","hidden":true}]}"#)
                .unwrap();
        assert!(data[0].hidden);
        assert_eq!(parse("team,label,value").unwrap()[0].description, "label");
    }
}

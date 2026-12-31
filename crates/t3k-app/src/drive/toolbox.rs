//! Drive bridge for the GPUI toolbox history. Use its per-category lock, stable
//! summary hash and immutable bodies. Never execute the contents of a cURL record.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::os::windows::fs::MetadataExt;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use t3k_system::fs_atomic::atomic_write_bytes;

const MIB: usize = 1024 * 1024;
const MAX: usize = 10 * MIB;
const INVALID: &str = "Invalid or unavailable toolbox history";
type Result<T> = std::result::Result<T, String>;
fn check(ok: bool) -> Result<()> {
    ok.then_some(()).ok_or_else(|| INVALID.into())
}
fn sha(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}
fn new_id() -> Result<String> {
    let mut buf = [0; 20];
    getrandom::fill(&mut buf).map_err(|_| INVALID)?;
    Ok(hex::encode(buf))
}
fn hex_id(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|c| c.is_ascii_hexdigit())
}
fn limit(cat: &str) -> usize {
    if cat == "curl" { 2 * MAX + 65536 } else { MAX }
}
fn stamp(v: &Value) -> Result<i64> {
    v.as_i64()
        .filter(|v| (1..253402300800000).contains(v))
        .ok_or_else(|| INVALID.into())
}
fn text<'a>(v: &'a Value, key: &str, max: usize) -> Result<&'a str> {
    match v.get(key) {
        None => Ok(""),
        Some(t) => t
            .as_str()
            .filter(|s| s.len() <= max)
            .ok_or_else(|| INVALID.into()),
    }
}
fn checked(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            check(m.file_attributes() & 0x400 == 0)?;
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        _ => Err(INVALID.into()),
    }
}
fn read(path: &Path, max: usize) -> Result<Vec<u8>> {
    check(checked(path)?)?;
    let mut data = Vec::new();
    File::open(path)
        .map_err(|_| INVALID)?
        .take(max as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| INVALID)?;
    check(data.len() <= max)?;
    Ok(data)
}
fn lock(root: &Path, cat: &str) -> Result<(PathBuf, File)> {
    check(!root.as_os_str().is_empty() && matches!(cat, "json" | "codec" | "curl"))?;
    let mut dir = root.to_owned();
    for part in ["dev_toolbox", "history", cat] {
        dir.push(part);
        checked(&dir)?;
    }
    fs::create_dir_all(&dir).map_err(|_| INVALID)?;
    let path = dir.with_extension("lock");
    checked(&path)?;
    let guard = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|_| INVALID)?;
    guard.lock().map_err(|_| INVALID)?;
    Ok((dir, guard))
}
fn operation(r: &Value, cat: &str) -> Result<Value> {
    let o = &r["options"];
    check(o.is_object() && o.to_string().len() <= 4096)?;
    let kind = o["tool"].as_str().ok_or(INVALID)?;
    let get = |k: &str, choices: &[&str]| -> Result<String> {
        let s = match o.get(k) {
            None => choices[0],
            Some(t) => t.as_str().ok_or(INVALID)?,
        };
        check(choices.contains(&s))?;
        Ok(s.to_string())
    };
    let boolean = |k: &str, default: bool| -> Result<bool> {
        match o.get(k) {
            Some(v) => Ok(v.as_bool().ok_or(INVALID)?),
            None => Ok(default),
        }
    };
    let from = get("from", &["Plain", "Unicode", "Hex", "Url", "Base64"])?;
    let to = get("to", &["Unicode", "Plain", "Hex", "Url", "Base64"])?;
    let unit = get("timeUnit", &["Auto", "Seconds", "Millis"])?;
    let split = get(
        "splitBy",
        &["Auto", "Lines", "Tab", "Space", "Comma", "Pipe"],
    )?;
    let join = get(
        "joinWith",
        &["SqlIn", "Pipe", "Comma", "Lines", "Tab", "Custom"],
    )?;
    let pretty = boolean("pretty", true)?;
    let utc = boolean("utc", false)?;
    let image = boolean("imageEncode", true)?;
    let qr = boolean("qrGenerate", true)?;
    let indent = match o.get("indent") {
        None => 2,
        Some(n) => n.as_u64().filter(|n| *n <= 255).ok_or(INVALID)?,
    };
    boolean("autoDetectClipboard", false)?;
    if let Some(list) = o.get("list") {
        check(list.is_object())?;
        for k in ["dedup", "keepSpaces"] {
            check(list.get(k).is_none_or(Value::is_boolean))?;
        }
        if let Some(order) = list.get("order") {
            check(matches!(
                order.as_str(),
                Some("Original" | "Ascending" | "Descending")
            ))?;
        }
        if let Some(op) = list.get("operation") {
            check(matches!(
                op.as_str(),
                Some(
                    "Intersection"
                        | "Union"
                        | "LeftOnly"
                        | "RightOnly"
                        | "Symmetric"
                        | "RepeatLeft"
                        | "RepeatRight"
                )
            ))?;
        }
    }
    let delimiter = text(r, "delimiter", 4096)?;
    Ok(match (cat, kind) {
        ("json", "Json") => json!([kind, pretty, if pretty { indent } else { 0 }]),
        ("curl", "Curl") => json!([kind]),
        ("codec", "Text") => json!([kind, from, to]),
        ("codec", "Time") => json!([kind, unit, utc]),
        ("codec", "Image") => json!([kind, image]),
        ("codec", "Qr") => json!([kind, qr]),
        ("codec", "Delimiter") => json!([kind, split, join, delimiter]),
        ("codec", "Token" | "Calculator" | "Statistics") => json!([kind]),
        _ => return Err(INVALID.into()),
    })
}
fn identity(op: &Value, cat: &str, mut bytes: &[u8]) -> Result<String> {
    if cat == "curl" {
        let n = bytes
            .iter()
            .position(|&c| c == b'\n')
            .filter(|&n| n <= 65536)
            .ok_or(INVALID)?;
        let meta: Value = serde_json::from_slice(&bytes[..n]).map_err(|_| INVALID)?;
        let len = meta["command_bytes"]
            .as_u64()
            .filter(|&n| n <= MAX as u64)
            .ok_or(INVALID)? as usize;
        check(
            bytes.get(n + 1 + len) == Some(&b'\n')
                && bytes.len() - n - 2 - len <= MAX
                && meta["host"].is_string()
                && meta["method"].is_string()
                && meta["status"].as_u64().is_some_and(|s| s <= 65535)
                && meta["elapsed_ms"].is_u64(),
        )?;
        bytes = &bytes[n + 1..n + 1 + len];
    }
    Ok(sha(format!("{}:{}", op, sha(bytes)).as_bytes()))
}
fn body(dir: &Path, r: &Value) -> PathBuf {
    dir.join(format!("{}.bin", r["body"].as_str().unwrap_or_default()))
}
fn load(dir: &Path, cat: &str) -> Result<Vec<Value>> {
    let path = dir.join("index.json");
    if !checked(&path)? {
        return Ok(vec![]);
    }
    let rows: Vec<Value> = serde_json::from_slice(&read(&path, 32 * MIB)?).map_err(|_| INVALID)?;
    check(rows.len() <= 5000)?;
    for r in &rows {
        for k in ["id", "body"] {
            check(hex_id(text(r, k, 40)?, 40))?;
        }
        check(
            r["sizeBytes"]
                .as_u64()
                .is_some_and(|n| n <= limit(cat) as u64),
        )?;
        stamp(&r["timestampMs"])?;
    }
    Ok(rows)
}
fn read_body(dir: &Path, r: &Value) -> Result<Vec<u8>> {
    let n = r["sizeBytes"].as_u64().ok_or(INVALID)? as usize;
    let bytes = read(&body(dir, r), n)?;
    check(bytes.len() == n)?;
    Ok(bytes)
}
type Cache = HashMap<(PathBuf, String), String>;
static KEYS: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(HashMap::new()));
fn key(dir: &Path, cat: &str, r: &Value) -> Result<String> {
    let op = operation(r, cat)?;
    let k = (body(dir, r), sha(op.to_string().as_bytes()));
    if let Some(s) = KEYS.lock().map_err(|_| INVALID)?.get(&k) {
        return Ok(s.clone());
    }
    let hash = identity(&op, cat, &read_body(dir, r)?)?;
    let mut cache = KEYS.lock().map_err(|_| INVALID)?;
    if cache.len() >= 20000 {
        cache.clear()
    }
    cache.insert(k, hash.clone());
    Ok(hash)
}
fn summary(r: &Value, hash: &str) -> Result<Value> {
    let updated = stamp(r.get("sync_modified_ms").unwrap_or(&r["timestampMs"]))?;
    Ok(
        json!({"id":r["id"],"contentHash":hash,"updatedAt":updated,"pinned":!r["pinnedAtMs"].is_null(),"note":text(r,"remark",1024)?}),
    )
}
pub(super) fn index(root: &Path, cat: &str) -> Result<Vec<Value>> {
    let (dir, _lock) = lock(root, cat)?;
    let rows = load(&dir, cat)?;
    rows.iter()
        .filter(|r| operation(r, cat).is_ok())
        .map(|r| summary(r, &key(&dir, cat, r)?))
        .collect()
}
pub(super) fn export(root: &Path, cat: &str, id: &str) -> Result<Value> {
    let (dir, _lock) = lock(root, cat)?;
    let Some(r) = load(&dir, cat)?.into_iter().find(|r| r["id"] == id) else {
        return Ok(Value::Null);
    };
    let op = operation(&r, cat)?;
    let bytes = read_body(&dir, &r)?;
    let mut out = summary(&r, &identity(&op, cat, &bytes)?)?;
    out["record"] = r;
    out["bodyBase64"] = Value::String(STANDARD.encode(&bytes));
    Ok(out)
}
pub(super) fn explicitly_deleted(root: &Path, cat: &str, id: &str) -> Result<bool> {
    if !hex_id(id, 40) {
        return Ok(false);
    }
    let (dir, _lock) = lock(root, cat)?;
    let path = dir.with_extension("deleted");
    if !checked(&path)? {
        return Ok(false);
    }
    let ids: Vec<String> = serde_json::from_slice(&read(&path, MIB)?).map_err(|_| INVALID)?;
    Ok(ids.iter().any(|s| s == id))
}

fn incoming(item: &Value, cat: &str) -> Result<(Value, Vec<u8>)> {
    let mut r = item["record"].clone();
    check(r.is_object() && r.to_string().len() <= 128 * 1024)?;
    let data = item["bodyBase64"].as_str().ok_or(INVALID)?;
    check(data.len() <= limit(cat).div_ceil(3) * 4)?;
    let raw = STANDARD.decode(data).map_err(|_| INVALID)?;
    check(raw.len() <= limit(cat) && r["sizeBytes"].as_u64() == Some(raw.len() as u64))?;
    check(item["contentHash"] == identity(&operation(&r, cat)?, cat, &raw)?)?;
    stamp(&r["timestampMs"])?;
    check(r["fingerprint"].is_u64() && r["summary"].is_string())?;
    text(&r, "time_result", 4096)?;
    text(&r, "data_uri_header", 65536)?;
    let updated = stamp(&item["updatedAt"])?;
    r["remark"] = json!(text(item, "note", 1024)?);
    r["sync_modified_ms"] = json!(updated);
    if item["pinned"].as_bool().ok_or(INVALID)? {
        r["pinnedAtMs"] = json!(if r["pinnedAtMs"].is_null() {
            updated
        } else {
            stamp(&r["pinnedAtMs"])?
        });
    } else if let Some(m) = r.as_object_mut() {
        m.remove("pinnedAtMs");
    }
    // The remote device never provides local paths.
    r["id"] = json!(new_id()?);
    r["body"] = json!(new_id()?);
    Ok((r, raw))
}
fn trim(root: &Path, cat: &str, rows: &mut Vec<Value>) -> Result<()> {
    let path = root.join("config/config.json");
    let config = if checked(&path)? {
        let data = read(&path, 32 * MIB)?;
        serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data))
            .map_err(|_| INVALID)?
    } else {
        Value::Null
    };
    let prefix = if cat == "json" { "json" } else { "codec" };
    let get = |k: &str, default: usize, max: usize| {
        config["dev_toolbox"][format!("{prefix}{k}")]
            .as_u64()
            .filter(|n| (1..=max as u64).contains(n))
            .map_or(default, |n| n as usize)
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| INVALID)?
        .as_millis() as i64;
    let oldest = now - get("MaxDays", 90, 3650) as i64 * 86400000;
    let mut budget = get("MaxMiB", 100, 2048) * MIB;
    rows.sort_by_key(|r| std::cmp::Reverse(r["timestampMs"].as_i64()));
    let mut count = 0;
    let mut seen = HashSet::new();
    for r in rows.iter().take(get("MaxItems", 500, 5000)) {
        if stamp(&r["timestampMs"])? < oldest {
            break;
        }
        if seen.insert(r["body"].as_str().ok_or(INVALID)?) {
            let Some(rest) = budget.checked_sub(r["sizeBytes"].as_u64().ok_or(INVALID)? as usize)
            else {
                break;
            };
            budget = rest;
        }
        count += 1;
    }
    rows.truncate(count);
    Ok(())
}
pub(super) fn apply(root: &Path, cat: &str, item: &Value, removed: bool) -> Result<()> {
    let hash = text(item, "contentHash", 64)?;
    check(hex_id(hash, 64))?;
    let (dir, _lock) = lock(root, cat)?;
    let mut pending = if removed {
        None
    } else {
        Some(incoming(item, cat)?)
    };
    let mut kept = vec![];
    let mut retired = HashSet::new();
    for r in load(&dir, cat)? {
        retired.insert(body(&dir, &r));
        // Newer local-only tools may share the codec index. Never upload or
        // discard an unknown operation just because the peer cannot interpret it.
        if operation(&r, cat).is_err() || key(&dir, cat, &r)? != hash {
            kept.push(r);
            continue;
        }
        if let Some(remote) = item.get("updatedAt") {
            check(
                stamp(r.get("sync_modified_ms").unwrap_or(&r["timestampMs"]))? <= stamp(remote)?,
            )?;
        }
        if let Some((new, _)) = &mut pending {
            new["id"] = r["id"].clone();
        }
    }
    let mut body_write = None;
    if let Some((r, bytes)) = pending {
        let dest = body(&dir, &r);
        kept.insert(0, r);
        trim(root, cat, &mut kept)?;
        if !kept.iter().any(|r| body(&dir, r) == dest) {
            return Ok(());
        }
        check(!checked(&dest)?)?;
        body_write = Some((dest, bytes));
    }
    for r in &kept {
        retired.remove(&body(&dir, r));
    }
    if removed && retired.is_empty() {
        return Ok(());
    }
    let serialized = serde_json::to_vec(&kept).map_err(|_| INVALID)?;
    check(serialized.len() <= 32 * MIB)?;
    if let Some((dest, bytes)) = &body_write {
        atomic_write_bytes(dest, bytes, true).map_err(|_| INVALID)?;
    }
    if atomic_write_bytes(&dir.join("index.json"), &serialized, true).is_err() {
        if let Some((dest, _)) = body_write {
            let _ = fs::remove_file(dest);
        }
        return Err(INVALID.into());
    }
    for path in retired {
        if checked(&path) == Ok(true) {
            let _ = fs::remove_file(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drive_toolbox_preserves_local_identity_and_rejects_bad_content() {
        let root = std::env::temp_dir().join(format!("t3k-drive-test-{}", new_id().unwrap()));
        let t = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let bytes = b"{}";
        let hash = identity(&json!(["Json", true, 2]), "json", bytes).unwrap();
        let mut e = json!({"record":{"options":{"tool":"Json"},"timestampMs":t,"body":"../external","id":"remote","fingerprint":1,"summary":"{}","sizeBytes":2},"contentHash":hash,"updatedAt":t,"note":"测试","pinned":true,"bodyBase64":STANDARD.encode(bytes)});
        apply(&root, "json", &e, false).unwrap();
        let entries = index(&root, "json").unwrap();
        assert_eq!(entries.len(), 1);
        let id = entries[0]["id"].as_str().unwrap();
        assert!(hex_id(id, 40));
        let out = export(&root, "json", id).unwrap();
        assert_eq!(out["note"], e["note"]);
        assert_eq!(out["bodyBase64"], e["bodyBase64"]);
        assert_eq!(out["pinned"], true);
        e["note"] = json!("更新");
        apply(&root, "json", &e, false).unwrap();
        assert_eq!(export(&root, "json", id).unwrap()["note"], "更新");
        e["bodyBase64"] = json!(STANDARD.encode(b"[]"));
        assert!(apply(&root, "json", &e, false).is_err());
        assert!(apply(&root, "../codec", &e, false).is_err());
        assert!(operation(&json!({"options":{"tool":"Password"}}), "codec").is_err());
        apply(&root, "json", &e, true).unwrap();
        assert!(index(&root, "json").unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn drive_toolbox_curl_hash_depends_on_command_not_response() {
        let a = br#"{"command_bytes":4,"host":"example","method":"GET","status":200,"elapsed_ms":7}
curl
first"#;
        let b =
            br#"{"command_bytes":4,"host":"example","method":"GET","status":404,"elapsed_ms":50}
curl
next"#;
        assert_eq!(
            identity(&json!(["Curl"]), "curl", a).unwrap(),
            identity(&json!(["Curl"]), "curl", b).unwrap()
        );
    }
}

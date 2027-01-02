//! Native, local-only password vault. No plaintext is carried by the settings IPC.
mod archive;
mod auth;
mod autotype;
mod clipboard;
mod dialog;
mod import;
mod totp;

use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, RwLock},
};
use t3k_backup::crypto::{
    base64_encode, dpapi_protect_utf8, dpapi_unprotect_utf8, generate_random_bytes,
    hmac_sha256_hex, sha256_hex,
};
use t3k_system::fs_atomic::{
    atomic_write_bytes, ensure_directory_safe_no_reparse, path_contains_reparse_point,
};
use zeroize::{Zeroize, Zeroizing};

type Result<T> = std::result::Result<T, &'static str>;
const LIMIT: usize = 16 * 1024 * 1024;
const INVALID: &str = "无法读取密码库，已暂停普通文本采集。请检查账户或备份，不会覆盖原文件。";
const LOCKED: &str = "请重新完成 Windows 验证。";
const IO_ERROR: &str = "无法安全读写文件，请检查路径、权限和剩余空间。";
const BAD_ENTRY: &str = "请检查描述、分类与密码。描述和分类中不能包含密码。";
const VAULT: &str = "passwords.dpapi";
static STORE: RwLock<Option<Vault>> = RwLock::new(None);
static WRITER: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Entry {
    description: String,
    encrypted: String,
    #[serde(default)]
    match_tag: String,
    #[serde(default)]
    category: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    totp_encrypted: String,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    hidden: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Index {
    version: u32,
    #[serde(default, deserialize_with = "key_v1")]
    match_key: String,
    entries: Vec<Entry>,
}
fn key_v1<'de, D: serde::Deserializer<'de>>(de: D) -> std::result::Result<String, D::Error> {
    let key = String::deserialize(de)?;
    if key.len() != 44 {
        return Err(serde::de::Error::custom("invalid vault key"));
    }
    Ok(key)
}
impl Drop for Index {
    fn drop(&mut self) {
        self.match_key.zeroize();
    }
}

struct Vault {
    dir: PathBuf,
    digest: Option<String>,
    index: Index,
    tags: HashSet<String>,
}

fn read_file(path: &Path, max: usize) -> Result<Zeroizing<Vec<u8>>> {
    if path_contains_reparse_point(path) || !path.is_file() {
        return Err(IO_ERROR);
    }
    let f = fs::File::open(path).map_err(|_| IO_ERROR)?;
    let mut bytes = Zeroizing::new(Vec::new());
    f.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| IO_ERROR)?;
    if bytes.is_empty() || bytes.len() > max {
        return Err(IO_ERROR);
    }
    Ok(bytes)
}
fn write_file(path: &Path, data: &[u8]) -> Result<()> {
    if path_contains_reparse_point(path) {
        return Err(IO_ERROR);
    }
    atomic_write_bytes(path, data, true).map_err(|_| IO_ERROR)
}
fn tag(key: &str, text: &str) -> String {
    if text.contains("\r\n") {
        let normalized = Zeroizing::new(text.replace("\r\n", "\n"));
        hmac_sha256_hex(key.as_bytes(), normalized.as_bytes())
    } else {
        hmac_sha256_hex(key.as_bytes(), text.as_bytes())
    }
}
fn valid_label(s: &str, limit: usize) -> bool {
    s.len() <= limit && !s.contains(['\0', '\t', '\n', '\r'])
}
fn valid(desc: &str, cat: &str, secret: &str) -> bool {
    !desc.trim().is_empty()
        && valid_label(desc, 512)
        && valid_label(cat, 64)
        && !secret.is_empty()
        && secret.len() <= 512 * 1024
        && !secret.contains('\0')
        && !desc.contains(secret)
        && !cat.contains(secret)
}
fn valid_username(username: &str, secret: &str) -> bool {
    valid_label(username, 256) && (username.is_empty() || !username.contains(secret))
}
fn totp_secret(row: &Entry) -> Result<Option<Zeroizing<String>>> {
    if row.totp_encrypted.is_empty() {
        return Ok(None);
    }
    let s = Zeroizing::new(dpapi_unprotect_utf8(&row.totp_encrypted).map_err(|_| INVALID)?);
    if s.is_empty() || s.contains('\0') {
        return Err(INVALID);
    }
    Ok(Some(s))
}
fn secret(row: &Entry) -> Result<Zeroizing<String>> {
    let s = Zeroizing::new(dpapi_unprotect_utf8(&row.encrypted).map_err(|_| INVALID)?);
    if s.is_empty() || s.contains('\0') {
        return Err(INVALID);
    }
    Ok(s)
}
impl Vault {
    fn load(dir: &Path) -> Result<Self> {
        let file = dir.join(VAULT);
        if !dir.is_absolute() || path_contains_reparse_point(&file) {
            return Err(INVALID);
        }
        let (digest, mut index) = if file.try_exists().map_err(|_| INVALID)? {
            let bytes = read_file(&file, LIMIT)?;
            let plain = Zeroizing::new(
                dpapi_unprotect_utf8(std::str::from_utf8(&bytes).map_err(|_| INVALID)?)
                    .map_err(|_| INVALID)?,
            );
            let index: Index = serde_json::from_str(&plain).map_err(|_| INVALID)?;
            (Some(sha256_hex(&bytes)), index)
        } else {
            (
                None,
                Index {
                    version: 1,
                    match_key: String::new(),
                    entries: Vec::new(),
                },
            )
        };
        if index.version != 1 {
            return Err(INVALID);
        }
        let legacy = index.match_key.is_empty();
        if legacy {
            let mut bytes = Zeroizing::new([0u8; 32]);
            generate_random_bytes(&mut *bytes)?;
            index.match_key = base64_encode(&*bytes);
        }
        if index.match_key.len() != 44 {
            return Err(INVALID);
        }
        let mut tags = HashSet::new();
        for row in &mut index.entries {
            row.pinned &= !row.hidden;
            row.category = row.category.trim().to_owned();
            row.username = row.username.trim().to_owned();
            if row.description.is_empty()
                || row.description.contains('\0')
                || !valid_label(&row.category, 64)
                || !valid_label(&row.username, 256)
                || !row.encrypted.starts_with("dpapi:v1:")
                || (!row.totp_encrypted.is_empty() && !row.totp_encrypted.starts_with("dpapi:v1:"))
            {
                return Err(INVALID);
            }
            // Only pre-tag versions need to unseal entries to restore the in-memory filter.
            if legacy {
                row.match_tag = tag(&index.match_key, &secret(row)?)
            }
            if row.match_tag.len() != 64 || !row.match_tag.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(INVALID);
            }
            row.match_tag.make_ascii_lowercase();
            tags.insert(row.match_tag.clone());
        }
        Ok(Self {
            dir: dir.to_owned(),
            digest,
            index,
            tags,
        })
    }
    fn current(&self) -> Result<()> {
        let file = self.dir.join(VAULT);
        let digest = if file.try_exists().map_err(|_| IO_ERROR)? {
            Some(sha256_hex(&read_file(&file, LIMIT)?))
        } else {
            None
        };
        if digest != self.digest {
            return Err("密码库文件已变化，请重新载入。");
        }
        Ok(())
    }
    fn commit(&mut self, rows: Vec<Entry>) -> Result<()> {
        auth::require()?;
        self.current()?;
        let index = Index {
            version: 1,
            match_key: self.index.match_key.clone(),
            entries: rows,
        };
        let plain = Zeroizing::new(serde_json::to_string(&index).map_err(|_| IO_ERROR)?);
        let sealed = dpapi_protect_utf8(&plain).map_err(|_| IO_ERROR)?;
        if sealed.is_empty() || sealed.len() > LIMIT {
            return Err("密码库不能超过 16 MiB。");
        }
        ensure_directory_safe_no_reparse(&self.dir).map_err(|_| IO_ERROR)?;
        auth::require()?;
        write_file(&self.dir.join(VAULT), sealed.as_bytes())?;
        self.tags = index
            .entries
            .iter()
            .map(|r| r.match_tag.to_ascii_lowercase())
            .collect();
        self.digest = Some(sha256_hex(sealed.as_bytes()));
        self.index = index;
        Ok(())
    }
}
/// Bind before enabling capture. On parse, IO or DPAPI failure fail closed.
pub fn bind(directory: &Path) -> bool {
    let Ok(_lock) = WRITER.lock() else {
        return false;
    };
    let Ok(mut store) = STORE.write() else {
        return false;
    };
    lock();
    *store = Vault::load(directory).ok();
    store.is_some()
}
pub fn protected_text(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let Ok(store) = STORE.read() else { return true };
    let Some(v) = store.as_ref() else { return true };
    !v.tags.is_empty() && v.tags.contains(&tag(&v.index.match_key, text))
}
pub fn private_input_active() -> bool {
    dialog::private_input_active()
}
pub fn lock() {
    auth::lock();
    dialog::close();
}
pub fn open() -> bool {
    dialog::show(None)
}
pub fn transfer_checked(
    text: String,
    can_save: impl Fn(&str) -> bool + Send + 'static,
    on_saved: impl FnOnce() + Send + 'static,
) -> bool {
    dialog::show(Some(dialog::Transfer {
        value: Zeroizing::new(text),
        can_save: Box::new(can_save),
        on_saved: Box::new(on_saved),
    }))
}

fn read<T>(f: impl FnOnce(&Vault) -> Result<T>) -> Result<T> {
    let store = STORE.read().map_err(|_| INVALID)?;
    f(store.as_ref().ok_or(INVALID)?)
}
/// Serialize mutations and subsequent archive writes; never hold the capture gate during PBKDF2.
fn change(f: impl FnOnce(&mut Vec<Entry>, &str) -> Result<String>) -> Result<String> {
    let _writer = WRITER.lock().map_err(|_| INVALID)?;
    auth::require()?;
    let (msg, backup) = {
        let mut store = STORE.write().map_err(|_| INVALID)?;
        let v = store.as_mut().ok_or(INVALID)?;
        let mut rows = v.index.entries.clone();
        let msg = f(&mut rows, &v.index.match_key)?;
        if v.index.entries == rows {
            return Ok("内容未发生变化。".into());
        }
        v.commit(rows)?;
        (
            msg,
            v.dir.join(archive::CONFIG).try_exists().unwrap_or(true),
        )
    };
    drop(_writer);
    crate::personal::refresh_filter();
    if backup && read(|v| archive::snapshot(v, None)).is_err() {
        return Ok(format!(
            "{msg} 本地已保存，但自动备份失败。请检查备份设置。"
        ));
    }
    Ok(msg)
}
fn remove(rows: &mut Vec<Entry>, ids: &[usize]) -> Result<()> {
    let indices = ids.iter().copied().collect::<HashSet<_>>();
    if ids.is_empty() || ids.len() != indices.len() || ids.iter().any(|&i| i >= rows.len()) {
        return Err("选择已变化。");
    }
    let mut i = 0;
    rows.retain(|_| {
        let keep = !indices.contains(&i);
        i += 1;
        keep
    });
    Ok(())
}
fn save(
    index: Option<usize>,
    desc: &str,
    cat: &str,
    username: &str,
    new_value: &str,
    totp_input: &str,
    clear_totp: bool,
) -> Result<String> {
    let desc = desc.trim();
    let cat = cat.trim();
    let username = username.trim();
    let totp_trimmed = totp_input.trim();
    let validated_totp = if !clear_totp && !totp_trimmed.is_empty() {
        Some(totp::validate_raw(totp_trimmed)?)
    } else {
        None
    };
    change(|rows, key| {
        if let Some(i) = index {
            let entry = rows.get(i).ok_or(INVALID)?;
            let old = secret(entry)?;
            if !valid(desc, cat, &old) || !valid_username(username, &old) {
                return Err(BAD_ENTRY);
            }
            if desc != entry.description
                && rows
                    .iter()
                    .any(|r| r.description == desc && r.match_tag == entry.match_tag)
            {
                return Err("相同条目已存在。");
            }
            rows[i].description = desc.to_owned();
            rows[i].category = cat.to_owned();
            rows[i].username = username.to_owned();
            if clear_totp {
                rows[i].totp_encrypted.clear();
            } else if let Some(ref raw_totp) = validated_totp {
                rows[i].totp_encrypted = dpapi_protect_utf8(raw_totp).map_err(|_| IO_ERROR)?;
            }
        } else {
            if !valid(desc, cat, new_value) || !valid_username(username, new_value) {
                return Err(BAD_ENTRY);
            }
            let totp_encrypted = if let Some(ref raw_totp) = validated_totp {
                dpapi_protect_utf8(raw_totp).map_err(|_| IO_ERROR)?
            } else {
                String::new()
            };
            rows.insert(
                0,
                Entry {
                    description: desc.to_owned(),
                    category: cat.to_owned(),
                    username: username.to_owned(),
                    totp_encrypted,
                    encrypted: dpapi_protect_utf8(new_value).map_err(|_| IO_ERROR)?,
                    match_tag: tag(key, new_value),
                    pinned: false,
                    hidden: false,
                },
            );
        }
        Ok("已保存。".into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_explicit_key_is_not_a_legacy_archive() {
        assert!(
            serde_json::from_str::<Index>(r#"{"version":1,"entries":[],"matchKey":""}"#).is_err()
        );
    }
    #[test]
    fn filter_respects_line_endings_and_whitespace() {
        assert_eq!(tag("key", "a\r\nb"), tag("key", "a\nb"));
        assert_ne!(tag("key", "a\nb"), tag("key", "a\nb "));
        assert!(!valid("label", "fixture", "fixture"));
    }
    #[test]
    fn old_dpapi_documents_are_loaded_without_modifying_files() {
        let mut unique = [0u8; 16];
        generate_random_bytes(&mut unique).unwrap();
        let dir = std::env::temp_dir().join(format!("t3k-vault-fixture-{}", sha256_hex(&unique)));
        fs::create_dir(&dir).unwrap();
        let file = dir.join(VAULT);
        assert!(Vault::load(&dir).unwrap().index.entries.is_empty());
        assert!(!file.exists());
        let encrypted = dpapi_protect_utf8("synthetic\r\nonly").unwrap();
        let mut doc = serde_json::json!({"version":1,"entries":[{
            "description":"demo","encrypted":encrypted,"category":"工作","hidden":true,"pinned":false
        }]});
        for tagged in [false, true] {
            if tagged {
                let key = base64_encode(&[7u8; 32]);
                doc["entries"][0]["matchTag"] = tag(&key, "synthetic\nonly").into();
                doc["matchKey"] = key.into();
            }
            let encoded = dpapi_protect_utf8(&doc.to_string()).unwrap();
            fs::write(&file, &encoded).unwrap();
            let vault = Vault::load(&dir).unwrap();
            assert!(
                vault
                    .tags
                    .contains(&tag(&vault.index.match_key, "synthetic\nonly"))
            );
            assert!(vault.index.entries[0].hidden);
            assert_eq!(vault.index.entries[0].category, "工作");
            assert_eq!(fs::read_to_string(&file).unwrap(), encoded);
            fs::write(&file, b"invalid").unwrap();
            assert!(vault.current().is_err());
            assert!(Vault::load(&dir).is_err());
            assert_eq!(fs::read(&file).unwrap(), b"invalid");
        }
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn unordered_delete_is_atomic() {
        let mut rows = (0..4)
            .map(|n| Entry {
                description: n.to_string(),
                category: String::new(),
                username: String::new(),
                totp_encrypted: String::new(),
                encrypted: String::new(),
                match_tag: String::new(),
                pinned: false,
                hidden: false,
            })
            .collect();
        assert!(remove(&mut rows, &[2, 2]).is_err());
        assert!(remove(&mut rows, &[1, 9]).is_err());
        remove(&mut rows, &[3, 1]).unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| r.description.as_str())
                .collect::<Vec<_>>(),
            ["0", "2"]
        );
    }
}

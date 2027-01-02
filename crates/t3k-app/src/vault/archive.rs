//! Cross-client T3KVAULT v1: salt, nonce and magic are authenticated as AAD.
use super::*;
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use pbkdf2::pbkdf2_hmac;
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};
use t3k_backup::crypto::base64_decode;
use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};

const MAGIC: &[u8] = b"T3KVAULT\x01";
const BAD: &str = "文件无效、主密码错误或数据损坏，未修改密码库。";
pub(super) const CONFIG: &str = "vault_archive.dpapi";
struct Settings {
    salt: [u8; 16],
    key: Zeroizing<[u8; 32]>,
    folder: PathBuf,
}
fn derive(password: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    if password.is_empty() || password.len() > 1024 * 1024 || password.contains('\0') {
        return Err(BAD);
    }
    let mut key = Zeroizing::new([0u8; 32]);
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, 600_000, &mut *key);
    Ok(key)
}
// Legacy archive settings include raw key material, not a UTF-8 payload.
fn dpapi(bytes: &[u8], encrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
    let blob = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().map_err(|_| BAD)?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        use std::ptr::{null, null_mut};
        let ok = if encrypt {
            CryptProtectData(
                &blob,
                windows_sys::core::w!("Tools3000BackupCredential"),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &blob,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return Err(BAD);
        }
        let data = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let result = Zeroizing::new(data.to_vec());
        data.zeroize();
        LocalFree(out.pbData.cast());
        Ok(result)
    }
}
fn settings(v: &Vault) -> Result<Settings> {
    let bytes = read_file(&v.dir.join(CONFIG), 256 * 1024)?;
    let b64 = std::str::from_utf8(&bytes)
        .map_err(|_| BAD)?
        .strip_prefix("dpapi:v1:")
        .ok_or(BAD)?;
    let raw = dpapi(&base64_decode(b64)?, false)?;
    if raw.len() <= 57 || !raw.starts_with(MAGIC) || raw[57..].contains(&0) {
        return Err(BAD);
    }
    let folder = PathBuf::from(std::str::from_utf8(&raw[57..]).map_err(|_| BAD)?);
    Ok(Settings {
        folder,
        salt: raw[9..25].try_into().map_err(|_| BAD)?,
        key: Zeroizing::new(raw[25..57].try_into().map_err(|_| BAD)?),
    })
}
pub(super) fn folder(v: &Vault) -> String {
    if auth::require().is_err() {
        return String::new();
    }
    settings(v).map_or_else(
        |_| String::new(),
        |s| s.folder.to_string_lossy().into_owned(),
    )
}
fn source_id(v: &Vault) -> Result<String> {
    let file = v.dir.join("vault_archive.id");
    if file.try_exists().map_err(|_| IO_ERROR)? {
        let bytes = read_file(&file, 8192)?;
        let id = dpapi_unprotect_utf8(std::str::from_utf8(&bytes).map_err(|_| BAD)?)?;
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(BAD);
        }
        return Ok(id);
    }
    let mut buf = [0u8; 16];
    generate_random_bytes(&mut buf)?;
    let id = buf.iter().map(|b| format!("{b:02x}")).collect::<String>();
    write_file(&file, dpapi_protect_utf8(&id)?.as_bytes())?;
    Ok(id)
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Backup {
    version: u32,
    #[serde(default)]
    device_name: String,
    #[serde(default)]
    updated_at_ms: u64,
    entries: Vec<import::Item>,
}
fn payload(v: &Vault, ms: u64) -> Result<Zeroizing<Vec<u8>>> {
    if v.index.entries.len() > 5000 {
        return Err(BAD);
    }
    let mut data = Backup {
        version: 1,
        device_name: "Windows".to_owned(),
        updated_at_ms: ms,
        entries: Vec::new(),
    };
    for row in &v.index.entries {
        auth::require()?;
        let clear = secret(row)?;
        if !valid(&row.description, &row.category, &clear) {
            return Err(BAD);
        }
        let totp_plain = totp_secret(row)?.map(|z| z.to_string()).unwrap_or_default();
        data.entries.push(import::Item {
            id: sha256_hex(row.encrypted.as_bytes()),
            description: row.description.clone(),
            category: row.category.clone(),
            username: row.username.clone(),
            totp: totp_plain,
            pinned: row.pinned,
            hidden: row.hidden,
            secret: clear.to_string(),
        });
    }
    let bytes = Zeroizing::new(serde_json::to_vec(&data).map_err(|_| BAD)?);
    if bytes.len() > LIMIT {
        return Err(BAD);
    }
    Ok(bytes)
}
fn seal(s: &Settings, plain: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0u8; 12];
    generate_random_bytes(&mut nonce)?;
    let mut data = [MAGIC, &s.salt, &nonce].concat();
    let cipher = Aes256Gcm::new_from_slice(&*s.key).map_err(|_| BAD)?;
    let body = cipher
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: plain,
                aad: &data,
            },
        )
        .map_err(|_| BAD)?;
    data.extend(body);
    Ok(data)
}
fn unseal(data: &[u8], password: &str) -> Result<Zeroizing<Vec<u8>>> {
    if data.len() <= 53 || data.len() > LIMIT + 53 || !data.starts_with(MAGIC) {
        return Err(BAD);
    }
    let key = derive(password, &data[9..25])?;
    let nonce: [u8; 12] = data[25..37].try_into().map_err(|_| BAD)?;
    let cipher = Aes256Gcm::new_from_slice(&*key).map_err(|_| BAD)?;
    cipher
        .decrypt(
            &Nonce::from(nonce),
            Payload {
                msg: &data[37..],
                aad: &data[..37],
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| BAD)
}
pub(super) fn restore(path: &Path, password: &str) -> Result<String> {
    auth::require()?;
    let bytes = read_file(path, LIMIT + 53)?;
    let clear = unseal(&bytes, password)?;
    let backup: Backup = serde_json::from_slice(&clear).map_err(|_| BAD)?;
    let mut seen = HashSet::new();
    if backup.version != 1
        || backup.entries.len() > 5000
        || backup.entries.iter().any(|r| {
            r.id.is_empty() || !seen.insert(&r.id) || !valid(&r.description, &r.category, &r.secret)
        })
    {
        return Err(BAD);
    }
    import::merge(backup.entries, "", true)
}
pub(super) fn disable(v: &Vault) -> Result<()> {
    auth::require()?;
    let path = v.dir.join(CONFIG);
    if path_contains_reparse_point(&path) {
        return Err(IO_ERROR);
    }
    if path.try_exists().map_err(|_| IO_ERROR)? {
        fs::remove_file(path).map_err(|_| IO_ERROR)?
    }
    Ok(())
}
pub(super) fn snapshot(v: &Vault, new: Option<(&Path, &str)>) -> Result<()> {
    auth::require()?;
    v.current()?;
    let s = if let Some((folder, pw)) = new {
        if pw.trim().is_empty() || pw.chars().count() < 12 {
            return Err("主密码至少 12 个字符。");
        }
        let mut salt = [0u8; 16];
        generate_random_bytes(&mut salt)?;
        Settings {
            folder: folder.to_owned(),
            salt,
            key: derive(pw, &salt)?,
        }
    } else {
        settings(v)?
    };
    if !s.folder.is_absolute() || path_contains_reparse_point(&s.folder) || !s.folder.is_dir() {
        return Err("备份目录不可用。");
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| BAD)?
        .as_millis() as u64;
    let data = seal(&s, &payload(v, now)?)?;
    let mut stamp = now;
    ensure_directory_safe_no_reparse(&v.dir).map_err(|_| IO_ERROR)?;
    let prefix = format!("t3kvault-{}-", source_id(v)?);
    let mut old = Vec::new();
    for entry in fs::read_dir(&s.folder).map_err(|_| IO_ERROR)? {
        let entry = entry.map_err(|_| IO_ERROR)?;
        let name = entry.file_name();
        let Some(digits) = name
            .to_str()
            .and_then(|n| n.strip_prefix(&prefix))
            .and_then(|n| n.strip_suffix(".t3kvault"))
        else {
            continue;
        };
        if digits.len() != 13
            || !digits.bytes().all(|b| b.is_ascii_digit())
            || !entry.path().is_file()
            || path_contains_reparse_point(&entry.path())
        {
            continue;
        }
        stamp = stamp.max(digits.parse::<u64>().map_err(|_| BAD)? + 1);
        old.push(entry.path());
    }
    let file = s.folder.join(format!("{prefix}{stamp:013}.t3kvault"));
    if stamp > 9_999_999_999_999 || file.try_exists().map_err(|_| IO_ERROR)? {
        return Err(IO_ERROR);
    }
    auth::require()?;
    write_file(&file, &data)?;
    if *read_file(&file, data.len())? != data {
        return Err(IO_ERROR);
    }
    if new.is_some() {
        let path = s.folder.to_str().ok_or(IO_ERROR)?;
        let raw = Zeroizing::new([MAGIC, &s.salt, &*s.key, path.as_bytes()].concat());
        let encoded = format!("dpapi:v1:{}", base64_encode(&dpapi(&raw, true)?));
        write_file(&v.dir.join(CONFIG), encoded.as_bytes())?;
    }
    old.sort();
    for path in old.iter().take(old.len().saturating_sub(29)) {
        if !path_contains_reparse_point(path) {
            fs::remove_file(path).map_err(|_| IO_ERROR)?
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_v1_round_trip() {
        let salt = [3; 16];
        let s = Settings {
            folder: PathBuf::new(),
            salt,
            key: derive("fixture-only", &salt).unwrap(),
        };
        let data = seal(&s, b"sample").unwrap();
        assert_eq!(&data[..9], MAGIC);
        assert_eq!(data.len(), 59);
        assert_eq!(&**unseal(&data, "fixture-only").unwrap(), b"sample");
    }
    #[test]
    fn android_v1_compatibility() {
        // Synthetic JVM vector shared by the legacy Windows and Android tests.
        let fixture=base64_decode("VDNLVkFVTFQBuap3ZmDS3CsvfnEf/U/ugQhMykXdL+K/EeOh79r4UmzetMyQlx6g6+U8oPNP5K9DENW+BsYPuy96yOW0vPHLPH55tbQLNmw57lX+UkgLw3pEveBYNFShyT+4bkBrZ85dsB/A3AGrIBrW/iDq+X62E8Jnd64DvLZGxbNfVmzXdoO/Tc6Jrv4M6D+BZBXfZbPtOWbB3qVFDgpp8vRz8Tr8yXOMgUNATRZTPYOmOJoJ7ufu6fVYITLn58YnzJEuGf0yOizrvtmyKkYKX+2Q0aOZuMe762iA/hHLJ2TRYnfJ7BeKLpgJKUFXKSOiwJaTSJMDhyIbK3d1fKgCheaZINrlDnfVLyg5AT1Oj+T2yGaFLjiWTQR4ZBmRig7849Y=").unwrap();
        let clear = unseal(&fixture, "Test-only-测试😀-123").unwrap();
        let backup: Backup = serde_json::from_slice(&clear).unwrap();
        assert_eq!(backup.version, 1);
        assert_eq!(backup.entries[0].description, "跨端兼容");
        assert_eq!(backup.entries[0].category, "工作");
        assert_eq!(backup.entries[0].secret, "synthetic-😀-secret");
    }
    #[test]
    fn binary_settings_dpapi() {
        let raw = [0, 1, 2, 255, 254, 0, 3];
        assert_eq!(&**dpapi(&dpapi(&raw, true).unwrap(), false).unwrap(), &raw);
    }
}

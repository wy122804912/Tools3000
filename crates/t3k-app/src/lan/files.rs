use super::*;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
const BAD: io::ErrorKind = io::ErrorKind::InvalidData;
const MAX_FILE: u64 = 512 * 1024 * 1024;
#[derive(Clone)]
pub(super) struct Offer {
    path: PathBuf,
    len: u64,
    expires: u64,
    modified: Option<SystemTime>,
    pub(super) targets: Vec<String>,
}
fn clean(name: &str) -> String {
    let raw: String = name
        .chars()
        .take(150)
        .map(|c| {
            if c.is_control() || "\\/:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let name = raw.trim_matches(['.', ' ']);
    if name.is_empty() || platform::reserved(name) {
        "received.bin".into()
    } else {
        name.to_owned()
    }
}
fn prune(dir: &Path, prefix: &str, extension: &str) {
    let Ok(list) = fs::read_dir(dir) else { return };
    let mut paths: Vec<_> = list
        .flatten()
        .map(|f| f.path())
        .filter(|p| {
            p.is_file()
                && !path_contains_reparse_point(p)
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.starts_with(prefix) && name.ends_with(extension))
        })
        .collect();
    paths.sort_unstable();
    for file in paths.into_iter().rev().skip(5) {
        let _ = fs::remove_file(file);
    }
}
impl Runtime {
    pub(super) fn send_item(&self, id: u64) -> Json {
        let Some(item) = self.clipboard.get_item_json(id) else {
            return fail("not_found");
        };
        if item["isPassword"] == true {
            return fail("protected_password");
        }
        match field(&item, "kind") {
            "image" => {
                let name = field(&item, "imageFile");
                if name.contains(['/', '\\', ':']) {
                    return fail("invalid_file");
                }
                self.offer(&self.clipboard.blobs_dir().join(name), None)
            }
            "files" => {
                let n = field(&item, "text")
                    .lines()
                    .take(32)
                    .filter(|p| self.offer(Path::new(p), None)["ok"] == true)
                    .count();
                json!({"ok":n>0,"fileCount":n})
            }
            _ => self
                .text_payload(&item)
                .map_or_else(|| fail("protected_password"), |p| self.push_text(p, true)),
        }
    }
    pub(super) fn offer(&self, path: &Path, only: Option<&str>) -> Json {
        if path_contains_reparse_point(path) || !path.is_absolute() {
            return fail("invalid_file");
        }
        let Ok(mut file) = fs::File::open(path) else {
            return fail("invalid_file");
        };
        let Ok(meta) = file.metadata() else {
            return fail("invalid_file");
        };
        if !meta.is_file() || meta.len() > MAX_FILE {
            return fail("invalid_file");
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return fail("invalid_file");
        };
        let Ok(id) = rand_bytes::<16>().map(hex::encode) else {
            return fail("rng_failed");
        };
        let mut digest = Sha256::new();
        let mut data = [0u8; 65536];
        let mut left = meta.len();
        while left > 0 {
            let n = left.min(data.len() as u64) as usize;
            if file.read_exact(&mut data[..n]).is_err() {
                return fail("read_failed");
            }
            digest.update(&data[..n]);
            left -= n as u64
        }
        let hash = hex::encode(digest.finalize());
        let mime = match path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
            .as_str()
        {
            "jpg" | "jpeg" => "image/jpeg",
            "png" => "image/png",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "pdf" => "application/pdf",
            "json" => "application/json",
            "txt" => "text/plain",
            _ => "application/octet-stream",
        };
        {
            let mut s = lock(&self.state);
            if !s.cfg.enabled {
                return fail("disabled");
            }
            s.offers.retain(|_, f| f.expires > now());
            if s.offers.len() >= 256 {
                return fail("queue_full");
            }
            let targets: Vec<_> = s
                .cfg
                .devices
                .iter()
                .filter(|d| d.key.is_some() && only.is_none_or(|id| id == d.device_id))
                .map(|d| d.device_id.clone())
                .collect();
            if targets.is_empty() {
                return fail("no_online_device");
            }
            s.offers.insert(
                id.clone(),
                Offer {
                    path: path.to_owned(),
                    len: meta.len(),
                    expires: now() + 86400000,
                    modified: meta.modified().ok(),
                    targets,
                },
            );
        }
        let mut result=self.deliver(json!({"type":"file.offer","msgId":id,"originName":machine(),"sentAtMs":now(),
       "payload":{"fileId":id,"fileName":name,"mimeType":mime,"sizeBytes":meta.len(),"sha256":hash}}),true,only);
        result["fileName"] = json!(name);
        result
    }
    pub(super) fn download(
        &self,
        s: &mut TcpStream,
        id: &str,
        device: &str,
        epoch: u64,
    ) -> io::Result<()> {
        let f = lock(&self.state)
            .offers
            .get(id)
            .filter(|f| f.expires > now() && f.targets.iter().any(|t| t == device))
            .cloned()
            .ok_or(BAD)?;
        if path_contains_reparse_point(&f.path) {
            return Err(BAD.into());
        }
        let mut file = fs::File::open(&f.path)?;
        let meta = file.metadata()?;
        if meta.len() != f.len || meta.modified().ok() != f.modified {
            return Err(BAD.into());
        }
        write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
            f.len
        )?;
        let mut data = [0u8; 65536];
        let mut left = f.len;
        while left > 0 {
            if !self.active(epoch) {
                return Err(BAD.into());
            }
            let n = left.min(data.len() as u64) as usize;
            file.read_exact(&mut data[..n])?;
            s.write_all(&data[..n])?;
            left -= n as u64
        }
        Ok(())
    }
    pub(super) fn upload(
        &self,
        r: &mut impl Read,
        name: &str,
        hash: &str,
        len: usize,
        source: &str,
        epoch: u64,
    ) -> io::Result<Json> {
        if len == 0 || len as u64 > MAX_FILE {
            return Err(BAD.into());
        }
        let dir = self.dir.join("received");
        ensure_directory_safe_no_reparse(&dir)?;
        let mut digest = Sha256::new();
        let token = hex::encode(rand_bytes::<12>()?);
        let tmp = dir.join(format!("{token}.part"));
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = fs::remove_file(&self.0);
            }
        }
        let file = fs::File::create_new(&tmp)?;
        let guard = Temp(tmp);
        let mut out = file;
        let mut data = [0u8; 65536];
        let mut left = len;
        while left > 0 {
            if !self.active(epoch) {
                return Err(BAD.into());
            }
            let n = left.min(data.len());
            r.read_exact(&mut data[..n])?;
            digest.update(&data[..n]);
            out.write_all(&data[..n])?;
            left -= n;
        }
        out.sync_all()?;
        drop(out);
        let actual = hex::encode(digest.finalize());
        if !self.active(epoch) || (!hash.is_empty() && !actual.eq_ignore_ascii_case(hash)) {
            return Err(BAD.into());
        }
        let name = clean(name);
        let mut path = dir.join(&name);
        // Publish without replacing existing user files, even on concurrent transfers.
        if let Err(e) = fs::hard_link(&guard.0, &path) {
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(e);
            }
            path = dir.join(format!("{token}_{name}"));
            fs::hard_link(&guard.0, &path)?;
        }
        drop(guard);
        let (show, copy) = {
            let mut s = lock(&self.state);
            s.received += 1;
            (s.cfg.show_device, s.cfg.auto_copy)
        };
        let label = if show {
            format!("手机 · {source}")
        } else {
            "手机".to_string()
        };
        let paths = [path.to_string_lossy().to_string()];
        let (id, _) = self.clipboard.ingest_files(&paths, &label);
        let copied = copy && clipboard_win32::write_files_to_os_clipboard(&self.clipboard, &paths);
        Ok(
            json!({"ok":true,"fileName":path.file_name().unwrap_or_default().to_string_lossy(),"savedPath":path,"sizeBytes":len,"sha256":actual,"clipboardCopied":copied,"clipboardHistoryId":id}),
        )
    }
    pub(super) fn screenshot(&self, device: &str) -> bool {
        let dir = self.dir.join("remote_shots");
        let Ok(bytes) = platform::capture() else {
            return false;
        };
        let path = dir.join(format!("pc_screen_{}.png", now()));
        if ensure_directory_safe_no_reparse(&dir).is_err()
            || atomic_write_bytes(&path, &bytes, true).is_err()
        {
            return false;
        }
        prune(&dir, "pc_screen_", ".png");
        self.offer(&path, Some(device))["ok"] == true
    }
    pub(super) fn save_backup(&self, d: &Device, bytes: &[u8]) -> io::Result<Json> {
        if bytes.len() > 4 * 1024 * 1024 || !protocol::valid_id(&d.device_id) {
            return Err(BAD.into());
        }
        let plain = std::str::from_utf8(bytes).map_err(|_| BAD)?;
        let doc: Json = serde_json::from_str(plain)?;
        let (revision, count) = validate(&doc).ok_or(BAD)?;
        let name: String = doc["deviceName"]
            .as_str()
            .unwrap_or(&d.name)
            .chars()
            .take(64)
            .collect();
        let now = now();
        let hash = sha256_hex(bytes);
        let meta = json!({"version":1,"deviceId":d.device_id,"deviceName":name,"revision":revision,"entryCount":count,
      "updatedAtMs":doc["updatedAtMs"].as_u64().unwrap_or(now),"backedUpAtMs":now,"payloadSha256":hash});
        let protected = dpapi_protect_utf8(plain).map_err(io::Error::other)?;
        let _guard = lock(&self.backup_lock);
        let dir = self.dir.join("mobile_vault_backups").join(&d.device_id);
        let history = dir.join("history");
        ensure_directory_safe_no_reparse(&history)?;
        atomic_write_bytes(
            &history.join(format!("backup_{now}_r{revision}.dpapi")),
            protected.as_bytes(),
            true,
        )?;
        atomic_write_bytes(&dir.join("latest.dpapi"), protected.as_bytes(), true)?;
        atomic_write_bytes(&dir.join("meta.json"), meta.to_string().as_bytes(), true)?;
        prune(&history, "backup_", ".dpapi");
        Ok(
            json!({"ok":true,"backupId":d.device_id,"revision":revision,"entryCount":count,"backedUpAtMs":now,"payloadSha256":hash}),
        )
    }
    pub(super) fn backups(&self, requester: &str) -> Vec<Json> {
        let _guard = lock(&self.backup_lock);
        let dir = self.dir.join("mobile_vault_backups");
        if path_contains_reparse_point(&dir) {
            return vec![];
        }
        let mut result = vec![];
        if let Ok(entries) = fs::read_dir(dir) {
            for folder in entries.flatten() {
                let path = folder.path();
                let Some(id) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !protocol::valid_id(id)
                    || path_contains_reparse_point(&path)
                    || !path.join("latest.dpapi").is_file()
                {
                    continue;
                }
                let Ok(data) = read_limited(&path.join("meta.json"), 65536) else {
                    continue;
                };
                let Ok(m) = serde_json::from_slice::<Json>(&data) else {
                    continue;
                };
                if m["deviceId"] != id || m["version"] != 1 {
                    continue;
                }
                result.push(json!({"backupId":id,"deviceName":m["deviceName"],"revision":m["revision"],"entryCount":m["entryCount"],
        "updatedAtMs":m["updatedAtMs"],"backedUpAtMs":m["backedUpAtMs"],"payloadSha256":m["payloadSha256"],"isCurrentDevice":id==requester}));
            }
        }
        result.sort_by_key(|v| std::cmp::Reverse(v["backedUpAtMs"].as_u64()));
        result
    }
    pub(super) fn restore_backup(&self, id: &str) -> io::Result<Zeroizing<String>> {
        if !protocol::valid_id(id) {
            return Err(BAD.into());
        }
        let _guard = lock(&self.backup_lock);
        let dir = self.dir.join("mobile_vault_backups").join(id);
        let data = read_limited(&dir.join("latest.dpapi"), 6 * 1024 * 1024)?;
        let protected = std::str::from_utf8(&data).map_err(|_| BAD)?;
        if !protected.starts_with("dpapi:v1:") {
            return Err(BAD.into());
        }
        let plain = Zeroizing::new(dpapi_unprotect_utf8(protected).map_err(io::Error::other)?);
        let meta: Json = serde_json::from_slice(&read_limited(&dir.join("meta.json"), 65536)?)?;
        if meta["deviceId"] != id
            || meta["payloadSha256"] != sha256_hex(plain.as_bytes())
            || validate(&serde_json::from_str(&plain)?).is_none()
        {
            return Err(BAD.into());
        }
        Ok(plain)
    }
}
fn validate(doc: &Json) -> Option<(u64, usize)> {
    let entries = doc["entries"].as_array()?;
    if doc["version"] != 1 || entries.len() > 5000 {
        return None;
    }
    for e in entries {
        let id = field(e, "id");
        let desc = field(e, "description");
        let secret = field(e, "secret");
        if id.is_empty()
            || id.len() > 128
            || desc.trim().is_empty()
            || desc.len() > 512
            || desc.contains(['\t', '\n', '\r'])
            || secret.is_empty()
            || secret.len() > 512 * 1024
        {
            return None;
        }
    }
    Some((doc["revision"].as_u64()?, entries.len()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backup_and_filename_rules() {
        assert_eq!(
            validate(&json!({"version":1,"revision":3,"entries":[]})),
            Some((3, 0))
        );
        assert!(
            validate(&json!({"version":1,"revision":3,"entries":[{"id":"1","description":"x"}]}))
                .is_none()
        );
        assert!(!protocol::valid_id("../test"));
        assert_eq!(clean("NUL.txt"), "received.bin");
        assert!(!clean("..\\folder/file:x").contains(['\\', '/', ':']));
    }
}

//! Per-device event ledgers compatible with the portable v1 folders.
mod toolbox;
use crate::runtime_wiring::P1RuntimeCoordinator as Host;
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use t3k_backup::crypto::*;
use t3k_system::fs_atomic::{atomic_write_str, ensure_directory_safe_no_reparse};
use zeroize::Zeroizing;
type R<T> = Result<T, String>;
static GENERATION: AtomicU64 = AtomicU64::new(0);
static UPDATE: Mutex<()> = Mutex::new(());
static STATUS: Mutex<&str> = Mutex::new("off");
static WAKE: OnceLock<std::thread::Thread> = OnceLock::new();
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn hash(data: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(data.as_ref()))
}
fn random() -> R<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|_| "random")?;
    Ok(hash(b))
}
fn device() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}
fn txt(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}
fn defaults() -> V {
    json!({"enabled":false,"folder":"","intervalSeconds":5,"syncText":true,"syncImages":true,"syncPinned":true,"syncDeletes":false,"autoCopy":false,"showDevice":true,"encrypted":true,"syncJson":false,"syncCodec":false,"syncCurl":false})
}
fn load(path: &Path) -> R<String> {
    use std::os::windows::fs::MetadataExt;
    let meta = fs::symlink_metadata(path).map_err(|_| "read")?;
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 || meta.len() > 72 << 20 {
        return Err("invalid file".into());
    }
    fs::read_to_string(path).map_err(|_| "read".into())
}
fn parse(raw: &str) -> R<V> {
    serde_json::from_str(raw).map_err(|_| "json".into())
}
fn read_cfg(root: &Path) -> R<V> {
    let p = root.join("drive_sync/settings.json");
    let mut v = defaults();
    if p.try_exists().map_err(|_| "settings")? {
        let obj = parse(&load(&p)?)?;
        v.as_object_mut()
            .unwrap()
            .extend(obj.as_object().ok_or("settings")?.clone());
    }
    Ok(v)
}
fn folder(cfg: &V, root: &Path) -> R<PathBuf> {
    let base = Path::new(txt(&cfg["folder"]));
    if !base.is_absolute() || !base.is_dir() {
        return Err("folder".into());
    }
    let p = base.join(if cfg["encrypted"] == false {
        "Tools3000-Plain-v1"
    } else {
        "Tools3000-Sync-v1"
    });
    let real = base.canonicalize().map_err(|_| "folder")?;
    if real.starts_with(root.canonicalize().map_err(|_| "folder")?) {
        return Err("folder".into());
    }
    Ok(p)
}
pub fn settings(root: &Path, input: Option<&V>) -> V {
    let _guard = UPDATE.lock().unwrap_or_else(|e| e.into_inner());
    let run = || -> R<V> {
        let mut cfg = read_cfg(root)?;
        if let Some(input) = input {
            if !input["enabled"].is_boolean() {
                return Err("enabled".into());
            }
            for (k, def) in defaults().as_object().unwrap() {
                if let Some(v) = input.get(k) {
                    if std::mem::discriminant(v) != std::mem::discriminant(def) {
                        return Err("field".into());
                    }
                    cfg[k] = v.clone();
                }
            }
            if !(5..=300).contains(&cfg["intervalSeconds"].as_u64().unwrap_or(0))
                || txt(&cfg["folder"]).contains('\0')
            {
                return Err("settings".into());
            }
            if txt(&cfg["installation"]).is_empty() {
                cfg["installation"] = json!(random()?);
            }
            let pass = txt(&input["passphrase"]);
            if !pass.is_empty() {
                if pass.len() > 1024 {
                    return Err("password".into());
                }
                cfg["protected"] = json!(dpapi_protect_utf8(pass)?);
            }
            if cfg["enabled"] == true {
                folder(&cfg, root)?;
                if cfg["encrypted"] != false && txt(&cfg["protected"]).is_empty() {
                    return Err("locked".into());
                }
            }
            ensure_directory_safe_no_reparse(&root.join("drive_sync")).map_err(|_| "root")?;
            atomic_write_str(&root.join("drive_sync/settings.json"), &cfg.to_string())
                .map_err(|_| "write")?;
            *STATUS.lock().unwrap() = if cfg["enabled"] == true {
                "waiting"
            } else {
                "off"
            };
            GENERATION.fetch_add(1, Ordering::AcqRel);
            if let Some(t) = WAKE.get() {
                t.unpark();
            }
        }
        let mut out = defaults();
        for (k, v) in out.as_object_mut().unwrap() {
            *v = cfg[k].clone();
        }
        out["deviceName"] = json!(device());
        out["status"] = json!(*STATUS.lock().unwrap());
        out["hasPassphrase"] = json!(!txt(&cfg["protected"]).is_empty());
        Ok(out)
    };
    run().unwrap_or_else(|_| json!({"ok":false,"status":"error"}))
}
fn key(row: &V) -> R<String> {
    let h = txt(&row["contentHash"]);
    if h.is_empty() || h.len() > 128 {
        return Err("key".into());
    }
    Ok(hash(format!("{}:{h}", txt(&row["kind"]))))
}
fn summary(row: &V) -> V {
    json!({"id":row["id"],"kind":txt(&row["kind"]),"contentHash":row["contentHash"],"sig":hash(row.to_string())})
}
fn encode(v: &V, pass: &str) -> R<String> {
    if pass.is_empty() {
        Ok(v.to_string())
    } else {
        Ok(encrypt_envelope(&v.to_string(), pass)?)
    }
}
fn decode(raw: &str, pass: &str) -> R<V> {
    if pass.is_empty() {
        parse(raw)
    } else {
        parse(&decrypt_envelope(raw, pass)?)
    }
}
fn revision(v: &V) -> (u64, &str) {
    (v[0].as_u64().unwrap_or_default(), txt(&v[1]))
}
struct Session<'a> {
    root: &'a Path,
    mgr: &'a t3k_clipboard::ClipboardManager,
    cfg: &'a V,
    writer: String,
    pass: Zeroizing<String>,
    epoch: &'a AtomicU64,
    generation: u64,
    copy: (u64, u64),
    changed: bool,
    deletes: BTreeMap<String, V>,
}
impl Session<'_> {
    fn active(&self) -> R<()> {
        if self.epoch.load(Ordering::Acquire) == self.generation {
            Ok(())
        } else {
            Err("cancel".into())
        }
    }
    fn allowed(&self, c: &str, r: &V) -> bool {
        (self.cfg["syncPinned"] == true || r["pinned"] != true)
            && matches!(
                (c, txt(&r["kind"])),
                ("text", "text" | "color") | ("images", "image")
            )
    }
    fn index(&self, c: &str) -> R<BTreeMap<String, V>> {
        let rows = if matches!(c, "images" | "text") {
            let v = parse(&self.mgr.with_store(|s| s.drive_index()).ok_or("index")?)?;
            v.as_array()
                .ok_or("index")?
                .iter()
                .filter(|r| self.allowed(c, r))
                .cloned()
                .collect()
        } else {
            toolbox::index(self.root, c)?
        };
        let mut map = BTreeMap::<String, V>::new();
        for row in rows {
            let k = key(&row)?;
            if map
                .get(&k)
                .is_none_or(|old| old["updatedAt"].as_u64() < row["updatedAt"].as_u64())
            {
                map.insert(k, row);
            }
        }
        Ok(map)
    }
    fn export(&self, c: &str, row: &V) -> R<V> {
        if !matches!(c, "images" | "text") {
            return toolbox::export(self.root, c, txt(&row["id"]));
        }
        let id = row["id"].as_u64().ok_or("id")?;
        let Some(raw) = self.mgr.with_store(|s| s.drive_export(id)) else {
            return Ok(V::Null);
        };
        let mut item = parse(&raw)?;
        if !self.allowed(c, &item) || self.mgr.is_protected(txt(&item["text"])) {
            return Ok(V::Null);
        }
        if self.cfg["showDevice"] == true {
            item["device"] = json!(device())
        }
        Ok(item)
    }
    fn apply(&mut self, c: &str, item: &V, removed: bool) -> R<()> {
        if !matches!(c, "images" | "text") {
            return toolbox::apply(self.root, c, item, removed);
        }
        if !self.allowed(c, item) || self.mgr.is_protected(txt(&item["text"])) {
            return Ok(());
        }
        let dev = if self.cfg["showDevice"] == true {
            txt(&item["device"])
        } else {
            ""
        };
        if dev.len() > 128 || dev.contains('\0') {
            return Err("device".into());
        }
        let id = self.mgr.with_store(|s| {
            s.drive_apply(
                &item.to_string(),
                dev,
                removed,
                self.cfg["syncPinned"] == true,
            )
        })?;
        self.changed = true;
        let stamp = item["updatedAt"].as_u64().unwrap_or(0);
        if !removed && id != 0 && stamp > self.copy.0 && stamp <= now() + 60000 {
            self.copy = (stamp, id)
        }
        Ok(())
    }

    fn exchange(&mut self, c: &str, base: &Path) -> R<()> {
        let dir = base.join(c);
        ensure_directory_safe_no_reparse(&dir).map_err(|_| "folder")?;
        let marker = dir.join("channel.json");
        let pass = &**self.pass;
        if !marker.try_exists().map_err(|_| "folder")? {
            let raw = encode(&json!({"protocol":1,"channel":c}), pass)?;
            use std::io::Write;
            let mut file = fs::File::create_new(&marker).map_err(|_| "marker")?;
            file.write_all(raw.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(|_| "marker")?;
        }
        let raw = load(&marker)?;
        if raw.len() > 65536 {
            return Err("marker".into());
        }
        let marker_hash = hash(format!("{raw}{c}"));
        let ledger = self.root.join("drive_sync").join(format!(
            "{}.json",
            hash(format!("{}{}", dir.display(), self.writer))
        ));
        let mut state = if ledger.try_exists().map_err(|_| "ledger")? {
            parse(&load(&ledger)?)?
        } else {
            json!({})
        };
        if !state.is_object() {
            return Err("ledger".into());
        }
        for k in ["local", "versions", "seen"] {
            if state[k].is_null() {
                state[k] = json!({})
            }
            if !state[k].is_object() {
                return Err("ledger".into());
            }
        }
        let header = decode(&raw, pass).map_err(|_| "locked")?;
        if header["channel"] != c || header["protocol"] != 1 {
            return Err("locked".into());
        }
        state["check"] = json!(marker_hash);
        let start = state.to_string();
        let rows = self.index(c)?;
        let mut events = Vec::new();
        let mut cost = 0;
        let clock = now();
        let publish = |events: &mut Vec<V>, state: &V| -> R<()> {
            if events.is_empty() {
                return Ok(());
            }
            let name = format!("{}-{}.t3sync", self.writer, &random()?[..32]);
            let body = json!({"name":name,"channel":c,"writer":self.writer,"created":clock,"events":std::mem::take(events)});
            let raw = encode(&body, pass)?;
            self.active()?;
            atomic_write_str(&dir.join(name), &raw).map_err(|_| "publish")?;
            atomic_write_str(&ledger, &state.to_string()).map_err(|_| "ledger".into())
        };
        let mut keys: std::collections::BTreeSet<String> = rows.keys().cloned().collect();
        keys.extend(state["local"].as_object().unwrap().keys().cloned());
        for k in keys {
            self.active()?;
            let old = &state["local"][&k];
            let row = rows.get(&k);
            let removed = row.is_none();
            let (body, meta, stamp) = if let Some(row) = row {
                let meta = summary(row);
                if old == &meta {
                    continue;
                }
                let body = self.export(c, row)?;
                if body.is_null() || key(&body)? != k {
                    continue;
                }
                let stamp = if !old.is_null() || !state["versions"][&k].is_null() {
                    clock
                } else {
                    row["updatedAt"].as_u64().unwrap_or(clock).clamp(1, clock)
                };
                (body, meta, stamp)
            } else {
                let body = if self.cfg["syncDeletes"] != true {
                    V::Null
                } else if matches!(c, "text" | "images") {
                    self.deletes
                        .get(txt(&old["contentHash"]))
                        .cloned()
                        .unwrap_or_default()
                } else if toolbox::explicitly_deleted(self.root, c, txt(&old["id"]))? {
                    json!({"contentHash":old["contentHash"]})
                } else {
                    V::Null
                };
                if body.is_null() || key(&body)? != k {
                    state["local"].as_object_mut().unwrap().remove(&k);
                    continue;
                }
                (body, V::Null, clock)
            };
            let len = body.to_string().len();
            if len > 44 << 20 {
                return Err("size".into());
            }
            if cost + len > 32 << 20 || events.len() >= 128 {
                publish(&mut events, &state)?;
                cost = 0
            }
            cost += len;
            let time = stamp.max(revision(&state["versions"][&k]).0.saturating_add(1));
            let rev = json!([time, self.writer]);
            events.push(json!({"rev":rev,"deleted":removed,"item":body}));
            state["versions"][&k] = rev;
            if removed {
                state["local"].as_object_mut().unwrap().remove(&k);
            } else {
                state["local"][&k] = meta;
            }
        }
        publish(&mut events, &state)?;
        let mut files = Vec::new();
        for entry in fs::read_dir(&dir).map_err(|_| "folder")? {
            let name = entry
                .map_err(|_| "entry")?
                .file_name()
                .to_string_lossy()
                .into_owned();
            if !name.is_ascii()
                || name.len() != 72
                || !name.ends_with(".t3sync")
                || !name[32..].starts_with('-')
                || name[..32] == self.writer
                || state["seen"][&name] == true
            {
                continue;
            }
            files.push(name);
        }
        files.sort();
        let mut errors = false;
        for name in files {
            self.active()?;
            let result = (|| -> R<()> {
                let author = &name[..32];
                let msg = decode(&load(&dir.join(&name))?, &self.pass)?;
                if msg["channel"] != c || msg["writer"] != author || msg["name"] != name {
                    return Err("protocol".into());
                }
                let batch = msg["events"]
                    .as_array()
                    .filter(|x| x.len() <= 128)
                    .ok_or("events")?;
                let mut changed = Vec::new();
                let mut complete = true;
                for event in batch {
                    self.active()?;
                    let item = &event["item"];
                    let rev = &event["rev"];
                    let r = revision(rev);
                    let Ok(k) = key(item) else {
                        complete = false;
                        continue;
                    };
                    let Some(removed) = event["deleted"].as_bool() else {
                        complete = false;
                        continue;
                    };
                    if r.0 == 0 || r.0 > clock + 86400000 || r.1 != author {
                        complete = false;
                        continue;
                    }
                    if revision(&state["versions"][&k]) >= r {
                        continue;
                    }
                    if (!removed || self.cfg["syncDeletes"] == true)
                        && self.apply(c, item, removed).is_err()
                    {
                        complete = false;
                        continue;
                    }
                    state["versions"][&k] = rev.clone();
                    changed.push(k);
                }
                if !changed.is_empty() {
                    let latest = self.index(c)?;
                    for k in changed {
                        if let Some(row) = latest.get(&k) {
                            state["local"][&k] = summary(row)
                        } else {
                            state["local"].as_object_mut().unwrap().remove(&k);
                        }
                    }
                }
                if !complete {
                    return Err("event".into());
                }
                state["seen"][&name] = json!(true);
                Ok(())
            })();
            errors |= result.is_err();
        }
        let data = state.to_string();
        if data != start {
            atomic_write_str(&ledger, &data).map_err(|_| "ledger")?;
        }
        if errors {
            return Err("events".into());
        }
        Ok(())
    }
}
pub fn stop() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
    if let Some(t) = WAKE.get() {
        t.unpark()
    }
}
pub fn start(host: &Arc<Host>) {
    let host = Arc::downgrade(host);
    let _ = std::thread::Builder::new()
        .name("drive-sync".into())
        .spawn(move || run(host));
}
fn run(host: std::sync::Weak<Host>) {
    let _ = WAKE.set(std::thread::current());
    let mut last_gen = u64::MAX;
    let mut copied = 0;
    let mut deletes = BTreeMap::new();
    loop {
        let Some(host) = host.upgrade() else { break };
        if host.personal_shutdown() {
            break;
        }
        let root = host.data_dir();
        let generation = GENERATION.load(Ordering::Acquire);
        let cfg = read_cfg(root);
        let wait = cfg
            .as_ref()
            .ok()
            .and_then(|c| c["intervalSeconds"].as_u64())
            .unwrap_or(30)
            .clamp(5, 300);
        let tick = || -> R<&'static str> {
            let cfg = cfg?;
            if cfg["enabled"] != true {
                return Ok("off");
            }
            let dir = folder(&cfg, root)?;
            if txt(&cfg["installation"]).is_empty() {
                return Err("settings".into());
            }
            let writer =
                hash(format!("{}{}", txt(&cfg["installation"]), device()))[..32].to_string();
            let pass = Zeroizing::new(if cfg["encrypted"] == false {
                String::new()
            } else {
                let s = dpapi_unprotect_utf8(txt(&cfg["protected"])).map_err(|_| "locked")?;
                if s.is_empty() {
                    return Err("locked".into());
                }
                s
            });
            let mgr = host.clipboard_mgr();
            let seq =
                unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() };
            let clips = mgr.get_settings().enabled
                && (cfg["syncText"] == true || cfg["syncImages"] == true);
            if last_gen != generation {
                deletes.clear();
                copied = now();
            }
            if clips {
                let raw = mgr.with_store(|s| s.drive_deleted()).ok_or("delete")?;
                if last_gen == generation && cfg["syncDeletes"] == true {
                    for e in parse(&raw)?.as_array().ok_or("delete")? {
                        deletes.insert(txt(&e["contentHash"]).to_string(), e.clone());
                    }
                }
            }
            let mut session = Session {
                root,
                mgr,
                cfg: &cfg,
                writer,
                pass,
                epoch: &GENERATION,
                generation,
                copy: (copied, 0),
                changed: false,
                deletes: deletes.clone(),
            };
            let mut failure = None;
            for (channel, flag) in [
                ("text", "syncText"),
                ("images", "syncImages"),
                ("json", "syncJson"),
                ("codec", "syncCodec"),
                ("curl", "syncCurl"),
            ] {
                if cfg[flag] != true || (!clips && matches!(channel, "text" | "images")) {
                    continue;
                }
                if let Err(err) = session.exchange(channel, &dir) {
                    failure = Some(err)
                }
            }
            session.active()?;
            if session.changed {
                let settings = mgr.get_settings();
                mgr.with_store(|s| s.prune(settings.max_items, settings.max_days));
                crate::clipboard_ui_bridge::refresh_current_clipboard_view(&host, 0);
                if last_gen == generation
                    && cfg["autoCopy"] == true
                    && session.copy.1 != 0
                    && failure.is_none()
                    && seq
                        == unsafe {
                            windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber()
                        }
                    && let Some(item) = mgr.get_item_json(session.copy.1)
                {
                    let _ = crate::clipboard_win32::write_history_item_to_os_clipboard(
                        mgr, &item, false,
                    );
                }
                copied = session.copy.0;
            }
            if let Some(e) = failure {
                return Err(e);
            }
            last_gen = generation;
            deletes.clear();
            Ok(
                if !clips && (cfg["syncText"] == true || cfg["syncImages"] == true) {
                    "waiting"
                } else {
                    "ok"
                },
            )
        };
        let status = match tick() {
            Ok(s) => s,
            Err(e) => match e.as_str() {
                "folder" => "folder",
                "locked" => "locked",
                _ => "error",
            },
        };
        if GENERATION.load(Ordering::Acquire) == generation {
            *STATUS.lock().unwrap() = status;
        }
        drop(host);
        std::thread::park_timeout(Duration::from_secs(wait));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use t3k_clipboard::ClipboardManager;
    use t3k_system::events::EventBus;
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn test_session<'a>(
        root: &'a Path,
        mgr: &'a ClipboardManager,
        cfg: &'a V,
        name: &str,
    ) -> Session<'a> {
        // Other tests stop real runtime coordinators concurrently. Fixtures own their lifecycle.
        static TEST_EPOCH: AtomicU64 = AtomicU64::new(0);
        fs::create_dir_all(root.join("drive_sync")).unwrap();
        Session {
            root,
            mgr,
            cfg,
            writer: hash(name)[..32].to_owned(),
            pass: Zeroizing::new(String::new()),
            epoch: &TEST_EPOCH,
            generation: TEST_EPOCH.load(Ordering::Acquire),
            copy: (0, 0),
            changed: false,
            deletes: BTreeMap::new(),
        }
    }
    #[test]
    fn drive_two_devices_offline_round_trip() {
        let tmp =
            Fixture(std::env::temp_dir().join(format!("personal-drive-{}", random().unwrap())));
        let a = tmp.0.join("a");
        let b = tmp.0.join("b");
        let folder = tmp.0.join("share");
        fs::create_dir_all(&folder).unwrap();
        let make = |root: &Path| {
            let mgr = ClipboardManager::open(root.join("clipboard"), Arc::new(EventBus::new()));
            let mut s = mgr.get_settings();
            s.enabled = true;
            mgr.update_settings(s);
            mgr
        };
        let left = make(&a);
        let right = make(&b);
        left.install_protection(|t| t == "test-excluded");
        assert_eq!(left.ingest_text("test-excluded", "unit", None, None), 0);
        let id = left.ingest_text("sample-id-315", "unit", None, None);
        assert_ne!(id, 0);
        let mut cfg = defaults();
        cfg["syncDeletes"] = json!(true);
        let mut send = test_session(&a, &left, &cfg, "a");
        let mut recv = test_session(&b, &right, &cfg, "b");
        send.exchange("text", &folder).unwrap();
        recv.exchange("text", &folder).unwrap();
        let remote = recv.index("text").unwrap();
        assert_eq!(remote.len(), 1);
        let remote_id = remote.values().next().unwrap()["id"].as_u64().unwrap();
        assert_eq!(
            right.get_item_json(remote_id).unwrap()["text"],
            "sample-id-315"
        );
        right.set_item_note(remote_id, "fixture-note");
        right.set_pinned(remote_id, true);
        recv.exchange("text", &folder).unwrap();
        send.exchange("text", &folder).unwrap();
        assert_eq!(left.get_item_json(id).unwrap()["note"], "fixture-note");
        assert_eq!(left.get_item_json(id).unwrap()["pinned"], true);
        left.with_store(|s| s.drive_deleted());
        assert!(left.delete_item(id));
        let events = parse(&left.with_store(|s| s.drive_deleted()).unwrap()).unwrap();
        for e in events.as_array().unwrap() {
            send.deletes
                .insert(txt(&e["contentHash"]).into(), e.clone());
        }
        send.exchange("text", &folder).unwrap();
        recv.exchange("text", &folder).unwrap();
        assert!(recv.index("text").unwrap().is_empty());
    }
    #[test]
    fn drive_wrong_password_never_decodes() {
        let item = json!({"protocol":1,"channel":"text"});
        let payload = encode(&item, "synthetic passphrase").unwrap();
        assert_eq!(decode(&payload, "synthetic passphrase").unwrap(), item);
        assert!(decode(&payload, "other fixture").is_err());
    }
}

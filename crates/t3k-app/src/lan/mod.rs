//! Android companion v1. The local RPC is separate from the authenticated
//! network protocol. Only explicit local actions may create a file offer.
mod files;
mod platform;
mod protocol;
mod transport;
use crate::clipboard_win32;
use protocol::{encrypt, session_key};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::{
    collections::{HashMap, VecDeque},
    fs, io,
    net::{Shutdown, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use t3k_backup::crypto::{
    base64_decode, base64_encode, dpapi_protect_utf8, dpapi_unprotect_utf8, generate_random_bytes,
    sha256_hex,
};
use t3k_clipboard::ClipboardManager;
use t3k_system::fs_atomic::{
    atomic_write_bytes, ensure_directory_safe_no_reparse, path_contains_reparse_point,
};
use zeroize::Zeroizing;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn machine() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Tools3000".into())
}
fn field<'a>(doc: &'a Json, k: &str) -> &'a str {
    doc[k].as_str().unwrap_or("")
}
fn fail(reason: &str) -> Json {
    json!({"ok":false,"error":reason})
}
fn rand_bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut b = [0; N];
    generate_random_bytes(&mut b).map_err(io::Error::other)?;
    Ok(b)
}
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}
fn read_limited(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    use io::Read;
    if path_contains_reparse_point(path) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = vec![];
    let f = fs::File::open(path)?;
    if !f.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    f.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    device_id: String,
    name: String,
    protected_secret: String,
    fingerprint: String,
    paired_at_ms: u64,
    last_seen_ms: u64,
    #[serde(skip)]
    key: Option<Zeroizing<[u8; 32]>>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    enabled: bool,
    port: u16,
    auto_copy: bool,
    show_device: bool,
    installation: String,
    devices: Vec<Device>,
}
impl Settings {
    fn load(dir: &Path) -> io::Result<Self> {
        let path = dir.join("settings.json");
        if !path.try_exists()? {
            return Ok(Self {
                enabled: false,
                port: 18300,
                auto_copy: true,
                show_device: true,
                installation: hex::encode(rand_bytes::<32>()?),
                devices: vec![],
            });
        }
        let mut cfg: Self = serde_json::from_slice(&read_limited(&path, 1024 * 1024)?)?;
        if cfg.port < 1024 || cfg.installation.len() != 64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // Keep unreadable DPAPI records intact when a portable folder was moved.
        for d in &mut cfg.devices {
            if d.protected_secret.starts_with("dpapi:v1:")
                && let Ok(b64) = dpapi_unprotect_utf8(&d.protected_secret).map(Zeroizing::new)
                && let Ok(bytes) = base64_decode(&b64).map(Zeroizing::new)
                && bytes.len() == 32
            {
                d.key = Some(Zeroizing::new(session_key(&bytes)))
            }
        }
        Ok(cfg)
    }
    fn save(&self, dir: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() >= 1024 * 1024 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        ensure_directory_safe_no_reparse(dir)?;
        atomic_write_bytes(&dir.join("settings.json"), &bytes, true)
    }
}
struct Pair {
    secret: Zeroizing<[u8; 32]>,
    code: String,
    expires: u64,
}
struct Client {
    device: String,
    name: String,
    key: Zeroizing<[u8; 32]>,
    writer: Mutex<TcpStream>,
}
impl Client {
    fn send(&self, msg: &Json) -> bool {
        let Ok(wire) = encrypt(&self.key, msg.to_string().as_bytes()) else {
            return false;
        };
        transport::frame(&mut lock(&self.writer), 1, &wire).is_ok()
    }
    fn close(&self) {
        let _ = lock(&self.writer).shutdown(Shutdown::Both);
    }
}
struct Pending {
    msg: Json,
    targets: Vec<String>,
    until: u64,
}
struct State {
    cfg: Settings,
    pair: Option<Pair>,
    status: &'static str,
    clients: HashMap<String, Arc<Client>>,
    queue: VecDeque<Pending>,
    offers: HashMap<String, files::Offer>,
    incoming: HashMap<String, u64>,
    received: u64,
}
struct Runtime {
    dir: PathBuf,
    clipboard: Arc<ClipboardManager>,
    protected: fn(&str) -> bool,
    state: Mutex<State>,
    generation: AtomicU64,
    backup_lock: Mutex<()>,
}
static INSTANCE: Mutex<Option<Arc<Runtime>>> = Mutex::new(None);

pub fn start(root: &Path, clipboard: Arc<ClipboardManager>, protected: fn(&str) -> bool) {
    let mut slot = lock(&INSTANCE);
    if slot.is_some() {
        return;
    }
    let dir = root.join("lan_sync");
    let Ok(cfg) = Settings::load(&dir) else {
        return;
    };
    let rt = Arc::new(Runtime {
        dir,
        clipboard,
        protected,
        state: Mutex::new(State {
            cfg,
            pair: None,
            status: "off",
            clients: HashMap::new(),
            queue: VecDeque::new(),
            offers: HashMap::new(),
            incoming: HashMap::new(),
            received: 0,
        }),
        generation: AtomicU64::new(0),
        backup_lock: Mutex::new(()),
    });
    rt.restart(false);
    *slot = Some(rt);
}
pub fn stop() {
    if let Some(rt) = lock(&INSTANCE).take() {
        rt.restart(true)
    }
}

impl Runtime {
    fn restart(self: &Arc<Self>, stop: bool) {
        let mut s = lock(&self.state);
        let epoch = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        for (_, c) in s.clients.drain() {
            c.close()
        }
        s.pair = None;
        if stop || !s.cfg.enabled {
            s.status = "off";
            s.queue.clear();
            s.offers.clear();
            return;
        }
        s.status = "starting";
        transport::spawn(self.clone(), epoch, s.cfg.port);
    }
    fn active(&self, epoch: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == epoch
    }
    fn settings(&self) -> Json {
        let hosts = platform::hosts();
        let s = lock(&self.state);
        let devices: Vec<_> = s
            .cfg
            .devices
            .iter()
            .map(|d| {
                json!({
                   "deviceId":d.device_id,"name":d.name,"fingerprint":d.fingerprint,
                   "lastSeenMs":d.last_seen_ms,"online":s.clients.contains_key(&d.device_id)
                })
            })
            .collect();
        json!({"enabled":s.cfg.enabled,"port":s.cfg.port,"autoCopy":s.cfg.auto_copy,
      "showDevice":s.cfg.show_device,"deviceId":s.cfg.installation,"deviceName":machine(),
      "status":s.status,"onlineCount":s.clients.len(),"receivedDir":self.dir.join("received"),
      "receivedCount":s.received,"hosts":hosts,"devices":devices})
    }
    fn edit(self: &Arc<Self>, input: &Json, remove: bool) -> Json {
        let mut s = lock(&self.state);
        let mut cfg = s.cfg.clone();
        let id = field(input, "deviceId");
        if remove {
            cfg.devices.retain(|d| d.device_id != id);
        } else {
            if let Some(v) = input["enabled"].as_bool() {
                cfg.enabled = v
            }
            if let Some(v) = input["port"].as_u64() {
                cfg.port = v.clamp(1024, 65535) as u16
            }
            if let Some(v) = input["autoCopy"].as_bool() {
                cfg.auto_copy = v
            }
            if let Some(v) = input["showDevice"].as_bool() {
                cfg.show_device = v
            }
        }
        if cfg.save(&self.dir).is_err() {
            return fail("settings_write_failed");
        }
        if remove {
            for pending in &mut s.queue {
                pending.targets.retain(|target| target != id)
            }
            for f in s.offers.values_mut() {
                f.targets.retain(|target| target != id)
            }
        }
        s.cfg = cfg;
        drop(s);
        self.restart(false);
        self.settings()
    }
    fn begin_pair(&self) -> Json {
        let Ok(bytes) = rand_bytes::<32>() else {
            return fail("rng_failed");
        };
        let Ok(random) = rand_bytes::<8>() else {
            return fail("rng_failed");
        };
        let code: String = random
            .into_iter()
            .map(|byte| b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789"[usize::from(byte & 31)] as char)
            .collect();
        let fp = &sha256_hex(&bytes)[..16];
        let hosts = platform::hosts();
        let mut s = lock(&self.state);
        if !s.cfg.enabled {
            return fail("disabled");
        }
        let expires = now() + 120000;
        let qr = json!({"v":1,"deviceId":s.cfg.installation,"name":machine(),"hosts":hosts,
       "port":s.cfg.port,"pairCode":code,"secret":base64_encode(&bytes),"fp":fp});
        s.pair = Some(Pair {
            secret: Zeroizing::new(bytes),
            code: code.clone(),
            expires,
        });
        json!({"ok":true,"pairCode":code,"fingerprint":fp,"expiresAtMs":expires,"hosts":hosts,
       "port":s.cfg.port,"qrText":qr.to_string()})
    }
    fn protected_text(&self, text: &str) -> bool {
        text.is_empty() || text.len() > 512 * 1024 || text.contains('\0') || (self.protected)(text)
    }
    fn text_payload(&self, item: &Json) -> Option<Json> {
        let text = field(item, "text");
        if item["isPassword"] == true
            || !matches!(field(item, "kind"), "text" | "color")
            || self.protected_text(text)
        {
            return None;
        }
        let note = field(item, "note");
        let note = if self.protected_text(note) { "" } else { note };
        Some(
            json!({"kind":item["kind"],"text":text,"note":note,"contentHash":sha256_hex(text.as_bytes()),
      "pinned":item["pinned"].as_bool().unwrap_or(false),"updatedAtMs":item["updatedAt"].as_u64().or_else(||item["updatedAtMs"].as_u64()).unwrap_or_else(now)}),
        )
    }
    fn recent(&self, limit: usize) -> Vec<Json> {
        if !self.clipboard.get_settings().enabled {
            return vec![];
        }
        let mut items = vec![];
        // Popup order puts pins first. The companion protocol instead sends
        // the latest updates regardless of the number of pinned items.
        let Some(raw) = self.clipboard.with_store(|store| store.drive_index()) else {
            return vec![];
        };
        let Ok(rows) = serde_json::from_str::<Vec<Json>>(&raw) else {
            return vec![];
        };
        for row in rows {
            if matches!(field(&row, "kind"), "text" | "color")
                && let Some(id) = row["id"].as_u64()
            {
                items.push((row["updatedAt"].as_u64().unwrap_or(0), id));
            }
        }
        items.sort_unstable_by(|a, b| b.cmp(a));
        items.dedup();
        items
            .into_iter()
            .take(limit)
            .filter_map(|(_, id)| self.clipboard.get_item_json(id))
            .filter_map(|item| self.text_payload(&item))
            .collect()
    }
    fn receive(&self, p: &Json, name: &str) -> bool {
        let text = field(p, "text");
        if self.protected_text(text) {
            return false;
        }
        let (copy, show) = {
            let mut s = lock(&self.state);
            s.incoming.retain(|_, t| *t > now());
            s.incoming.insert(sha256_hex(text.as_bytes()), now() + 3000);
            (s.cfg.auto_copy, s.cfg.show_device)
        };
        let label = if show {
            format!("手机 · {name}")
        } else {
            "手机".to_string()
        };
        let id = self.clipboard.ingest_text(text, &label, None, None);
        let note = field(p, "note");
        if id != 0 && !self.protected_text(note) {
            self.clipboard.set_item_note(id, note);
        }
        (copy
            && clipboard_win32::write_text_and_rich_to_os_clipboard(
                &self.clipboard,
                text,
                None,
                None,
            ))
            || id != 0
    }
    fn push_text(&self, payload: Json, manual: bool) -> Json {
        let installation = lock(&self.state).cfg.installation.clone();
        let Ok(id) = rand_bytes::<16>().map(hex::encode) else {
            return fail("rng_failed");
        };
        self.deliver(
            json!({"type":"clipboard.upsert","msgId":id,"originDeviceId":installation,
       "originName":machine(),"sentAtMs":now(),"payload":payload}),
            manual,
            None,
        )
    }
    fn deliver(&self, msg: Json, queue: bool, only: Option<&str>) -> Json {
        let pairs: Vec<_> = {
            let s = lock(&self.state);
            if !s.cfg.enabled {
                return fail("disabled");
            }
            s.cfg
                .devices
                .iter()
                .filter(|d| d.key.is_some() && only.is_none_or(|id| id == d.device_id))
                .map(|d| (d.device_id.clone(), s.clients.get(&d.device_id).cloned()))
                .collect()
        };
        if pairs.is_empty() {
            return fail("no_online_device");
        }
        let mut sent = 0;
        let mut targets = vec![];
        for (id, client) in pairs {
            if client.is_some_and(|c| c.send(&msg)) {
                sent += 1
            } else if queue {
                targets.push(id)
            }
        }
        let count = targets.len();
        if count > 0 {
            let mut s = lock(&self.state);
            s.queue.retain(|q| q.until > now() && !q.targets.is_empty());
            if s.queue.len() >= 64 {
                s.queue.pop_front();
            }
            s.queue.push_back(Pending {
                msg,
                targets,
                until: now() + 86400000,
            });
        }
        json!({"ok":sent+count>0,"queued":sent==0&&count>0,"count":sent,"queuedCount":count})
    }
    fn flush(&self, c: &Client) {
        let pending: Vec<_> = lock(&self.state)
            .queue
            .iter()
            .filter(|q| q.until > now() && q.targets.contains(&c.device))
            .map(|q| q.msg.clone())
            .collect();
        for msg in pending {
            let blocked = msg["type"] == "clipboard.upsert"
                && self.text_payload(&msg["payload"]).as_ref() != Some(&msg["payload"]);
            if !blocked && !c.send(&msg) {
                break;
            }
            let mut s = lock(&self.state);
            for q in &mut s.queue {
                if q.msg["msgId"] == msg["msgId"] {
                    q.targets.retain(|id| id != &c.device)
                }
            }
            s.queue.retain(|q| !q.targets.is_empty());
        }
    }
}

pub fn dispatch(method: &str, input: &Json) -> Option<Json> {
    if !matches!(
        method,
        "clipboard.getLanSync"
            | "clipboard.setLanSync"
            | "clipboard.removeLanDevice"
            | "clipboard.createLanPair"
            | "clipboard.lanOpenReceivedDir"
            | "clipboard.lanSendFile"
            | "clipboard.lanSendPath"
            | "clipboard.lanSendText"
            | "clipboard.lanSendItem"
    ) {
        return None;
    }
    let Some(rt) = lock(&INSTANCE).clone() else {
        return Some(fail("settings_unavailable"));
    };
    Some(match method {
        "clipboard.getLanSync" => rt.settings(),
        "clipboard.setLanSync" => rt.edit(input, false),
        "clipboard.removeLanDevice" => rt.edit(input, true),
        "clipboard.createLanPair" => rt.begin_pair(),
        "clipboard.lanOpenReceivedDir" => {
            let dir = rt.dir.join("received");
            json!({"ok":ensure_directory_safe_no_reparse(&dir).is_ok()&&platform::open(&dir.to_string_lossy())})
        }
        "clipboard.lanSendFile" => {
            platform::pick_file().map_or_else(|| fail("cancelled"), |p| rt.offer(&p, None))
        }
        "clipboard.lanSendPath" => rt.offer(Path::new(field(input, "path")), None),
        "clipboard.lanSendText" => {
            let i = json!({"text":input["text"],"kind":"text"});
            rt.text_payload(&i)
                .map_or_else(|| fail("protected_password"), |v| rt.push_text(v, true))
        }
        "clipboard.lanSendItem" => rt.send_item(
            input["itemId"]
                .as_u64()
                .or_else(|| input["id"].as_u64())
                .unwrap_or(0),
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests;

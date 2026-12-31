//! Synthetic fixtures only. These tests never start discovery, inspect the real
//! clipboard, contact a phone or open the application's portable data directory.
use super::*;
use t3k_backup::crypto::hmac_sha256_hex;
use t3k_system::events::EventBus;

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn isolated() -> (Fixture, Runtime) {
    let root = std::env::temp_dir().join(format!(
        "t3k_lan_test_{}",
        hex::encode(rand_bytes::<16>().unwrap())
    ));
    fs::create_dir(&root).unwrap();
    let clipboard = Arc::new(ClipboardManager::open(
        root.join("clip"),
        Arc::new(EventBus::new()),
    ));
    let dir = root.join("lan_sync");
    let mut cfg = Settings::load(&dir).unwrap();
    assert!(!cfg.enabled);
    cfg.enabled = true;
    cfg.auto_copy = false;
    let rt = Runtime {
        dir,
        clipboard,
        protected: |s| s == "blocked-fixture",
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
        generation: AtomicU64::new(1),
        backup_lock: Mutex::new(()),
    };
    (Fixture(root), rt)
}

fn pair(rt: &Runtime) -> Device {
    let code = "12345678";
    let device = "fixture-mobile-1";
    let secret = [0x33; 32];
    let key = session_key(&secret);
    lock(&rt.state).pair = Some(Pair {
        secret: Zeroizing::new(secret),
        code: code.to_string(),
        expires: now() + 120000,
    });
    let ts = now().to_string();
    let pair_sig = hmac_sha256_hex(&key, format!("{code}|{device}|{ts}").as_bytes());
    let mut request =
        json!({"deviceId":device,"name":"Android","pairCode":code,"ts":ts,"sig":"invalid"});
    assert_eq!(rt.pair(&request, 1)["ok"], false);
    request["sig"] = json!(pair_sig);
    assert_eq!(rt.pair(&request, 1)["ok"], true);
    assert_eq!(rt.pair(&request, 1)["ok"], false);
    let sig = hmac_sha256_hex(&key, format!("GET\n/ws/v1\n{ts}").as_bytes());
    assert!(
        rt.authenticate("POST", "/ws/v1", device, &ts, &sig, 1)
            .is_none()
    );
    assert!(
        rt.authenticate("GET", "/ws/v1", device, &ts, &sig, 2)
            .is_none()
    );
    rt.authenticate("GET", "/ws/v1", device, &ts, &sig, 1)
        .unwrap()
}
#[test]
fn pairing_is_single_use_survives_reload_and_redacts_queued_text() {
    let (_fixture, rt) = isolated();
    let d = pair(&rt);
    let cfg = Settings::load(&rt.dir).unwrap();
    assert_eq!(cfg.devices.len(), 1);
    assert!(cfg.devices[0].key == d.key);
    let saved = fs::read_to_string(rt.dir.join("settings.json")).unwrap();
    assert!(!saved.contains(&base64_encode(&[0x33; 32])));
    assert!(saved.contains("dpapi:v1:"));
    assert!(
        rt.text_payload(&json!({"kind":"text","text":"blocked-fixture"}))
            .is_none()
    );
    assert!(
        rt.text_payload(&json!({"kind":"files","text":"ignore"}))
            .is_none()
    );
    assert!(!rt.receive(&json!({"text":"blocked-fixture"}), "fixture"));
    let p = rt
        .text_payload(&json!({"kind":"text","text":"demo","note":"blocked-fixture","updatedAt":42}))
        .unwrap();
    assert_eq!(p["note"], "");
    assert_eq!(rt.text_payload(&p).unwrap(), p);
    assert_eq!(rt.push_text(p, true)["queuedCount"], 1);
    assert_eq!(lock(&rt.state).queue.len(), 1);
}
#[test]
fn mobile_backup_rotation_readback_and_hash_validation() {
    let (_fixture, rt) = isolated();
    let d = pair(&rt);
    let mut doc = json!({"version":1,"revision":1,"entries":[{"id":"one","description":"fixture","secret":"fixture-value"}]});
    for r in 1..=7 {
        doc["revision"] = json!(r);
        rt.save_backup(&d, doc.to_string().as_bytes()).unwrap();
    }
    let dir = rt.dir.join("mobile_vault_backups").join(&d.device_id);
    assert_eq!(fs::read_dir(dir.join("history")).unwrap().count(), 5);
    assert_eq!(rt.backups(&d.device_id)[0]["isCurrentDevice"], true);
    let stored = fs::read_to_string(dir.join("latest.dpapi")).unwrap();
    assert!(stored.starts_with("dpapi:v1:") && !stored.contains("fixture-value"));
    let restore = rt.restore_backup(&d.device_id).unwrap();
    assert!(*restore == doc.to_string());
    assert!(rt.restore_backup("..").is_err());
    fs::write(dir.join("meta.json"), b"{}").unwrap();
    assert!(rt.restore_backup(&d.device_id).is_err());
}
#[test]
fn file_stream_refuses_wrong_hash_and_avoids_overwrite() {
    let (_fixture, rt) = isolated();
    let body = b"roundtrip";
    let hash = sha256_hex(body);
    let upload = |sig: &str| rt.upload(&mut &body[..], "example.txt", sig, body.len(), "test", 1);
    assert!(upload("invalid").is_err());
    let a = upload(&hash).unwrap();
    let b = upload(&hash).unwrap();
    assert_ne!(a["savedPath"], b["savedPath"]);
    assert_eq!(fs::read(field(&b, "savedPath")).unwrap(), body);
    assert_eq!(fs::read_dir(rt.dir.join("received")).unwrap().count(), 2);
}
#[test]
fn loopback_delta_uses_authenticated_envelope_and_filters_sensitive_rows() {
    use std::io::{BufReader, Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;
    let (_fixture, rt) = isolated();
    let device = pair(&rt);
    let key = device.key.unwrap();
    // The test's dummy clipboard store never reads or writes the Windows clipboard.
    let id = rt
        .clipboard
        .ingest_text("sample LAN fixture", "demo", None, None);
    assert_ne!(id, 0);
    rt.clipboard.set_item_note(id, "blocked-fixture");
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut server, _) = listener.accept().unwrap();
    let timeout = Some(Duration::from_secs(3));
    for socket in [&client, &server] {
        socket.set_read_timeout(timeout).unwrap();
        socket.set_write_timeout(timeout).unwrap();
    }
    let ts = now().to_string();
    let sig = hmac_sha256_hex(
        key.as_ref(),
        format!("GET\n/api/v1/sync/delta\n{ts}").as_bytes(),
    );
    write!(client,"GET /api/v1/sync/delta HTTP/1.1\r\nHost: localhost\r\nX-T3K-Device: {}\r\nX-T3K-Ts: {ts}\r\nX-T3K-Sig: {sig}\r\n\r\n",device.device_id).unwrap();
    transport::serve(
        &rt,
        &mut BufReader::new(server.try_clone().unwrap()),
        &mut server,
        1,
    )
    .unwrap();
    server.shutdown(Shutdown::Write).unwrap();
    let mut wire = String::new();
    client.read_to_string(&mut wire).unwrap();
    let (head, body) = wire.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200 OK"));
    assert!(!body.contains("sample LAN fixture"));
    let plain = protocol::decrypt(&key, body.as_bytes()).unwrap();
    let doc: Json = serde_json::from_slice(&plain).unwrap();
    assert_eq!(doc["items"][0]["text"], "sample LAN fixture");
    assert_eq!(doc["items"][0]["note"], "");
}

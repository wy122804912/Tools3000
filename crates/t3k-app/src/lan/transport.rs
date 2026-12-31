use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, UdpSocket},
    sync::atomic::AtomicUsize,
    thread,
    time::Duration,
};
const WS_LIMIT: usize = 2 * 1024 * 1024;
const MAX_BODY: usize = 6 * 1024 * 1024;
const INVALID: io::ErrorKind = io::ErrorKind::InvalidData;
const DENIED: io::ErrorKind = io::ErrorKind::PermissionDenied;
type Reader = BufReader<TcpStream>;

pub(super) fn spawn(rt: Arc<Runtime>, epoch: u64, port: u16) {
    thread::spawn(move || {
        let mut attempts = 0;
        let listener = loop {
            if !rt.active(epoch) {
                return;
            }
            match TcpListener::bind(("0.0.0.0", port)) {
                Ok(l) => break l,
                Err(_) if attempts < 8 => {
                    thread::sleep(Duration::from_millis(100));
                    attempts += 1
                }
                Err(_) => {
                    let mut s = lock(&rt.state);
                    if rt.active(epoch) {
                        s.status = "error"
                    };
                    return;
                }
            }
        };
        if listener.set_nonblocking(true).is_err() {
            return;
        }
        {
            let mut s = lock(&rt.state);
            if !rt.active(epoch) {
                return;
            };
            s.status = "listening"
        }
        let mut udp = None;
        let mut packet = [0u8; 1024];
        let mut next = 0;
        let mut last = None;
        let active = Arc::new(AtomicUsize::new(0));
        while rt.active(epoch) {
            if let Ok((sock, _)) = listener.accept() {
                if active.load(Ordering::Relaxed) >= 24 {
                    continue;
                }
                let counter = active.clone();
                counter.fetch_add(1, Ordering::Relaxed);
                let rt = rt.clone();
                thread::spawn(move || {
                    struct Count(Arc<AtomicUsize>);
                    impl Drop for Count {
                        fn drop(&mut self) {
                            self.0.fetch_sub(1, Ordering::Relaxed);
                        }
                    }
                    let _guard = Count(counter);
                    let _ = sock.set_nonblocking(false);
                    let _ = sock.set_read_timeout(Some(Duration::from_secs(15)));
                    let _ = sock.set_write_timeout(Some(Duration::from_secs(10)));
                    if let Ok(r) = sock.try_clone() {
                        let mut reader = BufReader::new(r);
                        let mut stream = sock;
                        if let Err(err) = serve(&rt, &mut reader, &mut stream, epoch) {
                            let code = if err.kind() == DENIED {
                                "401 Unauthorized"
                            } else {
                                "400 Bad Request"
                            };
                            let _ = response(&mut stream, code, b"{\"ok\":false}");
                        }
                    }
                });
            }
            if next <= now() {
                next = now() + 500;
                if udp.is_none()
                    && let Ok(u) = UdpSocket::bind(("0.0.0.0", 18301))
                    && u.set_nonblocking(true).is_ok()
                {
                    udp = Some(u)
                }
                if !lock(&rt.state).clients.is_empty()
                    && let Some(p) = rt.recent(1).pop()
                {
                    let id = (
                        field(&p, "contentHash").to_owned(),
                        p["updatedAtMs"].as_u64(),
                    );
                    if last.as_ref() != Some(&id) {
                        let ignored = lock(&rt.state)
                            .incoming
                            .get(&id.0)
                            .is_some_and(|v| *v > now());
                        last = Some(id);
                        if !ignored {
                            rt.push_text(p, false);
                        }
                    }
                }
            }
            if let Some(u) = udp.as_ref()
                && let Ok((len, src)) = u.recv_from(&mut packet)
                && let Ok(req) = serde_json::from_slice::<Json>(&packet[..len])
                && req["t"] == "discover"
            {
                let mut reply = health(&rt);
                reply["t"] = json!("announce");
                reply["nonce"] = req["nonce"].clone();
                reply["hosts"] = json!(platform::hosts());
                let _ = u.send_to(reply.to_string().as_bytes(), src);
            }
            thread::sleep(Duration::from_millis(40));
        }
    });
}
fn health(rt: &Runtime) -> Json {
    let s = lock(&rt.state);
    json!({"v":1,"ok":true,"deviceId":s.cfg.installation,"name":machine(),"port":s.cfg.port})
}
pub(super) fn response(sock: &mut TcpStream, code: &str, body: &[u8]) -> io::Result<()> {
    write!(
        sock,
        "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    )?;
    sock.write_all(body)
}
pub(super) fn serve(
    rt: &Runtime,
    r: &mut Reader,
    sock: &mut TcpStream,
    epoch: u64,
) -> io::Result<()> {
    let mut buf = vec![];
    while !buf.ends_with(b"\r\n\r\n") {
        let space = 16384 - buf.len();
        if space == 0 || r.by_ref().take(space as u64).read_until(b'\n', &mut buf)? == 0 {
            return Err(INVALID.into());
        }
    }
    let mut headers = [httparse::EMPTY_HEADER; 48];
    let mut req = httparse::Request::new(&mut headers);
    if !req.parse(&buf).map_err(|_| INVALID)?.is_complete() || !rt.active(epoch) {
        return Err(INVALID.into());
    }
    let method = req.method.ok_or(INVALID)?;
    let path = req.path.ok_or(INVALID)?;
    let header = |k: &str| {
        req.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(k))
            .and_then(|h| std::str::from_utf8(h.value).ok())
            .unwrap_or("")
            .trim()
    };
    let length = match header("content-length") {
        "" => 0,
        v => v.parse::<usize>().map_err(|_| INVALID)?,
    };
    if !header("transfer-encoding").is_empty() {
        return Err(INVALID.into());
    }
    if method == "GET" && path == "/api/v1/health" {
        return response(sock, "200 OK", health(rt).to_string().as_bytes());
    }
    if method == "POST" && path == "/api/v1/pair" && length <= 16384 {
        let mut body = vec![0; length];
        r.read_exact(&mut body)?;
        let res = rt.pair(&serde_json::from_slice(&body)?, epoch);
        return response(
            sock,
            if res["ok"] == true {
                "200 OK"
            } else {
                "403 Forbidden"
            },
            res.to_string().as_bytes(),
        );
    }
    let d = rt
        .authenticate(
            method,
            path,
            header("x-t3k-device"),
            header("x-t3k-ts"),
            header("x-t3k-sig"),
            epoch,
        )
        .ok_or(DENIED)?;
    let key = d.key.as_ref().ok_or(DENIED)?;
    match (method, path) {
        ("GET", "/ws/v1")
            if header("upgrade").eq_ignore_ascii_case("websocket")
                && header("sec-websocket-version") == "13"
                && length == 0 =>
        {
            let handshake = header("sec-websocket-key");
            if base64_decode(handshake).map_err(|_| INVALID)?.len() != 16 {
                return Err(INVALID.into());
            }
            let sha = sha1_smol::Sha1::from(
                format!("{handshake}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
            )
            .digest()
            .bytes();
            write!(
                sock,
                "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                base64_encode(&sha)
            )?;
            sock.set_read_timeout(Some(Duration::from_secs(90)))?;
            let client = Arc::new(Client {
                device: d.device_id.clone(),
                name: d.name.clone(),
                key: key.clone(),
                writer: Mutex::new(sock.try_clone()?),
            });
            {
                let mut s = lock(&rt.state);
                if !rt.active(epoch)
                    || !s.cfg.devices.iter().any(|other| {
                        other.device_id == d.device_id && other.fingerprint == d.fingerprint
                    })
                {
                    return Ok(());
                }
                if let Some(old) = s.clients.insert(d.device_id.clone(), client.clone()) {
                    old.close()
                }
            }
            rt.flush(&client);
            let _ = ws_loop(rt, r, &client, epoch);
            client.close();
            let mut s = lock(&rt.state);
            if s.clients
                .get(&d.device_id)
                .is_some_and(|c| Arc::ptr_eq(c, &client))
            {
                s.clients.remove(&d.device_id);
            }
            Ok(())
        }
        ("POST", "/api/v1/files") => {
            let name = String::from_utf8(
                base64_decode(header("x-t3k-filename-b64")).map_err(|_| INVALID)?,
            )
            .map_err(|_| INVALID)?;
            let res = rt.upload(r, &name, header("x-t3k-sha256"), length, &d.name, epoch)?;
            response(sock, "200 OK", res.to_string().as_bytes())
        }
        ("GET", p) if p.starts_with("/api/v1/files/") => rt.download(
            sock,
            p.trim_start_matches("/api/v1/files/"),
            &d.device_id,
            epoch,
        ),
        ("POST", "/api/v1/vault/backup") if length <= MAX_BODY => {
            let mut buf = vec![0; length];
            r.read_exact(&mut buf)?;
            if !rt.active(epoch) {
                return Err(DENIED.into());
            }
            let plain = protocol::decrypt(key, &buf).ok_or(DENIED)?;
            let res = rt.save_backup(&d, &plain)?;
            response(sock, "200 OK", res.to_string().as_bytes())
        }
        ("GET", "/api/v1/vault/backups") => {
            let plain = json!({"ok":true,"backups":rt.backups(&d.device_id)});
            response(sock, "200 OK", &encrypt(key, plain.to_string().as_bytes())?)
        }
        ("GET", p) if p.starts_with("/api/v1/vault/backup/") => {
            let id = &p["/api/v1/vault/backup/".len()..];
            let data = rt.restore_backup(if id == "self" { &d.device_id } else { id })?;
            response(sock, "200 OK", &encrypt(key, data.as_bytes())?)
        }
        ("GET", "/api/v1/sync/delta") => {
            let data = json!({"items":rt.recent(30),"serverTimeMs":now()});
            response(sock, "200 OK", &encrypt(key, data.to_string().as_bytes())?)
        }
        _ => response(sock, "404 Not Found", b"{\"ok\":false}"),
    }
}
pub(super) fn frame(sock: &mut TcpStream, opcode: u8, data: &[u8]) -> io::Result<()> {
    let n = data.len();
    if n > WS_LIMIT {
        return Err(INVALID.into());
    }
    let mut head = vec![0x80 | opcode];
    match n {
        0..=125 => head.push(n as u8),
        126..=65535 => {
            head.push(126);
            head.extend_from_slice(&(n as u16).to_be_bytes())
        }
        _ => {
            head.push(127);
            head.extend_from_slice(&(n as u64).to_be_bytes())
        }
    }
    sock.write_all(&head)?;
    sock.write_all(data)
}
fn read_frame(r: &mut impl Read) -> io::Result<(bool, u8, Vec<u8>)> {
    let mut header = [0u8; 2];
    r.read_exact(&mut header)?;
    if header[0] & 0x70 != 0 || header[1] & 128 == 0 {
        return Err(INVALID.into());
    }
    let fin = header[0] & 128 != 0;
    let op = header[0] & 15;
    let len = match header[1] & 127 {
        126 => {
            let mut b = [0; 2];
            r.read_exact(&mut b)?;
            u16::from_be_bytes(b) as u64
        }
        127 => {
            let mut b = [0; 8];
            r.read_exact(&mut b)?;
            u64::from_be_bytes(b)
        }
        n => n as u64,
    };
    if len > WS_LIMIT as u64 || (op >= 8 && (!fin || len > 125)) {
        return Err(INVALID.into());
    }
    let mut mask = [0; 4];
    r.read_exact(&mut mask)?;
    let mut data = vec![0; len as usize];
    r.read_exact(&mut data)?;
    for (i, b) in data.iter_mut().enumerate() {
        *b ^= mask[i % 4]
    }
    Ok((fin, op, data))
}
fn ws_loop(rt: &Runtime, r: &mut Reader, c: &Arc<Client>, epoch: u64) -> io::Result<()> {
    let mut partial: Option<Vec<u8>> = None;
    while rt.active(epoch) {
        let (fin, op, b) = read_frame(r)?;
        match op {
            8 => break,
            9 => {
                frame(&mut lock(&c.writer), 10, &b)?;
                continue;
            }
            10 => continue,
            1 if partial.is_none() => partial = Some(b),
            0 if partial.is_some() => {
                let a = partial.as_mut().ok_or(INVALID)?;
                if a.len() + b.len() > WS_LIMIT {
                    return Err(INVALID.into());
                }
                a.extend(b)
            }
            _ => return Err(INVALID.into()),
        }
        if !fin {
            continue;
        }
        let data = partial.take().ok_or(INVALID)?;
        let bytes = protocol::decrypt(&c.key, &data).ok_or(DENIED)?;
        let m: Json = serde_json::from_slice(&bytes)?;
        if !rt.active(epoch)
            || !lock(&rt.state)
                .clients
                .get(&c.device)
                .is_some_and(|v| Arc::ptr_eq(v, c))
        {
            break;
        }
        let p = &m["payload"];
        let ok = match field(&m, "type") {
            "ping" => {
                if !c.send(&json!({"type":"pong","ts":now()})) {
                    break;
                }
                continue;
            }
            "clipboard.upsert" => rt.receive(p, &c.name),
            "url.open" => platform::open_url(field(p, "url")),
            "remote.action" => match field(p, "action") {
                "screenshot_to_phone" => rt.screenshot(&c.device),
                action => platform::remote(action),
            },
            _ => continue,
        };
        if !field(&m, "msgId").is_empty()
            && !c.send(&json!({"type":"ack","msgId":m["msgId"],"ok":ok}))
        {
            break;
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn masked_frames_and_bounds() {
        assert_eq!(
            read_frame(&mut &[129, 130, 1, 2, 3, 4, b'a' ^ 1, b'b' ^ 2][..])
                .unwrap()
                .2,
            b"ab"
        );
        assert!(read_frame(&mut &[129, 2, 1, 2][..]).is_err());
        assert!(read_frame(&mut &[129, 255, 0, 0, 0, 0, 0, 32, 0, 1][..]).is_err());
    }
}

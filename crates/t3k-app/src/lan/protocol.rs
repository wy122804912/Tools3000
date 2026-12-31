use super::*;
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit},
};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

pub(super) fn session_key(raw: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"tools3000-lan-v1|")
        .chain_update(raw)
        .finalize()
        .into()
}
fn cipher(key: &[u8; 32]) -> Aes256Gcm {
    Aes256Gcm::new(&(*key).into())
}
pub(super) fn encrypt(key: &[u8; 32], body: &[u8]) -> io::Result<Vec<u8>> {
    let iv = rand_bytes::<12>()?;
    let ct = cipher(key)
        .encrypt(&Nonce::from(iv), body)
        .map_err(|_| io::ErrorKind::InvalidData)?;
    let (data, tag) = ct.split_at(ct.len() - 16);
    Ok(
        json!({"v":1,"iv":base64_encode(&iv),"ct":base64_encode(data),"tag":base64_encode(tag)})
            .to_string()
            .into_bytes(),
    )
}
pub(super) fn decrypt(key: &[u8; 32], data: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let env: Json = serde_json::from_slice(data).ok()?;
    if env["v"] != 1 {
        return None;
    }
    let iv: [u8; 12] = base64_decode(field(&env, "iv")).ok()?.try_into().ok()?;
    let tag: [u8; 16] = base64_decode(field(&env, "tag")).ok()?.try_into().ok()?;
    let mut bytes = base64_decode(field(&env, "ct")).ok()?;
    bytes.extend_from_slice(&tag);
    cipher(key)
        .decrypt(&Nonce::from(iv), bytes.as_slice())
        .ok()
        .map(Zeroizing::new)
}
fn verify(key: &[u8; 32], sig: &str, message: &str, ts: &str) -> bool {
    if !ts.parse::<u64>().is_ok_and(|t| now().abs_diff(t) <= 60_000) || sig.len() != 64 {
        return false;
    }
    let Ok(bytes) = hex::decode(sig) else {
        return false;
    };
    let Ok(mut mac) = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(key) else {
        return false;
    };
    mac.update(message.as_bytes());
    mac.verify_slice(&bytes).is_ok()
}
pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && !platform::reserved(id)
}
impl Runtime {
    pub(super) fn pair(&self, p: &Json, epoch: u64) -> Json {
        let id = field(p, "deviceId").trim();
        let name: String = field(p, "name")
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        let ts = p["ts"]
            .as_u64()
            .map_or_else(|| field(p, "ts").to_string(), |v| v.to_string());
        let code = field(p, "pairCode");
        let mut s = lock(&self.state);
        let Some(pair) = s.pair.as_ref() else {
            return fail("pair_expired");
        };
        if !self.active(epoch)
            || !s.cfg.enabled
            || !valid_id(id)
            || pair.expires < now()
            || code != pair.code
        {
            return fail("invalid_pair_code");
        }
        let key = Zeroizing::new(session_key(pair.secret.as_ref()));
        if !verify(&key, field(p, "sig"), &format!("{code}|{id}|{ts}"), &ts) {
            return fail("bad_signature");
        }
        let secret = Zeroizing::new(base64_encode(pair.secret.as_ref()));
        let Ok(protected_secret) = dpapi_protect_utf8(&secret) else {
            return fail("dpapi_failed");
        };
        let mut cfg = s.cfg.clone();
        cfg.devices.retain(|d| d.device_id != id);
        cfg.devices.push(Device {
            device_id: id.into(),
            name,
            protected_secret,
            fingerprint: sha256_hex(pair.secret.as_ref())[..16].into(),
            paired_at_ms: now(),
            last_seen_ms: now(),
            key: Some(key),
        });
        if cfg.save(&self.dir).is_err() {
            return fail("settings_write_failed");
        }
        if let Some(old) = s.clients.remove(id) {
            old.close()
        }
        // A fresh pairing with an existing ID must never inherit pending
        // material or outstanding file permissions from the previous key.
        for p in &mut s.queue {
            p.targets.retain(|device| device != id);
        }
        for f in s.offers.values_mut() {
            f.targets.retain(|device| device != id);
        }
        s.pair = None;
        s.cfg = cfg;
        json!({"ok":true,"deviceId":s.cfg.installation,"name":machine(),"port":s.cfg.port})
    }
    pub(super) fn authenticate(
        &self,
        method: &str,
        path: &str,
        id: &str,
        ts: &str,
        sig: &str,
        epoch: u64,
    ) -> Option<Device> {
        let mut s = lock(&self.state);
        if !self.active(epoch) || !s.cfg.enabled {
            return None;
        }
        let d = s.cfg.devices.iter_mut().find(|d| d.device_id == id)?;
        if !verify(d.key.as_ref()?, sig, &format!("{method}\n{path}\n{ts}"), ts) {
            return None;
        }
        d.last_seen_ms = now();
        Some(d.clone())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn companion_auth_window_and_signature() {
        let k = session_key(&[7; 32]);
        let ts = now().to_string();
        let text = format!("GET\n/ws/v1\n{ts}");
        let sig = t3k_backup::crypto::hmac_sha256_hex(&k, text.as_bytes());
        assert!(verify(&k, &sig, &text, &ts));
        assert!(!verify(&k, &sig, &text, "0"));
        assert!(!verify(&k, &sig, "GET\n/api/v1/files", &ts));
    }
    #[test]
    fn android_envelope_layout_and_invalid_tag() {
        let k = session_key(&[8; 32]);
        let msg = "中文配对".as_bytes();
        let wire = encrypt(&k, msg).unwrap();
        assert_eq!(decrypt(&k, &wire).unwrap().as_slice(), msg);
        assert!(decrypt(&[0; 32], &wire).is_none());
        let mut env: Json = serde_json::from_slice(&wire).unwrap();
        env["tag"] = json!(base64_encode(&[0; 16]));
        assert!(decrypt(&k, &serde_json::to_vec(&env).unwrap()).is_none());
    }
}

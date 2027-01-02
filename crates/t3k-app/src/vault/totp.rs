//! Offline RFC 6238 TOTP generator for the local password vault.
//! Secrets remain inside the main process and are zeroized on drop.
use super::Result;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Sha256, Sha512};
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

const BAD_TOTP: &str = "2FA 密钥或 otpauth:// 链接无效，请检查 Base32 密钥格式。";
const MAX_TOTP_LEN: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Algorithm {
    Sha1,
    Sha256,
    Sha512,
}

pub(super) struct TotpSpec {
    secret: Zeroizing<Vec<u8>>,
    algorithm: Algorithm,
    digits: u32,
    period: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TotpCode {
    pub code: String,
    pub remaining_secs: u64,
    pub period: u64,
}

fn decode_base32(input: &str) -> Option<Zeroizing<Vec<u8>>> {
    let mut cleaned = Zeroizing::new(Vec::with_capacity(input.len()));
    for b in input.bytes() {
        match b {
            b' ' | b'-' | b'\t' | b'\r' | b'\n' | b'=' => continue,
            b'A'..=b'Z' => cleaned.push(b - b'A'),
            b'a'..=b'z' => cleaned.push(b - b'a'),
            b'2'..=b'7' => cleaned.push(b - b'2' + 26),
            _ => return None,
        }
    }
    if cleaned.len() < 8 {
        return None;
    }
    let mut out = Zeroizing::new(Vec::with_capacity(cleaned.len() * 5 / 8));
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for &val in cleaned.iter() {
        buf = (buf << 5) | u32::from(val);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    if out.is_empty() {
        return None;
    }
    Some(out)
}

pub(super) fn parse_spec(raw: &str) -> Result<TotpSpec> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_TOTP_LEN || trimmed.contains(['\0', '\r', '\n']) {
        return Err(BAD_TOTP);
    }
    if trimmed.len() >= 10 && trimmed[..10].eq_ignore_ascii_case("otpauth://") {
        let parsed = Url::parse(trimmed).map_err(|_| BAD_TOTP)?;
        if !parsed
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("totp"))
        {
            return Err(BAD_TOTP);
        }
        let mut secret_raw = Zeroizing::new(String::new());
        let mut algorithm = Algorithm::Sha1;
        let mut digits: u32 = 6;
        let mut period: u64 = 30;
        for (k, v) in parsed.query_pairs() {
            if k.eq_ignore_ascii_case("secret") {
                *secret_raw = v.into_owned();
            } else if k.eq_ignore_ascii_case("algorithm") {
                algorithm = match v.trim().to_ascii_uppercase().as_str() {
                    "" | "SHA1" | "SHA-1" => Algorithm::Sha1,
                    "SHA256" | "SHA-256" => Algorithm::Sha256,
                    "SHA512" | "SHA-512" => Algorithm::Sha512,
                    _ => return Err(BAD_TOTP),
                };
            } else if k.eq_ignore_ascii_case("digits") {
                digits = v.trim().parse::<u32>().map_err(|_| BAD_TOTP)?;
                if !matches!(digits, 6 | 8) {
                    return Err(BAD_TOTP);
                }
            } else if k.eq_ignore_ascii_case("period") {
                period = v.trim().parse::<u64>().map_err(|_| BAD_TOTP)?;
                if !(15..=300).contains(&period) {
                    return Err(BAD_TOTP);
                }
            }
        }
        let secret = decode_base32(&secret_raw).ok_or(BAD_TOTP)?;
        return Ok(TotpSpec {
            secret,
            algorithm,
            digits,
            period,
        });
    }
    let secret = decode_base32(trimmed).ok_or(BAD_TOTP)?;
    Ok(TotpSpec {
        secret,
        algorithm: Algorithm::Sha1,
        digits: 6,
        period: 30,
    })
}

pub(super) fn validate_raw(raw: &str) -> Result<Zeroizing<String>> {
    let trimmed = raw.trim();
    let _ = parse_spec(trimmed)?;
    Ok(Zeroizing::new(trimmed.to_owned()))
}

fn hmac_sha1(key: &[u8], msg: &[u8]) -> [u8; 20] {
    const BLOCK: usize = 64;
    let mut k_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let digest = sha1_smol::Sha1::from(key).digest().bytes();
        k_block[..20].copy_from_slice(&digest);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = sha1_smol::Sha1::new();
    inner.update(&ipad);
    inner.update(msg);
    let inner_hash = inner.digest().bytes();

    let mut outer = sha1_smol::Sha1::new();
    outer.update(&opad);
    outer.update(&inner_hash);
    let out = outer.digest().bytes();

    k_block.zeroize();
    ipad.zeroize();
    opad.zeroize();
    out
}

fn dynamic_truncate(mac: &[u8], digits: u32) -> String {
    let offset = (mac[mac.len() - 1] & 0x0f) as usize;
    let bin = (u32::from(mac[offset] & 0x7f) << 24)
        | (u32::from(mac[offset + 1]) << 16)
        | (u32::from(mac[offset + 2]) << 8)
        | u32::from(mac[offset + 3]);
    let modulo = 10u32.pow(digits);
    let value = bin % modulo;
    format!("{value:0width$}", width = digits as usize)
}

pub(super) fn generate_at(raw: &str, unix_secs: u64) -> Result<TotpCode> {
    let spec = parse_spec(raw)?;
    let counter = (unix_secs / spec.period).to_be_bytes();
    let code = match spec.algorithm {
        Algorithm::Sha1 => {
            let mut mac = hmac_sha1(&spec.secret, &counter);
            let s = dynamic_truncate(&mac, spec.digits);
            mac.zeroize();
            s
        }
        Algorithm::Sha256 => {
            let mut mac = Hmac::<Sha256>::new_from_slice(&spec.secret).map_err(|_| BAD_TOTP)?;
            mac.update(&counter);
            let mut out = mac.finalize().into_bytes();
            let s = dynamic_truncate(&out, spec.digits);
            out.zeroize();
            s
        }
        Algorithm::Sha512 => {
            let mut mac = Hmac::<Sha512>::new_from_slice(&spec.secret).map_err(|_| BAD_TOTP)?;
            mac.update(&counter);
            let mut out = mac.finalize().into_bytes();
            let s = dynamic_truncate(&out, spec.digits);
            out.zeroize();
            s
        }
    };
    let remaining_secs = spec.period - (unix_secs % spec.period);
    Ok(TotpCode {
        code,
        remaining_secs,
        period: spec.period,
    })
}

pub(super) fn generate_now(raw: &str) -> Result<TotpCode> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    generate_at(raw, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238 Appendix B test secrets (Base32 encoded):
    // SHA1:   "12345678901234567890" -> GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ
    // SHA256: "12345678901234567890123456789012" -> GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA====
    // SHA512: 64 bytes of "1234567890..." -> GEZDGNBVGY3TQOJQ...
    #[test]
    fn rfc6238_sha1_and_sha256_test_vectors() {
        let sha1_uri =
            "otpauth://totp/Test:user?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=8&period=30&algorithm=SHA1";
        assert_eq!(generate_at(sha1_uri, 59).unwrap().code, "94287082");
        assert_eq!(generate_at(sha1_uri, 1111111109).unwrap().code, "07081804");
        assert_eq!(generate_at(sha1_uri, 1234567890).unwrap().code, "89005924");

        let sha256_uri =
            "otpauth://totp/Test:user?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA====&digits=8&period=30&algorithm=SHA256";
        assert_eq!(generate_at(sha256_uri, 59).unwrap().code, "46119246");
        assert_eq!(generate_at(sha256_uri, 1111111109).unwrap().code, "68084774");
    }

    #[test]
    fn accepts_spaced_lowercase_base32_and_rejects_invalid_inputs() {
        let a = generate_at("gezd-gnbv gy3t qojq gezd gnbv gy3t qojq", 59).unwrap();
        let b = generate_at("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", 59).unwrap();
        assert_eq!(a.code, b.code);
        assert_eq!(a.code.len(), 6);
        assert_eq!(a.remaining_secs, 1);

        assert!(parse_spec("").is_err());
        assert!(parse_spec("INVALID!1890").is_err());
        assert!(parse_spec("otpauth://hotp/Test?secret=GEZDGNBVGY3TQOJQ").is_err());
        assert!(parse_spec("otpauth://totp/Test?secret=GEZDGNBVGY3TQOJQ&digits=7").is_err());
    }
}

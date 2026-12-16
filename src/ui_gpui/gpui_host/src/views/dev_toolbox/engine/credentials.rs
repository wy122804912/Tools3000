use super::{json, Options, ToolError};
use base64::{
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
    Engine,
};

const GROUPS: [&[u8]; 4] = [
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZ",
    b"abcdefghijklmnopqrstuvwxyz",
    b"0123456789",
    br##"!"#$%&'()*+,-./:;<=>?@[\]^_`{|}~"##,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Password {
    pub length: usize,
    pub count: usize,
    pub groups: [bool; 4],
}
impl Default for Password {
    fn default() -> Self {
        Self {
            length: 16,
            count: 1,
            groups: [true; 4],
        }
    }
}
impl Password {
    pub(super) fn generate(self) -> Result<String, ToolError> {
        if !(1..=256).contains(&self.length) {
            return Err(ToolError::new("长度须为 1 至 256 的整数"));
        }
        if !(1..=1000).contains(&self.count) {
            return Err(ToolError::new("数量须为 1 至 1000 的整数"));
        }
        let mut alphabet = Vec::new();
        let mut required = 0u8;
        for (i, group) in GROUPS.iter().enumerate() {
            if self.groups[i] {
                required |= 1 << i;
                alphabet.extend(group.iter().map(|&b| (b, 1u8 << i)));
            }
        }
        if required == 0 {
            return Err(ToolError::new("请至少选择一种字符类型"));
        }
        if self.length < required.count_ones() as usize {
            return Err(ToolError::new("密码长度不能小于所选类型的数量"));
        }
        // 拒绝不满一个字母表的尾段，消除取模偏差。整行重采样使所有满足条件的密码等概率。
        let bound = 256 - 256 % alphabet.len();
        let mut pool = [0u8; 1024];
        let mut cursor = pool.len();
        let mut result = String::with_capacity((self.length + 1) * self.count);
        for n in 0..self.count {
            if n > 0 {
                result.push('\n');
            }
            let start = result.len();
            loop {
                let mut seen = 0;
                while result.len() - start < self.length {
                    if cursor == pool.len() {
                        getrandom::fill(&mut pool)
                            .map_err(|_| ToolError::new("无法获取系统随机数"))?;
                        cursor = 0;
                    }
                    let r = usize::from(pool[cursor]);
                    cursor += 1;
                    if r < bound {
                        let (ch, group) = alphabet[r % alphabet.len()];
                        result.push(ch as char);
                        seen |= group;
                    }
                }
                if seen == required {
                    break;
                }
                result.truncate(start);
            }
        }
        Ok(result)
    }
}

fn decode(segment: &str) -> Result<Vec<u8>, ToolError> {
    let encoding = if segment.ends_with('=') {
        URL_SAFE
    } else {
        URL_SAFE_NO_PAD
    };
    encoding
        .decode(segment)
        .map_err(|_| ToolError::new("无效的 Base64URL 编码"))
}

fn object(segment: &str, error: &str) -> Result<String, ToolError> {
    let text = String::from_utf8(decode(segment)?).map_err(|_| ToolError::new(error))?;
    let compact = json::format(
        &text,
        Options {
            pretty: false,
            ..Default::default()
        },
    )
    .map_err(|_| ToolError::new(error))?;
    if !compact.starts_with('{') {
        return Err(ToolError::new(error));
    }
    Ok(compact)
}

// 仅本地解码。保留原始 JSON 词法，尤其是超过 JavaScript 安全整数范围的 ID。
pub(super) fn token(input: &str) -> Result<String, ToolError> {
    let text = input.trim();
    let jwt = match text.split_once(char::is_whitespace) {
        Some((prefix, rest)) if prefix.eq_ignore_ascii_case("Bearer") => rest.trim_start(),
        _ => text,
    };
    let mut parts = jwt.split('.');
    let (header, payload, signature) =
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(h), Some(p), Some(s), None) if !h.is_empty() && !p.is_empty() => (h, p, s),
            (_, _, _, Some(_)) if parts.next().is_some() => {
                return Err(ToolError::new("仅支持三段式 JWT，不支持加密令牌"))
            }
            _ => return Err(ToolError::new("无效的 JWT 格式，需要三个部分")),
        };
    let header = object(header, "令牌头必须是 JSON 对象")?;
    let payload = object(payload, "载荷必须是 JSON 对象")?;
    decode(signature).map_err(|_| ToolError::new("签名格式无效"))?;
    // 时间注释只做辅助展示，绝不用于重建原始载荷或推断凭据有效性。
    let mut dates = serde_json::Map::new();
    if let Ok(claims) = serde_json::from_str::<serde_json::Value>(&payload) {
        for field in ["iat", "nbf", "exp"] {
            if let Some(time) = claims
                .get(field)
                .and_then(|n| n.as_i64())
                .and_then(|n| chrono::DateTime::from_timestamp(n, 0))
            {
                dates.insert(
                    field.into(),
                    time.format("%Y-%m-%d %H:%M:%S UTC").to_string().into(),
                );
            }
        }
    }
    let times = if dates.is_empty() {
        String::new()
    } else {
        format!(r#","timestamps":{}"#, serde_json::Value::Object(dates))
    };
    let combined =
        format!(r#"{{"header":{header},"payload":{payload},"signature":"{signature}"{times}}}"#);
    json::format(&combined, Options::default()).map_err(|_| ToolError::new("载荷必须是 JSON 对象"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_password_respects_all_selected_groups_and_no_others() {
        for mask in 1..16 {
            let groups = std::array::from_fn(|i| mask & (1 << i) != 0);
            let length = groups.iter().filter(|&&on| on).count();
            let spec = Password {
                groups,
                length,
                count: 1000,
            };
            let out = spec.generate().unwrap();
            assert_eq!(out.lines().count(), spec.count);
            for line in out.lines() {
                assert_eq!(line.len(), length);
                for (i, set) in GROUPS.iter().enumerate() {
                    assert_eq!(line.bytes().any(|b| set.contains(&b)), groups[i]);
                }
            }
        }
        let result = Password {
            length: 256,
            ..Default::default()
        }
        .generate()
        .unwrap();
        assert_eq!(result.len(), 256);
    }

    #[test]
    fn invalid_parameters_fail_before_generation() {
        for (length, count) in [(0, 1), (3, 1), (257, 1), (16, 0), (16, 1001)] {
            assert!(Password {
                length,
                count,
                ..Default::default()
            }
            .generate()
            .is_err());
        }
        assert!(Password {
            groups: [false; 4],
            ..Default::default()
        }
        .generate()
        .is_err());
    }

    #[test]
    fn jwt_preserves_numbers_unicode_and_duplicates_and_formats_dates() {
        let h = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
        let p = URL_SAFE_NO_PAD
            .encode(r#"{"exp":0,"sub":"测试😊","id":123456789012345678901234,"id":2}"#);
        let formatted = token(&format!(" bEaReR  {h}.{p}.  ")).unwrap();
        assert_eq!(formatted.matches("\"id\"").count(), 2);
        assert!(formatted.contains("123456789012345678901234"));
        assert!(formatted.contains("1970-01-01 00:00:00 UTC"));
        assert!(formatted.contains("测试😊"));
        let padded = URL_SAFE.encode("{}");
        assert!(token(&format!("{padded}.{padded}.AQID")).is_ok());
    }
    #[test]
    fn rejects_encrypted_malformed_and_non_object_tokens() {
        for v in [
            "",
            "a.b",
            "e30.e30.e30.e30.e30",
            "e30.!.AA",
            "e30.e30.!",
            "W10.e30.",
            "e30.W10.",
            "e30..",
            "e30.e30.A",
        ] {
            assert!(token(v).is_err());
        }
    }
}

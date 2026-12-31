use std::fmt::Write;

use base64::{engine::general_purpose::STANDARD, DecodeError, Engine};
use chrono::{DateTime, Local, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Utc};
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

use super::{Encoding, Options, ToolError, Unit};

const URL_ESCAPES: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

pub(super) fn text(input: &str, opts: Options) -> Result<String, ToolError> {
    let plain = match opts.from {
        Encoding::Plain => input.to_owned(),
        Encoding::Unicode => decode_unicode(input)?,
        Encoding::Hex => decode_hex(input)?,
        Encoding::Url => decode_url(input)?,
        Encoding::Base64 => String::from_utf8(decode_base64(input, 0)?).map_err(|err| {
            let index = err.utf8_error().valid_up_to() / 3 * 4;
            ToolError::at(
                input,
                base64_offset(input, index),
                "Base64 does not contain UTF-8 text",
            )
        })?,
    };
    Ok(match opts.to {
        Encoding::Plain => plain,
        Encoding::Unicode => {
            let mut encoded = String::with_capacity(plain.len());
            for unit in plain.encode_utf16() {
                let _ = write!(encoded, "\\u{unit:04X}");
            }
            encoded
        }
        Encoding::Hex => {
            let mut encoded = String::with_capacity(plain.len() * 3);
            for byte in plain.bytes() {
                if !encoded.is_empty() {
                    encoded.push(' ');
                }
                let _ = write!(encoded, "{byte:02X}");
            }
            encoded
        }
        Encoding::Url => utf8_percent_encode(&plain, URL_ESCAPES).to_string(),
        Encoding::Base64 => STANDARD.encode(plain),
    })
}

fn nibble(input: &str, at: usize) -> Result<u8, ToolError> {
    let byte = input.as_bytes().get(at).copied();
    match byte {
        Some(x @ b'0'..=b'9') => Ok(x - b'0'),
        Some(x @ b'a'..=b'f') => Ok(x - b'a' + 10),
        Some(x @ b'A'..=b'F') => Ok(x - b'A' + 10),
        _ => Err(ToolError::at(input, at, "Expected a hexadecimal digit")),
    }
}

fn unicode_unit(input: &str, pos: usize) -> Result<u16, ToolError> {
    if !input[pos..].starts_with("\\u") {
        return Err(ToolError::at(input, pos, "Expected a \\uXXXX escape"));
    }
    let mut code = 0;
    for i in pos + 2..pos + 6 {
        code = code << 4 | u16::from(nibble(input, i)?);
    }
    Ok(code)
}

fn decode_unicode(input: &str) -> Result<String, ToolError> {
    let mut pos = 0;
    let mut out = String::with_capacity(input.len());
    while pos < input.len() {
        if !input[pos..].starts_with('\\') {
            let next = input[pos..].find('\\').map_or(input.len(), |i| pos + i);
            out.push_str(&input[pos..next]);
            pos = next;
            continue;
        }
        let first = unicode_unit(input, pos)?;
        match first {
            0xD800..=0xDBFF => {
                if !input[pos + 6..].starts_with("\\u") {
                    return Err(ToolError::at(input, pos, "Missing low surrogate"));
                }
                let second = unicode_unit(input, pos + 6)?;
                if !(0xDC00..=0xDFFF).contains(&second) {
                    return Err(ToolError::at(input, pos + 6, "Invalid low surrogate"));
                }
                let code =
                    0x10000 + ((u32::from(first) - 0xD800) << 10) + u32::from(second) - 0xDC00;
                out.push(char::from_u32(code).unwrap());
                pos += 12;
            }
            0xDC00..=0xDFFF => return Err(ToolError::at(input, pos, "Unexpected low surrogate")),
            _ => {
                out.push(char::from_u32(first.into()).unwrap());
                pos += 6;
            }
        }
    }
    Ok(out)
}

fn next_hex_byte(input: &str, pos: &mut usize) -> Result<Option<u8>, ToolError> {
    let bytes = input.as_bytes();
    while bytes.get(*pos).is_some_and(u8::is_ascii_whitespace) {
        *pos += 1;
    }
    if *pos == bytes.len() {
        return Ok(None);
    }
    if bytes[*pos..].starts_with(b"\\x") || bytes[*pos..].starts_with(b"\\X") {
        *pos += 2;
    }
    let b = nibble(input, *pos)? << 4 | nibble(input, *pos + 1)?;
    *pos += 2;
    Ok(Some(b))
}

fn decode_hex(input: &str) -> Result<String, ToolError> {
    let mut bytes = Vec::with_capacity(input.len() / 2);
    let mut pos = 0;
    while let Some(b) = next_hex_byte(input, &mut pos)? {
        bytes.push(b);
    }
    String::from_utf8(bytes).map_err(|err| {
        let mut at = 0;
        for _ in 0..=err.utf8_error().valid_up_to() {
            let _ = next_hex_byte(input, &mut at);
        }
        ToolError::at(input, at.saturating_sub(2), "Invalid UTF-8 byte sequence")
    })
}

fn decode_url(input: &str) -> Result<String, ToolError> {
    for (pos, _) in input.match_indices('%') {
        nibble(input, pos + 1)?;
        nibble(input, pos + 2)?;
    }
    percent_decode_str(input)
        .decode_utf8()
        .map(|text| text.into_owned())
        .map_err(|err| {
            let mut pos = 0;
            for _ in 0..err.valid_up_to() {
                pos += if input.as_bytes()[pos] == b'%' { 3 } else { 1 };
            }
            ToolError::at(input, pos, "URL contains invalid UTF-8 bytes")
        })
}

fn base64_offset(input: &str, index: usize) -> usize {
    input
        .bytes()
        .enumerate()
        .filter(|(_, b)| !b.is_ascii_whitespace())
        .nth(index)
        .map_or(input.len(), |(pos, _)| pos)
}

pub(super) fn decode_base64(input: &str, start: usize) -> Result<Vec<u8>, ToolError> {
    let data = &input[start..];
    let compact;
    let bytes = if data.as_bytes().iter().any(u8::is_ascii_whitespace) {
        compact = data
            .bytes()
            .filter(|b| !b.is_ascii_whitespace())
            .collect::<Vec<_>>();
        &compact[..]
    } else {
        data.as_bytes()
    };
    STANDARD.decode(bytes).map_err(|error| {
        let (index, reason) = match error {
            DecodeError::InvalidByte(i, _) => (i, "Invalid Base64 character"),
            DecodeError::InvalidLength(i) => (i, "Invalid Base64 length"),
            DecodeError::InvalidLastSymbol(i, _) => (i, "Invalid final Base64 symbol"),
            DecodeError::InvalidPadding => {
                (bytes.len().saturating_sub(1), "Invalid Base64 padding")
            }
        };
        ToolError::at(input, start + base64_offset(data, index), reason)
    })
}

fn parse_datetime(input: &str, utc: bool) -> Result<DateTime<Utc>, ToolError> {
    if let Ok(t) = DateTime::parse_from_rfc3339(input) {
        return Ok(t.to_utc());
    }
    for format in [
        "%Y-%m-%d %H:%M:%S%.f %:z",
        "%Y-%m-%d %H:%M:%S%.f%z",
        "%Y-%m-%dT%H:%M:%S%.f%z",
    ] {
        if let Ok(t) = DateTime::parse_from_str(input, format) {
            return Ok(t.to_utc());
        }
    }
    let dt = [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
    ]
    .iter()
    .find_map(|f| NaiveDateTime::parse_from_str(input, f).ok())
    .or_else(|| {
        NaiveDate::parse_from_str(input, "%Y-%m-%d")
            .ok()?
            .and_hms_opt(0, 0, 0)
    })
    .ok_or_else(|| ToolError::new("Expected a Unix timestamp or ISO 8601 date and time"))?;
    if utc {
        return Ok(dt.and_utc());
    }
    match Local.from_local_datetime(&dt) {
        LocalResult::Single(t) => Ok(t.to_utc()),
        LocalResult::None => Err(ToolError::new("This local time does not exist")),
        LocalResult::Ambiguous(_, _) => {
            Err(ToolError::new("Ambiguous local time; specify a UTC offset"))
        }
    }
}

pub(super) fn time(input: &str, opts: Options) -> Result<String, ToolError> {
    let trimmed = input.trim();
    let magnitude = trimmed.trim_start_matches(['+', '-']);
    if !magnitude.is_empty() && magnitude.bytes().all(|b| b.is_ascii_digit()) {
        let range_error = || ToolError::new("Timestamp out of range");
        let value = trimmed.parse::<i64>().map_err(|_| range_error())?;
        let milliseconds = match opts.time_unit {
            Unit::Seconds => false,
            Unit::Millis => true,
            Unit::Auto => match magnitude.len() {
                1..=10 => false,
                13 => true,
                _ => {
                    return Err(ToolError::new(
                        "Select seconds or milliseconds for this timestamp",
                    ))
                }
            },
        };
        let dt = if milliseconds {
            DateTime::<Utc>::from_timestamp_millis(value)
        } else {
            DateTime::<Utc>::from_timestamp(value, 0)
        }
        .ok_or_else(range_error)?;
        let fmt = if milliseconds {
            "%Y-%m-%d %H:%M:%S%.3f %:z"
        } else {
            "%Y-%m-%d %H:%M:%S %:z"
        };
        return Ok(if opts.utc {
            dt.format(fmt).to_string()
        } else {
            dt.with_timezone(&Local).format(fmt).to_string()
        });
    }
    let dt = parse_datetime(trimmed, opts.utc)?;
    if opts.time_unit == Unit::Millis || (opts.time_unit == Unit::Auto && trimmed.contains('.')) {
        Ok(dt.timestamp_millis().to_string())
    } else {
        Ok(dt.timestamp().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::{text, time, Encoding::*, Options, Unit::*};

    #[test]
    fn convert_all_text_pairs_and_empty_strings() {
        let formats = [Plain, Unicode, Hex, Url, Base64];
        for source in ["", "你好 🦀\r\n+\t?=/#;%~\\\0"] {
            for from in formats {
                let input = text(
                    source,
                    Options {
                        from: Plain,
                        to: from,
                        ..Default::default()
                    },
                )
                .unwrap();
                for to in formats {
                    let output = text(
                        &input,
                        Options {
                            from,
                            to,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    let plain = text(
                        &output,
                        Options {
                            from: to,
                            to: Plain,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    assert_eq!(plain, source);
                }
            }
        }
        let opts = Options {
            from: Hex,
            to: Plain,
            ..Default::default()
        };
        for example in ["e4bda0", r"\xE4\xBD\xA0", "E4 BD A0"] {
            assert_eq!(text(example, opts).unwrap(), "你");
        }
        assert_eq!(
            text("你好🙂", Options::default()).unwrap(),
            r"\u4F60\u597D\uD83D\uDE42"
        );
        assert_eq!(
            text(
                "a +~/?",
                Options {
                    to: Url,
                    ..Default::default()
                }
            )
            .unwrap(),
            "a%20%2B~%2F%3F"
        );
        assert_eq!(text("+%20", Options { from: Url, ..opts }).unwrap(), "+ ");
    }

    #[test]
    fn invalid_text_reports_offset_in_original_input() {
        for (from, input, pos) in [
            (Unicode, r"\uD800", 0),
            (Unicode, r"\udfff", 0),
            (Unicode, r"\uD800\u4F60", 6),
            (Unicode, r"\u12G4", 4),
            (Url, "%41%FF", 3),
            (Url, "你%XZ", 4),
            (Hex, "61 62 FF", 6),
            (Hex, "61 6", 4),
            (Base64, "Y Q!=", 3),
            (Base64, "/w==", 0),
        ] {
            let err = text(
                input,
                Options {
                    from,
                    to: Plain,
                    ..Default::default()
                },
            )
            .unwrap_err();
            assert_eq!(err.range.start, pos, "{input}");
        }
    }

    #[test]
    fn timestamps_roundtrip_offsets_local_and_utc() {
        for utc in [true, false] {
            let opts = Options {
                utc,
                ..Default::default()
            };
            for raw in ["0", "-1", "1700000000", "1700000000123", "1700000000000"] {
                let formatted = time(raw, opts).unwrap();
                assert_eq!(time(&formatted, opts).unwrap(), raw);
            }
            assert_eq!(time("1970-01-01T08:00:00+08:00", opts).unwrap(), "0");
            assert_eq!(time("1970-01-01T00:00:01.123Z", opts).unwrap(), "1123");
            assert!(time("2023-02-29", opts).is_err());
            assert!(time("170000000000", opts).is_err());
        }
        let opts = Options {
            utc: true,
            time_unit: Millis,
            ..Default::default()
        };
        assert_eq!(time("1970-01-01 00:00:01", opts).unwrap(), "1000");
        assert_eq!(time("-1", opts).unwrap(), "1969-12-31 23:59:59.999 +00:00");
        assert_eq!(
            time(
                "1970-01-01T00:00:01.123Z",
                Options {
                    time_unit: Seconds,
                    ..opts
                }
            )
            .unwrap(),
            "1"
        );
    }
}

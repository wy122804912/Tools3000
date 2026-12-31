//! Parse the subset used by browsers' “Copy as cURL (bash)”. The original
//! command is never evaluated. Only known directives reach curl's stdin.
use super::ToolError;

#[cfg(test)]
mod tests;

const SYNTAX: &str = "Invalid Bash cURL";
const UNKNOWN: &str = "Unsupported cURL option";
const URL: &str = "Expected one HTTP or HTTPS URL";
const UNSAFE: &str = "Unsafe cURL input";

pub(super) struct Parsed {
    pub config: String,
    pub method: String,
    pub host: String,
}

#[derive(PartialEq, Clone, Copy)]
enum Quote {
    None,
    Single,
    Double,
    Ansi,
}

struct Word {
    value: String,
    start: usize,
}

// Bash ANSI-C quoting can represent a UTF-8 sequence as several escaped
// bytes. Check UTF-8 only after reassembling the entire argument.
fn ansi_escape(bytes: &[u8], i: &mut usize, out: &mut Vec<u8>) -> Option<()> {
    let ch = *bytes.get(*i)?;
    *i += 1;
    match ch {
        b'n' => out.push(b'\n'),
        b'r' => out.push(b'\r'),
        b't' => out.push(b'\t'),
        b'\\' | b'\'' | b'"' | b'?' => out.push(ch),
        b'0'..=b'7' | b'x' | b'u' | b'U' => {
            let (radix, count) = match ch {
                b'x' => (16, 2),
                b'u' => (16, 4),
                b'U' => (16, 8),
                _ => {
                    *i -= 1;
                    (8, 3)
                }
            };
            let mut n = 0;
            let begin = *i;
            for _ in 0..count {
                let Some(digit) = bytes.get(*i).and_then(|b| (*b as char).to_digit(radix)) else {
                    break;
                };
                n = n * radix + digit;
                *i += 1;
            }
            if begin == *i {
                return None;
            }
            if matches!(ch, b'u' | b'U') {
                let mut buf = [0; 4];
                out.extend_from_slice(char::from_u32(n)?.encode_utf8(&mut buf).as_bytes());
            } else {
                out.push(u8::try_from(n).ok()?);
            }
        }
        _ => return None,
    }
    Some(())
}

fn words(input: &str) -> Result<Vec<Word>, ToolError> {
    let bytes = input.trim_end_matches(['\n', '\r']).as_bytes();
    let mut words = Vec::new();
    let mut i = input.len() - input.trim_start().len();
    while i < bytes.len() {
        if matches!(bytes[i], b' ' | b'\t') {
            i += 1;
            continue;
        }
        let mut start = i;
        let mut value = Vec::new();
        let mut quote = Quote::None;
        let mut opened = 0;
        let mut has_word = false;
        while i < bytes.len() {
            let at = i;
            let ch = bytes[i];
            i += 1;
            match (quote, ch) {
                (Quote::None, b' ' | b'\t') => break,
                (Quote::Single | Quote::Ansi, b'\'') | (Quote::Double, b'"') => quote = Quote::None,
                (Quote::Ansi, b'\\') => {
                    ansi_escape(bytes, &mut i, &mut value)
                        .ok_or_else(|| ToolError::at(input, at, SYNTAX))?;
                }
                (Quote::Single | Quote::Ansi, _) => value.push(ch),
                (Quote::None, b'\'') => {
                    opened = at;
                    quote = Quote::Single;
                }
                (Quote::None, b'"') => {
                    opened = at;
                    quote = Quote::Double;
                }
                (Quote::None, b'$') if bytes.get(i) == Some(&b'\'') => {
                    opened = at;
                    i += 1;
                    quote = Quote::Ansi;
                }
                (_, b'\\') => {
                    let next = *bytes
                        .get(i)
                        .ok_or_else(|| ToolError::at(input, at, SYNTAX))?;
                    i += 1;
                    if next == b'\n' || (next == b'\r' && bytes.get(i) == Some(&b'\n')) {
                        if next == b'\r' {
                            i += 1;
                        }
                        if !has_word {
                            start = i;
                        }
                        continue;
                    }
                    if quote == Quote::Double && !matches!(next, b'\\' | b'"' | b'$' | b'\x60') {
                        value.push(b'\\');
                    }
                    value.push(next);
                }
                (_, b'$')
                    if bytes.get(i).is_some_and(|b| {
                        b.is_ascii_alphanumeric() || b"_{(*@#?!-$[".contains(b)
                    }) =>
                {
                    return Err(ToolError::at(input, at, UNSAFE))
                }
                (_, b'\x60')
                | (Quote::None, b';' | b'|' | b'&' | b'<' | b'>' | b'(' | b')' | b'\n' | b'\r') => {
                    return Err(ToolError::at(input, at, UNSAFE));
                }
                _ => value.push(ch),
            }
            has_word = true;
        }
        if quote != Quote::None {
            return Err(ToolError::at(input, opened, SYNTAX));
        }
        if has_word {
            if words.len() >= 4096
                || value
                    .iter()
                    .any(|b| b.is_ascii_control() && !matches!(*b, b'\r' | b'\n' | b'\t'))
            {
                return Err(ToolError::at(input, start, UNSAFE));
            }
            let value =
                String::from_utf8(value).map_err(|_| ToolError::at(input, start, SYNTAX))?;
            words.push(Word { value, start });
        }
    }
    Ok(words)
}

fn host(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || url.contains(['\\', '"'])
        || url.chars().any(char::is_whitespace)
    {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let port = if let Some(ip) = authority.strip_prefix('[') {
        let (addr, tail) = ip.split_once(']')?;
        addr.parse::<std::net::Ipv6Addr>().ok()?;
        if tail.is_empty() {
            None
        } else {
            Some(tail.strip_prefix(':')?)
        }
    } else {
        let (name, port) = authority
            .split_once(':')
            .map_or((authority, None), |(h, p)| (h, Some(p)));
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || ".-_".contains(c))
        {
            return None;
        }
        port
    };
    if let Some(port) = port {
        if !port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().ok()? == 0 {
            return None;
        }
    }
    Some(authority)
}

// curl --config has its own quoting rules. A quoted value always occupies
// one physical line, even for multiline JSON or an escaped trailing slash.
fn directive(config: &mut String, key: &str, value: &str) {
    config.push_str(key);
    config.push_str(" = \"");
    for c in value.chars() {
        match c {
            '"' => config.push_str("\\\""),
            '\\' => config.push_str("\\\\"),
            '\n' => config.push_str("\\n"),
            '\r' => config.push_str("\\r"),
            '\t' => config.push_str("\\t"),
            _ => config.push(c),
        }
    }
    config.push_str("\"\n");
}

#[derive(Default)]
struct Builder {
    config: String,
    host: Option<String>,
    method: Option<String>,
    head: bool,
    get: bool,
    data: bool,
}

impl Builder {
    fn value(&mut self, key: &str, value: &str) -> Result<(), &'static str> {
        let file = value.trim_start().starts_with('@');
        match key {
            "data" | "data-binary" | "data-raw" | "data-urlencode" | "json" => {
                // @file and name@file are special for --data-urlencode, but
                // e.g. email=a@example.com and --data-raw '@text' are literals.
                if (key == "data-urlencode" && value.split('=').next().unwrap_or("").contains('@'))
                    || (file && !matches!(key, "data-raw" | "data-urlencode"))
                {
                    return Err(UNSAFE);
                }
                self.data = true;
            }
            _ if value.contains(['\r', '\n']) => return Err(UNSAFE),
            "url" => {
                if self.host.is_some() {
                    return Err(URL);
                }
                self.host = Some(host(value).ok_or(URL)?.to_owned());
            }
            "request" => {
                let method = value.to_ascii_uppercase();
                if !matches!(
                    method.as_str(),
                    "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS"
                ) {
                    return Err(UNKNOWN);
                }
                self.method = Some(method);
            }
            "header" => {
                if file {
                    return Err(UNSAFE);
                }
                let name = value
                    .split_once(':')
                    .map(|(k, _)| k)
                    .or_else(|| value.strip_suffix(';'))
                    .ok_or(SYNTAX)?;
                if name.is_empty()
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_\x60|~".contains(&b))
                {
                    return Err(SYNTAX);
                }
            }
            // Without an equals sign curl interprets the cookie argument as a file.
            "cookie" if file || !value.contains('=') => return Err(UNSAFE),
            // A missing password would make curl attempt interactive input.
            "user" if !value.contains(':') || value.starts_with(':') => return Err(UNSAFE),
            "cookie" | "user" | "user-agent" | "referer" => {}
            _ => return Err(UNKNOWN),
        }
        directive(&mut self.config, key, value);
        Ok(())
    }
}

pub(super) fn parse(input: &str) -> Result<Parsed, ToolError> {
    let mut args = words(input)?.into_iter().peekable();
    if args.peek().is_some_and(|w| w.value == "$") {
        args.next();
    }
    let cmd = args.next().ok_or_else(|| ToolError::at(input, 0, SYNTAX))?;
    if !matches!(cmd.value.as_str(), "curl" | "curl.exe") {
        return Err(ToolError::at(input, cmd.start, SYNTAX));
    }
    let mut req = Builder::default();
    let mut positional = false;
    while let Some(word) = args.next() {
        let err = |msg| ToolError::at(input, word.start, msg);
        let token = word.value.as_str();
        if positional || !token.starts_with('-') {
            req.value("url", token).map_err(err)?;
            continue;
        }
        if token == "--" {
            positional = true;
            continue;
        }
        // Preserve short option clusters such as -sSL and -sXPOST.
        let long = token.starts_with("--");
        let mut rest = &token[if long { 2 } else { 1 }..];
        loop {
            let (option, attached) = if long {
                rest.split_once('=')
                    .map_or((rest, None), |(k, v)| (k, Some(v)))
            } else {
                if !rest.as_bytes().first().is_some_and(u8::is_ascii) {
                    return Err(err(UNKNOWN));
                }
                let (opt, tail) = rest.split_at(1);
                rest = tail;
                (opt, (!tail.is_empty()).then_some(tail))
            };
            let key = match (long, option) {
                (false, "s" | "S" | "g" | "q")
                | (true, "silent" | "show-error" | "globoff" | "disable") => "",
                (false, "L") | (true, "location") => "location\n",
                (false, "G") | (true, "get") => {
                    req.get = true;
                    "get\n"
                }
                (false, "I") | (true, "head") => {
                    req.head = true;
                    "head\n"
                }
                (true, "compressed") => "compressed\n",
                (true, "http1.1") => "http1.1\n",
                (true, "path-as-is") => "path-as-is\n",
                (true, "url") => "url",
                (false, "X") | (true, "request") => "request",
                (false, "H") | (true, "header") => "header",
                (false, "A") | (true, "user-agent") => "user-agent",
                (false, "e") | (true, "referer") => "referer",
                (false, "u") | (true, "user") => "user",
                (false, "b") | (true, "cookie") => "cookie",
                (false, "d") | (true, "data" | "data-ascii") => "data",
                (true, "data-raw") => "data-raw",
                (true, "data-binary") => "data-binary",
                (true, "data-urlencode") => "data-urlencode",
                (true, "json") => "json",
                _ => return Err(err(UNKNOWN)),
            };
            if key.is_empty() || key.ends_with('\n') {
                if long && attached.is_some() {
                    return Err(err(SYNTAX));
                }
                req.config.push_str(key);
            } else {
                if let Some(value) = attached {
                    req.value(key, value).map_err(err)?;
                } else {
                    let arg = args.next().ok_or_else(|| err(SYNTAX))?;
                    req.value(key, &arg.value)
                        .map_err(|m| ToolError::at(input, arg.start, m))?;
                }
                break;
            }
            if long || rest.is_empty() {
                break;
            }
        }
    }
    let default = if req.head {
        "HEAD"
    } else if req.data && !req.get {
        "POST"
    } else {
        "GET"
    };
    Ok(Parsed {
        config: req.config,
        method: req.method.unwrap_or_else(|| default.into()),
        host: req
            .host
            .ok_or_else(|| ToolError::at(input, cmd.start, URL))?,
    })
}

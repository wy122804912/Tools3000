//! A single explicit HTTP transfer. The pasted command is never passed to a shell.
//! Only the validated options go into curl's stdin. Process arguments and error
//! messages contain no URL, headers or request body.
mod parse;

use super::{json, Options, Output, ToolError, MAX_INPUT_BYTES};
use std::{
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub elapsed_ms: u64,
    pub method: String,
    pub host: String,
    pub body: String,
}

/// Dropping the UI handle cancels the worker on edit, clear or tool switch.
#[derive(Default)]
pub struct PendingRequest(pub Arc<AtomicBool>);

impl Drop for PendingRequest {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

pub fn http_output(http: HttpResponse, options: Options) -> Output {
    let (output, format) = match json::format(
        &http.body,
        Options {
            pretty: true,
            ..options
        },
    ) {
        Ok(pretty) => (pretty, "json"),
        Err(_) => (http.body.clone(), "text"),
    };
    Output {
        output,
        format: format.into(),
        http: Some(http),
        ..Default::default()
    }
}

fn system_curl() -> Result<PathBuf, ToolError> {
    let mut buf = [0u16; 512];
    let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if len == 0 || len >= buf.len() {
        return Err(ToolError::new("System cURL unavailable"));
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&buf[..len])).join("curl.exe"))
}

fn exit_error(code: Option<i32>) -> ToolError {
    ToolError::new(match code {
        Some(3) => "Expected one HTTP or HTTPS URL",
        Some(28) => "HTTP timeout",
        Some(35 | 51 | 58 | 60 | 77 | 83 | 90 | 91) => "HTTP TLS error",
        Some(63) => "HTTP response too large",
        Some(2 | 4 | 48) => "Unsupported cURL option",
        _ => "HTTP request failed",
    })
}

pub fn send_curl(
    input: &str,
    options: Options,
    cancelled: &AtomicBool,
) -> Result<Output, ToolError> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(ToolError::new("Input exceeds 10 MiB"));
    }
    let parsed = parse::parse(input)?;
    let failed = || ToolError::new("HTTP request failed");
    if cancelled.load(Ordering::Acquire) {
        return Err(failed());
    }
    let start = Instant::now();
    let mut child = Command::new(system_curl()?)
        // -q must be first to opt out of all user curlrc settings.
        .args([
            "-q",
            "--silent",
            "--globoff",
            "--proto",
            "=http,https",
            "--noproxy",
            "localhost,127.0.0.1,::1",
            "--proto-redir",
            "=http,https",
            "--max-redirs",
            "5",
            "--connect-timeout",
            "10",
            "--max-time",
            "30",
            "--max-filesize",
            &MAX_INPUT_BYTES.to_string(),
            "--output",
            "-",
            "--write-out",
            "%{http_code}",
            "--config",
            "-",
        ])
        .env_remove("SSLKEYLOGFILE")
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ToolError::new("System cURL unavailable"))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    let mut data = Vec::new();
    // Drain the pipe concurrently. Limit decoded bytes independently of the
    // server's Content-Length (chunked and compressed bodies may exceed it).
    let (status, written, read) = thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(parsed.config.as_bytes()));
        let buf = &mut data;
        let reader =
            scope.spawn(move || stdout.take((MAX_INPUT_BYTES + 4) as u64).read_to_end(buf));
        let result = loop {
            let timeout = start.elapsed() >= Duration::from_secs(33);
            if timeout || cancelled.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                break Err(if timeout {
                    ToolError::new("HTTP timeout")
                } else {
                    failed()
                });
            }
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => thread::sleep(Duration::from_millis(15)),
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(failed());
                }
            }
        };
        (result, writer.join(), reader.join())
    });
    let status = status?;
    if data.len() > MAX_INPUT_BYTES + 3 {
        return Err(ToolError::new("HTTP response too large"));
    }
    if !status.success() {
        return Err(exit_error(status.code()));
    }
    if !matches!(read, Ok(Ok(_))) || !matches!(written, Ok(Ok(()))) || data.len() < 3 {
        return Err(failed());
    }
    // Exactly three trailing ASCII digits from --write-out, never a delimiter
    // that could accidentally collide with the JSON or a multiline text body.
    let end = data.len() - 3;
    let status = std::str::from_utf8(&data[end..])
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|n| (100..=599).contains(n))
        .ok_or_else(failed)?;
    data.truncate(end);
    let body = String::from_utf8(data).map_err(|_| ToolError::new("HTTP response is not UTF-8"))?;
    if body.contains('\0') {
        return Err(ToolError::new("HTTP response is not UTF-8"));
    }
    Ok(http_output(
        HttpResponse {
            method: parsed.method,
            host: parsed.host,
            body,
            status,
            elapsed_ms: start.elapsed().as_millis() as u64,
        },
        options,
    ))
}

#[cfg(test)]
mod tests;

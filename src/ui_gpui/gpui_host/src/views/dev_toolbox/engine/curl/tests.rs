use super::*;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;

fn options() -> Options {
    Options {
        tool: super::super::Tool::Curl,
        ..Default::default()
    }
}

// Tests never contact an external endpoint. Bind before calling curl so no
// startup race or hardcoded port is involved.
fn local_response(status: u16, body: &'static str, args: &str) -> (Output, String, String) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let worker = thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(6);
        let mut socket = loop {
            if let Ok((client, _)) = listener.accept() {
                break client;
            }
            assert!(Instant::now() < until, "no loopback request");
            thread::sleep(Duration::from_millis(5));
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut reader = BufReader::new(&socket);
        let mut header = String::new();
        while !header.ends_with("\r\n\r\n") {
            assert!(reader.read_line(&mut header).unwrap() > 0);
        }
        let len = header
            .lines()
            .filter_map(|s| s.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .map(|(_, v)| v.trim().parse::<usize>().unwrap())
            .unwrap_or(0);
        let mut payload = vec![0; len];
        reader.read_exact(&mut payload).unwrap();
        write!(
            socket,
            "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        (header, String::from_utf8(payload).unwrap())
    });
    let command = format!("curl 'http://{address}/sample?a=1&b=2' {args}");
    let result = send_curl(&command, options(), &AtomicBool::new(false)).unwrap();
    let (headers, payload) = worker.join().unwrap();
    (result, headers, payload)
}

#[test]
fn chrome_post_preserves_json_and_formats_even_an_http_error() {
    let (result, headers, payload) = local_response(
        422,
        r#"{"id":900719925474099312345,"id":7,"text":"\u4f60"}"#,
        "\\\r\n  -H 'X-Test: demo' \\\r\n  -b 'test=mock' \\\r\n  --data-raw '{\"message\":\"你好\"}'",
    );
    assert!(headers.starts_with("POST /sample?a=1&b=2 HTTP/"));
    assert!(headers.contains("X-Test: demo"));
    assert!(headers.contains("Cookie: test=mock"));
    assert_eq!(payload, r#"{"message":"你好"}"#);
    assert_eq!(result.http.unwrap().status, 422);
    assert_eq!(result.format, "json");
    assert_eq!(
        result.output,
        "{\n  \"id\": 900719925474099312345,\n  \"id\": 7,\n  \"text\": \"\\u4f60\"\n}"
    );
}

#[test]
fn formats_web_urls_without_changing_the_original_response() {
    let raw = r#"{"url":"https:\/\/example.invalid\/image\/a.png?t=123"}"#;
    let (result, _, _) = local_response(200, raw, "");
    assert_eq!(
        result.output,
        "{\n  \"url\": \"https://example.invalid/image/a.png?t=123\"\n}"
    );
    assert_eq!(result.http.unwrap().body, raw);
}

#[test]
fn text_and_no_content_are_preserved() {
    let (result, headers, _) = local_response(200, "test\n200", "");
    assert!(headers.starts_with("GET /sample?a=1&b=2 HTTP/"));
    assert_eq!(result.format, "text");
    assert_eq!(result.output, "test\n200");
    let (empty, _, _) = local_response(204, "", "");
    assert_eq!(empty.http.unwrap().status, 204);
    assert!(empty.output.is_empty());
}

#[test]
fn no_implicit_send_and_cancellation_stops_a_slow_request() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let command = format!("curl http://{}/", listener.local_addr().unwrap());
    let request = super::super::Request {
        options: options(),
        input: command.clone(),
        ..Default::default()
    };
    assert!(super::super::run(&request).is_err());
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err());
    let pending = PendingRequest::default();
    let flag = pending.0.clone();
    let worker = thread::spawn(move || send_curl(&command, options(), &flag));
    let until = Instant::now() + Duration::from_secs(6);
    let _client = loop {
        if let Ok((client, _)) = listener.accept() {
            break client;
        }
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(5));
    };
    drop(pending);
    assert!(worker.join().unwrap().is_err());
    assert!(Instant::now() < until);
}

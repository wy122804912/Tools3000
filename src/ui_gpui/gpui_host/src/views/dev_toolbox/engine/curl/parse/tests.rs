use super::*;

fn rejected(input: &str) -> ToolError {
    match parse(input) {
        Ok(_) => panic!("unexpectedly accepted cURL"),
        Err(e) => e,
    }
}

#[test]
fn browser_bash_export_preserves_headers_cookie_and_json() {
    let command = r#"curl 'https://api.example.com:8443/items?id=2&flag=1' \
        -H 'accept: application/json' \
        -H 'sec-ch-ua: "Chromium";v="139"' \
        -b 'token=synthetic; theme=dark' \
        --data-raw '{"user":"test","note":"it'\''s fine"}' \
        --compressed"#;
    let parsed = parse(command).unwrap();
    assert_eq!(parsed.method, "POST");
    assert_eq!(parsed.host, "api.example.com:8443");
    assert_eq!(
        parsed.config,
        concat!(
            "url = \"https://api.example.com:8443/items?id=2&flag=1\"\n",
            "header = \"accept: application/json\"\n",
            "header = \"sec-ch-ua: \\\"Chromium\\\";v=\\\"139\\\"\"\n",
            "cookie = \"token=synthetic; theme=dark\"\n",
            "data-raw = \"{\\\"user\\\":\\\"test\\\",\\\"note\\\":\\\"it's fine\\\"}\"\n",
            "compressed\n",
        )
    );
    assert_eq!(
        parse(&command.replace('\n', "\r\n")).unwrap().config,
        parsed.config
    );
}

#[test]
fn quoting_and_utf8_escapes_are_literal() {
    let req = parse(r#"$ curl -sSLXPATCH --url="http://[::1]:8000/test" -H"X-Name: a \$b \"c\"" --json $'{"q":"\u4f60\xe5\xa5\xbd \U0001F642 it\'s"}'"#).unwrap();
    assert_eq!(req.host, "[::1]:8000");
    assert_eq!(req.method, "PATCH");
    assert_eq!(
        req.config,
        concat!(
            "location\nrequest = \"PATCH\"\n",
            "url = \"http://[::1]:8000/test\"\n",
            "header = \"X-Name: a $b \\\"c\\\"\"\n",
            "json = \"{\\\"q\\\":\\\"你好 🙂 it's\\\"}\"\n",
        )
    );
    let req = parse("curl http://localhost --data-binary $'\\101\\nline2\\tend\\r'").unwrap();
    assert!(req.config.contains(r#"data-binary = "A\nline2\tend\r""#));
}

#[test]
fn recognizes_methods_and_attached_arguments() {
    for (args, method) in [
        ("-A 'example browser' -e https://a.test -u user:pass", "GET"),
        ("-G --data-urlencode 'name=a@example.com'", "GET"),
        ("--data='q=abc'", "POST"),
        ("-dfoo", "POST"),
        ("--data-raw '@not-a-file'", "POST"),
        ("--json '{}'", "POST"),
        ("--request=DELETE", "DELETE"),
        ("-I", "HEAD"),
    ] {
        let req = parse(&format!("curl.exe {args} http://localhost:8080")).unwrap();
        assert_eq!(req.method, method);
        assert_eq!(req.host, "localhost:8080");
    }
}

#[test]
fn untrusted_arguments_cannot_add_config_directives() {
    let req = parse(r#"curl https://example.test --data-raw $'"\nurl = "https://other.test"\\'"#)
        .unwrap();
    assert_eq!(req.config.lines().count(), 2);
    assert!(req
        .config
        .contains(r#"data-raw = "\"\nurl = \"https://other.test\"\\""#));
    for arg in [
        r#"-H $'Test: one\r\nOther: two'"#,
        r#"-u $'u:pass\noutput=oops'"#,
        r#"--data-raw $'value\0other'"#,
        r#"--data-raw $'value\x1aother'"#,
        r#"-X $'GET\r\n'"#,
        r#"--cookie $'x=1\rX: true'"#,
    ] {
        assert_eq!(
            rejected(&format!("curl https://a.test {arg}")).message,
            UNSAFE
        );
    }
}

#[test]
fn rejects_file_inputs_and_non_http_operations() {
    for arg in [
        "-H @headers.txt",
        "-b cookies.txt",
        "--cookie=@session",
        "-d@data.txt",
        "--data-binary @-",
        "--json @data.txt",
        "--data-urlencode 'name@data.txt'",
        "--data-urlencode @data.txt",
        "-u user",
        "--user :",
    ] {
        assert_eq!(
            rejected(&format!("curl https://a.test {arg}")).message,
            UNSAFE
        );
    }
    for arg in [
        "--config -",
        "--next",
        "-Ksettings",
        "-o out.txt",
        "--upload-file file",
        "--form name=@local.txt",
        "--proto all",
        "--location-trusted",
        "--write-out abc",
        "--variable name@file",
        "--expand-url x",
        "-k",
        "--insecure",
        "-x http://other.test",
    ] {
        assert_eq!(
            rejected(&format!("curl https://a.test {arg}")).message,
            UNKNOWN
        );
    }
}

#[test]
fn rejects_shell_evaluation_and_additional_commands() {
    for raw in [
        "curl https://a.test | cat",
        "curl https://a.test && curl https://b.test",
        "curl https://a.test ; echo hi",
        "curl https://a.test\ncurl https://b.test",
        "curl https://a.test > out",
        "curl https://a.test -H \"X: $(echo key)\"",
        "curl https://a.test -H \"X: $TOKEN\"",
        "curl https://a.test -H \"X: \x60echo key\x60\"",
    ] {
        assert_eq!(rejected(raw).message, UNSAFE);
    }
    assert!(parse(r#"curl 'https://a.test?p=$literal' -d '{"a":"a|b; c & d"}'"#).is_ok());
}

#[test]
fn single_url_and_public_authority_only() {
    for raw in [
        "curl",
        "curl http://a.test https://b.test",
        "curl file:///C:/a",
        "curl ftp://a.test",
        "curl 'https://user:secret@a.test/'",
        "curl https:///foo",
        "curl http://a.test:66666/x",
        "curl 'http://a.test\\@other/'",
        "curl 'https://a.test%40other'",
        "curl http://[invalid]/",
    ] {
        assert_eq!(rejected(raw).message, URL);
    }
    let req = parse(
        "curl 'https://api.example/path?token=hidden#token' -H 'Authorization: Bearer secret'",
    )
    .unwrap();
    assert_eq!(req.host, "api.example");
}

#[test]
fn errors_keep_input_position_without_exposing_secrets() {
    let err = rejected("curl https://a.test \\\r\n  -H 'X-Token: secret");
    assert_eq!(err.message, SYNTAX);
    assert_eq!((err.line, err.column), (2, 6));
    assert_eq!(rejected("curl https://a.test -H").message, SYNTAX);
    assert_eq!(
        rejected(r#"curl https://a.test --data $'\xff'"#).message,
        SYNTAX
    );
    assert_eq!(rejected("curl https://a.test --secret").message, UNKNOWN);
}

//! The security rules of the endpoint: each has a request that only this rule refuses.

use ep9_inspector::guard::{self, Head, Id, Route, Target, route};
use ep9_inspector::json;

const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";

type Headers<'a> = Vec<(&'a str, &'a [u8])>;

fn good() -> Headers<'static> {
    vec![
        ("Host", b"127.0.0.1:9229"),
        ("Connection", b"keep-alive, Upgrade"),
        ("Upgrade", b"websocket"),
        ("Sec-WebSocket-Version", b"13"),
        ("Sec-WebSocket-Key", KEY.as_bytes()),
    ]
}

fn id() -> Id {
    Id::new(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef)
}

fn ask(method: &str, target: &str, headers: &Headers<'_>) -> Result<Route, u16> {
    let head = Head {
        method,
        target,
        headers,
    };
    route(&head, &id()).map_err(|r| r.status)
}

fn session() -> Result<Route, u16> {
    Ok(Route::Session {
        accept: "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=".into(),
    })
}

fn path() -> String {
    format!("/{}", id().as_str())
}

/// `good()` with `name` set to `value`, or gone.
fn with<'a>(name: &'a str, value: Option<&'a [u8]>) -> Headers<'a> {
    let mut h: Headers<'a> = good();
    h.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    h.extend(value.map(|v| (name, v)));
    h
}

#[test]
fn the_id() {
    assert_eq!(id().as_str(), "01234567-89ab-4def-8123-456789abcdef");
    assert_eq!(
        Id::new(u128::MAX).as_str(),
        "ffffffff-ffff-4fff-bfff-ffffffffffff"
    );
}

#[test]
fn hosts() {
    for host in [
        "127.0.0.1",
        "127.0.0.1:9229",
        "0.0.0.0:1",
        "192.0.2.20",
        "[::1]",
        "[::1]:9229",
        "[fe80::1]:9229",
        "localhost",
        "LocalHost:9229",
        " localhost:9229 ",
    ] {
        let h = with("host", Some(host.as_bytes()));
        assert_eq!(ask("GET", &path(), &h), session(), "{host}");
        assert_eq!(ask("GET", "/json", &h), Ok(Route::Targets), "{host}");
    }
    for host in [
        "",
        "example.com",
        "example.com:9229",
        "localhost.example.com",
        "127.0.0.1.example.com",
        "127.0.0.1:9229.example.com",
        "example.com:127.0.0.1",
        "localhost:",
        "localhost:x",
        "localhost:+1",
        "localhost:99999",
        "127.1",
        "0x7f.0.0.1",
        "2130706433",
        "::1",
        "[::1",
        "[::1]x",
        "[example.com]",
        "user@localhost",
        "localhost,example.com",
    ] {
        let h = with("host", Some(host.as_bytes()));
        assert_eq!(ask("GET", &path(), &h), Err(400), "{host}");
        assert_eq!(ask("GET", "/json/version", &h), Err(400), "{host}");
    }
    assert_eq!(ask("GET", "/json", &with("host", None)), Err(400));
    assert_eq!(ask("GET", "/json", &with("host", Some(&[0xff]))), Err(400));
    let mut twice = good();
    twice.push(("host", b"localhost"));
    assert_eq!(ask("GET", "/json", &twice), Err(400));
}

#[test]
fn origins() {
    for origin in [
        "devtools://devtools",
        "chrome-devtools://devtools",
        "DevTools://x",
    ] {
        let h = with("origin", Some(origin.as_bytes()));
        assert_eq!(ask("GET", &path(), &h), session(), "{origin}");
    }
    for origin in [
        "http://localhost:9229",
        "http://127.0.0.1:9229",
        "https://example.com",
        "null",
        "file://",
        "",
        "devtools",
        "https://devtools://devtools",
        "xdevtools://devtools",
    ] {
        let h = with("Origin", Some(origin.as_bytes()));
        assert_eq!(ask("GET", &path(), &h), Err(403), "{origin}");
        assert_eq!(ask("GET", "/json", &h), Err(403), "{origin}");
    }
    let mut two = with("Origin", Some(b"devtools://devtools"));
    two.push(("origin", b"https://example.com"));
    assert_eq!(ask("GET", &path(), &two), Err(403));
}

#[test]
fn methods_and_paths() {
    let h = good();
    for method in ["POST", "PUT", "OPTIONS", "HEAD", "CONNECT", "get"] {
        assert_eq!(ask(method, "/json", &h), Err(405), "{method}");
    }
    for target in ["/json", "/json/", "/json/list", "/json?x=1"] {
        assert_eq!(ask("GET", target, &h), Ok(Route::Targets), "{target}");
    }
    assert_eq!(ask("GET", "/json/version", &h), Ok(Route::Version));
    for target in [
        "/",
        "",
        "*",
        "/json/protocol",
        "/01234567-89ab-4def-8123-456789abcdee",
        "/01234567-89ab-4def-8123-456789abcde",
        "01234567-89ab-4def-8123-456789abcdef",
        "//01234567-89ab-4def-8123-456789abcdef",
        "/01234567-89AB-4DEF-8123-456789ABCDEF",
        "http://localhost/json",
    ] {
        assert_eq!(ask("GET", target, &h), Err(404), "{target}");
    }
}

#[test]
fn handshakes() {
    assert_eq!(ask("GET", &path(), &good()), session());
    for (name, value) in [
        ("connection", None),
        ("connection", Some(&b"close"[..])),
        ("upgrade", None),
        ("upgrade", Some(b"h2c")),
        ("sec-websocket-version", None),
        ("sec-websocket-version", Some(b"8")),
        ("sec-websocket-key", None),
        ("sec-websocket-key", Some(b"short")),
    ] {
        assert_eq!(
            ask("GET", &path(), &with(name, value)),
            Err(400),
            "{name} {value:?}"
        );
    }
}

#[test]
fn bodies() {
    let id = id();
    let body = guard::targets(&Target {
        id: &id,
        address: "127.0.0.1:9229",
        title: "a \"b\".js",
        url: "file:///a%20%22b%22.js",
    });
    let v = json::parse(&body).expect("JSON");
    let json::Json::Array(list) = v else {
        panic!("{body}")
    };
    let text = |k: &str| list[0].get(k).and_then(json::Json::as_str);
    assert_eq!(list.len(), 1);
    assert_eq!(
        text("webSocketDebuggerUrl"),
        Some("ws://127.0.0.1:9229/01234567-89ab-4def-8123-456789abcdef")
    );
    assert_eq!(text("title"), Some("a \"b\".js"));
    assert_eq!(text("type"), Some("node"));
    assert_eq!(
        guard::version("ep9/0.0.0"),
        "{\"Browser\":\"ep9/0.0.0\",\"Protocol-Version\":\"1.1\"}"
    );
}

//! Which HTTP requests the debugger answers. A debugger runs any code that a client sends, so the
//! guard keeps out every client but a program of the user on a machine that the user let in:
//!
//! | Rule, checked in this order | Keeps out | Answer |
//! |---|---|---|
//! | one `Host` header: an IPv4 address, an IPv6 address in brackets or `localhost`, with or without a port | a web page whose own name was changed to point at this machine (DNS rebinding): it can only send its name | 400 |
//! | no `Origin` header whose scheme is not `devtools` or `chrome-devtools` | every web page (`null` and `file:` too): a browser sends its origin with each WebSocket | 403 |
//! | `GET` | | 405 |
//! | the path of a WebSocket is the [`Id`] of this process | a client that was not told the id | 404 |
//! | a WebSocket handshake of version 13 | | 400 |
//!
//! No answer has a CORS header, so a web page cannot read `/json` and its id. The server listens on
//! 127.0.0.1 only (`ep9_rt`, `inspect/flags.rs`).

use std::net::{Ipv4Addr, Ipv6Addr};

use crate::json::Json;
use crate::ws;

/// The head of an HTTP request.
#[derive(Clone, Copy, Debug)]
pub struct Head<'a> {
    /// The method.
    pub method: &'a str,
    /// The target: a path, with a query or without.
    pub target: &'a str,
    /// The headers, in their order.
    pub headers: &'a [(&'a str, &'a [u8])],
}

/// A request that gets an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// `GET /json`, `GET /json/list`: [`targets`].
    Targets,
    /// `GET /json/version`: [`version`].
    Version,
    /// A WebSocket for a session.
    Session {
        /// The `Sec-WebSocket-Accept` of the answer.
        accept: String,
    },
}

/// A request that gets an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused {
    /// The HTTP status.
    pub status: u16,
    /// The body.
    pub text: &'static str,
}

const fn refused(status: u16, text: &'static str) -> Refused {
    Refused { status, text }
}

/// The answer when a session is on: one client at a time.
pub const BUSY: Refused = refused(409, "A debugger is connected already");

impl<'a> Head<'a> {
    fn all<'s>(&'s self, name: &'s str) -> impl Iterator<Item = &'a [u8]> + use<'a, 's> {
        let named = move |h: &&(&str, &[u8])| h.0.eq_ignore_ascii_case(name);
        self.headers.iter().filter(named).map(|h| h.1)
    }

    /// The one value of a header.
    fn one(&self, name: &str) -> Option<&'a str> {
        let mut all = self.all(name);
        let value = all.next().filter(|_| all.next().is_none())?;
        std::str::from_utf8(value).ok().map(str::trim)
    }

    /// Whether a header that is a list has the item `item`.
    fn lists(&self, name: &str, item: &str) -> bool {
        let is_item = |v: &[u8]| v.trim_ascii().eq_ignore_ascii_case(item.as_bytes());
        self.all(name)
            .flat_map(|v| v.split(|&b| b == b','))
            .any(is_item)
    }
}

/// The path of the WebSocket: 128 random bits in the form of a UUID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Id(String);

impl Id {
    /// The id of `random` bits.
    pub fn new(random: u128) -> Id {
        // Version 4, variant 1 (RFC 9562).
        let n = random & !(0xf << 76) & !(0x3 << 62) | 0x4 << 76 | 0x2 << 62;
        Id(format!(
            "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            n >> 96,
            n >> 80 & 0xffff,
            n >> 64 & 0xffff,
            n >> 48 & 0xffff,
            n & 0xffff_ffff_ffff
        ))
    }

    /// Its text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What the request gets.
///
/// # Errors
///
/// The first rule of the module doc that it breaks.
pub fn route(head: &Head<'_>, id: &Id) -> Result<Route, Refused> {
    if !head.one("host").is_some_and(is_local_name) {
        return Err(refused(
            400,
            "The Host header must be an IP address or localhost",
        ));
    }
    if !head.all("origin").all(is_devtools) {
        return Err(refused(403, "No web page may use the debugger"));
    }
    if head.method != "GET" {
        return Err(refused(405, "Only GET"));
    }
    let path = head.target.split('?').next().unwrap_or_default();
    match path.trim_end_matches('/') {
        "/json" | "/json/list" => return Ok(Route::Targets),
        "/json/version" => return Ok(Route::Version),
        p if p.strip_prefix('/') != Some(id.as_str()) => return Err(refused(404, "Not found")),
        _ => {}
    }
    if !head.lists("connection", "upgrade")
        || !head.lists("upgrade", "websocket")
        || head.one("sec-websocket-version") != Some("13")
    {
        return Err(refused(400, "A WebSocket of version 13 was expected"));
    }
    match head.one("sec-websocket-key").and_then(ws::accept) {
        Some(accept) => Ok(Route::Session { accept }),
        None => Err(refused(400, "The Sec-WebSocket-Key is not valid")),
    }
}

/// Whether the value of a `Host` header can be no name that a DNS server answers for.
fn is_local_name(host: &str) -> bool {
    let (name, port) = match host.strip_prefix('[') {
        Some(rest) => {
            let Some((address, port)) = rest.split_once(']') else {
                return false;
            };
            if address.parse::<Ipv6Addr>().is_err() {
                return false;
            }
            ("localhost", port)
        }
        None => host.split_at(host.find(':').unwrap_or(host.len())),
    };
    let port_is_good = match port.strip_prefix(':') {
        Some(digits) => digits.parse::<u16>().is_ok() && !digits.starts_with('+'),
        None => port.is_empty(),
    };
    port_is_good && (name.eq_ignore_ascii_case("localhost") || name.parse::<Ipv4Addr>().is_ok())
}

fn is_devtools(origin: &[u8]) -> bool {
    let scheme = origin
        .windows(3)
        .position(|w| w == b"://")
        .map(|end| &origin[..end]);
    scheme.is_some_and(|s| {
        s.eq_ignore_ascii_case(b"devtools") || s.eq_ignore_ascii_case(b"chrome-devtools")
    })
}

/// What a client sees of this process.
#[derive(Clone, Copy, Debug)]
pub struct Target<'a> {
    /// Its id.
    pub id: &'a Id,
    /// The address that the client used, `HOST:PORT`.
    pub address: &'a str,
    /// The name of the program: its file.
    pub title: &'a str,
    /// The URL of the program.
    pub url: &'a str,
}

/// The body of [`Route::Targets`].
pub fn targets(t: &Target<'_>) -> String {
    let id = t.id.as_str();
    let socket = format!("{}/{id}", t.address);
    let front = |page: &str| {
        Json::from(format!(
            "devtools://devtools/bundled/{page}.html?experiments=true&v8only=true&ws={socket}"
        ))
    };
    let mut out = String::new();
    Json::Array(vec![Json::object([
        ("description", Some("ep9 program".into())),
        ("devtoolsFrontendUrl", Some(front("js_app"))),
        ("devtoolsFrontendUrlCompat", Some(front("inspector"))),
        ("id", Some(id.into())),
        ("title", Some(t.title.into())),
        ("type", Some("node".into())),
        ("url", Some(t.url.into())),
        (
            "webSocketDebuggerUrl",
            Some(format!("ws://{socket}").into()),
        ),
    ])])
    .write(&mut out);
    out
}

/// The body of [`Route::Version`]; `browser`: the name and version of the engine.
pub fn version(browser: &str) -> String {
    let mut out = String::new();
    Json::object([
        ("Browser", Some(browser.into())),
        ("Protocol-Version", Some("1.1".into())),
    ])
    .write(&mut out);
    out
}

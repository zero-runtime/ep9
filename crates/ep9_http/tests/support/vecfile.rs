//! The `.vec` reader and the 3-mode runner (plan section 6.1).
//!
//! ```text
//! # comment lines; the header keeps the source copyright and licence lines and the line
//! # "Ported for ep9 from <project> <path> at <commit>"
//! @file-opt host=off                  optional, once, before the first case
//! @case <name>                        unique in the file
//! @src <path>:<line>[-<line>]         required in ported files ("ep9" in ep9-extra.vec)
//! @opt head=<n> headers=<n> body=<n> host=on|off      optional
//! @in <escaped>                       1 or more, joined; escapes \r \n \t \\ \xHH; else printable ASCII and space
//! @in-repeat <n> <escaped>            the bytes n times
//! @want head <METHOD> <escaped target> HTTP/1.0|HTTP/1.1 body=none|len:<n>|chunked keep=0|1 [continue]
//! @want hdr <escaped name>:[ <escaped value>]       every header of the last head, in order
//! @want body <escaped>                the whole body of the last head
//! @want body-repeat <n> <escaped>     the same, as the bytes n times
//! @want-repeat <n> <want>             the want <want> n times (many equal header lines)
//! @want reject 400|413|431|505|any   ("any" only in llhttp files: llhttp gives no status)
//! @want needmore | @want close        every case ends with needmore, reject or close
//! @differs <reason>                   the source expects another result; the reason names the ep9 rule
//! @end
//! ```
//!
//! Each case runs in 3 modes, and each must give exactly the `@want` list: (1) whole: one
//! `feed`; (2) every 2-way cut for an input of at most 2,048 bytes, else 64 seeded cut sets of
//! up to 8 points; (3) byte by byte, for an input of at most 65,536 bytes. A run stops with "no
//! progress" after 2 x (input length) + 16 events (a hang is a failure), and a file stops after
//! 60 s (checked after each case).

use super::rng::{Rng, seed_of};
use ep9_http::{BodyKind, Conn, Event, Limits, Version};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// One expected or seen item of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// A head: method, target, version, body kind, keep-alive, expect-continue.
    Head {
        method: Vec<u8>,
        target: Vec<u8>,
        version: Version,
        body: BodyKind,
        keep: bool,
        cont: bool,
    },
    /// One header line of the last head.
    Hdr(Vec<u8>, Vec<u8>),
    /// The whole body of the last head.
    Body(Vec<u8>),
    /// A refusal (`None` in a want: any code).
    Reject(Option<u16>),
    /// The end: more bytes are needed.
    NeedMore,
    /// The end: closed.
    Close,
}

/// One case of a `.vec` file.
#[derive(Clone, Debug)]
pub struct Case {
    pub name: String,
    pub line: usize,
    pub src: Option<String>,
    pub limits: Limits,
    pub input: Vec<u8>,
    pub want: Vec<Item>,
    pub differs: Option<String>,
}

/// `s` with the escapes of the `.vec` form read: `\r \n \t \\ \xHH`; else printable ASCII and
/// space.
pub fn unescape(s: &str) -> Result<Vec<u8>, String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'\\' {
            match b.get(i + 1) {
                Some(b'r') => out.push(b'\r'),
                Some(b'n') => out.push(b'\n'),
                Some(b't') => out.push(b'\t'),
                Some(b'\\') => out.push(b'\\'),
                Some(b'x') => {
                    let hex = s
                        .get(i + 2..i + 4)
                        .ok_or_else(|| format!("short \\x in {s:?}"))?;
                    out.push(
                        u8::from_str_radix(hex, 16).map_err(|e| format!("bad \\x{hex}: {e}"))?,
                    );
                    i += 2;
                }
                other => return Err(format!("bad escape {other:?} in {s:?}")),
            }
            i += 2;
        } else if (0x20..0x7f).contains(&c) {
            out.push(c);
            i += 1;
        } else {
            return Err(format!("raw byte {c:#04x} in {s:?} (write an escape)"));
        }
    }
    Ok(out)
}

/// `b` in the `.vec` escape form (for messages), cut to `max` characters.
pub fn escape(b: &[u8], max: usize) -> String {
    let mut s = String::new();
    for &c in b {
        if s.len() >= max {
            let _ = write!(s, "...({} bytes)", b.len());
            break;
        }
        match c {
            b'\r' => s.push_str("\\r"),
            b'\n' => s.push_str("\\n"),
            b'\t' => s.push_str("\\t"),
            b'\\' => s.push_str("\\\\"),
            0x20..=0x7e => s.push(c as char),
            _ => {
                let _ = write!(s, "\\x{c:02x}");
            }
        }
    }
    s
}

fn show(item: &Item) -> String {
    match item {
        Item::Head {
            method,
            target,
            version,
            body,
            keep,
            cont,
        } => format!(
            "head {} {} {} body={} keep={}{}",
            escape(method, 40),
            escape(target, 80),
            if *version == Version::Http10 {
                "HTTP/1.0"
            } else {
                "HTTP/1.1"
            },
            match body {
                BodyKind::None => "none".to_string(),
                BodyKind::Length(n) => format!("len:{n}"),
                BodyKind::Chunked => "chunked".to_string(),
            },
            u8::from(*keep),
            if *cont { " continue" } else { "" }
        ),
        Item::Hdr(n, v) => format!("hdr {}: {}", escape(n, 40), escape(v, 80)),
        Item::Body(b) => format!("body {}", escape(b, 80)),
        Item::Reject(Some(c)) => format!("reject {c}"),
        Item::Reject(None) => "reject any".to_string(),
        Item::NeedMore => "needmore".to_string(),
        Item::Close => "close".to_string(),
    }
}

/// Reads `key=value` options into `limits`.
fn read_opts(text: &str, limits: &mut Limits) -> Result<(), String> {
    for kv in text.split(' ').filter(|s| !s.is_empty()) {
        let (k, v) = kv
            .split_once('=')
            .ok_or_else(|| format!("bad option {kv:?}"))?;
        let num = || {
            v.parse::<usize>()
                .map_err(|e| format!("bad number in {kv:?}: {e}"))
        };
        match k {
            "head" => limits.max_head = num()?,
            "headers" => limits.max_headers = num()?,
            "body" => limits.max_body = num()? as u64,
            "host" => {
                limits.require_host = match v {
                    "on" => true,
                    "off" => false,
                    _ => return Err(format!("bad host option {v:?}")),
                }
            }
            _ => return Err(format!("unknown option {k:?}")),
        }
    }
    Ok(())
}

fn read_want(text: &str) -> Result<Item, String> {
    let (kind, rest) = text.split_once(' ').unwrap_or((text, ""));
    Ok(match kind {
        "head" => {
            let parts: Vec<&str> = rest.split(' ').collect();
            if parts.len() != 5 && parts.len() != 6 {
                return Err(format!("bad head want {text:?}"));
            }
            let version = match parts[2] {
                "HTTP/1.0" => Version::Http10,
                "HTTP/1.1" => Version::Http11,
                v => return Err(format!("bad version {v:?}")),
            };
            let body = match parts[3].strip_prefix("body=") {
                Some("none") => BodyKind::None,
                Some("chunked") => BodyKind::Chunked,
                Some(b) => match b.strip_prefix("len:").map(str::parse::<u64>) {
                    Some(Ok(n)) => BodyKind::Length(n),
                    _ => return Err(format!("bad body {b:?}")),
                },
                None => return Err(format!("no body= in {text:?}")),
            };
            let keep = match parts[4] {
                "keep=0" => false,
                "keep=1" => true,
                k => return Err(format!("bad keep {k:?}")),
            };
            let cont = match parts.get(5) {
                None => false,
                Some(&"continue") => true,
                Some(c) => return Err(format!("bad flag {c:?}")),
            };
            Item::Head {
                method: unescape(parts[0])?,
                target: unescape(parts[1])?,
                version,
                body,
                keep,
                cont,
            }
        }
        "hdr" => {
            let (n, v) = rest
                .split_once(':')
                .ok_or_else(|| format!("bad hdr want {text:?}"))?;
            let v = v.strip_prefix(' ').unwrap_or(v);
            Item::Hdr(unescape(n)?, unescape(v)?)
        }
        "body" => Item::Body(unescape(rest)?),
        "body-repeat" => {
            let (n, b) = rest
                .split_once(' ')
                .ok_or_else(|| format!("bad body-repeat {text:?}"))?;
            let n: usize = n.parse().map_err(|e| format!("bad count {n:?}: {e}"))?;
            Item::Body(unescape(b)?.repeat(n))
        }
        "reject" => Item::Reject(match rest {
            "any" => None,
            "400" | "413" | "431" | "505" => Some(rest.parse().map_err(|e| format!("{e}"))?),
            _ => return Err(format!("bad reject {rest:?}")),
        }),
        "needmore" if rest.is_empty() => Item::NeedMore,
        "close" if rest.is_empty() => Item::Close,
        _ => return Err(format!("bad want {text:?}")),
    })
}

/// Reads a `.vec` file. `ported`: every case needs an `@src` with a path (a ported file), else
/// every `@src` is `ep9`.
pub fn read(text: &str, ported: bool) -> Result<Vec<Case>, String> {
    let mut file_limits = Limits::default();
    let mut cases: Vec<Case> = Vec::new();
    let mut cur: Option<Case> = None;
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let err = |m: String| format!("line {n}: {m}");
        if line.ends_with(' ') || line.ends_with('\t') {
            return Err(err("trailing white space".into()));
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (tag, rest) = line.split_once(' ').unwrap_or((line, ""));
        match (tag, cur.as_mut()) {
            ("@file-opt", None) if cases.is_empty() => {
                read_opts(rest, &mut file_limits).map_err(err)?
            }
            ("@case", None) => {
                if rest.is_empty() || cases.iter().any(|c| c.name == rest) {
                    return Err(err(format!("empty or repeated case name {rest:?}")));
                }
                cur = Some(Case {
                    name: rest.to_string(),
                    line: n,
                    src: None,
                    limits: file_limits,
                    input: Vec::new(),
                    want: Vec::new(),
                    differs: None,
                });
            }
            ("@src", Some(c)) => c.src = Some(rest.to_string()),
            ("@opt", Some(c)) => read_opts(rest, &mut c.limits).map_err(err)?,
            ("@in", Some(c)) => c.input.extend(unescape(rest).map_err(err)?),
            ("@in-repeat", Some(c)) => {
                let (k, b) = rest
                    .split_once(' ')
                    .ok_or_else(|| err("bad @in-repeat".into()))?;
                let k: usize = k.parse().map_err(|e| err(format!("bad count: {e}")))?;
                c.input.extend(unescape(b).map_err(err)?.repeat(k));
            }
            ("@want", Some(c)) => c.want.push(read_want(rest).map_err(err)?),
            ("@want-repeat", Some(c)) => {
                let (k, w) = rest
                    .split_once(' ')
                    .ok_or_else(|| err("bad @want-repeat".into()))?;
                let k: usize = k.parse().map_err(|e| err(format!("bad count: {e}")))?;
                let item = read_want(w).map_err(err)?;
                c.want.extend(std::iter::repeat_n(item, k));
            }
            ("@differs", Some(c)) => c.differs = Some(rest.to_string()),
            ("@end", Some(_)) => {
                let Some(c) = cur.take() else { continue };
                if c.input.is_empty() {
                    return Err(err(format!("case {} has no input", c.name)));
                }
                if !matches!(
                    c.want.last(),
                    Some(Item::NeedMore | Item::Reject(_) | Item::Close)
                ) {
                    return Err(err(format!(
                        "case {} does not end with needmore, reject or close",
                        c.name
                    )));
                }
                match (&c.src, ported) {
                    (Some(s), true) if s.contains(':') => {}
                    (Some(s), false) if s == "ep9" => {}
                    _ => return Err(err(format!("case {}: bad or missing @src", c.name))),
                }
                cases.push(c);
            }
            _ => return Err(err(format!("unexpected line {line:?}"))),
        }
    }
    if let Some(c) = cur {
        return Err(format!("case {} has no @end", c.name));
    }
    Ok(cases)
}

/// The transcript of one run: `chunks` fed in order to a new `Conn`; after each `Busy` the
/// runner calls `release`. It ends with needmore (after the last chunk), reject or close.
pub fn run(limits: Limits, chunks: &[&[u8]]) -> Result<Vec<Item>, String> {
    let total: usize = chunks.iter().map(|c| c.len()).sum();
    let cap = 2 * total + 16;
    let mut events = 0usize;
    let mut conn = Conn::new(limits);
    let mut out = Vec::new();
    for chunk in chunks {
        let mut ev = conn.feed(chunk);
        loop {
            events += 1;
            if events > cap {
                return Err(format!("no progress: more than {cap} events"));
            }
            match ev {
                Event::NeedMore => break,
                Event::Head(h) => {
                    out.push(Item::Head {
                        method: conn.bytes(h.method_span).to_vec(),
                        target: conn.bytes(h.target).to_vec(),
                        version: h.version,
                        body: h.body,
                        keep: h.keep_alive,
                        cont: h.expect_continue,
                    });
                    for i in 0..h.header_count {
                        let Some((n, v)) = conn.header(i) else {
                            return Err(format!("header {i} of {} is missing", h.header_count));
                        };
                        out.push(Item::Hdr(n.to_vec(), v.to_vec()));
                    }
                    ev = conn.next();
                }
                Event::Body(s) => {
                    out.push(Item::Body(conn.bytes(s).to_vec()));
                    ev = conn.next();
                }
                Event::Busy => {
                    conn.release();
                    ev = conn.next();
                }
                Event::Reject(r) => {
                    out.push(Item::Reject(Some(r.code())));
                    return Ok(out);
                }
                Event::Close => {
                    out.push(Item::Close);
                    return Ok(out);
                }
            }
        }
    }
    out.push(Item::NeedMore);
    Ok(out)
}

/// `got` equals `want` (a `reject any` in `want` takes any code).
fn same_item(got: &Item, want: &Item) -> bool {
    matches!((got, want), (Item::Reject(Some(_)), Item::Reject(None))) || got == want
}

/// Each item of `got` equals its item of `want`, and the lengths are equal.
fn same(got: &[Item], want: &[Item]) -> bool {
    got.len() == want.len() && got.iter().zip(want).all(|(g, w)| same_item(g, w))
}

fn diff(got: &[Item], want: &[Item]) -> String {
    let mut s = String::new();
    let n = got.len().max(want.len());
    for i in 0..n {
        let g = got.get(i).map_or("-".to_string(), show);
        let w = want.get(i).map_or("-".to_string(), show);
        let mark = if got
            .get(i)
            .zip(want.get(i))
            .is_some_and(|(a, b)| same_item(a, b))
        {
            "  "
        } else {
            "!!"
        };
        let _ = writeln!(s, "  {mark} got  {g}\n     want {w}");
    }
    s
}

/// The cut sets of mode 2 for an input of `len` bytes.
fn cut_sets(len: usize, seed: u64) -> Vec<Vec<usize>> {
    if len < 2 {
        return Vec::new();
    }
    if len <= 2048 {
        return (1..len).map(|c| vec![c]).collect();
    }
    let mut rng = Rng::new(seed);
    (0..64)
        .map(|_| {
            let k = 1 + rng.below(8);
            let mut cuts: Vec<usize> = (0..k).map(|_| 1 + rng.below(len - 1)).collect();
            cuts.sort_unstable();
            cuts.dedup();
            cuts
        })
        .collect()
}

fn pieces<'a>(input: &'a [u8], cuts: &[usize]) -> Vec<&'a [u8]> {
    let mut out = Vec::with_capacity(cuts.len() + 1);
    let mut at = 0;
    for &c in cuts {
        out.push(&input[at..c]);
        at = c;
    }
    out.push(&input[at..]);
    out
}

/// Runs one case in the 3 modes. `Ok(true)` when the byte-by-byte mode was skipped (over
/// 65,536 bytes).
pub fn check_case(case: &Case) -> Result<bool, String> {
    let fail = |mode: String, got: Result<Vec<Item>, String>| -> String {
        match got {
            Ok(got) => format!(
                "case {} (line {}), {mode}: the transcript differs\n{}",
                case.name,
                case.line,
                diff(&got, &case.want)
            ),
            Err(e) => format!("case {} (line {}), {mode}: {e}", case.name, case.line),
        }
    };
    let input = &case.input[..];
    let check = |mode: &dyn Fn() -> String, chunks: &[&[u8]]| -> Result<(), String> {
        match run(case.limits, chunks) {
            Ok(got) if same(&got, &case.want) => Ok(()),
            other => Err(fail(mode(), other)),
        }
    };
    check(&|| "whole".to_string(), &[input])?;
    for cuts in cut_sets(input.len(), seed_of(&case.name)) {
        check(&|| format!("cut at {cuts:?}"), &pieces(input, &cuts))?;
    }
    if input.len() > 65_536 {
        return Ok(true);
    }
    let bytes: Vec<&[u8]> = input.chunks(1).collect();
    check(&|| "byte by byte".to_string(), &bytes)?;
    Ok(false)
}

/// Reads `text` (the file `name`) and checks every case; panics with every failure. A time
/// guard of 60 s, checked after each case.
pub fn check_file(name: &str, text: &str, ported: bool) {
    let cases = match read(text, ported) {
        Ok(c) => c,
        Err(e) => panic!("{name}: {e}"),
    };
    assert!(!cases.is_empty(), "{name}: no case");
    let start = Instant::now();
    let mut fails = Vec::new();
    let mut skipped = 0;
    let mut differs = 0;
    for case in &cases {
        match check_case(case) {
            Ok(true) => skipped += 1,
            Ok(false) => {}
            Err(e) => fails.push(e),
        }
        differs += usize::from(case.differs.is_some());
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "{name}: over the 60 s time guard after case {}",
            case.name
        );
    }
    println!(
        "{name}: {} cases, {} fail, {differs} marked @differs, {skipped} byte-by-byte runs skipped (input over 65,536 bytes), {:.1} s",
        cases.len(),
        fails.len(),
        start.elapsed().as_secs_f64()
    );
    assert!(
        fails.is_empty(),
        "{name}: {} of {} cases fail:\n{}",
        fails.len(),
        cases.len(),
        fails.join("\n")
    );
}

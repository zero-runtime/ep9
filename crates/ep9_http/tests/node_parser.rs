//! The parser of `ep9_http::node` against that of node v24.22.1 (llhttp 9.4.3 behind the rules of
//! `src/node_http_parser.cc`). `data/node-llhttp.log` holds what the C code hands out: nothing of it is needed here.
//!
//! ```text
//!  a log, one word for each event:
//!   |M              a message begins          |B bytes        a part of the body
//!   |F url n=v ..   lines, given out early    |E              the end of a message
//!   |H url n=v ..   the lines of a head (- if some went out before)
//!   |h method major.minor status text up|no keep|close
//!   |U at           an upgrade: the rest is not HTTP
//!   |X code reason at   a fault          |z or |Z code   the end of the connection
//! ```

use ep9_http::node::{Event, Kind, METHODS, Parser, is_token, is_value, lenient};

struct Case {
    kind: Kind,
    lenient: u16,
    answer: i32,
    max: u64,
    limit: f64,
}

/// `text` with `%xx` for each byte that is no plain one.
fn esc(out: &mut String, text: &[u8]) {
    for &b in text {
        if b > 0x20 && b < 0x7f && !matches!(b, b'%' | b'|' | b'=') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02x}"));
        }
    }
}

fn fields(out: &mut String, p: &Parser, piece: &[u8]) {
    for i in 0..p.fields() {
        let (name, value) = p.field(i, piece);
        out.push(' ');
        esc(out, name);
        out.push('=');
        esc(out, value);
    }
}

/// What the binding of node hands out for these pieces, and what the end of the connection gives behind them.
fn log_of(case: &Case, pieces: &[&[u8]]) -> String {
    let mut p = Parser::new(case.kind, case.max, case.lenient);
    let mut out = String::new();
    for piece in pieces {
        p.start_input();
        loop {
            match p.next(piece) {
                Event::More => break,
                Event::Begin => out.push_str("|M"),
                Event::Limit => p.set_limit(case.limit),
                Event::Fields => {
                    out.push_str("|F ");
                    esc(&mut out, p.url(piece));
                    fields(&mut out, &p, piece);
                    p.set_flushed();
                }
                Event::Head => {
                    if p.is_flushed() {
                        out.push_str("|F ");
                        esc(&mut out, p.url(piece));
                        fields(&mut out, &p, piece);
                        p.set_flushed();
                        out.push_str("|H -");
                    } else {
                        out.push_str("|H ");
                        esc(&mut out, p.url(piece));
                        fields(&mut out, &p, piece);
                    }
                    let is_request = case.kind == Kind::Request;
                    let method = if is_request {
                        i32::from(p.method())
                    } else {
                        -1
                    };
                    let status = if is_request {
                        -1
                    } else {
                        i32::from(p.status())
                    };
                    let (major, minor) = p.version();
                    out.push_str(&format!("|h {method} {major}.{minor} {status} "));
                    if !is_request {
                        esc(&mut out, p.status_message(piece));
                    }
                    out.push_str(if p.is_upgrade() { " up" } else { " no" });
                    let stays = p.should_keep_alive();
                    out.push_str(if stays { " keep" } else { " close" });
                    p.answer(case.answer);
                }
                Event::Body(from, to) => {
                    out.push_str("|B ");
                    esc(&mut out, &piece[from..to]);
                }
                Event::End => out.push_str("|E"),
                Event::Upgrade => {
                    out.push_str(&format!("|U {}", p.at()));
                    return out;
                }
                Event::Fault => {
                    let f = p.fault().expect("a fault");
                    out.push_str(&format!("|X {} {} {}", f.code, f.reason, f.at));
                    return out;
                }
            }
        }
    }
    match p.finish() {
        Ok(true) => out.push_str("|E|z"),
        Ok(false) => out.push_str("|z"),
        Err(f) => out.push_str(&format!("|Z {}", f.code)),
    }
    out
}

const LOGS: &str = include_str!("data/node-llhttp.log");

fn unesc(text: &str) -> Vec<u8> {
    let mut parts = text.split('%');
    let mut out = parts.next().unwrap_or("").as_bytes().to_vec();
    for part in parts {
        out.push(u8::from_str_radix(&part[..2], 16).expect("two hex digits"));
        out.extend_from_slice(&part.as_bytes()[2..]);
    }
    out
}

/// All the runs of one input behind the first one, as one sum.
fn sum_of(input: &[u8], first: &Case) -> u64 {
    let mut sum = 0xcbf2_9ce4_8422_2325_u64;
    let mut add = |log: String| {
        for b in log.bytes().chain(*b"\n") {
            sum = (sum ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    };
    if input.len() > 1500 {
        return sum;
    }
    let other = match first.kind {
        Kind::Request => Kind::Response,
        Kind::Response => Kind::Request,
    };
    for lenient in [first.lenient, 0, 1023] {
        for answer in 0..3 {
            let case = |kind, max, limit| Case {
                kind,
                lenient,
                answer,
                max,
                limit,
            };
            let usual = case(first.kind, 16384, 2000.0);
            add(log_of(&usual, &[input]));
            if lenient == first.lenient && answer == first.answer {
                for at in 1..input.len() {
                    add(log_of(&usual, &[&input[..at], &input[at..]]));
                }
                let bytes: Vec<&[u8]> = input.chunks(1).collect();
                add(log_of(&usual, &bytes));
            }
            add(log_of(&case(first.kind, 20, 2000.0), &[input]));
            add(log_of(&case(first.kind, 60, 4.0), &[input]));
            add(log_of(&case(other, 16384, 2000.0), &[input]));
        }
    }
    sum
}

#[test]
fn hands_out_what_the_parser_of_node_hands_out() {
    let lines: Vec<&str> = LOGS.lines().filter(|l| !l.starts_with("# ")).collect();
    assert_eq!(lines.len(), 284 * 3);
    let mut wrong = Vec::new();
    for three in lines.chunks(3) {
        let words: Vec<&str> = three[0].splitn(4, ' ').collect();
        let number = |i: usize| words[i].parse::<u16>().expect("a number");
        let case = Case {
            kind: if number(0) == 1 {
                Kind::Request
            } else {
                Kind::Response
            },
            lenient: number(1),
            answer: i32::from(number(2)),
            max: 16384,
            limit: 2000.0,
        };
        let input = unesc(words[3]);
        let log = log_of(&case, &[&input]);
        if log != three[1] {
            wrong.push(format!("{}\n  node {}\n  ep9  {log}", three[0], three[1]));
        } else if format!("{:016x}", sum_of(&input, &case)) != three[2] {
            wrong.push(format!("{}\n  in pieces or with other options", three[0]));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} inputs:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// A value with a NUL byte and the flag for relaxed values: the C code of llhttp 9.4.3 never comes back from it. Ours
/// answers as for any other byte that is not allowed.
#[test]
fn a_nul_byte_in_a_relaxed_value_is_a_fault() {
    let mut p = Parser::new(Kind::Request, 16384, lenient::HEADER_VALUE_RELAXED);
    let input = b"GET / HTTP/1.1\r\nA: b\0c\r\n\r\n";
    p.start_input();
    let last = loop {
        match p.next(input) {
            Event::Begin => {}
            Event::Limit => p.set_limit(2000.0),
            other => break other,
        }
    };
    assert_eq!(last, Event::Fault);
    let fault = p.fault().expect("a fault");
    assert_eq!((fault.code, fault.at), ("HPE_INVALID_HEADER_TOKEN", 20));
}

/// A parser with a fault stays there, and `reset` makes it new.
#[test]
fn a_fault_stays_until_the_next_reset() {
    let mut p = Parser::new(Kind::Request, 16384, 0);
    for _ in 0..3 {
        p.start_input();
        while p.next(b"BAD\r\n") != Event::Fault {}
        assert_eq!(p.fault().map(|f| f.code), Some("HPE_INVALID_METHOD"));
    }
    p.reset(Kind::Response, 16384, 0);
    p.start_input();
    let input = b"HTTP/1.1 204 No Content\r\n\r\n";
    let mut seen = Vec::new();
    loop {
        match p.next(input) {
            Event::More => break,
            Event::Head => {
                seen.push(Event::Head);
                assert_eq!((p.status(), p.fields()), (204, 0));
                p.answer(0);
            }
            other => seen.push(other),
        }
    }
    assert_eq!(seen, [Event::Begin, Event::Head, Event::End]);
}

/// `pause` below an event refuses the next piece, not the rest of this one.
#[test]
fn a_pause_starts_with_the_next_piece() {
    let mut p = Parser::new(Kind::Request, 16384, 0);
    let input =
        b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n1\r\nb\r\n0\r\n\r\n";
    let run = |p: &mut Parser, pauses: bool| {
        let mut seen = String::new();
        p.start_input();
        loop {
            match p.next(input) {
                Event::More => return seen + ".",
                Event::Fault => return seen + p.fault().map_or("", |f| f.code),
                Event::Limit => p.set_limit(2000.0),
                Event::Head => p.answer(0),
                Event::Body(from, to) => {
                    seen.push_str(std::str::from_utf8(&input[from..to]).expect("ASCII"));
                    if pauses {
                        p.pause();
                    }
                }
                Event::End => seen.push('!'),
                _ => {}
            }
        }
    };
    assert_eq!(run(&mut p, true), "ab!.");
    assert_eq!(p.finish(), Ok(false));
    for _ in 0..2 {
        assert_eq!(run(&mut p, false), "HPE_PAUSED");
    }
    p.resume();
    assert_eq!(run(&mut p, false), "ab!.");
}

/// The words of node's `methods` and the two checks that `node:http` has for the program.
#[test]
fn the_words() {
    assert_eq!(
        (METHODS.len(), METHODS[1], METHODS[5]),
        (47, "GET", "CONNECT")
    );
    assert!(is_token(b"X-Name~1") && !is_token(b"a b") && !is_token(b"") && !is_token(b"\xe9"));
    assert!(is_value(b"a\tb \xff") && is_value(b"") && !is_value(b"a\n") && !is_value(b"\x7f"));
}

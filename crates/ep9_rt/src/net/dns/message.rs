// Copyright (c) the c-ares project and its contributors (MIT: THIRD-PARTY-LICENSE, "c-ares").
//
// Ported for ep9 from c-ares src/lib/record/{ares_dns_parse,ares_dns_name,ares_dns_write}.c (1.34.9, in Node.js v24.22.1).

//! The format of DNS messages (RFC 1035, and the records of RFC 2782, 3403, 3596, 6698, 6891, 8659 and 9460).
//!
//! An answer comes from the net, so nothing in it is trusted: each length is checked against the message, a pointer
//! of a name must go back (no loop), and a name has at most 255 bytes and 128 pointers. What is not right ends the
//! whole message, as in c-ares 1.34 (`ares_dns_parse.c`, `ares_dns_name.c`), whose rules these are.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::net::{Ipv4Addr, Ipv6Addr};

use super::Status;

/// The most bytes of a name as text, without its escapes.
const MAX_NAME: usize = 255;
/// The most pointers of a name.
const MAX_JUMPS: u32 = 128;
/// The fewest bytes of a record: an empty name, and the 10 bytes after it.
const MIN_RECORD: usize = 11;
/// The class of the Internet, and the one of CHAOS.
const IN: u16 = 1;
const CHAOS: u16 = 3;
/// The type of the record with the options of a message (RFC 6891).
const OPT: u16 = 41;

/// The type of a question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub(crate) enum Kind {
    A = 1,
    Ns = 2,
    Cname = 5,
    Soa = 6,
    Ptr = 12,
    Mx = 15,
    Txt = 16,
    Aaaa = 28,
    Srv = 33,
    Naptr = 35,
    Tlsa = 52,
    Any = 255,
    Caa = 257,
}

/// What a record says. A name has the form of a zone file: an escape for each byte that is not a plain one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Rdata {
    A(Ipv4Addr),
    Aaaa(Ipv6Addr),
    Ns(String),
    Cname(String),
    Ptr(String),
    Soa {
        nsname: String,
        hostmaster: String,
        /// The serial number, refresh, retry, expire, and the time for an answer with no record.
        times: [u32; 5],
    },
    Mx {
        priority: u16,
        exchange: String,
    },
    Txt(Vec<Vec<u8>>),
    Srv {
        priority: u16,
        weight: u16,
        port: u16,
        name: String,
    },
    Naptr {
        order: u16,
        preference: u16,
        flags: String,
        service: String,
        regexp: String,
        replacement: String,
    },
    Tlsa {
        usage: u8,
        selector: u8,
        matching: u8,
        data: Vec<u8>,
    },
    Caa {
        critical: u8,
        property: String,
        value: Vec<u8>,
    },
    /// A record that nobody asks for.
    Other,
}

/// A record of an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Record {
    class: u16,
    pub(crate) ttl: u32,
    pub(crate) data: Rdata,
}

impl Record {
    /// It is one of the Internet.
    pub(crate) fn is_in(&self) -> bool {
        self.class == IN
    }

    /// It is one of the Internet or of CHAOS (c-ares takes both for TXT and CAA).
    pub(crate) fn is_in_or_chaos(&self) -> bool {
        self.class == IN || self.class == CHAOS
    }
}

/// A message of a name server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Message {
    pub(crate) id: u16,
    /// The server cut it: the whole answer comes over TCP only.
    pub(crate) is_cut: bool,
    /// The code of the answer, with the high bits of the options.
    pub(crate) code: u16,
    pub(crate) question: Question,
    /// The records of the answer. Those of the two other parts are checked, and nobody keeps them.
    pub(crate) records: Vec<Record>,
}

/// The question of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Question {
    name: String,
    kind: u16,
    class: u16,
}

impl Question {
    /// An answer to `self` has the question `other`: a server can change the case of the name.
    pub(crate) fn is(&self, other: &Question) -> bool {
        self.kind == other.kind
            && self.class == other.class
            && self.name.eq_ignore_ascii_case(&other.name)
    }

    pub(super) fn into_name(self) -> String {
        self.name
    }
}

/// The result of a message with the code `code` and `count` records in its answer.
pub(crate) fn status(code: u16, count: usize) -> Result<(), Status> {
    match code {
        0 if count == 0 => Err(Status::NoData),
        1 => Err(Status::FormErr),
        2 => Err(Status::ServFail),
        3 => Err(Status::NotFound),
        4 => Err(Status::NotImp),
        5 => Err(Status::Refused),
        // (c-ares: the other codes are no errors)
        _ => Ok(()),
    }
}

/// `name` is one of the Tor network.
pub(crate) fn is_onion(name: &str) -> bool {
    let name = name.strip_suffix('.').unwrap_or(name).as_bytes();
    let end = name.last_chunk::<6>();
    end.is_some_and(|end| end.eq_ignore_ascii_case(b".onion"))
}

/// The message that asks for the records `kind` of `name`. Its id is 0: [`set_id`]. `None`: `name` is no name.
pub(crate) fn question(name: &str, kind: Kind) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(name.len() + 18);
    // the id, the flag for the whole work of the server (RD), and one question
    out.extend([0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    write_name(name, &mut out)?;
    out.extend((kind as u16).to_be_bytes());
    out.extend(IN.to_be_bytes());
    Some(out)
}

/// Gives the message `packet` the id `id`.
pub(crate) fn set_id(packet: &mut [u8], id: u16) {
    if let Some(place) = packet.first_chunk_mut::<2>() {
        *place = id.to_be_bytes();
    }
}

/// The question of `packet`, which [`question`] made.
pub(crate) fn question_of(packet: &[u8]) -> Option<Question> {
    let mut r = Reader {
        all: packet,
        at: 12,
    };
    r.question()
}

/// Writes `name`: labels with points between them. `\.` is a point in a label, and `\065` the byte 65.
fn write_name(name: &str, out: &mut Vec<u8>) -> Option<()> {
    let mut labels = vec![Vec::new()];
    let mut rest = name.bytes();
    while let Some(c) = rest.next() {
        let c = match c {
            b'.' => {
                labels.push(Vec::new());
                continue;
            }
            b'\\' => escaped(&mut rest)?,
            c => c,
        };
        if !c.is_ascii_alphanumeric() && !b"-._/*".contains(&c) {
            return None;
        }
        labels.last_mut()?.push(c);
    }
    // One point at the end is the root; `.` is the root too.
    labels.pop_if(|l| l.is_empty());
    if labels.len() == 1 {
        labels.pop_if(|l| l.is_empty());
    }
    let size: usize = labels.iter().map(|l| l.len() + 1).sum();
    if labels.iter().any(Vec::is_empty) || size > MAX_NAME + 1 {
        return None;
    }
    for label in labels {
        out.push(u8::try_from(label.len()).ok().filter(|n| *n < 64)?);
        out.extend(label);
    }
    out.push(0);
    Some(())
}

/// The byte of an escape, after its `\`.
fn escaped(rest: &mut std::str::Bytes<'_>) -> Option<u8> {
    let first = rest.next()?;
    if !first.is_ascii_digit() {
        return Some(first);
    }
    let mut n = u16::from(first - b'0');
    for _ in 0..2 {
        let c = rest.next().filter(u8::is_ascii_digit)?;
        n = n * 10 + u16::from(c - b'0');
    }
    u8::try_from(n).ok()
}

/// Reads the message `all`. `None`: it is no right one.
pub(crate) fn read(all: &[u8]) -> Option<Message> {
    if all.len() > usize::from(u16::MAX) {
        return None;
    }
    let mut r = Reader { all, at: 0 };
    let id = r.u16()?;
    let flags = r.u16()?;
    let [questions, answers, others, more] = [r.u16()?, r.u16()?, r.u16()?, r.u16()?];
    // (the codes of the operation that c-ares knows: QUERY, IQUERY, STATUS, NOTIFY, UPDATE)
    if questions != 1 || !matches!(flags >> 11 & 15, 0 | 1 | 2 | 4 | 5) {
        return None;
    }
    let question = r.question()?;
    let counts = [answers, others, more].map(usize::from);
    if counts.iter().sum::<usize>() > r.rest() / MIN_RECORD {
        return None;
    }
    let mut code = flags & 15;
    let mut records = Vec::with_capacity(counts.first().copied()?);
    for (part, count) in counts.into_iter().enumerate() {
        let mut options = 0;
        for _ in 0..count {
            let (kind, record) = r.record(&mut code)?;
            options += usize::from(kind == OPT && part == 2);
            if options > 1 {
                return None;
            }
            if part == 0 {
                records.push(record);
            }
        }
    }
    if !matches!(code, 0..=11 | 16..=23) {
        code = 2;
    }
    Some(Message {
        id,
        is_cut: flags & 0x200 != 0,
        code,
        question,
        records,
    })
}

/// The place in a message. Each read is `None` at its end.
struct Reader<'a> {
    all: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> usize {
        self.all.len().saturating_sub(self.at)
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let part = self.all.get(self.at..end)?;
        self.at = end;
        Some(part)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.first_chunk().copied()
    }

    fn u8(&mut self) -> Option<u8> {
        self.array().map(|[b]| b)
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }

    fn name(&mut self) -> Option<String> {
        let mut out = String::new();
        self.walk_name(Some(&mut out))?;
        Some(out)
    }

    /// Goes past a name, and writes it to `out`.
    fn walk_name(&mut self, mut out: Option<&mut String>) -> Option<()> {
        let mut lowest = self.at;
        let mut after = None;
        let (mut jumps, mut len) = (0, 0);
        loop {
            lowest = lowest.min(self.at);
            let c = self.u8()?;
            match c >> 6 {
                3 => {
                    let to = usize::from(c & 63) << 8 | usize::from(self.u8()?);
                    // Only back, before the start of all that was read of this name.
                    jumps += 1;
                    if to >= lowest || jumps > MAX_JUMPS {
                        return None;
                    }
                    after = after.or(Some(self.at));
                    self.at = to;
                }
                0 if c == 0 => break,
                0 => {
                    len += usize::from(c) + usize::from(len > 0);
                    if len > MAX_NAME {
                        return None;
                    }
                    let label = self.take(usize::from(c))?;
                    if let Some(out) = &mut out {
                        if !out.is_empty() {
                            out.push('.');
                        }
                        write_label(label, out);
                    }
                }
                _ => return None,
            }
        }
        self.at = after.unwrap_or(self.at);
        Some(())
    }

    fn question(&mut self) -> Option<Question> {
        let question = Question {
            name: self.name()?,
            kind: self.u16()?,
            class: self.u16()?,
        };
        matches!(question.class, IN | CHAOS | 4 | 254 | 255).then_some(question)
    }

    /// A text with its length before it, in a record that ends at `end`.
    fn text(&mut self, end: usize) -> Option<String> {
        let room = end.checked_sub(self.at)?.checked_sub(1)?;
        let len = usize::from(self.u8()?);
        if len > room {
            return None;
        }
        printable(self.take(len)?)
    }

    /// What is left of a record that ends at `end`: at least one byte.
    fn tail(&mut self, end: usize) -> Option<&'a [u8]> {
        let n = end.checked_sub(self.at).filter(|n| *n > 0)?;
        self.take(n)
    }

    /// Goes past the options of a record that ends at `end`: a number, a length, and the bytes.
    fn options(&mut self, end: usize) -> Option<()> {
        while self.at < end {
            self.u16()?;
            let len = self.u16()?;
            self.take(usize::from(len))?;
        }
        Some(())
    }

    /// The next record, and its type. The options of a message have the high bits of `code`.
    fn record(&mut self, code: &mut u16) -> Option<(u16, Record)> {
        self.walk_name(None)?;
        let kind = self.u16()?;
        let class = self.u16()?;
        let ttl = self.u32()?;
        let size = usize::from(self.u16()?);
        if size > self.rest() {
            return None;
        }
        let end = self.at + size;
        // What a record reads is checked against the message first, and at its end against the record.
        let data = match kind {
            1 => Rdata::A(Ipv4Addr::from(self.array::<4>()?)),
            2 => Rdata::Ns(self.name()?),
            5 => Rdata::Cname(self.name()?),
            6 => Rdata::Soa {
                nsname: self.name()?,
                hostmaster: self.name()?,
                times: [
                    self.u32()?,
                    self.u32()?,
                    self.u32()?,
                    self.u32()?,
                    self.u32()?,
                ],
            },
            12 => Rdata::Ptr(self.name()?),
            // HINFO
            13 => {
                self.text(end)?;
                self.text(end)?;
                Rdata::Other
            }
            15 => Rdata::Mx {
                priority: self.u16()?,
                exchange: self.name()?,
            },
            16 => {
                let mut texts = Vec::new();
                while texts.is_empty() || self.at < end {
                    if self.at >= end {
                        return None;
                    }
                    let len = usize::from(self.u8()?);
                    texts.push(self.take(len)?.to_vec());
                }
                Rdata::Txt(texts)
            }
            // SIG
            24 => {
                self.take(18)?;
                self.walk_name(None)?;
                self.tail(end)?;
                Rdata::Other
            }
            28 => Rdata::Aaaa(Ipv6Addr::from(self.array::<16>()?)),
            33 => Rdata::Srv {
                priority: self.u16()?,
                weight: self.u16()?,
                port: self.u16()?,
                name: self.name()?,
            },
            35 => Rdata::Naptr {
                order: self.u16()?,
                preference: self.u16()?,
                flags: self.text(end)?,
                service: self.text(end)?,
                regexp: self.text(end)?,
                replacement: self.name()?,
            },
            OPT => {
                *code |= u16::try_from(ttl >> 20 & 0xff0).unwrap_or(0);
                self.options(end)?;
                Rdata::Other
            }
            52 => Rdata::Tlsa {
                usage: self.u8()?,
                selector: self.u8()?,
                matching: self.u8()?,
                data: self.tail(end)?.to_vec(),
            },
            // SVCB, HTTPS
            64 | 65 => {
                self.u16()?;
                self.walk_name(None)?;
                self.options(end)?;
                Rdata::Other
            }
            // (ANY is a question only)
            255 => return None,
            // URI
            256 => {
                self.take(4)?;
                printable(self.tail(end)?)?;
                Rdata::Other
            }
            257 => Rdata::Caa {
                critical: self.u8()?,
                property: self.text(end).filter(|p| !p.is_empty())?,
                value: self.tail(end)?.to_vec(),
            },
            _ => {
                self.at = end;
                return Some((
                    kind,
                    Record {
                        class,
                        ttl,
                        data: Rdata::Other,
                    },
                ));
            }
        };
        // (ANY as a class is for SIG only; the class of the options is their size)
        let is_known = matches!(class, IN | CHAOS | 4 | 254) || class == 255 && kind == 24;
        if self.at > end || !is_known && kind != OPT {
            return None;
        }
        self.at = end;
        Some((kind, Record { class, ttl, data }))
    }
}

/// `bytes` as text, if each of them is a plain character.
fn printable(bytes: &[u8]) -> Option<String> {
    let is_plain = bytes.iter().all(|b| matches!(b, b' '..=b'~'));
    is_plain.then(|| bytes.iter().map(|b| char::from(*b)).collect())
}

/// Writes one part of a name, with an escape for each byte that is not a plain one.
fn write_label(label: &[u8], out: &mut String) {
    for &b in label {
        match b {
            b'"' | b'.' | b';' | b'\\' | b'(' | b')' | b'@' | b'$' => {
                out.push('\\');
                out.push(char::from(b));
            }
            b' '..=b'~' => out.push(char::from(b)),
            _ => {
                out.push('\\');
                for digit in [b / 100, b / 10 % 10, b % 10] {
                    out.push(char::from(b'0' + digit));
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// An answer to `a.b A` with the records `records` (their bytes) in its answer.
    fn answer(count: u16, records: &[u8]) -> Vec<u8> {
        let mut m = question("a.b", Kind::A).expect("a name");
        set_id(&mut m, 7);
        m[2] |= 0x80;
        m[6..8].copy_from_slice(&count.to_be_bytes());
        m.extend(records);
        m
    }

    /// The bytes of a record with the name of the question.
    fn record(kind: u16, data: &[u8]) -> Vec<u8> {
        let mut r = vec![0xc0, 12];
        r.extend(kind.to_be_bytes());
        r.extend([0, 1, 0, 0, 0, 60]);
        r.extend(u16::try_from(data.len()).expect("short").to_be_bytes());
        r.extend(data);
        r
    }

    fn one(kind: u16, data: &[u8]) -> Option<Rdata> {
        let m = read(&answer(1, &record(kind, data)))?;
        assert_eq!((m.id, m.records.len()), (7, 1));
        m.records.into_iter().next().map(|r| r.data)
    }

    #[test]
    fn a_question_is_written_and_read_again() {
        let q = question("a.b", Kind::Mx).expect("a name");
        assert_eq!(q, b"\0\0\x01\0\0\x01\0\0\0\0\0\0\x01a\x01b\0\0\x0f\0\x01");
        for (name, shown) in [
            ("", ""),
            (".", ""),
            ("a.b.", "a.b"),
            (r"a\.b", r"a\.b"),
            (r"\097b", "ab"),
            ("_x._tcp.a-b.c", "_x._tcp.a-b.c"),
        ] {
            let q = question_of(&question(name, Kind::A).expect(name)).expect(name);
            assert_eq!((q.name.as_str(), q.kind, q.class), (shown, 1, 1));
        }
        let long = [
            "x".repeat(63),
            "y".repeat(63),
            "z".repeat(63),
            "w".repeat(63),
        ]
        .join(".");
        assert!(question(&long, Kind::A).is_some());
        for bad in [
            "a..b",
            ".a",
            "..",
            "a b",
            "a$",
            "a\\",
            "a\\25",
            "a\\256",
            "\u{e9}",
            &"x".repeat(64),
            &format!("{long}.a"),
        ] {
            assert_eq!(question(bad, Kind::A), None, "{bad}");
        }
    }

    #[test]
    fn names_of_tor_are_known() {
        for (name, is) in [
            ("a.onion", true),
            ("a.b.OnIoN.", true),
            (".onion", true),
            ("onion", false),
            ("a.onion..", false),
            ("a.onions", false),
            ("aonion", false),
            ("", false),
        ] {
            assert_eq!(is_onion(name), is, "{name}");
        }
    }

    #[test]
    fn records_are_read() {
        let name = |s: &str| s.to_string();
        assert_eq!(one(1, &[1, 2, 3, 4]), Some(Rdata::A([1, 2, 3, 4].into())));
        assert_eq!(
            one(5, &[1, b'c', 0xc0, 12]),
            Some(Rdata::Cname(name("c.a.b")))
        );
        assert_eq!(one(2, b"\x03a.\xff\0"), Some(Rdata::Ns(name(r"a\.\255"))));
        assert_eq!(
            one(16, b"\x01a\0\x02bc"),
            Some(Rdata::Txt(vec![b"a".into(), vec![], b"bc".into()]))
        );
        let caa = |value: &[u8]| one(257, &[b"\x80\x05issue", value].concat());
        assert!(matches!(caa(b"ca"), Some(Rdata::Caa { critical: 128, .. })));
        assert_eq!(caa(b""), None);
        assert_eq!(one(99, b"any"), Some(Rdata::Other));
        let mut m = answer(1, &record(1, &[1, 2, 3, 4]));
        m[2] |= 2;
        m[3] = 0x83;
        let m = read(&m).expect("a message");
        assert!(m.is_cut && m.code == 3);
        assert_eq!(status(m.code, 1), Err(Status::NotFound));
    }

    #[test]
    fn a_length_that_is_wrong_ends_the_message() {
        // Shorter and longer than the record says.
        for (kind, data) in [
            (1, &[1, 2, 3][..]),
            (28, &[0; 15]),
            (16, b""),
            (16, b"\x05abc"),
            (35, b"\0\x01\0\x01\x09S\0\0\0"),
            (52, &[1, 1, 1]),
            (257, b"\0\0x"),
            (257, b"\0\x01\x07x"),
            (41, &[0, 1, 0, 9, 1]),
            (65, &[0, 1, 0, 0, 1, 0, 200, 1]),
            (255, b"x"),
        ] {
            assert_eq!(one(kind, data), None, "{kind} {data:?}");
        }
        let right = answer(1, &record(15, &[0, 1, 1, b'm', 0xc0, 12]));
        assert!(read(&right).is_some());
        for n in 0..right.len() {
            assert_eq!(read(&right[..n]), None, "{n} bytes");
        }
        // More records than there can be.
        assert_eq!(read(&answer(60_000, &record(1, &[1, 2, 3, 4]))), None);
        let mut two = answer(1, &record(1, &[1, 2, 3, 4]));
        two[5] = 2;
        assert_eq!(read(&two), None);
    }

    #[test]
    fn a_pointer_goes_back_only() {
        // To itself, to the next byte, past the end, and two that point at each other.
        for data in [
            &[0xc0, 33][..],
            &[0xc0, 35, 0],
            &[0xff, 0xff],
            &[0xc0, 35, 0xc0, 33],
        ] {
            assert_eq!(one(5, data), None, "{data:?}");
        }
        for reserved in [0x40, 0x80] {
            assert_eq!(one(5, &[reserved, 0]), None);
        }
        // A chain of pointers: 128 of them are the most.
        let chain = |n: usize| {
            let mut data = vec![1, b'x', 0];
            let start = answer(0, &[]).len() + 12;
            let mut to = start;
            for _ in 0..n {
                let at = start + data.len();
                data.extend([
                    0xc0 | u8::try_from(to >> 8).expect("near"),
                    (to & 255) as u8,
                ]);
                to = at;
            }
            let mut m = answer(2, &record(99, &data));
            let to = u16::try_from(to).expect("near") | 0xc000;
            m.extend(record(5, &to.to_be_bytes()));
            read(&m).map(|m| m.records[1].data.clone())
        };
        assert_eq!(chain(127), Some(Rdata::Cname("x".into())));
        assert_eq!(chain(128), None);
        // A name of more than 255 bytes, by pointers to long parts.
        let mut data = Vec::new();
        let start = answer(0, &[]).len() + 12;
        for i in 0..5_usize {
            data.push(63);
            data.extend([b'a'; 63]);
            match i {
                0 => data.push(0),
                _ => {
                    let to = start + if i == 1 { 0 } else { 65 + (i - 2) * 66 };
                    data.extend([
                        0xc0 | u8::try_from(to >> 8).expect("near"),
                        (to & 255) as u8,
                    ]);
                }
            }
        }
        let with_start = |to: usize| {
            let mut m = answer(2, &record(99, &data));
            m.extend(record(
                5,
                &[
                    0xc0 | u8::try_from(to >> 8).expect("near"),
                    (to & 255) as u8,
                ],
            ));
            read(&m).is_some()
        };
        assert!(with_start(start + 65 + 2 * 66));
        assert!(!with_start(start + 65 + 3 * 66));
    }

    /// No message makes the reader stop for an error of this program, or takes long.
    #[test]
    fn noise_is_no_message_or_a_right_one() {
        let mut seed = 0x2545_f491_u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let data = [
            record(1, &[1, 2, 3, 4]),
            record(
                6,
                b"\x01n\0\xc0\x0c\0\0\0\x01\0\0\0\x02\0\0\0\x03\0\0\0\x04\0\0\0\x05",
            ),
            record(35, b"\0\x01\0\x02\x01S\x01x\0\xc0\x0c"),
            record(33, b"\0\x01\0\x02\0\x03\x01s\xc0\x0c"),
            record(52, &[1, 2, 3, 4]),
            record(41, &[0, 1, 0, 1, 9]),
        ];
        let right = answer(6, &data.concat());
        assert!(read(&right).is_some());
        for _ in 0..20_000 {
            let mut m = right.clone();
            for _ in 0..=next() % 4 {
                let at = next() as usize % m.len();
                m[at] = (next() & 255) as u8;
            }
            m.truncate(m.len() - (next() as usize % 3) * (next() as usize % 40));
            if let Some(m) = read(&m) {
                assert!(m.records.len() <= 20);
            }
        }
    }
}

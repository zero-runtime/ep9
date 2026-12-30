//! WebSocket frames: the examples of RFC 6455, every fault with its close code, and hostile input.

use ep9_inspector::ws::{self, Decoder, Fault, MAX_MESSAGE, Message};

/// A frame of a client.
fn frame(first: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    match payload.len() {
        n @ 0..126 => out.push(0x80 | n as u8),
        n @ 126..0x1_0000 => {
            out.push(0x80 | 126);
            out.extend((n as u16).to_be_bytes());
        }
        n => {
            out.push(0x80 | 127);
            out.extend((n as u64).to_be_bytes());
        }
    }
    let mask = [0x37, 0xfa, 0x21, 0x3d];
    out.extend(mask);
    out.extend(payload.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
    out
}

fn all(bytes: &[u8]) -> Result<Vec<Message>, Fault> {
    let mut d = Decoder::default();
    d.feed(bytes);
    let mut found = Vec::new();
    while let Some(m) = d.next_message()? {
        found.push(m);
    }
    Ok(found)
}

fn text(s: &str) -> Message {
    Message::Text(s.to_owned())
}

#[test]
fn the_examples_of_the_rfc() {
    // Section 1.3 and 5.7.
    assert_eq!(
        ws::accept("dGhlIHNhbXBsZSBub25jZQ==").as_deref(),
        Some("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=")
    );
    let hello = [
        0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58,
    ];
    assert_eq!(all(&hello), Ok(vec![text("Hello")]));
    assert_eq!(ws::text("Hello"), [&[0x81, 0x05][..], b"Hello"].concat());
    assert_eq!(ws::pong(b"Hello"), [&[0x8a, 0x05][..], b"Hello"].concat());
    assert_eq!(ws::close(1000), [0x88, 0x02, 0x03, 0xe8]);
    assert_eq!(ws::text(&"a".repeat(125))[..2], [0x81, 125]);
    assert_eq!(ws::text(&"a".repeat(256))[..4], [0x81, 126, 1, 0]);
    let long = ws::text(&"a".repeat(65536));
    assert_eq!(long[..10], [0x81, 127, 0, 0, 0, 0, 0, 1, 0, 0]);
    assert_eq!(long.len(), 65546);
}

#[test]
fn keys_that_are_no_keys() {
    for key in [
        "",
        "dGhlIHNhbXBsZSBub25jZQ",
        "dGhlIHNhbXBsZSBub25jZQ=",
        "dGhlIHNhbXBsZSBub25j",
        "dGhlIHNhbXBsZSBub25jZQQ==",
        "dGhlIHNhbXBsZSBub25j\r\n==",
        "dGhlIHNhbXBsZSBub25jé==",
    ] {
        assert_eq!(ws::accept(key), None, "{key:?}");
    }
}

#[test]
fn messages_in_parts() {
    let bytes = [
        frame(0x01, b"Hel"),
        // Control frames come between the parts.
        frame(0x89, b"p"),
        frame(0x00, b""),
        frame(0x8a, b"no one asked"),
        // A character in 2 parts.
        frame(0x00, &[b'l', 0xc3]),
        frame(0x80, &[0xa9]),
        frame(0x81, b""),
        frame(0x88, b""),
    ]
    .concat();
    let want = vec![
        Message::Ping(b"p".to_vec()),
        text("Hel\u{6c}\u{e9}"),
        text(""),
        Message::Close(None),
    ];
    assert_eq!(all(&bytes), Ok(want.clone()));
    // One byte at a time.
    let mut d = Decoder::default();
    let mut found = Vec::new();
    for b in bytes {
        d.feed(&[b]);
        found.extend(d.next_message().expect("good frames"));
    }
    assert_eq!(found, want);
}

#[test]
fn every_length() {
    for n in [0, 1, 125, 126, 127, 65535, 65536, 100_000, MAX_MESSAGE] {
        let s = "x".repeat(n);
        assert_eq!(all(&frame(0x81, s.as_bytes())), Ok(vec![text(&s)]), "{n}");
    }
}

#[test]
fn faults() {
    let unmasked = [0x81, 0x02, b'h', b'i'];
    let long_form = |n: u16| [&[0x81, 0xfe][..], &n.to_be_bytes(), &[0; 4]].concat();
    let long_form8 = |n: u64| [&[0x81, 0xff][..], &n.to_be_bytes(), &[0; 4]].concat();
    for (name, bytes, code) in [
        ("no mask", unmasked.to_vec(), 1002),
        ("bit 1", frame(0xc1, b"a"), 1002),
        ("bit 2", frame(0xa1, b"a"), 1002),
        ("bit 3", frame(0x91, b"a"), 1002),
        ("opcode 3", frame(0x83, b"a"), 1002),
        ("opcode 11", frame(0x8b, b"a"), 1002),
        ("a ping in parts", frame(0x09, b"a"), 1002),
        ("a long ping", frame(0x89, &[0; 126]), 1002),
        ("a part of nothing", frame(0x80, b"a"), 1002),
        (
            "a text in a text",
            [frame(0x01, b"a"), frame(0x81, b"b")].concat(),
            1002,
        ),
        ("125 in 2 bytes", long_form(125), 1002),
        ("65535 in 8 bytes", long_form8(65535), 1002),
        ("a negative length", long_form8(1 << 63), 1002),
        ("a binary message", frame(0x82, b"a"), 1003),
        ("no UTF-8", frame(0x81, &[0xff]), 1007),
        ("half of a character", frame(0x81, &[0xc3]), 1007),
        ("a surrogate", frame(0x81, &[0xed, 0xa0, 0x80]), 1007),
        ("a close of 1 byte", frame(0x88, &[3]), 1002),
        ("a close with 1005", frame(0x88, &[3, 0xed]), 1002),
        ("a close with 999", frame(0x88, &[3, 0xe7]), 1002),
        ("a close with bad text", frame(0x88, &[3, 0xe8, 0xff]), 1007),
        // The header is enough: the bytes never come.
        ("16 MiB + 1", long_form8(MAX_MESSAGE as u64 + 1), 1009),
        ("the largest length", long_form8(u64::MAX >> 1), 1009),
    ] {
        assert_eq!(all(&bytes), Err(Fault(code)), "{name}");
    }
    // All parts together.
    let part = vec![b'a'; MAX_MESSAGE / 2];
    let mut d = Decoder::default();
    d.feed(&frame(0x01, &part));
    d.feed(&frame(0x00, &part));
    assert_eq!(d.next_message(), Ok(None));
    d.feed(&frame(0x80, b"a"));
    assert_eq!(d.next_message(), Err(Fault(1009)));
    assert_eq!(
        all(&frame(0x88, &[0x0f, 0xa0, b'o', b'k'])),
        Ok(vec![Message::Close(Some(4000))])
    );
}

/// 100,000 small frames in one piece and 100,000 parts of one message: the time is linear, so a debug
/// build needs far less than the limit.
#[test]
fn many_small_frames() {
    let start = std::time::Instant::now();
    let one: Vec<u8> = (0..100_000).flat_map(|_| frame(0x81, b"{}")).collect();
    assert_eq!(all(&one).map(|m| m.len()), Ok(100_000));
    let mut d = Decoder::default();
    let mut n = 0;
    for part in one.chunks(65536) {
        d.feed(part);
        while let Ok(Some(_)) = d.next_message() {
            n += 1;
        }
    }
    assert_eq!(n, 100_000);
    let mut parts = frame(0x01, b"a");
    parts.extend((0..100_000).flat_map(|_| frame(0x00, b"b")));
    parts.extend(frame(0x80, b""));
    assert!(matches!(&all(&parts).expect("good")[..], [Message::Text(t)] if t.len() == 100_001));
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

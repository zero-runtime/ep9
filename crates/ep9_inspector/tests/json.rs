//! The JSON reader and writer: the grammar of RFC 8259, hostile texts, the way there and back.

use ep9_inspector::json::{Json, MAX_DEPTH, parse};

fn written(v: &Json) -> String {
    let mut out = String::new();
    v.write(&mut out);
    out
}

#[test]
fn texts_there_and_back() {
    for text in [
        "null",
        "true",
        "false",
        "0",
        "-1.5",
        "9007199254740991",
        "\"\"",
        "\"a\\\"\\\\\\n\\r\\t\\u0001\u{7f}é\u{1f600}\u{2028}\"",
        "[]",
        "{}",
        "[1,[2,{\"a\":[]}],\"b\"]",
        "{\"id\":1,\"method\":\"A.b\",\"params\":{\"x\":null}}",
    ] {
        assert_eq!(written(&parse(text).expect(text)), text);
    }
    for (text, back) in [
        (" [ 1 , 2 ]\n", "[1,2]"),
        ("-0", "-0"),
        ("1E2", "100"),
        ("12.5e-1", "1.25"),
        (
            "\"\\/\\b\\f\\u00e9\\ud83d\\ude00\"",
            "\"/\\u0008\\u000cé\u{1f600}\"",
        ),
        // Half of a pair, before anything.
        (
            "\"\\ud800x\\udc00\\ud83d\\u0041\"",
            "\"\u{fffd}x\u{fffd}\u{fffd}A\"",
        ),
        ("\"\\ud83d\\ud83d\\ude00\"", "\"\u{fffd}\u{1f600}\""),
    ] {
        assert_eq!(written(&parse(text).expect(text)), back);
    }
    assert_eq!(written(&Json::Number(f64::NAN)), "null");
    assert_eq!(written(&Json::Raw("[1]".into())), "[1]");
}

#[test]
fn wrong_texts() {
    for (text, at) in [
        ("", 0),
        ("nul", 0),
        ("01", 1),
        ("1.", 2),
        (".5", 0),
        ("+1", 0),
        ("1e", 2),
        ("-", 1),
        ("[1,]", 3),
        ("[1 2]", 3),
        ("[", 1),
        ("{\"a\"}", 4),
        ("{\"a\":1,}", 7),
        ("{a:1}", 1),
        ("\"a", 2),
        ("\"\n\"", 1),
        ("\"\\x\"", 2),
        ("\"\\u12g4\"", 5),
        ("1 1", 2),
        ("\u{feff}1", 0),
        ("NaN", 0),
    ] {
        assert_eq!(parse(text), Err(at), "{text:?}");
    }
}

#[test]
fn hostile_texts() {
    let nested = |n: u32| "[".repeat(n as usize) + &"]".repeat(n as usize);
    assert!(parse(&nested(MAX_DEPTH + 1)).is_ok());
    assert!(parse(&nested(MAX_DEPTH + 2)).is_err());
    assert!(parse(&"[".repeat(1 << 20)).is_err());
    assert!(parse(&"{\"a\":".repeat(1 << 20)).is_err());
    // 1 MiB of escapes and 200,000 members: linear.
    assert!(parse(&format!("\"{}\"", "\\ud800".repeat(180_000))).is_ok());
    let members: Vec<String> = (0..200_000).map(|i| format!("\"k{i}\":{i}")).collect();
    let v = parse(&format!("{{{}}}", members.join(","))).expect("valid");
    assert_eq!(v.get("k0").and_then(Json::as_index), Some(0));
    assert_eq!(v.get("none"), None);
}

#[test]
fn members_and_numbers() {
    let v = parse("{\"a\":1,\"a\":2,\"n\":-1,\"f\":1.5,\"big\":2147483648}").expect("valid");
    assert_eq!(v.get("a").and_then(Json::as_index), Some(2));
    for name in ["n", "f", "big"] {
        assert_eq!(v.get(name).and_then(Json::as_index), None, "{name}");
    }
    assert_eq!(Json::Null.get("a"), None);
    assert_eq!(
        written(&Json::object([("a", None), ("b", Some(true.into()))])),
        "{\"b\":true}"
    );
}

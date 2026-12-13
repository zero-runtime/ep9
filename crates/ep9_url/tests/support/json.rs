// ep9 code, not ported from ada-url (R38 section 9.2: the JSON reader of the L1 data tests).

//! A JSON reader (RFC 8259) for the test data of `third_party/ada-url/tests/wpt` (R38 section
//! 9.2, critics FIDELITY-9 and REPO-9). The crate has no dependency of any kind, and a reader
//! that makes a Rust `String` cannot hold the escape `\uD800`. Here a string comes out as
//! UTF-16 code units, as JavaScript reads the JSON text: an escaped lone surrogate stays one
//! unit, and an escaped pair is the 2 units of its code point. The tests turn the units into
//! the parser's UTF-8 input with `transcode::utf16_to_utf8_lossy` (a lone surrogate becomes
//! U+FFFD, as node's `Utf8Value` and ada's `get_string(allow_replacement_characters)` give).
//!
//! ```text
//!  text (UTF-8 bytes) ─► parse ─► Json
//!    null true false             Null, Bool
//!    number                      Number(its text; the tests read no number)
//!    "..."                       String(UTF-16 units): a raw character is its UTF-16 form;
//!                                \uXXXX is the unit XXXX as it is (a lone surrogate stays)
//!    [ ... ]  { "k": v, ... }    Array, Object (members in text order)
//!  anything else (a raw control character in a string, a bad escape, a trailing comma,
//!  text after the value, a text that is not UTF-8, nesting deeper than MAX_DEPTH) -> Err
//! ```

/// A JSON value. Strings are UTF-16 code units (module docs).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    /// A number, as its JSON text.
    Number(String),
    /// A string, as UTF-16 code units.
    String(Vec<u16>),
    Array(Vec<Json>),
    /// The members in text order; a repeated key keeps each member.
    Object(Vec<(Vec<u16>, Json)>),
}

impl Json {
    /// The value of the first member named `key` of an object; `None` for no such member or
    /// a value that is not an object.
    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        let Json::Object(members) = self else {
            return None;
        };
        members
            .iter()
            .find(|(k, _)| k.iter().copied().eq(key.encode_utf16()))
            .map(|(_, v)| v)
    }

    /// The UTF-16 units of a string.
    pub(crate) fn as_units(&self) -> Option<&[u16]> {
        match self {
            Json::String(units) => Some(units),
            _ => None,
        }
    }

    /// The elements of an array.
    pub(crate) fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Array(items) => Some(items),
            _ => None,
        }
    }

    /// The value of a `true` or `false`.
    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

/// A text that is not JSON: the offset of the byte the reader stopped at, and why.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Error {
    pub(crate) offset: usize,
    pub(crate) what: &'static str,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not JSON at byte {}: {}", self.offset, self.what)
    }
}

/// The deepest nesting of arrays and objects the reader takes (the data files nest 3 deep).
const MAX_DEPTH: usize = 64;

/// Reads one JSON value that fills `text` (white space around it is allowed).
pub(crate) fn parse(text: &[u8]) -> Result<Json, Error> {
    let mut r = Reader { text, pos: 0 };
    r.space();
    let value = r.value(0)?;
    r.space();
    if r.pos != text.len() {
        return Err(r.error("text after the value"));
    }
    Ok(value)
}

/// The reader: the text and the byte offset of the next byte.
struct Reader<'a> {
    text: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn error(&self, what: &'static str) -> Error {
        Error {
            offset: self.pos,
            what,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    /// Takes the byte `b` when it is next.
    fn take(&mut self, b: u8) -> bool {
        let found = self.peek() == Some(b);
        if found {
            self.pos += 1;
        }
        found
    }

    /// Skips the 4 white space bytes of JSON.
    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    /// Takes `word` (after its first byte was seen) and gives `value`.
    fn word(&mut self, word: &[u8], value: Json) -> Result<Json, Error> {
        if self.text.get(self.pos..self.pos + word.len()) != Some(word) {
            return Err(self.error("not a JSON word"));
        }
        self.pos += word.len();
        Ok(value)
    }

    fn value(&mut self, depth: usize) -> Result<Json, Error> {
        match self.peek() {
            Some(b'n') => self.word(b"null", Json::Null),
            Some(b't') => self.word(b"true", Json::Bool(true)),
            Some(b'f') => self.word(b"false", Json::Bool(false)),
            Some(b'"') => Ok(Json::String(self.string()?)),
            Some(b'[') => self.array(depth + 1),
            Some(b'{') => self.object(depth + 1),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.error("not the start of a value")),
            None => Err(self.error("the text ends before a value")),
        }
    }

    fn array(&mut self, depth: usize) -> Result<Json, Error> {
        if depth > MAX_DEPTH {
            return Err(self.error("nested too deep"));
        }
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.space();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Array(items));
        }
        loop {
            self.space();
            items.push(self.value(depth)?);
            self.space();
            if self.take(b']') {
                return Ok(Json::Array(items));
            }
            if !self.take(b',') {
                return Err(self.error("no ',' or ']' after an array element"));
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, Error> {
        if depth > MAX_DEPTH {
            return Err(self.error("nested too deep"));
        }
        self.pos += 1; // '{'
        let mut members = Vec::new();
        self.space();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Object(members));
        }
        loop {
            self.space();
            if self.peek() != Some(b'"') {
                return Err(self.error("a member name is not a string"));
            }
            let key = self.string()?;
            self.space();
            if !self.take(b':') {
                return Err(self.error("no ':' after a member name"));
            }
            self.space();
            let value = self.value(depth)?;
            members.push((key, value));
            self.space();
            if self.take(b'}') {
                return Ok(Json::Object(members));
            }
            if !self.take(b',') {
                return Err(self.error("no ',' or '}' after a member"));
            }
        }
    }

    /// A number: `-? (0 | [1-9][0-9]*) (. [0-9]+)? ([eE] [+-]? [0-9]+)?`, kept as its text.
    fn number(&mut self) -> Result<Json, Error> {
        let start = self.pos;
        self.take(b'-');
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => self.digits(),
            _ => return Err(self.error("no digit in a number")),
        }
        if self.take(b'.') {
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.error("no digit after '.'"));
            }
            self.digits();
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.error("no digit in an exponent"));
            }
            self.digits();
        }
        let text = self.text.get(start..self.pos).unwrap_or_default();
        // The grammar above takes ASCII bytes only.
        Ok(Json::Number(String::from_utf8_lossy(text).into_owned()))
    }

    fn digits(&mut self) {
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
    }

    /// A string (at its '"'), as UTF-16 units.
    fn string(&mut self) -> Result<Vec<u16>, Error> {
        self.pos += 1; // '"'
        let mut units = Vec::new();
        loop {
            let at = self.pos;
            let Some(b) = self.next() else {
                return Err(self.error("the text ends inside a string"));
            };
            match b {
                b'"' => return Ok(units),
                b'\\' => self.escape(&mut units)?,
                0x00..=0x1F => {
                    self.pos = at;
                    return Err(self.error("a raw control character in a string"));
                }
                0x20..=0x7F => units.push(u16::from(b)),
                _ => {
                    // A UTF-8 sequence: its code point, then its UTF-16 form.
                    let len = match b {
                        0xC2..=0xDF => 2,
                        0xE0..=0xEF => 3,
                        0xF0..=0xF4 => 4,
                        _ => 0,
                    };
                    let bytes = self.text.get(at..at + len).unwrap_or_default();
                    let Some(c) = std::str::from_utf8(bytes)
                        .ok()
                        .and_then(|s| s.chars().next())
                    else {
                        self.pos = at;
                        return Err(self.error("a string is not UTF-8"));
                    };
                    let mut pair = [0u16; 2];
                    units.extend_from_slice(c.encode_utf16(&mut pair));
                    self.pos = at + len;
                }
            }
        }
    }

    /// One escape (after its '\\').
    fn escape(&mut self, units: &mut Vec<u16>) -> Result<(), Error> {
        let unit = match self.peek() {
            Some(b'"') => u16::from(b'"'),
            Some(b'\\') => u16::from(b'\\'),
            Some(b'/') => u16::from(b'/'),
            Some(b'b') => 0x08,
            Some(b'f') => 0x0C,
            Some(b'n') => u16::from(b'\n'),
            Some(b'r') => u16::from(b'\r'),
            Some(b't') => u16::from(b'\t'),
            Some(b'u') => {
                let mut unit = 0u16;
                for _ in 0..4 {
                    self.pos += 1;
                    let digit = match self.peek() {
                        Some(d @ b'0'..=b'9') => d - b'0',
                        Some(d @ b'a'..=b'f') => d - b'a' + 10,
                        Some(d @ b'A'..=b'F') => d - b'A' + 10,
                        _ => return Err(self.error("a \\u escape needs 4 hex digits")),
                    };
                    unit = (unit << 4) | u16::from(digit);
                }
                // The unit as it is: a lone surrogate stays (module docs).
                unit
            }
            _ => return Err(self.error("not a JSON escape")),
        };
        self.pos += 1;
        units.push(unit);
        Ok(())
    }
}

/// The reader on its own cases: each form, the surrogates, and each error.
#[test]
fn json_reader() {
    let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let ok = |text: &str| parse(text.as_bytes()).unwrap_or_else(|e| panic!("{text:?}: {e}"));
    assert_eq!(ok(" null "), Json::Null);
    assert_eq!(ok("true"), Json::Bool(true));
    assert_eq!(ok("false"), Json::Bool(false));
    for n in ["0", "-0", "12", "-3.25", "1e9", "2E-3", "0.5e+1"] {
        assert_eq!(ok(n), Json::Number(n.to_string()));
    }
    assert_eq!(
        ok(r#""a\"\\\/\b\f\n\r\t""#),
        Json::String(units("a\"\\/\u{8}\u{c}\n\r\t"))
    );
    // Raw characters of 1 to 4 UTF-8 bytes; a code point above U+FFFF is a surrogate pair.
    assert_eq!(ok("\"é☃😀\""), Json::String(units("é☃😀")));
    // Escapes: an escaped pair is its code point; lone surrogates stay lone units.
    assert_eq!(ok(r#""\uD83D\uDE00""#), Json::String(units("😀")));
    assert_eq!(ok(r#""\uD800""#), Json::String(vec![0xD800]));
    assert_eq!(ok(r#""x\udfffy""#), Json::String(vec![0x78, 0xDFFF, 0x79]));
    assert_eq!(ok(r#""\uDE00\uD83D""#), Json::String(vec![0xDE00, 0xD83D]));
    let v = ok(r#"[ "c", {"input": "a", "base": null, "failure": true, "k": [1, {}]}, [] ]"#);
    let items = v.as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].as_units(), Some(&units("c")[..]));
    assert_eq!(
        items[1].get("input").and_then(Json::as_units),
        Some(&units("a")[..])
    );
    assert_eq!(items[1].get("base"), Some(&Json::Null));
    assert_eq!(items[1].get("failure").and_then(Json::as_bool), Some(true));
    assert_eq!(items[1].get("missing"), None);
    assert_eq!(items[0].get("input"), None);
    assert_eq!(items[2], Json::Array(Vec::new()));
    // A repeated key: get gives the first member.
    assert_eq!(
        ok(r#"{"a":1,"a":2}"#).get("a"),
        Some(&Json::Number("1".to_string()))
    );

    let err = |text: &[u8], offset: usize| {
        let e = parse(text).expect_err(&String::from_utf8_lossy(text));
        assert_eq!(e.offset, offset, "{}: {e}", text.escape_ascii());
    };
    err(b"", 0);
    err(b"nul", 0);
    err(b"[1,]", 3);
    err(b"[1 2]", 3);
    err(b"{\"a\" 1}", 5);
    err(b"{1:2}", 1);
    err(b"{\"a\":1,}", 7);
    err(b"\"abc", 4);
    err(b"\"a\nb\"", 2);
    err(b"\"\\x\"", 2);
    err(b"\"\\u12g4\"", 5);
    err(b"\"\\u12", 5);
    err(b"\"\xff\"", 1);
    err(b"\"\xc3\"", 1);
    err(b"\"\xed\xa0\x80\"", 1); // a surrogate in UTF-8 is not UTF-8
    err(b"01", 1);
    err(b"-", 1);
    err(b"1.", 2);
    err(b"1e", 2);
    err(b"1 2", 2);
    err(b"+1", 0);
    let deep = "[".repeat(MAX_DEPTH + 1);
    err(deep.as_bytes(), MAX_DEPTH);
    assert!(
        parse(format!("{}{}", "[".repeat(MAX_DEPTH), "]".repeat(MAX_DEPTH)).as_bytes()).is_ok()
    );
}

//! The UTF-8 and UTF-16 codecs of `TextEncoder` and `TextDecoder` (map M4 W7 piece P1 ENC):
//! plain Rust, std only, no `ep9_vm` type. `encoding.rs` moves the bytes in and out of the JS
//! buffers; this file holds the steps of the WHATWG Encoding Standard.
//!
//! ```text
//!  decode(encoding, state, bytes)      bytes = the pending bytes of `state` + this call's input
//!    UTF-8     String::from_utf8 (no copy when valid), else Utf8Chunks: U+FFFD per maximal
//!              subpart (the standard's UTF-8 decoder); a valid but cut sequence at the end is
//!              kept for the next call when streaming
//!    UTF-16    code units; a lone surrogate is an error; an odd byte or a lead surrogate at
//!              the end is kept when streaming, else one error
//!    then      the BOM rule ("serialize I/O queue"): the first scalar of a stream is dropped
//!              if it is U+FEFF and ignoreBOM is false
//!  encode_into_prefix(units, room)     the scalars of `units` (a lone surrogate is U+FFFD) whose
//!                                      UTF-8 bytes fit in `room`
//! ```
//!
//! State between calls (`State`, packed in a JS number): the pending bytes of a cut UTF-8
//! sequence (at most 3) or the odd byte and the lead surrogate of UTF-16, and "BOM seen". A
//! call without `stream` ends the stream: the next call starts from a new state. A fatal
//! error ends the call with no output; the pending bytes are dropped, "BOM seen" stays as it
//! was when the call streams, and the state is new when it does not (node v24.22.1's rule for
//! UTF-8; node's UTF-16 path is ICU's, which can keep a part of the bad input: route note in
//! `crates/ep9_rt/README.md`).

/// The 3 encodings that `TextDecoder` decodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
}

/// The decoder state between two calls of a stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct State {
    /// UTF-8: the bytes of a cut sequence (`pending_len` of them); UTF-16: byte 0 is the odd
    /// byte when `pending_len` is 1.
    pending: [u8; 3],
    pending_len: u8,
    /// UTF-16: a lead surrogate that waits for its trail.
    lead: Option<u16>,
    /// The first scalar of the stream is out (the BOM rule ran).
    bom_seen: bool,
}

impl State {
    /// The state as a JS number (below 2^29, so an int32).
    pub(crate) fn pack(self) -> u32 {
        let bytes = u32::from(self.pending[0])
            | (u32::from(self.pending[1]) << 8)
            | (u32::from(self.pending[2]) << 16);
        // pending_len <= 3: 2 bits.
        let len = u32::from(self.pending_len & 3) << 24;
        let bom = u32::from(self.bom_seen) << 26;
        match self.lead {
            // A lead surrogate is UTF-16 only, where at most 1 byte waits: the lead takes the
            // bits of bytes 1 and 2.
            Some(l) => (bytes & 0xFF) | (u32::from(l) << 8) | len | bom | (1 << 27),
            None => bytes | len | bom,
        }
    }

    /// The state of [`State::pack`]; a number that no pack made (user code cannot reach it)
    /// still gives a state.
    pub(crate) fn unpack(v: u32) -> State {
        let has_lead = v & (1 << 27) != 0;
        let b = v.to_le_bytes();
        let [b0, b1, b2, _] = b;
        let pending_len = ((v >> 24) & 3) as u8;
        let bom_seen = v & (1 << 26) != 0;
        if has_lead {
            State {
                pending: [b0, 0, 0],
                pending_len: pending_len.min(1),
                lead: Some(((v >> 8) & 0xFFFF) as u16),
                bom_seen,
            }
        } else {
            State {
                pending: [b0, b1, b2],
                pending_len,
                lead: None,
                bom_seen,
            }
        }
    }

    /// The pending bytes, to put before the input of the next call.
    pub(crate) fn pending(&self) -> &[u8] {
        let n = usize::from(self.pending_len).min(self.pending.len());
        self.pending.get(..n).unwrap_or_default()
    }

    /// Whether the first scalar of this stream has already been emitted (BOM rule ran).
    pub(crate) fn bom_seen(&self) -> bool {
        self.bom_seen
    }

    /// Next state on a fatal error: drops pending bytes; preserves `bom_seen` when streaming.
    pub(crate) fn on_fatal(self, stream: bool) -> State {
        if stream {
            State {
                bom_seen: self.bom_seen,
                ..State::default()
            }
        } else {
            State::default()
        }
    }

    /// Next state after a successful UTF-8 decode step.
    pub(crate) fn finish_utf8(self, pending: &[u8], bom_seen: bool, stream: bool) -> State {
        if stream {
            State {
                bom_seen,
                ..self.with_pending(pending)
            }
        } else {
            State::default()
        }
    }

    fn with_pending(mut self, bytes: &[u8]) -> State {
        let n = bytes.len().min(3);
        self.pending = [0; 3];
        for (d, s) in self.pending.iter_mut().zip(bytes) {
            *d = *s;
        }
        self.pending_len = n as u8;
        self
    }
}

/// The text of one call: UTF-8 bytes (a Rust string) or UTF-16 code units. The BOM rule has
/// run: `skip` is 3 (UTF-8) or 1 (UTF-16) when the first scalar was U+FEFF and is dropped.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Text {
    Utf8(String, usize),
    Utf16(Vec<u16>, usize),
}

impl Text {
    /// The UTF-8 text after the BOM rule.
    #[cfg(test)]
    fn utf8(&self) -> Option<&str> {
        match self {
            Text::Utf8(s, skip) => s.get(*skip..),
            Text::Utf16(..) => None,
        }
    }

    /// The code units after the BOM rule.
    #[cfg(test)]
    fn units(&self) -> Vec<u16> {
        match self {
            Text::Utf8(s, skip) => s.get(*skip..).unwrap_or_default().encode_utf16().collect(),
            Text::Utf16(u, skip) => u.get(*skip..).unwrap_or_default().to_vec(),
        }
    }
}

/// The flags of one `decode` call.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Flags {
    pub(crate) stream: bool,
    pub(crate) fatal: bool,
    pub(crate) ignore_bom: bool,
}

/// One `decode` call: `bytes` is `state.pending()` followed by the input of the call. `Ok`:
/// the text and the next state; `Err`: a fatal error (the caller throws) and the next state.
pub(crate) fn decode(
    enc: Encoding,
    state: State,
    bytes: Vec<u8>,
    flags: Flags,
) -> Result<(Text, State), State> {
    // A fatal error drops the pending bytes; "BOM seen" stays when streaming.
    let on_error = if flags.stream {
        State {
            bom_seen: state.bom_seen,
            ..State::default()
        }
    } else {
        State::default()
    };
    let (text, next) = match enc {
        Encoding::Utf8 => match utf8(bytes, flags.stream, flags.fatal) {
            Some((s, pending)) => (Text::Utf8(s, 0), state.with_pending(&pending)),
            None => return Err(on_error),
        },
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let be = enc == Encoding::Utf16Be;
            match utf16(&bytes, be, state.lead, flags.stream, flags.fatal) {
                Some(r) => {
                    let pending: &[u8] = match &r.odd {
                        Some(b) => std::slice::from_ref(b),
                        None => &[],
                    };
                    let next = State {
                        lead: r.lead,
                        ..state.with_pending(pending)
                    };
                    (Text::Utf16(r.units, 0), next)
                }
                None => return Err(on_error),
            }
        }
    };
    let (text, bom_seen) = bom_rule(text, state.bom_seen, flags.ignore_bom);
    let next = if flags.stream {
        State { bom_seen, ..next }
    } else {
        State::default()
    };
    Ok((text, next))
}

/// "Serialize I/O queue": the first scalar of the stream sets "BOM seen" and is dropped if it
/// is U+FEFF (unless ignoreBOM).
fn bom_rule(text: Text, bom_seen: bool, ignore_bom: bool) -> (Text, bool) {
    if ignore_bom || bom_seen {
        return (text, bom_seen);
    }
    match text {
        Text::Utf8(s, _) if s.is_empty() => (Text::Utf8(s, 0), false),
        Text::Utf16(u, _) if u.is_empty() => (Text::Utf16(u, 0), false),
        Text::Utf8(s, _) => {
            let skip = if s.starts_with('\u{FEFF}') { 3 } else { 0 };
            (Text::Utf8(s, skip), true)
        }
        Text::Utf16(u, _) => {
            let skip = usize::from(u.first() == Some(&0xFEFF));
            (Text::Utf16(u, skip), true)
        }
    }
}

/// True if `b` (1 to 3 bytes) is the start of a UTF-8 sequence that more bytes can finish.
fn is_cut_sequence(b: &[u8]) -> bool {
    matches!(std::str::from_utf8(b), Err(e) if e.valid_up_to() == 0 && e.error_len().is_none())
}

/// The standard's UTF-8 decoder over `bytes`: the text and the bytes of a cut sequence at the
/// end (kept when `stream`), or `None` for an error when `fatal`.
fn utf8(bytes: Vec<u8>, stream: bool, fatal: bool) -> Option<(String, Vec<u8>)> {
    let bytes = match String::from_utf8(bytes) {
        Ok(s) => return Some((s, Vec::new())),
        Err(e) => e.into_bytes(),
    };
    let mut out = String::with_capacity(bytes.len() + 2);
    let mut chunks = bytes.utf8_chunks().peekable();
    while let Some(c) = chunks.next() {
        out.push_str(c.valid());
        let bad = c.invalid();
        if bad.is_empty() {
            continue;
        }
        if chunks.peek().is_none() && is_cut_sequence(bad) && stream {
            return Some((out, bad.to_vec()));
        }
        if fatal {
            return None;
        }
        out.push('\u{FFFD}');
    }
    Some((out, Vec::new()))
}

/// What the UTF-16 decoder gives: the code units, and the odd byte and the lead surrogate that
/// wait for the next call (`stream` only).
struct Utf16Out {
    units: Vec<u16>,
    odd: Option<u8>,
    lead: Option<u16>,
}

/// The standard's shared UTF-16 decoder over `bytes` with the lead surrogate of the last call,
/// or `None` for an error when `fatal`.
fn utf16(
    bytes: &[u8],
    be: bool,
    mut lead: Option<u16>,
    stream: bool,
    fatal: bool,
) -> Option<Utf16Out> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    let mut out: Vec<u16> = Vec::with_capacity(pairs.len() + 1);
    for p in pairs {
        let cu = if be {
            u16::from_be_bytes(*p)
        } else {
            u16::from_le_bytes(*p)
        };
        if let Some(l) = lead.take() {
            if (0xDC00..=0xDFFF).contains(&cu) {
                out.push(l);
                out.push(cu);
                continue;
            }
            // The lead has no trail: an error, then `cu` again (the standard puts its 2 bytes
            // back in the queue).
            if fatal {
                return None;
            }
            out.push(0xFFFD);
        }
        match cu {
            0xD800..=0xDBFF => lead = Some(cu),
            0xDC00..=0xDFFF => {
                if fatal {
                    return None;
                }
                out.push(0xFFFD);
            }
            _ => out.push(cu),
        }
    }
    let odd = rest.first().copied();
    if !stream && (odd.is_some() || lead.is_some()) {
        // End of the queue with an odd byte or a lead surrogate: one error.
        if fatal {
            return None;
        }
        out.push(0xFFFD);
        return Some(Utf16Out {
            units: out,
            odd: None,
            lead: None,
        });
    }
    Some(Utf16Out {
        units: out,
        odd,
        lead,
    })
}

/// `encodeInto`: the UTF-8 bytes of the scalars of `units` (a lone surrogate is U+FFFD) that
/// fit in `room` bytes, and the count of code units they use (`read`).
pub(crate) fn encode_into_prefix(units: &[u16], room: usize) -> (usize, Vec<u8>) {
    let mut out = Vec::new();
    let read = ep9_platform::simd_codec::utf16_to_utf8_lossy(units, room, &mut out);
    (read, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(stream: bool, fatal: bool, ignore_bom: bool) -> Flags {
        Flags {
            stream,
            fatal,
            ignore_bom,
        }
    }

    /// Runs `chunks` (bytes, stream) through one decoder; each result as code units, or
    /// `None` for a fatal error.
    fn run(enc: Encoding, fatal: bool, chunks: &[(&[u8], bool)]) -> Vec<Option<Vec<u16>>> {
        let mut state = State::default();
        let mut out = Vec::new();
        for (bytes, stream) in chunks {
            let mut b = state.pending().to_vec();
            b.extend_from_slice(bytes);
            let st = State::unpack(state.pack());
            assert_eq!(st, state, "pack round trip");
            match decode(enc, st, b, flags(*stream, fatal, false)) {
                Ok((t, s)) => {
                    out.push(Some(t.units()));
                    state = s;
                }
                Err(s) => {
                    out.push(None);
                    state = s;
                }
            }
        }
        out
    }

    fn u(s: &str) -> Option<Vec<u16>> {
        Some(s.encode_utf16().collect())
    }

    #[test]
    fn utf8_replaces_each_maximal_subpart() {
        let one = |b: &[u8]| run(Encoding::Utf8, false, &[(b, false)]).remove(0);
        assert_eq!(one(&[0xF0, 0x8F, 0x92]), u("\u{FFFD}\u{FFFD}\u{FFFD}"));
        assert_eq!(one(&[0xF0, 0x9F, 0x41]), u("\u{FFFD}A"));
        assert_eq!(one(&[0xF0, 0x41, 0xF0]), u("\u{FFFD}A\u{FFFD}"));
        assert_eq!(one(&[0xF0, 0x9F, 0x92]), u("\u{FFFD}"));
        assert_eq!(one(&[0xED, 0xA0, 0x80]), u("\u{FFFD}\u{FFFD}\u{FFFD}"));
        assert_eq!(one(&[0xC0, 0x80]), u("\u{FFFD}\u{FFFD}"));
        assert_eq!(one(&[0x61, 0xFF, 0x62]), u("a\u{FFFD}b"));
    }

    #[test]
    fn utf8_streams_a_cut_sequence() {
        let r = run(
            Encoding::Utf8,
            false,
            &[
                (&[0xF0], true),
                (&[0x8F], true),
                (&[0x92], true),
                (&[], false),
                (&[0xE2, 0x82], true),
                (&[0xAC], false),
                (&[0xF0, 0x9F], true),
                (&[0x41], true),
                (&[], false),
                (&[0xF0, 0x9F, 0x98], true),
                (&[0x80, 0x80], false),
            ],
        );
        assert_eq!(
            r,
            [
                u(""),
                u("\u{FFFD}\u{FFFD}"),
                u("\u{FFFD}"),
                u(""),
                u(""),
                u("\u{20AC}"),
                u(""),
                u("\u{FFFD}A"),
                u(""),
                u(""),
                u("\u{1F600}\u{FFFD}"),
            ]
        );
        // A stream that ends cut gives one U+FFFD.
        let r = run(
            Encoding::Utf8,
            false,
            &[(&[0xF0], true), (&[0x9F], true), (&[], false)],
        );
        assert_eq!(r, [u(""), u(""), u("\u{FFFD}")]);
    }

    #[test]
    fn the_bom_rule() {
        let r = run(
            Encoding::Utf8,
            false,
            &[
                (&[0xEF, 0xBB, 0xBF, 0x41], true),
                (&[0xEF, 0xBB, 0xBF, 0x42], false),
                (&[0xEF, 0xBB, 0xBF, 0x43], false),
                (&[0xEF, 0xBB], true),
                (&[0xBF], true),
                (&[0x41], false),
            ],
        );
        assert_eq!(r, [u("A"), u("\u{FEFF}B"), u("C"), u(""), u(""), u("A")]);
        let r = run(
            Encoding::Utf16Le,
            false,
            &[
                (&[0xFF, 0xFE, 0x41, 0], true),
                (&[0xFF, 0xFE], false),
                (&[0xFE, 0xFF], false),
            ],
        );
        assert_eq!(r, [u("A"), u("\u{FEFF}"), u("\u{FFFE}")]);
        let r = run(
            Encoding::Utf16Be,
            false,
            &[(&[0xFE], true), (&[0xFF], true), (&[0, 0x41], false)],
        );
        assert_eq!(r, [u(""), u(""), u("A")]);
        let r = decode(
            Encoding::Utf8,
            State::default(),
            vec![0xEF, 0xBB, 0xBF],
            flags(false, false, true),
        );
        assert_eq!(
            r.map(|(t, _)| t.utf8().map(str::to_owned)),
            Ok(Some("\u{FEFF}".to_owned()))
        );
    }

    #[test]
    fn utf16_surrogates_and_odd_bytes() {
        let one = |e, b: &[u8]| run(e, false, &[(b, false)]).remove(0);
        assert_eq!(one(Encoding::Utf16Le, &[0x00, 0xD8, 0x00]), u("\u{FFFD}"));
        assert_eq!(
            one(Encoding::Utf16Le, &[0x00, 0xDC, 0x41, 0x00]),
            u("\u{FFFD}A")
        );
        assert_eq!(one(Encoding::Utf16Le, &[0x41, 0x00, 0x42]), u("A\u{FFFD}"));
        assert_eq!(
            one(Encoding::Utf16Le, &[0x3D, 0xD8, 0x00, 0xDE, 0x41, 0x00]),
            u("\u{1F600}A")
        );
        assert_eq!(
            one(Encoding::Utf16Be, &[0xD8, 0x3D, 0x00, 0x41]),
            u("\u{FFFD}A")
        );
        let r = run(
            Encoding::Utf16Le,
            false,
            &[
                (&[0x00, 0xD8], true),
                (&[0x00, 0xD8], true),
                (&[0x00, 0xDC], false),
            ],
        );
        assert_eq!(r, [u(""), u("\u{FFFD}"), u("\u{10000}")]);
        let r = run(
            Encoding::Utf16Le,
            false,
            &[
                (&[0x00, 0xD8], true),
                (&[0x41, 0x00], true),
                (&[0x42, 0], true),
                (&[], false),
            ],
        );
        assert_eq!(r, [u(""), u("\u{FFFD}A"), u("B"), u("")]);
        let r = run(
            Encoding::Utf16Le,
            false,
            &[(&[0x41], true), (&[0x00, 0x42], true), (&[0x00], false)],
        );
        assert_eq!(r, [u(""), u("A"), u("B")]);
    }

    #[test]
    fn fatal_errors_and_the_state_after_them() {
        // The WPT case textdecoder-fatal-streaming "Fatal flag, streaming cases".
        let odd: &[u8] = &[0x00];
        let even: &[u8] = &[0x00, 0x00];
        let r = run(
            Encoding::Utf16Le,
            true,
            &[
                (odd, true),
                (odd, false),
                (even, true),
                (odd, false),
                (odd, true),
                (even, false),
                (even, true),
                (even, false),
            ],
        );
        assert_eq!(
            r,
            [u(""), u("\0"), u("\0"), None, u(""), None, u("\0"), u("\0")]
        );
        // UTF-8: "BOM seen" stays after an error of a stream; a call without stream ends it.
        let r = run(
            Encoding::Utf8,
            true,
            &[
                (&[0xEF, 0xBB, 0xBF], true),
                (&[0xFF], true),
                (&[0xEF, 0xBB, 0xBF, 0x41], true),
                (&[0xE2], true),
                (&[0x41], false),
                (&[0xEF, 0xBB, 0xBF, 0x42], false),
                (&[0xE2, 0x82], true),
                (&[0x41], true),
                (&[0x42], true),
            ],
        );
        assert_eq!(
            r,
            [
                u(""),
                None,
                u("\u{FEFF}A"),
                u(""),
                None,
                u("B"),
                u(""),
                None,
                u("B")
            ]
        );
        let r = run(
            Encoding::Utf8,
            true,
            &[(&[0xC0], false), (&[0xF0, 0x9F], true), (&[], false)],
        );
        assert_eq!(r, [None, u(""), None]);
    }

    #[test]
    fn pack_holds_every_field() {
        let s = State {
            pending: [0xF0, 0x9F, 0x98],
            pending_len: 3,
            lead: None,
            bom_seen: true,
        };
        assert_eq!(State::unpack(s.pack()), s);
        let s = State {
            pending: [0xAB, 0, 0],
            pending_len: 1,
            lead: Some(0xDBFF),
            bom_seen: false,
        };
        assert_eq!(State::unpack(s.pack()), s);
        assert!(s.pack() < 1 << 29);
        assert_eq!(State::default().pack(), 0);
    }

    #[test]
    fn encode_into_stops_before_a_scalar_that_does_not_fit() {
        let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(encode_into_prefix(&units("abc"), 2), (2, b"ab".to_vec()));
        assert_eq!(encode_into_prefix(&units("\u{e9}a"), 1), (0, vec![]));
        assert_eq!(encode_into_prefix(&units("\u{1F600}z"), 3), (0, vec![]));
        assert_eq!(
            encode_into_prefix(&units("\u{1F600}z"), 4),
            (2, vec![0xF0, 0x9F, 0x98, 0x80])
        );
        assert_eq!(
            encode_into_prefix(&[0xD800, 0x7A], 3),
            (1, vec![0xEF, 0xBF, 0xBD])
        );
        assert_eq!(
            encode_into_prefix(&[0xD800, 0x7A], 4),
            (2, vec![0xEF, 0xBF, 0xBD, 0x7A])
        );
        assert_eq!(encode_into_prefix(&[], 0), (0, vec![]));
    }
}

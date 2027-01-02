//! The events of a child process on their way to its parent: each one is a message in the output of the child, between
//! the texts that the program writes itself (node's `reporter/v8-serializer.js` and the parser of `FileTest`).
//!
//! ```text
//!  FF 0F | length, 4 bytes, the highest first | FF 0F and the event in the V8 format     a text of the program ..
//! ```

use ep9_vm::{Args, Cx, JsResult, Local};

use super::{V, calls, caught, keep, none};
use crate::clone;
use crate::node::{buffer, get, worker};

const HEADER: [u8; 2] = [0xFF, 0x0F];
/// The header and the length.
const HEAD: usize = HEADER.len() + 4;

/// `message(event)` of `lib/test_reporters.ts`: the event as a Buffer.
pub(super) fn message_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let event = args.get(0);
    let data = calls::read(cx, event, "data")?;
    let mut details = none();
    let mut error = none();
    if !data.is_undefined_or_null() {
        details = calls::read(cx, data, "details")?;
    }
    if !details.is_undefined_or_null() {
        error = calls::read(cx, details, "error")?;
    }
    let k = keep(cx)?;
    let has_error = cx.to_boolean(error);
    if has_error {
        // (the error has a form of its own only while it is written)
        let serdes = get(cx, k, worker::ERRORS)?;
        let form = super::invoke(cx, serdes, "serializeError", &[error])?;
        cx.put(details, "error", form)?;
    }
    let parcel = clone::serialize(cx, k, event, None, None);
    let parcel = caught(cx, parcel)?;
    if has_error {
        cx.put(details, "error", error)?;
    }
    let parcel = match parcel {
        Ok(parcel) => parcel,
        Err(e) => return Err(cx.throw(e)),
    };
    let bytes = &parcel.wire.bytes;
    let length = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    let mut all = Vec::with_capacity(HEAD + bytes.len());
    all.extend_from_slice(&HEADER);
    all.extend_from_slice(&length.to_be_bytes());
    all.extend_from_slice(bytes);
    buffer::new_buffer(cx, k, &all)
}

/// A part of the output of a child process.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// What the program wrote.
    Text(Vec<u8>),
    /// A byte of a message that never ends, at the end of the output.
    Byte(u8),
    Message(Vec<u8>),
}

/// The output of a child process that no event has yet.
#[derive(Default)]
pub(super) struct Input {
    bytes: Vec<u8>,
    /// How many of them are out.
    from: usize,
}

impl Input {
    pub(super) fn feed(&mut self, bytes: &[u8]) {
        self.bytes.drain(..self.from);
        self.from = 0;
        self.bytes.extend_from_slice(bytes);
    }

    fn take(&mut self, n: usize) -> Vec<u8> {
        let part = self
            .bytes
            .get(self.from..self.from + n)
            .unwrap_or_default()
            .to_vec();
        self.from += n;
        part
    }

    /// The next part that is whole. `is_end`: nothing comes any more, so each byte is part of something.
    pub(super) fn next(&mut self, is_end: bool) -> Option<Part> {
        let rest = self.bytes.get(self.from..).unwrap_or_default();
        let (&first, n) = (rest.first()?, rest.len());
        let header = rest.windows(HEADER.len()).position(|w| w == HEADER);
        match header {
            Some(0) => {}
            Some(at) => return Some(Part::Text(self.take(at))),
            None => {
                // (the first byte of a header can be the last one of a chunk)
                let held = usize::from(!is_end && rest.last() == HEADER.first());
                return (n > held).then(|| Part::Text(self.take(n - held)));
            }
        }
        let length = rest.get(HEADER.len()..HEAD).and_then(|b| b.try_into().ok());
        let end = length.map(|b| HEAD + u32::from_be_bytes(b) as usize);
        match end.filter(|end| *end <= n) {
            Some(end) => {
                let mut message = self.take(end);
                message.drain(..HEAD);
                Some(Part::Message(message))
            }
            None if is_end => {
                self.from += 1;
                Some(Part::Byte(first))
            }
            None => None,
        }
    }
}

/// The event of a message.
pub(super) fn event<'s>(cx: &mut Cx<'s>, bytes: Vec<u8>) -> JsResult<V<'s>> {
    let k = keep(cx)?;
    let wire = clone::Wire {
        bytes,
        ..clone::Wire::default()
    };
    clone::read(cx, k, &wire, None, None)
}

/// The error of an event, as the child had it.
pub(super) fn error<'s>(cx: &mut Cx<'s>, form: V<'s>) -> JsResult<V<'s>> {
    let k = keep(cx)?;
    let serdes = get(cx, k, worker::ERRORS)?;
    super::invoke(cx, serdes, "deserializeError", &[form])
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "a test")]
mod tests {
    use super::*;

    fn message(body: &[u8]) -> Vec<u8> {
        let mut all = HEADER.to_vec();
        all.extend((body.len() as u32).to_be_bytes());
        all.extend(body);
        all
    }

    fn all(input: &mut Input, is_end: bool) -> Vec<Part> {
        std::iter::from_fn(|| input.next(is_end)).collect()
    }

    #[test]
    fn texts_and_messages_come_apart_at_each_cut() {
        let mut bytes = b"before".to_vec();
        bytes.extend(message(b"one"));
        bytes.extend(message(b"\xFF\x0Ftwo"));
        bytes.extend(b"after");
        for cut in 0..bytes.len() {
            let mut input = Input::default();
            input.feed(&bytes[..cut]);
            let mut parts = all(&mut input, false);
            input.feed(&bytes[cut..]);
            parts.extend(all(&mut input, false));
            parts.extend(all(&mut input, true));
            let messages: Vec<&Part> = parts
                .iter()
                .filter(|p| matches!(p, Part::Message(_)))
                .collect();
            assert_eq!(
                messages,
                [
                    &Part::Message(b"one".to_vec()),
                    &Part::Message(b"\xFF\x0Ftwo".to_vec())
                ],
                "cut at {cut}"
            );
            let text: Vec<u8> = parts
                .iter()
                .flat_map(|p| match p {
                    Part::Text(text) => text.clone(),
                    _ => Vec::new(),
                })
                .collect();
            assert_eq!(text, b"beforeafter", "cut at {cut}");
        }
    }

    #[test]
    fn a_message_with_no_end_is_text_at_the_end() {
        let mut input = Input::default();
        input.feed(&[0xFF, 0x0F, 0, 0, 1, 0, b'a']);
        assert_eq!(all(&mut input, false), []);
        assert_eq!(
            all(&mut input, true),
            [Part::Byte(0xFF), Part::Text(vec![0x0F, 0, 0, 1, 0, b'a'])]
        );
        let mut input = Input::default();
        input.feed(&[b'a', 0xFF]);
        assert_eq!(all(&mut input, false), [Part::Text(vec![b'a'])]);
        assert_eq!(all(&mut input, true), [Part::Text(vec![0xFF])]);
    }
}

// ep9 code (R40 W4-3, section 3.2). The reason table of src/status.rs is a port of node's
// STATUS_CODES (MIT; that file keeps node's copyright and licence lines).

//! `ep9_http`: the HTTP/1.1 request parser of ep9, with no IO (R40 W4-3, section 3.2). Bytes go
//! in, events come out. One write helper puts a response head into a `Vec<u8>`. No socket, no
//! timer, no JS, no tokio: the IO layer (W4-2, W4-4) owns those.
//!
//! ```text
//!  socket bytes (the IO layer)
//!         |
//!         v
//!  Conn::feed(&[u8]) ----> Event::NeedMore            wait for more bytes
//!         |                Event::Head(Head)          spans into the Conn buffer, 0 allocations
//!         |                Event::Body(Span)          the whole body (CL or de-chunked), after its Head
//!  Conn::next()  -------> Event::Busy                 a message waits for its answer: call release()
//!         |                Event::Reject(400|413|431|505)   then close; every later call returns it again
//!         |                Event::Close               the last answer had "close": later bytes are ignored
//!  Conn::release() -----> drop the answered message; the next pipelined request can parse
//!
//!  write_head(&mut Vec<u8>, &Response) / write_continue / reject_bytes / imf_fixdate   (the write side)
//! ```
//!
//! [`node`] is a second parser, for `node:http`: requests and responses, input in any pieces, and the answers, codes and
//! places of the parser of node. `Conn` does not use it: it stays as strict and as fast as it is.
//!
//! The states of one `Conn`:
//!
//! ```text
//!           +---------------------------- release(), keep-alive -------------------------+
//!           v                                                                            |
//!   [ReadHead] --head done, no body--> [Answer] --release(), close--> [Done] (Close)     |
//!       |    \--head done, CL or chunked--> [ReadBody] --body done--> [Answer] ----------+
//!       |                                       |
//!       +------ any refusal ------------------> [Rejected] (Reject, sticky)
//! ```
//!
//! A head or body kind of `Length` or `Chunked` is followed by exactly one `Body` event (also an
//! empty one). Pipelined requests parse in order: after a message the `Conn` returns `Busy`
//! until `release()`.
//!
//! # The refusal rules
//!
//! The rules follow node's own parser (llhttp in its strict default form) where R40 is open.
//! Each has a vector in `tests/data/ep9-extra.vec`.
//!
//! | Rule | What | Result |
//! |---|---|---|
//! | F1 | a line end in the head, a chunk line or the trailers that is not CR LF (a bare LF, or a CR with no LF after it) | 400 |
//! | F2 | empty lines (CR LF) before the request line are skipped; they count in the head limit | - |
//! | F3 | a head longer than `max_head` with no end found | 431 |
//! | F4 | more than `max_headers` header lines | 431 |
//! | F5 | a line fold (a line that starts with SP or HTAB) | 400 |
//! | F6 | SP or HTAB between the field name and the colon | 400 |
//! | F7 | a field name that is not a token; a value with a CTL other than HTAB | 400 |
//! | F8 | `Content-Length` and `Transfer-Encoding` both present | 400 |
//! | F9 | more than one `Content-Length` field (equal or not), a list, an empty value, a non-digit, more than 19 digits | 400 |
//! | F10 | `Content-Length` above `max_body` (refused at the head) | 413 |
//! | F11 | `Transfer-Encoding` that is not exactly one field with the value `chunked` (ASCII case-insensitive, OWS trimmed) | 400 |
//! | F12 | `Transfer-Encoding` in an HTTP/1.0 request | 400 |
//! | F13 | a chunk line that is not `1*16HEXDIG *( BWS ";" BWS token [ BWS "=" BWS ( token / quoted-string ) ] ) CRLF` | 400 |
//! | F14 | a chunk line longer than `max_head` bytes | 413 |
//! | F15 | chunk data not followed by CR LF | 400 |
//! | F16 | the running body total (CL or chunked) above `max_body` | 413 |
//! | F17 | the trailer section: F1, F3 to F7 with the same limits; then dropped (no trailer API) | 400 or 431 |
//! | F18 | with `require_host` on: HTTP/1.1 with 0 or 2 or more `Host` fields; HTTP/1.0 with 2 or more | 400 |
//! | F19 | a version of the form `HTTP/<digit>.<digit>` that is not 1.0 or 1.1 | 505 |
//! | F20 | a version not of that form; a bad method or target byte | 400 |
//! | F21 | the method `CONNECT` | 400 |
//!
//! The result depends only on the byte stream, not on how it was cut: the `Conn` reads the
//! bytes once, in order, and the first decisive event wins. A bare LF or a bad CR (F1) inside
//! the limit gives 400; the end of the head inside the limit starts the head parse; the limit
//! plus 1 byte with no end gives 431. A CR at the last buffered byte waits for the next byte.
//! The head parse (httparse, in `src/head.rs` only) runs once, on the whole head.
//!
//! # Lints
//!
//! - `#![forbid(unsafe_code)]`: no unsafe code (R40:263; httparse has its own SIMD).
//! - A request is untrusted input, and a release build aborts on a panic (H23). So the crate
//!   denies the lint set of `ep9_url` (`unwrap_used`, `expect_used`, `indexing_slicing`,
//!   `panic`, `unreachable`): slices use `.get()`.
#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod chunked;
mod conn;
mod date;
mod framing;
mod head;
mod limits;
pub mod node;
mod status;
mod write;

pub use conn::{BodyKind, Conn, Event, Head, Method, Phase, Reject, Span, Version};
pub use date::{FixDate, MAX_FIXDATE_SECS, imf_fixdate};
pub use limits::Limits;
pub use write::{
    ConnLine, HeaderBlock, PreparedResponse, Response, WriteError, reject_bytes, timeout_bytes,
    write_continue, write_head, write_head_block,
};

//! The skeleton of an eval text: what oxc parses in place of it.
//!
//! ```text
//! text      function f(a) { return a + b; }   class C { m() { "use strict"; x() } }
//! skeleton  function f(a) {               }   class C { m() { "use strict";     } }
//! ```
//!
//! | # | Invariant | Why it holds or matters |
//! |---|---|---|
//! | S1 | The skeleton has the length of the text, and the same bytes outside the skipped bodies | Every span of the parse is a span of the text |
//! | S2 | A body with its own `"use strict"` keeps its directives | The function is strict for oxc too, and oxc checks its parameters by it |
//! | S3 | The blanks are spaces, with no line end; from [`COMMENT_FROM`] bytes on they are in a block comment | No rule looks at a line end before the `}` of a body, and that `}` stands before a `-->` in its line. oxc reads a comment with SIMD, and white space byte by byte. It also looks at the first byte of a comment that is no white space, for one with a meaning (`/* @__PURE__ */`): that is a `-` |

use std::cell::Cell;

use super::Recognized;

/// The shortest blank that is a comment.
const COMMENT_FROM: usize = 64;

/// The ends of that comment (S3).
const COMMENT: (&str, &str) = ("/*-", "*/");

/// Blanks to copy from.
static SPACES: &str = match core::str::from_utf8(&[b' '; 4096]) {
    Ok(spaces) => spaces,
    Err(_) => panic!("ASCII"),
};

/// The largest skeleton whose memory a thread keeps for the next one, in bytes.
const KEPT_BYTES: usize = 256 << 10;

thread_local! {
    /// Empty, with the memory of an earlier skeleton of this thread.
    static KEPT: Cell<String> = const { Cell::new(String::new()) };
}

/// Runs `job` with the skeleton of `text`, which has the facts `r`.
pub(crate) fn with<R>(text: &str, r: &Recognized, job: impl FnOnce(&str) -> R) -> R {
    with_wrapped([""; 2], text, r, "", job)
}

/// Runs `job` with `before`, the skeleton of `text`, and `after`. The facts `r` have the offsets of
/// the result.
pub(crate) fn with_wrapped<R>(
    before: [&str; 2],
    text: &str,
    r: &Recognized,
    after: &str,
    job: impl FnOnce(&str) -> R,
) -> R {
    // A skeleton inside `job` finds an empty string here, and so does the one after a panic.
    let mut out = KEPT.take();
    wrapped(&mut out, before, text, r, after);
    let made = job(&out);
    if out.capacity() <= KEPT_BYTES {
        out.clear();
        KEPT.set(out);
    }
    made
}

/// Test only: the bytes that this thread keeps.
#[cfg(test)]
pub(crate) fn kept_bytes() -> usize {
    let kept = KEPT.take();
    let bytes = kept.capacity();
    KEPT.set(kept);
    bytes
}

fn wrapped(out: &mut String, before: [&str; 2], text: &str, r: &Recognized, after: &str) {
    let start = before[0].len() + before[1].len();
    out.reserve(start + text.len() + after.len());
    out.extend(before);
    let mut from = 0;
    for f in &r.functions {
        let (keep_to, close) = (f.keep_to as usize - start, f.body_close as usize - start);
        out.push_str(&text[from..keep_to]);
        push_blanks(out, close - keep_to);
        from = close;
    }
    out.push_str(&text[from..]);
    out.push_str(after);
}

fn push_blanks(out: &mut String, mut blanks: usize) {
    let comment = blanks >= COMMENT_FROM;
    if comment {
        out.push_str(COMMENT.0);
        blanks -= COMMENT.0.len() + COMMENT.1.len();
    }
    while blanks > 0 {
        let n = blanks.min(SPACES.len());
        out.push_str(&SPACES[..n]);
        blanks -= n;
    }
    if comment {
        out.push_str(COMMENT.1);
    }
}

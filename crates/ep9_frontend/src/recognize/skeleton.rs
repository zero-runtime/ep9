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
//! | S4 | [`with_short`]: in a text of more than [`KEPT_BYTES`] whose long blanks are 7 of its 8 parts or more, a body of [`COMMENT_FROM`] bytes or more has one space, and [`Cuts::restore`] gives each span of the parse its place in the text, and the parse the text | S1 costs a write, a read and new pages for all of a text that is mostly blanks. The one space keeps the end of the `{` and the start of the `}` apart, so each offset has one place in the text |

use std::cell::Cell;

use ep9_mem::HugeParseBlocks;
use oxc_ast::ast::Program;
use oxc_ast_visit::VisitMut;
use oxc_span::Span;

use super::{FnFacts, Recognized};
use crate::buffers::{PVec, pvec};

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
    let total = before[0].len() + before[1].len() + text.len() + after.len();
    if total > KEPT_BYTES {
        let mut out = Vec::with_capacity_in(total, HugeParseBlocks);
        wrapped_bytes(&mut out, before, text, r, after);
        let skeleton = std::str::from_utf8(&out).expect("skeleton is UTF-8");
        return job(skeleton);
    }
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

/// [`with`] for a parse: the skeleton of a long text that is mostly long blanks is a short one (S4).
pub(crate) fn with_short<R>(text: &str, r: &Recognized, job: impl FnOnce(&str, &Cuts) -> R) -> R {
    let long = r.functions.iter().map(blank).filter(|&b| b >= COMMENT_FROM);
    // The walk of [`Cuts::restore`] costs 3 to 9% of the compile of a text that is mostly code outside of
    // these blanks, and it pays from about 7 / 8 on.
    if text.len() <= KEPT_BYTES || long.sum::<usize>() < text.len() / 8 * 7 {
        return with(text, r, |skeleton| job(skeleton, &Cuts::default()));
    }
    let (count, bytes) = r
        .functions
        .iter()
        .map(blank)
        .filter(|&b| b >= COMMENT_FROM)
        .fold((0, 0), |(n, sum), b| (n + 1, sum + b - 1));
    let short_len = text.len() - bytes;
    let mut cuts = Vec::with_capacity_in(count, HugeParseBlocks);
    if short_len <= KEPT_BYTES {
        let mut out = KEPT.take();
        out.reserve(short_len);
        fill_short_str(&mut out, &mut cuts, text, r, COMMENT_FROM);
        let made = job(&out, &Cuts(cuts));
        if out.capacity() <= KEPT_BYTES {
            out.clear();
            KEPT.set(out);
        }
        return made;
    }
    let mut out = Vec::with_capacity_in(short_len, HugeParseBlocks);
    fill_short_bytes(&mut out, &mut cuts, text, r, COMMENT_FROM);
    let skeleton = std::str::from_utf8(&out).expect("short skeleton is UTF-8");
    job(skeleton, &Cuts(cuts))
}

/// The bytes of a body that the skeleton does not have.
fn blank(f: &FnFacts) -> usize {
    (f.body_close - f.keep_to) as usize
}

/// The text that a short skeleton does not have (S4).
pub(crate) struct Cuts(PVec<Cut>);

impl Default for Cuts {
    fn default() -> Self {
        Self(pvec())
    }
}

/// From the offset `from` of the skeleton on, a byte stands `by` bytes further on in the text.
#[derive(Clone, Copy)]
struct Cut {
    from: u32,
    by: u32,
}

impl Cuts {
    /// Test only: a cut that moves nothing, so that [`Cuts::restore`] walks (T-PASS of `probe.rs`).
    #[cfg(test)]
    pub(crate) fn one() -> Cuts {
        let mut cuts = pvec();
        cuts.push(Cut { from: 1, by: 0 });
        Cuts(cuts)
    }

    /// Gives each span of `program`, the parse of the skeleton, its place in `text`, and the program
    /// that text: `oxc_semantic` reads a literal there by its span. The comments keep theirs. The walk
    /// has no stop: the caller has the stack for the height of the program.
    pub(crate) fn restore<'a>(&self, program: &mut Program<'a>, text: &'a str) {
        if !self.0.is_empty() {
            program.source_text = text;
            let mut walk = Restore {
                cuts: &self.0,
                next: 0,
            };
            walk.visit_program(program);
        }
    }
}

struct Restore<'c> {
    cuts: &'c [Cut],
    /// How many cuts are before the last offset. The next one is most often between the same two.
    next: usize,
}

impl Restore<'_> {
    fn place(&mut self, at: u32) -> u32 {
        let after = |c: &Cut| c.from <= at;
        let near = self.cuts[..self.next].last().is_none_or(after)
            && !self.cuts.get(self.next).is_some_and(after);
        if !near {
            self.next = self.cuts.partition_point(after);
        }
        at + self.cuts[..self.next].last().map_or(0, |c| c.by)
    }
}

impl<'a> VisitMut<'a> for Restore<'_> {
    fn visit_span(&mut self, span: &mut Span) {
        *span = Span::new(self.place(span.start), self.place(span.end));
    }
}

/// The skeleton of `text` with one space for each blank of `long` bytes or more (S4). `long`: at
/// least 1.
#[cfg(test)]
pub(super) fn short(text: &str, r: &Recognized, long: usize) -> (String, Cuts) {
    let cut = r.functions.iter().map(blank).filter(|&b| b >= long);
    let (count, bytes) = cut.fold((0, 0), |(n, sum), b| (n + 1, sum + b - 1));
    let mut out = String::with_capacity(text.len() - bytes);
    let mut cuts = Vec::with_capacity_in(count, HugeParseBlocks);
    fill_short_str(&mut out, &mut cuts, text, r, long);
    (out, Cuts(cuts))
}

fn fill_short_str(out: &mut String, cuts: &mut PVec<Cut>, text: &str, r: &Recognized, long: usize) {
    let mut from = 0;
    for f in &r.functions {
        let close = f.body_close as usize;
        out.push_str(&text[from..f.keep_to as usize]);
        if blank(f) >= long {
            out.push(' ');
            cuts.push(Cut {
                from: out.len() as u32,
                by: (close - out.len()) as u32,
            });
        } else {
            push_blanks(out, blank(f));
        }
        from = close;
    }
    out.push_str(&text[from..]);
}

fn fill_short_bytes(
    out: &mut PVec<u8>,
    cuts: &mut PVec<Cut>,
    text: &str,
    r: &Recognized,
    long: usize,
) {
    let mut from = 0;
    for f in &r.functions {
        let close = f.body_close as usize;
        out.extend_from_slice(&text.as_bytes()[from..f.keep_to as usize]);
        if blank(f) >= long {
            out.push(b' ');
            cuts.push(Cut {
                from: out.len() as u32,
                by: (close - out.len()) as u32,
            });
        } else {
            push_blanks_bytes(out, blank(f));
        }
        from = close;
    }
    out.extend_from_slice(&text.as_bytes()[from..]);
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

fn wrapped_bytes(out: &mut PVec<u8>, before: [&str; 2], text: &str, r: &Recognized, after: &str) {
    let start = before[0].len() + before[1].len();
    out.extend_from_slice(before[0].as_bytes());
    out.extend_from_slice(before[1].as_bytes());
    let mut from = 0;
    for f in &r.functions {
        let (keep_to, close) = (f.keep_to as usize - start, f.body_close as usize - start);
        out.extend_from_slice(&text.as_bytes()[from..keep_to]);
        push_blanks_bytes(out, close - keep_to);
        from = close;
    }
    out.extend_from_slice(&text.as_bytes()[from..]);
    out.extend_from_slice(after.as_bytes());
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

fn push_blanks_bytes(out: &mut PVec<u8>, mut blanks: usize) {
    let comment = blanks >= COMMENT_FROM;
    if comment {
        out.extend_from_slice(COMMENT.0.as_bytes());
        blanks -= COMMENT.0.len() + COMMENT.1.len();
    }
    while blanks > 0 {
        let n = blanks.min(SPACES.len());
        out.extend_from_slice(&SPACES.as_bytes()[..n]);
        blanks -= n;
    }
    if comment {
        out.extend_from_slice(COMMENT.1.as_bytes());
    }
}

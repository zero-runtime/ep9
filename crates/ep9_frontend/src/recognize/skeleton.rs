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
//! | S3 | The blanks are spaces, with no line end; from [`COMMENT_FROM`] bytes on they are in a block comment | No rule looks at a line end before the `}` of a body, and that `}` stands before a `-->` in its line. oxc reads a comment with SIMD, and white space byte by byte |

use super::Recognized;

/// The shortest blank that is a comment.
const COMMENT_FROM: usize = 64;

/// Blanks to copy from.
static SPACES: [u8; 4096] = [b' '; 4096];

/// The skeleton of `text` with the facts `r` of the same text.
pub(crate) fn build(text: &str, r: &Recognized) -> String {
    let spaces = core::str::from_utf8(&SPACES).expect("ASCII");
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for f in &r.functions {
        out.push_str(&text[from..f.keep_to as usize]);
        let mut blanks = (f.body_close - f.keep_to) as usize;
        let comment = blanks >= COMMENT_FROM;
        if comment {
            out.push_str("/*");
            blanks -= 4;
        }
        while blanks > 0 {
            let n = blanks.min(spaces.len());
            out.push_str(&spaces[..n]);
            blanks -= n;
        }
        if comment {
            out.push_str("*/");
        }
        from = f.body_close as usize;
    }
    out.push_str(&text[from..]);
    out
}

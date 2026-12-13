//! The text guards of R38 rule P-1 on the files that edit the offsets of a URL.
//!
//! ```text
//!  src/url.rs (code lines; `//` comment lines are skipped)
//!       ├──► no `saturating_` and no `wrapping_` operation: a shift that leaves
//!       │    0 ..= max_offset sets Flow::too_long instead (url::shift)
//!       └──► no `+` or `-` (and no `+=` or `-=`) right after an offset name: an offset
//!            changes only through url::shift / url::moved, and a read of `offset + k`
//!            is written on a widened value (`u64::from(offset) + k`, `ix_add`), which
//!            puts a `)` between the name and the operator
//! ```
//!
//! `host.rs` (U1b, its second pass), `parser.rs` (U1c) and `setters.rs` (U3) join the list as
//! they land.

/// The files under the guard, with their names for the messages.
const FILES: [(&str, &str); 1] = [("src/url.rs", include_str!("../src/url.rs"))];

/// The 7 offsets of `UrlComponents` (the port is a number, not an offset).
const OFFSETS: [&str; 7] = [
    "protocol_end",
    "username_end",
    "host_start",
    "host_end",
    "pathname_start",
    "search_start",
    "hash_start",
];

/// The code lines of `text` with their line numbers: comment lines (`//`, `///`, `//!`) are
/// left out, so the module docs can name the rule.
fn code_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line))
        .filter(|(_, line)| !line.trim_start().starts_with("//"))
}

#[test]
fn no_saturating_or_wrapping_arithmetic() {
    let mut found = Vec::new();
    for (name, text) in FILES {
        for (n, line) in code_lines(text) {
            if line.contains("saturating_") || line.contains("wrapping_") {
                found.push(format!("{name}:{n}: {}", line.trim()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "rule P-1: an offset changes through url::shift, never a saturating or wrapping \
         operation:\n{}",
        found.join("\n")
    );
}

#[test]
fn no_raw_offset_arithmetic() {
    let mut found = Vec::new();
    for (name, text) in FILES {
        for (n, line) in code_lines(text) {
            for offset in OFFSETS {
                for op in ["+", "-"] {
                    if line.contains(&format!("{offset} {op}"))
                        || line.contains(&format!("{offset}{op}"))
                    {
                        found.push(format!("{name}:{n}: {}", line.trim()));
                    }
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "rule P-1: no `+`, `-`, `+=` or `-=` on an offset (url::shift changes it; a read of \
         offset + k widens first):\n{}",
        found.join("\n")
    );
}

/// The guard finds what it is meant to find (a guard that matches nothing guards nothing).
#[test]
fn the_guards_match_their_forms() {
    let bad = "    c.host_end += diff;\n    let x = host_start + 1;\n    a.wrapping_add(b);\n";
    let raw = code_lines(bad)
        .filter(|(_, line)| OFFSETS.iter().any(|o| line.contains(&format!("{o} +"))))
        .count();
    assert_eq!(raw, 2);
    let wrap = code_lines(bad)
        .filter(|(_, line)| line.contains("wrapping_"))
        .count();
    assert_eq!(wrap, 1);
    // A comment line is not code.
    assert_eq!(code_lines("  // host_end += 1\n").count(), 0);
}

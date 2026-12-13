//! The text guards of R38 rule P-1 on the files that edit the offsets of a URL, and the marks
//! of rule P-2 in the host parser.
//!
//! ```text
//!  src/url.rs, src/host.rs (code lines; `//` comment lines are skipped)
//!       ├──► no `saturating_` and no `wrapping_` operation: a shift that leaves
//!       │    0 ..= max_offset sets Flow::too_long instead (url::shift)
//!       └──► no `+` or `-` (and no `+=` or `-=`) right after an offset name: an offset
//!            changes only through url::shift / url::moved, and a read of `offset + k`
//!            is written on a widened value (`u64::from(offset) + k`, `ix_add`), which
//!            puts a `)` between the name and the operator
//!
//!  src/host.rs ──► each ada line that writes `is_valid` (R38 rule P-2) is named: the 26
//!                  `return is_valid = false` lines at their `Err`, the 5 other lines in a
//!                  comment
//! ```
//!
//! `parser.rs` (U1c) and `setters.rs` (U3) join the list as they land.

/// The files under the guard, with their names for the messages.
const FILES: [(&str, &str); 2] = [
    ("src/url.rs", include_str!("../src/url.rs")),
    ("src/host.rs", include_str!("../src/host.rs")),
];

/// The `return is_valid = false` lines of ada's `url_aggregator.cpp` in the host parser
/// (`parse_host`, `parse_ipv4`, `parse_ipv6`, `parse_opaque_host`), without the one in the
/// AVX-512 block (`:1222`, not ported).
const P2_ERR_LINES: [u32; 26] = [
    553, 559, 663, 670, 1137, 1143, 1173, 1181, 1187, 1193, 1215, 1240, 1248, 1252, 1264, 1268,
    1278, 1282, 1288, 1296, 1309, 1315, 1321, 1324, 1344, 1367,
];

/// The other lines of the host parser that write `is_valid`: `is_valid = true` on 4 fast
/// paths, and `is_valid = to_ascii(...)`.
const P2_SET_LINES: [u32; 5] = [594, 617, 629, 649, 660];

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

#[test]
fn p2_marks_in_the_host_parser() {
    let host = include_str!("../src/host.rs");
    let mut missing = Vec::new();
    for n in P2_ERR_LINES {
        let mark = format!("return Err(ParseError::Invalid); // ada :{n}");
        if host.matches(&mark).count() != 1 {
            missing.push(mark);
        }
    }
    for n in P2_SET_LINES {
        let mark = format!("(:{n})");
        if !host.contains(&mark) {
            missing.push(mark);
        }
    }
    assert!(
        missing.is_empty(),
        "rule P-2: each ada line that writes is_valid is named once in src/host.rs:\n{}",
        missing.join("\n")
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

//! The text guards of R38 rule P-1 on the files that edit the offsets of a URL, the marks of
//! rule P-2 in the host parser, the parser and the setters, and the limit marks of rule P-3 in
//! the setters and the fast paths.
//!
//! ```text
//!  src/url.rs, src/host.rs, src/parser.rs, src/setters.rs (code lines; `//` comment lines
//!  are skipped)
//!       ├──► no `saturating_` and no `wrapping_` operation: a shift that leaves
//!       │    0 ..= max_offset sets Flow::too_long instead (url::shift)
//!       └──► no `+` or `-` (and no `+=` or `-=`) right after an offset name: an offset
//!            changes only through url::shift / url::moved, and a read of `offset + k`
//!            is written on a widened value (`u64::from(offset) + k`, `ix_add`), which
//!            puts a `)` between the name and the operator
//!
//!  src/fast.rs (the fast paths, U5a) ──► no `saturating_` and no `wrapping_` operation;
//!       its offsets are written only by hit_components (each of the 7 through offset_of)
//!       and one `components.search_start = offset_of(..)` (rule P-3: a position past the
//!       bound breaks the flow). Its `usize` positions in the input carry ada's names
//!       (host_end, ...), so the `+` / `-` guard above does not fit it.
//!
//!  src/host.rs ──► each ada line that writes `is_valid` (R38 rule P-2) is named: the 26
//!                  `return is_valid = false` lines at their `Err`, the 5 other lines in a
//!                  comment
//!
//!  src/parser.rs ─► the same for parse_url_impl (parser.cpp): the 6 `is_valid = false` lines
//!                   that the port keeps at their `Err`, the 4 `return url` lines after a
//!                   failed call at the call's `?`, and the base check in a comment
//!
//!  src/setters.rs ─► the 4 ada lines of the setters that write `is_valid` (R38 rule P-2),
//!                    each in a comment; the 9 limit checks of the setters (rule P-3), each
//!                    named once
//! ```

/// The files under the guard, with their names for the messages.
const FILES: [(&str, &str); 4] = [
    ("src/url.rs", include_str!("../src/url.rs")),
    ("src/host.rs", include_str!("../src/host.rs")),
    ("src/parser.rs", include_str!("../src/parser.rs")),
    ("src/setters.rs", include_str!("../src/setters.rs")),
];

/// The fast paths (phase U5a), under the guards of their own (module docs).
const FAST: (&str, &str) = ("src/fast.rs", include_str!("../src/fast.rs"));

/// The lines of ada's setters (`url_aggregator.cpp`) that write `is_valid`: the reset after a
/// failed `parse_port` in `set_port` (`:361`), and in `set_host_or_hostname` the copy
/// `was_valid` (`:701`), its restore (`:729`) and the reset after the port (`:801`).
const P2_SETTER_LINES: [u32; 4] = [361, 701, 729, 801];

/// The limit checks of ada's setters (`buffer.size() > ada::get_max_input_length()`): in
/// `set_protocol`, `set_username`, `set_password`, `set_port`, `set_pathname`, `set_search`,
/// `set_hash`, `set_href` and the `check_url_size` of `set_host_or_hostname`. The 10th,
/// `:220`, is `needs_rollback_snapshot` in `url.rs`.
const P3_SETTER_LINES: [u32; 9] = [250, 282, 313, 365, 398, 481, 520, 536, 750];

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

/// The `is_valid = false` lines of ada's `parse_url_impl` (`parser.cpp:1840-2863`) that the
/// port keeps: the limit at the exits (`:1875`), the input length (`:1890`), the limit of a
/// fast entry's hit (`:1931`, U5a), the no scheme state (`:2100`), the authority state
/// (`:2249`) and the host state (`:2513`). Not here: `:1879` and `:1941` (the `ada::url`
/// form, R38 D-2).
const P2_PARSER_ERR_LINES: [u32; 6] = [1875, 1890, 1931, 2100, 2249, 2513];

/// The `return url` lines after a call that failed (the host parser at `:2496`, `:2522`,
/// `:2749`; the port parser at `:2577`), each at the `?` of the call, and the base check
/// `url.is_valid &= base_url->is_valid` (`:1896`), which a `Url` makes always true.
const P2_PARSER_CALL_MARKS: [&str; 5] = [
    "?; // ada :2495-2497",
    "?; // ada :2521-2523",
    "?; // ada :2748-2750",
    "?; // ada :2575-2578",
    "ada :1895-1897",
];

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
    for (name, text) in FILES.into_iter().chain([FAST]) {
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
fn fast_paths_write_offsets_through_offset_of() {
    let (name, fast) = FAST;
    let mut found = Vec::new();
    for (n, line) in code_lines(fast) {
        let writes = (line.contains("components.") && line.contains(" = "))
            || line.contains("components = ");
        if writes
            && !line.contains(".components = hit_components(")
            && !line.contains(".components.search_start = offset_of(")
        {
            found.push(format!("{name}:{n}: {}", line.trim()));
        }
    }
    let body = fast
        .split("fn hit_components(")
        .nth(1)
        .and_then(|rest| rest.split("\n}\n").next())
        .unwrap_or_default();
    for offset in OFFSETS {
        let direct = format!("{offset}: offset_of(at.");
        let omitted = format!("{offset}: at.{offset}.map_or(OMITTED, |p| offset_of(p, flow))");
        if !body.contains(&direct) && !body.contains(&omitted) {
            found.push(format!(
                "{name}: hit_components does not write {offset} by offset_of"
            ));
        }
    }
    assert!(
        found.is_empty(),
        "rule P-3: the fast paths write an offset only through offset_of:\n{}",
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

#[test]
fn p2_marks_in_the_parser() {
    let parser = include_str!("../src/parser.rs");
    let mut missing = Vec::new();
    for n in P2_PARSER_ERR_LINES {
        let mark = format!("return Err(ParseError::Invalid); // ada :{n}");
        if parser.matches(&mark).count() != 1 {
            missing.push(mark);
        }
    }
    for mark in P2_PARSER_CALL_MARKS {
        if parser.matches(mark).count() != 1 {
            missing.push(mark.to_string());
        }
    }
    assert!(
        missing.is_empty(),
        "rule P-2: each ada line of parse_url_impl that writes or reads is_valid is named once \
         in src/parser.rs:\n{}",
        missing.join("\n")
    );
}

#[test]
fn p2_and_p3_marks_in_the_setters() {
    let setters = include_str!("../src/setters.rs");
    let mut missing = Vec::new();
    for n in P2_SETTER_LINES {
        let mark = format!("(:{n})");
        if !setters.contains(&mark) {
            missing.push(mark);
        }
    }
    for n in P3_SETTER_LINES {
        let mark = format!("P-3: ada :{n}");
        if setters.matches(&mark).count() != 1 {
            missing.push(mark);
        }
    }
    assert!(
        missing.is_empty(),
        "rules P-2 and P-3: each ada line of the setters that writes is_valid is named, and \
         each limit check once, in src/setters.rs:\n{}",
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

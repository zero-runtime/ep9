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
//!       its offsets are written only by hit_components (the 7 from one offsets_of call:
//!       one check of the largest position, DL URL-SPEED-P3) and one
//!       `components.search_start = offset_of(..)` (rule P-3: a position past the bound
//!       breaks the flow). Its `usize` positions in the input carry ada's names (host_end,
//!       ...), so the `+` / `-` guard above does not fit it.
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
//!
//!  src/**/*.rs (phase U5b, R38 D-5 and rule U-1) ──► `unsafe` only in the 4 body files of
//!       src/simd/, only as `Body::X => unsafe { x86::body(a, b) },` (`neon::` for Neon; the
//!       arguments plain names) under a `// SAFETY:` comment that names the run-time test of
//!       X's feature, at most 26 such calls (R38 section 4.4); no `unsafe fn` / `impl` /
//!       `trait` / `extern`, no `static mut`, no raw pointer in src/simd/; `#[target_feature]`
//!       only in src/simd/; src/lib.rs is `#![deny(unsafe_code)]` with one
//!       `allow(unsafe_code)`, on `pub mod simd;`; each wasm `mod` and each call of a simd128 body
//!       (`Body::Simd128 => wasm::..`) only under the simd128 cfg; `Picked` (its field private)
//!       and the 4 pick slots only in the private module `key` of src/simd/mod.rs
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

/// The `UrlComponents` lines of `hit_components` (DL URL-SPEED-P3): the 6 values of its one
/// `offsets_of` call, the port, and `OMITTED` for a query or fragment that is not there.
const HIT_FIELDS: [&str; 8] = [
    "        protocol_end: protocol,",
    "        username_end: host,",
    "        host_start: host,",
    "        host_end,",
    "        port: at.port,",
    "        pathname_start: pathname,",
    "        search_start: given(at.search_start, search),",
    "        hash_start: given(at.hash_start, hash),",
];

/// The findings of [`fast_paths_write_offsets_through_offset_of`] on the text of `fast.rs`.
fn fast_offset_findings(name: &str, fast: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (n, line) in code_lines(fast) {
        let writes = (line.contains("components.") && line.contains(" = "))
            || line.contains("components = ");
        let checked = [
            ".components = hit_components(",
            ".components.search_start = offset_of(",
            ".components.search_start = OMITTED;",
            ".components.hash_start = offset_of(",
            ".components.hash_start = OMITTED;",
        ];
        if writes && !checked.iter().any(|form| line.contains(form)) {
            found.push(format!("{name}:{n}: {}", line.trim()));
        }
    }
    let body = fast
        .split("fn hit_components(")
        .nth(1)
        .and_then(|rest| rest.split("\n}\n").next())
        .unwrap_or_default();
    let one_check = body.contains(
        "let [protocol, host, host_end, pathname, search, hash] = offsets_of(positions, flow);",
    );
    if !one_check || body.matches("offsets_of(").count() != 1 || body.contains("offset_of(") {
        found.push(format!(
            "{name}: hit_components does not take its offsets from one offsets_of call"
        ));
    }
    if body.contains(" as ") {
        found.push(format!("{name}: a cast in hit_components"));
    }
    for field in HIT_FIELDS {
        if !body.lines().any(|l| l == field) {
            found.push(format!(
                "{name}: hit_components does not write `{}`",
                field.trim()
            ));
        }
    }
    found
}

/// Rule P-3 in the fast paths: every offset of a hit comes from the one `offsets_of` check of
/// `hit_components` (DL URL-SPEED-P3; before, one `offset_of` per offset), the relative path's
/// query start and fragment start from `offset_of` (or `OMITTED`); no other line writes an offset.
#[test]
fn fast_paths_write_offsets_through_offset_of() {
    let (name, fast) = FAST;
    let found = fast_offset_findings(name, fast);
    assert!(
        found.is_empty(),
        "rule P-3: the fast paths write an offset only through offsets_of or offset_of:\n{}",
        found.join("\n")
    );
    // The guard finds what it is meant to find.
    let raw = fast.replace(
        "        host_end,\n",
        "        host_end: at.host_end as u32,\n",
    );
    assert_eq!(fast_offset_findings(name, &raw).len(), 2);
    let direct = format!("{fast}\nfn f(u: &mut Url) {{ u.components.host_end = 3; }}\n");
    assert_eq!(fast_offset_findings(name, &direct).len(), 1);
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

/// The 4 files of src/simd/ that hold SIMD bodies (rule U-1: the only `unsafe` blocks).
const SIMD_BODY_FILES: [&str; 4] = [
    "src/simd/tabs.rs",
    "src/simd/delim.rs",
    "src/simd/scan.rs",
    "src/simd/pct.rs",
];

/// The `unsafe` call sites that R38 section 4.4 allows at most (tabs 3, delim 6, scan 15, pct 2).
const MAX_UNSAFE_CALLS: usize = 26;

/// The cfg of every simd128 item (R38 section 5.2: an intrinsic compiles also with the feature
/// off, so the "off" build must not declare a simd128 body).
const SIMD128_CFG: &str = r#"#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]"#;

/// Every `.rs` file under `src/`, as (path from the crate root, text), sorted.
fn src_files() -> Vec<(String, String)> {
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, String)>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk(&path, root, out);
            } else if path.extension().is_some_and(|x| x == "rs") {
                let name = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((name, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
    walk(&root.join("src"), root, &mut out);
    out
}

/// Whether `line` holds the word `unsafe` (not part of a longer name such as `unsafe_code`).
fn has_unsafe_word(line: &str) -> bool {
    line.match_indices("unsafe").any(|(i, _)| {
        let before = line[..i].chars().next_back();
        let after = line[i + "unsafe".len()..].chars().next();
        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        !word(before) && !word(after)
    })
}

/// The run-time test that the `// SAFETY:` comment of a `Body::X` arm must name, and the
/// module of the file that holds the arm's bodies.
fn arm_of(arm: &str) -> Option<(&'static str, &'static str)> {
    [
        (
            "Body::Sse2 =>",
            r#"is_x86_feature_detected!("sse2")"#,
            "x86",
        ),
        (
            "Body::Ssse3 =>",
            r#"is_x86_feature_detected!("ssse3")"#,
            "x86",
        ),
        (
            "Body::Neon =>",
            r#"is_aarch64_feature_detected!("neon")"#,
            "neon",
        ),
    ]
    .into_iter()
    .find(|(a, _, _)| arm.trim_start().starts_with(a))
    .map(|(_, t, m)| (t, m))
}

/// Whether the `unsafe` block of arm `line` is one call `<module>::<body>(<names>)`: the body
/// of the file's `module`, its arguments plain names (letters, digits, `_`, `,`, spaces).
/// So no second unsafe operation rides in the block: not a call of another function
/// (`core::mem::zeroed()`, `str::from_utf8_unchecked(..)`), not a pointer read
/// (`(&raw const X).read()`); a name that is a `static mut` is not allowed in the crate.
fn is_the_one_call(line: &str, module: &str) -> bool {
    let name = |s: &str, more: &[char]| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || more.contains(&c))
    };
    line.trim_end()
        .split_once("=> unsafe { ")
        .and_then(|(_, call)| call.strip_suffix(") },"))
        .and_then(|call| call.split_once('('))
        .is_some_and(|(path, args)| {
            path.strip_prefix(module)
                .and_then(|p| p.strip_prefix("::"))
                .is_some_and(|body| !body.is_empty() && name(body, &[]))
                && name(args, &[',', ' '])
        })
}

/// The rule U-1 findings of one file (the checks of [`unsafe_only_in_the_one_form`]), and the
/// number of its `unsafe` calls.
fn unsafe_findings(name: &str, text: &str) -> (Vec<String>, usize) {
    let mut found = Vec::new();
    let mut calls = 0;
    let lines: Vec<&str> = text.lines().collect();
    let body_file = SIMD_BODY_FILES.contains(&name);
    for (k, line) in lines.iter().enumerate() {
        let n = k + 1;
        if line.trim_start().starts_with("//") {
            continue;
        }
        for bad in [
            "*const ",
            "*mut ",
            "as_ptr",
            "from_raw",
            "transmute",
            "get_unchecked",
        ] {
            if name.starts_with("src/simd/") && line.contains(bad) {
                found.push(format!(
                    "{name}:{n}: a raw pointer form `{bad}`: {}",
                    line.trim()
                ));
            }
        }
        if line.contains("#[target_feature") && !name.starts_with("src/simd/") {
            found.push(format!("{name}:{n}: #[target_feature] outside src/simd/"));
        }
        if line
            .split_whitespace()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|w| w == ["static", "mut"])
        {
            found.push(format!(
                "{name}:{n}: a static mut (a read of one by its name is an unsafe operation)"
            ));
        }
        if !has_unsafe_word(line) {
            continue;
        }
        if !body_file {
            found.push(format!(
                "{name}:{n}: unsafe outside the 4 body files of src/simd/"
            ));
            continue;
        }
        let Some((test, module)) = arm_of(line) else {
            found.push(format!(
                "{name}:{n}: unsafe not in a `Body::X => unsafe {{` arm"
            ));
            continue;
        };
        if !is_the_one_call(line, module) {
            found.push(format!(
                "{name}:{n}: not the form `Body::X => unsafe {{ {module}::body(names) }},`"
            ));
        }
        // The comment above the arm, past its #[cfg] line, names the test.
        let mut j = k;
        while j > 0 && lines[j - 1].trim_start().starts_with("#[cfg") {
            j -= 1;
        }
        let mut comment = Vec::new();
        while j > 0 && lines[j - 1].trim_start().starts_with("//") {
            j -= 1;
            comment.push(lines[j].trim_start());
        }
        comment.reverse();
        let comment = comment.join(" ");
        if !comment.starts_with("// SAFETY:") || !comment.contains(test) {
            found.push(format!(
                "{name}:{n}: the SAFETY comment does not name {test}"
            ));
        }
        calls += 1;
    }
    for (k, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        let words: Vec<&str> = t.split_whitespace().collect();
        if t.starts_with("//") {
            continue;
        }
        if words
            .windows(2)
            .any(|w| w[0] == "unsafe" && ["fn", "impl", "trait", "extern"].contains(&w[1]))
        {
            found.push(format!(
                "{name}:{}: an unsafe fn / impl / trait / extern",
                k + 1
            ));
        }
        let simd128 = t.starts_with("mod wasm") || t.starts_with("Body::Simd128 => wasm::");
        if simd128 && lines.get(k.wrapping_sub(1)).map(|l| l.trim()) != Some(SIMD128_CFG) {
            found.push(format!(
                "{name}:{}: a simd128 item without {SIMD128_CFG}",
                k + 1
            ));
        }
    }
    (found, calls)
}

#[test]
fn unsafe_only_in_the_one_form() {
    let mut found = Vec::new();
    let mut calls = 0;
    let files = src_files();
    assert!(
        files.iter().any(|(n, _)| n == "src/simd/mod.rs"),
        "src/simd/ is missing"
    );
    for (name, text) in &files {
        let (f, c) = unsafe_findings(name, text);
        found.extend(f);
        calls += c;
    }
    if calls > MAX_UNSAFE_CALLS {
        found.push(format!(
            "{calls} unsafe calls, R38 section 4.4 allows {MAX_UNSAFE_CALLS}"
        ));
    }
    assert!(
        calls > 0,
        "no unsafe call found: the guard reads the wrong files"
    );
    assert!(
        found.is_empty(),
        "rule U-1 (R38 D-5, section 4.4): unsafe only for the call of a #[target_feature] body \
         after the run-time test of its feature:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_crate_denies_unsafe_code_but_in_simd() {
    let lib = include_str!("../src/lib.rs");
    let code: Vec<&str> = code_lines(lib).map(|(_, l)| l).collect();
    assert!(
        code.contains(&"#![deny(unsafe_code)]"),
        "src/lib.rs: #![deny(unsafe_code)]"
    );
    let mentions: Vec<usize> = code
        .iter()
        .enumerate()
        .filter(|(_, l)| l.contains("unsafe_code"))
        .map(|(i, _)| i)
        .collect();
    // The deny line, and one `unsafe_code,` in the allow of `pub mod simd;`.
    assert_eq!(
        mentions.len(),
        2,
        "src/lib.rs: unsafe_code named twice only"
    );
    let at = mentions[1];
    assert_eq!(code[at].trim(), "unsafe_code,");
    assert_eq!(code[at - 1].trim(), "#[allow(");
    let end = (at..code.len()).find(|&i| code[i].trim() == ")]").unwrap();
    assert_eq!(code.get(end + 1).map(|l| l.trim()), Some("pub mod simd;"));
}

/// The items of the private module `key` of src/simd/mod.rs (review r1 of U5b): `Picked` with
/// its field private and the 4 pick slots.
const KEY_ITEMS: [&str; 5] = [
    "    pub(crate) struct Picked(Body);",
    "    static TABS: AtomicU8 = AtomicU8::new(0);",
    "    static DELIM: AtomicU8 = AtomicU8::new(0);",
    "    static SCAN: AtomicU8 = AtomicU8::new(0);",
    "    static PCT: AtomicU8 = AtomicU8::new(0);",
];

/// The key findings of src/simd/mod.rs: each of [`KEY_ITEMS`] once, inside `mod key {` (not
/// `pub`, at the left edge, up to its first `}` line at the left edge), and no other `Picked(`
/// or pick slot in the file.
fn key_findings(text: &str) -> Vec<String> {
    let code: Vec<&str> = code_lines(text).map(|(_, l)| l).collect();
    let Some(start) = code.iter().position(|l| *l == "mod key {") else {
        return vec!["src/simd/mod.rs: no private `mod key {`".to_string()];
    };
    let end = code[start..]
        .iter()
        .position(|l| *l == "}")
        .map_or(code.len(), |k| start + k);
    let mut found = Vec::new();
    for item in KEY_ITEMS {
        let inside = code[start..end].iter().filter(|l| **l == item).count();
        let all = code.iter().filter(|l| l.trim() == item.trim()).count();
        if inside != 1 || all != 1 {
            found.push(format!(
                "src/simd/mod.rs: `{}` not once in mod key",
                item.trim()
            ));
        }
    }
    for (k, line) in code.iter().enumerate() {
        let outside = k < start || k >= end;
        let slot = ["TABS", "DELIM", "SCAN", "PCT"]
            .iter()
            .any(|s| line.contains(&format!("static {s}")));
        if outside && (line.contains("Picked(") || slot) {
            found.push(format!(
                "src/simd/mod.rs: a Picked or a pick slot outside mod key: {}",
                line.trim()
            ));
        }
    }
    found
}

/// Rule U-1: only `key` makes a `Picked` (the compiler holds it while the field is private to
/// `key`), so each SAFETY line's "a Picked of X exists only after the test of X" holds.
#[test]
fn only_simd_key_makes_a_picked() {
    let files = src_files();
    let (_, text) = files
        .iter()
        .find(|(n, _)| n == "src/simd/mod.rs")
        .expect("src/simd/mod.rs");
    let found = key_findings(text);
    assert!(found.is_empty(), "{}", found.join("\n"));
    // The guard finds what it is meant to find.
    let open = text.replace("struct Picked(Body);", "struct Picked(pub(super) Body);");
    assert_eq!(key_findings(&open).len(), 1);
    let public = text.replace("\nmod key {\n", "\npub(crate) mod key {\n");
    assert_eq!(key_findings(&public).len(), 1);
    let out = format!("{text}\nfn f() -> Picked {{ Picked(Body::Ssse3) }}\n");
    assert_eq!(key_findings(&out).len(), 1);
    let slot = format!("{text}\nstatic SCAN: AtomicU8 = AtomicU8::new(0);\n");
    assert_eq!(key_findings(&slot).len(), 2);
}

/// The U-1 guard finds what it is meant to find.
#[test]
fn the_unsafe_guard_matches_its_forms() {
    let good = "        // SAFETY: a Picked of Neon exists only after\n        // \
                is_aarch64_feature_detected!(\"neon\") gave true.\n        \
                #[cfg(all(target_arch = \"aarch64\", target_endian = \"little\"))]\n        \
                Body::Neon => unsafe { neon::find(f, view, location) },\n";
    assert_eq!(unsafe_findings("src/simd/delim.rs", good), (vec![], 1));
    // Outside the body files; the wrong test named; another form; no comment.
    assert_eq!(unsafe_findings("src/fast.rs", good).0.len(), 1);
    let wrong = good.replace(
        "aarch64_feature_detected!(\"neon\")",
        "x86_feature_detected!(\"sse2\")",
    );
    assert_eq!(unsafe_findings("src/simd/delim.rs", &wrong).0.len(), 1);
    let block = good.replace(
        "unsafe { neon::find(f, view, location) },",
        "unsafe { let x = 1; x },",
    );
    assert_eq!(unsafe_findings("src/simd/delim.rs", &block).0.len(), 1);
    let bare = "    Body::Neon => unsafe { neon::find(f) },\n";
    assert_eq!(unsafe_findings("src/simd/delim.rs", bare).0.len(), 1);
    // A second unsafe operation in the one block, or a call that is not a body of the file's
    // module (review r1 of U5b): each is not the form.
    for call in [
        "neon::find(f, core::mem::zeroed(), location)",
        "neon::find(f, view, core::hint::unreachable_unchecked())",
        "neon::find(f, core::str::from_utf8_unchecked(view), location)",
        "neon::find(f, view, (&raw const LOC).read())",
        "neon::find(f, view, std::ptr::null::<u8>().read() as usize)",
        "neon::find(f, view, location); core::hint::unreachable_unchecked()",
        "core::hint::unreachable_unchecked()",
        "x86::find_sse2(f, view, location)",
        "neon::find (f, view, location)",
        "neon::(f, view, location)",
    ] {
        let line = good.replace("neon::find(f, view, location)", call);
        let (found, calls) = unsafe_findings("src/simd/delim.rs", &line);
        assert_eq!(calls, 1, "{call}");
        assert_eq!(found.len(), 1, "{call}: {found:?}");
        assert!(
            found[0].contains(": not the form `Body::X"),
            "{call}: {found:?}"
        );
    }
    let x86 = good
        .replace("Body::Neon", "Body::Sse2")
        .replace(
            "aarch64_feature_detected!(\"neon\")",
            "x86_feature_detected!(\"sse2\")",
        )
        .replace("neon::find(", "x86::find_sse2(");
    assert_eq!(unsafe_findings("src/simd/delim.rs", &x86), (vec![], 1));
    assert_eq!(
        unsafe_findings("src/lib.rs", "pub static mut X: u8 = 0;\n")
            .0
            .len(),
        1
    );
    assert_eq!(
        unsafe_findings("src/simd/scan.rs", "    static  mut X: u8 = 0;\n")
            .0
            .len(),
        1
    );
    assert_eq!(
        unsafe_findings("src/simd/pct.rs", "unsafe fn f() {}\n")
            .0
            .len(),
        2
    );
    assert_eq!(
        unsafe_findings("src/simd/pct.rs", "    let p = b.as_ptr();\n")
            .0
            .len(),
        1
    );
    assert_eq!(
        unsafe_findings("src/simd/pct.rs", "mod wasm {\n").0.len(),
        1
    );
    let wasm = format!("{SIMD128_CFG}\nmod wasm {{\n");
    assert_eq!(unsafe_findings("src/simd/pct.rs", &wasm).0.len(), 0);
    let call = "    Body::Simd128 => wasm::f(p),\n";
    assert_eq!(unsafe_findings("src/simd/pct.rs", call).0.len(), 1);
    let ptr = "    let p = b.as_ptr();\n";
    assert_eq!(unsafe_findings("src/transcode.rs", ptr).0.len(), 0);
    assert!(!has_unsafe_word("#![deny(unsafe_code)]"));
    assert!(has_unsafe_word("x => unsafe { f() },"));
}

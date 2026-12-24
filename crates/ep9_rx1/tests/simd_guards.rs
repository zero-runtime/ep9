//! Text guards for Rule U-1 in `ep9_rx1` (mirroring `crates/ep9_url/tests/guards.rs`).
//!
//! ```text
//!  src/**/*.rs (rule U-1) ──► `unsafe` only in `src/simd/scan.rs`, only as
//!       `Body::X => unsafe { x86::body(a, b) },` (`neon::` for Neon; arguments plain names)
//!       under a `// SAFETY:` comment naming the runtime CPU feature test of X, where
//!       `mod <module>` defines `body` with the exact single `#[target_feature(enable = "<feat>")]`
//!       guaranteed by arm X, at most MAX_UNSAFE_CALLS such calls; no `unsafe fn` / `impl` /
//!       `trait` / `extern`, no `static mut`, no raw pointer form in `src/simd/`;
//!       `#[target_feature]` only in `src/simd/`; `src/lib.rs` is `#![deny(unsafe_code)]` with
//!       one `allow(unsafe_code)` on `mod simd;`; each `mod wasm` and `Body::Simd128 => wasm::..`
//!       only under the simd128 cfg; `Picked` (field private) and `static RX1` only in private
//!       `mod key` of `src/simd/mod.rs`.
//! ```

use std::collections::BTreeMap;

/// The files of `src/simd/` allowed to hold `unsafe` dispatcher calls (rule U-1).
const SIMD_BODY_FILES: [&str; 1] = ["src/simd/scan.rs"];

/// Maximum `unsafe` call sites allowed in `src/simd/scan.rs`:
/// 6 char/and/or scanners × 4 (Sse2, Ssse3, Avx2, Neon) + 4 table/gt scanners × 3 (Ssse3, Avx2, Neon)
/// + 2 pair scanners (the atom path) × 4 + 4 set scanners (the fused loops) × 3 = 56.
const MAX_UNSAFE_CALLS: usize = 56;

/// Exact cfg required above every `mod wasm` and `Body::Simd128 => wasm::..` item.
const SIMD128_CFG: &str = r#"#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]"#;

/// Non-comment lines of `text` with 1-based line numbers.
fn code_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line))
        .filter(|(_, line)| !line.trim_start().starts_with("//"))
}

/// Every `.rs` file under `src/`, as `(path from crate root, text)`, sorted.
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

/// Whether `line` contains the standalone word `unsafe` (not `unsafe_code`, etc.).
fn has_unsafe_word(line: &str) -> bool {
    line.match_indices("unsafe").any(|(i, _)| {
        let before = line[..i].chars().next_back();
        let after = line[i + "unsafe".len()..].chars().next();
        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        !word(before) && !word(after)
    })
}

/// The runtime feature test that `// SAFETY:` must name for a `Body::X` arm, its module name,
/// and the exact `#[target_feature(enable = "...")]` feature guaranteed by that arm.
fn arm_of(arm: &str) -> Option<(&'static str, &'static str, &'static str)> {
    [
        (
            "Body::Sse2 =>",
            r#"is_x86_feature_detected!("sse2")"#,
            "x86",
            "sse2",
        ),
        (
            "Body::Ssse3 =>",
            r#"is_x86_feature_detected!("ssse3")"#,
            "x86",
            "ssse3",
        ),
        (
            "Body::Avx2 =>",
            r#"is_x86_feature_detected!("avx2")"#,
            "x86",
            "avx2",
        ),
        (
            "Body::Neon =>",
            r#"is_aarch64_feature_detected!("neon")"#,
            "neon",
            "neon",
        ),
    ]
    .into_iter()
    .find(|(a, _, _, _)| arm.trim_start().starts_with(a))
    .map(|(_, t, m, f)| (t, m, f))
}

/// If `line` is one call `=> unsafe { <module>::<body>(<plain_names>) },`, returns `Some(body)`.
fn the_one_call<'a>(line: &'a str, module: &str) -> Option<&'a str> {
    let name = |s: &str, more: &[char]| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || more.contains(&c))
    };
    let (_, call) = line.trim_end().split_once("=> unsafe { ")?;
    let call = call.strip_suffix(") },")?;
    let (path, args) = call.split_once('(')?;
    let body = path.strip_prefix(module)?.strip_prefix("::")?;
    (!body.is_empty() && name(body, &[]) && name(args, &[',', ' '])).then_some(body)
}

/// Parses `#[target_feature(enable = "<feat>")]` attributes on functions defined inside
/// top-level `mod x86 { ... }` and `mod neon { ... }` blocks, mapping `(module, fn_name)` to
/// the list of `#[target_feature(...)]` attribute bodies on that function (empty if none,
/// >1 if multiple target_feature attributes are stacked).
fn callee_target_features(lines: &[&str]) -> BTreeMap<(String, String), Vec<String>> {
    let mut map: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    let mut current_mod: Option<&str> = None;
    for (k, &line) in lines.iter().enumerate() {
        if let Some(m) = line
            .strip_prefix("mod ")
            .and_then(|rest| rest.strip_suffix(" {"))
            && matches!(m, "x86" | "neon")
        {
            current_mod = Some(m);
            continue;
        }
        if line == "}" {
            current_mod = None;
            continue;
        }
        let Some(m) = current_mod else {
            continue;
        };
        let t = line.trim_start();
        let after_fn = t
            .strip_prefix("pub(super) fn ")
            .or_else(|| t.strip_prefix("pub(crate) fn "))
            .or_else(|| t.strip_prefix("pub fn "))
            .or_else(|| t.strip_prefix("fn "));
        let Some(rest) = after_fn else {
            continue;
        };
        let fn_name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if fn_name.is_empty() {
            continue;
        }
        // Walk upward over contiguous attribute / comment / blank lines attached to this `fn`.
        let mut features = Vec::new();
        let mut j = k;
        while j > 0 {
            let prev = lines[j - 1].trim();
            if prev.is_empty() || prev.starts_with("//") {
                j -= 1;
                continue;
            }
            if prev.starts_with("#[") {
                if let Some(inner) = prev
                    .strip_prefix("#[target_feature(")
                    .and_then(|s| s.strip_suffix(")]"))
                {
                    features.push(inner.trim().to_string());
                }
                j -= 1;
                continue;
            }
            break;
        }
        map.entry((m.to_string(), fn_name))
            .and_modify(|existing| existing.push("<duplicate>".to_string()))
            .or_insert(features);
    }
    map
}

/// Rule U-1 findings for one source file, plus its count of `unsafe` calls.
fn unsafe_findings(name: &str, text: &str) -> (Vec<String>, usize) {
    let mut found = Vec::new();
    let mut calls = 0;
    let lines: Vec<&str> = text.lines().collect();
    let body_file = SIMD_BODY_FILES.contains(&name);
    let callee_feats = if body_file {
        callee_target_features(&lines)
    } else {
        BTreeMap::new()
    };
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
        if line.contains("target_feature(") {
            if !name.starts_with("src/simd/") {
                found.push(format!("{name}:{n}: target_feature outside src/simd/"));
            } else {
                let t = line.trim();
                let single_enable = t
                    .strip_prefix("#[target_feature(enable = \"")
                    .and_then(|s| s.strip_suffix("\")]"))
                    .is_some_and(|f| {
                        !f.is_empty() && f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    });
                if !single_enable {
                    found.push(format!(
                        "{name}:{n}: target_feature must be single-line #[target_feature(enable = \"<feat>\")]: {t}"
                    ));
                }
            }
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
                "{name}:{n}: unsafe outside the body files of src/simd/"
            ));
            continue;
        }
        let Some((test, module, feature)) = arm_of(line) else {
            found.push(format!(
                "{name}:{n}: unsafe not in a `Body::X => unsafe {{` arm"
            ));
            continue;
        };
        if let Some(callee) = the_one_call(line, module) {
            let want = format!(r#"enable = "{feature}""#);
            match callee_feats.get(&(module.to_string(), callee.to_string())) {
                Some(feats) if feats.len() == 1 && feats[0] == want => {}
                Some(feats) => found.push(format!(
                    "{name}:{n}: callee `{module}::{callee}` has #[target_feature({feats:?})], \
                     expected exactly #[target_feature({want})]"
                )),
                None => found.push(format!(
                    "{name}:{n}: callee `{module}::{callee}` not found in `mod {module}`"
                )),
            }
        } else {
            found.push(format!(
                "{name}:{n}: not the form `Body::X => unsafe {{ {module}::body(names) }},`"
            ));
        }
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
        if t.starts_with("//") {
            continue;
        }
        let words: Vec<&str> = t.split_whitespace().collect();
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
            "{calls} unsafe calls, rule U-1 allows at most {MAX_UNSAFE_CALLS}"
        ));
    }
    assert!(
        calls > 0,
        "no unsafe call found: the guard reads the wrong files"
    );
    assert!(
        found.is_empty(),
        "rule U-1: unsafe only for the call of a #[target_feature] body after the run-time test \
         of its feature:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_crate_denies_unsafe_code_but_in_simd() {
    let lib = include_str!("../src/lib.rs");
    let code: Vec<&str> = code_lines(lib).map(|(_, l)| l).collect();
    assert!(
        code.contains(&"#![deny(unsafe_code)]"),
        "src/lib.rs: missing #![deny(unsafe_code)]"
    );
    let mentions: Vec<usize> = code
        .iter()
        .enumerate()
        .filter(|(_, l)| l.contains("unsafe_code"))
        .map(|(i, _)| i)
        .collect();
    // The deny line, and one `unsafe_code,` in the allow of `mod simd;`.
    assert_eq!(
        mentions.len(),
        2,
        "src/lib.rs: unsafe_code must be named twice only"
    );
    let at = mentions[1];
    assert_eq!(code[at].trim(), "unsafe_code,");
    assert_eq!(code[at - 1].trim(), "#[allow(");
    let end = (at..code.len()).find(|&i| code[i].trim() == ")]").unwrap();
    assert_eq!(code.get(end + 1).map(|l| l.trim()), Some("mod simd;"));
}

/// Items that must appear once inside private `mod key {` of `src/simd/mod.rs`.
const KEY_ITEMS: [&str; 3] = [
    "    pub(super) struct Picked(Body);",
    "    static RX1: AtomicU8 = AtomicU8::new(0);",
    "            body.available().then_some(Picked(body))",
];

/// Exact detector wiring required in `src/simd/mod.rs` so each `Body::X` is authorized ONLY by
/// the runtime feature test for `X` (and `false` on other targets).
const DETECTOR_WIRING: [(&str, &str, &str, &str); 4] = [
    (
        "Body::Sse2 => test_sse2(),",
        r#"#[cfg(target_arch = "x86_64")]"#,
        "fn test_sse2() -> bool {",
        r#"std::is_x86_feature_detected!("sse2")"#,
    ),
    (
        "Body::Ssse3 => test_ssse3(),",
        r#"#[cfg(target_arch = "x86_64")]"#,
        "fn test_ssse3() -> bool {",
        r#"std::is_x86_feature_detected!("ssse3")"#,
    ),
    (
        "Body::Avx2 => test_avx2(),",
        r#"#[cfg(target_arch = "x86_64")]"#,
        "fn test_avx2() -> bool {",
        r#"std::is_x86_feature_detected!("avx2")"#,
    ),
    (
        "Body::Neon => test_neon(),",
        r#"#[cfg(all(target_arch = "aarch64", target_endian = "little"))]"#,
        "fn test_neon() -> bool {",
        r#"std::arch::is_aarch64_feature_detected!("neon")"#,
    ),
];

fn detector_findings(text: &str) -> Vec<String> {
    let code: Vec<&str> = code_lines(text).map(|(_, l)| l.trim()).collect();
    let mut found = Vec::new();
    let simd128_arm =
        r#"Body::Simd128 => cfg!(all(target_arch = "wasm32", target_feature = "simd128")),"#;
    if code.iter().filter(|&&l| l == simd128_arm).count() != 1 {
        found.push(format!("src/simd/mod.rs: missing `{simd128_arm}`"));
    }
    for (arm, cfg_attr, fn_sig, detect_call) in DETECTOR_WIRING {
        if code.iter().filter(|&&l| l == arm).count() != 1 {
            found.push(format!("src/simd/mod.rs: missing `{arm}`"));
        }
        let not_cfg = format!(
            "#[cfg(not({}))]",
            cfg_attr
                .strip_prefix("#[cfg(")
                .and_then(|s| s.strip_suffix(")]"))
                .unwrap()
        );
        let defs: Vec<usize> = code
            .iter()
            .enumerate()
            .filter(|(_, l)| **l == fn_sig)
            .map(|(i, _)| i)
            .collect();
        let has_enabled = defs.iter().any(|&i| {
            i > 0
                && code[i - 1] == cfg_attr
                && code.get(i + 1) == Some(&detect_call)
                && code.get(i + 2) == Some(&"}")
        });
        let has_disabled = defs.iter().any(|&i| {
            i > 0
                && code[i - 1] == not_cfg
                && code.get(i + 1) == Some(&"false")
                && code.get(i + 2) == Some(&"}")
        });
        if defs.len() != 2 || !has_enabled || !has_disabled {
            found.push(format!(
                "src/simd/mod.rs: `{fn_sig}` must have exact {cfg_attr} -> `{detect_call}` \
                 and {not_cfg} -> `false`"
            ));
        }
    }
    found
}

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
        if outside && (line.contains("Picked(") || line.contains("static RX1")) {
            found.push(format!(
                "src/simd/mod.rs: a Picked or RX1 slot outside mod key: {}",
                line.trim()
            ));
        }
    }
    found.extend(detector_findings(text));
    found
}

#[test]
fn only_simd_key_makes_a_picked() {
    let files = src_files();
    let (_, text) = files
        .iter()
        .find(|(n, _)| n == "src/simd/mod.rs")
        .expect("src/simd/mod.rs");
    let found = key_findings(text);
    assert!(found.is_empty(), "{}", found.join("\n"));
    // Negative self-tests: confirm the guard catches violations.
    let open = text.replace("struct Picked(Body);", "struct Picked(pub(super) Body);");
    assert_eq!(key_findings(&open).len(), 1);
    let public = text.replace("\nmod key {\n", "\npub(crate) mod key {\n");
    assert_eq!(key_findings(&public).len(), 1);
    let out = format!("{text}\nfn f() -> Picked {{ Picked(Body::Avx2) }}\n");
    assert_eq!(key_findings(&out).len(), 1);
    let slot = format!("{text}\nstatic RX1: AtomicU8 = AtomicU8::new(0);\n");
    assert_eq!(key_findings(&slot).len(), 2);
    let skip_avail = text.replace(
        "body.available().then_some(Picked(body))",
        "Some(Picked(body))",
    );
    assert_eq!(key_findings(&skip_avail).len(), 1);
    // Swapping AVX2 and SSSE3 detector mappings MUST fail!
    let swapped_arm = text.replace("Body::Avx2 => test_avx2(),", "Body::Avx2 => test_ssse3(),");
    assert_eq!(key_findings(&swapped_arm).len(), 1);
    let swapped_macro = text.replace(
        r#"std::is_x86_feature_detected!("avx2")"#,
        r#"std::is_x86_feature_detected!("ssse3")"#,
    );
    assert_eq!(key_findings(&swapped_macro).len(), 1);
    let bad_fallback = text.replacen(
        "fn test_avx2() -> bool {\n    false\n}",
        "fn test_avx2() -> bool {\n    true\n}",
        1,
    );
    assert_eq!(key_findings(&bad_fallback).len(), 1);
}

#[test]
fn the_unsafe_guard_matches_its_forms() {
    let stubs = "\nmod neon {\n    #[target_feature(enable = \"neon\")]\n    pub(super) fn char_u8() {}\n}\n\
                 mod x86 {\n    #[target_feature(enable = \"sse2\")]\n    pub(super) fn char_u8_sse2() {}\n    \
                 #[target_feature(enable = \"avx2\")]\n    pub(super) fn char_u8_avx2() {}\n    \
                 #[target_feature(enable = \"avx2\")]\n    #[target_feature(enable = \"avx512f\")]\n    \
                 pub(super) fn char_u8_extra() {}\n}\n";
    let good = format!(
        "        // SAFETY: a Picked of Neon exists only after\n        // \
         is_aarch64_feature_detected!(\"neon\") gave true.\n        \
         #[cfg(all(target_arch = \"aarch64\", target_endian = \"little\"))]\n        \
         Body::Neon => unsafe {{ neon::char_u8(hay, ch) }},\n{stubs}"
    );
    assert_eq!(unsafe_findings("src/simd/scan.rs", &good), (vec![], 1));
    assert!(
        !unsafe_findings("src/interpreter/mod.rs", &good)
            .0
            .is_empty()
    );

    let avx2 = good
        .replace("Body::Neon", "Body::Avx2")
        .replace(
            "aarch64_feature_detected!(\"neon\")",
            "x86_feature_detected!(\"avx2\")",
        )
        .replace("neon::char_u8(", "x86::char_u8_avx2(");
    assert_eq!(unsafe_findings("src/simd/scan.rs", &avx2), (vec![], 1));

    // Feature mismatch: SSE2 arm + SSE2 safety comment calling an AVX2 callee MUST fail!
    let sse2_good = good
        .replace("Body::Neon", "Body::Sse2")
        .replace(
            "aarch64_feature_detected!(\"neon\")",
            "x86_feature_detected!(\"sse2\")",
        )
        .replace("neon::char_u8(", "x86::char_u8_sse2(");
    assert_eq!(unsafe_findings("src/simd/scan.rs", &sse2_good), (vec![], 1));
    let sse2_calling_avx2 = sse2_good.replace("x86::char_u8_sse2(", "x86::char_u8_avx2(");
    let (found, calls) = unsafe_findings("src/simd/scan.rs", &sse2_calling_avx2);
    assert_eq!(calls, 1);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("expected exactly"), "{found:?}");

    // Stacked extra target_feature on callee MUST fail!
    let avx2_extra = avx2.replace("x86::char_u8_avx2(", "x86::char_u8_extra(");
    let (found, calls) = unsafe_findings("src/simd/scan.rs", &avx2_extra);
    assert_eq!(calls, 1);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("expected exactly"), "{found:?}");

    // Same mismatch check directly against the real src/simd/scan.rs text.
    let real_scan = include_str!("../src/simd/scan.rs");
    let miswired_real = real_scan.replacen(
        "Body::Sse2 => unsafe { x86::char_u8_sse2(hay, ch) },",
        "Body::Sse2 => unsafe { x86::char_u8_avx2(hay, ch) },",
        1,
    );
    assert_ne!(miswired_real, real_scan);
    let (found, _) = unsafe_findings("src/simd/scan.rs", &miswired_real);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("expected exactly"), "{found:?}");

    let wrong = good.replace(
        "aarch64_feature_detected!(\"neon\")",
        "x86_feature_detected!(\"sse2\")",
    );
    assert_eq!(unsafe_findings("src/simd/scan.rs", &wrong).0.len(), 1);

    for call in [
        "neon::char_u8(hay, core::mem::zeroed())",
        "neon::char_u8(hay, ch); core::hint::unreachable_unchecked()",
        "x86::char_u8_sse2(hay, ch)",
        "neon::(hay, ch)",
    ] {
        let line = good.replace("neon::char_u8(hay, ch)", call);
        let (found, calls) = unsafe_findings("src/simd/scan.rs", &line);
        assert_eq!(calls, 1, "{call}");
        assert_eq!(found.len(), 1, "{call}: {found:?}");
    }

    assert_eq!(
        unsafe_findings("src/simd/scan.rs", "unsafe fn f() {}\n")
            .0
            .len(),
        2
    );
    assert_eq!(
        unsafe_findings("src/simd/scan.rs", "    let p = hay.as_ptr();\n")
            .0
            .len(),
        1
    );
    assert_eq!(
        unsafe_findings("src/lib.rs", "pub static mut X: u8 = 0;\n")
            .0
            .len(),
        1
    );
    assert_eq!(
        unsafe_findings("src/simd/scan.rs", "mod wasm {\n").0.len(),
        1
    );
    let wasm = format!("{SIMD128_CFG}\nmod wasm {{\n");
    assert_eq!(unsafe_findings("src/simd/scan.rs", &wasm).0.len(), 0);
    let call = "    Body::Simd128 => wasm::char_u8(hay, ch),\n";
    assert_eq!(unsafe_findings("src/simd/scan.rs", call).0.len(), 1);
    assert!(!has_unsafe_word("#![deny(unsafe_code)]"));
    assert!(has_unsafe_word("x => unsafe { f() },"));
}

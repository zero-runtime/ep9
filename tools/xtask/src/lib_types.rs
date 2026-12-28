//! `cargo xtask lib-types`: checks the embedded TypeScript files of `crates/ep9_rt/src` against
//! `crates/ep9_rt/src/tsconfig.lib.json` using `tools/ep9-typecheck` (STD-RUST section 8).
//!
//! ```text
//!  crates/ep9_rt/src/tsconfig.lib.json
//!    ──► tools/ep9-typecheck --out <tmp.ep9h> --stats <tmp.json>
//!    ──► fail (exit 1) when:
//!        - any required embedded startup TS file is missing on disk
//!        - any file has `has_type_errors: true`, `panics > 0`, or `error > 0`
//!        - any non-`.d.ts`/`.d.mts` lib file has `any > 0` (any share > 0)
//!        - any checked TS or `.d.ts` file uses an explicit `any` type or cast (e.g. `as any`,
//!          which `ep9-typecheck`'s R13 `VALUE_KINDS` counter omits)
//!        - any `**/lib/*.{ts,mts}` source file below tsconfig's directory is missing from stats
//! ```
//!
//! Exit codes: 0 clean, 1 type or `any` finding, 2 usage error or tool error.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::exit::default_root;
use crate::exit::json::{Json, parse_json};

const USAGE: &str =
    "usage: cargo xtask lib-types [--root <dir>] [--tsconfig <file>] [--typecheck <bin>]";

const DEFAULT_TSCONFIG: &str = "crates/ep9_rt/src/tsconfig.lib.json";

/// Embedded startup TypeScript files that `ep9_rt` always compiles via `include_str!`. Verified
/// independently of directory discovery when checking the default `tsconfig.lib.json` so deleting
/// one cannot silently leave the gate green.
const REQUIRED_START_LIBS: &[&str] = &[
    "module/lib/boot.ts",
    "module/lib/entry.mts",
    "module/lib/entry_serve.mts",
];

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Parsed command-line options for `lib-types`.
struct Opts {
    root: Option<PathBuf>,
    tsconfig: Option<PathBuf>,
    typecheck: Option<PathBuf>,
}

fn parse_args(args: &[String]) -> Result<Opts, String> {
    let mut opts = Opts {
        root: None,
        tsconfig: None,
        typecheck: None,
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--root" => {
                let v = it
                    .next()
                    .ok_or_else(|| format!("--root needs a path\n{USAGE}"))?;
                opts.root = Some(PathBuf::from(v));
            }
            "--tsconfig" => {
                let v = it
                    .next()
                    .ok_or_else(|| format!("--tsconfig needs a path\n{USAGE}"))?;
                opts.tsconfig = Some(PathBuf::from(v));
            }
            "--typecheck" => {
                let v = it
                    .next()
                    .ok_or_else(|| format!("--typecheck needs a path\n{USAGE}"))?;
                opts.typecheck = Some(PathBuf::from(v));
            }
            other => return Err(format!("unknown argument {other:?}\n{USAGE}")),
        }
    }
    Ok(opts)
}

/// Removes its temporary directory when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn create() -> Result<Self, String> {
        let base = std::env::temp_dir();
        let pid = std::process::id();
        for _ in 0..64 {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = base.join(format!("ep9-lib-types-{pid}-{seq}"));
            match std::fs::create_dir(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("cannot create {}: {e}", dir.display())),
            }
        }
        Err("cannot allocate a temporary directory".into())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// True when `path` is a TypeScript declaration file (`.d.ts` or `.d.mts`).
fn is_decl_file(path: &str) -> bool {
    path.ends_with(".d.ts") || path.ends_with(".d.mts")
}

/// Normalizes a relative path from stats JSON to forward slashes without a leading `./`.
fn normalize_rel(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        out.push(if ch == '\\' { '/' } else { ch });
    }
    let trimmed = out.strip_prefix("./").unwrap_or(&out);
    trimmed.to_owned()
}

/// Collects every `**/lib/*.{ts,mts}` file (excluding `.d.ts` and `.d.mts`) below `base`, as
/// sorted forward-slash paths relative to `base`.
fn find_ts_lib_files(base: &Path) -> Result<Vec<String>, String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), String> {
        let entries =
            std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        for entry in entries {
            let path = entry
                .map_err(|e| format!("cannot read entry in {}: {e}", dir.display()))?
                .path();
            if path.is_dir() {
                walk(base, &path, out)?;
            } else if dir.ends_with("lib") {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if is_decl_file(name) {
                    continue;
                }
                let ext = path.extension().and_then(|e| e.to_str());
                if !matches!(ext, Some("ts" | "mts")) {
                    continue;
                }
                let rel = path
                    .strip_prefix(base)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                let mut slash = String::new();
                for part in rel.components() {
                    let s = part
                        .as_os_str()
                        .to_str()
                        .ok_or_else(|| format!("non-UTF-8 path: {}", path.display()))?;
                    if !slash.is_empty() {
                        slash.push('/');
                    }
                    slash.push_str(s);
                }
                out.push(slash);
            }
        }
        Ok(())
    }

    let mut out = Vec::new();
    walk(base, base, &mut out)?;
    out.sort();
    Ok(out)
}

/// Non-negative integer field from a stats JSON object.
fn req_u64(obj: &Json, key: &str, path: &str) -> Result<u64, String> {
    let n = obj
        .get(key)
        .and_then(Json::num)
        .ok_or_else(|| format!("stats JSON for {path}: missing numeric field {key:?}"))?;
    if !n.is_finite() || n < 0.0 || n.fract() != 0.0 || n > u64::MAX as f64 {
        return Err(format!(
            "stats JSON for {path}: field {key:?} is not a non-negative integer ({n})"
        ));
    }
    Ok(n as u64)
}

/// Summary counts returned when `check_stats` finds 0 violations.
#[derive(Debug, PartialEq, Eq)]
struct Summary {
    total_files: usize,
    lib_files: usize,
    total_value_nodes: u64,
    checked_paths: Vec<String>,
}

/// Token emitted by the plain hand-written TypeScript lexer used to catch explicit `any` types
/// and casts (such as `as any` or `: any`) that `ep9-typecheck`'s R13 `VALUE_KINDS` stats omit.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TokKind<'a> {
    Ident(&'a str),
    Punct(&'static str),
    Value,
}

#[derive(Debug, Clone)]
struct Tok<'a> {
    kind: TokKind<'a>,
    line: usize,
    col: usize,
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || ch == '_'
        || ch == '$'
        || (!ch.is_ascii() && !ch.is_whitespace() && ch != '\u{FEFF}')
}

fn is_ident_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || ch == '_'
        || ch == '$'
        || (!ch.is_ascii() && !ch.is_whitespace() && ch != '\u{FEFF}')
}

fn is_line_term(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Whether `/` after `prev` starts a RegExp literal rather than division.
fn regex_can_follow(prev: Option<&TokKind<'_>>) -> bool {
    match prev {
        None => true,
        Some(TokKind::Value) => false,
        Some(TokKind::Punct(")" | "]" | "++" | "--")) => false,
        Some(TokKind::Punct(_)) => true,
        Some(TokKind::Ident(w)) => matches!(
            *w,
            "return"
                | "throw"
                | "case"
                | "in"
                | "of"
                | "typeof"
                | "void"
                | "delete"
                | "new"
                | "yield"
                | "await"
                | "else"
                | "do"
                | "as"
                | "satisfies"
                | "instanceof"
        ),
    }
}

/// Plain hand-written TypeScript lexical scanner (no regex): strips comments, strings, regex
/// literals, and template literal text while still lexing expressions inside `${ ... }`.
fn lex_ts(src: &str) -> Vec<Tok<'_>> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut tokens: Vec<Tok<'_>> = Vec::new();
    let mut brace_depth = 0usize;
    let mut template_braces: Vec<usize> = Vec::new();

    let advance_char = |src: &str, i: &mut usize, line: &mut usize, col: &mut usize| -> char {
        let ch = src[*i..].chars().next().expect("valid UTF-8");
        *i += ch.len_utf8();
        if ch == '\r' {
            if src.as_bytes().get(*i) == Some(&b'\n') {
                *i += 1;
            }
            *line += 1;
            *col = 1;
        } else if is_line_term(ch) {
            *line += 1;
            *col = 1;
        } else {
            *col += 1;
        }
        ch
    };

    // Scans template literal body after an opening `` ` `` or a closing `}` of `${...}`.
    let scan_template_tail = |src: &str,
                              i: &mut usize,
                              line: &mut usize,
                              col: &mut usize,
                              brace_depth: &mut usize,
                              template_braces: &mut Vec<usize>,
                              tokens: &mut Vec<Tok<'_>>| {
        while *i < src.len() {
            let tok_line = *line;
            let tok_col = *col;
            let b = src.as_bytes()[*i];
            if b == b'\\' {
                advance_char(src, i, line, col);
                if *i < src.len() {
                    advance_char(src, i, line, col);
                }
            } else if b == b'`' {
                advance_char(src, i, line, col);
                tokens.push(Tok {
                    kind: TokKind::Value,
                    line: tok_line,
                    col: tok_col,
                });
                return;
            } else if b == b'$' && src.as_bytes().get(*i + 1) == Some(&b'{') {
                *i += 2;
                *col += 2;
                template_braces.push(*brace_depth);
                *brace_depth += 1;
                tokens.push(Tok {
                    kind: TokKind::Punct("${"),
                    line: tok_line,
                    col: tok_col,
                });
                return;
            } else {
                advance_char(src, i, line, col);
            }
        }
    };

    while i < len {
        let ch = src[i..].chars().next().expect("valid UTF-8");
        if ch.is_whitespace() || ch == '\u{FEFF}' {
            advance_char(src, &mut i, &mut line, &mut col);
            continue;
        }
        let tok_line = line;
        let tok_col = col;
        // Line comment.
        if ch == '/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            col += 2;
            while i < len {
                let c = src[i..].chars().next().expect("valid UTF-8");
                if is_line_term(c) {
                    break;
                }
                advance_char(src, &mut i, &mut line, &mut col);
            }
            continue;
        }
        // Block comment.
        if ch == '/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            col += 2;
            while i < len {
                if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    i += 2;
                    col += 2;
                    break;
                }
                advance_char(src, &mut i, &mut line, &mut col);
            }
            continue;
        }
        // String literal.
        if ch == '\'' || ch == '"' {
            let quote = ch as u8;
            advance_char(src, &mut i, &mut line, &mut col);
            while i < len {
                let b = bytes[i];
                if b == b'\\' {
                    advance_char(src, &mut i, &mut line, &mut col);
                    if i < len {
                        advance_char(src, &mut i, &mut line, &mut col);
                    }
                } else if b == quote {
                    advance_char(src, &mut i, &mut line, &mut col);
                    break;
                } else {
                    advance_char(src, &mut i, &mut line, &mut col);
                }
            }
            tokens.push(Tok {
                kind: TokKind::Value,
                line: tok_line,
                col: tok_col,
            });
            continue;
        }
        // Template literal.
        if ch == '`' {
            advance_char(src, &mut i, &mut line, &mut col);
            scan_template_tail(
                src,
                &mut i,
                &mut line,
                &mut col,
                &mut brace_depth,
                &mut template_braces,
                &mut tokens,
            );
            continue;
        }
        // RegExp literal vs division.
        if ch == '/' && regex_can_follow(tokens.last().map(|t| &t.kind)) {
            let saved = (i, line, col);
            advance_char(src, &mut i, &mut line, &mut col);
            let mut in_class = false;
            let mut closed = false;
            while i < len {
                let c = src[i..].chars().next().expect("valid UTF-8");
                if is_line_term(c) {
                    break;
                }
                if c == '\\' {
                    advance_char(src, &mut i, &mut line, &mut col);
                    if i < len {
                        let esc = src[i..].chars().next().expect("valid UTF-8");
                        if is_line_term(esc) {
                            break;
                        }
                        advance_char(src, &mut i, &mut line, &mut col);
                    }
                } else if c == '[' {
                    in_class = true;
                    advance_char(src, &mut i, &mut line, &mut col);
                } else if c == ']' {
                    in_class = false;
                    advance_char(src, &mut i, &mut line, &mut col);
                } else if c == '/' && !in_class {
                    advance_char(src, &mut i, &mut line, &mut col);
                    while i < len && bytes[i].is_ascii_alphabetic() {
                        advance_char(src, &mut i, &mut line, &mut col);
                    }
                    closed = true;
                    break;
                } else {
                    advance_char(src, &mut i, &mut line, &mut col);
                }
            }
            if closed {
                tokens.push(Tok {
                    kind: TokKind::Value,
                    line: tok_line,
                    col: tok_col,
                });
                continue;
            }
            (i, line, col) = saved;
        }
        // Numeric literal.
        if ch.is_ascii_digit() {
            while i < len {
                let b = bytes[i];
                if b.is_ascii_alphanumeric() || b == b'_' || b == b'.' {
                    advance_char(src, &mut i, &mut line, &mut col);
                } else {
                    break;
                }
            }
            tokens.push(Tok {
                kind: TokKind::Value,
                line: tok_line,
                col: tok_col,
            });
            continue;
        }
        // Identifier or keyword.
        if is_ident_start(ch) {
            let start = i;
            advance_char(src, &mut i, &mut line, &mut col);
            while i < len {
                let c = src[i..].chars().next().expect("valid UTF-8");
                if is_ident_continue(c) {
                    advance_char(src, &mut i, &mut line, &mut col);
                } else {
                    break;
                }
            }
            tokens.push(Tok {
                kind: TokKind::Ident(&src[start..i]),
                line: tok_line,
                col: tok_col,
            });
            continue;
        }
        // Braces track template interpolation nesting.
        if ch == '{' {
            brace_depth += 1;
            i += 1;
            col += 1;
            tokens.push(Tok {
                kind: TokKind::Punct("{"),
                line: tok_line,
                col: tok_col,
            });
            continue;
        }
        if ch == '}' {
            i += 1;
            col += 1;
            tokens.push(Tok {
                kind: TokKind::Punct("}"),
                line: tok_line,
                col: tok_col,
            });
            if brace_depth > 0 {
                brace_depth -= 1;
                if template_braces.last().copied() == Some(brace_depth) {
                    template_braces.pop();
                    scan_template_tail(
                        src,
                        &mut i,
                        &mut line,
                        &mut col,
                        &mut brace_depth,
                        &mut template_braces,
                        &mut tokens,
                    );
                }
            }
            continue;
        }
        // Multi-char punctuators relevant to type positions and regex lookbehind.
        if ch == '.' && bytes.get(i + 1) == Some(&b'.') && bytes.get(i + 2) == Some(&b'.') {
            i += 3;
            col += 3;
            tokens.push(Tok {
                kind: TokKind::Punct("..."),
                line: tok_line,
                col: tok_col,
            });
            continue;
        }
        if ch == '?'
            && bytes.get(i + 1) == Some(&b'.')
            && !bytes.get(i + 2).is_some_and(u8::is_ascii_digit)
        {
            i += 2;
            col += 2;
            tokens.push(Tok {
                kind: TokKind::Punct("?."),
                line: tok_line,
                col: tok_col,
            });
            continue;
        }
        if ch == '=' && bytes.get(i + 1) == Some(&b'>') {
            i += 2;
            col += 2;
            tokens.push(Tok {
                kind: TokKind::Punct("=>"),
                line: tok_line,
                col: tok_col,
            });
            continue;
        }
        if ch == '+' && bytes.get(i + 1) == Some(&b'+') {
            i += 2;
            col += 2;
            tokens.push(Tok {
                kind: TokKind::Punct("++"),
                line: tok_line,
                col: tok_col,
            });
            continue;
        }
        if ch == '-' && bytes.get(i + 1) == Some(&b'-') {
            i += 2;
            col += 2;
            tokens.push(Tok {
                kind: TokKind::Punct("--"),
                line: tok_line,
                col: tok_col,
            });
            continue;
        }
        let punct = match ch {
            '.' => ".",
            ':' => ":",
            '?' => "?",
            '<' => "<",
            '>' => ">",
            ',' => ",",
            '|' => "|",
            '&' => "&",
            '=' => "=",
            '(' => "(",
            ')' => ")",
            '[' => "[",
            ']' => "]",
            ';' => ";",
            _ => "other",
        };
        advance_char(src, &mut i, &mut line, &mut col);
        tokens.push(Tok {
            kind: TokKind::Punct(punct),
            line: tok_line,
            col: tok_col,
        });
    }
    tokens
}

fn is_type_intro(kind: &TokKind<'_>) -> bool {
    matches!(
        kind,
        TokKind::Ident(
            "as" | "is"
                | "asserts"
                | "extends"
                | "satisfies"
                | "readonly"
                | "keyof"
                | "infer"
                | "in"
        ) | TokKind::Punct(":" | "?" | "<" | "," | "|" | "&" | "=" | "[" | "=>" | "...")
    )
}

/// Whether `prev` can immediately precede a property, parameter, or labeled-tuple name (so
/// `any:` or `any?:` is a declaration name rather than the `any` branch of a conditional type
/// such as `T extends U ? any : never`).
fn can_precede_prop_or_param(prev: Option<&TokKind<'_>>) -> bool {
    matches!(
        prev,
        None | Some(TokKind::Punct("{" | "," | ";" | "(" | "}" | "["))
            | Some(TokKind::Ident(
                "readonly"
                    | "public"
                    | "private"
                    | "protected"
                    | "static"
                    | "override"
                    | "abstract"
                    | "declare"
            ))
    )
}

/// Returns `(line, col)` for every explicit `any` type or cast in `src` (such as `as any`,
/// `<any>`, `: any`, `= any`, `Record<string, any>`, `T extends U ? any : never`), while ignoring
/// comments, strings, template text, property accesses (`Promise.any`, `obj?.any`), and
/// property/parameter names (`{ any: 1 }`).
fn find_explicit_any_types(src: &str) -> Vec<(usize, usize)> {
    let tokens = lex_ts(src);
    let mut hits = Vec::new();
    for (i, tok) in tokens.iter().enumerate() {
        if tok.kind != TokKind::Ident("any") {
            continue;
        }
        let prev = i.checked_sub(1).map(|j| &tokens[j].kind);
        let prev2 = i.checked_sub(2).map(|j| &tokens[j].kind);
        let next = tokens.get(i + 1).map(|t| &t.kind);
        let next2 = tokens.get(i + 2).map(|t| &t.kind);
        if matches!(prev, Some(TokKind::Punct("." | "?."))) {
            continue;
        }
        if can_precede_prop_or_param(prev)
            && (matches!(next, Some(TokKind::Punct(":")))
                || matches!(
                    (next, next2),
                    (Some(TokKind::Punct("?")), Some(TokKind::Punct(":")))
                ))
        {
            continue;
        }
        let is_any_type = match prev {
            Some(p) if is_type_intro(p) => true,
            Some(TokKind::Punct("(")) => {
                prev2.is_some_and(|p2| is_type_intro(p2) || matches!(p2, TokKind::Punct("(")))
            }
            _ => false,
        };
        if is_any_type {
            hits.push((tok.line, tok.col));
        }
    }
    hits
}

/// Scans every file checked by `ep9-typecheck` on disk for explicit `any` types/casts.
fn check_explicit_any(base: &Path, checked_paths: &[String]) -> Result<Vec<String>, String> {
    let mut findings = Vec::new();
    for rel in checked_paths {
        let full = base.join(rel);
        let text = std::fs::read_to_string(&full)
            .map_err(|e| format!("cannot read checked file {}: {e}", full.display()))?;
        for (line, col) in find_explicit_any_types(&text) {
            findings.push(format!(
                "{rel}:{line}:{col}: explicit `any` type or cast is forbidden"
            ));
        }
    }
    Ok(findings)
}

/// Validates parsed `ep9-typecheck --stats` JSON against `expected_libs`.
/// Returns `Ok(Ok(summary))` on a clean check, `Ok(Err(findings))` on type/`any`/coverage
/// violations, or `Err(msg)` if the JSON shape itself is malformed.
fn check_stats(
    json: &Json,
    expected_libs: &[String],
) -> Result<Result<Summary, Vec<String>>, String> {
    let files = json
        .get("files")
        .and_then(Json::arr)
        .ok_or_else(|| "stats JSON has no \"files\" array".to_owned())?;
    if files.is_empty() {
        return Ok(Err(vec![
            "ep9-typecheck reported 0 files (check tsconfig include globs)".to_owned(),
        ]));
    }
    let mut findings = Vec::new();
    let mut seen = BTreeSet::new();
    let mut lib_files = 0usize;
    let mut total_value_nodes = 0u64;

    for (idx, item) in files.iter().enumerate() {
        let raw_path = item
            .get("path")
            .and_then(Json::str)
            .ok_or_else(|| format!("stats JSON entry {idx}: missing string \"path\""))?;
        let path = normalize_rel(raw_path);
        if !seen.insert(path.clone()) {
            return Err(format!("stats JSON lists duplicate path {path:?}"));
        }
        let has_errors = item
            .get("has_type_errors")
            .and_then(Json::bool)
            .ok_or_else(|| format!("stats JSON for {path}: missing boolean \"has_type_errors\""))?;
        let value_nodes = req_u64(item, "value_nodes", &path)?;
        let any = req_u64(item, "any", &path)?;
        let error = req_u64(item, "error", &path)?;
        let panics = req_u64(item, "panics", &path)?;

        if has_errors {
            findings.push(format!("{path}: has type errors"));
        }
        if panics > 0 {
            findings.push(format!("{path}: {panics} checker panic(s)"));
        }
        if error > 0 {
            findings.push(format!("{path}: {error} error-typed value node(s)"));
        }
        if !is_decl_file(&path) {
            lib_files += 1;
            total_value_nodes = total_value_nodes.saturating_add(value_nodes);
            if any > 0 {
                let denom = value_nodes.max(1);
                let pct = (any as f64) * 100.0 / (denom as f64);
                findings.push(format!(
                    "{path}: any share > 0 ({any}/{value_nodes} value nodes, {pct:.2}%)"
                ));
            }
        }
    }

    for expected in expected_libs {
        if !seen.contains(expected) {
            findings.push(format!(
                "{expected}: missing from ep9-typecheck output (not covered by tsconfig)"
            ));
        }
    }

    if findings.is_empty() {
        Ok(Ok(Summary {
            total_files: files.len(),
            lib_files,
            total_value_nodes,
            checked_paths: seen.into_iter().collect(),
        }))
    } else {
        Ok(Err(findings))
    }
}

/// Resolves the `ep9-typecheck` binary path.
fn resolve_typecheck(explicit: Option<PathBuf>, root: &Path) -> PathBuf {
    if let Some(p) = explicit {
        return p;
    }
    if let Some(env) = std::env::var_os("EP9_TYPECHECK")
        && !env.is_empty()
    {
        return PathBuf::from(env);
    }
    let name = format!("ep9-typecheck{}", std::env::consts::EXE_SUFFIX);
    root.join("tools/ep9-typecheck/target/release").join(name)
}

pub fn main(args: &[String]) -> Result<bool, String> {
    let opts = parse_args(args)?;
    let root = match opts.root {
        Some(r) => r,
        None => default_root()?,
    };
    let using_default_tsconfig = opts.tsconfig.is_none();
    let tsconfig = opts.tsconfig.unwrap_or_else(|| root.join(DEFAULT_TSCONFIG));
    if !tsconfig.is_file() {
        return Err(format!("tsconfig not found: {}", tsconfig.display()));
    }
    let base = tsconfig
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut expected_libs = find_ts_lib_files(base)?;
    if using_default_tsconfig {
        let mut missing_required = Vec::new();
        for &req in REQUIRED_START_LIBS {
            if !base.join(req).is_file() {
                missing_required.push(req);
            } else if !expected_libs.iter().any(|p| p == req) {
                expected_libs.push(req.to_owned());
            }
        }
        if !missing_required.is_empty() {
            for req in missing_required {
                eprintln!("lib-types: FAIL {req}: required startup TypeScript file is missing");
            }
            return Ok(false);
        }
        expected_libs.sort();
    }
    if expected_libs.is_empty() {
        eprintln!(
            "lib-types: FAIL no lib/*.ts or lib/*.mts files found under {}",
            base.display()
        );
        return Ok(false);
    }

    let typecheck = resolve_typecheck(opts.typecheck, &root);
    if !typecheck.is_file() {
        return Err(format!(
            "ep9-typecheck binary not found at {} (run `bash scripts/sync-tsrs.sh` or pass --typecheck <bin>)",
            typecheck.display()
        ));
    }

    let tmp = TempDir::create()?;
    let out_hints = tmp.0.join("lib.ep9h");
    let out_stats = tmp.0.join("lib.stats.json");

    let output = Command::new(&typecheck)
        .arg(&tsconfig)
        .arg("--out")
        .arg(&out_hints)
        .arg("--stats")
        .arg(&out_stats)
        .output()
        .map_err(|e| format!("cannot start {}: {e}", typecheck.display()))?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        if !stdout.trim().is_empty() {
            eprintln!("{}", stdout.trim_end());
        }
        if !stderr.trim().is_empty() {
            eprintln!("{}", stderr.trim_end());
        }
        return Err(format!(
            "{} exited with {}",
            typecheck.display(),
            output.status
        ));
    }

    let stats_text = std::fs::read_to_string(&out_stats)
        .map_err(|e| format!("cannot read stats {}: {e}", out_stats.display()))?;
    let json = parse_json(&stats_text)?;
    match check_stats(&json, &expected_libs)? {
        Ok(summary) => {
            let explicit_any = check_explicit_any(base, &summary.checked_paths)?;
            if !explicit_any.is_empty() {
                for f in explicit_any {
                    eprintln!("lib-types: FAIL {f}");
                }
                return Ok(false);
            }
            println!(
                "lib-types: ok ({} files, {} lib files, 0 type errors, 0/{} any)",
                summary.total_files, summary.lib_files, summary.total_value_nodes
            );
            Ok(true)
        }
        Err(findings) => {
            if !stderr.trim().is_empty() {
                eprintln!("{}", stderr.trim_end());
            }
            for f in findings {
                eprintln!("lib-types: FAIL {f}");
            }
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Json {
        parse_json(s).expect("valid JSON")
    }

    #[test]
    fn clean_stats_pass() {
        let json = parse(
            r#"{
              "tsrs": "abc",
              "files": [
                {"path":"lib/host.d.ts","has_type_errors":false,"value_nodes":0,"any":0,"unknown":0,"error":0,"dynamic_access":0,"own_class_receiver":0,"records":0,"merged":0,"panics":0},
                {"path":"module/lib/boot.ts","has_type_errors":false,"value_nodes":2,"any":0,"unknown":0,"error":0,"dynamic_access":0,"own_class_receiver":0,"records":3,"merged":0,"panics":0},
                {"path":"module/lib/entry.mts","has_type_errors":false,"value_nodes":0,"any":0,"unknown":0,"error":0,"dynamic_access":0,"own_class_receiver":0,"records":0,"merged":0,"panics":0}
              ]
            }"#,
        );
        let expected = vec![
            "module/lib/boot.ts".to_owned(),
            "module/lib/entry.mts".to_owned(),
        ];
        assert_eq!(
            check_stats(&json, &expected),
            Ok(Ok(Summary {
                total_files: 3,
                lib_files: 2,
                total_value_nodes: 2,
                checked_paths: vec![
                    "lib/host.d.ts".to_owned(),
                    "module/lib/boot.ts".to_owned(),
                    "module/lib/entry.mts".to_owned(),
                ],
            }))
        );
    }

    #[test]
    fn type_error_any_panic_error_and_missing_lib_all_fail() {
        let json = parse(
            r#"{
              "tsrs": "abc",
              "files": [
                {"path":"module/lib/boot.ts","has_type_errors":true,"value_nodes":4,"any":1,"unknown":0,"error":1,"panics":2}
              ]
            }"#,
        );
        let expected = vec![
            "module/lib/boot.ts".to_owned(),
            "module/lib/entry.mts".to_owned(),
        ];
        let findings = check_stats(&json, &expected)
            .expect("valid JSON")
            .expect_err("must fail");
        assert!(findings.iter().any(|f| f.contains("has type errors")));
        assert!(findings.iter().any(|f| f.contains("checker panic")));
        assert!(findings.iter().any(|f| f.contains("error-typed")));
        assert!(findings.iter().any(|f| f.contains("any share > 0")));
        assert!(
            findings
                .iter()
                .any(|f| f.contains("module/lib/entry.mts: missing"))
        );
    }

    #[test]
    fn malformed_stats_is_a_tool_error() {
        let json = parse(r#"{"tsrs":"abc"}"#);
        assert!(check_stats(&json, &[]).is_err());

        let neg = parse(
            r#"{"files":[{"path":"a.ts","has_type_errors":false,"value_nodes":1,"any":-1,"error":0,"panics":0}]}"#,
        );
        assert!(check_stats(&neg, &[]).is_err());
    }

    #[test]
    fn normalize_windows_paths() {
        assert_eq!(normalize_rel(r"module\lib\boot.ts"), "module/lib/boot.ts");
        assert_eq!(normalize_rel("./module/lib/boot.ts"), "module/lib/boot.ts");
    }

    #[test]
    fn explicit_any_scanner_catches_casts_and_allows_non_types() {
        for bad in [
            "export function f(s: string): number { return s as any; }",
            "export function f(s: string): number { return s as\u{00A0}any; }",
            "export function f(s: string): number { return s as\u{FEFF}any; }",
            "export function f(s: string): number { return s as\u{2028}any; }",
            "export function f(s: string): number { return s as (any); }",
            "export function f(s: string): number { return s as (string extends string ? any : never); }",
            "export function f(s: string): number { return s as (string extends string ? (any) : never); }",
            "export function f(s: string): number { return s as (string extends string ? never : any); }",
            "export function f(s: string): number { return s as (string extends string ? any[] : never); }",
            "export function f(s: string): number { return <any>s; }",
            "type Alias = any;\nexport function f(s: string): number { return s as Alias; }",
            "export function f(x: Record<string, any>): void {}",
            "export type Args = [string, ...any[]];",
            "export type Mapped = { [K in any]: number };",
            "export const s = `${x as any}`;",
            "interface Ep9Keep { readonly serveMain: (ns: any) => void; }",
            "export function f(x: unknown): x is any { return true; }",
        ] {
            assert!(
                !find_explicit_any_types(bad).is_empty(),
                "expected explicit any finding in: {bad}"
            );
        }
        for ok in [
            "(function (s: string): Promise<object> { return import(s); })\n",
            "export const p = Promise.any([Promise.resolve(1)]);",
            "export function f(o?: { any?: number }): number | undefined { return o?.any; }",
            "export const obj = { any: 1, label: 'as any', raw: `x: any` }; // as any /* : any */",
            "export const re = /as any/;\nexport function g(any: number): number { return any + 1; }",
        ] {
            assert_eq!(
                find_explicit_any_types(ok),
                Vec::new(),
                "unexpected explicit any finding in: {ok}"
            );
        }
    }
}

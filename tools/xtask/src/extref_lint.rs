//! `cargo xtask extref-lint` (C-26, plan v10 V10-A7; H25-Q2 as H25 words it): a native word
//! (an off-heap address, H14 encoding) reaches a heap cell only through `ExternalRef<T>`
//! (`crates/ep9_vm/src/external_ref.rs`). The lint parses `crates/*/src` with `syn` and reports
//! two kinds of finding:
//!
//! ```text
//! parse every .rs file; tokens (macro bodies too) + regions from the AST
//!   encoding  `native_of`, `native_ptr`, `native_addr`, `frame::native` outside frame.rs,
//!             external_ref.rs, test code and the VM stack allow list [`VM_STACK`]
//!   field     a native-word field ([`FIELDS`]: `fun::INFO`, `fv::INFO`, `ctxf::SCOPE`,
//!             `modf::UNIT`, their `layout::` exports) named in a statement that does not
//!             name `ExternalRef`: a read or a write that skips the type, such as a native
//!             word copied from one cell field into another as a bare u64 (the FEEDBACK Call
//!             key half once copied the FUNCTION +24 word this way, MC-w13-1)
//!   hand      the encoding offset ([`OFFSETS`]: `DOUBLE_ENCODE_OFFSET`, `NATIVE_WORD_OFFSET`)
//!             outside the encoding crate ep9_value, frame.rs, external_ref.rs, layout.rs,
//!             test code, the [`DOUBLE_VALUE`] list and the 2 [`NATIVE_FEED`] field inits:
//!             a native word made or decoded by hand (`w - DOUBLE_ENCODE_OFFSET`; M5-P3 A F3)
//! ```
//!
//! | Finding | Example |
//! |---|---|
//! | encoding | `init(c, fv::INFO, native_of(fi))`; `&*native_ptr::<FunctionInfo>(w)`; `frame::native(a)` |
//! | field | `let w = rd(c, fun::INFO);`; `init(v, k, rd(cell(f), fun::INFO))` |
//! | import | `use crate::frame::native_of as nw;` (a renamed encoding function); `use crate::object::fun::INFO;` (a bare field name); `use crate::object::fun as f;` (a renamed field or `frame` module); `use crate::layout::*;`; `use crate::frame::native;` |
//! | macro path | `fun::$f`, `crate::frame::$name` (a protected module, then a metavariable); `$m::INFO`; a module and its name as two macro arguments, `rd2!(fun, INFO, c)` (body `$m::$f`; [`macro_arg_pairs`]) |
//! | hand | `w.checked_sub(DOUBLE_ENCODE_OFFSET)` (the FEEDBACK Call key read of `facts_export.rs` until M5-P3 fixer round 2); `(w - layout::NATIVE_WORD_OFFSET) as usize`; `use ep9_value::encoding::*;` |
//! | macro, allow | `include!`, `concat_idents!` (or a `use` that renames one), `${concat(..)}`, a `#[path]` file not scanned (each `path` of a module; [`HIDING_MACROS`]); an unused list entry |
//!
//! - Allowed without a finding: `crates/ep9_vm/src/frame.rs` (the encoding and the VM stack),
//!   `crates/ep9_vm/src/external_ref.rs` (the type), the top-level items of `layout.rs` (it
//!   exports the offsets, it reads no word), `#[cfg(test)]` items and the test files
//!   (`src/tests/**`, `tests.rs`), and the [`VM_STACK`] functions: code that reads or writes a
//!   VM stack frame slot (caller fp, return pc, FunctionInfo; H25 "The other `native_of`
//!   stores write VM stack frame slots"). The VM stack is not a heap cell. The list names a
//!   function, not a line, so it stays true when lines move; `-v` prints each allowed use with
//!   its line.
//! - The lint guards against honest mistakes in ep9's own code, not against a hostile author:
//!   code review and the `ExternalRef` type are the boundary. Raw names (`r#frame`) read as
//!   their plain names, in NFC form ([`nfc_ascii`]: the Kelvin sign is `K`, as rustc reads it).
//! - Known gaps: a statement that names `ExternalRef` and also copies a bare field word; a
//!   raw offset (`rd(c, 24)`) in place of the field name; the offset as a literal (`1 << 49`);
//!   a rename or a wrapper in a file where H25 allows the name (route H25-STRICT-V13); a module
//!   and a name that reach `$m::$f` through two macro levels. Review and H25 cover them.
//! - Test code is an item whose `cfg` is false in every build without `test` (`test`,
//!   `all(test, ..)`); `any(test, feature = "x")` compiles in production and is checked.
//!
//! Exit codes: 0 no finding, 1 a finding, 2 usage error or a file that does not parse. Paths
//! print relative to the root with `/` on every OS. Fixture tests: the `tests` module below.

use std::fs;
use std::path::{Path, PathBuf};

use proc_macro2::{LineColumn, Spacing, TokenStream, TokenTree};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use crate::disasm::repo_root;

const USAGE: &str = "\
usage: cargo xtask extref-lint [--root DIR] [-v] [PATH...]
  --root DIR   tree to check (default: this repo); paths print relative to it, with `/`
  -v           also print every allowed use (VM stack, layout export) with its line
  PATH...      .rs files or directories under the root (default: every crates/*/src)";

/// The native-word encoding functions of `crates/ep9_vm/src/frame.rs` (matched by name, any
/// path, turbofish included). `frame::native` is matched as a two-segment path, because
/// `native` alone is a common word.
pub(crate) const ENCODING: &[&str] = &["native_of", "native_ptr", "native_addr"];

/// The heap-cell fields that hold a native word (the H25 inventory), as `module::CONST`
/// paths, with the `ep9_vm::layout` exports of their offsets. The FEEDBACK Call key half has
/// no field name of its own (a Call slot's key half holds a FunctionInfo word, the hole or
/// undefined); its source is the FUNCTION +24 word, `fun::INFO`.
pub(crate) const FIELDS: &[(&str, &str)] = &[
    ("fun", "INFO"),
    ("fv", "INFO"),
    ("ctxf", "SCOPE"),
    ("modf", "UNIT"),
    ("layout", "FUNCTION_INFO"),
    ("layout", "CONTEXT_SCOPE"),
    ("layout", "FEEDBACK_INFO"),
    ("layout", "VIEW_DATA"),
    ("dv_slot", "DATA"),
];

/// The native-word offset, by its two names (`ep9_value::encoding` and the `ep9_vm::layout`
/// export): a native word is `address + offset` (`frame::native`). A double Value is the
/// same sum, so [`DOUBLE_VALUE`] names the code that boxes or unboxes a double with it.
pub(crate) const OFFSETS: &[&str] = &["DOUBLE_ENCODE_OFFSET", "NATIVE_WORD_OFFSET"];

/// The Value encoding crate: it defines the offset and boxes every double with it.
const VALUE_CRATE: &str = "crates/ep9_value/src/";

/// The functions (file, name) that use [`OFFSETS`] on a double Value, not on a native word:
/// the double of a number Value (`interp/ops.rs` `number`, `profile.rs` `keyed_key`) and the
/// Value of a DOUBLE element (`object.rs` `double_value`). Read at the M5-P3 fixer round 2
/// head with this lint (`-v` lists the lines).
pub(crate) const DOUBLE_VALUE: &[(&str, &str)] = &[
    ("crates/ep9_vm/src/interp/ops.rs", "number"),
    ("crates/ep9_vm/src/profile.rs", "keyed_key"),
    ("crates/ep9_vm/src/object.rs", "double_value"),
];

/// The encoding and the VM stack frame code.
const FRAME_FILE: &str = "crates/ep9_vm/src/frame.rs";
/// `ExternalRef<T>` itself.
const TYPE_FILE: &str = "crates/ep9_vm/src/external_ref.rs";
/// The layout export: it names field offsets and reads no cell word.
const LAYOUT_FILE: &str = "crates/ep9_vm/src/layout.rs";

/// The VM stack code (file, function or `macro_rules!` name) that may use the encoding: each
/// reads or writes a frame slot (`frame::slot::CALLER_FP`, `RETURN_PC`, `FUNCTION_INFO`) of
/// the VM register stack, never a heap cell. Read at c45612e1 (the M5-P2 head) with this lint
/// (`-v` lists the lines); plan v10 V10-A7 named `call.rs`, `error.rs:42`, `interp/mod.rs`
/// and `generator.rs` from a grep that missed the turbofish form `native_ptr::<T>(..)`.
pub(crate) const VM_STACK: &[(&str, &str)] = &[
    // The frame push: caller fp, return pc and FunctionInfo slots (`push_frame`, and
    // `write_call_header`, the x86-64 `call_fast` form of M5-P2 PERF3-FIX and M6-P1 CBC).
    ("crates/ep9_vm/src/call.rs", "push_frame"),
    ("crates/ep9_vm/src/call.rs", "write_call_header"),
    // The construct hit (M7-P3 CONSTRUCT, 6056c0f8): the stub and callee frame words that
    // `push_construct_stub` and `push_frame` write, written in place.
    (
        "crates/ep9_vm/src/construct_ic.rs",
        "write_construct_frames",
    ),
    // `FrameRef`: the FunctionInfo, caller fp and return pc of a frame (stack walks).
    ("crates/ep9_vm/src/error.rs", "info"),
    ("crates/ep9_vm/src/error.rs", "caller"),
    ("crates/ep9_vm/src/error.rs", "return_pc"),
    // The interpreter: the FunctionInfo slot of the entry frame and of `St`, the return to
    // the caller (a construct return, `Return`, a generator's yield, the call record step).
    ("crates/ep9_vm/src/interp/mod.rs", "run"),
    ("crates/ep9_vm/src/interp/mod.rs", "construct_return"),
    // Its fast form for the `ConstructReturn` handler (M7-P3 fixer r2, JIT-F1): the same
    // return pc and caller fp slots of the stub frame, with no throw path.
    ("crates/ep9_vm/src/interp/mod.rs", "construct_result"),
    ("crates/ep9_vm/src/interp/mod.rs", "info"),
    ("crates/ep9_vm/src/interp/ops.rs", "op!(Return)"),
    ("crates/ep9_vm/src/interp/dsl.rs", "record_call_next_fn"),
    (
        "crates/ep9_vm/src/interp/slow/generator.rs",
        "suspend_generator",
    ),
    // Runtime calls: the FunctionInfo slot of the top frame.
    ("crates/ep9_vm/src/runtime.rs", "frame_top"),
    ("crates/ep9_vm/src/runtime.rs", "enter"),
    // A sampled call record after `call_fast` pushed the callee frame: the caller frame's
    // FunctionInfo slot (its key store goes through `ExternalRef`, `target_key`).
    ("crates/ep9_vm/src/profile.rs", "record_call_pushed"),
    // The no-change test of a record exit (M8-P1 RECCOST2): the FunctionInfo slot of the
    // running frame, decoded with no 64-bit constant (`frame::native(0)` gives the mask).
    ("crates/ep9_vm/src/profile.rs", "adds_bit"),
    // T1 S4b PR 4a (95c06be6): the `Exit` stub as the return pc of frame `fp`, the
    // `RETURN_PC` slot of the VM register stack; `restore_return_pc` writes the saved word
    // back with no encoding.
    ("crates/ep9_vm/src/native.rs", "exit_as_return_pc"),
    // T1 CALL car: the resume marker R in the text of form T code as the return pc of the
    // lowest frame that `call_push` (RuntimeTable entry 22) pushed, the `RETURN_PC` slot.
    ("crates/ep9_vm/src/native.rs", "resume_as_return_pc"),
    // The 2 constant words of the construct stub frame that the text of a construct writes: its
    // FunctionInfo, and the return pc of the constructor. They are in the `Cx`, no heap cell.
    ("crates/ep9_vm/src/t1_call.rs", "text_words"),
    // The debugger: a frame goes on in the debug copy of its function (H24): its FunctionInfo slot,
    // and the return pc in the header of its callee.
    ("crates/ep9_vm/src/debug/frames.rs", "top_to_copy"),
    ("crates/ep9_vm/src/debug/frames.rs", "move_to_copies"),
    // The debugger: the return pc in the header of the callee of a T1 frame that waits for it, and
    // the word that `exit_as_return_pc` left there.
    ("crates/ep9_vm/src/debug/leave.rs", "waiting_frames"),
    ("crates/ep9_vm/src/native.rs", "restore_return_pc"),
];

/// The one native-code layout feed (H25 Rules, the T1 feed note of the inventory check;
/// H25-Q1): the function (file, name) that hands the offset to a native-code emitter, and
/// only in the form [`FEED_INIT`]: the field init `native_word_offset:
/// layout::NATIVE_WORD_OFFSET` of the `ep9_baseline::VmLayout` that it builds, with the path
/// as the whole value. That Rust code makes and decodes no word: the T1 translator bakes the
/// value into one `eor` of the frame's FunctionInfo slot (`Ops::untag_native`), a VM stack
/// slot, not a heap cell. Any other use of an [`OFFSETS`] name in that function is a finding,
/// and so is the same field init in any other function or file. Two entries, T1 and T2: a third feed is
/// an H25 change first (`tests::the_native_feed_list_is_the_two_h25_sites`).
///
/// The field carries the offset, so its name [`FEED_FIELD`] is a `hand` name too (H25 R2 F1:
/// `w ^ v.native_word_offset` is the same hand decode by another name). It passes at 3 sites
/// only: its definition in the `VmLayout` struct of [`FEED_FIELD_DEF`], the field of the feed
/// init above, and a read that is the whole offset argument of the decode helper in
/// `ep9_baseline` ([`FEED_READ`]: `self.ops.untag_native(dst, l.native_word_offset)`). `-v`
/// prints each.
///
/// The path of the feed init names the `ep9_vm` export, not only a constant of that name (H25
/// Codex C1: `other::layout::NATIVE_WORD_OFFSET`, a local module whose renamed zero has that
/// name, passed by its last two segments). Two forms pass ([`feed_path`]):
/// `::ep9_vm::layout::NATIVE_WORD_OFFSET` (a leading `::` names the crate, and no name in the
/// file can take it), and `layout::NATIVE_WORD_OFFSET` through the file's own `use
/// ep9_vm::layout;` when nothing else can take `layout` or `ep9_vm` first
/// ([`Regions::settle_feeds`]): no other `use`, `mod`, `extern crate`, struct, enum, union,
/// trait, type alias or generic type parameter of either name in the file outside test code,
/// no inline module around the function, and no `use` item or macro call in the function.
/// Any other path (`ep9_vm::layout::..` too: a local `mod ep9_vm` or a glob import takes it)
/// is a `hand` finding at the offset and at the field name.
///
/// Known gaps of the feed (no check; the lint guards honest mistakes, review covers the
/// rest): the entry names a function, as [`VM_STACK`] does, and nothing counts its inits, so
/// a second function of that name in the file (a free `fn layout` and a method `fn layout`,
/// each with the init) passes too (R2 N1); [`FEED_INIT`] matches the struct by the last
/// segment of its path, so a literal of another struct named `VmLayout` passes too (R2 N2).
/// Such a struct gives a finding at its field definition in a scanned file, unless it is a
/// second `VmLayout` in the file of [`FEED_FIELD_DEF`]. The crate name `ep9_vm` itself (a
/// rename in a `Cargo.toml`, an `extern crate .. as ep9_vm` at the crate root) is in other
/// files, which this per-file check does not read.
///
/// The second feed is the one of the optimizer (H25, the second feed row): the same form, in the literal of
/// `ep9_opt::request::FrameFacts`.
pub(crate) const NATIVE_FEED: &[(&str, &str)] = &[
    ("crates/ep9_tier/src/facts.rs", "layout"),
    ("crates/ep9_tier/src/t2_facts.rs", "layout"),
];

/// The 2 places in the optimizer that may name [`FEED_FIELD`], by file and item: its definition in the layout
/// facts, and the one function that hands it to `Mach::untag_native`.
pub(crate) const OPT_FIELD: &[(&str, &str)] = &[
    ("crates/ep9_opt/src/request.rs", "facts!(pub)"),
    ("crates/ep9_opt/src/lower/seams.rs", "native"),
];

/// The one place outside `layout.rs` that names the offset of a native word of a heap cell (H25, the cell offset of
/// the optimizer): a check of a callee compares the FunctionInfo word of its cell, and a direct call copies the word
/// into the frame of the callee and decodes it, to read the flags and the code entry of the function (`Seams::address`
/// and `Seams::word_of` of `lower/seams.rs`). The text of the code does it; no Rust code reads a word with this
/// offset. Another entry is an H25 change first (`tests::the_cell_offset_list_is_the_one_h25_site`).
pub(crate) const CELL_OFFSET: &[(&str, &str)] = &[("crates/ep9_tier/src/t2_facts.rs", "layout")];

/// The one form that passes there: the struct of the literal, its field, the path, and the type of the cast. So
/// `function_info: layout::FUNCTION_INFO as u32` and nothing else.
const CELL_OFFSET_INIT: (&str, &str, [&str; 2], &str) = (
    "ObjectFacts",
    "function_info",
    ["layout", "FUNCTION_INFO"],
    "u32",
);

/// The struct of the second feed.
const OPT_FEED_STRUCT: &str = "FrameFacts";

/// The fields of the second feed that hold the offset of a native-word field of a cell ([`FIELDS`]): the struct,
/// its field, and the `ep9_vm::layout` export that is its whole value (`as u32` may follow). Nothing reads a word
/// here: the emitted code loads it and decodes it with the offset of [`FEED_FIELD`]
/// (`lower/seams.rs`, `Seams::native_at`).
pub(crate) const OPT_WORDS: &[(&str, &str, &str)] = &[
    ("ViewFacts", "data", "VIEW_DATA"),
    ("GetterFacts", "info", "FUNCTION_INFO"),
];

/// The [`NATIVE_FEED`] form: the struct of the literal, its field, and the last two segments
/// of the path that is the field's whole value: the `ep9_vm::layout` export by its own name,
/// after [`FEED_CRATE`] or through the file's `use ep9_vm::layout;` (the two forms of the
/// [`NATIVE_FEED`] doc; an alias of the module is an `import` finding).
const FEED_INIT: (&str, &str, [&str; 2]) = (
    "VmLayout",
    "native_word_offset",
    ["layout", "NATIVE_WORD_OFFSET"],
);

/// The crate of the [`FEED_INIT`] export.
const FEED_CRATE: &str = "ep9_vm";

/// The field of [`FEED_INIT`] that carries the offset into native code: a `hand` name outside
/// the 3 sites of the [`NATIVE_FEED`] doc.
const FEED_FIELD: &str = FEED_INIT.1;

/// The file of the one definition of [`FEED_FIELD`], a field of the struct [`FEED_INIT`] names.
const FEED_FIELD_DEF: &str = "crates/ep9_baseline/src/request.rs";

/// The emitter crate and its decode helper, `Ops::untag_native(&mut self, r: R, offset:
/// u64)`: a read of [`FEED_FIELD`] (`<expr>.native_word_offset`) passes there as the whole
/// `offset` argument of a method call of that name with 2 arguments.
const FEED_READ: (&str, &str) = ("crates/ep9_baseline/src/", "untag_native");

/// The macros that build or hide a name, so that a token rule never sees it (finding
/// `macro`; V11IN-22, the macro forms): `include!` reads code from a file that the lint does
/// not parse, and `concat_idents!` (and the `${concat(..)}` metavariable expression) joins
/// an identifier from parts. A `use` that renames one is a finding (`import`: the new name
/// hides the call; M7-P5 Codex T5). A `#[path]` module whose file the lint does not scan is
/// the same finding. The tree uses none of them in production code (0c58e12f).
///
/// The lint refuses only what H25 (Rules, lines 54-55) forbids. The V11IN-22 rename rules
/// inside the files where H25 allows the names (a wrapper in `frame.rs` or `external_ref.rs`,
/// a const of another name in `layout.rs` or `ep9_value`) wait for route H25-STRICT-V13 (a G8
/// decision, plan v13; M6-ORCH-371).
const HIDING_MACROS: &[&str] = &["include", "concat_idents"];

/// The NFC form of an identifier character, for the characters whose NFC form is ASCII: rustc
/// reads every identifier in NFC (the Rust reference, "Identifiers"), so `FEEDBAC\u{212A}_INFO`
/// (U+212A KELVIN SIGN) names `layout::FEEDBACK_INFO`. U+212A is the only identifier
/// character whose canonical decomposition is one ASCII letter (U+212A -> U+004B); no ASCII
/// letter is a composition, so this map is all that a match against the ASCII names needs
/// (V11IN-22, the raw-name forms).
fn nfc_ascii(c: char) -> char {
    if c == '\u{212A}' { 'K' } else { c }
}

pub fn main(args: &[String]) -> Result<bool, String> {
    let o = parse_opts(args)?;
    let r = run(&o.root, &o.paths)?;
    if o.verbose {
        for a in &r.allowed {
            println!(
                "extref-lint: allowed {}:{}: `{}` in {} ({})",
                a.file, a.line, a.name, a.item, a.why
            );
        }
    }
    for f in &r.findings {
        println!("{}:{}: {}: {}", f.file, f.line, f.rule, f.msg);
    }
    println!(
        "extref-lint: {} file{} under {}: {} finding{}, {} allowed use{} ({} VM stack), {} in test code",
        r.files,
        plural(r.files),
        o.paths.join(" "),
        r.findings.len(),
        plural(r.findings.len()),
        r.allowed.len(),
        plural(r.allowed.len()),
        r.allowed.iter().filter(|a| a.why == WHY_STACK).count(),
        r.in_tests,
    );
    Ok(r.findings.is_empty())
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

struct Opts {
    root: PathBuf,
    paths: Vec<String>,
    verbose: bool,
}

fn parse_opts(args: &[String]) -> Result<Opts, String> {
    let mut root = repo_root();
    let mut paths = Vec::new();
    let mut verbose = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--root" => {
                root = PathBuf::from(
                    it.next()
                        .ok_or_else(|| format!("--root needs a value\n{USAGE}"))?,
                )
            }
            "-v" | "--verbose" => verbose = true,
            "-h" | "--help" => return Err(USAGE.into()),
            s if s.starts_with('-') => return Err(format!("unknown option {s}\n{USAGE}")),
            s => paths.push(s.to_string()),
        }
    }
    let root = root
        .canonicalize()
        .map_err(|e| format!("--root {}: {e}", root.display()))?;
    if paths.is_empty() {
        paths = crate_src_dirs(&root)?;
    }
    Ok(Opts {
        root,
        paths,
        verbose,
    })
}

/// `crates/<name>/src` for every crate dir of the root, sorted.
fn crate_src_dirs(root: &Path) -> Result<Vec<String>, String> {
    let crates = root.join("crates");
    let mut out = Vec::new();
    for e in fs::read_dir(&crates).map_err(|e| format!("{}: {e}", crates.display()))? {
        let e = e.map_err(|e| format!("{}: {e}", crates.display()))?;
        let name = e.file_name().to_string_lossy().into_owned();
        if e.path().join("src").is_dir() {
            out.push(format!("crates/{name}/src"));
        }
    }
    out.sort();
    Ok(out)
}

// ---- results --------------------------------------------------------------------------------

const WHY_STACK: &str = "VM stack";
const WHY_DOUBLE: &str = "double Value";
const WHY_FEED: &str = "native-code feed";
const WHY_FIELD_DEF: &str = "feed field definition";
const WHY_READ: &str = "untag_native argument";
const WHY_OPT: &str = "feed field of the optimizer";
const WHY_CELL: &str = "cell offset for optimized code";
/// The list of the layout numbers that go into the key of a unit, by file and const: a hash of the offsets, no
/// word is read.
const UNIT_KEY: (&str, &str) = ("crates/ep9_unit/src/codegen.rs", "LAYOUT");

const WHY_KEY: &str = "the key of a unit";
const WHY_WORD: &str = "offset of a native word in the feed of the optimizer";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Finding {
    /// Path from the root, with `/`.
    pub(crate) file: String,
    pub(crate) line: usize,
    /// `encoding`, `field`, `hand`, `import` or `allow`.
    pub(crate) rule: &'static str,
    pub(crate) msg: String,
}

/// A use that the lint accepts outside the type and the tests.
#[derive(Clone, Debug)]
pub(crate) struct Allowed {
    pub(crate) file: String,
    pub(crate) line: usize,
    pub(crate) name: String,
    /// The function or macro it is in.
    pub(crate) item: String,
    pub(crate) why: &'static str,
}

#[derive(Debug, Default)]
pub(crate) struct Report {
    pub(crate) files: usize,
    /// Sorted.
    pub(crate) findings: Vec<Finding>,
    pub(crate) allowed: Vec<Allowed>,
    /// Hits in test code (not findings).
    pub(crate) in_tests: usize,
    /// `#[path]` modules outside test code: (file, line, path, inside an inline module), for
    /// [`run`] to check against the scanned files.
    pub(crate) path_mods: Vec<(String, usize, String, bool)>,
}

/// Lints `paths` (files or directories, relative to `root`).
pub(crate) fn run(root: &Path, paths: &[String]) -> Result<Report, String> {
    let mut files = Vec::new();
    for p in paths {
        // One component at a time: on Windows a canonical root is a `\\?\` path, in which `/`
        // is not a separator.
        let mut full = root.to_path_buf();
        full.extend(p.split(['/', '\\']).filter(|s| !s.is_empty() && *s != "."));
        if full.is_dir() {
            rs_files(&full, &mut files)?;
        } else if full.is_file() {
            files.push(full);
        } else {
            return Err(format!("{}: no such file or directory", full.display()));
        }
    }
    files.sort();
    files.dedup();
    let mut report = Report::default();
    let mut scanned = Vec::new();
    for f in &files {
        let rel = rel_path(root, f);
        let src = fs::read_to_string(f).map_err(|e| format!("{rel}: {e}"))?;
        lint_source(&rel, &src, &mut report)?;
        scanned.push(rel);
    }
    report.files = scanned.len();
    unused_allows(&scanned, &mut report);
    path_mods(root, &files, &mut report);
    report.findings.sort();
    report.findings.dedup();
    Ok(report)
}

/// A `#[path]` module whose file this run does not scan is a finding (`macro`): the lint
/// never reads that file (V11IN-22). The path is read from the directory of the file that
/// declares the module, as rustc reads it outside an inline module; a `#[path]` inside an
/// inline module, or one that is not one string literal, is a finding too.
fn path_mods(root: &Path, files: &[PathBuf], report: &mut Report) {
    let scanned: Vec<PathBuf> = files.iter().filter_map(|f| f.canonicalize().ok()).collect();
    for (rel, line, path, nested) in std::mem::take(&mut report.path_mods) {
        let mut dir = root.to_path_buf();
        let parts: Vec<&str> = rel.split('/').collect();
        dir.extend(&parts[..parts.len().saturating_sub(1)]);
        let mut target = dir;
        target.extend(path.split(['/', '\\']).filter(|s| !s.is_empty()));
        let read = !nested
            && !path.is_empty()
            && target.canonicalize().is_ok_and(|t| scanned.contains(&t));
        if !read {
            report.findings.push(Finding {
                file: rel,
                line,
                rule: "macro",
                msg: format!(
                    "the `#[path = {path:?}]` module file is not a file that this run scans{}: \
                     the lint never reads it; keep the module file under a scanned `src/` \
                     (V11IN-22)",
                    if nested {
                        " (it is in an inline module)"
                    } else {
                        ""
                    }
                ),
            });
        }
    }
}

/// A [`VM_STACK`], [`DOUBLE_VALUE`] or [`NATIVE_FEED`] entry of a scanned file that no hit
/// used is a finding: each list stays the list of the code that needs it.
fn unused_allows(scanned: &[String], report: &mut Report) {
    let lists = [
        (VM_STACK, WHY_STACK, "VM_STACK", "encoding"),
        (DOUBLE_VALUE, WHY_DOUBLE, "DOUBLE_VALUE", "offset"),
        (NATIVE_FEED, WHY_FEED, "NATIVE_FEED", "offset feed"),
        (OPT_FIELD, WHY_OPT, "OPT_FIELD", "field"),
        (CELL_OFFSET, WHY_CELL, "CELL_OFFSET", "cell offset"),
    ];
    for (list, why, name, what) in lists {
        for (file, item) in list {
            if !scanned.iter().any(|s| s == file) {
                continue;
            }
            let used = report
                .allowed
                .iter()
                .any(|a| a.file == *file && a.item == *item && a.why == why);
            if !used {
                report.findings.push(Finding {
                    file: file.to_string(),
                    line: 1,
                    rule: "allow",
                    msg: format!(
                        "the {why} allow-list entry `{item}` has no {what} use in this file: \
                         remove it from extref_lint.rs {name}"
                    ),
                });
            }
        }
    }
}

fn rel_path(root: &Path, f: &Path) -> String {
    let rel = f.strip_prefix(root).unwrap_or(f);
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if !name.starts_with('.') && name != "target" {
                rs_files(&p, out)?;
            }
        } else if name.ends_with(".rs") {
            out.push(p);
        }
    }
    Ok(())
}

/// A test file: under a `src/tests` dir, or a `tests.rs` (both are `#[cfg(test)]` modules).
fn is_test_file(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    parts.last() == Some(&"tests.rs") || parts.windows(2).any(|w| w == ["src", "tests"])
}

// ---- one file -------------------------------------------------------------------------------

type Pos = LineColumn;
type Range = (Pos, Pos);

fn key(p: Pos) -> (usize, usize) {
    (p.line, p.column)
}

fn contains(r: &Range, p: Pos) -> bool {
    key(r.0) <= key(p) && key(p) < key(r.1)
}

/// The smallest range of `rs` that holds `p`.
fn innermost<T>(rs: &[(Range, T)], p: Pos) -> Option<&(Range, T)> {
    rs.iter()
        .filter(|(r, _)| contains(r, p))
        .min_by_key(|(r, _)| (std::cmp::Reverse(key(r.0)), key(r.1)))
}

/// The regions of one file, from its AST.
#[derive(Default)]
struct Regions {
    /// `#[cfg(test)]` items.
    tests: Vec<(Range, ())>,
    /// Functions (name) and `macro_rules!` items (name).
    items: Vec<(Range, String)>,
    /// `use` items.
    uses: Vec<(Range, ())>,
    /// Statements and the bodies of `const` and `static` items: the unit of the field rule.
    stmts: Vec<(Range, ())>,
    /// `use` findings: (line, rule message).
    imports: Vec<(usize, String)>,
    /// Lines of a glob import of `encoding` (`ep9_value::encoding::*`): a finding outside
    /// [`VALUE_CRATE`], because it hides the [`OFFSETS`] names.
    encoding_globs: Vec<usize>,
    /// Inline `mod m { .. }` items: in `layout.rs` only the top-level items are the exports
    /// (M7-P5 Codex T7: `layout::inner::FEEDBACK_INFO` is not an export name).
    inline_mod_ranges: Vec<(Range, ())>,
    /// `#[path = ".."] mod m;` items outside test code: (line, a path, inside an inline
    /// module), one entry per `path` of the item. [`run`] checks that the lint scans the file.
    path_mods: Vec<(usize, String, bool)>,
    /// The depth of inline `mod m { .. }` items around the item being visited.
    inline_mods: usize,
    /// The values of the field inits that have the [`FEED_INIT`] form, in any function: the
    /// hand rule accepts the offset there, and only in a [`NATIVE_FEED`] function.
    feeds: Vec<(Range, ())>,
    /// The [`FEED_FIELD`] names at the 3 forms where the name may pass, in any file: the
    /// `hand` rule checks the file (and the function) of each.
    feed_fields: Vec<(Range, FeedSite)>,
    /// The field inits of the [`FEED_INIT`] struct whose path is one of the two forms
    /// ([`feed_path`]): (value, field name, form). [`Regions::settle_feeds`] moves
    /// those whose path names the export to `feeds` and `feed_fields`.
    feed_inits: Vec<(Range, Range, FeedPath)>,
    /// The values of the field inits that have an [`OPT_WORDS`] form, in any function.
    opt_words: Vec<(Range, ())>,
    /// The const items with the name of [`UNIT_KEY`].
    keys: Vec<(Range, ())>,
    /// The names `layout` and [`FEED_CRATE`] bound in the type namespace outside test code,
    /// anywhere in the file: by a `use`, `mod`, `extern crate`, struct, enum, union, trait or
    /// type alias, or as a generic type parameter ([`is_feed_binder`]).
    feed_binders: usize,
    /// The values of the field inits that have the [`CELL_OFFSET_INIT`] form, in any function: the field rule
    /// accepts them only in a [`CELL_OFFSET`] function.
    cell_offsets: Vec<(Range, ())>,
    /// Macro calls outside test code: one in the feed function may expand to a `use` or a
    /// `mod` that takes the path.
    macros: Vec<(Range, ())>,
}

/// The two path forms of a [`FEED_INIT`] init that may name the export.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FeedPath {
    /// `::ep9_vm::layout::NATIVE_WORD_OFFSET`: nothing in the file can take it.
    Full,
    /// `layout::NATIVE_WORD_OFFSET`: the export only through the file's `use ep9_vm::layout;`.
    Short,
}

/// A form of a [`FEED_FIELD`] name that the `hand` rule may accept.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FeedSite {
    /// A field of a struct named as in [`FEED_INIT`] (accepted in [`FEED_FIELD_DEF`]).
    Def,
    /// The field of a [`FEED_INIT`] init (accepted in a [`NATIVE_FEED`] function).
    Init,
    /// A field read that is the whole offset argument of a [`FEED_READ`] method call
    /// (accepted in the [`FEED_READ`] crate).
    Read,
}

fn range_of(s: proc_macro2::Span) -> Range {
    (s.start(), s.end())
}

/// An item is test code only when its `cfg` predicate is false in every build without `test`:
/// `test`, `all(.., test, ..)`, `any(..)` whose every arm needs `test`. `any(test, feature =
/// "x")`, `feature = "test-hooks"` and `not(..)` compile in a production build.
fn is_cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg") && a.parse_args::<syn::Meta>().is_ok_and(|m| needs_test(&m))
    })
}

/// Every value of a `#[path = ".."]` attribute, also inside each `#[cfg_attr(.., path =
/// "..")]` (nested `cfg_attr` too): each build may take another one, so each is checked (M7-P5
/// Codex T6). An empty string if one is not one literal: [`run`] then finds no file and
/// reports it.
fn path_attr(attrs: &[syn::Attribute]) -> Vec<String> {
    fn of(m: &syn::Meta, out: &mut Vec<String>) {
        match m {
            syn::Meta::NameValue(nv) if nv.path.is_ident("path") => match &nv.value {
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(s),
                    ..
                }) => out.push(s.value()),
                _ => out.push(String::new()),
            },
            syn::Meta::List(l) if l.path.is_ident("cfg_attr") => {
                let args = l.parse_args_with(
                    syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
                );
                match args {
                    Ok(args) => args.iter().skip(1).for_each(|m| of(m, out)),
                    // A `cfg_attr` that does not parse as metas may hide a path: report it.
                    Err(_) if l.tokens.to_string().contains("path") => out.push(String::new()),
                    Err(_) => {}
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for a in attrs {
        of(&a.meta, &mut out);
    }
    out
}

fn needs_test(m: &syn::Meta) -> bool {
    match m {
        syn::Meta::Path(p) => p.is_ident("test"),
        syn::Meta::NameValue(_) => false,
        syn::Meta::List(l) => {
            let Ok(args) = l.parse_args_with(
                syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
            ) else {
                return false;
            };
            if l.path.is_ident("all") {
                args.iter().any(needs_test)
            } else if l.path.is_ident("any") {
                !args.is_empty() && args.iter().all(needs_test)
            } else {
                false // `not(..)` and anything else
            }
        }
    }
}

impl<'ast> Visit<'ast> for Regions {
    fn visit_item(&mut self, i: &'ast syn::Item) {
        let attrs: &[syn::Attribute] = match i {
            syn::Item::Fn(x) => &x.attrs,
            syn::Item::Mod(x) => &x.attrs,
            syn::Item::Impl(x) => &x.attrs,
            syn::Item::Use(x) => &x.attrs,
            syn::Item::Const(x) => &x.attrs,
            syn::Item::Static(x) => &x.attrs,
            syn::Item::Struct(x) => &x.attrs,
            syn::Item::Enum(x) => &x.attrs,
            syn::Item::Trait(x) => &x.attrs,
            syn::Item::Macro(x) => &x.attrs,
            _ => &[],
        };
        if is_cfg_test(attrs) {
            self.tests.push((range_of(i.span()), ()));
            return;
        }
        // A name in the type namespace that a feed path could take (a `use`: `use_tree`).
        let bound = match i {
            syn::Item::Mod(x) => Some(&x.ident),
            syn::Item::Struct(x) => Some(&x.ident),
            syn::Item::Enum(x) => Some(&x.ident),
            syn::Item::Union(x) => Some(&x.ident),
            syn::Item::Trait(x) => Some(&x.ident),
            syn::Item::TraitAlias(x) => Some(&x.ident),
            syn::Item::Type(x) => Some(&x.ident),
            syn::Item::ExternCrate(x) => Some(x.rename.as_ref().map_or(&x.ident, |(_, r)| r)),
            _ => None,
        };
        if bound.is_some_and(|b| is_feed_binder(&name_of(b))) {
            self.feed_binders += 1;
        }
        match i {
            syn::Item::Fn(f) => self.items.push((range_of(i.span()), name_of(&f.sig.ident))),
            syn::Item::Macro(m) => {
                // `macro_rules! name`, or an item-level call `op!(Return(..) ..)`, named
                // `op!(Return)` by its first identifier.
                let name = match &m.ident {
                    Some(name) => Some(name_of(name)),
                    None => m.mac.path.segments.last().map(|seg| {
                        let first = m.mac.tokens.clone().into_iter().find_map(|t| match t {
                            TokenTree::Ident(id) => Some(name_of(&id)),
                            _ => None,
                        });
                        format!("{}!({})", name_of(&seg.ident), first.unwrap_or_default())
                    }),
                };
                if let Some(name) = name {
                    self.items.push((range_of(i.span()), name));
                }
            }
            syn::Item::Use(u) => {
                self.uses.push((range_of(i.span()), ()));
                self.use_tree(&u.tree, None, u.span().start().line);
            }
            syn::Item::Const(_) | syn::Item::Static(_) => {
                self.stmts.push((range_of(i.span()), ()));
                if matches!(i, syn::Item::Const(c) if name_of(&c.ident) == UNIT_KEY.1) {
                    self.keys.push((range_of(i.span()), ()));
                }
            }
            syn::Item::Mod(m) => {
                if m.content.is_none() {
                    for path in path_attr(&m.attrs) {
                        self.path_mods
                            .push((i.span().start().line, path, self.inline_mods > 0));
                    }
                }
                if m.content.is_some() {
                    self.inline_mod_ranges.push((range_of(i.span()), ()));
                    self.inline_mods += 1;
                    visit::visit_item(self, i);
                    self.inline_mods -= 1;
                    return;
                }
            }
            _ => {}
        }
        visit::visit_item(self, i);
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        if is_cfg_test(&f.attrs) {
            self.tests.push((range_of(f.span()), ()));
            return;
        }
        self.items.push((range_of(f.span()), name_of(&f.sig.ident)));
        visit::visit_impl_item_fn(self, f);
    }

    fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
        self.items.push((range_of(f.span()), name_of(&f.sig.ident)));
        visit::visit_trait_item_fn(self, f);
    }

    fn visit_expr_struct(&mut self, s: &'ast syn::ExprStruct) {
        let (ty, ..) = FEED_INIT;
        if s.path
            .segments
            .last()
            .is_some_and(|g| [ty, OPT_FEED_STRUCT].contains(&name_of(&g.ident).as_str()))
        {
            for f in &s.fields {
                if let Some(path) = feed_path(f) {
                    let (value, field) = (range_of(f.expr.span()), range_of(f.member.span()));
                    self.feed_inits.push((value, field, path));
                }
            }
        }
        if s.path
            .segments
            .last()
            .is_some_and(|g| name_of(&g.ident) == CELL_OFFSET_INIT.0)
        {
            let inits = s.fields.iter().filter(|f| is_cell_offset(f));
            self.cell_offsets
                .extend(inits.map(|f| (range_of(f.expr.span()), ())));
        }
        if let Some(ty) = s.path.segments.last().map(|g| name_of(&g.ident)) {
            let words = s.fields.iter().filter(|f| is_opt_word(&ty, f));
            self.opt_words
                .extend(words.map(|f| (range_of(f.expr.span()), ())));
        }
        visit::visit_expr_struct(self, s);
    }

    fn visit_type_param(&mut self, p: &'ast syn::TypeParam) {
        if is_feed_binder(&name_of(&p.ident)) {
            self.feed_binders += 1;
        }
        visit::visit_type_param(self, p);
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        self.macros.push((range_of(m.span()), ()));
        visit::visit_macro(self, m);
    }

    fn visit_item_struct(&mut self, s: &'ast syn::ItemStruct) {
        if name_of(&s.ident) == FEED_INIT.0 {
            for f in &s.fields {
                if let Some(id) = &f.ident
                    && name_of(id) == FEED_FIELD
                {
                    self.feed_fields.push((range_of(id.span()), FeedSite::Def));
                }
            }
        }
        visit::visit_item_struct(self, s);
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        if name_of(&m.method) == FEED_READ.1
            && m.turbofish.is_none()
            && m.args.len() == 2
            && let Some(syn::Expr::Field(f)) = m.args.last()
            && f.attrs.is_empty()
            && let syn::Member::Named(id) = &f.member
            && name_of(id) == FEED_FIELD
        {
            self.feed_fields.push((range_of(id.span()), FeedSite::Read));
        }
        visit::visit_expr_method_call(self, m);
    }

    fn visit_stmt(&mut self, s: &'ast syn::Stmt) {
        if let syn::Stmt::Item(_) = s {
            // Its own item rules apply.
        } else {
            self.stmts.push((range_of(s.span()), ()));
        }
        visit::visit_stmt(self, s);
    }
}

impl Regions {
    /// `use` trees: a renamed encoding function, and an imported field const, are findings
    /// (each would hide a name the token rules match).
    fn use_tree(&mut self, t: &syn::UseTree, parent: Option<&str>, line: usize) {
        match t {
            syn::UseTree::Path(p) => {
                let seg = name_of(&p.ident);
                self.use_tree(&p.tree, Some(&seg), line);
            }
            syn::UseTree::Group(g) => {
                for t in &g.items {
                    self.use_tree(t, parent, line);
                }
            }
            syn::UseTree::Rename(r) => {
                // `m::{self as x}` renames `m` itself (Codex M5-P3 r2): check it as `m as x`.
                let ident = name_of(&r.ident);
                let name = match parent {
                    Some(p) if ident == "self" => p.to_string(),
                    _ => ident,
                };
                if ENCODING.contains(&name.as_str())
                    || OFFSETS.contains(&name.as_str())
                    || (parent == Some("frame") && name == "native")
                {
                    self.imports.push((
                        line,
                        format!(
                            "`{name}` is imported as `{}`: use the name itself",
                            r.rename
                        ),
                    ));
                }
                if is_protected_module(&name) {
                    self.imports.push((
                        line,
                        format!(
                            "the module `{name}` is imported as `{}`: the field and encoding \
                             names under it would hide; use `{name}` itself",
                            r.rename
                        ),
                    ));
                }
                if HIDING_MACROS.contains(&name.as_str()) {
                    self.imports.push((
                        line,
                        format!(
                            "the macro `{name}!` is imported as `{}`: a call by the new name \
                             hides it from the macro rule (M7-P5 Codex T5); call `{name}!`",
                            r.rename
                        ),
                    ));
                }
                self.field_import(parent, &name, line);
                if is_feed_binder(&name_of(&r.rename)) {
                    self.feed_binders += 1;
                }
            }
            syn::UseTree::Name(n) => {
                let name = name_of(&n.ident);
                if parent == Some("frame") && name == "native" {
                    self.imports.push((
                        line,
                        "`frame::native` is imported by name: call it `frame::native`".into(),
                    ));
                }
                self.field_import(parent, &name, line);
                // `m::{self}` binds `m`.
                let bound = match parent {
                    Some(p) if name == "self" => p,
                    _ => &name,
                };
                if is_feed_binder(bound) {
                    self.feed_binders += 1;
                }
            }
            syn::UseTree::Glob(_) => {
                if parent == Some("encoding") {
                    self.encoding_globs.push(line);
                }
                if let Some(p) = parent
                    && (FIELDS.iter().any(|(m, _)| *m == p) || p == "frame")
                {
                    self.imports.push((
                        line,
                        format!("a glob import of `{p}` hides the native-word field names"),
                    ));
                }
            }
        }
    }

    fn field_import(&mut self, parent: Option<&str>, name: &str, line: usize) {
        if let Some(p) = parent
            && FIELDS.contains(&(p, name))
        {
            self.imports.push((
                line,
                format!(
                    "`{p}::{name}` is imported by name: name it `{p}::{name}` where it is used"
                ),
            ));
        }
    }

    /// Keeps the inits of `feed_inits` whose path names the `ep9_vm` export (H25 Codex C1; the
    /// two forms of the [`NATIVE_FEED`] doc): each goes to `feeds` and `feed_fields`, so the
    /// offset and the field name pass there. The short form needs the file-scope `use
    /// ep9_vm::layout;` and no other binder of `layout` or [`FEED_CRATE`] in the file (that
    /// import is one binder of `layout`), no inline module around the init (its own scope), and
    /// no `use` item (a glob) or macro call in the function of the init (a block scope).
    fn settle_feeds(&mut self, file: &syn::File) {
        let imports = file.items.iter().filter(|i| is_feed_import(i)).count();
        let alone = imports > 0 && self.feed_binders == imports;
        for (value, field, path) in std::mem::take(&mut self.feed_inits) {
            let in_scope = || {
                innermost(&self.inline_mod_ranges, value.0).is_none()
                    && innermost(&self.items, value.0).is_some_and(|(f, _)| {
                        !self
                            .uses
                            .iter()
                            .chain(&self.macros)
                            .any(|(r, _)| contains(f, r.0))
                    })
            };
            if path == FeedPath::Full || (alone && in_scope()) {
                self.feeds.push((value, ()));
                self.feed_fields.push((field, FeedSite::Init));
            }
        }
    }
}

/// The path form of a field init of the [`FEED_INIT`] field (the caller checks the struct):
/// its whole value is a plain path (no `<T as _>::`, no attribute, no generic argument) of the
/// two segments, after `::ep9_vm::` ([`FeedPath::Full`]) or alone ([`FeedPath::Short`]). Any
/// other value is `None`: `w ^ layout::NATIVE_WORD_OFFSET` (an operator expression), and a
/// path with other segments before the two (`other::layout::..`, `ep9_vm::layout::..` with
/// no leading `::`), so the offset there stays a `hand` finding.
fn feed_path(f: &syn::FieldValue) -> Option<FeedPath> {
    let (_, field, tail) = FEED_INIT;
    let syn::Member::Named(member) = &f.member else {
        return None;
    };
    let syn::Expr::Path(p) = &f.expr else {
        return None;
    };
    let plain = name_of(member) == field
        && f.colon_token.is_some()
        && p.attrs.is_empty()
        && p.qself.is_none()
        && p.path.segments.iter().all(|s| s.arguments.is_none());
    let names: Vec<String> = p.path.segments.iter().map(|s| name_of(&s.ident)).collect();
    let root = p.path.leading_colon.is_some();
    match names.as_slice() {
        [c, rest @ ..] if plain && root && c == FEED_CRATE && *rest == tail => Some(FeedPath::Full),
        rest if plain && !root && *rest == tail => Some(FeedPath::Short),
        _ => None,
    }
}

/// True for the field init of [`CELL_OFFSET_INIT`]: its whole value is the path of 2 segments and the cast.
fn is_cell_offset(f: &syn::FieldValue) -> bool {
    let (_, field, path, ty) = CELL_OFFSET_INIT;
    if let syn::Member::Named(member) = &f.member
        && let syn::Expr::Cast(c) = &f.expr
        && let (syn::Expr::Path(p), syn::Type::Path(t)) = (&*c.expr, &*c.ty)
    {
        let names: Vec<String> = p.path.segments.iter().map(|s| name_of(&s.ident)).collect();
        name_of(member) == field
            && p.attrs.is_empty()
            && p.qself.is_none()
            && p.path.leading_colon.is_none()
            && names == path
            && t.path.is_ident(ty)
    } else {
        false
    }
}

/// True if the field init `f` of the struct `ty` has an [`OPT_WORDS`] form.
fn is_opt_word(ty: &str, f: &syn::FieldValue) -> bool {
    let syn::Member::Named(member) = &f.member else {
        return false;
    };
    let value = match &f.expr {
        syn::Expr::Cast(c) => &*c.expr,
        other => other,
    };
    let syn::Expr::Path(p) = value else {
        return false;
    };
    let names: Vec<String> = p.path.segments.iter().map(|s| name_of(&s.ident)).collect();
    let [module, export] = names.as_slice() else {
        return false;
    };
    let word = (ty, &*name_of(member), &**export);
    f.colon_token.is_some() && p.qself.is_none() && module == "layout" && OPT_WORDS.contains(&word)
}

/// True for the item `use ep9_vm::layout;` (or `use ::ep9_vm::layout;`) outside test code: the
/// import through which the short feed path names the export.
fn is_feed_import(i: &syn::Item) -> bool {
    if let syn::Item::Use(u) = i
        && !is_cfg_test(&u.attrs)
        && let syn::UseTree::Path(p) = &u.tree
        && name_of(&p.ident) == FEED_CRATE
        && let syn::UseTree::Name(n) = &*p.tree
    {
        name_of(&n.ident) == FEED_INIT.2[0]
    } else {
        false
    }
}

/// A name that a feed path could take if an item, a `use` or a generic parameter bound it in
/// the type namespace: the module `layout` of the short form, or the crate [`FEED_CRATE`].
fn is_feed_binder(name: &str) -> bool {
    name == FEED_INIT.2[0] || name == FEED_CRATE
}

/// An identifier's name without the raw prefix (`r#frame` is `frame`) and in NFC form
/// ([`nfc_ascii`]), as Rust resolves it, so a raw name hides nothing from the import and
/// token rules (Codex M5-P3 r3 eng; V11IN-22).
fn name_of(i: &proc_macro2::Ident) -> String {
    i.unraw().to_string().chars().map(nfc_ascii).collect()
}

/// A module whose names the token rules match: a FIELDS module, or `frame` (`frame::native`).
fn is_protected_module(name: &str) -> bool {
    name == "frame" || FIELDS.iter().any(|(m, _)| *m == name)
}

/// A token of the flat stream: an identifier, `::`, or anything else (a group bound too, so a
/// path never joins across a group).
enum Tok {
    Ident(String, Pos),
    Colon2,
    /// `$` (a `macro_rules!` metavariable follows).
    Dollar(Pos),
    /// `!` (after an identifier: a macro call).
    Bang,
    /// `${concat(..)}`: a metavariable expression that joins an identifier.
    Concat(Pos),
    Other,
}

fn flatten(ts: TokenStream, out: &mut Vec<Tok>) {
    let mut it = ts.into_iter().peekable();
    while let Some(t) = it.next() {
        match t {
            TokenTree::Ident(i) => out.push(Tok::Ident(name_of(&i), i.span().start())),
            TokenTree::Punct(p) if p.as_char() == ':' && p.spacing() == Spacing::Joint => {
                if matches!(it.peek(), Some(TokenTree::Punct(q)) if q.as_char() == ':') {
                    it.next();
                    out.push(Tok::Colon2);
                } else {
                    out.push(Tok::Other);
                }
            }
            TokenTree::Punct(p) if p.as_char() == '$' => {
                if let Some(TokenTree::Group(g)) = it.peek()
                    && g.delimiter() == proc_macro2::Delimiter::Brace
                    && matches!(g.stream().into_iter().next(),
                        Some(TokenTree::Ident(i)) if name_of(&i) == "concat")
                {
                    out.push(Tok::Concat(p.span().start()));
                }
                out.push(Tok::Dollar(p.span().start()));
            }
            TokenTree::Punct(p) if p.as_char() == '!' => out.push(Tok::Bang),
            TokenTree::Group(g) => {
                out.push(Tok::Other);
                flatten(g.stream(), out);
                out.push(Tok::Other);
            }
            _ => out.push(Tok::Other),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Encoding,
    Field,
    /// An [`OFFSETS`] name.
    Hand,
    /// The [`FEED_FIELD`] name (a `hand` finding outside its 3 sites).
    FeedField,
    /// A [`HIDING_MACROS`] call, `${concat(..)}` or a `#[path]` module the lint does not scan.
    Macro,
}

/// Words that can stand before `!` and a group without a macro call (`if !(..)`).
const NOT_A_MACRO: &[&str] = &[
    "if", "while", "match", "return", "in", "let", "else", "break",
];

/// A macro call whose arguments hold a protected module and one of its names as two bare
/// identifiers (`rd2!(fun, INFO, c)` with `$m::$f` in the body, `enc!(frame, native, a)`):
/// the macro joins the path, so no token of this file is the path. Each such pair is a hit at
/// the name (V11IN-22, the macro forms). Calls nested in calls and in `macro_rules!` bodies
/// are read too.
fn macro_arg_pairs(ts: TokenStream, hits: &mut Vec<(Kind, String, Pos)>) {
    let tts: Vec<TokenTree> = ts.into_iter().collect();
    for (i, t) in tts.iter().enumerate() {
        let TokenTree::Group(g) = t else { continue };
        let call = i >= 2
            && matches!(&tts[i - 1], TokenTree::Punct(p) if p.as_char() == '!')
            && matches!(&tts[i - 2], TokenTree::Ident(id)
                if !NOT_A_MACRO.contains(&name_of(id).as_str()));
        if call {
            let mut toks = Vec::new();
            flatten(g.stream(), &mut toks);
            let bare: Vec<(&str, Pos)> = toks
                .iter()
                .enumerate()
                .filter_map(|(k, t)| match t {
                    Tok::Ident(n, at)
                        if !(k >= 1 && matches!(toks[k - 1], Tok::Colon2))
                            && !matches!(toks.get(k + 1), Some(Tok::Colon2)) =>
                    {
                        Some((n.as_str(), *at))
                    }
                    _ => None,
                })
                .collect();
            let has = |w: &str| bare.iter().any(|(n, _)| *n == w);
            for (n, at) in &bare {
                let module = FIELDS
                    .iter()
                    .find(|(m, f)| f == n && has(m))
                    .map(|(m, _)| *m);
                if let Some(m) = module {
                    hits.push((Kind::Field, format!("{m}, {n} (macro arguments)"), *at));
                } else if *n == "native" && has("frame") {
                    hits.push((
                        Kind::Encoding,
                        "frame, native (macro arguments)".into(),
                        *at,
                    ));
                }
            }
        }
        macro_arg_pairs(g.stream(), hits);
    }
}

/// Lints one file's source; `rel` is its path from the root, with `/`.
pub(crate) fn lint_source(rel: &str, src: &str, report: &mut Report) -> Result<(), String> {
    let ast = syn::parse_file(src).map_err(|e| {
        let at = e.span().start();
        format!("{rel}:{}:{}: does not parse: {e}", at.line, at.column + 1)
    })?;
    let mut rg = Regions::default();
    rg.visit_file(&ast);
    rg.settle_feeds(&ast);
    let ts: TokenStream = src
        .parse()
        .map_err(|e| format!("{rel}: does not tokenize: {e:?}"))?;
    let mut toks = Vec::new();
    let ts_pairs = ts.clone();
    flatten(ts, &mut toks);

    let mut hits: Vec<(Kind, String, Pos)> = Vec::new();
    let mut extref: Vec<Pos> = Vec::new();
    macro_arg_pairs(ts_pairs, &mut hits);
    for (i, t) in toks.iter().enumerate() {
        if let Tok::Concat(at) = t {
            hits.push((Kind::Macro, "${concat(..)}".into(), *at));
            continue;
        }
        if let (Tok::Ident(name, at), Some(Tok::Bang)) = (t, toks.get(i + 1))
            && HIDING_MACROS.contains(&name.as_str())
        {
            hits.push((Kind::Macro, format!("{name}!"), *at));
            continue;
        }
        // A path that a macro completes: `fun::$f`, `crate::frame::$name` (any protected
        // module, then a metavariable), or `$m::INFO` (a metavariable, then a field const).
        // The lint does not expand macros, so it rejects both forms.
        if let Tok::Dollar(at) = t {
            if i >= 2
                && let (Tok::Ident(head, _), Tok::Colon2) = (&toks[i - 2], &toks[i - 1])
                && is_protected_module(head)
            {
                let kind = if head == "frame" {
                    Kind::Encoding
                } else {
                    Kind::Field
                };
                hits.push((kind, format!("{head}::$.. (a macro-built path)"), *at));
            }
            if let (Some(Tok::Ident(..)), Some(Tok::Colon2), Some(Tok::Ident(c, _))) =
                (toks.get(i + 1), toks.get(i + 2), toks.get(i + 3))
                && FIELDS.iter().any(|(_, f)| f == c)
            {
                hits.push((Kind::Field, format!("$..::{c} (a macro-built path)"), *at));
            }
            continue;
        }
        let Tok::Ident(name, at) = t else { continue };
        if name == "ExternalRef" {
            extref.push(*at);
        }
        if ENCODING.contains(&name.as_str()) {
            hits.push((Kind::Encoding, name.clone(), *at));
            continue;
        }
        if OFFSETS.contains(&name.as_str()) {
            hits.push((Kind::Hand, name.clone(), *at));
            continue;
        }
        if name == FEED_FIELD {
            hits.push((Kind::FeedField, name.clone(), *at));
            continue;
        }
        if i >= 2
            && let (Tok::Ident(head, _), Tok::Colon2) = (&toks[i - 2], &toks[i - 1])
        {
            if head == "frame" && name == "native" {
                hits.push((Kind::Encoding, "frame::native".into(), *at));
            } else if FIELDS.contains(&(head.as_str(), name.as_str())) {
                hits.push((Kind::Field, format!("{head}::{name}"), *at));
            }
        }
    }

    let test_file = is_test_file(rel);
    if !test_file {
        for (line, path, nested) in &rg.path_mods {
            report
                .path_mods
                .push((rel.to_string(), *line, path.clone(), *nested));
        }
    }
    let value_crate = rel.starts_with(VALUE_CRATE);
    let globs = rg.encoding_globs.iter().filter(|_| !value_crate);
    let globs = globs.map(|l| {
        (
            *l,
            "a glob import of `encoding` hides the offset names".into(),
        )
    });
    let imports: Vec<(usize, String)> = rg.imports.iter().cloned().chain(globs).collect();
    for (line, msg) in &imports {
        if !test_file
            && !rg
                .tests
                .iter()
                .any(|(r, _)| r.0.line <= *line && *line <= r.1.line)
        {
            report.findings.push(Finding {
                file: rel.into(),
                line: *line,
                rule: "import",
                msg: msg.clone(),
            });
        }
    }
    for (kind, name, at) in hits {
        if innermost(&rg.uses, at).is_some() {
            continue; // an import: the use sites are checked
        }
        if test_file || innermost(&rg.tests, at).is_some() {
            report.in_tests += 1;
            continue;
        }
        if kind == Kind::Hand && value_crate {
            continue; // the Value encoding itself
        }
        let item = innermost(&rg.items, at).map(|(_, n)| n.clone());
        // `layout.rs` exports at its top level only (M7-P5 Codex T7).
        let layout = rel == LAYOUT_FILE && innermost(&rg.inline_mod_ranges, at).is_none();
        let allowed = |why: &'static str, item: Option<String>, report: &mut Report| {
            report.allowed.push(Allowed {
                file: rel.into(),
                line: at.line,
                name: name.clone(),
                item: item.unwrap_or_else(|| "(file scope)".into()),
                why,
            });
        };
        match kind {
            Kind::Encoding => {
                if rel == FRAME_FILE || rel == TYPE_FILE {
                    allowed("the encoding or the type", item, report);
                } else if let Some(it) = &item
                    && VM_STACK.contains(&(rel, it.as_str()))
                {
                    allowed(WHY_STACK, item, report);
                } else {
                    report.findings.push(Finding {
                        file: rel.into(),
                        line: at.line,
                        rule: "encoding",
                        msg: format!(
                            "`{name}` outside ExternalRef and the VM stack code{}: a heap-cell \
                             word goes through `ExternalRef::new` / `ExternalRef::from_word` (H25)",
                            item.map(|i| format!(" (in `{i}`)")).unwrap_or_default()
                        ),
                    });
                }
            }
            Kind::Hand => {
                if rel == FRAME_FILE || rel == TYPE_FILE || layout {
                    allowed("the encoding, the type or the layout export", item, report);
                } else if let Some(it) = &item
                    && DOUBLE_VALUE.contains(&(rel, it.as_str()))
                {
                    allowed(WHY_DOUBLE, item, report);
                } else if let Some(it) = &item
                    && NATIVE_FEED.contains(&(rel, it.as_str()))
                    && innermost(&rg.feeds, at).is_some()
                {
                    allowed(WHY_FEED, item, report);
                } else {
                    report.findings.push(Finding {
                        file: rel.into(),
                        line: at.line,
                        rule: "hand",
                        msg: format!(
                            "`{name}` outside the encoding and ExternalRef{}: a native word is \
                             made by `ExternalRef::new` and decoded by `ExternalRef::get` or \
                             `ExternalRef::addr` (H25), never by hand",
                            item.map(|i| format!(" (in `{i}`)")).unwrap_or_default()
                        ),
                    });
                }
            }
            Kind::FeedField => {
                let site = innermost(&rg.feed_fields, at).map(|(_, s)| *s);
                let feed_fn = item
                    .as_ref()
                    .is_some_and(|it| NATIVE_FEED.contains(&(rel, it.as_str())));
                match site {
                    Some(FeedSite::Def) if rel == FEED_FIELD_DEF => {
                        allowed(WHY_FIELD_DEF, Some(FEED_INIT.0.into()), report)
                    }
                    Some(FeedSite::Init) if feed_fn => allowed(WHY_FEED, item, report),
                    _ if item
                        .as_ref()
                        .is_some_and(|it| OPT_FIELD.contains(&(rel, it.as_str()))) =>
                    {
                        allowed(WHY_OPT, item, report)
                    }
                    Some(FeedSite::Read) if rel.starts_with(FEED_READ.0) => {
                        allowed(WHY_READ, item, report)
                    }
                    _ => report.findings.push(Finding {
                        file: rel.into(),
                        line: at.line,
                        rule: "hand",
                        msg: format!(
                            "`{name}` (the `VmLayout` field that carries the offset) outside its \
                             definition, the feed init and the offset argument of \
                             `untag_native`{}: a read of it is the offset by another name, so a \
                             decode with it is by hand (H25); pass it to `Ops::untag_native`",
                            item.map(|i| format!(" (in `{i}`)")).unwrap_or_default()
                        ),
                    }),
                }
            }
            Kind::Macro => {
                report.findings.push(Finding {
                    file: rel.into(),
                    line: at.line,
                    rule: "macro",
                    msg: format!(
                        "`{name}` builds or hides a name, so the token rules cannot see what it \
                         reads: write the path in this file (V11IN-22)"
                    ),
                });
            }
            Kind::Field => {
                // An export is a const or static at the file scope of `layout.rs`; a function
                // or method body that reads or writes the field is not one (H25:55; M7-P5
                // Codex R3 finding 3).
                if layout && item.is_none() {
                    allowed("the layout export", item, report);
                    continue;
                }
                if let Some(it) = &item
                    && CELL_OFFSET.contains(&(rel, it.as_str()))
                    && innermost(&rg.cell_offsets, at).is_some()
                {
                    allowed(WHY_CELL, item, report);
                    continue;
                }
                if rel == UNIT_KEY.0 && innermost(&rg.keys, at).is_some() {
                    allowed(WHY_KEY, item, report);
                    continue;
                }
                let feed_fn = item
                    .as_ref()
                    .is_some_and(|it| NATIVE_FEED.contains(&(rel, it.as_str())));
                if feed_fn && innermost(&rg.opt_words, at).is_some() {
                    allowed(WHY_WORD, item, report);
                    continue;
                }
                let ok = innermost(&rg.stmts, at)
                    .is_some_and(|(r, _)| extref.iter().any(|p| contains(r, *p)));
                if !ok {
                    report.findings.push(Finding {
                        file: rel.into(),
                        line: at.line,
                        rule: "field",
                        msg: format!(
                            "`{name}` holds a native word, but this statement does not go \
                             through ExternalRef: read it with `ExternalRef::from_word`, write \
                             it from `ExternalRef::new(..).to_word()` (no bare u64 copy, H25-Q2)"
                        ),
                    });
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Finding, Report, VM_STACK, lint_source};

    /// The findings of one fixture, as (line, rule).
    fn lint(rel: &str, src: &str) -> (Vec<(usize, &'static str)>, Report) {
        let mut r = Report::default();
        lint_source(rel, src, &mut r).expect("fixture parses");
        r.findings.sort();
        let f = r
            .findings
            .iter()
            .map(|f: &Finding| (f.line, f.rule))
            .collect();
        (f, r)
    }

    /// The allowed uses of one fixture, as `line: name in item (why)` (the `-v` form).
    fn uses(rel: &str, src: &str) -> Vec<String> {
        let r = lint(rel, src).1;
        r.allowed
            .iter()
            .map(|a| format!("{}: `{}` in {} ({})", a.line, a.name, a.item, a.why))
            .collect()
    }

    const VM: &str = "crates/ep9_vm/src/fixture.rs";

    #[test]
    fn a_bare_native_of_store_fails() {
        let src =
            "fn make(c: CellPtr, fi: &FunctionInfo) {\n    init(c, fv::INFO, native_of(fi));\n}\n";
        let (f, _) = lint(VM, src);
        // Line 2: the encoding call, and the field written from a bare word.
        assert_eq!(f, [(2, "encoding"), (2, "field")]);
    }

    #[test]
    fn a_bare_native_ptr_read_fails_in_every_form() {
        let src = "\
fn a(f: u64) -> &'static FunctionInfo {
    unsafe { &*native_ptr::<FunctionInfo>(w(f)) }
}
fn b(w: u64) -> *mut u8 {
    crate::frame::native_ptr(w)
}
fn c(w: u64) -> usize {
    frame::native_addr(w) + frame::native(8) as usize
}
";
        let (f, _) = lint(VM, src);
        assert_eq!(
            f,
            [
                (2, "encoding"),
                (5, "encoding"),
                (8, "encoding"),
                (8, "encoding")
            ]
        );
    }

    #[test]
    fn a_copied_native_word_fails() {
        // The FEEDBACK Call key half once copied the FUNCTION +24 word (MC-w13-1): no
        // encoding call, only a field read whose word is stored elsewhere.
        let src = "\
fn target_key(callee: u64) -> u64 {
    word(callee, object::fun::INFO).bits()
}
fn copy(v: u64, f: u64) {
    let w = rd(cell(f), fun::INFO);
    init(cell(v), 8, w);
    init(cell(v), fv::INFO, rd(cell(f), fun::INFO));
}
";
        let (f, _) = lint(VM, src);
        assert_eq!(f, [(2, "field"), (5, "field"), (7, "field"), (7, "field")]);
    }

    #[test]
    fn the_external_ref_forms_pass() {
        let src = "\
fn make(c: CellPtr, fi: &FunctionInfo, m: u64, lu: &LoadedUnit) {
    init(c, fv::INFO, ExternalRef::new(fi).to_word());
    object::record_set(rt, m, modf::UNIT, ExternalRef::new(lu).to_word());
}
fn read(f: u64) -> &'static FunctionInfo {
    unsafe { &*ExternalRef::<FunctionInfo>::from_word(rd(cell(f), fun::INFO)).get() }
}
fn key(callee: u64) -> u64 {
    crate::external_ref::ExternalRef::new(object::function_info(callee)).to_word()
}
";
        let (f, r) = lint(VM, src);
        assert_eq!(f, []);
        assert!(r.allowed.is_empty());
    }

    #[test]
    fn test_code_and_doc_text_are_not_findings() {
        let src = "\
/// `native_of(p)` and `fun::INFO` in a doc comment are text.
fn f() {}
// native_ptr in a comment.
#[cfg(test)]
mod tests {
    fn t() { let w = native_of(&1u8); init(c, fun::INFO, w); }
}
";
        let (f, r) = lint(VM, src);
        assert_eq!(f, []);
        assert_eq!(r.in_tests, 2);
        let (f, r) = lint(
            "crates/ep9_vm/src/tests/x.rs",
            "fn t() { native_of(&1u8); }",
        );
        assert_eq!((f, r.in_tests), (vec![], 1));
    }

    #[test]
    fn the_vm_stack_list_names_functions_of_one_file() {
        let src = "\
pub(crate) unsafe fn push_frame(fp: *mut u64, fi: *const FunctionInfo) {
    *fp.offset(slot::FUNCTION_INFO) = native_of(fi);
}
fn other(fp: *mut u64, fi: *const FunctionInfo) {
    *fp.offset(slot::FUNCTION_INFO) = native_of(fi);
}
";
        let (f, r) = lint("crates/ep9_vm/src/call.rs", src);
        assert_eq!(f, [(5, "encoding")]);
        assert_eq!(r.allowed.len(), 1);
        assert_eq!(
            (r.allowed[0].line, r.allowed[0].item.as_str()),
            (2, "push_frame")
        );
        // The same function in another file is not on the list.
        let (f, _) = lint(VM, src);
        assert_eq!(f, [(2, "encoding"), (5, "encoding")]);
    }

    #[test]
    fn macro_bodies_and_imports_are_checked() {
        let src = "\
use crate::frame::{native_of, native_ptr as np};
use crate::object::fun::INFO;
use crate::object::{fun, fv::*};
macro_rules! sneak {
    ($w:expr) => { crate::frame::native_ptr::<u8>($w) };
}
";
        let (f, _) = lint(VM, src);
        assert_eq!(
            f,
            [(1, "import"), (2, "import"), (3, "import"), (5, "encoding")]
        );
    }

    /// Codex M5-P3 r1: module aliases, `frame::native` by name, globs, macro-built paths and
    /// production cfgs that name `test` each hid a native word.
    #[test]
    fn aliases_macro_paths_and_production_cfgs_fail() {
        let alias = "\
use crate::object::fun as fields;
mod m { pub use crate::object::fun as f; }
use crate::frame as encoding;
use crate::layout::*;
use crate::frame::native;
use crate::frame::*;
";
        let (f, _) = lint(VM, alias);
        assert_eq!(
            f,
            [
                (1, "import"),
                (2, "import"),
                (3, "import"),
                (4, "import"),
                (5, "import"),
                (6, "import")
            ]
        );
        let mac = "\
macro_rules! read_word { ($v:expr, $f:ident) => { rd(cell($v), fun::$f) }; }
macro_rules! enc { ($n:ident, $p:expr) => { crate::frame::$n($p) }; }
macro_rules! rd_mod { ($m:ident, $c:expr) => { rd($c, $m::INFO) }; }
";
        let (f, _) = lint(VM, mac);
        assert_eq!(f, [(1, "field"), (2, "encoding"), (3, "field")]);
        let cfg = "\
#[cfg(any(test, target_pointer_width = \"64\"))]
fn a(c: CellPtr, fi: &FunctionInfo) { init(c, fun::INFO, native_of(fi)); }
#[cfg(feature = \"test-hooks\")]
fn b(c: CellPtr, fi: &FunctionInfo) { init(c, fun::INFO, native_of(fi)); }
#[cfg(all(test, not(miri)))]
fn c(c: CellPtr, fi: &FunctionInfo) { init(c, fun::INFO, native_of(fi)); }
#[cfg(any(test, all(test, unix)))]
fn d(c: CellPtr, fi: &FunctionInfo) { init(c, fun::INFO, native_of(fi)); }
";
        let (f, r) = lint(VM, cfg);
        assert_eq!(
            f,
            [(2, "encoding"), (2, "field"), (4, "encoding"), (4, "field")]
        );
        assert_eq!(r.in_tests, 4);
    }

    /// Codex M5-P3 r2 eng: `self as x` in a group renames the parent module, so `x::native`
    /// and `x::INFO` hid from the encoding and field rules. A bare `{self}` keeps the name.
    #[test]
    fn self_aliases_of_protected_modules_fail() {
        let src = "\
use crate::frame::{self as enc, UNDEFINED};
fn a(addr: usize) -> u64 { enc::native(addr) }
use crate::object::fun::{self as f, CONTEXT};
fn b(c: CellPtr) -> u64 { rd(c, f::INFO) }
use crate::layout::{self as l};
use crate::frame::{self};
use crate::object::{self as o};
";
        let (f, _) = lint(VM, src);
        assert_eq!(f, [(1, "import"), (3, "import"), (5, "import")]);
    }

    /// Codex M5-P3 r3 eng: a raw identifier (`r#frame`, `r#fun`) kept its `r#` in the names
    /// the rules compare, so a raw module, field or encoding name hid from them.
    #[test]
    fn raw_identifiers_are_their_plain_names() {
        let src = "\
use crate::r#frame::{self as enc};
fn a(addr: usize) -> u64 { enc::native(addr) }
use crate::object::r#fun::{self as fields};
fn b(c: CellPtr) -> u64 { rd(c, fields::INFO) }
use crate::r#frame::r#native_of as nw;
fn c(c: CellPtr, fi: &FunctionInfo) { init(c, r#fun::r#INFO, r#native_of(fi)); }
fn d(addr: usize) -> u64 { r#frame::r#native(addr) }
use crate::object::r#fun::r#INFO;
";
        let (f, _) = lint(VM, src);
        assert_eq!(
            f,
            [
                (1, "import"),
                (3, "import"),
                (5, "import"),
                (6, "encoding"),
                (6, "field"),
                (7, "encoding"),
                (8, "import")
            ]
        );
    }

    #[test]
    fn the_type_frame_and_layout_files_are_allowed() {
        let ty = "fn new(p: *const T) -> u64 { crate::frame::native_of(p) }";
        assert_eq!(lint("crates/ep9_vm/src/external_ref.rs", ty).0, []);
        let fr = "pub fn native_ptr<T>(b: u64) -> *mut T { with(native_addr(b)) }";
        assert_eq!(lint("crates/ep9_vm/src/frame.rs", fr).0, []);
        let lay = "pub const FUNCTION_INFO: usize = fun::INFO;";
        assert_eq!(lint("crates/ep9_vm/src/layout.rs", lay).0, []);
        // The same export anywhere else names a field outside ExternalRef.
        assert_eq!(lint(VM, lay).0, [(1, "field")]);
    }

    /// M5-P3 reviewer A F3: a native word decoded (or made) by hand with the offset, the form
    /// `facts_export.rs` used for the FEEDBACK Call key half (reviewer A's fixture extref-fx);
    /// an import that hides the offset names. The encoding files, the Value crate and the
    /// double-Value functions keep the offset.
    #[test]
    fn a_hand_made_or_decoded_native_word_fails() {
        let src = "\
use ep9_value::encoding::DOUBLE_ENCODE_OFFSET;
fn native_address(w: u64) -> Option<usize> {
    let addr = w.checked_sub(DOUBLE_ENCODE_OFFSET)?;
    (addr < 1 << 49).then_some(addr as usize)
}
fn info(w: u64) -> *const FunctionInfo {
    (w - crate::layout::NATIVE_WORD_OFFSET) as usize as *const FunctionInfo
}
fn word(a: usize) -> u64 { a as u64 + ep9_value::encoding::DOUBLE_ENCODE_OFFSET }
use ep9_value::encoding::DOUBLE_ENCODE_OFFSET as OFF;
use ep9_value::encoding::*;
";
        let (f, _) = lint("crates/ep9_vm/src/facts_export.rs", src);
        assert_eq!(
            f,
            [
                (3, "hand"),
                (7, "hand"),
                (9, "hand"),
                (10, "import"),
                (11, "import")
            ]
        );
        let ok = "pub fn native(a: usize) -> u64 { a as u64 + DOUBLE_ENCODE_OFFSET }";
        assert_eq!(lint("crates/ep9_vm/src/frame.rs", ok).0, []);
        assert_eq!(lint("crates/ep9_vm/src/external_ref.rs", ok).0, []);
        let lay = "pub const NATIVE_WORD_OFFSET: u64 = ep9_value::encoding::DOUBLE_ENCODE_OFFSET;";
        assert_eq!(lint("crates/ep9_vm/src/layout.rs", lay).0, []);
        let (f, r) = lint(
            "crates/ep9_value/src/value.rs",
            "use encoding::*;\n".to_owned().as_str(),
        );
        assert_eq!((f, r.allowed.len()), (vec![], 0));
        let (f, r) = lint("crates/ep9_value/src/value.rs", ok);
        assert_eq!((f, r.allowed.len()), (vec![], 0));
        let dbl =
            "fn number(b: u64) -> f64 { f64::from_bits(b.wrapping_sub(DOUBLE_ENCODE_OFFSET)) }";
        let (f, r) = lint("crates/ep9_vm/src/interp/ops.rs", dbl);
        assert_eq!((f, r.allowed[0].why), (vec![], "double Value"));
        // The same function in another file is not on the list.
        assert_eq!(lint(VM, dbl).0, [(1, "hand")]);
    }

    #[test]
    fn a_file_that_does_not_parse_is_an_error() {
        let mut r = Report::default();
        let e = lint_source(VM, "fn (", &mut r).unwrap_err();
        assert!(e.starts_with("crates/ep9_vm/src/fixture.rs:1:"), "{e}");
    }

    /// H25 Rules (the T1 feed note of the inventory check): the T1 layout feed hands the
    /// offset to the translator in one field init, and only that passes. Its neighbours fail:
    /// the same init in another file or another function, any other use of the offset in the
    /// feed function, the other offset name, another field, and the renamed import (the 2
    /// findings of the push gate at e01953ef).
    #[test]
    fn the_native_code_feed_passes_and_its_neighbours_fail() {
        const T1: &str = "crates/ep9_tier/src/facts.rs";
        const INIT: &str = "native_word_offset: layout::NATIVE_WORD_OFFSET,";
        let feed = "\
use ep9_vm::layout;
pub(crate) fn layout() -> VmLayout {
    VmLayout {
        fp_function_info: layout::FP_FUNCTION_INFO as i32,
        native_word_offset: layout::NATIVE_WORD_OFFSET,
        fi_code: layout::FI_CODE as u32,
    }
}
";
        assert_eq!(lint(T1, feed).0, []);
        // The field of the init and the offset (H25 R2 F1: the field name is checked too).
        assert_eq!(
            uses(T1, feed),
            [
                "5: `native_word_offset` in layout (native-code feed)",
                "5: `NATIVE_WORD_OFFSET` in layout (native-code feed)"
            ]
        );
        // The full path of the export, from the crate root (`::`), is the same form.
        let full = feed.replace(
            INIT,
            "native_word_offset: ::ep9_vm::layout::NATIVE_WORD_OFFSET,",
        );
        assert_eq!(lint(T1, &full).0, []);
        // The same function in another file, and another function of the file: the field
        // name and the offset are each a finding.
        let two = [(5, "hand"), (5, "hand")];
        assert_eq!(lint("crates/ep9_tier/src/vm.rs", feed).0, two);
        assert_eq!(lint("crates/ep9_baseline/src/request.rs", feed).0, two);
        let other = feed.replace("fn layout()", "fn layout2()");
        assert_eq!(lint(T1, &other).0, two);
        // In the feed function, every form that is not the bare field init (the field name
        // is a finding too, except in the `hole:` form).
        for bad in [
            "native_word_offset: w ^ layout::NATIVE_WORD_OFFSET,",
            "native_word_offset: layout::NATIVE_WORD_OFFSET - 1,",
            "native_word_offset: (w - layout::NATIVE_WORD_OFFSET) as u64,",
            "native_word_offset: { let a = w - layout::NATIVE_WORD_OFFSET; a },",
            "native_word_offset: ep9_value::encoding::DOUBLE_ENCODE_OFFSET,",
            "native_word_offset: NATIVE_WORD_OFFSET,",
            "native_word_offset: decode(layout::NATIVE_WORD_OFFSET),",
            "hole: layout::NATIVE_WORD_OFFSET,",
            "native_word_offset: layout::NATIVE_WORD_OFFSET::<u64>,",
        ] {
            let src = feed.replace(INIT, bad);
            let want = if bad.starts_with("hole") {
                &two[..1]
            } else {
                &two[..]
            };
            assert_eq!(lint(T1, &src).0, want, "{bad}");
        }
        // The same init in a literal of another struct.
        let other = feed.replace("    VmLayout {", "    Other {");
        assert_eq!(lint(T1, &other).0, two);
        let stmt = feed.replace(
            "    VmLayout {",
            "    let a = w - layout::NATIVE_WORD_OFFSET;\n    VmLayout {",
        );
        assert_eq!(lint(T1, &stmt).0, [(3, "hand")]);
        // The push gate at e01953ef: the renamed module (H25 import rule), and the offset
        // under the alias.
        let alias = feed
            .replace("use ep9_vm::layout;", "use ep9_vm::layout as l;")
            .replace("layout::", "l::");
        assert_eq!(
            lint(T1, &alias).0,
            [(1, "import"), (5, "hand"), (5, "hand")]
        );
        // Test code is not a finding, as everywhere: a hand decode there counts as test code.
        let test = format!(
            "#[cfg(test)]\nmod tests {{\n{}}}\n",
            feed.replace(INIT, "native_word_offset: w ^ layout::NATIVE_WORD_OFFSET,")
        );
        let (f, r) = lint(T1, &test);
        assert_eq!((f, r.in_tests, r.allowed.len()), (vec![], 2, 0));
    }

    /// The 3 sites of the field `VmLayout.native_word_offset`, as the tree has them: its
    /// definition (`ep9_baseline` `request.rs`), the 2 reads that are the offset argument of
    /// `untag_native` (`templates/mod.rs`: `code_of` and the `DataReg::Vector` arm of
    /// `enter_seam`), and the feed init (`ep9_tier` `t1.rs` `layout`).
    const REQUEST: &str = "crates/ep9_baseline/src/request.rs";
    const TEMPLATES: &str = "crates/ep9_baseline/src/templates/mod.rs";
    const T1_RS: &str = "crates/ep9_tier/src/facts.rs";
    const FIELD_DEF: &str = "\
/// The VM facts that T1 text bakes in.
pub struct VmLayout {
    /// The offset of a native word (`address + offset`; 2^49).
    pub native_word_offset: u64,
    /// The table entries.
    pub rt: RtEntries,
}
";
    const FIELD_READS: &str = "\
impl<'r, 'a> Emitter<'r, 'a> {
    /// `dst = FunctionInfo.code` of the frame (the native word of header slot -4).
    fn code_of(&mut self, dst: R) -> OpResult {
        let l = self.req.layout;
        self.ops.ld(dst, Base::Fp, i64::from(l.fp_function_info))?;
        self.ops.untag_native(dst, l.native_word_offset)?;
        self.ops.ld(dst, Base::R(dst), i64::from(l.fi_code))
    }
    fn enter_seam(&mut self) -> Result<(), Refusal> {
        let l = self.req.layout;
        match self.req.data {
            DataReg::Vector => {
                self.ops
                    .ld(R::T0, Base::Fp, i64::from(l.fp_function_info))?;
                self.ops.untag_native(R::T0, l.native_word_offset)?;
                self.ops.ld_data(Base::R(R::T0), i64::from(l.fi_vector))?;
            }
            DataReg::UnitRw { slot } => {
                self.ops.ld_data(Base::Cx, i64::from(l.cx_unit_data))?;
            }
        }
        Ok(())
    }
}
";
    const FIELD_FEED: &str = "\
use ep9_vm::layout;
pub(crate) fn layout() -> VmLayout {
    VmLayout {
        fi_code: layout::FI_CODE as u32,
        native_word_offset: layout::NATIVE_WORD_OFFSET,
    }
}
";

    /// H25 R2 F1: the field `VmLayout.native_word_offset` carries the offset into native
    /// code, so a read of it is the offset by another name. R2's inputs a, d and d2 (a hand
    /// decode through the field: in the feed function, in another `ep9_tier` file, in
    /// `ep9_baseline`) gave 0 findings at 32c9508d; each is a `hand` finding, and so are its
    /// neighbours. The 3 sites where the name passes are allowed uses that `-v` prints.
    #[test]
    fn the_feed_field_is_a_hand_name_outside_its_three_sites() {
        let a = "\
use ep9_vm::layout;
pub(crate) fn layout() -> VmLayout {
    let v = VmLayout { native_word_offset: layout::NATIVE_WORD_OFFSET, ..base() };
    let info = w ^ v.native_word_offset;
    v
}
";
        let d = "\
fn info_of(w: u64) -> *const FunctionInfo {
    (w ^ crate::t1::layout().native_word_offset) as *const FunctionInfo
}
";
        let d2 = "\
fn info_of(req: &CompileRequest, w: u64) -> u64 {
    w ^ req.layout.native_word_offset
}
";
        let r2: [Vec<(usize, &str)>; 3] = [
            lint(T1_RS, a).0,
            lint("crates/ep9_tier/src/exec.rs", d).0,
            lint(TEMPLATES, d2).0,
        ];
        assert_eq!(
            r2,
            [vec![(4, "hand")], vec![(2, "hand")], vec![(2, "hand")]]
        );
        // In `a` the feed init itself still passes: its field name and the offset.
        assert_eq!(uses(T1_RS, a).len(), 2);
        // R2 probe k (a shorthand init from a local of the field's name) and probe b (a
        // local struct named `VmLayout`, R2 N2): the name outside the 3 sites.
        let k = "\
use ep9_vm::layout;
pub(crate) fn layout() -> VmLayout {
    let native_word_offset = layout::NATIVE_WORD_OFFSET;
    VmLayout { native_word_offset }
}
";
        assert_eq!(lint(T1_RS, k).0, [(3, "hand"), (3, "hand"), (4, "hand")]);
        let b = "\
use ep9_vm::layout;
pub(crate) fn layout() -> u64 {
    struct VmLayout { native_word_offset: u64 }
    let off = VmLayout { native_word_offset: layout::NATIVE_WORD_OFFSET }.native_word_offset;
    w ^ off
}
";
        assert_eq!(lint(T1_RS, b).0, [(3, "hand"), (4, "hand")]);
        // The reads: only the whole offset argument of a method call `untag_native(r, ..)`.
        const READ: &str = "self.ops.untag_native(dst, l.native_word_offset)?;";
        for bad in [
            "self.ops.untag_native(dst, l.native_word_offset ^ 1)?;",
            "self.ops.untag_native(dst, (l.native_word_offset))?;",
            "self.ops.untag_native(l.native_word_offset, dst)?;",
            "untag_native(dst, l.native_word_offset)?;",
            "self.ops.mov_imm(dst, l.native_word_offset)?;",
            "let VmLayout { native_word_offset, .. } = l;",
            "let m = VmLayout { native_word_offset: 0, ..l };",
            "let native_word_offset = 1;",
        ] {
            let src = FIELD_READS.replace(READ, bad);
            assert_eq!(lint(TEMPLATES, &src).0, [(6, "hand")], "{bad}");
        }
        // The same reads outside `ep9_baseline`.
        let tier = "crates/ep9_tier/src/exec.rs";
        assert_eq!(lint(tier, FIELD_READS).0, [(6, "hand"), (15, "hand")]);
        // The definition: in another struct of the file, or in another file.
        let other = FIELD_DEF.replace("struct VmLayout", "struct Other");
        assert_eq!(lint(REQUEST, &other).0, [(4, "hand")]);
        assert_eq!(lint(T1_RS, FIELD_DEF).0, [(4, "hand")]);
        assert_eq!(
            lint("crates/ep9_baseline/src/lib.rs", FIELD_DEF).0,
            [(4, "hand")]
        );
        // The 3 sites: each is an allowed use (the control test: no finding).
        assert_eq!(
            uses(REQUEST, FIELD_DEF),
            ["4: `native_word_offset` in VmLayout (feed field definition)"]
        );
        assert_eq!(
            uses(TEMPLATES, FIELD_READS),
            [
                "6: `native_word_offset` in code_of (untag_native argument)",
                "15: `native_word_offset` in enter_seam (untag_native argument)"
            ]
        );
        assert_eq!(
            uses(T1_RS, FIELD_FEED),
            [
                "5: `native_word_offset` in layout (native-code feed)",
                "5: `NATIVE_WORD_OFFSET` in layout (native-code feed)"
            ]
        );
    }

    /// The control of F1: the 3 sites of the field name give no finding, before the field
    /// rule and with it.
    #[test]
    fn the_feed_field_sites_give_no_finding() {
        assert_eq!(lint(REQUEST, FIELD_DEF).0, []);
        assert_eq!(lint(TEMPLATES, FIELD_READS).0, []);
        assert_eq!(lint(T1_RS, FIELD_FEED).0, []);
    }

    /// A local module whose `NATIVE_WORD_OFFSET` is a renamed zero (H25 Codex C1).
    const ZERO: &str = "\
mod other {
    pub mod layout {
        pub const ZERO: u64 = 0;
        pub use self::ZERO as NATIVE_WORD_OFFSET;
    }
}
";

    /// H25 Codex C1 (review-mxqd65gm-ot1f30): the path of the feed init must name the `ep9_vm`
    /// export. Any path that ended in `layout::NATIVE_WORD_OFFSET` passed, so Codex's
    /// `other::layout` (the [`ZERO`] module) gave 0 findings, and both emitters would then
    /// decode by a zero. Each input below names a constant that rustc may take from somewhere
    /// else: a path with the same last two segments, `ep9_vm::` with no leading `::` (a local
    /// `mod ep9_vm` or a glob import takes it), and the short form where rustc finds another
    /// `layout` or `ep9_vm` first: another item or generic parameter of that name, a `use`
    /// (a glob) or a macro call in the function, an inline module around it, or no
    /// file-scope `use ep9_vm::layout;`. Each gives the 2 `hand` findings of the init line.
    #[test]
    fn the_feed_path_is_the_ep9_vm_export() {
        const INIT: &str = "native_word_offset: layout::NATIVE_WORD_OFFSET,";
        let init = |path: &str| format!("native_word_offset: {path}::NATIVE_WORD_OFFSET,");
        let two = [(5, "hand"), (5, "hand")];
        // Codex's input: the init names `other::layout`, whose offset is 0.
        let codex = FIELD_FEED.replace(INIT, &init("other::layout")) + ZERO;
        assert_eq!(lint(T1_RS, &codex).0, two, "Codex C1");
        for path in [
            "crate::other::layout",
            "super::layout",
            "self::layout",
            "ep9_baseline::layout",
            "ep9_vm::layout",
        ] {
            let src = FIELD_FEED.replace(INIT, &init(path)) + ZERO;
            assert_eq!(lint(T1_RS, &src).0, two, "{path}");
        }
        // Another `ep9_vm` in the file: `use ep9_vm::layout;` takes the local one.
        for item in ["mod ep9_vm {}\n", "extern crate ep9_baseline as ep9_vm;\n"] {
            assert_eq!(lint(T1_RS, &format!("{FIELD_FEED}{item}")).0, two, "{item}");
        }
        // A block item, a glob or a macro call in the function: the block scope comes
        // before the file scope.
        for inner in [
            "    mod layout { pub use crate::ZERO as NATIVE_WORD_OFFSET; }\n",
            "    struct layout;\n",
            "    type layout = other::Zero;\n",
            "    use other::*;\n",
            "    zero_layout!();\n",
        ] {
            let src = FIELD_FEED.replace("    VmLayout {", &format!("{inner}    VmLayout {{"));
            assert_eq!(lint(T1_RS, &src).0, [(6, "hand"), (6, "hand")], "{inner}");
        }
        // A generic type parameter of the name.
        let generic = FIELD_FEED.replace("fn layout()", "fn layout<layout: Offsets>()");
        assert_eq!(lint(T1_RS, &generic).0, two, "generic");
        // An inline module around the function: its own scope, here with a glob.
        let inline = FIELD_FEED.replace(
            "pub(crate) fn layout()",
            "mod inner {\n    use super::other::*;\npub(crate) fn layout()",
        ) + "}\n";
        assert_eq!(lint(T1_RS, &inline).0, [(7, "hand"), (7, "hand")], "inline");
        // No file-scope import: `layout` is not the `ep9_vm` module.
        let no_use = FIELD_FEED.replace("use ep9_vm::layout;\n", "");
        assert_eq!(
            lint(T1_RS, &no_use).0,
            [(4, "hand"), (4, "hand")],
            "no import"
        );
    }

    /// The control of C1: the tree's form (`layout::NATIVE_WORD_OFFSET` through the file's
    /// `use ep9_vm::layout;`), and the full path from the crate root, which nothing in the
    /// file can take (also with the [`ZERO`] module and a local `mod ep9_vm`): each gives 0
    /// findings and the 2 allowed uses of the init (its field name and the offset).
    #[test]
    fn the_ep9_vm_feed_paths_pass() {
        const INIT: &str = "native_word_offset: layout::NATIVE_WORD_OFFSET,";
        const FULL: &str = "native_word_offset: ::ep9_vm::layout::NATIVE_WORD_OFFSET,";
        let full = FIELD_FEED.replace(INIT, FULL);
        let alone = full.replace("use ep9_vm::layout;\n", "");
        let local = format!("{full}{ZERO}mod ep9_vm {{}}\n");
        for src in [FIELD_FEED, full.as_str(), alone.as_str(), local.as_str()] {
            let got = (lint(T1_RS, src).0, uses(T1_RS, src).len());
            assert_eq!(got, (vec![], 2), "{src}");
        }
    }

    /// The feed list is the one site that H25 names (Rules, the T1 feed note): a second
    /// entry is an H25 change first, then this test.
    #[test]
    fn the_native_feed_list_is_the_two_h25_sites() {
        assert_eq!(
            super::NATIVE_FEED,
            [
                ("crates/ep9_tier/src/facts.rs", "layout"),
                ("crates/ep9_tier/src/t2_facts.rs", "layout")
            ]
        );
        assert_eq!(super::OPT_FIELD.len(), 2);
    }

    /// The offset of a native word of a cell passes at one place in one form (H25, the cell offset of the
    /// optimizer): another file, function, struct or field, another word, and each other use fail.
    #[test]
    fn the_cell_offset_passes_and_its_neighbours_fail() {
        const T2: &str = "crates/ep9_tier/src/t2_facts.rs";
        const INIT: &str = "function_info: layout::FUNCTION_INFO as u32,";
        let good = "\
use ep9_vm::layout;
pub(crate) fn layout() -> ObjectFacts {
    ObjectFacts {
        function_context: layout::FUNCTION_CONTEXT as u32,
        function_info: layout::FUNCTION_INFO as u32,
    }
}
";
        assert_eq!(lint(T2, good).0, []);
        assert_eq!(
            uses(T2, good),
            ["5: `layout::FUNCTION_INFO` in layout (cell offset for optimized code)"]
        );
        let one = [(5, "field")];
        assert_eq!(lint("crates/ep9_tier/src/facts.rs", good).0, one);
        assert_eq!(lint("crates/ep9_opt/src/request.rs", good).0, one);
        for (a, b) in [
            ("fn layout()", "fn other()"),
            ("    ObjectFacts {", "    FrameFacts {"),
            (INIT, "function_context: layout::FUNCTION_INFO as u32,"),
            (INIT, "function_info: layout::FEEDBACK_INFO as u32,"),
            (INIT, "function_info: layout::FUNCTION_INFO as u64,"),
            (INIT, "function_info: (layout::FUNCTION_INFO + 8) as u32,"),
            (INIT, "function_info: rd(c, layout::FUNCTION_INFO) as u32,"),
            (INIT, "function_info: { rd(c, layout::FUNCTION_INFO) },"),
        ] {
            let src = good.replacen(a, b, 1);
            assert_ne!(src, good, "{a}");
            assert_eq!(lint(T2, &src).0, one, "{b}");
        }
        let read = good.replace(
            "    ObjectFacts {",
            "    let w = rd(c, layout::FUNCTION_INFO);\n    ObjectFacts {",
        );
        assert_eq!(lint(T2, &read).0, [(3, "field")]);
    }

    /// Another entry is an H25 change first, then this test.
    #[test]
    fn the_cell_offset_list_is_the_one_h25_site() {
        assert_eq!(
            super::CELL_OFFSET,
            [("crates/ep9_tier/src/t2_facts.rs", "layout")]
        );
    }

    /// The offset of a native-word field passes only as the whole value of its field in the second feed.
    #[test]
    fn the_word_offsets_of_the_optimizer() {
        let text = |body: &str| format!("use ep9_vm::layout;\nfn layout() {{\n    {body};\n}}\n");
        let feed = "crates/ep9_tier/src/t2_facts.rs";
        for (rel, body, good) in [
            (feed, "ViewFacts { data: layout::VIEW_DATA }", true),
            (
                feed,
                "GetterFacts { info: layout::FUNCTION_INFO as u32 }",
                true,
            ),
            (feed, "ViewFacts { length: layout::VIEW_DATA }", false),
            (feed, "ViewFacts { data: rd(c, layout::VIEW_DATA) }", false),
            (feed, "GetterFacts { info: layout::FEEDBACK_INFO }", false),
            (feed, "let w = rd(c, layout::VIEW_DATA)", false),
            (VM, "ViewFacts { data: layout::VIEW_DATA }", false),
        ] {
            let (f, _) = lint(rel, &text(body));
            let want: &[(usize, &str)] = if good { &[] } else { &[(3, "field")] };
            assert_eq!(f, want, "{rel}: {body}");
        }
        // The key of a unit, and another list in that file.
        let list = "const LAYOUT: &[u64] = &[layout::VIEW_DATA as u64];\nconst OTHER: u64 = layout::VIEW_DATA as u64;\n";
        assert_eq!(
            lint("crates/ep9_unit/src/codegen.rs", list).0,
            [(2, "field")]
        );
        assert_eq!(lint(VM, list).0, [(1, "field"), (2, "field")]);
    }

    /// A feed entry of a scanned file that no field init uses is a finding (`allow`).
    #[test]
    fn an_unused_native_feed_entry_is_a_finding() {
        let mut r = Report::default();
        let src = "pub(crate) fn layout() -> VmLayout { VmLayout { hole: 1 } }";
        lint_source("crates/ep9_tier/src/facts.rs", src, &mut r).expect("fixture parses");
        super::unused_allows(&["crates/ep9_tier/src/facts.rs".to_string()], &mut r);
        let f: Vec<_> = r.findings.iter().map(|f| (f.line, f.rule)).collect();
        assert_eq!(f, [(1, "allow")]);
        assert!(
            r.findings[0].msg.contains("NATIVE_FEED"),
            "{}",
            r.findings[0].msg
        );
    }

    /// Each VM stack and double-Value entry is a (file, name) pair of a real VM file.
    #[test]
    fn the_vm_stack_list_is_vm_files() {
        for (file, item) in VM_STACK.iter().chain(super::DOUBLE_VALUE) {
            assert!(file.starts_with("crates/ep9_vm/src/"), "{file}");
            assert!(!item.is_empty());
        }
    }

    /// The tree: every native word in a heap cell goes through ExternalRef, and every
    /// VM stack entry is used (`cargo xtask extref-lint`, the acceptance of C-26).
    #[test]
    fn the_repo_tree_passes() {
        let root = crate::disasm::repo_root();
        let paths = super::crate_src_dirs(&root).expect("crates dir");
        let r = super::run(&root, &paths).expect("the tree parses");
        assert!(r.findings.is_empty(), "{:#?}", r.findings);
        assert!(r.files > 100, "{} files", r.files);
    }
}

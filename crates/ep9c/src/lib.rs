//! `ep9c`, the ep9 AOT build tool (plan 08 crate table; H27-Q1: `aot` only, no `jit`). Stage 1
//! of A1 (docs/plan/notes/a1-design.md section 4.1): bytecode units of single files.
//!
//! ```text
//!  ep9c build --bytecode <file> [--module | --script] [--strict] -o <out.ep9u>
//!  ep9c build --bytecode <file>... [--module | --script] [--strict] --out-dir <dir>
//!  ep9c build --baseline ...   the same, and the native code of the baseline tier (stage A3)
//!  ep9c build --opt [--facts <file>] ...  and optimized code, from the whole program and a training run (stage A4)
//!  ep9c inspect <unit.ep9u>
//!
//!  build    the file (UTF-8) --ep9_frontend::compile (no source inside, this build's id)-->
//!           ep9_unit::blob::write_unit (header v4 | bytecode | source) --> a temp file, rename
//!           --baseline: [`native::native_part`] between the two (text | function table | unwind)
//!  inspect  ep9_unit::bunit::open on this host --> outcome, verdict, header, sections, functions
//!  exit     0 done; 1 a compile error (the text `ep9` prints), or (inspect) a unit that does not
//!           load; 2 usage or I/O
//! ```
//!
//! - Goal: `--module`, `--script`, else a `.mjs` or `.mts` file is a module and any other file a script
//!   ([`build::Goal::of`]). Stage 1 links no runtime, so no `package.json` rule.
//! - No string compile (07:141, KR-2): the one compile call is the file entry in
//!   [`build::unit_bytes`]; `tests/cli.rs` (`inv_i9_strings_stay_out`) checks it.
//! - The warning rule ([`warning`]): in a dirty or unpinned build `ep9c build` prints one warning
//!   line, since the engine build id names the commit only (rows E4, E10; owner call OC-6). The
//!   tree state is this binary's own freshness line ([`FRESHNESS`], `build.rs`).
//! - A bytecode unit has no machine code and no snapshot binding (a1-design.md B-2): it loads in
//!   every process of the same engine build. The machine code of a unit that has some ([`native`]) is for
//!   the target of this `ep9c`.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[cfg(not(feature = "aot"))]
compile_error!("ep9c is the aot build (H27-Q1): build it with its default features");

pub mod build;
pub mod choice;
// The facts of the VM in the text: the files of the JIT, which `ep9c` does not link.
#[path = "../../ep9_tier/src/facts.rs"]
mod facts;
pub mod inspect;
pub mod link;
mod links;
pub mod native;
pub mod opt;
#[path = "../../ep9_tier/src/steps.rs"]
mod steps;
#[path = "../../ep9_tier/src/t2_facts.rs"]
mod t2_facts;

pub use ep9_unit::cache::Tree;

/// The freshness line of this build (`build.rs`, the step of `crates/ep9_cli/build_freshness.rs`):
/// `commit <sha> clean`, `commit <sha> dirty` or `commit unknown`.
pub const FRESHNESS: &str = env!("EP9_FRESHNESS");

/// Exit status: done.
pub const EXIT_OK: u8 = 0;
/// Exit status: a compile error, or (inspect) a unit that does not load.
pub const EXIT_COMPILE: u8 = 1;
/// Exit status: a usage or I/O error.
pub const EXIT_USAGE: u8 = 2;

/// The tree state of this build ([`FRESHNESS`]).
pub fn tree() -> Tree {
    Tree::from_line(FRESHNESS)
}

/// The warning rule of `ep9c build` (a1-design.md 4.1): one line when the tree is dirty, or when
/// the build id is not pinned (`pinned`: `ep9_unit::snapshot::build_id_is_pinned`, a 40-hex
/// commit or an `EP9_BUILD_ID` override, decision SB10). So an override alone gives no line (on
/// a clean tree or a tree with no git, row E10); a dirty tree warns with or without one; "commit
/// unknown" with no override warns.
pub fn warning(tree: &Tree, pinned: bool) -> Option<&'static str> {
    if *tree == Tree::Dirty {
        Some(
            "ep9c: warning: this ep9c was built from a tree with uncommitted engine changes, but \
             the engine build id names the commit only: every build of that commit loads these \
             units as its own",
        )
    } else if !pinned {
        Some(
            "ep9c: warning: the engine build id of this ep9c names no commit (no git at build \
             time): every build with the same id loads these units as its own",
        )
    } else {
        None
    }
}

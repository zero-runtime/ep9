//! The startup snapshot of the program (`ep9_vm::Snapshot`): the one inside the program file, and
//! `ep9 snapshot build | check`.
//!
//! ```text
//! cargo xtask snapshot:   cargo build            -> ep9 with no snapshot
//!                         ep9 snapshot build F   -> F, the bytes for this build of the engine
//!                         cargo build again, with EP9_SNAPSHOT_FILE=F (build.rs)
//!                         ep9 snapshot check     -> the bytes inside are what this program makes
//! ```
//!
//! `EP9_SNAPSHOT=off`: every isolate makes its realm itself, as in a program with no snapshot.
//!
//! What a start checks: the layout, the build id, the contract versions and a sum of all bytes
//! (`Embedded::open`). `EP9_SNAPSHOT=check` and debug builds also check the hash of the header and the
//! SHA-256 of each section; with `check`, a snapshot that fails ends the program. Else the bootstrap runs.
//!
//! Only `cargo xtask snapshot` sets `EP9_SNAPSHOT_FILE`: it makes the file and the program from one tree
//! and compares them (`check`). (And the CI job `snapshot`, to test that tree; it runs `check` too.) The
//! build id names the commit, not a changed tree, the features or the profile, so nothing at a start sees a
//! file that somebody made from another tree of this commit.

use std::process::ExitCode;
use std::sync::OnceLock;

use ep9_unit::snapshot::{BadSnapshot, BuildKey, Embedded, build, embed, validate};
use ep9_vm::Snapshot;

/// The bytes that build.rs found (`ep9_unit::snapshot::embed`).
#[cfg(ep9_snapshot_inside)]
const FILE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/startup.snapshot"));
// Each start would refuse the file of another build with no word to anybody. So it stops the build.
#[cfg(ep9_snapshot_inside)]
const _: () = assert!(
    ep9_unit::snapshot::names_this_build(FILE),
    "EP9_SNAPSHOT_FILE is no startup snapshot of this build: `cargo xtask snapshot` makes both"
);
#[cfg(ep9_snapshot_inside)]
static BYTES: Option<&'static [u8]> = Some(FILE);
#[cfg(not(ep9_snapshot_inside))]
static BYTES: Option<&'static [u8]> = None;

const TABLE: Option<&ep9_vm::BuiltinTable> = Some(&ep9_builtins::TABLE);

const USAGE: &str = "\
usage: ep9 snapshot build <file>   (writes the startup snapshot of this build)
       ep9 snapshot check          (checks the one inside this program against this build)
";

/// The snapshot inside this program, `full`: with the SHA-256 of each section checked too. `None` if the
/// program has none.
fn embedded(full: bool) -> Option<Result<Snapshot, BadSnapshot>> {
    let open = |bytes| {
        let s = Embedded::open(bytes)?;
        if full {
            validate(s.blob().bytes(), &BuildKey::current())?;
        }
        // SAFETY: the build puts only the output of `ep9 snapshot build` for this table here
        // (`cargo xtask snapshot`), and `open` found the build id of this engine and the sum of the
        // bytes.
        Ok(unsafe { Snapshot::new(s.sections(), TABLE) })
    };
    BYTES.map(open)
}

/// The snapshot that isolates start from, found once per process: `None` with no snapshot inside, with
/// one that does not pass its checks, and with `EP9_SNAPSHOT=off`.
pub fn image() -> Option<Snapshot> {
    static IMAGE: OnceLock<Option<Snapshot>> = OnceLock::new();
    *IMAGE.get_or_init(|| {
        let mode = std::env::var_os("EP9_SNAPSHOT").unwrap_or_default();
        if mode == "off" {
            return None;
        }
        let check = mode == "check";
        match embedded(check || cfg!(debug_assertions))? {
            Ok(image) => Some(image),
            Err(e) if check => {
                eprintln!("ep9: the startup snapshot: {e}");
                std::process::exit(1)
            }
            Err(_) => None,
        }
    })
}

/// `ep9 snapshot` with the arguments `args`, on a thread with the stack of a run.
pub fn main(args: &[String]) -> ExitCode {
    let run = |work: Box<dyn FnOnce() -> Result<(), String> + Send>| {
        let thread = std::thread::Builder::new().stack_size(64 << 20);
        let done = thread.spawn(work).expect("a thread");
        match done.join().expect("no panic") {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("ep9 snapshot: {e}");
                ExitCode::FAILURE
            }
        }
    };
    match args {
        [cmd, file] if cmd == "build" => {
            let file = file.clone();
            run(Box::new(move || {
                std::fs::write(&file, embed(&build(TABLE)?)).map_err(|e| format!("{file}: {e}"))
            }))
        }
        [cmd] if cmd == "check" => run(Box::new(|| match embedded(true) {
            None => Err("this program has no snapshot inside".into()),
            Some(Err(e)) => Err(e.to_string()),
            Some(Ok(image)) => ep9_vm::check_snapshot(image),
        })),
        _ => {
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

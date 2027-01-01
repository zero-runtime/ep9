//! The process permit (doc 13 layer L-P; H27, C-10): which producers may run in this process.
//! One process-wide value, set once before its first read; the first read fixes it. An unset
//! permit reads as [`Permit::NONE`] (deny by default). The build bounds it: with no T1 in the
//! build, [`Permit::BUILD`] is [`Permit::NONE`] and the type cannot name a producer (doc 13
//! M-R2).
//!
//! ```text
//! PROCESS (one AtomicU8 of the process)
//!   OPEN --set_permit(p)--> SET(p)       a 2nd set_permit -> Err (set once)
//!   OPEN --permit()------> READ(NONE)    a later set_permit -> Err (before the first isolate)
//!   SET(p) and READ(NONE) do not change: permit() gives p, or NONE
//! ```
//!
//! | Rule | Where |
//! |---|---|
//! | Set once, before the first isolate: a binary sets it at its start, before the options of its first isolate | [`set_permit`] |
//! | The first read fixes it: `exec_options` reads it on every call and the T1 compile reads it, so the options of the first isolate that can run a producer fix it | [`permit()`] |
//! | Deny by default: an unset permit is [`Permit::NONE`]; T1 stays OFF | [`permit()`] |
//! | One value for every thread of the process: a worker isolate reads the same permit (doc 13 M-R8) | [`permit()`] |
//! | A set the permit refuses is an error, never a panic | [`set_permit`] |
//! | It gates the T1 producer of this crate: `exec_options` and the T1 compile. The pub tier parts (`Held`, `CodeSpace`, the unsafe `publish`) do not check it; only the tests of this crate call them from outside. A new producer checks the permit before it makes code | [`permit()`] |

use core::sync::atomic::{AtomicU8, Ordering};

/// True when this build has the T1 producer: the `jit` feature on a T1 target (the cfg of
/// `crate::t1`).
const HAS_T1: bool = cfg!(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
));

/// The bit of the T1 producer. Bits 2 to 5 (values 4 to 32) are free for later producers (append-only).
const T1_BIT: u8 = 1;
/// The bit of the T2 producer (`crate::t2`). It needs T1: a check that fails too often gives the function its T1 code
/// again. The cfg of T2 is that of T1.
const T2_BIT: u8 = 2;

/// The process permit (doc 13 layer L-P): the producers that may run in this process. Opaque:
/// only the constants of this type make one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Permit(u8);

impl Permit {
    /// No producer may run: the value of an unset permit, and every permit of a build with no
    /// producer.
    pub const NONE: Permit = Permit(0);

    /// The T1 producer may run (the library `on_hot` of this crate). Only in a build with T1:
    /// the `jit` feature on a T1 target.
    #[cfg(all(
        feature = "jit",
        any(
            all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
            all(windows, target_arch = "x86_64")
        )
    ))]
    pub const T1: Permit = Permit(T1_BIT);

    /// Every producer of this build: T1 and T2 in a build with T1, else [`Permit::NONE`]
    /// (doc 13 M-R2: without `jit` the permit is empty).
    pub const BUILD: Permit = if HAS_T1 {
        Permit(T1_BIT | T2_BIT)
    } else {
        Permit(0)
    };

    /// The permit of a run with the flags `flags`: only the producers that they ask for.
    pub const fn of(flags: crate::TierFlags) -> Permit {
        let asked = match (flags.on(), flags.opt) {
            (false, _) => 0,
            (true, false) => T1_BIT,
            (true, true) => T1_BIT | T2_BIT,
        };
        Permit(Permit::BUILD.0 & asked)
    }

    /// True if the T1 producer may run under this permit; never in a build with no T1.
    pub const fn allows_t1(self) -> bool {
        HAS_T1 && (self.0 & T1_BIT) != 0
    }

    /// True if the T2 producer may run under this permit; never in a build with no T1.
    pub const fn allows_t2(self) -> bool {
        self.allows_t1() && (self.0 & T2_BIT) != 0
    }
}

// A new producer bit in BUILD is a build error here: its author first decides which flag gives that producer
// (`Permit::of`).
const _: () = assert!(Permit::BUILD.0 & !(T1_BIT | T2_BIT) == 0);

/// The error of a second [`set_permit`].
const TWICE: &str = "the process permit is set once: this is a second set";
/// The error of a [`set_permit`] after the first read.
const LATE: &str = "the process permit is set before the first isolate: the options of an isolate (exec_options) or a T1 compile read it already";

/// The state of an open cell: no set and no read yet.
const OPEN: u8 = 0;
/// The state bit of a set cell; the permit bits are below it.
const SET: u8 = 0x80;
/// The state of a cell read before any set (the permit is `NONE`).
const READ: u8 = 0x40;
/// The permit bits of a state.
const BITS: u8 = 0x3f;

/// One permit cell: `OPEN`, then `SET | bits` after a set, or `READ` after a read of an open
/// cell. It does not change after that. The process has one ([`PROCESS`]); the unit tests make
/// their own.
struct PermitCell(AtomicU8);

impl PermitCell {
    const fn new() -> PermitCell {
        PermitCell(AtomicU8::new(OPEN))
    }

    /// Sets the cell to `p` if it is open.
    fn set(&self, p: Permit) -> Result<(), &'static str> {
        match self.0.compare_exchange(
            OPEN,
            SET | (p.0 & BITS),
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => Ok(()),
            Err(seen) if seen & SET != 0 => Err(TWICE),
            Err(_) => Err(LATE),
        }
    }

    /// The permit of the cell; a read of an open cell fixes it as `NONE`.
    fn get(&self) -> Permit {
        self.fix(self.0.load(Ordering::Acquire))
    }

    /// The permit of the cell after a load that saw `state`. An open state fixes the cell as
    /// `NONE` (a CAS to `READ`). A set or a read of another thread can come between the load
    /// and the CAS (the CAS is lost): then the state it left is the one, so every thread reads
    /// one value.
    fn fix(&self, state: u8) -> Permit {
        let state = if state == OPEN {
            self.0
                .compare_exchange(OPEN, READ, Ordering::AcqRel, Ordering::Acquire)
                .map_or_else(|seen| seen, |_| READ)
        } else {
            state
        };
        Permit(state & BITS)
    }
}

/// The permit of this process.
static PROCESS: PermitCell = PermitCell::new();

/// Sets the process permit to `p`, once, before its first read (doc 13 L-P: before the first
/// isolate). A binary calls it at its start, before it asks [`exec_options`](crate::exec_options)
/// for the options of its first isolate.
///
/// # Errors
/// A second set (the permit is set once), or a set after the first read of [`permit()`] (the
/// options of an isolate or a T1 compile read it already). The permit keeps its value.
pub fn set_permit(p: Permit) -> Result<(), &'static str> {
    PROCESS.set(p)
}

/// The permit of this process. The first read fixes it: an unset permit reads as
/// [`Permit::NONE`] from then on, and a later [`set_permit`] is an error. Every thread reads
/// the same value.
pub fn permit() -> Permit {
    PROCESS.get()
}

/// The permit of a test process: [`Permit::BUILD`], set by the first test that calls this.
/// Every lib test that reads the process permit calls it first: a test that read the permit
/// before its set would fix `NONE` for the whole test process.
#[cfg(test)]
pub(crate) fn grant_for_tests() {
    static GRANT: std::sync::OnceLock<Result<(), &'static str>> = std::sync::OnceLock::new();
    if let Err(e) = GRANT.get_or_init(|| set_permit(Permit::BUILD)) {
        panic!(
            "the test grant of the process permit: {e} (a test read the permit before its grant)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// P1: a set, then reads give the set value and a 2nd set fails; a read first fixes `NONE`
    /// and a later set fails; a set of `NONE` is a set. No path panics.
    #[test]
    fn a_permit_is_set_once_and_fixed_at_its_first_read() {
        let a = PermitCell::new();
        assert_eq!(a.set(Permit::BUILD), Ok(()));
        assert_eq!(a.get(), Permit::BUILD);
        assert_eq!(a.set(Permit::BUILD), Err(TWICE));
        assert_eq!(a.set(Permit::NONE), Err(TWICE));
        assert_eq!(a.get(), Permit::BUILD);

        let b = PermitCell::new();
        assert_eq!(b.get(), Permit::NONE);
        assert_eq!(b.set(Permit::BUILD), Err(LATE));
        assert_eq!(b.get(), Permit::NONE);

        let c = PermitCell::new();
        assert_eq!(c.set(Permit::NONE), Ok(()));
        assert_eq!(c.set(Permit::BUILD), Err(TWICE));
        assert_eq!(c.get(), Permit::NONE);

        // The cell keeps the T1 bit in every build; the build decides if it counts (P2).
        let d = PermitCell::new();
        assert_eq!(d.set(Permit(T1_BIT)), Ok(()));
        assert_eq!(d.get(), Permit(T1_BIT));
    }

    /// P1r: a read that loses its CAS gives the value the cell keeps. The read loaded `OPEN`,
    /// then a set (or a read) of another thread came before its CAS. The test makes that
    /// order on one thread, so it is the same in every run: the other step first, then
    /// `fix(OPEN)` (the CAS of the read).
    #[test]
    fn a_read_that_loses_its_cas_gives_the_kept_value() {
        let set = PermitCell::new();
        assert_eq!(set.set(Permit(T1_BIT)), Ok(()));
        assert_eq!(set.fix(OPEN), Permit(T1_BIT));
        assert_eq!(set.get(), Permit(T1_BIT));

        let read = PermitCell::new();
        assert_eq!(read.get(), Permit::NONE);
        assert_eq!(read.fix(OPEN), Permit::NONE);
        assert_eq!(read.set(Permit(T1_BIT)), Err(LATE));
        assert_eq!(read.get(), Permit::NONE);
    }

    /// P2 (doc 13 M-R2): the build bounds the permit. With no T1 in the build, `BUILD` is
    /// `NONE` and no permit allows T1. Runs in the lib tests with and without default features.
    #[test]
    fn the_build_bounds_the_permit() {
        assert!(!Permit::NONE.allows_t1());
        assert_eq!(Permit(T1_BIT).allows_t1(), HAS_T1);
        #[cfg(all(
            feature = "jit",
            any(
                all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
                all(windows, target_arch = "x86_64")
            )
        ))]
        {
            assert_eq!(Permit::BUILD, Permit(T1_BIT | T2_BIT));
            assert!(Permit::T1.allows_t1() && !Permit::T1.allows_t2());
            assert!(Permit::BUILD.allows_t1() && Permit::BUILD.allows_t2());
            // T2 starts from the records and the code of T1: its bit alone allows nothing.
            assert!(!Permit(T2_BIT).allows_t2());
        }
        #[cfg(not(all(
            feature = "jit",
            any(
                all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
                all(windows, target_arch = "x86_64")
            )
        )))]
        {
            assert_eq!(Permit::BUILD, Permit::NONE);
            assert!(!Permit::BUILD.allows_t1());
        }
    }

    /// P3: the process permit is one value for every thread (the base of doc 13 M-R8; not the
    /// worker test). The test process has the grant, so a set fails.
    #[test]
    fn the_process_permit_is_one_value_for_every_thread() {
        grant_for_tests();
        assert_eq!(set_permit(Permit::BUILD), Err(TWICE));
        assert_eq!(set_permit(Permit::NONE), Err(TWICE));
        assert_eq!(permit(), Permit::BUILD);
        let other = std::thread::spawn(permit)
            .join()
            .expect("the reader thread");
        assert_eq!(other, Permit::BUILD);
    }
}

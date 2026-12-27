//! The text of an eval as its unit keeps it: the bytes of the JS string, with no copy.
//!
//! ```text
//! eval(s) --flatten--> a flat one-byte cell, all ASCII, [`LENT_FROM`] bytes or more
//!    |                     |
//!    | every other text    +--> EvalText { SourceText::lent(bytes of the cell), Loan { cell } }
//!    v                             |  compile: the unit takes this text object, or makes its own
//! a copy                           |  load
//!                                  +--> the unit has it: LoadedUnit::text roots the cell
//!                                  +--> it has not: the loan ends
//! ```
//!
//! A unit has the text object only if the front end made it from the skeleton of the text (`skeleton_unit` of
//! `ep9_frontend`): an indirect eval with functions, and no debugger. The full path makes a copy
//! (`SourceText::into_own`), an error has no unit, and a hit of the cache has the text of the first eval.
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | T1 | A flat cell never moves, never changes its bytes and never becomes another kind | H19: only a CONS and a SLICED cell turn into another kind, so the loan holds the flat cell itself and not the string that eval got. An atom is a flat cell too. A heap that moves cells has to pin this one |
//! | T2 | The cell is rooted from the load to the end of the isolate, as long as its unit lives. Before the load it is in the frame of the caller ([`Loan`]) | A fragment, a copy from the eval cache, a stack trace and `toString` read the text of a loaded unit |
//! | T3 | After the end of a loan its text panics; it never reads the memory of the cell again | Only the units of the isolate hold a text of a loaded unit, and they end together: no call of this crate gives a unit of an eval to the host (`LazyEvalHooks::compile_one` borrows one and answers with a fragment of it), so none gets to another isolate, as the unit of a file may; a debug build tests that at each load ([`is_of`]). What the front end keeps across jobs has bytes of its own (`SourceText::into_own`), or only the id of the text (`SourceHash::id`) |
//! | T4 | Another thread reads the text only in a compile job, and the thread of the isolate waits for that job | So no GC and no end of a loan is at the same time. A job that goes on after its answer must not have a lent text (`SourceText::is_lent`): when the eval fails, the GC can free the bytes under it. A debug build looks for such a holder at the end of each loan |
//! | T5 | A slice lends its bytes only if they are at least half of its parent | The unit keeps the whole parent alive |
//! | T6 | A lent text is known by its object (`SourceText::is_same`), never by its address | Two evals of one string have one address, and so have a string and a slice of its start. (The debugger knows some texts by address, `runs_again` of `debug/mod.rs`. None of them is lent: with a debugger attached the lazy hooks are off) |

use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, Ordering};
use std::sync::Arc;

use ep9_bytecode::{SourceText, TextOwner};
use ep9_heap::{CellPtr, RootStrength, Slot};

use crate::runtime::{Runtime, val};
use crate::string;
use crate::unit::LoadedUnit;

/// The shortest text that a unit borrows. Measured on linux-x64 and linux-arm64: evals of shorter texts
/// (64 to 200 KiB) are 2 to 5% slower with a borrowed text, because each string that stays takes new
/// pages of the heap, and malloc gives a copy memory that is there. From here on they are 1 to 14%
/// faster.
pub(crate) const LENT_FROM: usize = 256 << 10;

/// The text of an eval, from `Cx::eval_text` to the load of its unit.
pub(crate) struct EvalText {
    /// The first field: it is dropped before the loan.
    pub text: SourceText,
    /// `None`: the text has bytes of its own.
    loan: Option<Loan>,
}

/// The cell whose bytes a text is, until the drop of this value: then the text ends.
///
/// Before the load of the unit it is a value in the frame of the caller, where the scan of the stack
/// finds the cell; then [`TextRoot`] has it.
struct Loan {
    cell: u64,
    lent: Arc<Lent>,
    /// A unit has the text: the loan ends with the isolate.
    kept: bool,
}

/// The bytes of a cell.
struct Lent {
    /// Null after the end.
    at: AtomicPtr<u8>,
    len: usize,
}

/// The root of the cell whose bytes the source of a unit is ([`LoadedUnit::text`]).
pub(crate) struct TextRoot {
    cell: Slot,
    _loan: Loan,
}

impl EvalText {
    /// A text with bytes of its own.
    pub fn own(text: impl Into<SourceText>) -> EvalText {
        EvalText {
            text: text.into(),
            loan: None,
        }
    }

    /// The text of the flat string `b` with no copy, if it can be lent (the module doc).
    pub fn lent(b: u64) -> Option<EvalText> {
        let (cell, bytes) = string::one_byte_cell(b)?;
        let whole = string::str_len(cell);
        if bytes.len() < LENT_FROM || bytes.len() < whole / 2 || !bytes.is_ascii() {
            return None;
        }
        let lent = Arc::new(Lent {
            at: AtomicPtr::new(bytes.as_ptr().cast_mut()),
            len: bytes.len(),
        });
        Some(EvalText {
            text: SourceText::lent(lent.clone()),
            loan: Some(Loan {
                cell,
                lent,
                kept: false,
            }),
        })
    }

    /// `u` was loaded from a compile of this text: if its source is this text object, the cell lives
    /// as long as `u` (T2). No GC point.
    pub fn keep_in(self, rt: &Runtime, u: &LoadedUnit) {
        let Some(mut loan) = self.loan else { return };
        // Dropped before the loan, as in an `EvalText`.
        let text = self.text;
        let source = u.unit.source.as_ref();
        if !source.is_some_and(|s| s.is_same(&text)) {
            return;
        }
        loan.kept = true;
        let root = u.text.get_or_init(|| {
            Box::new(TextRoot {
                cell: Slot::new(val(loan.cell)),
                _loan: loan,
            })
        });
        // SAFETY: as the range of `LoadedUnit::slots`: the slot lives in a box of the unit, which
        // nothing replaces, and the heap drops before the units. It holds a Value, never 0, and never
        // another one.
        let fixed = unsafe {
            let range = rt.heap.add_root_range(
                core::slice::from_ref(&root.cell).into(),
                RootStrength::Strong,
            );
            rt.heap.fix_root_range(range)
        };
        debug_assert!(fixed, "a strong range");
        // The bytes of a text have no part in the budgets of the GC, lent or not.
        if let Some(cell) = CellPtr::from_value(root.cell.get()) {
            rt.heap.never_dies(cell);
        }
    }
}

/// `source` can be the text of a unit of the isolate of `rt` (T3): it has bytes of its own, or those of a
/// string of this isolate.
pub(crate) fn is_of(rt: &Runtime, source: Option<&SourceText>) -> bool {
    source.is_none_or(|s| !s.is_lent() || rt.heap.contains(s.as_ptr().addr()))
}

impl TextOwner for Lent {
    fn text(&self) -> &str {
        let at = self.at.load(Ordering::Acquire);
        assert!(!at.is_null(), "the text of a unit whose isolate is gone");
        // SAFETY: until the end of the loan the cell is alive (T2) and has these ASCII bytes (T1). No
        // reader is left at the end (T3, T4).
        unsafe { str::from_utf8_unchecked(core::slice::from_raw_parts(at, self.len)) }
    }
}

impl Drop for Loan {
    fn drop(&mut self) {
        // T2: with this use the frame has the cell up to here on every way, also on that of an error. An
        // optimized build could forget it after the compile, and the GC would free the bytes too early.
        core::hint::black_box(self.cell);
        self.lent.at.store(null_mut(), Ordering::Release);
        debug_assert!(
            self.kept || Arc::strong_count(&self.lent) == 1,
            "somebody still has the text of an eval that made no unit of it"
        );
    }
}

//! (A1 EVAL-LAZY, stage 2) The interface to compile ONE function of a lazy unit at its first
//! call. The VM asks, the host's hook calls the front end, and the front end answers with a
//! fragment unit or with "take the whole text".
//!
//! ```text
//! unit U (or a fragment)              fragment unit of function g
//!   function 0   runs                   function 0   never runs (a stub body)
//!   function k   a stub (g) --------->  function 1   g, compiled
//!                                       function 2.. stubs of the functions right inside g
//!   scopes       g's outer chain ---->  scopes       a copy of that chain (Q6), then g's own
//! ```
//!
//! | # | Rule |
//! |---|---|
//! | Q1 | Function 1 has the source range, the kind, the flags, the name, the length and the parameter count of the stub |
//! | Q2 | The bytecode, the handlers, the positions and the feedback slots of function 1 equal those of the eager compile of the whole text, under the map of the ids |
//! | Q3 | `None` is always allowed: the caller compiles the whole text, which also gives the error of a text with one |
//! | Q4 | The answer is a function of the request, so a cache can keep it |
//! | Q5 | A unit with stubs can hold compiled functions too: function 0, function 1 of a fragment, and each function that is probably called as soon as the code around it runs. [`is_stub`] tells them apart. The constants of a stub are notes of the front end for a later request |
//! | Q6 | The copy of the chain has the kinds, the flags, the slots and the modes of the chain. A slot whose name no code of function 1 can use has the name [`BLANK_NAME`]. The functions inside function 1 cannot use it either, so a request into the fragment lacks nothing |

#[cfg(doc)]
use crate::builder::BLANK_NAME;
use crate::eval_context::EvalContext;
use crate::opcodes::Opcode;
use crate::operand::FunctionId;
use crate::unit::{CompiledUnit, Function, VerifiedUnit};

/// One stub of a lazy unit, to compile alone.
#[derive(Clone, Copy, Debug)]
pub struct FunctionRequest<'a> {
    /// The unit that holds the stub: an eval unit with stubs, or a fragment unit. It has the
    /// source text, the stub's source range, kind, flags and name, and its chain of scopes.
    pub unit: &'a CompiledUnit,
    /// The stub. Not 0, and not 1 of a fragment unit.
    pub function: FunctionId,
    /// What code at the place of `unit`'s function 0 may use: for an eval unit the context of
    /// its compile, for a fragment unit [`FragmentUnit::context`].
    pub context: &'a EvalContext,
}

/// The answer to a [`FunctionRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FragmentUnit {
    /// The unit: function 1 is the requested function, the functions after it are stubs.
    pub unit: VerifiedUnit,
    /// The context for the requests into this unit. The caller keeps it and gives it back.
    pub context: EvalContext,
}

/// Whether `f` is a stub: `LdaUndefined; Throw`, with no source position. The same code of a
/// source text (`throw undefined`) has positions.
#[must_use]
pub fn is_stub(f: &Function) -> bool {
    f.bytecode == [Opcode::LdaUndefined as u8, Opcode::Throw as u8]
        && f.positions.is_empty()
        && f.register_count == 0
        && f.feedback_slots.is_empty()
        && f.handlers.is_empty()
}

//! Calls and leaves.
//!
//! ```text
//!  Fallback::Call     CallAny with the state before the call ; acc = its result
//!  Fallback::Leave    LeaveT0 with the state ; the block ends
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | L1 | The operands of a call are in the state, so the sync puts them into their slots. `CallAny` has no input |
//! | L2 | Rule V5: a value that lives on after a call must be in the state. `FrameWord` and `UnitConst` values are loaded again after it: [`Memo::call`](super::memo::Memo::call) |

use super::{Builder, Done};
use crate::effects::Fallback;
use crate::ir::{JsValue, Op};
use crate::request::Refusal;

/// Builds the instruction of `b`.
pub fn build(b: &mut Builder<'_>) -> Result<Done, Refusal> {
    if b.cfg.insns[b.at].fallback == Fallback::Leave {
        b.safepoint(Op::LeaveT0)?;
        b.ended = true;
        return Ok(Done::Typed);
    }
    if b.cfg.acc_is_live(b.at) {
        // No call opcode reads the accumulator.
        return Err(Refusal::Bytecode(b.bc()));
    }
    let n = b.safepoint(Op::CallAny)?;
    let state = b.state()?;
    let homes: Vec<JsValue> = b.g.frame(state).values().map(|v| b.g.js(v)).collect();
    let g = &b.g;
    b.memo.call(|v| match g.js(v) {
        JsValue::Const(_) => true,
        js => homes.contains(&js),
    });
    b.env.acc = Some(n);
    Ok(Done::Typed)
}

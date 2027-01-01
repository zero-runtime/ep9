//! The translator (seam S-1, the T1 S4 design section 12): a [`CompileRequest`] in, a
//! [`Translation`] out. It makes no code-space call and no finalizer call: the caller
//! finalizes the stream (`finalize_jit` for JIT code, `finalize_unit` for unit text) and
//! places it.
//!
//! ```text
//!  request --check (section 4 refusals)--> emitter (templates over the op set) --> Translation
//!                                                                                   desc     the CodeDesc
//!                                                                                   sites    ep9_unit::sites form 1
//!                                                                                   calls    every table call (R9 walk)
//!                                                                                   unwind   the record rows
//!                                                                                   share    the static class counts
//! ```

use ep9_bytecode::Opcode;
use ep9_masm::CodeDesc;

use crate::classes::{Class, Family, Miss, Seam};
use crate::ops::UnwindRow;
use crate::request::{CompileRequest, Refusal, check};
use crate::templates::Emitter;

/// One table call of the code: the text offset of its return address, the bytecode offset
/// it passes, and the RuntimeTable entry (H38 R9: each T1 poll and call has a record; the
/// site table maps `ret - 1` to `off`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CallSite {
    /// The text offset of the return address.
    pub ret: u32,
    /// The bytecode offset passed to the entry; [`OFF_IN_REGISTER`] in the shared tail.
    pub off: u32,
    /// The RuntimeTable entry.
    pub entry: u32,
}

/// [`CallSite::off`] of a call in the shared tail of a step result 0 or in the shared leave: each jump
/// there sets the offset ([`Translation::tail_jumps`]). The site table gives offset 0 for both.
pub const OFF_IN_REGISTER: u32 = u32::MAX;

/// The static class counts of one function (the instructions, not the runs; the run counts
/// are `Cx.tier_ops` under [`CompileRequest::count`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Share {
    /// Class I instructions.
    pub inline: u32,
    /// Class F instructions.
    pub family: u32,
    /// Class S instructions.
    pub step: u32,
    /// Seam instructions (return, throw, call).
    pub seam: u32,
    /// The instructions of each [`TextClass`].
    pub sites: [u32; TextClass::COUNT],
    /// The text bytes of each [`TextClass`]: in the instruction order, in the miss blocks, in
    /// the other cold blocks. The 3 columns of all classes add up to the text.
    pub text: [[u32; 3]; TextClass::COUNT],
    /// The text offsets of the first and past the last byte of the shared routines (equal with
    /// none). Their bytes count for [`TextClass::Other`], in the other cold blocks.
    pub routines: [u32; 2],
    /// The same for the routines of the generator steps, which come next and copy registers of the frame.
    pub generator_routines: [u32; 2],
}

impl Share {
    pub(crate) fn add(&mut self, c: Class) {
        match c {
            Class::Inline(_) => self.inline += 1,
            Class::Family(_) => self.family += 1,
            Class::Step => self.step += 1,
            Class::Seam(_) => self.seam += 1,
            Class::Prefix => {}
        }
    }
}

/// Where a frame of T0 that runs a loop comes into the text (`templates/loop_entry.rs`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoopEntry {
    /// The bytecode offset of the loop header.
    pub off: u32,
    /// The text offset of the resume marker R of the entry: T0 goes on there as it returns to a call of
    /// form T.
    pub at: u32,
    /// What the text behind the header takes for true. The one who enters tests it on the frame first.
    pub needs: LoopNeeds,
}

/// What must hold for a frame that comes in by a [`LoopEntry`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoopNeeds {
    /// The receiver is a cell.
    pub receiver: bool,
    /// These contexts are there.
    pub contexts: Vec<ContextNeed>,
}

/// A context `depth` hops out from the register operand `from` (`None`: the current context of the frame),
/// with at least `slots` slots. Each hop before it is a context too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextNeed {
    /// The register operand of the first context.
    pub from: Option<i32>,
    /// The hops out from there.
    pub depth: u32,
    /// The slots that it has at least.
    pub slots: u32,
}

/// The output of [`translate`].
#[derive(Clone, Debug)]
pub struct Translation {
    /// The text and its relocations (Local labels, Runtime entries through the isolate
    /// register, IC words through the data register; nothing else).
    pub desc: CodeDesc,
    /// The site table (`ep9_unit::sites` form 1): a site at each instruction start and at
    /// each cold block, with its bytecode offset.
    pub sites: Vec<u8>,
    /// Every table call, in text order.
    pub calls: Vec<CallSite>,
    /// Each jump to the shared tail of a step result 0 or to the shared leave, in text order: its text
    /// offset and the bytecode offset that the calls there pass for it.
    pub tail_jumps: Vec<(u32, u32)>,
    /// The unwind rows of the native record, in text order.
    pub unwind: Vec<UnwindRow>,
    /// The static class counts.
    pub share: Share,
    /// The entry of each loop, by bytecode offset: only in JIT text of form T.
    pub loops: Vec<LoopEntry>,
}

/// Translates one function, or refuses it for a function cause (never for an opcode).
pub fn translate(req: &CompileRequest<'_>) -> Result<Translation, Refusal> {
    check(req)?;
    let mut em = Emitter::new(req);
    em.emit()?;
    let sites = em.site_table();
    let calls = std::mem::take(&mut em.calls);
    let tail_jumps = std::mem::take(&mut em.tail_jumps);
    let unwind = std::mem::take(&mut em.unwind);
    let share = em.share;
    let loops = std::mem::take(&mut em.loops);
    let desc = em.ops.into_asm().finish().map_err(|_| Refusal::Emit)?;
    Ok(Translation {
        desc,
        sites,
        calls,
        tail_jumps,
        unwind,
        share,
        loops,
    })
}

/// The kinds of instruction that the text size report tells apart ([`Share::text`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextClass {
    /// The inline named loads.
    Load,
    /// The inline named stores.
    Store,
    /// The inline number operators and compares.
    Number,
    /// The inline context loads and stores.
    Context,
    /// The inline truth tests.
    Truth,
    /// Each instruction that is 1 table step (class F and class S).
    Step,
    /// The calls and constructs.
    Call,
    /// The inline keyed loads and stores.
    Keyed,
    /// The rest: moves, jumps, returns, throws, global loads, and the 2 seams of the function.
    Other,
}

impl TextClass {
    /// The number of classes.
    pub const COUNT: usize = 9;

    /// The class of an instruction `op` that gets the template class `class` at its place.
    pub(crate) fn of(op: Opcode, class: Class) -> TextClass {
        use Opcode as O;
        match class {
            Class::Family(_) | Class::Step => TextClass::Step,
            Class::Seam(Seam::Call { .. } | Seam::Construct) => TextClass::Call,
            Class::Seam(_) | Class::Prefix => TextClass::Other,
            Class::Inline(Miss::Family(Family::Number)) => TextClass::Number,
            Class::Inline(_) => match op {
                O::GetNamedProperty | O::GetNamedPropertyStar => TextClass::Load,
                O::SetNamedProperty | O::DefineNamedOwnProperty => TextClass::Store,
                O::GetKeyedProperty | O::SetKeyedProperty => TextClass::Keyed,
                O::JumpIfToBooleanTrue | O::JumpIfToBooleanFalse | O::ToBooleanLogicalNot => {
                    TextClass::Truth
                }
                O::ToBoolean => TextClass::Truth,
                O::PushContext
                | O::PopContext
                | O::LdaCurrentContext
                | O::LdaCurrentContextSlot
                | O::LdaImmutableCurrentContextSlot
                | O::LdaCurrentContextSlotStar
                | O::LdaContextSlot
                | O::LdaImmutableContextSlot
                | O::LdaContextSlotStar
                | O::StaContextSlot
                | O::StaCurrentContextSlot
                | O::LdaModuleVariable => TextClass::Context,
                _ => TextClass::Other,
            },
        }
    }
}

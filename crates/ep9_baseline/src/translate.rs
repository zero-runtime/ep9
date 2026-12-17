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

use ep9_masm::CodeDesc;

use crate::classes::Class;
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
    /// The bytecode offset passed to the entry.
    pub off: u32,
    /// The RuntimeTable entry.
    pub entry: u32,
}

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
    /// The unwind rows of the native record, in text order.
    pub unwind: Vec<UnwindRow>,
    /// The static class counts.
    pub share: Share,
}

/// Translates one function, or refuses it for a function cause (never for an opcode).
pub fn translate(req: &CompileRequest<'_>) -> Result<Translation, Refusal> {
    check(req)?;
    let mut em = Emitter::new(req);
    em.emit()?;
    let sites = em.site_table();
    let calls = std::mem::take(&mut em.calls);
    let unwind = std::mem::take(&mut em.unwind);
    let share = em.share;
    let desc = em.ops.into_asm().finish().map_err(|_| Refusal::Emit)?;
    Ok(Translation {
        desc,
        sites,
        calls,
        unwind,
        share,
    })
}

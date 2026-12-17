//! The arm for 2 to 4 shapes of the inline named loads and stores (T1 S6 head 3b): the loop of
//! `ep9_vm::ic::handler_for`. A cold block that the key test of the site jumps to.
//!
//! ```text
//!  T1 = the key word              the hole, else miss (1 case, of another shape)
//!  T1 = the value word            a cell (POLY_IC), else miss (megamorphic)
//!  each case                      the low 32 bits of its key = the ShapeId in T2, else the next
//!  no case                        miss
//!  T1 = the handler of the case   go to the handler test of the site
//! ```
//!
//! The site tests that handler as the one of a site with 1 case, so a prototype load, a field
//! out of line and a checked field work here too. The key of an empty or a dead case is
//! `undefined`, whose low 32 bits are no ShapeId.

use ep9_masm::Label;

use super::{Cold, Emitter};
use crate::ops::{Cc, R};
use crate::request::Refusal;

impl Emitter<'_, '_> {
    /// Goes to a new poly block unless the key in T1 is of the ShapeId in T2; `value` is the IC
    /// word after the key. Gives the label of the handler test, which the caller binds.
    pub(super) fn poly_site(
        &mut self,
        off: u32,
        value: u32,
        miss: Label,
    ) -> Result<Label, Refusal> {
        let (label, handler) = (self.new_label(), self.new_label());
        self.ops.cmp32(R::T1, R::T2)?;
        self.ops.jcc(Cc::Ne, label)?;
        self.cold.push(Cold::Poly {
            label,
            off,
            value,
            handler,
            miss,
        });
        Ok(handler)
    }

    /// The block of [`Cold::Poly`].
    pub(super) fn poly_block(
        &mut self,
        value: u32,
        handler: Label,
        miss: Label,
    ) -> Result<(), Refusal> {
        let (v, poly) = (self.req.layout.values, self.req.layout.ic.poly);
        self.ops.cmp_imm(R::T1, v.hole)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld_ic(R::T1, value)?;
        self.ops.is_cell(R::T1, v.not_cell_mask, miss)?;
        self.ops.poly_case(R::T1, R::T2, poly, miss)?;
        Ok(self.ops.jmp(handler)?)
    }
}

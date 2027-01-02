//! The ops of the typed arrays: the check of the view, its length and its bytes, one element, and the check
//! that `length` is the getter of `%TypedArray%.prototype`.
//!
//! ```text
//!  view ──shape id──> Shape { elements kind: a fixed length }
//!    │ buffer ───────> { class: not shared }
//!    │ length          an int32 Value ; 0 once the buffer is detached
//!    └ data            a native word: the address of element 0
//!
//!  CheckView v         cell ; kind byte ; elements kind ; class of the buffer ; the length is an int32
//!  CheckIndex i, n     i < n, unsigned                                             1 compare
//!  LoadView d, i       the load by the type                                        1 load
//!  StoreView d, i, x   the store by the type ; a NaN goes in as the one NaN of T0  1 store
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | A1 | The address of a view with no bytes is that of a null word. No element op uses it: its length is 0, so each index leaves |
//! | A2 | A view with a fixed length has an address that is aligned to the size of its elements. No op needs that |
//! | A3 | [`CheckGetter`](crate::ir::Op::CheckGetter) reads the handler cell of the IC entry, as T0 does at each `o.length`: the chain is valid, so the holder still has the pair in that field. Any other entry leaves: an empty one, one with more than one shape, a getter of the object itself |

use crate::ir::{Cond, NodeId, Op, Repr, ViewType};
use crate::mach::{Bits, Gp, Index, Mach, Place, Src};
use crate::request::Refusal;

use super::memory::Arm;
use super::{Lower, near};

impl<M: Mach> Lower<'_, M> {
    pub(super) fn check_view(&mut self, n: NodeId, ty: Option<ViewType>) -> Result<(), Refusal> {
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        let (t, u) = self.temps(n)?;
        let v = self.l.view;
        self.m.check_cell(a, exit)?;
        let kind = near(a, self.l.object.kind)?;
        match ty {
            Some(ty) => self.m.br_byte(kind, v.first + ty.number(), false, exit)?,
            None => {
                let below = v.first.checked_sub(1).ok_or(Refusal::Emit)?;
                self.m.br_byte_above(kind, below, false, exit)?;
                self.m.br_byte_above(kind, v.last, true, exit)?;
            }
        }
        self.elements_kind(u, t, a)?;
        let fixed = Src::Imm(i32::from(v.fixed));
        self.m.br_int32(Cond::Ne, u, fixed, exit)?;
        self.m.load64(t, near(a, v.buffer)?)?;
        self.m.load32(u, near(t, v.buffer_class)?)?;
        self.m.br_int32(Cond::Eq, u, Src::Imm(v.shared), exit)?;
        self.m.load64(t, near(a, v.length)?)?;
        self.m.br_is_int32(t, false, exit)?;
        Ok(self.m.mov(dst, a)?)
    }

    pub(super) fn view_data(&mut self, n: NodeId) -> Result<(), Refusal> {
        let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
        let at = near(a, self.l.view.data)?;
        self.seams.native_at(&mut self.m, dst, at)
    }

    pub(super) fn load_view(&mut self, n: NodeId, ty: ViewType) -> Result<(), Refusal> {
        let to = match ty.repr() {
            Repr::Float64 => Bits::Fp(self.fout(n)?),
            _ => Bits::Gp(self.out(n)?),
        };
        let (data, index) = (self.gp(n, 0)?, self.index(n)?);
        Ok(self.m.view_load(ty, to, data, index)?)
    }

    pub(super) fn store_view(&mut self, n: NodeId, ty: ViewType) -> Result<(), Refusal> {
        let (data, index) = (self.gp(n, 0)?, self.index(n)?);
        if ty.repr() != Repr::Float64 {
            let from = Bits::Gp(self.gp(n, 2)?);
            return Ok(self.m.view_store(ty, from, data, index)?);
        }
        let value = self.fp(n, 2)?;
        let back = self.m.new_label();
        let nan = self.arm(Arm::ViewNan { n, ty, back });
        self.m.br_nan(value, nan)?;
        self.m.view_store(ty, Bits::Fp(value), data, index)?;
        Ok(self.m.bind(back)?)
    }

    /// The store of the one NaN by the op `n`.
    pub(super) fn store_view_nan(&mut self, n: NodeId, ty: ViewType) -> Result<(), Refusal> {
        let (data, index) = (self.gp(n, 0)?, self.index(n)?);
        Ok(self.m.view_store_nan(ty, data, index)?)
    }

    pub(super) fn check_getter(&mut self, n: NodeId) -> Result<(), Refusal> {
        let Op::CheckGetter { cell, getter } = self.g.node(n).op else {
            return Err(Refusal::Emit);
        };
        let (of, key) = self.g.word(cell).ok_or(Refusal::Emit)?;
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        let [t, u, w] = self.alloc(n).gp_temps[..] else {
            return Err(Refusal::Emit);
        };
        let (o, f, h) = (self.l.object, self.l.feedback, self.l.getter);
        self.m.check_cell(a, exit)?;
        match of {
            None => self.m.load_ic(t, key)?,
            // The entry of another function of the unit.
            Some(function) => {
                self.vector_of(w, function, exit)?;
                self.m.load64(t, self.ic_word(w, key)?)?;
            }
        }
        self.m.load32(u, near(a, o.shape_id)?)?;
        self.m.br_int32(Cond::Ne, u, Src::Reg(t), exit)?;
        // The handler: a getter on a chain that is as it was.
        match of {
            None => self.m.load_ic(t, key + 1)?,
            Some(_) => self.m.load64(t, self.ic_word(w, key + 1)?)?,
        }
        self.m.check_cell(t, exit)?;
        self.m.br_byte(near(t, o.kind)?, h.handler, false, exit)?;
        self.m.load32(u, near(t, h.sort)?)?;
        self.m.br_int32(Cond::Ne, u, Src::Imm(h.getter), exit)?;
        self.m.load64(u, near(t, h.valid)?)?;
        self.m.check_cell(u, exit)?;
        self.m.load32(u, near(u, o.validity_state)?)?;
        let valid = Src::Imm(o.validity_valid as u32 as i32);
        self.m.br_int32(Cond::Ne, u, valid, exit)?;
        // The pair is in a field of the holder.
        self.m.load32(u, near(t, h.location)?)?;
        self.m.load64(t, near(t, h.holder)?)?;
        self.m.check_cell(t, exit)?;
        let inside = self.m.new_label();
        self.m.field32(w, u, 0, f.shift)?;
        self.m
            .br_int32(Cond::Eq, w, Src::Imm(f.in_object), inside)?;
        self.m
            .br_int32(Cond::Ne, w, Src::Imm(f.out_of_line), exit)?;
        self.m.load64(t, near(t, o.slots)?)?;
        self.m.check_cell(t, exit)?;
        self.m.bind(inside)?;
        // The offset is a multiple of 8.
        self.m.field32(u, u, f.shift + 3, 32 - (f.shift + 3))?;
        self.m.load64(t, self.word(t, u))?;
        self.builtin(t, u, h.get, h.builtin | getter, exit)?;
        Ok(self.m.mov(dst, a)?)
    }

    /// The word `index` of the cell `base`.
    fn word(&self, base: Gp, index: Gp) -> Place {
        Place::Item {
            base,
            index: Index {
                reg: index,
                clean: false,
            },
            disp: 0,
        }
    }

    /// To `exit` if the function in the word at `at` of the cell `t` is not the builtin `id`. It changes both
    /// registers.
    fn builtin(
        &mut self,
        t: Gp,
        u: Gp,
        at: u32,
        id: u32,
        exit: ep9_masm::Label,
    ) -> Result<(), Refusal> {
        let h = self.l.getter;
        self.m.load64(t, near(t, at)?)?;
        self.m.check_cell(t, exit)?;
        self.m
            .br_byte(near(t, self.l.object.kind)?, h.function, false, exit)?;
        self.seams.native_at(&mut self.m, t, near(t, h.info)?)?;
        self.m.load32(u, near(t, h.id)?)?;
        Ok(self.m.br_int32(Cond::Ne, u, Src::Imm(id as i32), exit)?)
    }
}

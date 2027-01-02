//! The ops that read and write cells: the shape and array checks, the elements, the context slots.
//!
//! ```text
//!  Array ──shape id──> Shape { counts: elements kind, flags: frozen }
//!    │ length (an int32 Value)
//!    └ elements ─────> cell { kind byte, capacity, data: Values or raw doubles }
//!
//!  LoadElement a, i, cell      cell != 0 :  i < length ; load ; hole ?              (the hot path of a loop)
//!                              cell == 0 :  the full test
//!  full test                   i < length ; elements != undefined ; i < capacity ; kind byte ; hole ?
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | E1 | A bound test is on the low half of `length`. An array with a length of 2^31 or more is a dictionary, which [`CheckArray`](crate::ir::Op::CheckArray) never passes; and the full test compares with the capacity too, so no word outside the cell is read |
//! | E2 | A hole of a cell of doubles is one NaN. So the test of a double is "is it a NaN", and a cold block compares the bits |
//! | E3 | A store tests the element first: only an element that is there takes a store (it is no hole). Every test comes before the write |
//! | E4 | A cell of Values may belong to an array of an int32 kind. A value that is no int32 then goes through `step1`, which changes the kind. So the code reads the kind of the array, not only the cell |
//! | E5 | A cell of Values that takes a cell needs the barrier. A number, a boolean and `undefined` need none |
//! | E7 | An op that is `inside` has no test by the length. The full test still compares with the capacity: that the capacity is not below the length is known only below a [`DoubleElements`](crate::ir::Op::DoubleElements) that gave a cell |
//! | E6 | A cell of doubles gets one NaN only, so no store makes a hole by chance |

use ep9_facts::{ElementsKind, ElementsKindSet};
use ep9_masm::Label;

use crate::ir::{NodeId, Op, Repr, Stores};
use crate::mach::{Fp, Gp, Mach, Place, RtArg, Src, Src64};
use crate::regalloc::Loc;
use crate::request::Refusal;

use super::{Cold, Lower, NOT_BELOW, acc_below, near};

/// A cold part of an element op.
#[derive(Clone, Copy, Debug)]
pub(super) enum Arm {
    /// The full test of a load or a store whose [`Op::DoubleElements`] gave 0.
    Full { n: NodeId, back: Label },
    /// A loaded double is a NaN: is it the hole?
    Hole {
        value: Fp,
        temp: Gp,
        exit: Label,
        back: Label,
    },
    /// A stored double is a NaN.
    Nan { to: Place, back: Label },
    /// A double for a cell of an array of an int32 kind.
    Narrow { n: NodeId, to: Place, back: Label },
    /// The store runs in T0.
    Slow { n: NodeId, back: Label },
    /// The store that adds a field runs in T0. Then the object must have the shape `to`.
    Add { n: NodeId, to: u32, back: Label },
    /// The VM makes the new object: there is no room for it.
    New { n: NodeId, shape: u32, back: Label },
    /// The VM reads the unit of a string whose units are not in its cell.
    Unit { n: NodeId, back: Label },
}

/// The kinds whose cells take any Value.
fn general() -> u32 {
    let set = ElementsKindSet::of(ElementsKind::PackedElements);
    set.bits() as u32 | ElementsKindSet::of(ElementsKind::HoleyElements).bits() as u32
}

impl<M: Mach> Lower<'_, M> {
    pub(super) fn temps(&self, n: NodeId) -> Result<(Gp, Gp), Refusal> {
        match self.alloc(n).gp_temps[..] {
            [a, b] => Ok((a, b)),
            _ => Err(Refusal::Emit),
        }
    }

    pub(super) fn arm(&mut self, arm: Arm) -> Label {
        let label = self.m.new_label();
        self.cold.push(Cold::Memory { label, arm });
        label
    }

    pub(super) fn check_shape(&mut self, n: NodeId) -> Result<(), Refusal> {
        let Op::CheckShape {
            cell,
            shapes,
            handler,
        } = self.g.node(n).op
        else {
            return Err(Refusal::Emit);
        };
        // The key word names one shape. A site with more has them in a cell of its own (step S2).
        if shapes.len != 1 {
            return Err(Refusal::Mode);
        }
        let (of, key) = self.g.word(cell).ok_or(Refusal::Emit)?;
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        let (t, u) = self.temps(n)?;
        self.m.check_cell(a, exit)?;
        // The entry of another function of the unit.
        if let Some(function) = of {
            self.vector_of(t, function, exit)?;
            self.m.load64(u, self.ic_word(t, key + 1)?)?;
            self.m.br_eq64(u, Src64::Imm(handler), false, exit)?;
            self.m.load64(t, self.ic_word(t, key)?)?;
            self.m.load32(u, near(a, self.l.object.shape_id)?)?;
            self.m.br_int32(crate::ir::Cond::Ne, u, Src::Reg(t), exit)?;
            return Ok(self.m.mov(dst, a)?);
        }
        self.m.load_ic(t, key)?;
        self.m.load32(u, near(a, self.l.object.shape_id)?)?;
        self.m.br_int32(crate::ir::Cond::Ne, u, Src::Reg(t), exit)?;
        self.m.load_ic(t, key + 1)?;
        self.m.br_eq64(t, Src64::Imm(handler), false, exit)?;
        Ok(self.m.mov(dst, a)?)
    }

    /// `dst` = the elements kind of the array `a`; `t` = the address of its shape.
    fn elements_kind(&mut self, dst: Gp, t: Gp, a: Gp) -> Result<(), Refusal> {
        let o = self.l.object;
        self.m.shape(t, a, o.shape_id, o.cage_align)?;
        self.m.load32(dst, near(t, o.shape_counts)?)?;
        Ok(self.m.field32(dst, dst, o.shape_kind_shift, 4)?)
    }

    pub(super) fn check_array(&mut self, n: NodeId) -> Result<(), Refusal> {
        let Op::CheckArray { kinds, writable } = self.g.node(n).op else {
            return Err(Refusal::Emit);
        };
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        let (t, u) = self.temps(n)?;
        let o = self.l.object;
        self.m.check_cell(a, exit)?;
        self.m
            .br_byte(near(a, o.kind)?, self.l.array.kind, false, exit)?;
        self.elements_kind(u, t, a)?;
        self.m.br_not_in_mask(u, u32::from(kinds.bits()), exit)?;
        if writable {
            let flag = o.frozen as u32;
            if !flag.is_power_of_two() {
                return Err(Refusal::Emit);
            }
            self.m.load32(u, near(t, o.shape_flags)?)?;
            self.m.field32(u, u, flag.trailing_zeros(), 1)?;
            self.m.br_bool(u, true, exit)?;
        }
        Ok(self.m.mov(dst, a)?)
    }

    pub(super) fn double_elements(&mut self, n: NodeId) -> Result<(), Refusal> {
        let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
        let (length, t) = self.temps(n)?;
        let e = self.l.array;
        let (none, done) = (self.m.new_label(), self.m.new_label());
        self.m.load32(length, near(a, e.length)?)?;
        // `dst` may be `a`: this is the last read of it.
        self.m.load64(dst, near(a, e.elements)?)?;
        let undefined = Src64::Imm(self.l.values.undefined);
        self.m.br_eq64(dst, undefined, true, none)?;
        let kind = near(dst, self.l.object.kind)?;
        self.m.br_byte(kind, e.kind_doubles, false, none)?;
        self.m.load32(t, near(dst, e.capacity)?)?;
        // Out of the test if the capacity is not below the length.
        self.m.br_index(t, length, done)?;
        self.m.bind(none)?;
        self.m.imm64(dst, 0)?;
        Ok(self.m.bind(done)?)
    }

    // ---- elements ----

    /// `cell` = the elements cell of the array of the op `n`, with the index in its bounds. It changes `t`.
    fn bounds(&mut self, n: NodeId, cell: Gp, t: Gp) -> Result<(), Refusal> {
        let (a, i, exit) = (self.gp(n, 0)?, self.gp(n, 1)?, self.exit(n)?);
        let e = self.l.array;
        if !self.is_inside(n) {
            self.m.load32(t, near(a, e.length)?)?;
            self.m.br_index(i, t, exit)?;
        }
        self.m.load64(cell, near(a, e.elements)?)?;
        let undefined = Src64::Imm(self.l.values.undefined);
        self.m.br_eq64(cell, undefined, true, exit)?;
        self.m.load32(t, near(cell, e.capacity)?)?;
        Ok(self.m.br_index(i, t, exit)?)
    }

    /// The index of the element op `n` needs no test by the length (rule E7).
    fn is_inside(&self, n: NodeId) -> bool {
        matches!(
            self.g.node(n).op,
            Op::LoadElement { inside: true, .. } | Op::StoreElement { inside: true, .. }
        )
    }

    /// The element `i` of the cell `cell`.
    fn item(&self, cell: Gp, i: Gp) -> Result<Place, Refusal> {
        let disp = i32::try_from(self.l.array.data).map_err(|_| Refusal::Emit)?;
        Ok(Place::Item {
            base: cell,
            index: i,
            disp,
        })
    }

    /// The hot path of an element op with a [`Op::DoubleElements`]: the place of the element, below the
    /// bound test. A 0 goes to the full test.
    fn known_cell(&mut self, n: NodeId, i: usize, back: Label) -> Result<Place, Refusal> {
        let (a, index, cell) = (self.gp(n, 0)?, self.gp(n, 1)?, self.gp(n, i)?);
        let (exit, (t, _)) = (self.exit(n)?, self.temps(n)?);
        let full = self.arm(Arm::Full { n, back });
        self.m.br_eq64(cell, Src64::Imm(0), true, full)?;
        if !self.is_inside(n) {
            self.m.load32(t, near(a, self.l.array.length)?)?;
            self.m.br_index(index, t, exit)?;
        }
        self.item(cell, index)
    }

    pub(super) fn load_element(&mut self, n: NodeId) -> Result<(), Refusal> {
        let done = self.m.new_label();
        if self.g.node(n).ins.len() == 3 {
            let from = self.known_cell(n, 2, done)?;
            self.load_double(n, from)?;
        } else {
            self.load_full(n)?;
        }
        Ok(self.m.bind(done)?)
    }

    fn load_full(&mut self, n: NodeId) -> Result<(), Refusal> {
        let Op::LoadElement { stores, .. } = self.g.node(n).op else {
            return Err(Refusal::Emit);
        };
        let (i, exit) = (self.gp(n, 1)?, self.exit(n)?);
        let (cell, t) = self.temps(n)?;
        let e = self.l.array;
        self.bounds(n, cell, t)?;
        let kind = near(cell, self.l.object.kind)?;
        let from = self.item(cell, i)?;
        match stores {
            Stores::Values => {
                self.m.br_byte(kind, e.kind_values, false, exit)?;
                self.load_value(n, from)
            }
            Stores::Doubles => {
                self.m.br_byte(kind, e.kind_doubles, false, exit)?;
                self.load_double(n, from)
            }
            Stores::Both => {
                let (doubles, done) = (self.m.new_label(), self.m.new_label());
                self.m.br_byte(kind, e.kind_doubles, true, doubles)?;
                self.m.br_byte(kind, e.kind_values, false, exit)?;
                self.load_value(n, from)?;
                self.m.jmp(done)?;
                self.m.bind(doubles)?;
                self.load_double(n, from)?;
                Ok(self.m.bind(done)?)
            }
        }
    }

    /// The result of the load `n` from a cell of Values.
    fn load_value(&mut self, n: NodeId, from: Place) -> Result<(), Refusal> {
        let exit = self.exit(n)?;
        if self.repr(n) == Repr::Float64 {
            // The hole is no number.
            let (dst, (_, t)) = (self.fout(n)?, self.temps(n)?);
            self.m.load64(t, from)?;
            return Ok(self.m.check_number(dst, t, exit)?);
        }
        let dst = self.out(n)?;
        self.m.load64(dst, from)?;
        let hole = Src64::Imm(self.l.values.hole);
        Ok(self.m.br_eq64(dst, hole, true, exit)?)
    }

    /// The result of the load `n` from a cell of doubles.
    fn load_double(&mut self, n: NodeId, from: Place) -> Result<(), Refusal> {
        let (exit, (_, temp)) = (self.exit(n)?, self.temps(n)?);
        let number = self.repr(n) == Repr::Float64;
        let value = if number {
            self.fout(n)?
        } else {
            *self.alloc(n).fp_temps.first().ok_or(Refusal::Emit)?
        };
        self.m.fload(value, from)?;
        let back = self.m.new_label();
        let nan = self.arm(Arm::Hole {
            value,
            temp,
            exit,
            back,
        });
        self.m.br_nan(value, nan)?;
        self.m.bind(back)?;
        if !number {
            let dst = self.out(n)?;
            self.m.box_f64(dst, value)?;
        }
        Ok(())
    }

    pub(super) fn store_element(&mut self, n: NodeId) -> Result<(), Refusal> {
        let done = self.m.new_label();
        if self.g.node(n).ins.len() == 4 {
            let to = self.known_cell(n, 3, done)?;
            self.store_double(n, to, done)?;
        } else {
            self.store_full(n, done)?;
        }
        Ok(self.m.bind(done)?)
    }

    /// The full test of the store `n` and its write; `done` is the way back of the slow arm.
    fn store_full(&mut self, n: NodeId, done: Label) -> Result<(), Refusal> {
        let Op::StoreElement { stores, .. } = self.g.node(n).op else {
            return Err(Refusal::Emit);
        };
        let (i, exit) = (self.gp(n, 1)?, self.exit(n)?);
        let (cell, t) = self.temps(n)?;
        let e = self.l.array;
        self.bounds(n, cell, t)?;
        let kind = near(cell, self.l.object.kind)?;
        let to = self.item(cell, i)?;
        match stores {
            Stores::Values => {
                self.m.br_byte(kind, e.kind_values, false, exit)?;
                self.store_value(n, to, done)
            }
            Stores::Doubles => {
                self.m.br_byte(kind, e.kind_doubles, false, exit)?;
                self.store_double(n, to, done)
            }
            Stores::Both => {
                let (doubles, end) = (self.m.new_label(), self.m.new_label());
                self.m.br_byte(kind, e.kind_doubles, true, doubles)?;
                self.m.br_byte(kind, e.kind_values, false, exit)?;
                self.store_value(n, to, done)?;
                self.m.jmp(end)?;
                self.m.bind(doubles)?;
                self.store_double(n, to, done)?;
                Ok(self.m.bind(end)?)
            }
        }
    }

    /// The label of the slow arm of the store `n`.
    fn slow(&mut self, n: NodeId, back: Label) -> Label {
        match self.slow[n.index()] {
            Some(l) => l,
            None => {
                let l = self.arm(Arm::Slow { n, back });
                self.slow[n.index()] = Some(l);
                l
            }
        }
    }

    /// The value of the store `n`: its node, its form and its place.
    fn stored(&self, n: NodeId) -> Result<(NodeId, Repr, Loc), Refusal> {
        let v = *self.g.node(n).ins.get(2).ok_or(Refusal::Emit)?;
        let loc = *self.alloc(n).ins.get(2).ok_or(Refusal::Emit)?;
        Ok((v, self.repr(v), loc))
    }

    /// A write into a cell of doubles.
    fn store_double(&mut self, n: NodeId, to: Place, done: Label) -> Result<(), Refusal> {
        let (exit, (_, t)) = (self.exit(n)?, self.temps(n)?);
        let v = self.l.values;
        let hole = Src64::Imm(self.l.array.double_hole);
        self.m.load64(t, to)?;
        self.m.br_eq64(t, hole, true, exit)?;
        let temp = *self.alloc(n).fp_temps.first().ok_or(Refusal::Emit)?;
        let (value, form, loc) = self.stored(n)?;
        match (form, loc) {
            (_, Loc::Const) => {
                let bits = self.g.const_value(value).ok_or(Refusal::Emit)?;
                match v.as_number(bits) {
                    Some(d) => self.m.store_imm(d.to_bits(), to)?,
                    None => {
                        let slow = self.slow(n, done);
                        self.m.jmp(slow)?;
                    }
                }
            }
            (Repr::Int32, Loc::Gp(r)) => {
                self.m.int32_to_f64(temp, r)?;
                self.m.fstore(temp, to)?;
            }
            (Repr::Float64, Loc::Fp(r)) => {
                let back = self.m.new_label();
                let nan = self.arm(Arm::Nan { to, back });
                self.m.br_nan(r, nan)?;
                self.m.fstore(r, to)?;
                self.m.bind(back)?;
            }
            // A Value has the one NaN already.
            (Repr::Tagged, Loc::Gp(r)) => {
                let slow = self.slow(n, done);
                self.m.check_number(temp, r, slow)?;
                self.m.fstore(temp, to)?;
            }
            _ => return Err(Refusal::Emit),
        }
        Ok(())
    }

    /// A write into a cell of Values.
    fn store_value(&mut self, n: NodeId, to: Place, done: Label) -> Result<(), Refusal> {
        let (exit, a, (cell, t)) = (self.exit(n)?, self.gp(n, 0)?, self.temps(n)?);
        let v = self.l.values;
        self.m.load64(t, to)?;
        self.m.br_eq64(t, Src64::Imm(v.hole), true, exit)?;
        let (value, form, loc) = self.stored(n)?;
        match (form, loc) {
            (_, Loc::Const) => {
                let bits = self.g.const_value(value).ok_or(Refusal::Emit)?;
                if !v.is_int32(bits) {
                    let slow = self.slow(n, done);
                    self.elements_kind(t, t, a)?;
                    self.m.br_not_in_mask(t, general(), slow)?;
                }
                self.m.store_imm(bits, to)?;
            }
            (Repr::Int32, Loc::Gp(r)) => {
                self.m.box_int32(t, r)?;
                self.m.store64(t, to)?;
            }
            (Repr::Float64, Loc::Fp(r)) => {
                let back = self.m.new_label();
                let narrow = self.arm(Arm::Narrow { n, to, back });
                self.elements_kind(t, t, a)?;
                self.m.br_not_in_mask(t, general(), narrow)?;
                self.m.box_f64(t, r)?;
                self.m.store64(t, to)?;
                self.m.bind(back)?;
            }
            (Repr::Tagged, Loc::Gp(r)) => {
                let slow = self.slow(n, done);
                let write = self.m.new_label();
                let o = self.l.object;
                self.m.br_is_int32(r, true, write)?;
                self.elements_kind(t, t, a)?;
                self.m.br_not_in_mask(t, general(), slow)?;
                self.m.check_cell(r, write)?;
                let (heap, threshold) = (self.l.cx.heap, self.l.runtime.barrier_threshold);
                self.m.barrier(cell, o.gc_state, heap, threshold, slow)?;
                self.m.bind(write)?;
                self.m.store64(r, to)?;
            }
            _ => return Err(Refusal::Emit),
        }
        Ok(())
    }

    // ---- the cold parts ----

    pub(super) fn memory_arm(&mut self, arm: Arm) -> Result<(), Refusal> {
        let v = self.l.values;
        match arm {
            Arm::Full { n, back } => {
                match self.g.node(n).op {
                    Op::LoadElement { .. } => self.load_full(n)?,
                    _ => self.store_full(n, back)?,
                }
                self.m.jmp(back)?;
            }
            Arm::Hole {
                value,
                temp,
                exit,
                back,
            } => {
                let hole = Src64::Imm(self.l.array.double_hole);
                self.m.f64_to_bits(temp, value)?;
                self.m.br_eq64(temp, hole, true, exit)?;
                self.m.jmp(back)?;
            }
            Arm::Nan { to, back } => {
                self.m.store_imm(v.nan.wrapping_sub(v.double_offset), to)?;
                self.m.jmp(back)?;
            }
            Arm::Narrow { n, to, back } => {
                let slow = self.slow(n, back);
                let (_, Repr::Float64, Loc::Fp(r)) = self.stored(n)? else {
                    return Err(Refusal::Emit);
                };
                let (_, t) = self.temps(n)?;
                self.m.box_f64(t, r)?;
                self.m.br_is_int32(t, false, slow)?;
                self.m.store64(t, to)?;
                self.m.jmp(back)?;
            }
            Arm::Slow { n, back } => {
                self.store_slow(n)?;
                self.restore(n)?;
                self.m.jmp(back)?;
            }
            Arm::Add { n, to, back } => {
                self.store_slow(n)?;
                self.is_added(n, to)?;
                self.restore(n)?;
                self.m.jmp(back)?;
            }
            Arm::Unit { n, back } => {
                self.unit_slow(n)?;
                self.m.jmp(back)?;
            }
            Arm::New { n, shape, back } => {
                self.new_slow(n, shape)?;
                self.m.jmp(back)?;
            }
        }
        Ok(())
    }

    /// The slow arm: `step1` runs the store in T0, with the frame of before the store.
    fn store_slow(&mut self, n: NodeId) -> Result<(), Refusal> {
        let g = self.g;
        let acc = self.machine.acc;
        self.moves(&self.alloc(n).saves)?;
        // Rule W9.
        let below = acc_below(g, self.passed, self.alloc, n);
        if let Some(r) = below {
            let from = self.slot(r);
            self.m.copy(self.old_acc, from)?;
        }
        self.sync(n)?;
        let state = g.frame_of(n).ok_or(Refusal::Emit)?;
        let arg = match state.acc {
            None => RtArg::Imm(self.l.values.undefined),
            Some(_) if below.is_some() => {
                self.m.load64(acc, self.old_acc)?;
                RtArg::Reg(acc)
            }
            Some(v) => {
                let from = self.alloc(n).state.get(state.regs.len());
                self.boxed(acc, v, *from.ok_or(Refusal::Emit)?)?;
                RtArg::Reg(acc)
            }
        };
        self.enter_frames(n, &[acc])?;
        self.m.call_rt(self.l.rt.step1, self.off(n), arg)?;
        let label = self.m.new_label();
        self.m.br_eq64(acc, Src64::Imm(0), true, label)?;
        self.cold.push(Cold::Zero {
            label,
            off: self.off(n),
        });
        self.leave_frames(n)
    }

    /// `dst` = the Value of `v`, which is at `from`. Every register is saved: it may change them.
    fn boxed(&mut self, dst: Gp, v: NodeId, from: Loc) -> Result<(), Refusal> {
        let temp = *self.machine.fp.first().ok_or(Refusal::Emit)?;
        let form = self.repr(v);
        match (form, from) {
            (_, Loc::Const) => {
                let bits = self.g.const_value(v).ok_or(Refusal::Emit)?;
                self.m.imm64(dst, bits)?;
            }
            (_, Loc::Home(r)) => {
                let from = self.slot(r);
                self.m.load64(dst, from)?;
            }
            (Repr::Float64, Loc::Fp(r)) => self.m.box_f64(dst, r)?,
            (Repr::Float64, Loc::Spill(k)) => {
                self.m.fload(temp, Place::Spill(k))?;
                self.m.box_f64(dst, temp)?;
            }
            (_, Loc::Gp(_) | Loc::Spill(_)) => {
                let r = match from {
                    Loc::Gp(r) => r,
                    _ => {
                        self.move_value(v, from, Loc::Gp(dst))?;
                        dst
                    }
                };
                match form {
                    Repr::Tagged => self.m.mov(dst, r)?,
                    Repr::Int32 => self.m.box_int32(dst, r)?,
                    Repr::Bool => self.m.box_bool(dst, r)?,
                    _ => return Err(Refusal::Emit),
                }
            }
            _ => return Err(Refusal::Emit),
        }
        Ok(())
    }

    // ---- contexts ----

    pub(super) fn context_slot(
        &mut self,
        n: NodeId,
        depth: u32,
        index: u32,
    ) -> Result<(), Refusal> {
        let (dst, (next, t)) = (self.out(n)?, self.temps(n)?);
        let slot = self.context_place(n, (depth, index), next, t)?;
        Ok(self.m.load64(dst, slot.1)?)
    }

    /// The store of the value of `n`: its slow arm runs in T0 with the frame of before it.
    pub(super) fn store_context(
        &mut self,
        n: NodeId,
        depth: u32,
        index: u32,
        barrier: bool,
    ) -> Result<(), Refusal> {
        let (next, t) = self.temps(n)?;
        let (host, to) = self.context_place(n, (depth, index), next, t)?;
        let back = self.m.new_label();
        if barrier {
            let slow = self.arm(Arm::Slow { n, back });
            self.value_barrier(n, host, slow)?;
        }
        self.write(n, to, t)?;
        Ok(self.m.bind(back)?)
    }

    /// The context `depth` steps out from the input of `n`, in the input or in `next`, and the place of its slot.
    /// To the exit if there is none.
    fn context_place(
        &mut self,
        n: NodeId,
        (depth, index): (u32, u32),
        next: Gp,
        t: Gp,
    ) -> Result<(Gp, Place), Refusal> {
        let exit = self.exit(n)?;
        let c = self.l.context;
        let mut at = self.gp(n, 0)?;
        for step in 0..=depth {
            self.m.check_cell(at, exit)?;
            let kind = near(at, self.l.object.kind)?;
            self.m.br_byte(kind, c.kind, false, exit)?;
            if step < depth {
                self.m.load64(next, near(at, c.previous)?)?;
                at = next;
            }
        }
        self.m.load32(t, near(at, c.length)?)?;
        let limit = i32::try_from(index).map_err(|_| Refusal::Emit)?;
        // To the exit if the index is not below the length.
        self.m
            .br_int32(NOT_BELOW.swap(), t, Src::Imm(limit), exit)?;
        let slot = index.checked_mul(8).and_then(|o| o.checked_add(c.slots));
        Ok((at, near(at, slot.ok_or(Refusal::Emit)?)?))
    }
}

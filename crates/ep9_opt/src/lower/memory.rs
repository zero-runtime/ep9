//! The ops that read and write cells: the shape and array checks, the elements, the context slots.
//!
//! ```text
//!  Array ──shape id──> Shape { counts: elements kind, flags: frozen }
//!    │ length (an int32 Value)
//!    └ elements ─────> cell { kind byte, capacity, data: Values or raw doubles }
//!
//!  LoadElement a, i, data      i < length ; load ; hole ?                               (in a loop: `pass::hoist`)
//!  LoadElement a, i            the full test
//!  LoadElement a, i            packed kind ; i < length ; load                          (one kind seen: E10)
//!  full test                   elements != undefined ; i < capacity ; kind byte ; load ; hole ?
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | E1 | A bound test is on the low half of `length`. An array with a length of 2^31 or more is a dictionary, which [`CheckArray`](crate::ir::Op::CheckArray) never passes; and the full test compares with the capacity too, so no word outside the cell is read |
//! | E2 | A hole of a cell of doubles is one NaN. So the test of a double is "is it a NaN", and a cold block compares the bits |
//! | E3 | A store tests the element first: only an element that is there takes a store (it is no hole). Every test comes before the write |
//! | E4 | A cell of Values may belong to an array of an int32 kind. A value that is no int32 then goes through `step1`, which changes the kind. So the code reads the kind of the array, not only the cell |
//! | E5 | A cell of Values that takes a cell needs the barrier. A number, a boolean and `undefined` need none |
//! | E6 | A cell of doubles gets one NaN only, so no store makes a hole by chance |
//! | E7 | The full test compares the index with the capacity only: a slot at or past the length is a hole (`ep9_vm::elements::check`), and the op leaves for a hole. With an [`Op::Elements`] the test is one by the length, and none at all if the op is `inside` |
//! | E8 | [`Op::GrowElement`] also stores into a hole and at the length, if the cell has the room and the kind stays. All else goes through `step1`, which grows the cell or changes the kind. No JS runs there (`CheckGrows`), but for an index that is no index key: those leave |
//! | E9 | Only JS and the steps that run it take an element away. So an op on an element that the block read or wrote before, with no step between, has no test of the index, and a store no test of the old element |
//! | E10 | A packed array has an element for each index below its length, in a cell of the form of its kind (`ep9_vm::elements::check`). So a load where only one packed kind was seen tests the kind of the array and the length, and then it reads nothing of the cell but the element: the words before the elements are often in another line of the cache |

use ep9_facts::{ElementsKind, ElementsKindSet};
use ep9_masm::Label;

use crate::ir::elem::has_holes;
use crate::ir::{Cond, Int32Op, NodeId, Op, Repr, Stores, ViewType};
use crate::mach::{Bits, Fp, Gp, Index, Mach, Place, RtArg, Src, Src64};
use crate::regalloc::Loc;
use crate::request::Refusal;

use super::{Cold, Lower, NOT_BELOW, acc_below, near};

/// A cold part of an element op.
#[derive(Clone, Copy, Debug)]
pub(super) enum Arm {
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
    /// A double for a typed array is a NaN (`view.rs`).
    ViewNan {
        n: NodeId,
        ty: ViewType,
        back: Label,
    },
    /// A product of two int32 is 0: with a negative factor it is -0.
    Zero {
        a: Gp,
        b: Gp,
        exit: Label,
        back: Label,
    },
    /// The store runs in T0.
    Slow { n: NodeId, back: Label },
    /// The store that adds a field runs in T0. Then the object must have the shape `to`.
    Add { n: NodeId, to: u32, back: Label },
    /// The VM makes the new object: there is no room for it.
    New { n: NodeId, shape: u32, back: Label },
    /// The VM reads the unit of a string whose units are not in its cell.
    Unit { n: NodeId, back: Label },
}

/// No [`Op::Elements`] says anything of the kind.
const ANY: ElementsKindSet = ElementsKindSet::EMPTY;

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

    /// The one temp of an op with [`known_elements`](crate::ir::Graph::known_elements), or the second of two.
    fn last_temp(&self, n: NodeId) -> Result<Gp, Refusal> {
        self.alloc(n).gp_temps.last().copied().ok_or(Refusal::Emit)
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
        self.m.br_int32(Cond::Ne, u, Src::Reg(t), exit)?;
        self.m.load_ic(t, key + 1)?;
        self.m.br_eq64(t, Src64::Imm(handler), false, exit)?;
        Ok(self.m.mov(dst, a)?)
    }

    /// `dst` = the elements kind of the array `a`; `t` = the address of its shape.
    pub(super) fn elements_kind(&mut self, dst: Gp, t: Gp, a: Gp) -> Result<(), Refusal> {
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
        if kinds.is_empty() && !writable {
            return Ok(self.m.mov(dst, a)?);
        }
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

    pub(super) fn elements(&mut self, n: NodeId, kinds: ElementsKindSet) -> Result<(), Refusal> {
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        let &[length, cell, t] = &self.alloc(n).gp_temps[..] else {
            return Err(Refusal::Emit);
        };
        let form = Stores::of(kinds).ok_or(Refusal::Emit)?;
        let e = self.l.array;
        let [empty, done, room] = [0; 3].map(|_| self.m.new_label());
        self.m.load32(length, near(a, e.length)?)?;
        self.m.load64(cell, near(a, e.elements)?)?;
        self.m.br_int32(Cond::Eq, length, Src::Imm(0), empty)?;
        // The kind byte of the cell says the rest.
        if kinds != form.kinds() {
            self.elements_kind(t, t, a)?;
            self.m.br_not_in_mask(t, u32::from(kinds.bits()), exit)?;
        }
        let undefined = Src64::Imm(self.l.values.undefined);
        self.m.br_eq64(cell, undefined, true, exit)?;
        self.m.load32(t, near(cell, e.capacity)?)?;
        // It leaves the test if the capacity is not below the length.
        self.m.br_index(t, length, room)?;
        self.m.jmp(exit)?;
        self.m.bind(room)?;
        let kind = near(cell, self.l.object.kind)?;
        if form != Stores::Doubles {
            let doubles = self.m.new_label();
            if form == Stores::Both {
                self.m.br_byte(kind, e.kind_doubles, true, doubles)?;
            }
            self.m.br_byte(kind, e.kind_values, false, exit)?;
            self.m.mov(dst, cell)?;
            let bit = u32::from(form == Stores::Both);
            self.m.add_imm(dst, e.data + bit)?;
            self.m.jmp(done)?;
            self.m.bind(doubles)?;
        }
        if form != Stores::Values {
            if form == Stores::Doubles {
                self.m.br_byte(kind, e.kind_doubles, false, exit)?;
            }
            self.m.mov(dst, cell)?;
            self.m.add_imm(dst, e.data)?;
            self.m.jmp(done)?;
        }
        self.m.bind(empty)?;
        self.m.imm64(dst, 0)?;
        Ok(self.m.bind(done)?)
    }

    // ---- elements ----

    /// `cell` = the elements cell of the array of the op `n`, with the index in its capacity (rule E7). It
    /// changes `t`.
    fn bounds(&mut self, n: NodeId, cell: Gp, t: Gp) -> Result<(), Refusal> {
        let (a, i, exit) = (self.gp(n, 0)?, self.gp(n, 1)?, self.exit(n)?);
        let e = self.l.array;
        self.m.load64(cell, near(a, e.elements)?)?;
        let undefined = Src64::Imm(self.l.values.undefined);
        self.m.br_eq64(cell, undefined, true, exit)?;
        // Rule E9.
        if !self.g.is_there(n) {
            self.m.br_index_at(i, near(cell, e.capacity)?, t, exit)?;
        }
        Ok(())
    }

    /// The index of the element op or the view op `n`, below its test.
    pub(super) fn index(&mut self, n: NodeId) -> Result<Index, Refusal> {
        let reg = self.gp(n, 1)?;
        let &v = self.g.node(n).ins.get(1).ok_or(Refusal::Emit)?;
        let index = Index {
            reg,
            clean: self.clean[v.index()],
        };
        if self.req.tests.poison {
            self.m.prove_clean(index)?;
        }
        Ok(index)
    }

    /// The element of the op `n` in the cell `cell`.
    fn item(&mut self, cell: Gp, n: NodeId) -> Result<Place, Refusal> {
        let disp = i32::try_from(self.l.array.data).map_err(|_| Refusal::Emit)?;
        Ok(Place::Item {
            base: cell,
            index: self.index(n)?,
            disp,
        })
    }

    /// The place of the element of an op with an [`Op::Elements`] as its input `i`, below the bound test.
    /// `disp` goes to the address.
    fn known_cell(&mut self, n: NodeId, i: usize, disp: i32) -> Result<Place, Refusal> {
        let (index, base) = (self.index(n)?, self.gp(n, i)?);
        Ok(Place::Item { base, index, disp })
    }

    /// The bound test of an op with an [`Op::Elements`] (rules E7 and E9).
    fn known_bounds(&mut self, n: NodeId) -> Result<(), Refusal> {
        if !self.g.tests_index(n) {
            return Ok(());
        }
        let (a, index, exit) = (self.gp(n, 0)?, self.gp(n, 1)?, self.exit(n)?);
        // x86-64 compares with the memory and has no register for the length.
        let t = self.alloc(n).gp_temps.last().copied().unwrap_or(index);
        let length = near(a, self.l.array.length)?;
        Ok(self.m.br_index_at(index, length, t, exit)?)
    }

    pub(super) fn load_element(&mut self, n: NodeId) -> Result<(), Refusal> {
        let Some(kinds) = self.g.known_elements(n) else {
            return self.load_full(n);
        };
        self.known_bounds(n)?;
        let from = self.known_cell(n, 2, 0)?;
        match Stores::of(kinds) {
            Some(Stores::Doubles) => self.load_double(n, from, kinds),
            Some(Stores::Values) => self.load_value(n, from, kinds),
            _ => {
                let (values, done) = (self.m.new_label(), self.m.new_label());
                let (base, t) = (self.gp(n, 2)?, self.last_temp(n)?);
                self.m.field32(t, base, 0, 1)?;
                self.m.br_bool(t, true, values)?;
                self.load_double(n, from, kinds)?;
                self.m.jmp(done)?;
                self.m.bind(values)?;
                let from = self.known_cell(n, 2, -1)?;
                self.load_value(n, from, kinds)?;
                Ok(self.m.bind(done)?)
            }
        }
    }

    fn load_full(&mut self, n: NodeId) -> Result<(), Refusal> {
        let Op::LoadElement { stores, kinds, .. } = self.g.node(n).op else {
            return Err(Refusal::Emit);
        };
        let (i, exit) = (self.gp(n, 1)?, self.exit(n)?);
        let (cell, t) = self.temps(n)?;
        let e = self.l.array;
        // Rule E10.
        if !has_holes(kinds) && kinds.kinds().count() == 1 && !self.g.is_there(n) {
            let a = self.gp(n, 0)?;
            self.elements_kind(t, cell, a)?;
            self.m.br_not_in_mask(t, u32::from(kinds.bits()), exit)?;
            self.m.br_index_at(i, near(a, e.length)?, t, exit)?;
            self.m.load64(cell, near(a, e.elements)?)?;
            let from = self.item(cell, n)?;
            return match stores {
                Stores::Values => self.load_value(n, from, kinds),
                Stores::Doubles => self.load_double(n, from, kinds),
                Stores::Both => Err(Refusal::Emit),
            };
        }
        self.bounds(n, cell, t)?;
        let kind = near(cell, self.l.object.kind)?;
        let from = self.item(cell, n)?;
        match stores {
            Stores::Values => {
                self.m.br_byte(kind, e.kind_values, false, exit)?;
                self.load_value(n, from, ANY)
            }
            Stores::Doubles => {
                self.m.br_byte(kind, e.kind_doubles, false, exit)?;
                self.load_double(n, from, ANY)
            }
            Stores::Both => {
                let (doubles, done) = (self.m.new_label(), self.m.new_label());
                self.m.br_byte(kind, e.kind_doubles, true, doubles)?;
                self.m.br_byte(kind, e.kind_values, false, exit)?;
                self.load_value(n, from, ANY)?;
                self.m.jmp(done)?;
                self.m.bind(doubles)?;
                self.load_double(n, from, ANY)?;
                Ok(self.m.bind(done)?)
            }
        }
    }

    /// The result of the load `n` from a cell of Values, of an array with one of the kinds `kinds`.
    fn load_value(
        &mut self,
        n: NodeId,
        from: Place,
        kinds: ElementsKindSet,
    ) -> Result<(), Refusal> {
        let exit = self.exit(n)?;
        match self.repr(n) {
            // The hole is no number.
            Repr::Float64 => {
                let (dst, t) = (self.fout(n)?, self.last_temp(n)?);
                self.m.load64(t, from)?;
                Ok(self.m.check_number(dst, t, exit)?)
            }
            // The number is the low half of its Value.
            Repr::Int32 if ElementsKindSet::of(ElementsKind::PackedInt32) == kinds => {
                let dst = self.out(n)?;
                Ok(self.m.load64(dst, from)?)
            }
            Repr::Int32 => {
                let (dst, t) = (self.out(n)?, self.last_temp(n)?);
                self.m.load64(t, from)?;
                Ok(self.m.check_int32(dst, t, exit)?)
            }
            _ => {
                let dst = self.out(n)?;
                self.m.load64(dst, from)?;
                if has_holes(kinds) {
                    let hole = Src64::Imm(self.l.values.hole);
                    self.m.br_eq64(dst, hole, true, exit)?;
                }
                Ok(())
            }
        }
    }

    /// The result of the load `n` from a cell of doubles, of an array with one of the kinds `kinds`.
    fn load_double(
        &mut self,
        n: NodeId,
        from: Place,
        kinds: ElementsKindSet,
    ) -> Result<(), Refusal> {
        let exit = self.exit(n)?;
        let number = self.repr(n) == Repr::Float64;
        let value = if number {
            self.fout(n)?
        } else {
            *self.alloc(n).fp_temps.first().ok_or(Refusal::Emit)?
        };
        self.m.fload(value, from)?;
        if has_holes(kinds) {
            let (temp, back) = (self.last_temp(n)?, self.m.new_label());
            let nan = self.arm(Arm::Hole {
                value,
                temp,
                exit,
                back,
            });
            self.m.br_nan(value, nan)?;
            self.m.bind(back)?;
        }
        if !number {
            let dst = self.out(n)?;
            self.m.box_f64(dst, value)?;
        }
        Ok(())
    }

    pub(super) fn store_packed_double(&mut self, n: NodeId) -> Result<(), Refusal> {
        let to = self.known_cell(n, 3, 0)?;
        let value = self.fp(n, 2)?;
        let back = self.m.new_label();
        let nan = self.arm(Arm::Nan { to, back });
        self.m.br_nan(value, nan)?;
        self.m.fstore(value, to)?;
        Ok(self.m.bind(back)?)
    }

    pub(super) fn store_element(&mut self, n: NodeId) -> Result<(), Refusal> {
        let done = self.m.new_label();
        let Some(kinds) = self.g.known_elements(n) else {
            self.store_full(n, done)?;
            return Ok(self.m.bind(done)?);
        };
        self.known_bounds(n)?;
        let to = self.known_cell(n, 3, 0)?;
        match Stores::of(kinds) {
            Some(Stores::Doubles) => self.store_double(n, to, done)?,
            // An int32: each kind takes it.
            Some(Stores::Values) if self.stored(n)?.1 == Repr::Int32 => {
                self.store_value(n, to, done)?;
            }
            _ => return Err(Refusal::Emit),
        }
        Ok(self.m.bind(done)?)
    }

    /// The full test of the store `n` and its write; `done` is the way back of the slow arm.
    fn store_full(&mut self, n: NodeId, done: Label) -> Result<(), Refusal> {
        let Op::StoreElement { stores, .. } = self.g.node(n).op else {
            return Err(Refusal::Emit);
        };
        let exit = self.exit(n)?;
        let (cell, t) = self.temps(n)?;
        let e = self.l.array;
        self.bounds(n, cell, t)?;
        let kind = near(cell, self.l.object.kind)?;
        let to = self.item(cell, n)?;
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
        let v = self.l.values;
        self.old_element(n, to, self.l.array.double_hole)?;
        let temp = || self.alloc(n).fp_temps.first().copied().ok_or(Refusal::Emit);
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
                let temp = temp()?;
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
                let (temp, slow) = (temp()?, self.slow(n, done));
                self.m.check_number(temp, r, slow)?;
                self.m.fstore(temp, to)?;
            }
            _ => return Err(Refusal::Emit),
        }
        Ok(())
    }

    /// A write into a cell of Values.
    fn store_value(&mut self, n: NodeId, to: Place, done: Label) -> Result<(), Refusal> {
        let (v, t) = (self.l.values, self.last_temp(n)?);
        self.old_element(n, to, v.hole)?;
        let (value, form, loc) = self.stored(n)?;
        match (form, loc) {
            (_, Loc::Const) => {
                let bits = self.g.const_value(value).ok_or(Refusal::Emit)?;
                if !v.is_int32(bits) {
                    let slow = self.slow(n, done);
                    let a = self.gp(n, 0)?;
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
                let a = self.gp(n, 0)?;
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
                let a = self.gp(n, 0)?;
                self.elements_kind(t, t, a)?;
                self.m.br_not_in_mask(t, general(), slow)?;
                self.m.check_cell(r, write)?;
                let (cell, _) = self.temps(n)?;
                let (heap, threshold) = (self.l.cx.heap, self.l.runtime.barrier_threshold);
                self.m.barrier(cell, o.gc_state, heap, threshold, slow)?;
                self.m.bind(write)?;
                self.m.store64(r, to)?;
            }
            _ => return Err(Refusal::Emit),
        }
        Ok(())
    }

    // ---- elements that are not there ----

    pub(super) fn check_grows(&mut self, n: NodeId) -> Result<(), Refusal> {
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        let (t, u) = self.temps(n)?;
        let (o, e) = (self.l.object, self.l.array);
        self.m.load64(t, Place::Cx(self.l.cx.roots))?;
        self.m.load64(t, near(t, e.fuses)?)?;
        self.m.check_cell(t, exit)?;
        self.m.load32(u, near(t, e.no_elements)?)?;
        let intact = Src::Imm(e.intact as i32);
        self.m.br_int32(Cond::Ne, u, intact, exit)?;
        self.m.shape(t, a, o.shape_id, o.cage_align)?;
        self.m.load32(u, near(t, o.shape_flags)?)?;
        self.m.field32(u, u, e.extensible_bit, 1)?;
        self.m.br_bool(u, false, exit)?;
        // The header is 8 bytes.
        let (byte, bit) = e.prototype;
        self.m.load32(u, near(a, 4)?)?;
        let bit = byte.checked_sub(4).ok_or(Refusal::Emit)? * 8 + bit;
        self.m.field32(u, u, bit, 1)?;
        self.m.br_bool(u, true, exit)?;
        Ok(self.m.mov(dst, a)?)
    }

    /// Rule E8. The tests are those of `ep9_vm::keyed_ic::grow_in_place`.
    pub(super) fn grow_element(&mut self, n: NodeId, stores: Stores) -> Result<(), Refusal> {
        let (a, i) = (self.gp(n, 0)?, self.gp(n, 1)?);
        let (cell, t) = self.temps(n)?;
        let e = self.l.array;
        let (stored, done) = (self.m.new_label(), self.m.new_label());
        let slow = self.slow(n, done);
        self.m.load64(cell, near(a, e.elements)?)?;
        let undefined = Src64::Imm(self.l.values.undefined);
        self.m.br_eq64(cell, undefined, true, slow)?;
        self.m.br_index_at(i, near(cell, e.capacity)?, t, slow)?;
        // Past the length the kind can change.
        self.m.load32(t, near(a, e.length)?)?;
        self.m.br_int32(Cond::Gt, i, Src::Reg(t), slow)?;
        let kind = near(cell, self.l.object.kind)?;
        let to = self.item(cell, n)?;
        match stores {
            Stores::Values => {
                self.m.br_byte(kind, e.kind_values, false, slow)?;
                self.store_value(n, to, done)?;
            }
            Stores::Doubles => {
                self.m.br_byte(kind, e.kind_doubles, false, slow)?;
                self.store_double(n, to, done)?;
            }
            Stores::Both => {
                let doubles = self.m.new_label();
                self.m.br_byte(kind, e.kind_doubles, true, doubles)?;
                self.m.br_byte(kind, e.kind_values, false, slow)?;
                self.store_value(n, to, done)?;
                self.m.jmp(stored)?;
                self.m.bind(doubles)?;
                self.store_double(n, to, done)?;
            }
        }
        self.m.bind(stored)?;
        self.m.load32(t, near(a, e.length)?)?;
        self.m.br_int32(Cond::Lt, i, Src::Reg(t), done)?;
        self.m.int32(Int32Op::AddIn, t, i, Src::Imm(1), None)?;
        self.m
            .store_boxed(Repr::Int32, Bits::Gp(t), near(a, e.length)?)?;
        Ok(self.m.bind(done)?)
    }

    /// The store `n` leaves if the old element at `to` is a hole (rule E9).
    fn old_element(&mut self, n: NodeId, to: Place, hole: u64) -> Result<(), Refusal> {
        let grows = matches!(self.g.node(n).op, Op::GrowElement { .. });
        let packed = self
            .g
            .known_elements(n)
            .is_some_and(|kinds| !has_holes(kinds));
        if grows || packed || self.g.is_there(n) {
            return Ok(());
        }
        let (exit, t) = (self.exit(n)?, self.last_temp(n)?);
        self.m.load64(t, to)?;
        Ok(self.m.br_eq64(t, Src64::Imm(hole), true, exit)?)
    }

    // ---- the cold parts ----

    pub(super) fn memory_arm(&mut self, arm: Arm) -> Result<(), Refusal> {
        let v = self.l.values;
        match arm {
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
            Arm::ViewNan { n, ty, back } => {
                self.store_view_nan(n, ty)?;
                self.m.jmp(back)?;
            }
            Arm::Zero { a, b, exit, back } => {
                self.m.br_negative(a, b, exit)?;
                self.m.jmp(back)?;
            }
            Arm::Slow { n, back } => {
                if let Op::GrowElement { .. } = self.g.node(n).op {
                    let (i, exit) = (self.gp(n, 1)?, self.exit(n)?);
                    self.m.br_int32(Cond::Lt, i, Src::Imm(0), exit)?;
                    self.m.br_int32(Cond::Ge, i, Src::Imm(1 << 30), exit)?;
                }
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
        // Rule B2 of `pass/poll.rs`.
        if state.budget.is_some() {
            let places = &self.alloc(n).state;
            let to = Place::Cx(self.l.cx.budget);
            if state.budget_iv.is_some() && places.len() >= 2 {
                let to_exit = |loc: Loc| match loc {
                    Loc::Gp(r) => Ok(crate::mach::ExitLoc::Reg(r)),
                    Loc::Spill(k) => Ok(crate::mach::ExitLoc::Spill(k)),
                    Loc::Home(r) => Ok(crate::mach::ExitLoc::Frame(self.l.frame.slot(r))),
                    _ => Err(Refusal::Emit),
                };
                let base = to_exit(places[places.len() - 2])?;
                let iv = to_exit(places[places.len() - 1])?;
                self.m.exit_chunk_store(base, iv, self.l.cx.budget)?;
            } else {
                match places.last() {
                    Some(&Loc::Gp(r)) => self.m.store64(r, to)?,
                    Some(&Loc::Spill(k)) => self.m.copy(to, Place::Spill(k))?,
                    _ => return Err(Refusal::Emit),
                }
            }
        }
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
        let ctx_node = self.g.node(n).ins[0];
        let cur_block = self.g.node(n).block;
        let already_ok = depth == 0 && self.ctx_already_checked(cur_block, ctx_node, index);
        if !already_ok {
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
            if depth == 0 {
                self.ctx_checked.push((cur_block, ctx_node, index));
            }
        }
        let slot = index.checked_mul(8).and_then(|o| o.checked_add(c.slots));
        Ok((at, near(at, slot.ok_or(Refusal::Emit)?)?))
    }

    /// True if a dominating depth-0 context check already proved `ctx_node` is a Context cell
    /// whose immutable length is above `index`.
    fn ctx_already_checked(
        &self,
        cur_block: crate::ir::BlockId,
        ctx_node: NodeId,
        index: u32,
    ) -> bool {
        let op = self.g.node(ctx_node).op;
        let g = self.g;
        let same_ctx = |prev: NodeId| -> bool {
            if prev == ctx_node {
                return true;
            }
            match (g.node(prev).op, op) {
                (
                    Op::FrameWord(crate::ir::FrameWord::Context),
                    Op::FrameWord(crate::ir::FrameWord::Context),
                ) => self.fixed_ctx,
                (Op::ContextOf(a), Op::ContextOf(b)) => a == b,
                (Op::FunctionContext, Op::FunctionContext) => g
                    .node(prev)
                    .ins
                    .first()
                    .zip(g.node(ctx_node).ins.first())
                    .is_some_and(|(&a, &b)| g.js(a) == g.js(b)),
                _ => false,
            }
        };
        self.ctx_checked.iter().any(|&(b, prev, prev_i)| {
            prev_i >= index && self.passed.analysis.dominates(b, cur_block) && same_ctx(prev)
        })
    }
}

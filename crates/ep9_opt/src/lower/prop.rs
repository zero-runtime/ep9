//! The ops of the named properties: the checks by ShapeId, the field stores, the added field.
//!
//! ```text
//!  CheckShapes o      o is a cell ; the 32 bits at +shape_id are one of the ids
//!  CheckIs o          t = cell (HeapConst) ; o is t
//!  CheckValid         t = cell (HeapConst) ; its state word says valid ; out = holder (HeapConst)
//!  LoadCases o        for each case: its ids, else the next case ; [its cell is valid] ; the load
//!  StoreField o, v    [v is a cell: does the store need the barrier? then the slow arm] ; the store
//!  AddField o, v      the barrier of o ; [out of line: room in SLOTS, the barrier of SLOTS] ;
//!                     the value ; the ShapeId
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | Q1 | Every test comes before the first write. So the slow arm of a store starts with the state of before the store, and `step1` runs the whole instruction |
//! | Q2 | The barrier is that of T1: the state byte of the cell that is written, against the threshold of the heap. A new shape is a cell in its object, so [`Op::AddField`](crate::ir::Op::AddField) tests the object also for a number |
//! | Q3 | The value is there before the shape says so |
//! | Q4 | After `step1` added a field, the shape is compared with the one that the graph counts on. If it is another one, T0 goes on at the next instruction through a stub of its own (`exit.rs`) |
//! | Q5 | A capacity is an int32 Value: its low half is the number |

use ep9_masm::Label;

use crate::ir::{CaseList, Cond, FieldAt, Get, IdSet, NodeId, RealmCell, Repr, Ty};
use crate::mach::{Gp, Mach, Place, Src, Src64};
use crate::regalloc::Loc;
use crate::request::Refusal;

use super::exit::ExitSite;
use super::memory::Arm;
use super::{Lower, near};

impl<M: Mach> Lower<'_, M> {
    pub(super) fn realm(&mut self, dst: Gp, cell: RealmCell) -> Result<(), Refusal> {
        let c = &self.l.cx;
        match cell {
            RealmCell::Global => self.m.load64(dst, Place::Cx(c.global_this))?,
            RealmCell::Lexical => {
                self.m.load64(dst, Place::Cx(c.realm))?;
                let record = near(dst, self.l.object.realm_lexical)?;
                self.m.load64(dst, record)?;
            }
        }
        Ok(())
    }

    /// To `exit` if input 0 of `n` can be no cell and is none.
    fn cell_test(&mut self, n: NodeId, a: Gp, exit: Label) -> Result<(), Refusal> {
        let v = *self.g.node(n).ins.first().ok_or(Refusal::Emit)?;
        if !self.g.node(v).ty.is(Ty::CELL) {
            self.m.check_cell(a, exit)?;
        }
        Ok(())
    }

    /// To `out` if the cell `a` has none of the shapes `ids`.
    fn has_shape(&mut self, a: Gp, ids: IdSet, out: Label) -> Result<(), Refusal> {
        let at = near(a, self.l.object.shape_id)?;
        Ok(self.m.br_none32(at, self.g.ids_of(ids), out)?)
    }

    pub(super) fn check_shapes(&mut self, n: NodeId, ids: IdSet) -> Result<(), Refusal> {
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        self.cell_test(n, a, exit)?;
        self.has_shape(a, ids, exit)?;
        Ok(self.m.mov(dst, a)?)
    }

    /// To `exit` if the validity cell `cell` is not valid. It changes `t`.
    fn is_valid(&mut self, cell: u32, t: Gp, exit: Label) -> Result<(), Refusal> {
        let o = self.l.object;
        self.m.heap_const(t, cell)?;
        let state = near(t, o.validity_state)?;
        Ok(self.m.br_none32(state, &[o.validity_valid as u32], exit)?)
    }

    pub(super) fn temp(&self, n: NodeId) -> Result<Gp, Refusal> {
        self.alloc(n).gp_temps.first().copied().ok_or(Refusal::Emit)
    }

    pub(super) fn check_valid(&mut self, n: NodeId, cell: u32, holder: u32) -> Result<(), Refusal> {
        let (t, exit) = (self.temp(n)?, self.exit(n)?);
        self.is_valid(cell, t, exit)?;
        if holder != cell {
            let dst = self.out(n)?;
            self.m.heap_const(dst, holder)?;
        }
        Ok(())
    }

    /// The Value is the live cell `cell`: one compare with its address.
    pub(super) fn check_is(&mut self, n: NodeId, cell: u32) -> Result<(), Refusal> {
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        let t = self.temp(n)?;
        self.m.heap_const(t, cell)?;
        self.m.br_eq64(a, Src64::Reg(t), false, exit)?;
        Ok(self.m.mov(dst, a)?)
    }

    pub(super) fn check_string(&mut self, n: NodeId) -> Result<(), Refusal> {
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        self.cell_test(n, a, exit)?;
        let o = self.l.object;
        self.m
            .br_byte_above(near(a, o.kind)?, o.string_last, true, exit)?;
        Ok(self.m.mov(dst, a)?)
    }

    /// Each cell that is a language value and no object has a kind below that of the first object.
    pub(super) fn check_object(&mut self, n: NodeId) -> Result<(), Refusal> {
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        self.cell_test(n, a, exit)?;
        let o = self.l.object;
        let last = o.first_object.checked_sub(1).ok_or(Refusal::Emit)?;
        self.m.br_byte_above(near(a, o.kind)?, last, false, exit)?;
        Ok(self.m.mov(dst, a)?)
    }

    /// ToBoolean of any Value: a string, a BigInt, another cell, a number, an immediate. `dst` may be `a`.
    pub(super) fn truthy(&mut self, n: NodeId) -> Result<(), Refusal> {
        let (dst, a) = (self.out(n)?, self.gp(n, 0)?);
        let t = self.alloc(n).fp_temps.first().copied();
        let t = t.ok_or(Refusal::Emit)?;
        let (o, v) = (self.l.object, self.l.values);
        let kind = near(a, o.kind)?;
        let m = &mut self.m;
        let (value, other, digits, word, immediate, done) = (
            m.new_label(),
            m.new_label(),
            m.new_label(),
            m.new_label(),
            m.new_label(),
            m.new_label(),
        );
        m.check_cell(a, value)?;
        m.br_byte_above(kind, o.string_last, true, other)?;
        m.load32(dst, near(a, o.string_length)?)?;
        m.bind(word)?;
        m.set_int32(dst, Cond::Ne, dst, Src::Imm(0))?;
        m.jmp(done)?;
        m.bind(other)?;
        m.br_byte(kind, o.bigint, true, digits)?;
        m.imm32(dst, 1)?;
        m.jmp(done)?;
        m.bind(digits)?;
        m.load32(dst, near(a, o.bigint_length)?)?;
        m.jmp(word)?;
        m.bind(value)?;
        m.check_number(t, a, immediate)?;
        m.set_truthy_f64(dst, t)?;
        m.jmp(done)?;
        m.bind(immediate)?;
        m.set_eq64(dst, a, Src64::Imm(v.true_))?;
        Ok(m.bind(done)?)
    }

    /// `dst` = the field `at` of the object `a`; `dst` may be `a`.
    fn load_field(&mut self, dst: Gp, a: Gp, at: FieldAt) -> Result<(), Refusal> {
        match at {
            FieldAt::Inside(offset) => self.m.load64(dst, near(a, offset)?)?,
            FieldAt::Outside(offset) => {
                self.m.load64(dst, near(a, self.l.object.slots)?)?;
                self.m.load64(dst, near(dst, offset)?)?;
            }
        }
        Ok(())
    }

    /// The label of the next case, which is `exit` below the last one.
    fn next_case(&mut self, last: bool, exit: Label) -> Label {
        if last { exit } else { self.m.new_label() }
    }

    pub(super) fn load_cases(&mut self, n: NodeId, list: CaseList) -> Result<(), Refusal> {
        let g = self.g;
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        let t = self.temp(n)?;
        self.cell_test(n, a, exit)?;
        let done = self.m.new_label();
        let cases = g.cases_of(list);
        for (i, c) in cases.iter().enumerate() {
            let last = i + 1 == cases.len();
            let next = self.next_case(last, exit);
            self.has_shape(a, c.ids, next)?;
            match c.get {
                Get::Own(at) => self.load_field(dst, a, at)?,
                Get::Holder { holder, cell, at } => {
                    self.is_valid(cell, t, exit)?;
                    self.m.heap_const(t, holder)?;
                    self.load_field(dst, t, at)?;
                }
                Get::Missing { cell } => {
                    self.is_valid(cell, t, exit)?;
                    self.m.imm64(dst, self.l.values.undefined)?;
                }
            }
            if !last {
                self.m.jmp(done)?;
                self.m.bind(next)?;
            }
        }
        Ok(self.m.bind(done)?)
    }

    // ---- stores ----

    /// The value of the store `n`: its node, its form and its place.
    fn new_value(&self, n: NodeId) -> Result<(NodeId, Repr, Loc), Refusal> {
        let v = *self.g.node(n).ins.get(1).ok_or(Refusal::Emit)?;
        let loc = *self.alloc(n).ins.get(1).ok_or(Refusal::Emit)?;
        Ok((v, self.repr(v), loc))
    }

    /// The cell and the place of the field `at` of `a`: `t` gets the SLOTS cell.
    fn field_place(&mut self, a: Gp, at: FieldAt, t: Gp) -> Result<(Gp, Place), Refusal> {
        Ok(match at {
            FieldAt::Inside(offset) => (a, near(a, offset)?),
            FieldAt::Outside(offset) => {
                self.m.load64(t, near(a, self.l.object.slots)?)?;
                (t, near(t, offset)?)
            }
        })
    }

    /// The barrier test of a store into the cell `host`.
    fn barrier(&mut self, host: Gp, slow: Label) -> Result<(), Refusal> {
        let (state, heap) = (self.l.object.gc_state, self.l.cx.heap);
        let threshold = self.l.runtime.barrier_threshold;
        Ok(self.m.barrier(host, state, heap, threshold, slow)?)
    }

    /// The barrier test of a store of the value of `n` into `host`, if the value is a cell.
    fn value_barrier(&mut self, n: NodeId, host: Gp, slow: Label) -> Result<(), Refusal> {
        let (v, form, loc) = self.new_value(n)?;
        // A constant is no cell (rule G2 of the graph).
        let (Repr::Tagged, Loc::Gp(r)) = (form, loc) else {
            return Ok(());
        };
        let ty = self.g.node(v).ty;
        if ty.disjoint(Ty::CELL) {
            return Ok(());
        }
        let none = self.m.new_label();
        if !ty.is(Ty::CELL) {
            self.m.check_cell(r, none)?;
        }
        self.barrier(host, slow)?;
        Ok(self.m.bind(none)?)
    }

    /// `[to]` = the value of `n` as a Value. It changes `u`.
    fn write(&mut self, n: NodeId, to: Place, u: Gp) -> Result<(), Refusal> {
        let (v, form, loc) = self.new_value(n)?;
        match (form, loc) {
            (_, Loc::Const) => {
                let bits = self.g.const_value(v).ok_or(Refusal::Emit)?;
                self.m.store_imm(bits, to)?;
            }
            (Repr::Int32, Loc::Gp(r)) => {
                self.m.box_int32(u, r)?;
                self.m.store64(u, to)?;
            }
            (Repr::Float64, Loc::Fp(r)) => {
                self.m.box_f64(u, r)?;
                self.m.store64(u, to)?;
            }
            (Repr::Tagged, Loc::Gp(r)) => self.m.store64(r, to)?,
            _ => return Err(Refusal::Emit),
        }
        Ok(())
    }

    pub(super) fn store_field(
        &mut self,
        n: NodeId,
        at: FieldAt,
        barrier: bool,
    ) -> Result<(), Refusal> {
        let (a, (t, u)) = (self.gp(n, 0)?, self.temps(n)?);
        let (host, to) = self.field_place(a, at, t)?;
        let back = self.m.new_label();
        if barrier {
            let slow = self.arm(Arm::Slow { n, back });
            self.value_barrier(n, host, slow)?;
        }
        self.write(n, to, u)?;
        Ok(self.m.bind(back)?)
    }

    pub(super) fn store_cases(
        &mut self,
        n: NodeId,
        list: CaseList,
        barrier: bool,
    ) -> Result<(), Refusal> {
        let g = self.g;
        let (a, exit, (t, u)) = (self.gp(n, 0)?, self.exit(n)?, self.temps(n)?);
        self.cell_test(n, a, exit)?;
        let back = self.m.new_label();
        let slow = if barrier {
            Some(self.arm(Arm::Slow { n, back }))
        } else {
            None
        };
        let cases = g.cases_of(list);
        for (i, c) in cases.iter().enumerate() {
            let Get::Own(at) = c.get else {
                return Err(Refusal::Emit);
            };
            let last = i + 1 == cases.len();
            let next = self.next_case(last, exit);
            self.has_shape(a, c.ids, next)?;
            let (host, to) = self.field_place(a, at, t)?;
            if let Some(slow) = slow {
                self.value_barrier(n, host, slow)?;
            }
            self.write(n, to, u)?;
            if !last {
                self.m.jmp(back)?;
                self.m.bind(next)?;
            }
        }
        Ok(self.m.bind(back)?)
    }

    pub(super) fn add_field(&mut self, n: NodeId, to: IdSet, at: FieldAt) -> Result<(), Refusal> {
        let &[id] = self.g.ids_of(to) else {
            return Err(Refusal::Emit);
        };
        let (a, (t, u)) = (self.gp(n, 0)?, self.temps(n)?);
        let back = self.m.new_label();
        let slow = self.arm(Arm::Add { n, to: id, back });
        self.barrier(a, slow)?;
        let (host, place) = self.field_place(a, at, t)?;
        if let FieldAt::Outside(offset) = at {
            let o = self.l.object;
            let index = offset.checked_sub(o.slots_data).ok_or(Refusal::Emit)? / 8;
            let index = i32::try_from(index).map_err(|_| Refusal::Emit)?;
            self.m.check_cell(host, slow)?;
            self.m.load32(u, near(host, o.slots_capacity)?)?;
            self.m.br_int32(Cond::Le, u, Src::Imm(index), slow)?;
            self.value_barrier(n, host, slow)?;
        }
        self.write(n, place, u)?;
        let shape = near(a, self.l.object.shape_id)?;
        self.m.store32_imm(id, shape)?;
        Ok(self.m.bind(back)?)
    }

    /// Rule Q4, below the step of `n`, with the registers of the cold block free.
    pub(super) fn is_added(&mut self, n: NodeId, to: u32) -> Result<(), Refusal> {
        let g = self.g;
        let object = g.js(*g.node(n).ins.first().ok_or(Refusal::Emit)?);
        let state = g.frame_of(n).ok_or(Refusal::Emit)?;
        let mut regs = state.regs.iter();
        let (r, _) = regs
            .find(|&&(_, v)| g.js(v) == object)
            .ok_or(Refusal::Emit)?;
        let from = self.slot(*r);
        let label = self.m.new_label();
        self.lost.push(ExitSite { guard: n, label });
        if self.req.tests.lose_add {
            return Ok(self.m.jmp(label)?);
        }
        let acc = self.machine.acc;
        self.m.load64(acc, from)?;
        let shape = near(acc, self.l.object.shape_id)?;
        Ok(self.m.br_none32(shape, &[to], label)?)
    }
}

//! The ops of the named properties: the checks by ShapeId, the field stores, the added field.
//!
//! ```text
//!  CheckShapes o      o is a cell ; the 32 bits at +shape_id are one of the ids
//!  CheckIs o          t = cell (HeapConst or a link) ; o is t
//!  CheckValid         t = cell (HeapConst or a link) ; its state word says valid ; out = holder (HeapConst)
//!  LoadCases o        for each case: its ids, else the next case ; [its cell is valid] ; the load
//!  StoreField o, v    [v is a cell: does the store need the barrier? then the slow arm] ; the store
//!  NewObject          room in the TLAB, else the VM makes it ; its bit in the page ; word 0
//!  InitField o, v     the store, with no barrier
//!  CheckKnown         the link has a shape
//!  CheckPrototype f   its SLOTS cell is no property table ; the first word in it is the live cell
//!  AddField o, v      the barrier of o ; [out of line: room in SLOTS, the barrier of SLOTS] ;
//!                     the value ; the ShapeId
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | Q1 | Every test comes before the first write. So the slow arm of a store starts with the state of before the store, and `step1` runs the whole instruction |
//! | Q2 | The barrier is that of T1: the state byte of the cell that is written, against the threshold of the heap. A new shape is a cell in its object, so [`Op::AddField`] tests the object also for a number |
//! | Q3 | The value is there before the shape says so |
//! | Q4 | After `step1` added a field, the shape is compared with the one that the graph counts on. If it is another one, T0 goes on at the next instruction through a stub of its own (`exit.rs`) |
//! | Q6 | A new object is a cell in the room of the TLAB, whose words are all `undefined` already. Its word 0 comes with its shape, and its bit in the page says that a cell starts there. A GC sees it only at a later safepoint |
//! | Q5 | A capacity is an int32 Value: its low half is the number |

use ep9_masm::Label;

use crate::ir::{CaseList, Cond, FieldAt, Get, IdSet, NodeId, Op, RealmCell, Repr, Ty};
use crate::mach::{Gp, Mach, Place, Room, RtArg, Src, Src64};
use crate::regalloc::Loc;
use crate::request::{CompileRequest, Refusal, Target};

use super::exit::ExitSite;
use super::memory::Arm;
use super::{Lower, near};

/// Where the links of a unit are ([`LiveIds`](crate::request::LiveIds), rule I9): the value words of the slots
/// behind those of the function.
#[derive(Clone, Copy, Debug)]
pub(super) struct Links {
    first: u32,
    each: u32,
    /// The slots of the function, in front of the links.
    slots: u32,
}

impl Links {
    pub(super) fn of(req: &CompileRequest<'_>) -> Option<Links> {
        req.live?;
        let f = &req.layout.feedback;
        let slots = u32::try_from(req.slot_kinds.len()).ok()?;
        (req.target != Target::Jit).then(|| Links {
            first: (slots * f.slot_size + f.value) / 8,
            each: f.slot_size / 8,
            slots,
        })
    }

    /// The slot of link 0.
    pub(super) fn slots(self) -> u32 {
        self.slots
    }

    /// The feedback word of the link `k`.
    fn word(self, k: u32) -> Result<u32, Refusal> {
        let word = k
            .checked_mul(self.each)
            .and_then(|w| w.checked_add(self.first));
        word.ok_or(Refusal::Emit)
    }
}

/// True if the code of `op` reads a link in a unit.
pub(super) const fn has_link(op: Op) -> bool {
    matches!(
        op,
        Op::CheckShapes(_)
            | Op::CheckValid { .. }
            | Op::CheckIs(_)
            | Op::Is(_)
            | Op::ContextOf(_)
            | Op::LoadCases(_)
            | Op::StoreCases { .. }
            | Op::AddField { .. }
            | Op::NewObject { .. }
            | Op::CheckKnown(_)
            | Op::CheckPrototype { .. }
    )
}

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
        let g = self.g;
        self.none_of(at, g.ids_of(ids), out)
    }

    // ---- links: the live ids of a unit ----

    /// To `out` if the ShapeId at `at` is none of `ids`.
    fn none_of(&mut self, at: Place, ids: &[u32], out: Label) -> Result<(), Refusal> {
        let Some(links) = self.links else {
            return Ok(self.m.br_none32(at, ids, out)?);
        };
        self.used.extend(ids);
        let words = ids.iter().map(|&id| links.word(id));
        let words: Vec<u32> = words.collect::<Result<_, _>>()?;
        Ok(self.m.br_none_ic(at, &words, out)?)
    }

    /// `dst` = the live cell `index`.
    pub(super) fn live_cell(&mut self, dst: Gp, index: u32) -> Result<(), Refusal> {
        match self.links {
            None => self.m.heap_const(dst, index)?,
            Some(links) => {
                self.used.insert(index);
                self.m.load_ic(dst, links.word(index)?)?;
            }
        }
        Ok(())
    }

    /// The ShapeId at `at` = `id`. It may change `u`.
    fn put_shape(&mut self, id: u32, at: Place, u: Gp) -> Result<(), Refusal> {
        match self.links {
            None => self.m.store32_imm(id, at)?,
            Some(links) => {
                self.used.insert(id);
                self.m.load_ic(u, links.word(id)?)?;
                self.m.store32(u, at)?;
            }
        }
        Ok(())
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
        self.live_cell(t, cell)?;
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
            self.live_cell(dst, holder)?;
        }
        Ok(())
    }

    /// The Value is the live cell `cell`: one compare with its address.
    pub(super) fn check_is(&mut self, n: NodeId, cell: u32) -> Result<(), Refusal> {
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        let t = self.temp(n)?;
        self.live_cell(t, cell)?;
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

    /// The kind of the cell, and what the iterator gives.
    pub(super) fn check_iter(&mut self, n: NodeId) -> Result<(), Refusal> {
        let (dst, a, exit) = (self.out(n)?, self.gp(n, 0)?, self.exit(n)?);
        self.cell_test(n, a, exit)?;
        let (o, (t, _)) = (self.l.object, self.temps(n)?);
        self.m
            .br_byte(near(a, o.kind)?, o.iterator_kind, false, exit)?;
        self.m.load64(t, near(a, o.iterator_gives)?)?;
        let values = Src64::Imm(self.l.values.int32(0));
        self.m.br_eq64(t, values, false, exit)?;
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
                    self.live_cell(t, holder)?;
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
    pub(super) fn value_barrier(
        &mut self,
        n: NodeId,
        host: Gp,
        slow: Label,
    ) -> Result<(), Refusal> {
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
    pub(super) fn write(&mut self, n: NodeId, to: Place, u: Gp) -> Result<(), Refusal> {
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
        self.put_shape(id, shape, u)?;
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
        if state.inline.is_some() {
            self.cold.push(super::Cold::Lost { label, n });
        } else {
            self.lost.push(ExitSite { guard: n, label });
        }
        if self.req.tests.lose_add {
            return Ok(self.m.jmp(label)?);
        }
        let acc = self.machine.acc;
        self.m.load64(acc, from)?;
        let shape = near(acc, self.l.object.shape_id)?;
        self.none_of(shape, &[to], label)
    }

    // ---- strings ----

    /// Q8. The units of a string are in its cell, or in the first one of its parts if the index is below the length of
    /// that one. Each other string goes to the VM, which makes a rope flat.
    pub(super) fn code_unit(&mut self, n: NodeId) -> Result<(), Refusal> {
        let (dst, a, i) = (self.out(n)?, self.gp(n, 0)?, self.gp(n, 1)?);
        let (exit, (t, u), o) = (self.exit(n)?, self.temps(n)?, self.l.object);
        let (back, flat, wide) = (self.m.new_label(), self.m.new_label(), self.m.new_label());
        let slow = self.arm(Arm::Unit { n, back });
        self.m.load32(t, near(a, o.string_length)?)?;
        self.m.br_index(i, t, exit)?;
        self.m.mov(u, a)?;
        let kind = near(u, o.kind)?;
        self.m.br_byte_above(kind, o.string_wide, false, flat)?;
        self.m.br_byte_above(kind, o.string_linked, true, slow)?;
        self.m.br_byte(kind, o.string_slice, true, slow)?;
        self.m.load64(u, near(u, o.string_first)?)?;
        self.m.load32(t, near(u, o.string_length)?)?;
        self.m.br_index(i, t, slow)?;
        self.m.br_byte_above(kind, o.string_wide, true, slow)?;
        self.m.bind(flat)?;
        self.m.br_byte(kind, o.string_wide, true, wide)?;
        self.m.load_unit(dst, near(u, o.string_data)?, i, false)?;
        self.m.jmp(back)?;
        self.m.bind(wide)?;
        self.m.load_unit(dst, near(u, o.string_data)?, i, true)?;
        Ok(self.m.bind(back)?)
    }

    /// The cold part, with the frame of before the instruction. It runs no JS, but it may be a GC.
    pub(super) fn unit_slow(&mut self, n: NodeId) -> Result<(), Refusal> {
        let (dst, acc) = (self.out(n)?, self.machine.acc);
        let args = RtArg::Pair(self.gp(n, 0)?, self.gp(n, 1)?);
        self.moves(&self.alloc(n).saves)?;
        self.sync(n)?;
        self.m
            .call_rt(self.l.rt.code_unit, self.g.node(n).bc, args)?;
        self.poison_registers(n)?;
        self.m.mov(dst, acc)?;
        for m in &self.alloc(n).saves {
            self.move_value(m.value, m.to, m.from)?;
        }
        Ok(())
    }

    // ---- new objects ----

    /// Q6. The high half of word 0 of a new object.
    fn header(&self, capacity: u16) -> u32 {
        self.l.tlab.header | u32::from(capacity) << 16
    }

    pub(super) fn new_object(
        &mut self,
        n: NodeId,
        shape: IdSet,
        capacity: u16,
        size: u16,
    ) -> Result<(), Refusal> {
        let &[id] = self.g.ids_of(shape) else {
            return Err(Refusal::Emit);
        };
        let (dst, temps) = (self.out(n)?, self.temps(n)?);
        let back = self.m.new_label();
        let slow = self.arm(Arm::New { n, shape: id, back });
        let l = self.l;
        let room = Room {
            heap: l.cx.heap,
            cursor: l.tlab.cursor,
            limit: l.tlab.limit,
            page: l.tlab.page,
            bits: l.tlab.bits,
            size: u32::from(size),
        };
        self.m.alloc_cell(&room, dst, temps, slow)?;
        self.put_shape(id, near(dst, l.object.shape_id)?, temps.0)?;
        let high = near(dst, l.object.shape_id + 4)?;
        self.m.store32_imm(self.header(capacity), high)?;
        Ok(self.m.bind(back)?)
    }

    /// The cold part: `new_object(shape)` of the VM, with the frame of before the instruction. It runs no JS, but
    /// it may be a GC.
    pub(super) fn new_slow(&mut self, n: NodeId, shape: u32) -> Result<(), Refusal> {
        let (dst, acc) = (self.out(n)?, self.machine.acc);
        self.moves(&self.alloc(n).saves)?;
        self.sync(n)?;
        let arg = match self.links {
            None => RtArg::Imm(u64::from(shape)),
            Some(links) => {
                self.m.load_ic(acc, links.word(shape)?)?;
                RtArg::Reg(acc)
            }
        };
        // The GC scans the stack up to the frame that is published, so in a body it is the innermost one.
        self.enter_frames(n, &[acc])?;
        self.m.call_rt(self.l.rt.new_object, self.off(n), arg)?;
        self.leave_frames(n)?;
        // No value that lives over the node is in the register of the result.
        self.poison_registers(n)?;
        self.m.mov(dst, acc)?;
        for m in &self.alloc(n).saves {
            self.move_value(m.value, m.to, m.from)?;
        }
        Ok(())
    }

    pub(super) fn init_field(&mut self, n: NodeId, at: FieldAt) -> Result<(), Refusal> {
        let (a, u) = (self.gp(n, 0)?, self.temp(n)?);
        let FieldAt::Inside(offset) = at else {
            return Err(Refusal::Emit);
        };
        self.write(n, near(a, offset)?, u)
    }

    pub(super) fn check_prototype(
        &mut self,
        n: NodeId,
        offset: u32,
        value: u32,
    ) -> Result<(), Refusal> {
        let (a, exit, (t, u)) = (self.gp(n, 0)?, self.exit(n)?, self.temps(n)?);
        let o = self.l.object;
        self.m.load64(t, near(a, o.slots)?)?;
        self.m.check_cell(t, exit)?;
        self.m
            .br_byte(near(t, o.kind)?, o.slots_kind, false, exit)?;
        self.m.load64(t, near(t, offset)?)?;
        self.live_cell(u, value)?;
        Ok(self.m.br_eq64(t, Src64::Reg(u), false, exit)?)
    }

    pub(super) fn check_known(&mut self, n: NodeId, id: u32) -> Result<(), Refusal> {
        let (t, exit) = (self.temp(n)?, self.exit(n)?);
        let Some(links) = self.links else {
            return Ok(());
        };
        self.used.insert(id);
        self.m.load_ic(t, links.word(id)?)?;
        let none = Src64::Imm(self.l.values.undefined);
        Ok(self.m.br_eq64(t, none, true, exit)?)
    }
}

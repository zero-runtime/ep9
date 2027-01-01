//! The op set of a function whose blocks know something: what a frame slot holds.
//!
//! ```text
//!  before an instruction   the templates say what holds at its start on every way to it
//!                          (`templates/block.rs`, [`Known::set`])
//!  ld_slot(d, s)           `d` has the slot already: no code; the accumulator has it: a move
//!  is_cell(r)              `r` has the one slot that holds a cell: no code
//!  another op              goes on to the op set of the target; what it can change is forgotten
//! ```
//!
//! So a template says each load and each test that it needs, and the text has only those that the
//! block does not answer. A label ends all knowledge: another way can come in there. The frame does
//! not change: each `st_slot` stays (H38 D1).

use std::cell::Cell;
use std::rc::Rc;

use ep9_masm::{Arch, Assembler, Label};

use super::{
    Arg, Base, Bit, Cc, F, FOp, LastField, Native, NumberBits, OpResult, Ops, PolyFacts, R, Raw,
    ShiftOp, SmiField, StubCase, UnwindRow,
};

/// What the registers hold at this place of the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Held {
    /// The frame slot whose value each register has, by [`at`].
    slots: [Option<i64>; 5],
    /// A frame slot that holds a cell.
    cell: Option<i64>,
}

const fn at(r: R) -> usize {
    match r {
        R::Acc => 0,
        R::T0 => 1,
        R::T1 => 2,
        R::T2 => 3,
        R::T3 => 4,
    }
}

/// The handle of the templates.
#[derive(Clone, Debug, Default)]
pub struct Known(Rc<Cell<Held>>);

impl Known {
    /// At the start of an instruction: the accumulator has the value of the frame slot `acc`, and
    /// the frame slot `cell` holds a cell.
    pub fn set(&self, acc: Option<i64>, cell: Option<i64>) {
        let slots = [acc, None, None, None, None];
        self.0.set(Held { slots, cell });
    }

    /// The frame slot `slot` holds a cell from here on, in this instruction.
    pub fn cell(&self, slot: i64) {
        let cell = Some(slot);
        self.0.set(Held {
            cell,
            ..self.0.get()
        });
    }

    /// `ops` with this knowledge.
    pub fn over(&self, ops: Box<dyn Ops>) -> Box<dyn Ops> {
        Box::new(KnownOps {
            ops,
            known: self.clone(),
        })
    }
}

struct KnownOps {
    ops: Box<dyn Ops>,
    known: Known,
}

impl KnownOps {
    fn held(&self) -> Held {
        self.known.0.get()
    }

    fn hold(&mut self, r: R, slot: Option<i64>) {
        let mut h = self.held();
        h.slots[at(r)] = slot;
        self.known.0.set(h);
    }
}

/// Ops that go on as they are: `keep` for those that change no template register, else `forget`.
macro_rules! forward {
    ($how:ident: $($name:ident($($a:ident: $t:ty),*) $(-> $r:ty)?;)*) => {
        $(forward!(@ $how $name($($a: $t),*) $(-> $r)?);)*
    };
    (@ $how:ident $name:ident($($a:ident: $t:ty),*)) => {
        forward!(@ $how $name($($a: $t),*) -> OpResult);
    };
    (@ $how:ident $name:ident($($a:ident: $t:ty),*) -> $r:ty) => {
        fn $name(&mut self, $($a: $t),*) -> $r {
            self.$how();
            self.ops.$name($($a),*)
        }
    };
}

impl KnownOps {
    fn keep(&self) {}

    fn forget(&self) {
        self.known.0.set(Held::default());
    }
}

impl Ops for KnownOps {
    fn asm(&mut self) -> &mut Assembler {
        self.ops.asm()
    }

    fn into_asm(self: Box<Self>) -> Assembler {
        self.ops.into_asm()
    }

    fn arch(&self) -> Arch {
        self.ops.arch()
    }

    fn direct_entry_off(&self, limit: u32) -> u32 {
        self.ops.direct_entry_off(limit)
    }

    fn site_mark(&self) -> u32 {
        self.ops.site_mark()
    }

    fn ld_slot(&mut self, dst: R, slot: i64) -> OpResult {
        let h = self.held();
        // A load into the accumulator stays: the site of `Ldar` needs an instruction.
        if dst != R::Acc && h.slots[at(dst)] == Some(slot) {
            return Ok(());
        }
        self.hold(dst, Some(slot));
        if dst != R::Acc && h.slots[at(R::Acc)] == Some(slot) {
            return self.ops.mov(dst, R::Acc);
        }
        self.ops.ld_slot(dst, slot)
    }

    fn st_slot(&mut self, src: R, slot: i64) -> OpResult {
        self.forget();
        self.ops.st_slot(src, slot)
    }

    fn is_cell(&mut self, r: R, not_cell: u64, miss: Label) -> OpResult {
        let h = self.held();
        if h.cell.is_some() && h.slots[at(r)] == h.cell {
            return Ok(());
        }
        self.ops.is_cell(r, not_cell, miss)
    }

    forward! { keep:
        jz32(r: R, l: Label);
        is_int32(r: R, tag: u64, miss: Label);
        cmp32(a: R, b: R);
        cmp(a: R, b: R);
        cmp_imm(a: R, imm: u64);
        jmp(l: Label);
        jcc(cc: Cc, l: Label);
        jz_bit(r: R, bit: u32, l: Label);
        is_int32_pair(a: R, b: R, tag: u64, miss: Label);
        cmp32_imm(a: R, imm: u32);
        jz(r: R, l: Label);
        jnz(r: R, l: Label);
        tst32_imm(a: R, imm: i32);
    }

    forward! { forget:
        ld(dst: R, base: Base, disp: i64);
        st(src: R, base: Base, disp: i64);
        ld_data(base: Base, disp: i64);
        ld_at(dst: R, base: R, off: R);
        ld_ic(dst: R, cell: u32);
        smi_field(off: R, h: R, f: SmiField, in_object: Label, other: Label);
        mov(dst: R, src: R);
        mov_fp(dst: R);
        mov_imm(dst: R, imm: u64);
        untag_native(word: Native, offset: u64);
        add_imm(r: R, imm: u32);
        add32_ovf(dst: R, a: R, b: R, tag: u64, miss: Label);
        add32_imm_ovf(dst: R, a: R, imm: i32, tag: u64, miss: Label);
        sub32_ovf(dst: R, a: R, b: R, tag: u64, miss: Label);
        bit32(op: Bit, dst: R, a: R, b: R, tag: u64);
        bit32_imm(op: Bit, dst: R, a: R, imm: i32, tag: u64);
        shl32_imm(dst: R, a: R, n: u32, tag: u64);
        sar32_imm(dst: R, a: R, n: u32, tag: u64);
        shr32_imm(dst: R, a: R, n: u32, tag: u64, miss: Label);
        set_bool(dst: R, cc: Cc, t: u64, f: u64);
        mov_keep(dst: R, imm: u64);
        bind(l: Label);
        pad();
        call_rt(entry: u32, off: u32, arg: Arg) -> OpResult<u32>;
        rem32(dst: R, a: R, b: R, tag: u64);
        div32(dst: R, a: R, b: R, tag: u64, over: Label);
        budget_dec(budget: u32, poll: Label);
        add_counter(off: u32);
        native_stack_check(limit: u32, overflow: Label);
        enter_record() -> OpResult<Vec<UnwindRow>>;
        leave_record() -> OpResult<Vec<UnwindRow>>;
        resume_point(pad: Label, vector: Option<u32>);
        addr(dst: R, l: Label);
        pad_jc();
        enter_record_t() -> OpResult<Vec<UnwindRow>>;
        leave_t(pc: R, fp: R, table: u32, far: u32) -> OpResult<Vec<UnwindRow>>;
        is_kind(r: R, off: u32, kind: u8, miss: Label);
        ld_elem(dst: R, base: R, key: R, at: u32);
        st_elem(src: R, base: R, key: R, at: u32);
        num_to_f(dst: F, r: R, offset: u64, miss: Label);
        raw_to_f(dst: F, r: R);
        f_to_raw(dst: R, f: F, nan: u64);
        f_op(op: FOp, a: F, b: F);
        box_f(dst: R, f: F, n: NumberBits, done: Label);
        f_jcc(cc: Cc, a: F, b: F, yes: Label);
        mul32(dst: R, a: R, b: R, tag: u64, miss: Label);
        int_to_f(dst: F, r: R, unsigned: bool);
        budget_loop(budget: u32, head: Label, poll: Label);
        pair_to_f(a: R, b: R, offset: u64, miss: Label);
        box_wide(dst: R, f: F, offset: u64);
        box_num(dst: R, f: F, n: NumberBits, done: Label);
        smi_off(off: R, h: R, kind: u32, f: SmiField, tag: u64, other: Label);
        ld_off(dst: R, base: R, off: R, f: SmiField, at: u32);
        set_off(off: u32);
        call_rt_off(entry: u32, arg: Arg) -> OpResult<u32>;
        is_no_number(r: R, offset: u64, l: Label);
        kind_in(h: R, set: R, miss: Label);
        barrier(host: R, heap: u32, gc_state: u32, miss: Label);
        st_field(src: R, base: R, h: R, f: SmiField, at: u32);
        poly_case(cell: R, id: R, p: PolyFacts, miss: Label);
        is_string(r: R, off: u32, last: u8, miss: Label);
        ld_len(dst: R, base: R, off: u32, tag: u64);
        kind_outside(r: R, off: u32, first: u8, last: u8, l: Label);
        kind_below(r: R, off: u32, first: u8, l: Label);
        add_off(r: R);
        set_fp(src: R);
        jmp_at(r: R, disp: u32);
        near_call(l: Label);
        near_pad();
        near_ret(hit: bool);
        st32(src: R, base: R);
        shape_of(dst: R, object: R, cage: u64);
        rep_in(shape: R, set: R, d: LastField, miss: Label);
        has_room(slots: R, h: R, f: SmiField, capacity: u32, data: u32, miss: Label);
        bits32(dst: R, src: R, from: u32, width: u32);
        shift32(op: ShiftOp, dst: R, a: R, b: R, tag: u64, miss: Label);
        f_to_int32(dst: R, f: F, tag: u64, miss: Label);
        stub_case(h: R, id: R, name: R, s: StubCase, miss: Label);
        stub_victim(h: R, id: R, name: R, s: StubCase, miss: Label);
        lea_slot(dst: R, slots: i64);
        ld_pair(lo: R, hi: R, base: Base, disp: i64);
        st_pair(lo: R, hi: R, base: Base, disp: i64);
        call_site(to: Label, off: u32, limit: Option<u32>, vector: Option<u32>) -> OpResult<u32>;
        tail_site(word: u32, limit: Option<u32>);
        to_site(r: R, vector: u32);
        fill(n: u32);
        step_stub(word: u32, byte: u8);
        ld_kind(dst: R, r: R, off: u32, first: u8);
        view_ld(t: Raw, dst: R, base: R, key: R, at: u32, tag: u64);
        inc_slot(slot: i64);
    }
}

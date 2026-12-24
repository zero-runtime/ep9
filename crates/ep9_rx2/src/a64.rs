//! The aarch64 backend (the register table is in [`crate::masm`]).
//!
//! ```text
//! frame, 32 bytes:   sp + 0: x29, x30     sp + 16: the record, over a host call     sp + 24: -
//! ```
//!
//! x18 is not used (it belongs to the system on macOS and Windows).

use ep9_masm::enc::a64::{self, *};
use ep9_masm::{Arch, Assembler, Form, Label, Target};
use ep9_platform::unwind::cfi::{CfiProgram, reg::aarch64 as dwarf};

use crate::frame::{INTERRUPTED, offset};
use crate::masm::{Cond, Masm, Text};

const CALL: Reg = X0;
const SUBJECT: Reg = X1;
const POSITION: Reg = X2;
const LENGTH: Reg = X3;
const UNIT: Reg = X4;
const STACK: Reg = X5;
const ROOM: Reg = X6;
const REGISTERS: Reg = X7;
const TICKS: Reg = X8;
/// The position + `A64::place`, from the last [`Masm::compare_place`].
const PLACE: Reg = X9;
/// The address of the unit at the position, if `A64::address`.
const ADDRESS: Reg = X10;
const S1: Reg = X11;
const S2: Reg = X12;
const HIGH: Reg = X14;
const WORDS: Reg = X15;
/// The operand and the answer of a host call.
const ASK: Reg = X16;
const HOST: Reg = X17;

const FRAME: i64 = 32;

pub(crate) struct A64 {
    asm: Assembler,
    one_byte: bool,
    /// [`PLACE`] holds the position plus this.
    place: Option<i32>,
    /// [`ADDRESS`] is that of the position.
    address: bool,
    start: Label,
    host: Label,
    epilogue: Label,
    /// An instruction with an operand out of its range.
    broken: bool,
}

/// The CFI of the text: one frame from the prologue to the epilogue, its last code.
pub(crate) fn cfi(epilogue: usize) -> CfiProgram {
    let mut p = CfiProgram::new();
    // stp x29, x30, [sp, #-32]!
    p.advance_loc(1);
    p.def_cfa_offset(FRAME as u64)
        .offset(dwarf::FP, 4)
        .offset(dwarf::LR, 3);
    // ldp x29, x30, [sp], #32
    p.advance_loc(epilogue as u32 / 4);
    p.def_cfa_offset(0).restore(dwarf::FP).restore(dwarf::LR);
    p
}

impl A64 {
    fn put(&mut self, word: Result<u32, EncError>) {
        match word {
            Ok(word) => self.asm.put32(word),
            Err(_) => self.broken = true,
        }
    }

    fn field(&mut self, word: Result<u32, EncError>, form: Form, to: Label) {
        let word = word.and_then(|w| {
            let done = self.asm.a64(w, form, Target::Local(to));
            done.map_err(|_| EncError::Range)
        });
        self.broken |= word.is_err();
    }

    /// `rd` = `value`, zero-extended.
    fn constant(&mut self, rd: Reg, value: u32) {
        let (low, high) = (value as u16, (value >> 16) as u16);
        if value == u32::MAX {
            // The upper half of the register is not 0: for a 32-bit use only.
            return self.put(movn(rd, 0, 0));
        }
        if low == 0 && high != 0 {
            return self.put(movz(rd, high, 16));
        }
        self.put(movz(rd, low, 0));
        if high != 0 {
            self.put(movk(rd, high, 16));
        }
    }

    /// `rd` = `rn` + `by`, 32 bits.
    fn add_constant(&mut self, rd: Reg, rn: Reg, by: i32) {
        let n = by.unsigned_abs();
        let op = if by < 0 { sub_w_imm } else { add_w_imm };
        if n <= 0xfff {
            self.put(op(rd, rn, n, false));
        } else {
            self.constant(S2, n);
            let op = if by < 0 { sub_w } else { add_w };
            self.put(op(rd, rn, S2));
        }
    }

    fn compare_constant(&mut self, rn: Reg, with: u32) {
        if with <= 0xfff {
            self.put(cmp_w_imm(rn, with, false));
        } else if with & 0xfff == 0 && with >> 12 <= 0xfff {
            self.put(cmp_w_imm(rn, with >> 12, true));
        } else if with.wrapping_neg() <= 0xfff {
            self.put(adds_w_imm(XZR, rn, with.wrapping_neg(), false));
        } else {
            self.constant(S2, with);
            self.put(cmp_w(rn, S2));
        }
    }

    /// `S1` = the unit & `mask`; `false` if the flags of an AND with 0 are set in place of that.
    fn and_unit(&mut self, from: Reg, mask: u32, flags: bool) {
        match (flags, and_w_imm(S1, from, mask)) {
            (false, Ok(word)) => self.asm.put32(word),
            (true, Ok(_)) => self.put(tst_w_imm(from, mask)),
            (_, Err(_)) => {
                self.constant(S2, mask);
                self.put(if flags {
                    tst_w(from, S2)
                } else {
                    and_w(S1, from, S2)
                });
            }
        }
    }

    /// The compare of `from & mask` with `with`.
    fn compare_and(&mut self, from: Reg, mask: u32, with: u32) {
        if with == 0 {
            return self.and_unit(from, mask, true);
        }
        self.and_unit(from, mask, false);
        self.compare_constant(S1, with);
    }

    /// The base and the offset of the register `r` of the pattern.
    fn register(&mut self, r: u16) -> (Reg, i64) {
        let at = i64::from(r) * 4;
        if at <= 4 * 0xfff {
            return (REGISTERS, at);
        }
        self.put(add_imm(S2, REGISTERS, (at >> 12) as u32, true));
        (S2, at & 0xfff)
    }

    fn load_register(&mut self, rt: Reg, r: u16) {
        let (base, at) = self.register(r);
        self.put(ldr_w(rt, base, at));
    }

    fn store_register(&mut self, rt: Reg, r: u16) {
        let (base, at) = self.register(r);
        self.put(str_w(rt, base, at));
    }

    /// The state from the record in x0.
    fn load_state(&mut self) {
        let pair = PairMode::Offset;
        self.put(ldr(SUBJECT, CALL, offset!(subject).into()));
        self.put(ldr(REGISTERS, CALL, offset!(registers).into()));
        self.put(ldp(STACK, ROOM, CALL, offset!(stack).into(), pair));
        self.put(ldr_w(POSITION, CALL, offset!(position).into()));
        self.put(ldr_w(LENGTH, CALL, offset!(length).into()));
        self.put(ldr_w(UNIT, CALL, offset!(unit).into()));
        self.put(ldr_w(TICKS, CALL, offset!(ticks).into()));
        self.put(ldr(HIGH, CALL, offset!(high).into()));
    }

    /// The position moved: the registers that hold something about it are out of date.
    fn moved(&mut self) {
        self.place = None;
        self.address = false;
    }
}

impl A64 {
    /// A backend for a program of this form.
    pub(crate) fn new(one_byte: bool) -> A64 {
        let mut asm = Assembler::new(Arch::A64);
        let [start, host, epilogue] = [(); 3].map(|()| asm.new_label());
        A64 {
            asm,
            one_byte,
            place: None,
            address: false,
            start,
            host,
            epilogue,
            broken: false,
        }
    }
}

impl Masm for A64 {
    fn offset(&self) -> usize {
        self.asm.offset() as usize
    }

    fn new_label(&mut self) -> Label {
        self.asm.new_label()
    }

    fn bind(&mut self, label: Label) {
        self.moved();
        self.broken |= self.asm.bind(label).is_err();
    }

    fn jump(&mut self, to: Label) {
        self.field(b(0), Form::A64Branch26, to);
    }

    fn jump_if(&mut self, cond: Cond, to: Label) {
        let cond = match cond {
            Cond::Eq => a64::Cond::Eq,
            Cond::Ne => a64::Cond::Ne,
            Cond::Lo => a64::Cond::Lo,
            Cond::Hs => a64::Cond::Hs,
            Cond::Ls => a64::Cond::Ls,
            Cond::Hi => a64::Cond::Hi,
            Cond::Lt => a64::Cond::Lt,
            Cond::Ge => a64::Cond::Ge,
        };
        self.field(b_cond(cond, 0), Form::A64Branch19, to);
    }

    fn prologue(&mut self, words: bool) {
        self.bind(self.start);
        self.put(stp(FP, LR, SP, -FRAME, PairMode::Pre));
        self.put(mov(FP, SP));
        self.load_state();
        if words {
            self.put(ldr(WORDS, CALL, offset!(words).into()));
        }
    }

    fn exit(&mut self, code: u32) {
        self.constant(CALL, code);
        self.jump(self.epilogue);
    }

    fn call_host(&mut self, ask: u32) {
        self.constant(ASK, ask);
        self.field(bl(0), Form::A64Branch26, self.host);
        self.moved();
        self.put(cmp_w_imm(ASK, 0, false));
    }

    fn finish(mut self) -> Option<(A64, usize)> {
        // The host call: x16 is the operand, x30 the place to go on.
        self.bind(self.host);
        self.put(a64::str(LR, CALL, offset!(resume).into()));
        self.put(a64::str(STACK, CALL, offset!(stack).into()));
        self.put(str_w(POSITION, CALL, offset!(position).into()));
        self.put(str_w(UNIT, CALL, offset!(unit).into()));
        self.put(str_w(TICKS, CALL, offset!(ticks).into()));
        self.put(a64::str(CALL, SP, 16));
        self.put(ldr(HOST, CALL, offset!(host).into()));
        self.put(mov_w(X1, ASK));
        self.put(blr(HOST));
        self.put(mov_w(ASK, X0));
        self.put(ldr(CALL, SP, 16));
        self.put(cmp_w_imm(ASK, INTERRUPTED, false));
        let end = self.new_label();
        self.jump_if(Cond::Hs, end);
        self.load_state();
        self.put(ldr(WORDS, CALL, offset!(words).into()));
        self.put(ldr(LR, CALL, offset!(resume).into()));
        self.put(Ok(ret()));
        self.bind(end);
        self.put(mov_w(CALL, ASK));
        let epilogue = self.offset();
        self.bind(self.epilogue);
        self.put(ldp(FP, LR, SP, FRAME, PairMode::Post));
        self.put(Ok(ret()));
        (!self.broken).then_some((self, epilogue))
    }

    fn into_text(mut self, epilogue: usize, tables: &[(Label, [u8; 128])]) -> Option<Text> {
        let code = self.offset();
        for (label, bytes) in tables {
            self.bind(*label);
            self.asm.put(bytes);
        }
        let broken = self.broken;
        let desc = self.asm.finish().ok().filter(|_| !broken)?;
        Some(Text {
            desc,
            code,
            epilogue,
        })
    }

    fn tick(&mut self) {
        self.put(subs_w_imm(TICKS, TICKS, 1, false));
    }

    fn tick_masked(&mut self, mask: u32) {
        self.put(sub_w_imm(TICKS, TICKS, 1, false));
        self.put(tst_w_imm(TICKS, mask));
    }

    fn advance(&mut self, by: i32) {
        self.add_constant(POSITION, POSITION, by);
        self.moved();
    }

    fn compare_place(&mut self, cp: i32) {
        if cp == 0 {
            return self.put(cmp_w(POSITION, LENGTH));
        }
        if self.place != Some(cp) {
            self.add_constant(PLACE, POSITION, cp);
            self.place = Some(cp);
        }
        self.put(cmp_w(PLACE, LENGTH));
    }

    fn jump_at_start(&mut self, cp: i32, at_start: bool, to: Label) {
        let mut at = POSITION;
        if cp != 0 {
            self.add_constant(S1, POSITION, cp);
            at = S1;
        }
        let jump = if at_start { cbz_w } else { cbnz_w };
        self.field(jump(at, 0), Form::A64Branch19, to);
    }

    fn compare_position_length(&mut self) {
        self.put(cmp_w(POSITION, LENGTH));
    }

    fn position_from_end(&mut self, cp: i32) {
        self.add_constant(POSITION, LENGTH, -cp);
        self.moved();
    }

    fn compare_left(&mut self, n: i32) {
        self.put(sub_w(S1, LENGTH, POSITION));
        self.compare_constant(S1, n as u32);
    }

    fn load(&mut self, units: u8, cp: i32) {
        let bytes = u32::from(units) * if self.one_byte { 1 } else { 2 };
        // One register for the place: a unit, or the first units of a one-byte subject.
        let index = match self.place {
            _ if cp == 0 => Some(POSITION),
            Some(place) if place == cp => Some(PLACE),
            _ => None,
        };
        if let Some(index) = index {
            match (bytes, self.one_byte) {
                (1, _) => return self.put(ldrb_x(UNIT, SUBJECT, index)),
                (2, false) => return self.put(ldrh_x(UNIT, SUBJECT, index)),
                (4, true) => return self.put(ldr_w_x(UNIT, SUBJECT, index)),
                _ => {}
            }
        }
        if !self.address {
            let shift = if self.one_byte { 0 } else { 1 };
            self.put(add(ADDRESS, SUBJECT, POSITION, Shift::Lsl(shift)));
            self.address = true;
        }
        let at = i64::from(cp) * if self.one_byte { 1 } else { 2 };
        type Load = fn(Reg, Reg, i64) -> Result<u32, EncError>;
        let (short, long): (Load, Load) = match bytes {
            1 => (ldurb, ldrb),
            2 => (ldurh, ldrh),
            _ => (ldur_w, ldr_w),
        };
        let word = short(UNIT, ADDRESS, at).or_else(|_| long(UNIT, ADDRESS, at));
        if let Ok(word) = word {
            return self.asm.put32(word);
        }
        // Far away, or not a multiple of the size.
        self.constant(S1, at.unsigned_abs() as u32);
        let op = if at < 0 { sub } else { add };
        self.put(op(S1, ADDRESS, S1, Shift::NONE));
        self.put(short(UNIT, S1, 0));
    }

    fn compare_unit(&mut self, with: u32) {
        self.compare_constant(UNIT, with);
    }

    fn compare_unit_and(&mut self, mask: u32, with: u32) {
        self.compare_and(UNIT, mask, with);
    }

    fn compare_unit_minus_and(&mut self, minus: u32, mask: u32, with: u32) {
        self.add_constant(S1, UNIT, -(minus as i32));
        self.compare_and(S1, mask, with);
    }

    fn compare_unit_range(&mut self, from: u32, last: u32) {
        if from == 0 {
            return self.compare_constant(UNIT, last);
        }
        self.add_constant(S1, UNIT, -(from as i32));
        self.compare_constant(S1, last - from);
    }

    fn jump_table(&mut self, table: Label, set: bool, to: Label) {
        self.field(adr(S1, 0), Form::A64Adr21, table);
        self.put(and_w_imm(S2, UNIT, 127));
        self.put(ldrb_x(S1, S1, S2));
        let jump = if set { cbnz_w } else { cbz_w };
        self.field(jump(S1, 0), Form::A64Branch19, to);
    }

    fn jump_word(&mut self, word: bool, to: Label) {
        self.put(ldrb_x(S1, WORDS, UNIT));
        let jump = if word { cbnz_w } else { cbz_w };
        self.field(jump(S1, 0), Form::A64Branch19, to);
    }

    fn set_register(&mut self, r: u16, v: i32) {
        if v == 0 {
            return self.store_register(XZR, r);
        }
        self.constant(S1, v as u32);
        self.store_register(S1, r);
    }

    fn clear_registers(&mut self, from: u16, to: u16) {
        // All 64 bits are 1: two registers at a time.
        self.put(movn(S1, 0, 0));
        let mut r = from;
        while r <= to {
            if r.is_multiple_of(2) && r < to && i64::from(r) * 4 <= 8 * 0xfff {
                self.put(a64::str(S1, REGISTERS, i64::from(r) * 4));
                r += 1;
            } else {
                self.store_register(S1, r);
            }
            let Some(next) = r.checked_add(1) else { break };
            r = next;
        }
    }

    fn advance_register(&mut self, r: u16, by: i32) {
        self.load_register(S1, r);
        // `add_constant` may use S2, the base of a far register: it is made again.
        self.add_constant(S1, S1, by);
        self.store_register(S1, r);
    }

    fn position_to_register(&mut self, r: u16, cp: i32) {
        if cp == 0 {
            return self.store_register(POSITION, r);
        }
        if self.place == Some(cp) {
            return self.store_register(PLACE, r);
        }
        self.add_constant(S1, POSITION, cp);
        self.store_register(S1, r);
    }

    fn register_to_position(&mut self, r: u16) {
        self.load_register(POSITION, r);
        self.moved();
    }

    fn compare_register(&mut self, r: u16, v: i32) {
        self.load_register(S1, r);
        self.compare_constant(S1, v as u32);
    }

    fn compare_register_position(&mut self, r: u16) {
        self.load_register(S1, r);
        self.put(cmp_w(S1, POSITION));
    }

    fn compare_room(&mut self) {
        self.put(cmp(STACK, ROOM, Shift::NONE));
    }

    fn push_position(&mut self) {
        self.put(str_w_post(POSITION, STACK, 4));
    }

    fn push_register(&mut self, r: u16) {
        self.load_register(S1, r);
        self.put(str_w_post(S1, STACK, 4));
    }

    fn push_code(&mut self, to: Label) {
        // The low half of the address: the upper half is the same for the whole text.
        self.field(adr(S1, 0), Form::A64Adr21, to);
        self.put(str_w_post(S1, STACK, 4));
    }

    fn pop_position(&mut self) {
        self.put(ldr_w_pre(POSITION, STACK, -4));
        self.moved();
    }

    fn pop_register(&mut self, r: u16) {
        self.put(ldr_w_pre(S1, STACK, -4));
        self.store_register(S1, r);
    }

    fn pop_code(&mut self) {
        self.put(ldr_w_pre(S1, STACK, -4));
        self.put(orr(S1, S1, HIGH, Shift::NONE));
        self.put(br(S1));
    }

    fn stack_to_register(&mut self, r: u16) {
        self.put(ldr(S1, CALL, offset!(stack_base).into()));
        self.put(sub(S1, STACK, S1, Shift::NONE));
        self.put(lsr_imm(S1, S1, 2));
        self.store_register(S1, r);
    }

    fn register_to_stack(&mut self, r: u16) {
        self.load_register(S1, r);
        self.put(ldr(S2, CALL, offset!(stack_base).into()));
        self.put(add(S1, S2, S1, Shift::Lsl(2)));
        if cfg!(debug_assertions) {
            let on = self.new_label();
            self.put(cmp(STACK, S1, Shift::NONE));
            self.jump_if(Cond::Hs, on);
            self.put(Ok(brk(0)));
            self.bind(on);
        }
        self.put(mov(STACK, S1));
    }

    fn compare_top_position(&mut self) {
        self.put(ldur_w(S1, STACK, -4));
        self.put(cmp_w(S1, POSITION));
    }

    fn drop_top(&mut self) {
        self.put(sub_imm(STACK, STACK, 4, false));
    }

    fn assert_not_empty(&mut self) {
        if cfg!(debug_assertions) {
            let on = self.new_label();
            self.put(ldr(S1, CALL, offset!(stack_base).into()));
            self.put(cmp(STACK, S1, Shift::NONE));
            self.jump_if(Cond::Hi, on);
            self.put(Ok(brk(0)));
            self.bind(on);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a register holds about the position ([`PLACE`], [`ADDRESS`]) is made again after each
    /// operation that moves the position, or that another way of the code joins.
    #[test]
    fn nothing_about_an_old_position_is_kept() {
        type Use = fn(&mut A64);
        let moves: [(&str, Use); 7] = [
            ("advance", |m| m.advance(1)),
            ("position_from_end", |m| m.position_from_end(1)),
            ("register_to_position", |m| m.register_to_position(0)),
            ("pop_position", |m| m.pop_position()),
            ("call_host", |m| m.call_host(0)),
            ("bind", |m| {
                let label = m.new_label();
                m.bind(label);
            }),
            ("prologue", |m| m.prologue(false)),
        ];
        // The add and the compare; the add and the load.
        let uses: [Use; 2] = [|m| m.compare_place(3), |m| m.load(2, 1)];
        for one_use in uses {
            let length = |m: &mut A64| {
                let from = m.offset();
                one_use(m);
                m.offset() - from
            };
            let mut m = A64::new(true);
            assert_eq!([length(&mut m), length(&mut m)], [8, 4], "kept");
            for (name, a_move) in moves {
                let mut m = A64::new(true);
                one_use(&mut m);
                a_move(&mut m);
                assert_eq!(length(&mut m), 8, "{name}");
            }
        }
    }
}

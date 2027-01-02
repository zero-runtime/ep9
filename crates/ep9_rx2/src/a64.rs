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
use crate::masm::{Cond, EntryInfo, Masm, SimdUntil, Text};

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
const S3: Reg = X13;
const HIGH: Reg = X14;
const WORDS: Reg = X15;
/// The operand and the answer of a host call.
const ASK: Reg = X16;
const HOST: Reg = X17;

const FRAME: i64 = 32;

/// 32-bit `ldp wt1, wt2, [xn, #offset]` (offset must be a multiple of 4 in -256..=252).
fn ldp_w(rt1: Reg, rt2: Reg, rn: Reg, offset: i64) -> Result<u32, EncError> {
    if offset % 4 != 0 || !(-256..=252).contains(&offset) {
        return Err(EncError::Range);
    }
    let imm7 = ((offset / 4) as u32) & 0x7f;
    Ok(0x2940_0000 | (imm7 << 15) | (rt2.code() << 10) | (rn.code() << 5) | rt1.code())
}

// Baseline ARMv8-A NEON encoders (verified bit-for-bit against clang/objdump).
const fn dup_16b(vd: u32, rn: Reg) -> u32 {
    0x4e01_0c00 | (rn.code() << 5) | vd
}
const fn dup_8h(vd: u32, rn: Reg) -> u32 {
    0x4e02_0c00 | (rn.code() << 5) | vd
}
const fn ldr_q(vt: u32, rn: Reg) -> u32 {
    0x3dc0_0000 | (rn.code() << 5) | vt
}
const fn cmeq_16b(vd: u32, vn: u32, vm: u32) -> u32 {
    0x6e20_8c00 | (vm << 16) | (vn << 5) | vd
}
const fn cmeq_8h(vd: u32, vn: u32, vm: u32) -> u32 {
    0x6e60_8c00 | (vm << 16) | (vn << 5) | vd
}
const fn and_16b(vd: u32, vn: u32, vm: u32) -> u32 {
    0x4e20_1c00 | (vm << 16) | (vn << 5) | vd
}
const fn orr_16b(vd: u32, vn: u32, vm: u32) -> u32 {
    0x4ea0_1c00 | (vm << 16) | (vn << 5) | vd
}
const fn shrn_8b(vd: u32, vn: u32) -> u32 {
    0x0f0c_8400 | (vn << 5) | vd
}
const fn fmov_x_d(rd: Reg, vn: u32) -> u32 {
    0x9e66_0000 | (vn << 5) | rd.code()
}
const fn rbit_x(rd: Reg, rn: Reg) -> u32 {
    0xdac0_0000 | (rn.code() << 5) | rd.code()
}
const fn clz_x(rd: Reg, rn: Reg) -> u32 {
    0xdac0_1000 | (rn.code() << 5) | rd.code()
}
const fn tbl_16b(vd: u32, vn: u32, vm: u32) -> u32 {
    0x4e00_0000 | (vm << 16) | (vn << 5) | vd
}
const fn ushr_16b_3(vd: u32, vn: u32) -> u32 {
    0x6f0d_0400 | (vn << 5) | vd
}
const fn cmtst_16b(vd: u32, vn: u32, vm: u32) -> u32 {
    0x4e20_8c00 | (vm << 16) | (vn << 5) | vd
}
/// `ldrsw xt, [xn, xm, lsl #2]`.
const fn ldrsw_x_lsl2(rt: Reg, rn: Reg, rm: Reg) -> u32 {
    0xb8a0_7800 | (rm.code() << 16) | (rn.code() << 5) | rt.code()
}

pub(crate) struct A64 {
    asm: Assembler,
    one_byte: bool,
    info: EntryInfo,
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

/// The CFI of the text: one frame from the prologue to the epilogue, or empty for a leaf text.
pub(crate) fn cfi(epilogue: usize, leaf: bool) -> CfiProgram {
    let mut p = CfiProgram::new();
    if leaf {
        return p;
    }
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

    /// The state from the record in x0, using `ldp` pairs. `with_unit`: load `unit` too.
    fn load_state(&mut self, with_unit: bool) {
        let pair = PairMode::Offset;
        self.put(ldp(SUBJECT, REGISTERS, CALL, offset!(subject).into(), pair));
        if self.info.stack {
            self.put(ldp(STACK, ROOM, CALL, offset!(stack).into(), pair));
        }
        self.put(ldp_w(POSITION, LENGTH, CALL, offset!(position).into()));
        if with_unit {
            self.put(ldp_w(UNIT, TICKS, CALL, offset!(unit).into()));
        } else {
            self.put(ldr_w(TICKS, CALL, offset!(ticks).into()));
        }
        match (self.info.words, self.info.pop_code) {
            (true, true) => self.put(ldp(WORDS, HIGH, CALL, offset!(words).into(), pair)),
            (true, false) => self.put(ldr(WORDS, CALL, offset!(words).into())),
            (false, true) => self.put(ldr(HIGH, CALL, offset!(high).into())),
            (false, false) => {}
        }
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
            info: EntryInfo::default(),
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
            Cond::Le => a64::Cond::Le,
            Cond::Ge => a64::Cond::Ge,
        };
        self.field(b_cond(cond, 0), Form::A64Branch19, to);
    }

    fn prologue(&mut self, info: EntryInfo) {
        self.info = info;
        self.bind(self.start);
        if info.leaf {
            // Args: x0=subject, x1=pos|(len<<32), x2=registers, x3=stack.
            self.put(mov(REGISTERS, X2));
            if info.stack {
                self.put(mov(STACK, X3));
            }
            self.put(mov_w(POSITION, X1));
            self.put(lsr_imm(LENGTH, X1, 32));
            self.put(mov(SUBJECT, X0));
            if info.pop_code {
                self.field(adr(HIGH, 0), Form::A64Adr21, self.start);
                self.put(and_imm(HIGH, HIGH, !0xffff_ffffu64));
            }
            return;
        }
        self.put(stp(FP, LR, SP, -FRAME, PairMode::Pre));
        self.put(mov(FP, SP));
        self.load_state(info.entry_unit);
    }

    fn exit(&mut self, code: u32) {
        self.constant(CALL, code);
        if self.info.leaf {
            self.put(Ok(ret()));
        } else {
            self.jump(self.epilogue);
        }
    }

    fn call_host(&mut self, ask: u32) {
        self.constant(ASK, ask);
        self.field(bl(0), Form::A64Branch26, self.host);
        self.moved();
        self.put(cmp_w_imm(ASK, 0, false));
    }

    fn finish(mut self) -> Option<(A64, usize)> {
        if self.info.leaf {
            let epilogue = self.offset();
            self.bind(self.epilogue);
            self.put(Ok(ret()));
            return (!self.broken).then_some((self, epilogue));
        }
        // The host call: x16 is the operand, x30 the place to go on.
        self.bind(self.host);
        self.put(a64::str(LR, CALL, offset!(resume).into()));
        if self.info.stack {
            self.put(a64::str(STACK, CALL, offset!(stack).into()));
        }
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
        self.load_state(true);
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

    #[allow(clippy::too_many_arguments)]
    fn into_text(
        mut self,
        epilogue: usize,
        tables: &[(Label, [u8; 128])],
        raw_tables: &[(Label, [u8; 16])],
        byte_tables: &[(Label, [u8; 256])],
        jump_tables: &[(Label, Vec<Label>)],
        (clear_from, clear_to): (usize, usize),
    ) -> Option<Text> {
        let code = self.offset();
        for (label, bytes) in tables {
            self.bind(*label);
            self.asm.put(bytes);
        }
        for (label, bytes) in raw_tables {
            self.bind(*label);
            self.asm.put(bytes);
        }
        for (label, bytes) in byte_tables {
            self.bind(*label);
            self.asm.put(bytes);
        }
        for (label, targets) in jump_tables {
            debug_assert_eq!(self.offset() & 3, 0, "AArch64 tables are 4-byte aligned");
            self.bind(*label);
            for _ in targets {
                self.asm.put(&[0u8; 4]);
            }
        }
        let broken = self.broken;
        let info = self.info;
        let mut desc = self.asm.finish().ok().filter(|_| !broken)?;
        for (label, targets) in jump_tables {
            let base = desc.labels[label.0 as usize]? as i64;
            for (idx, &target) in targets.iter().enumerate() {
                let to = desc.labels[target.0 as usize]? as i64;
                let rel = i32::try_from(to - base).ok()?;
                let at = base as usize + idx * 4;
                desc.text[at..at + 4].copy_from_slice(&rel.to_le_bytes());
            }
        }
        Some(Text {
            desc,
            code,
            epilogue,
            leaf: info.leaf,
            clear_from,
            clear_to,
            entry_unit: info.entry_unit,
            uses_stack: info.stack,
        })
    }

    fn switch_unit(&mut self, class_table: Label, jump_table: Label, above: Label) {
        if !self.one_byte {
            self.compare_constant(UNIT, 0xff);
            self.jump_if(Cond::Hi, above);
        }
        self.field(adr(S1, 0), Form::A64Adr21, class_table);
        self.put(ldrb_x(S2, S1, UNIT));
        self.field(adr(S1, 0), Form::A64Adr21, jump_table);
        self.put(Ok(ldrsw_x_lsl2(S2, S1, S2)));
        self.put(add(S1, S1, S2, Shift::NONE));
        self.put(br(S1));
    }

    fn class_loop(
        &mut self,
        table: Label,
        eof: Label,
        leave: Label,
        above_stays: bool,
        skip_ask: Option<u32>,
        skip_mask: u32,
        poll_ask: u32,
    ) {
        let inner = self.new_label();
        let advance = self.new_label();
        self.moved();
        self.field(adr(S3, 0), Form::A64Adr21, table);
        self.bind(inner);
        self.put(cmp_w(POSITION, LENGTH));
        self.jump_if(Cond::Hs, eof);
        if self.one_byte {
            self.put(ldrb_x(UNIT, SUBJECT, POSITION));
        } else {
            self.put(ldrh_x(UNIT, SUBJECT, POSITION));
            self.put(cmp_w_imm(UNIT, 0xff, false));
            self.jump_if(Cond::Hi, if above_stays { advance } else { leave });
        }
        self.put(ldrb_x(S1, S3, UNIT));
        self.field(cbnz_w(S1, 0), Form::A64Branch19, leave);
        self.bind(advance);
        self.put(add_w_imm(POSITION, POSITION, 1, false));
        if let Some(skip_ask) = skip_ask {
            let slow = self.new_label();
            self.put(subs_w_imm(TICKS, TICKS, 1, false));
            self.put(tst_w_imm(TICKS, skip_mask));
            self.jump_if(Cond::Eq, slow);
            self.jump(inner);
            self.bind(slow);
            self.call_host(skip_ask);
            self.field(adr(S3, 0), Form::A64Adr21, table);
            self.jump(inner);
        } else {
            self.put(subs_w_imm(TICKS, TICKS, 1, false));
            self.jump_if(Cond::Ne, inner);
            self.call_host(poll_ask);
            self.field(adr(S3, 0), Form::A64Adr21, table);
            self.jump(inner);
        }
        self.moved();
    }

    fn not_back_ref_exact(&mut self, r: u16, to: Label, slow: Label) {
        let matched = self.new_label();
        let done_one = self.new_label();
        let loop_head = self.new_label();
        self.moved();
        self.load_register(S1, r);
        self.field(tbnz(S1, 31, 0), Form::A64Branch14, matched);
        self.load_register(S2, r + 1);
        self.put(cmp_w(S2, LENGTH));
        self.jump_if(Cond::Hi, slow);
        self.put(subs_w(S2, S2, S1));
        self.jump_if(Cond::Le, matched);
        self.put(sub_w(PLACE, LENGTH, POSITION));
        self.put(cmp_w(PLACE, S2));
        self.jump_if(Cond::Lo, to);
        self.put(cmp_w_imm(S2, 32, false));
        self.jump_if(Cond::Hi, slow);
        // Fast first unit compare (preserves UNIT).
        if self.one_byte {
            self.put(ldrb_x(PLACE, SUBJECT, S1));
            self.put(ldrb_x(ADDRESS, SUBJECT, POSITION));
        } else {
            self.put(ldrh_x(PLACE, SUBJECT, S1));
            self.put(ldrh_x(ADDRESS, SUBJECT, POSITION));
        }
        self.put(cmp_w(PLACE, ADDRESS));
        self.jump_if(Cond::Ne, to);
        self.put(cmp_w_imm(S2, 1, false));
        self.jump_if(Cond::Eq, done_one);
        // General loop for 2..=32 units: S1 = &subject[from], ADDRESS = &subject[pos], S3 = k.
        let shift = if self.one_byte { 0 } else { 1 };
        self.put(add(S1, SUBJECT, S1, Shift::Lsl(shift)));
        self.put(add(ADDRESS, SUBJECT, POSITION, Shift::Lsl(shift)));
        self.put(movz(S3, 1, 0));
        self.bind(loop_head);
        if self.one_byte {
            self.put(ldrb_x(PLACE, S1, S3));
            self.put(ldrb_x(ASK, ADDRESS, S3));
        } else {
            self.put(ldrh_x(PLACE, S1, S3));
            self.put(ldrh_x(ASK, ADDRESS, S3));
        }
        self.put(cmp_w(PLACE, ASK));
        self.jump_if(Cond::Ne, to);
        self.put(add_w_imm(S3, S3, 1, false));
        self.put(cmp_w(S3, S2));
        self.jump_if(Cond::Lo, loop_head);
        self.bind(done_one);
        self.put(add_w(POSITION, POSITION, S2));
        self.bind(matched);
    }

    fn scan_simd(
        &mut self,
        until: SimdUntil,
        cp: i32,
        bounds: i32,
        hit: Label,
        scalar: Label,
        poll_ask: u32,
    ) -> bool {
        let lanes: u32 = if self.one_byte { 16 } else { 8 };
        let shift: u32 = if self.one_byte { 0 } else { 1 };
        let top = self.new_label();
        let vec_loop = self.new_label();
        let vec_found = self.new_label();
        let chunk_done = self.new_label();
        let no_poll = self.new_label();

        self.bind(top);
        // turns = length - position - bounds (signed; safe since bounds <= 0x3fff_ffff).
        self.put(sub_w(S1, LENGTH, POSITION));
        if bounds != 0 {
            self.add_constant(S1, S1, -bounds);
        }
        // Need >= lanes + 1 turns so at least 1 unit stays for `scalar` (which sets UNIT on miss).
        self.put(cmp_w_imm(S1, lanes + 1, false));
        self.jump_if(Cond::Lt, scalar);
        // vec_turns = min(turns - 1, 65536) & !(lanes - 1).
        self.put(sub_w_imm(S1, S1, 1, false));
        self.constant(S2, 65536);
        self.put(cmp_w(S1, S2));
        let capped = self.new_label();
        self.jump_if(Cond::Ls, capped);
        self.put(mov_w(S1, S2));
        self.bind(capped);
        self.put(and_w_imm(S1, S1, !(lanes - 1)));
        // PLACE (x9) = subject + (position + cp) * unit_bytes; S3 (x13) = vec_turns.
        self.put(mov_w(S3, S1));
        if cp == 0 {
            self.put(add(PLACE, SUBJECT, POSITION, Shift::Lsl(shift)));
        } else {
            self.add_constant(S2, POSITION, cp);
            self.put(add(PLACE, SUBJECT, S2, Shift::Lsl(shift)));
        }
        // ADDRESS (x10) = PLACE + vec_turns * unit_bytes (loop end ptr).
        self.put(add(ADDRESS, PLACE, S3, Shift::Lsl(shift)));

        // Setup NEON needle vectors (v1..v5).
        match until {
            SimdUntil::Char(c) => {
                self.constant(S1, c);
                self.asm.put32(if self.one_byte {
                    dup_16b(1, S1)
                } else {
                    dup_8h(1, S1)
                });
            }
            SimdUntil::CharAnd(c, mask) => {
                self.constant(S1, c);
                self.asm.put32(if self.one_byte {
                    dup_16b(1, S1)
                } else {
                    dup_8h(1, S1)
                });
                self.constant(S1, mask);
                self.asm.put32(if self.one_byte {
                    dup_16b(2, S1)
                } else {
                    dup_8h(2, S1)
                });
            }
            SimdUntil::Chars(a, b) => {
                self.constant(S1, a);
                self.asm.put32(if self.one_byte {
                    dup_16b(1, S1)
                } else {
                    dup_8h(1, S1)
                });
                self.constant(S1, b);
                self.asm.put32(if self.one_byte {
                    dup_16b(2, S1)
                } else {
                    dup_8h(2, S1)
                });
            }
            SimdUntil::InTable(tbl, lut) => {
                self.field(adr(S1, 0), Form::A64Adr21, tbl);
                self.asm.put32(ldr_q(1, S1));
                self.field(adr(S1, 0), Form::A64Adr21, lut);
                self.asm.put32(ldr_q(2, S1));
                self.put(movz(S1, 0x0f, 0));
                self.asm.put32(dup_16b(5, S1));
            }
        }

        self.bind(vec_loop);
        self.asm.put32(ldr_q(0, PLACE));
        match until {
            SimdUntil::Char(_) => {
                self.asm.put32(if self.one_byte {
                    cmeq_16b(0, 0, 1)
                } else {
                    cmeq_8h(0, 0, 1)
                });
            }
            SimdUntil::CharAnd(_, _) => {
                self.asm.put32(and_16b(0, 0, 2));
                self.asm.put32(if self.one_byte {
                    cmeq_16b(0, 0, 1)
                } else {
                    cmeq_8h(0, 0, 1)
                });
            }
            SimdUntil::Chars(_, _) => {
                self.asm.put32(if self.one_byte {
                    cmeq_16b(3, 0, 2)
                } else {
                    cmeq_8h(3, 0, 2)
                });
                self.asm.put32(if self.one_byte {
                    cmeq_16b(0, 0, 1)
                } else {
                    cmeq_8h(0, 0, 1)
                });
                self.asm.put32(orr_16b(0, 0, 3));
            }
            SimdUntil::InTable(_, _) => {
                self.asm.put32(ushr_16b_3(3, 0));
                self.asm.put32(and_16b(3, 3, 5));
                self.asm.put32(and_16b(4, 0, 5));
                self.asm.put32(tbl_16b(3, 1, 3));
                self.asm.put32(tbl_16b(4, 2, 4));
                self.asm.put32(cmtst_16b(0, 3, 4));
            }
        }
        self.asm.put32(shrn_8b(0, 0));
        self.asm.put32(fmov_x_d(S1, 0));
        self.field(cbnz(S1, 0), Form::A64Branch19, vec_found);
        self.put(add_imm(PLACE, PLACE, 16, false));
        self.put(cmp(PLACE, ADDRESS, Shift::NONE));
        self.jump_if(Cond::Lo, vec_loop);

        // Chunk done with no hit: position += vec_turns (S3).
        self.bind(chunk_done);
        self.put(add_w(POSITION, POSITION, S3));
        self.constant(S2, 65536);
        self.put(cmp_w(S3, S2));
        self.jump_if(Cond::Ne, no_poll);
        // Hit 65536 poll boundary: force poll via host (`ticks == 0`).
        self.put(mov_w(TICKS, XZR));
        self.call_host(poll_ask);
        self.jump(top);
        self.bind(no_poll);
        self.jump(scalar);

        // Hit in vector at PLACE: lane = clz(rbit(mask)) >> (2 if u8 else 3).
        self.bind(vec_found);
        self.asm.put32(rbit_x(S1, S1));
        self.asm.put32(clz_x(S1, S1));
        self.put(lsr_imm(S1, S1, if self.one_byte { 2 } else { 3 }));
        // Load matching unit directly from PLACE + lane * unit_bytes!
        if self.one_byte {
            self.put(ldrb_x(UNIT, PLACE, S1));
        } else {
            self.put(ldrh_x(UNIT, PLACE, S1));
        }
        // position = (PLACE - SUBJECT) / unit_bytes - cp + lane.
        self.put(sub(PLACE, PLACE, SUBJECT, Shift::NONE));
        if !self.one_byte {
            self.put(lsr_imm(PLACE, PLACE, 1));
        }
        if cp != 0 {
            self.add_constant(PLACE, PLACE, -cp);
        }
        self.put(add_w(POSITION, PLACE, S1));
        self.moved();
        self.jump(hit);
        true
    }

    fn scan_strided_table(
        &mut self,
        table: Label,
        cp: i32,
        by: i32,
        bounds: i32,
        hit: Label,
        miss: Label,
        poll_ask: u32,
    ) -> bool {
        let head = self.new_label();
        let do_poll = self.new_label();
        // Hoist table ptr in S3 (x13) and end_pos = length - bounds in PLACE (x9).
        self.put(sub_w(PLACE, LENGTH, POSITION));
        self.add_constant(PLACE, PLACE, -bounds);
        self.put(cmp_w_imm(PLACE, 0, false));
        self.jump_if(Cond::Le, miss);
        self.add_constant(PLACE, LENGTH, -bounds);
        self.field(adr(S3, 0), Form::A64Adr21, table);
        self.bind(head);
        self.put(cmp_w(POSITION, PLACE));
        self.jump_if(Cond::Hs, miss);
        // Load 1 unit at position + cp.
        let load_idx = if cp == 0 {
            POSITION
        } else {
            self.add_constant(S1, POSITION, cp);
            S1
        };
        if self.one_byte {
            self.put(ldrb_x(UNIT, SUBJECT, load_idx));
        } else {
            self.put(ldrh_x(UNIT, SUBJECT, load_idx));
        }
        self.put(and_w_imm(S2, UNIT, 127));
        self.put(ldrb_x(S1, S3, S2));
        self.field(cbnz_w(S1, 0), Form::A64Branch19, hit);
        self.add_constant(POSITION, POSITION, by);
        self.put(subs_w_imm(TICKS, TICKS, 1, false));
        self.jump_if(Cond::Ne, head);
        self.bind(do_poll);
        self.call_host(poll_ask);
        // Reload hoisted registers after host call.
        self.add_constant(PLACE, LENGTH, -bounds);
        self.field(adr(S3, 0), Form::A64Adr21, table);
        self.jump(head);
        true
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
        if cfg!(debug_assertions) && !self.info.leaf {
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
            ("prologue", |m| m.prologue(EntryInfo::default())),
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

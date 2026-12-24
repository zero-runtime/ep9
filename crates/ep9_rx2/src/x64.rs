//! The x86-64 backend (the register table is in [`crate::masm`]). The body is the same for System V
//! and Windows; only the entry, the exit and the arguments of the host call differ.
//!
//! ```text
//! System V:  push rbp; mov rbp, rsp; push rbx; sub rsp, 8
//! Windows:   push rbp; push rbx; push rsi; push rdi; sub rsp, 40     (32 bytes for the callee)
//! ```
//!
//! The code never moves rsp after the prologue: a host call from the body is a jump with the place
//! to go on in rcx, and one shared piece makes the call. So one unwind rule holds for all of it.

use ep9_masm::enc::x64::{self, *};
use ep9_masm::{Arch, Assembler, Form, Label, Target};

use crate::frame::{INTERRUPTED, offset};
use crate::masm::{Cond, Masm, Text};

const CALL: Reg = RBX;
const SUBJECT: Reg = R8;
const POSITION: Reg = R9;
const LENGTH: Reg = RSI;
const UNIT: Reg = RDX;
const STACK: Reg = R10;
const REGISTERS: Reg = R11;
const TICKS: Reg = RDI;
/// Scratch: S1 is also the operand and the answer of a host call, S2 its place to go on.
const S1: Reg = RAX;
const S2: Reg = RCX;

pub(crate) struct X64 {
    asm: Assembler,
    one_byte: bool,
    windows: bool,
    host: Label,
    epilogue: Label,
    /// An instruction with an operand out of its range.
    broken: bool,
}

/// A field of the record.
fn field(offset: i32) -> Mem {
    Mem::new(CALL, offset)
}

fn condition(cond: Cond) -> x64::Cond {
    match cond {
        Cond::Eq => x64::Cond::E,
        Cond::Ne => x64::Cond::Ne,
        Cond::Lo => x64::Cond::B,
        Cond::Hs => x64::Cond::Ae,
        Cond::Ls => x64::Cond::Be,
        Cond::Hi => x64::Cond::A,
        Cond::Lt => x64::Cond::L,
        Cond::Ge => x64::Cond::Ge,
    }
}

/// The CFI of the System V text: one frame from the prologue to the epilogue, its last code.
#[cfg(all(unix, target_arch = "x86_64"))]
pub(crate) fn cfi(epilogue: usize) -> ep9_platform::unwind::cfi::CfiProgram {
    use ep9_platform::unwind::cfi::{CfiProgram, reg::x86_64 as dwarf};
    let mut p = CfiProgram::new();
    // push rbp (1 byte), mov rbp, rsp (3 bytes), push rbx (1 byte)
    p.advance_loc(1).def_cfa_offset(16).offset(dwarf::RBP, 2);
    p.advance_loc(3).def_cfa_register(dwarf::RBP);
    p.advance_loc(1).offset(dwarf::RBX, 3);
    // add rsp, 8 (4 bytes) and pop rbx (1 byte): as long as the prologue so far. Then pop rbp.
    p.advance_loc(epilogue as u32).restore(dwarf::RBX);
    p.advance_loc(1).def_cfa(dwarf::RSP, 8).restore(dwarf::RBP);
    p
}

/// The UNWIND_INFO of the Windows text.
#[cfg(any(windows, test))]
pub(crate) fn unwind_info() -> Vec<u8> {
    use ep9_platform::unwind::win64::{UnwindInfoBuilder, reg};
    let mut b = UnwindInfoBuilder::new();
    b.push_nonvol(1, reg::RBP)
        .push_nonvol(2, reg::RBX)
        .push_nonvol(3, reg::RSI)
        .push_nonvol(4, reg::RDI)
        .alloc(8, 40);
    b.encode()
}

impl X64 {
    /// A backend for a program of this form.
    pub(crate) fn new(one_byte: bool) -> X64 {
        let mut asm = Assembler::new(Arch::X64);
        let [host, epilogue] = [(); 2].map(|()| asm.new_label());
        X64 {
            asm,
            one_byte,
            windows: cfg!(windows),
            host,
            epilogue,
            broken: false,
        }
    }

    /// The code for one system on any host (the test of the Windows form runs everywhere).
    #[cfg(test)]
    pub(crate) fn for_system(one_byte: bool, windows: bool) -> X64 {
        X64 {
            windows,
            ..X64::new(one_byte)
        }
    }

    fn put(&mut self, insn: Insn) {
        self.asm.put(insn.as_bytes());
    }

    fn try_put(&mut self, insn: Result<Insn, EncError>) {
        match insn {
            Ok(insn) => self.put(insn),
            Err(_) => self.broken = true,
        }
    }

    /// An instruction with a rel32 to the label `to`.
    fn put_to(&mut self, insn: Result<Insn, EncError>, to: Label) {
        let done = insn.is_ok_and(|insn| {
            let at = insn.field().expect("a rel32 field");
            self.asm
                .x64(insn.as_bytes(), at, Form::X64Rel32, Target::Local(to))
                .is_ok()
        });
        self.broken |= !done;
    }

    /// The units at the position + `cp`.
    fn units(&self, cp: i32) -> MemX {
        let shift = if self.one_byte { 0 } else { 1 };
        MemX {
            base: SUBJECT,
            index: POSITION,
            shift,
            disp: cp << shift,
        }
    }

    fn register(r: u16) -> Mem {
        Mem::new(REGISTERS, i32::from(r) * 4)
    }

    /// The state from the record in rbx.
    fn load_state(&mut self) {
        self.put(mov_load(SUBJECT, field(offset!(subject))));
        self.put(mov_load(REGISTERS, field(offset!(registers))));
        self.put(mov_load(STACK, field(offset!(stack))));
        self.put(mov_load32(POSITION, field(offset!(position))));
        self.put(mov_load32(LENGTH, field(offset!(length))));
        self.put(mov_load32(UNIT, field(offset!(unit))));
        self.put(mov_load32(TICKS, field(offset!(ticks))));
    }
}

impl Masm for X64 {
    fn offset(&self) -> usize {
        self.asm.offset() as usize
    }

    fn new_label(&mut self) -> Label {
        self.asm.new_label()
    }

    fn bind(&mut self, label: Label) {
        self.broken |= self.asm.bind(label).is_err();
    }

    fn jump(&mut self, to: Label) {
        self.put_to(jmp_rel32(0), to);
    }

    fn jump_if(&mut self, cond: Cond, to: Label) {
        self.put_to(jcc_rel32(condition(cond), 0), to);
    }

    fn prologue(&mut self, _words: bool) {
        self.put(push(RBP));
        if self.windows {
            self.put(push(RBX));
            self.put(push(RSI));
            self.put(push(RDI));
            self.put(sub_ri(RSP, 40));
            self.put(mov_rr(CALL, RCX));
        } else {
            self.put(mov_rr(RBP, RSP));
            self.put(push(RBX));
            self.put(sub_ri(RSP, 8));
            self.put(mov_rr(CALL, RDI));
        }
        self.load_state();
    }

    fn exit(&mut self, code: u32) {
        self.put(mov_r32_imm(RAX, code));
        self.jump(self.epilogue);
    }

    fn call_host(&mut self, ask: u32) {
        let on = self.new_label();
        self.put(mov_r32_imm(S1, ask));
        self.put_to(Ok(lea_rip(S2, 0)), on);
        self.jump(self.host);
        self.bind(on);
        self.put(test_r32(S1, S1));
    }

    fn finish(mut self) -> Option<(X64, usize)> {
        // The host call: eax is the operand, rcx the place to go on.
        self.bind(self.host);
        self.put(mov_store(field(offset!(resume)), S2));
        self.put(mov_store(field(offset!(stack)), STACK));
        self.put(mov_store32(field(offset!(position)), POSITION));
        self.put(mov_store32(field(offset!(unit)), UNIT));
        self.put(mov_store32(field(offset!(ticks)), TICKS));
        if self.windows {
            self.put(mov_rr(RCX, CALL));
            self.put(mov_r32(RDX, S1));
        } else {
            self.put(mov_rr(RDI, CALL));
            self.put(mov_r32(RSI, S1));
        }
        self.put(mov_load(RAX, field(offset!(host))));
        self.put(call_r(RAX));
        self.put(cmp_r32_ri(S1, INTERRUPTED as i32));
        // eax is the code of the end too.
        self.jump_if(Cond::Hs, self.epilogue);
        self.load_state();
        self.put(mov_load(S2, field(offset!(resume))));
        self.put(jmp_r(S2));
        let epilogue = self.offset();
        self.bind(self.epilogue);
        if self.windows {
            self.put(add_ri(RSP, 40));
            self.put(pop(RDI));
            self.put(pop(RSI));
        } else {
            self.put(add_ri(RSP, 8));
        }
        self.put(pop(RBX));
        self.put(pop(RBP));
        self.put(ret());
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
        self.put(add_r32_ri(TICKS, -1));
    }

    fn tick_masked(&mut self, mask: u32) {
        self.put(add_r32_ri(TICKS, -1));
        self.put(test_r32_ri(TICKS, mask as i32));
    }

    fn advance(&mut self, by: i32) {
        self.put(add_r32_ri(POSITION, by));
    }

    fn compare_place(&mut self, cp: i32) {
        if cp == 0 {
            return self.put(cmp_r32(POSITION, LENGTH));
        }
        // A place before the subject is negative: its low half is above each length.
        self.put(lea(S1, Mem::new(POSITION, cp)));
        self.put(cmp_r32(S1, LENGTH));
    }

    fn jump_at_start(&mut self, cp: i32, at_start: bool, to: Label) {
        if cp == 0 {
            self.put(test_r32(POSITION, POSITION));
        } else {
            self.put(cmp_r32_ri(POSITION, -cp));
        }
        self.jump_if(if at_start { Cond::Eq } else { Cond::Ne }, to);
    }

    fn compare_position_length(&mut self) {
        self.put(cmp_r32(POSITION, LENGTH));
    }

    fn position_from_end(&mut self, cp: i32) {
        self.put(mov_r32(POSITION, LENGTH));
        if cp != 0 {
            self.put(add_r32_ri(POSITION, -cp));
        }
    }

    fn compare_left(&mut self, n: i32) {
        self.put(mov_r32(S1, LENGTH));
        self.put(sub_r32(S1, POSITION));
        self.put(cmp_r32_ri(S1, n));
    }

    fn load(&mut self, units: u8, cp: i32) {
        let at = self.units(cp);
        let bytes = u32::from(units) * if self.one_byte { 1 } else { 2 };
        self.try_put(match bytes {
            1 => movzx_load8_x(UNIT, at),
            2 => movzx_load16_x(UNIT, at),
            _ => mov_load32_x(UNIT, at),
        });
    }

    fn compare_unit(&mut self, with: u32) {
        self.put(cmp_r32_ri(UNIT, with as i32));
    }

    fn compare_unit_and(&mut self, mask: u32, with: u32) {
        if with == 0 {
            return self.put(test_r32_ri(UNIT, mask as i32));
        }
        self.put(mov_r32(S1, UNIT));
        self.put(and_r32_ri(S1, mask as i32));
        self.put(cmp_r32_ri(S1, with as i32));
    }

    fn compare_unit_minus_and(&mut self, minus: u32, mask: u32, with: u32) {
        self.put(lea(S1, Mem::new(UNIT, -(minus as i32))));
        self.put(and_r32_ri(S1, mask as i32));
        self.put(cmp_r32_ri(S1, with as i32));
    }

    fn compare_unit_range(&mut self, from: u32, last: u32) {
        if from == 0 {
            return self.put(cmp_r32_ri(UNIT, last as i32));
        }
        self.put(lea(S1, Mem::new(UNIT, -(from as i32))));
        self.put(cmp_r32_ri(S1, (last - from) as i32));
    }

    fn jump_table(&mut self, table: Label, set: bool, to: Label) {
        self.put_to(Ok(lea_rip(S1, 0)), table);
        self.put(mov_r32(S2, UNIT));
        self.put(and_r32_ri(S2, 127));
        self.try_put(cmp_m8_ri_x(
            MemX {
                base: S1,
                index: S2,
                shift: 0,
                disp: 0,
            },
            0,
        ));
        self.jump_if(if set { Cond::Ne } else { Cond::Eq }, to);
    }

    fn jump_word(&mut self, word: bool, to: Label) {
        self.put(mov_load(S1, field(offset!(words))));
        self.try_put(cmp_m8_ri_x(
            MemX {
                base: S1,
                index: UNIT,
                shift: 0,
                disp: 0,
            },
            0,
        ));
        self.jump_if(if word { Cond::Ne } else { Cond::Eq }, to);
    }

    fn set_register(&mut self, r: u16, v: i32) {
        self.put(mov_store32_ri(Self::register(r), v));
    }

    fn clear_registers(&mut self, from: u16, to: u16) {
        let mut r = u32::from(from);
        while r <= u32::from(to) {
            let at = Self::register(r as u16);
            if r < u32::from(to) {
                self.put(mov_store_ri(at, -1));
                r += 2;
            } else {
                self.put(mov_store32_ri(at, -1));
                r += 1;
            }
        }
    }

    fn advance_register(&mut self, r: u16, by: i32) {
        self.put(add_m32_ri(Self::register(r), by));
    }

    fn position_to_register(&mut self, r: u16, cp: i32) {
        let mut from = POSITION;
        if cp != 0 {
            self.put(lea(S1, Mem::new(POSITION, cp)));
            from = S1;
        }
        self.put(mov_store32(Self::register(r), from));
    }

    fn register_to_position(&mut self, r: u16) {
        self.put(mov_load32(POSITION, Self::register(r)));
    }

    fn compare_register(&mut self, r: u16, v: i32) {
        self.put(cmp_m32_ri(Self::register(r), v));
    }

    fn compare_register_position(&mut self, r: u16) {
        self.put(cmp_r32_load(POSITION, Self::register(r)));
    }

    fn compare_room(&mut self) {
        self.put(cmp_load(STACK, field(offset!(room))));
    }

    fn push_position(&mut self) {
        self.put(mov_store32(Mem::new(STACK, 0), POSITION));
        self.put(add_ri(STACK, 4));
    }

    fn push_register(&mut self, r: u16) {
        self.put(mov_load32(S1, Self::register(r)));
        self.put(mov_store32(Mem::new(STACK, 0), S1));
        self.put(add_ri(STACK, 4));
    }

    fn push_code(&mut self, to: Label) {
        // The low half of the address: the upper half is the same for the whole text.
        self.put_to(Ok(lea_rip(S1, 0)), to);
        self.put(mov_store32(Mem::new(STACK, 0), S1));
        self.put(add_ri(STACK, 4));
    }

    fn pop_position(&mut self) {
        self.put(add_ri(STACK, -4));
        self.put(mov_load32(POSITION, Mem::new(STACK, 0)));
    }

    fn pop_register(&mut self, r: u16) {
        self.put(add_ri(STACK, -4));
        self.put(mov_load32(S1, Mem::new(STACK, 0)));
        self.put(mov_store32(Self::register(r), S1));
    }

    fn pop_code(&mut self) {
        self.put(add_ri(STACK, -4));
        self.put(mov_load32(S1, Mem::new(STACK, 0)));
        self.put(mov_load(S2, field(offset!(high))));
        self.put(or(S1, S2));
        self.put(jmp_r(S1));
    }

    fn stack_to_register(&mut self, r: u16) {
        self.put(mov_load(S2, field(offset!(stack_base))));
        self.put(mov_rr(S1, STACK));
        self.put(sub(S1, S2));
        self.try_put(shr_ri(S1, 2));
        self.put(mov_store32(Self::register(r), S1));
    }

    fn register_to_stack(&mut self, r: u16) {
        self.put(mov_load32(S1, Self::register(r)));
        self.put(mov_load(S2, field(offset!(stack_base))));
        self.try_put(lea_x(
            S1,
            MemX {
                base: S2,
                index: S1,
                shift: 2,
                disp: 0,
            },
        ));
        if cfg!(debug_assertions) {
            let on = self.new_label();
            self.put(cmp(STACK, S1));
            self.jump_if(Cond::Hs, on);
            self.put(int3());
            self.bind(on);
        }
        self.put(mov_rr(STACK, S1));
    }

    fn compare_top_position(&mut self) {
        self.put(cmp_r32_load(POSITION, Mem::new(STACK, -4)));
    }

    fn drop_top(&mut self) {
        self.put(add_ri(STACK, -4));
    }

    fn assert_not_empty(&mut self) {
        if cfg!(debug_assertions) {
            let on = self.new_label();
            self.put(cmp_load(STACK, field(offset!(stack_base))));
            self.jump_if(Cond::Hi, on);
            self.put(int3());
            self.bind(on);
        }
    }
}

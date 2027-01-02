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
use crate::masm::{Cond, EntryInfo, Masm, SimdUntil, Text};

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
    info: EntryInfo,
    start: Label,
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
        Cond::Le => x64::Cond::Le,
        Cond::Ge => x64::Cond::Ge,
    }
}

/// The CFI of the System V text: one frame from the prologue to the epilogue, or empty for a leaf text.
#[cfg(all(unix, target_arch = "x86_64"))]
pub(crate) fn cfi(epilogue: usize, leaf: bool) -> ep9_platform::unwind::cfi::CfiProgram {
    use ep9_platform::unwind::cfi::{CfiProgram, reg::x86_64 as dwarf};
    let mut p = CfiProgram::new();
    if leaf {
        return p;
    }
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
pub(crate) fn unwind_info(leaf: bool) -> Vec<u8> {
    use ep9_platform::unwind::win64::{UnwindInfoBuilder, reg};
    let mut b = UnwindInfoBuilder::new();
    if leaf {
        b.push_nonvol(1, reg::RSI);
        return b.encode();
    }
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
        let [start, host, epilogue] = [(); 3].map(|()| asm.new_label());
        X64 {
            asm,
            one_byte,
            windows: cfg!(windows),
            info: EntryInfo::default(),
            start,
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
    fn load_state(&mut self, with_unit: bool) {
        self.put(mov_load(SUBJECT, field(offset!(subject))));
        self.put(mov_load(REGISTERS, field(offset!(registers))));
        if self.info.stack {
            self.put(mov_load(STACK, field(offset!(stack))));
        }
        self.put(mov_load32(POSITION, field(offset!(position))));
        self.put(mov_load32(LENGTH, field(offset!(length))));
        if with_unit {
            self.put(mov_load32(UNIT, field(offset!(unit))));
        }
        self.put(mov_load32(TICKS, field(offset!(ticks))));
    }

    /// Broadcasts `value` into SSE2 register `xmm` (`1..=3`), clobbering `S1`.
    fn sse2_broadcast(&mut self, xmm: u8, value: u32) {
        let r = xmm;
        self.put(mov_r32_imm(S1, value));
        // movd xmm_r, eax
        self.asm.put(&[0x66, 0x0f, 0x6e, 0xc0 | (r << 3)]);
        if self.one_byte {
            // punpcklbw xmm_r, xmm_r
            self.asm.put(&[0x66, 0x0f, 0x60, 0xc0 | (r << 3) | r]);
        }
        // punpcklwd xmm_r, xmm_r
        self.asm.put(&[0x66, 0x0f, 0x61, 0xc0 | (r << 3) | r]);
        // pshufd xmm_r, xmm_r, 0
        self.asm.put(&[0x66, 0x0f, 0x70, 0xc0 | (r << 3) | r, 0x00]);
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

    fn prologue(&mut self, info: EntryInfo) {
        self.info = info;
        self.bind(self.start);
        if info.leaf {
            if self.windows {
                // Args: rcx=subject, rdx=pos|(len<<32), r8=registers, r9=stack.
                self.put(push(RSI));
                self.put(mov_rr(REGISTERS, R8));
                self.put(mov_rr(SUBJECT, RCX));
                if info.stack {
                    self.put(mov_rr(STACK, R9));
                }
                self.put(mov_r32(POSITION, RDX));
                self.put(mov_rr(LENGTH, RDX));
                self.try_put(shr_ri(LENGTH, 32));
            } else {
                // Args: rdi=subject, rsi=pos|(len<<32), rdx=registers, rcx=stack.
                self.put(mov_rr(SUBJECT, RDI));
                self.put(mov_r32(POSITION, RSI));
                self.try_put(shr_ri(LENGTH, 32));
                self.put(mov_rr(REGISTERS, RDX));
                if info.stack {
                    self.put(mov_rr(STACK, RCX));
                }
            }
            return;
        }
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
        self.load_state(info.entry_unit);
    }

    fn exit(&mut self, code: u32) {
        self.put(mov_r32_imm(RAX, code));
        if self.info.leaf && !self.windows {
            self.put(ret());
        } else {
            self.jump(self.epilogue);
        }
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
        if self.info.leaf {
            let epilogue = self.offset();
            self.bind(self.epilogue);
            if self.windows {
                self.put(pop(RSI));
            }
            self.put(ret());
            return (!self.broken).then_some((self, epilogue));
        }
        // The host call: eax is the operand, rcx the place to go on.
        self.bind(self.host);
        self.put(mov_store(field(offset!(resume)), S2));
        if self.info.stack {
            self.put(mov_store(field(offset!(stack)), STACK));
        }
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
        self.load_state(true);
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

    fn prefers_switch(&self) -> bool {
        false
    }

    fn switch_unit(&mut self, class_table: Label, jump_table: Label, above: Label) {
        if !self.one_byte {
            self.put(cmp_r32_ri(UNIT, 0xff));
            self.jump_if(Cond::Hi, above);
        }
        self.put_to(Ok(lea_rip(S1, 0)), class_table);
        self.try_put(movzx_load8_x(
            S2,
            MemX {
                base: S1,
                index: UNIT,
                shift: 0,
                disp: 0,
            },
        ));
        self.put_to(Ok(lea_rip(S1, 0)), jump_table);
        // movsxd rcx, dword ptr [rax + rcx*4] (S2 = rcx, S1 = rax).
        self.asm.put(&[0x48, 0x63, 0x0c, 0x88]);
        self.put(add(S1, S2));
        self.put(jmp_r(S1));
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
        self.put_to(Ok(lea_rip(S2, 0)), table);
        self.bind(inner);
        self.put(cmp_r32(POSITION, LENGTH));
        self.jump_if(Cond::Hs, eof);
        if self.one_byte {
            self.try_put(movzx_load8_x(
                UNIT,
                MemX {
                    base: SUBJECT,
                    index: POSITION,
                    shift: 0,
                    disp: 0,
                },
            ));
        } else {
            self.try_put(movzx_load16_x(
                UNIT,
                MemX {
                    base: SUBJECT,
                    index: POSITION,
                    shift: 1,
                    disp: 0,
                },
            ));
            self.put(cmp_r32_ri(UNIT, 0xff));
            self.jump_if(Cond::Hi, if above_stays { advance } else { leave });
        }
        self.try_put(cmp_m8_ri_x(
            MemX {
                base: S2,
                index: UNIT,
                shift: 0,
                disp: 0,
            },
            0,
        ));
        self.jump_if(Cond::Ne, leave);
        self.bind(advance);
        self.put(add_r32_ri(POSITION, 1));
        if let Some(skip_ask) = skip_ask {
            let slow = self.new_label();
            self.put(add_r32_ri(TICKS, -1));
            self.put(test_r32_ri(TICKS, skip_mask as i32));
            self.jump_if(Cond::Eq, slow);
            self.jump(inner);
            self.bind(slow);
            self.call_host(skip_ask);
            self.put_to(Ok(lea_rip(S2, 0)), table);
            self.jump(inner);
        } else {
            self.put(add_r32_ri(TICKS, -1));
            self.jump_if(Cond::Ne, inner);
            self.call_host(poll_ask);
            self.put_to(Ok(lea_rip(S2, 0)), table);
            self.jump(inner);
        }
    }

    fn not_back_ref_exact(&mut self, r: u16, to: Label, slow: Label) {
        let matched = self.new_label();
        let shift = if self.one_byte { 0 } else { 1 };
        // eax = from; if from < 0 => unset capture matches empty.
        self.put(mov_load32(S1, Self::register(r)));
        self.put(test_r32(S1, S1));
        self.jump_if(Cond::Lt, matched);
        // ecx = end; safety guard end <= length.
        self.put(mov_load32(S2, Self::register(r + 1)));
        self.put(cmp_r32(S2, LENGTH));
        self.jump_if(Cond::Hi, slow);
        // ecx = len = end - from; if len <= 0 => empty capture matches empty.
        self.put(sub_r32(S2, S1));
        self.jump_if(Cond::Le, matched);
        // Fast path for 1-unit (and 2-unit one-byte) exact backrefs without touching UNIT (rdx).
        let check2 = self.one_byte.then(|| self.new_label());
        self.put(cmp_r32_ri(S2, 1));
        self.jump_if(Cond::Ne, check2.unwrap_or(slow));
        // len == 1: need position < length.
        self.put(cmp_r32(POSITION, LENGTH));
        self.jump_if(Cond::Hs, to);
        let at_from = MemX {
            base: SUBJECT,
            index: S1,
            shift,
            disp: 0,
        };
        let at_pos = MemX {
            base: SUBJECT,
            index: POSITION,
            shift,
            disp: 0,
        };
        if self.one_byte {
            self.try_put(movzx_load8_x(S1, at_from));
            self.try_put(movzx_load8_x(S2, at_pos));
        } else {
            self.try_put(movzx_load16_x(S1, at_from));
            self.try_put(movzx_load16_x(S2, at_pos));
        }
        self.put(cmp_r32(S1, S2));
        self.jump_if(Cond::Ne, to);
        self.put(add_r32_ri(POSITION, 1));
        if let Some(check2) = check2 {
            self.jump(matched);
            self.bind(check2);
            self.put(cmp_r32_ri(S2, 2));
            self.jump_if(Cond::Ne, slow);
            // len == 2 (one-byte): need position + 2 <= length.
            self.put(lea(S2, Mem::new(POSITION, 2)));
            self.put(cmp_r32(S2, LENGTH));
            self.jump_if(Cond::Hi, to);
            let at_from = MemX {
                base: SUBJECT,
                index: S1,
                shift: 0,
                disp: 0,
            };
            let at_pos = MemX {
                base: SUBJECT,
                index: POSITION,
                shift: 0,
                disp: 0,
            };
            self.try_put(movzx_load16_x(S1, at_from));
            self.try_put(movzx_load16_x(S2, at_pos));
            self.put(cmp_r32(S1, S2));
            self.jump_if(Cond::Ne, to);
            self.put(add_r32_ri(POSITION, 2));
        }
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
        #[cfg(target_arch = "aarch64")]
        if matches!(until, SimdUntil::InTable(_, _)) {
            return false;
        }
        let lanes: i32 = if self.one_byte { 16 } else { 8 };
        let shift: u8 = if self.one_byte { 0 } else { 1 };
        let top = self.new_label();
        let capped = self.new_label();
        let vec_loop = self.new_label();
        let vec_found = self.new_label();
        let no_poll = self.new_label();

        self.bind(top);
        // S1 (eax) = turns = length - position - bounds (signed; safe since bounds <= 0x3fff_ffff).
        self.put(mov_r32(S1, LENGTH));
        self.put(sub_r32(S1, POSITION));
        if bounds != 0 {
            self.put(add_r32_ri(S1, -bounds));
        }
        // Need >= lanes + 1 turns so >= 1 unit stays for `scalar` (which sets UNIT on miss).
        self.put(cmp_r32_ri(S1, lanes + 1));
        self.jump_if(Cond::Lt, scalar);
        // S2 (ecx) = vec_turns = min(turns - 1, 65536) & !(lanes - 1).
        self.put(add_r32_ri(S1, -1));
        self.put(cmp_r32_ri(S1, 65536));
        self.jump_if(Cond::Ls, capped);
        self.put(mov_r32_imm(S1, 65536));
        self.bind(capped);
        self.put(and_r32_ri(S1, !(lanes - 1)));
        self.put(mov_r32(S2, S1));

        // Setup SSE2 needles in xmm1..xmm3 (clobbers S1, preserves S2 = vec_turns).
        match until {
            SimdUntil::Char(c) => {
                self.sse2_broadcast(1, c);
            }
            SimdUntil::CharAnd(c, mask) => {
                self.sse2_broadcast(1, c);
                self.sse2_broadcast(2, mask);
            }
            SimdUntil::Chars(a, b) => {
                self.sse2_broadcast(1, a);
                self.sse2_broadcast(3, b);
            }
            #[cfg(target_arch = "aarch64")]
            SimdUntil::InTable(_, _) => unreachable!(),
        }

        // S1 (rax) = ptr = subject + (position + cp) * unit_bytes.
        // UNIT (rdx) = chunk_end = ptr + vec_turns * unit_bytes (dead until hit/scalar!).
        self.try_put(lea_x(S1, self.units(cp)));
        self.try_put(lea_x(
            UNIT,
            MemX {
                base: S1,
                index: S2,
                shift,
                disp: 0,
            },
        ));

        self.bind(vec_loop);
        // movdqu xmm0, [rax]
        self.asm.put(&[0xf3, 0x0f, 0x6f, 0x00]);
        match until {
            SimdUntil::Char(_) => {
                self.asm.put(if self.one_byte {
                    &[0x66, 0x0f, 0x74, 0xc1] // pcmpeqb xmm0, xmm1
                } else {
                    &[0x66, 0x0f, 0x75, 0xc1] // pcmpeqw xmm0, xmm1
                });
            }
            SimdUntil::CharAnd(_, _) => {
                self.asm.put(&[0x66, 0x0f, 0xdb, 0xc2]); // pand xmm0, xmm2
                self.asm.put(if self.one_byte {
                    &[0x66, 0x0f, 0x74, 0xc1] // pcmpeqb xmm0, xmm1
                } else {
                    &[0x66, 0x0f, 0x75, 0xc1] // pcmpeqw xmm0, xmm1
                });
            }
            SimdUntil::Chars(_, _) => {
                self.asm.put(&[0x66, 0x0f, 0x6f, 0xd0]); // movdqa xmm2, xmm0
                self.asm.put(if self.one_byte {
                    &[0x66, 0x0f, 0x74, 0xc1] // pcmpeqb xmm0, xmm1
                } else {
                    &[0x66, 0x0f, 0x75, 0xc1] // pcmpeqw xmm0, xmm1
                });
                self.asm.put(if self.one_byte {
                    &[0x66, 0x0f, 0x74, 0xd3] // pcmpeqb xmm2, xmm3
                } else {
                    &[0x66, 0x0f, 0x75, 0xd3] // pcmpeqw xmm2, xmm3
                });
                self.asm.put(&[0x66, 0x0f, 0xeb, 0xc2]); // por xmm0, xmm2
            }
            #[cfg(target_arch = "aarch64")]
            SimdUntil::InTable(_, _) => unreachable!(),
        }
        // pmovmskb ecx, xmm0
        self.asm.put(&[0x66, 0x0f, 0xd7, 0xc8]);
        self.put(test_r32(S2, S2));
        self.jump_if(Cond::Ne, vec_found);
        self.put(add_ri(S1, 16));
        self.put(cmp(S1, UNIT));
        self.jump_if(Cond::Lo, vec_loop);

        // Chunk done with no hit: new_pos = (rax - subject) / unit_bytes - cp.
        self.put(sub(S1, SUBJECT));
        if !self.one_byte {
            self.try_put(shr_ri(S1, 1));
        }
        if cp != 0 {
            self.put(add_r32_ri(S1, -cp));
        }
        // S2 = vec_turns = new_pos - old_pos.
        self.put(mov_r32(S2, S1));
        self.put(sub_r32(S2, POSITION));
        self.put(mov_r32(POSITION, S1));
        self.put(cmp_r32_ri(S2, 65536));
        self.jump_if(Cond::Ne, no_poll);
        // Hit 65536 poll boundary: set ticks = 0 so Host::answer calls poll().
        self.put(mov_r32_imm(TICKS, 0));
        self.call_host(poll_ask);
        self.jump(top);
        self.bind(no_poll);
        self.jump(scalar);

        // Hit in vector at [rax]: ecx = bitmask.
        self.bind(vec_found);
        // bsf ecx, ecx
        self.asm.put(&[0x0f, 0xbc, 0xc9]);
        if !self.one_byte {
            self.try_put(shr_r32_ri(S2, 1));
        }
        // Load matching unit directly from [rax + rcx * unit_bytes] into UNIT (edx)!
        let hit_mem = MemX {
            base: S1,
            index: S2,
            shift,
            disp: 0,
        };
        if self.one_byte {
            self.try_put(movzx_load8_x(UNIT, hit_mem));
        } else {
            self.try_put(movzx_load16_x(UNIT, hit_mem));
        }
        // position = (rax - subject) / unit_bytes - cp + lane.
        self.put(sub(S1, SUBJECT));
        if !self.one_byte {
            self.try_put(shr_ri(S1, 1));
        }
        if cp != 0 {
            self.put(add_r32_ri(S1, -cp));
        }
        self.put(add_r32(S1, S2));
        self.put(mov_r32(POSITION, S1));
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
        // Hoist table ptr in S1 (rax): body only uses S2 (rcx) + UNIT (rdx).
        // First check if initial position + bounds >= length (avoid underflow on length - bounds).
        self.put(lea(S2, Mem::new(POSITION, bounds)));
        self.put(cmp_r32(S2, LENGTH));
        self.jump_if(Cond::Hs, miss);
        self.put_to(Ok(lea_rip(S1, 0)), table);
        self.bind(head);
        // Check position + bounds < length.
        self.put(lea(S2, Mem::new(POSITION, bounds)));
        self.put(cmp_r32(S2, LENGTH));
        self.jump_if(Cond::Hs, miss);
        // Load 1 unit at position + cp.
        let at = self.units(cp);
        self.try_put(if self.one_byte {
            movzx_load8_x(UNIT, at)
        } else {
            movzx_load16_x(UNIT, at)
        });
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
        self.jump_if(Cond::Ne, hit);
        self.put(add_r32_ri(POSITION, by));
        self.put(add_r32_ri(TICKS, -1));
        self.jump_if(Cond::Ne, head);
        self.call_host(poll_ask);
        self.put_to(Ok(lea_rip(S1, 0)), table);
        self.jump(head);
        true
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
        if self.info.leaf {
            self.put_to(Ok(lea_rip(S2, 0)), self.start);
            self.try_put(shr_ri(S2, 32));
            self.try_put(shl_ri(S2, 32));
        } else {
            self.put(mov_load(S2, field(offset!(high))));
        }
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
        if cfg!(debug_assertions) && !self.info.leaf {
            let on = self.new_label();
            self.put(cmp_load(STACK, field(offset!(stack_base))));
            self.jump_if(Cond::Hi, on);
            self.put(int3());
            self.bind(on);
        }
    }
}

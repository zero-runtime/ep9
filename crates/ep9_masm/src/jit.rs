//! `finalize_jit` (feature `jit`): JIT code, where absolute addresses are allowed (H34).
//!
//! | Kind | Forms | Value |
//! |---|---|---|
//! | Local | every pc-relative form | the distance to the label (resolved at emit) |
//! | Stub | B/BL, rel32 | a direct call inside the code range: the distance to [`JitEnv::stub`] |
//! | Runtime | B/BL, rel32; Abs64; a register-relative form | a direct call; an indirect call through an immediate; or through the isolate table ([`JitEnv::runtime_slot`]) |
//! | LinkSlot | Abs64 | resolved at finalize: an immediate ([`JitEnv::link`]) |
//! | IcCell | Abs64; a register-relative form | the address of the FeedbackVector slot ([`JitEnv::ic_cell`]); or its offset from the data register ([`JitEnv::ic_offset`], the T1 form: no address in the text) |
//! | RootIndex | a register-relative form | a load from the isolate root table ([`JitEnv::root_slot`]) |
//! | DeoptExit | B/BL, rel32; Abs64 | a call of the shared entry ([`JitEnv::deopt_entry`]); the exit goes into [`JitCode::exits`] |
//! | HeapConst | Abs64 | the raw pointer ([`JitEnv::heap_const`]), embedded; it goes into [`JitCode::embedded`] |
//!
//! A call beyond the reach of its form is refused (`FieldError::Range`): the veneer is the open
//! JIT code-range part of H34-Q3 (milestone M5). The output is bytes: the W^X code space, the
//! dispatch-slot write and jitdump come with T1 (M5). These forms are the gated H34 part "JIT
//! finalize forms", frozen at M7 exit.

use crate::fin::{self, Exit, FinalizeError, Site, not_allowed, unresolved};
use crate::kind::RelocKind;
use crate::stream::{CodeDesc, FormClass};

/// What `finalize_jit` reads from the isolate and the code range.
pub trait JitEnv {
    /// The address where text byte 0 will be placed (inside the code range, H07).
    fn code_address(&self) -> u64;
    /// Optional hot/cold split `(cut, gap)`: text bytes at offset `>= cut` are placed at
    /// `code_address() + off + gap` instead of `code_address() + off`. Default `(u32::MAX, 0)`
    /// places the whole text contiguously.
    fn split(&self) -> (u32, i64) {
        (u32::MAX, 0)
    }
    /// The entry address of a stub.
    fn stub(&self, id: u32) -> Option<u64>;
    /// The entry address of a runtime function (H20).
    fn runtime(&self, id: u32) -> Option<u64>;
    /// The offset of the RuntimeTable entry of a runtime function from the isolate register.
    fn runtime_slot(&self, id: u32) -> Option<i64>;
    /// The value of a link cell, resolved now.
    fn link(&self, index: u32) -> Option<u64>;
    /// The address of the FeedbackVector slot of an IC cell.
    fn ic_cell(&self, index: u32) -> Option<u64>;
    /// The offset of the word of an IC cell from the data register (x27, r14), for an env whose
    /// code keeps the FeedbackVector there. The default has no such register: a
    /// register-relative IcCell field is then unresolved.
    fn ic_offset(&self, _index: u32) -> Option<i64> {
        None
    }
    /// The offset of a root slot (H13) from the isolate register.
    fn root_slot(&self, index: u32) -> Option<i64>;
    /// The address of the shared deopt entry (H29).
    fn deopt_entry(&self) -> u64;
    /// A raw heap pointer. The code holds it weakly, with a dependency.
    fn heap_const(&self, index: u32) -> Option<u64>;
}

/// The output of [`finalize_jit`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JitCode {
    /// The text with every field written, for [`JitEnv::code_address`].
    pub text: Vec<u8>,
    /// The deopt exits, in record order.
    pub exits: Vec<Exit>,
    /// The embedded HeapConst fields, in record order: (field offset, constant index). The
    /// installer must register each one as a weak source with a dependency before the code
    /// can run or a GC can see it (plan rule 8; H34 "held weakly"). Month 7 installs nothing.
    pub embedded: Vec<(u32, u32)>,
}

/// Finalizes `desc` as JIT code placed at `env.code_address()`.
///
/// Refuses the whole stream on the first problem, before or while it writes fields: an unknown
/// kind code, a form that the kind has not here, a field out of the text, an operand that `env`
/// cannot resolve, or a value that does not fit its field.
pub fn finalize_jit(desc: &CodeDesc, env: &dyn JitEnv) -> Result<JitCode, FinalizeError> {
    let sites = fin::sites(desc)?;
    let mut text = desc.text.clone();
    let mut exits = Vec::new();
    let mut embedded = Vec::new();
    let base = env.code_address();
    let (cut, gap) = env.split();
    let shift = |off: u32| -> i64 { if off >= cut { gap } else { 0 } };
    // The distance from the field's pc base (at its placed address) to the absolute address `to`.
    let call = |s: &Site, to: u64| -> i64 {
        let site_pc = base
            .wrapping_add((s.at + s.form.pc_base()) as u64)
            .wrapping_add(shift(s.at) as u64);
        to.wrapping_sub(site_pc) as i64
    };
    for s in &sites {
        if gap != 0 {
            // Reject any relocated instruction straddling `cut` (both its opcode bytes before
            // `s.at`, including in non-AOT builds where `s.insn == s.at`, and its field bytes).
            let insn_start = if s.form.arch() == Some(crate::Arch::X64) {
                s.insn.min(s.at.saturating_sub(1))
            } else {
                s.insn
            };
            if insn_start < cut && s.at as usize + s.form.size() > cut as usize {
                return Err(FinalizeError::FieldOutOfText { at: s.at });
            }
        }
        let class = s.form.class();
        // Every kind has an arm, with no wildcard: a new kind does not build until this
        // finalizer handles or rejects it (H34 Freeze table).
        let value = match s.kind {
            RelocKind::Local => {
                let raw = fin::local_value(desc, s)?;
                if gap == 0 {
                    raw
                } else {
                    let to = desc.labels[s.index as usize]
                        .expect("fin::local_value verified the label is bound");
                    shift(to)
                        .checked_sub(shift(s.at))
                        .and_then(|d| raw.checked_add(d))
                        .ok_or(FinalizeError::Field {
                            at: s.at,
                            kind: s.kind,
                            error: crate::FieldError::Range,
                        })?
                }
            }
            RelocKind::Stub => {
                if !s.form.is_call() {
                    return Err(not_allowed(s));
                }
                call(s, env.stub(s.index).ok_or_else(|| unresolved(s))?)
            }
            RelocKind::Runtime => match class {
                FormClass::PcRelative if s.form.is_call() => {
                    call(s, env.runtime(s.index).ok_or_else(|| unresolved(s))?)
                }
                FormClass::Absolute => env.runtime(s.index).ok_or_else(|| unresolved(s))? as i64,
                FormClass::RegisterRelative => {
                    env.runtime_slot(s.index).ok_or_else(|| unresolved(s))?
                }
                FormClass::PcRelative => return Err(not_allowed(s)),
            },
            RelocKind::LinkSlot => match class {
                FormClass::Absolute => env.link(s.index).ok_or_else(|| unresolved(s))? as i64,
                _ => return Err(not_allowed(s)),
            },
            RelocKind::IcCell => match class {
                FormClass::Absolute => env.ic_cell(s.index).ok_or_else(|| unresolved(s))? as i64,
                FormClass::RegisterRelative => {
                    env.ic_offset(s.index).ok_or_else(|| unresolved(s))?
                }
                FormClass::PcRelative => return Err(not_allowed(s)),
            },
            RelocKind::RootIndex => match class {
                FormClass::RegisterRelative => {
                    env.root_slot(s.index).ok_or_else(|| unresolved(s))?
                }
                _ => return Err(not_allowed(s)),
            },
            RelocKind::DeoptExit => {
                exits.push(Exit {
                    at: s.at,
                    id: s.index,
                });
                match class {
                    FormClass::PcRelative if s.form.is_call() => call(s, env.deopt_entry()),
                    FormClass::Absolute => env.deopt_entry() as i64,
                    _ => return Err(not_allowed(s)),
                }
            }
            RelocKind::HeapConst => match class {
                FormClass::Absolute => {
                    embedded.push((s.at, s.index));
                    env.heap_const(s.index).ok_or_else(|| unresolved(s))? as i64
                }
                _ => return Err(not_allowed(s)),
            },
        };
        fin::write(&mut text, s, value)?;
    }
    Ok(JitCode {
        text,
        exits,
        embedded,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Arch, Assembler, Form, Target};

    struct SplitEnv {
        base: u64,
        split: (u32, i64),
        stub_addr: u64,
    }

    impl JitEnv for SplitEnv {
        fn code_address(&self) -> u64 {
            self.base
        }
        fn split(&self) -> (u32, i64) {
            self.split
        }
        fn stub(&self, id: u32) -> Option<u64> {
            (id == 0).then_some(self.stub_addr)
        }
        fn runtime(&self, _: u32) -> Option<u64> {
            None
        }
        fn runtime_slot(&self, _: u32) -> Option<i64> {
            None
        }
        fn link(&self, _: u32) -> Option<u64> {
            None
        }
        fn ic_cell(&self, _: u32) -> Option<u64> {
            None
        }
        fn root_slot(&self, _: u32) -> Option<i64> {
            None
        }
        fn deopt_entry(&self) -> u64 {
            0
        }
        fn heap_const(&self, _: u32) -> Option<u64> {
            None
        }
    }

    #[test]
    fn split_finalize_adjusts_local_and_stub_relocs() {
        // A64: hot [0..8) has b cold (at 0) and bl stub(0) (at 4);
        // cold [8..16) has b hot (at 8) and bl stub(0) (at 12).
        let mut a = Assembler::new(Arch::A64);
        let hot = a.new_label();
        let cold = a.new_label();
        a.bind(hot).unwrap();
        a.a64(
            crate::enc::a64::b(0).unwrap(),
            Form::A64Branch26,
            Target::Local(cold),
        )
        .unwrap();
        a.a64(
            crate::enc::a64::bl(0).unwrap(),
            Form::A64Branch26,
            Target::Stub(0),
        )
        .unwrap();
        a.bind(cold).unwrap();
        a.a64(
            crate::enc::a64::b(0).unwrap(),
            Form::A64Branch26,
            Target::Local(hot),
        )
        .unwrap();
        a.a64(
            crate::enc::a64::bl(0).unwrap(),
            Form::A64Branch26,
            Target::Stub(0),
        )
        .unwrap();
        let desc = a.finish().unwrap();

        let base = 0x10_0000u64;
        let gap = 0x4_0000i64; // cold placed at 0x14_0008
        let stub_addr = 0x10_8000u64;
        let code = finalize_jit(
            &desc,
            &SplitEnv {
                base,
                split: (8, gap),
                stub_addr,
            },
        )
        .unwrap();
        assert_eq!(Form::A64Branch26.read(&code.text, 0), 8 + gap);
        assert_eq!(
            Form::A64Branch26.read(&code.text, 4),
            (stub_addr - (base + 4)) as i64
        );
        assert_eq!(Form::A64Branch26.read(&code.text, 8), -(8 + gap));
        assert_eq!(
            Form::A64Branch26.read(&code.text, 12),
            stub_addr as i64 - (base as i64 + 12 + gap)
        );

        // X64: hot [0..10) has jmp cold (0..5) + call stub(0) (5..10);
        // cold [10..20) has jmp hot (10..15) + call stub(0) (15..20).
        let mut x = Assembler::new(Arch::X64);
        let xhot = x.new_label();
        let xcold = x.new_label();
        x.bind(xhot).unwrap();
        let j = crate::enc::x64::jmp_rel32(0).unwrap();
        x.x64(
            j.as_bytes(),
            j.field().unwrap(),
            Form::X64Rel32,
            Target::Local(xcold),
        )
        .unwrap();
        let c = crate::enc::x64::call_rel32(0).unwrap();
        x.x64(
            c.as_bytes(),
            c.field().unwrap(),
            Form::X64Rel32,
            Target::Stub(0),
        )
        .unwrap();
        x.bind(xcold).unwrap();
        x.x64(
            j.as_bytes(),
            j.field().unwrap(),
            Form::X64Rel32,
            Target::Local(xhot),
        )
        .unwrap();
        x.x64(
            c.as_bytes(),
            c.field().unwrap(),
            Form::X64Rel32,
            Target::Stub(0),
        )
        .unwrap();
        let xdesc = x.finish().unwrap();
        let xcode = finalize_jit(
            &xdesc,
            &SplitEnv {
                base,
                split: (10, gap),
                stub_addr,
            },
        )
        .unwrap();
        // Hot jmp at 0 (pc_base=5) -> cold at 10+gap: disp = 5 + gap.
        assert_eq!(Form::X64Rel32.read(&xcode.text, 1), 5 + gap);
        // Hot call at 5 (pc_base=10) -> stub_addr.
        assert_eq!(
            Form::X64Rel32.read(&xcode.text, 6),
            stub_addr as i64 - (base as i64 + 10)
        );
        // Cold jmp at 10+gap (pc_base=15+gap) -> hot at 0: disp = -(15 + gap).
        assert_eq!(Form::X64Rel32.read(&xcode.text, 11), -(15 + gap));
        // Cold call at 15+gap (pc_base=20+gap) -> stub_addr.
        assert_eq!(
            Form::X64Rel32.read(&xcode.text, 16),
            stub_addr as i64 - (base as i64 + 20 + gap)
        );

        // A field straddling the split cut is rejected.
        let err = finalize_jit(
            &xdesc,
            &SplitEnv {
                base,
                split: (3, gap),
                stub_addr,
            },
        )
        .unwrap_err();
        assert!(matches!(err, FinalizeError::FieldOutOfText { at: 1 }));

        // Cutting between an x86-64 opcode and its displacement (`jmp rel32` at 0..5 with cut=1,
        // or `call rel32` at 5..10 with cut=6, even when `reloc.insn == reloc.at` as in non-AOT
        // JIT builds) is rejected.
        let err_jmp = finalize_jit(
            &xdesc,
            &SplitEnv {
                base,
                split: (1, gap),
                stub_addr,
            },
        )
        .unwrap_err();
        assert!(matches!(err_jmp, FinalizeError::FieldOutOfText { at: 1 }));

        let mut jit_mode_desc = xdesc.clone();
        for r in &mut jit_mode_desc.relocs {
            r.insn = r.at;
        }
        let err_call = finalize_jit(
            &jit_mode_desc,
            &SplitEnv {
                base,
                split: (6, gap),
                stub_addr,
            },
        )
        .unwrap_err();
        assert!(matches!(err_call, FinalizeError::FieldOutOfText { at: 6 }));
    }
}

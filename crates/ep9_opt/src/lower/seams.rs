//! The ways into and out of the code: twins of the seams of T1, with the spill area of T2 inside.
//!
//! ```text
//!  form N  (cx, fp) -> acc                       form T  (cx, pc, fp, acc), jumps
//!  enter   record ; cx, fp = arguments           enter   record ; cx, fp, acc
//!          stack test ;                                  stack test ; the direct entry pad ;
//!          data = FEEDBACK cell of the frame's FunctionInfo, if the code reads it ; spill area
//!  ret     acc = value ; drop spills ; record ; ret
//!                                                ret     acc ; pc, fp = the caller's ; drop spills ;
//!                                                        to_site or leave_t
//!  leave   acc = rt.run_t0(cx, fp, off, acc)     leave   pc, fp = Cx.out_pc, Cx.out_fp ;
//!          ; as ret                                      drop spills ; leave_t
//!  throw   acc = rt.unwind_frame(cx, fp, off) ;  throw   acc = rt.unwind(cx, fp, off) ;
//!          as leave                                      as leave
//!                                                call    drop spills ; as a site of T1 ; the marker ; spill area
//!                                                in a loop: trap ; the marker, as a way back of T1 ;
//!                                                data ; spill area ; the loop (T0 comes in there)
//!  at bc   Cx.out_fp = fp ; Cx.out_pc = code + bc ; as leave (both forms)
//!  full    acc = rt.stack_overflow(cx, fp, 0) ;  full    the same ; throw
//!          as ret
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | N1 | The bytes of each seam are those of T1 (`crates/ep9_baseline/src/ops/{a64,x64}.rs` and `src/templates/{mod,tail}.rs`) but for the spill area, and the entry of form N does not write the accumulator: no code of T2 reads it. `tests/seams.rs` has the bytes. A change of a T1 seam is a change here |
//! | N2 | The spill area comes after the record and after the direct entry pad, and goes before each way out. The CFA is on the frame pointer in between, also for Win64 ([`UnwindRow::Frame`]). So the rows hold below the dumps of an exit, and the area has one row, the Win64 one |
//! | N3 | The accumulator of a leave is in `Cx.out_acc` when the table call gave 0. After the exit call it is the result of the call, and `Cx.out_acc` is not written |
//! | N4 | A native word of the frame has the offset `FrameFacts::native_word_offset`, one of the 2 feeds of H25 into native code. `Seams::native` is its one reader; with 0 in the field it refuses with [`Part::NativeFeed`]. The bytes of a typed array and the FunctionInfo of a function are native words of a cell with the same offset ([`Seams::native_at`]). It is asked for by these two, by the data register (a [`CheckShape`](crate::ir::Op::CheckShape) or a [`CheckGetter`](crate::ir::Op::CheckGetter)), by a `UnitConst`, by a `StepBranch`, by [`Way::At`], and in form T by [`Way::Return`]. No other number stands in for it: not the offset of a double Value, which happens to be the same one |
//! | N5 | A `Return` in form T goes back to a site of form T code itself, as the return exit of T1 does. All others go through the T0 handler table: the handler of the construct stub is in it |
//! | N6 | One tail for all returns, and one for all leaves of form T: the first one that needs it writes it |

use ep9_masm::Label;

use crate::ir::Inline;
use crate::mach::{Gp, Mach, MachError, Machine, Place, RESUME, RtArg, Site, Src64, This};
use crate::product::UnwindRow;
use crate::request::{CompileRequest, Control, Part, Refusal};

/// A place where the code goes on in T0. The accumulator is in the accumulator register for the first
/// three.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// `Return`: the accumulator goes to the caller.
    Return,
    /// T0 goes on at this bytecode offset (`LeaveT0`).
    At(u32),
    /// The exit call made the frame again: `Cx` has its place (rule N3).
    Rebuilt,
    /// A step at this offset gave 0: the state is in the isolate, with the accumulator.
    Published(u32),
    /// A call or a poll at this offset threw.
    Throw(u32),
}

/// The seams of one function.
#[derive(Debug)]
pub struct Seams<'a> {
    req: &'a CompileRequest<'a>,
    machine: &'static Machine,
    /// The words of the spill area.
    spills: u32,
    /// The unwind rows, in text order.
    pub rows: Vec<UnwindRow>,
    /// The text offset of the marker where a frame that is in the loop comes in ([`CompileRequest::osr`]).
    pub way_in: Option<u32>,
    ret: Option<Label>,
    leave: Option<Label>,
    overflow: Option<Label>,
    /// The ways to the callee, of the calls and of the constructs ([`Mach::site_way`]).
    sites: [Option<Label>; 2],
    /// The shared end of the direct calls ([`Mach::direct_way`]).
    direct: Option<Label>,
}

fn at(o: u32) -> Result<i32, Refusal> {
    i32::try_from(o).map_err(|_| Refusal::Emit)
}

impl<'a> Seams<'a> {
    /// The seams of a function with `spills` native slots.
    pub fn new(req: &'a CompileRequest<'a>, machine: &'static Machine, spills: u32) -> Seams<'a> {
        Seams {
            req,
            machine,
            spills,
            rows: Vec::new(),
            way_in: None,
            ret: None,
            leave: None,
            overflow: None,
            sites: [None; 2],
            direct: None,
        }
    }

    fn threaded(&self) -> bool {
        self.req.control == Control::Threaded
    }

    /// Rule N4: what the bits of a native word are moved by. The one reader of the field.
    fn native(&self) -> Result<u64, Refusal> {
        match self.req.layout.frame.native_word_offset {
            0 => Err(Refusal::Missing(Part::NativeFeed)),
            offset => Ok(offset),
        }
    }

    /// `dst` = the native word at `at` of the frame, as an address.
    fn native_word<M: Mach>(&self, m: &mut M, dst: Gp, at: i32) -> Result<(), Refusal> {
        self.native_at(m, dst, Place::Frame(at))
    }

    /// `dst` = the native word at `p`, as an address: a word of the frame, the bytes of a typed array, or the
    /// FunctionInfo of a function.
    pub fn native_at<M: Mach>(&self, m: &mut M, dst: Gp, p: Place) -> Result<(), Refusal> {
        let offset = self.native()?;
        m.load64(dst, p)?;
        Ok(m.untag_native(dst, offset)?)
    }

    /// `dst` = the word at `offset` of the FunctionInfo of the frame: its code or its constants.
    pub fn function_word<M: Mach>(&self, m: &mut M, dst: Gp, offset: u32) -> Result<(), Refusal> {
        self.native_word(m, dst, self.req.layout.frame.function_info)?;
        Ok(m.load64(dst, Place::At(dst, at(offset)?))?)
    }

    /// `dst` = the word at `offset` of the FunctionInfo of the function `callee`.
    pub fn word_of<M: Mach>(
        &self,
        m: &mut M,
        dst: Gp,
        callee: Gp,
        offset: u32,
    ) -> Result<(), Refusal> {
        let native = self.native()?;
        let info = at(self.req.layout.object.function_info)?;
        m.load64(dst, Place::At(callee, info))?;
        m.untag_native(dst, native)?;
        Ok(m.load64(dst, Place::At(dst, at(offset)?))?)
    }

    /// The header of the inline frame `f` as a call writes it, but for the function, which is there. `below`:
    /// the local that `r0` of its caller is. `t` and `u` are free. The bits of a native word are moved to and
    /// back by the same step.
    pub fn header<M: Mach>(
        &self,
        m: &mut M,
        f: &Inline,
        below: u32,
        [t, u]: [Gp; 2],
    ) -> Result<(), Refusal> {
        let l = self.req.layout;
        let native = self.native()?;
        let place = |base: u32, word: i32| Ok::<_, Refusal>(Place::Frame(at(8 * base)? + word));
        m.load64(t, place(f.base, l.frame.callee)?)?;
        m.load64(u, Place::At(t, at(l.object.function_info)?))?;
        m.store64(u, place(f.base, l.frame.function_info)?)?;
        m.load64(u, Place::At(t, at(l.object.function_context)?))?;
        m.store64(u, place(f.base, l.frame.context)?)?;
        // The caller goes on behind its call.
        m.load64(t, place(below, l.frame.function_info)?)?;
        m.untag_native(t, native)?;
        m.load64(t, Place::At(t, at(l.function.code)?))?;
        m.add_imm(t, f.next)?;
        m.untag_native(t, native)?;
        m.store64(t, place(f.base, l.frame.return_pc)?)?;
        m.mov(t, self.machine.vm_fp)?;
        m.add_signed(t, at(8 * below)?)?;
        m.untag_native(t, native)?;
        m.store64(t, place(f.base, l.frame.caller_fp)?)?;
        let int = |v: u32| l.values.int32(v as i32);
        m.store_imm(int(f.argc), place(f.base, l.frame.argc)?)?;
        m.store_imm(l.values.undefined, place(f.base, l.frame.new_target)?)?;
        m.store_imm(int(0), place(f.base, l.frame.bytecode_offset)?)?;
        Ok(m.store_imm(int(f.call), place(below, l.frame.bytecode_offset)?)?)
    }

    /// The data register has the feedback of the function of the frame again. `t` is free.
    pub fn data<M: Mach>(&self, m: &mut M, t: Gp) -> Result<(), Refusal> {
        let l = self.req.layout;
        self.native_word(m, t, l.frame.function_info)?;
        Ok(m.load_data(Place::At(t, at(l.function.vector)?))?)
    }

    /// `dst` = the address of the FunctionInfo that is `by` bytes from the one of the frame.
    pub fn other_info<M: Mach>(&self, m: &mut M, dst: Gp, by: i32) -> Result<(), Refusal> {
        self.native_word(m, dst, self.req.layout.frame.function_info)?;
        Ok(m.add_signed(dst, by)?)
    }

    /// The entry: text offset 0 up to the first block. `data`: the code reads the data register.
    pub fn enter<M: Mach>(&mut self, m: &mut M, data: bool) -> Result<(), Refusal> {
        let l = self.req.layout;
        let rows = if self.threaded() {
            m.pad_jc()?;
            m.enter_record_t(false)?
        } else {
            m.pad()?;
            m.enter_record()?
        };
        self.rows.extend(rows);
        let overflow = m.new_label();
        self.overflow = Some(overflow);
        m.native_stack_check(l.cx.native_limit, overflow)?;
        let info = self.machine.info;
        if self.threaded() {
            // Another text jumps to the pad with the record in place and with these two registers. It knows
            // only the distance.
            self.native_word(m, info, l.frame.function_info)?;
            m.imm64(self.machine.acc, l.values.undefined)?;
            if m.offset() != m.direct_entry_off(l.cx.native_limit) {
                return Err(MachError::Range.into());
            }
            m.pad_jc()?;
            if self.req.osr.is_some() {
                // The entry is there for its shape and its rows: no slot and no text names it.
                m.brk()?;
                self.way_in = Some(m.offset());
                m.marker(data.then_some(l.function.vector))?;
                let rows = m.spill_alloc(self.spills)?;
                self.rows.extend(rows);
                return Ok(());
            }
            // A call from native code leaves the registers of the frame to the callee.
            m.fill(self.req.register_count)?;
        } else if self.req.osr.is_some() {
            return Err(Refusal::Mode);
        } else if data {
            self.native_word(m, info, l.frame.function_info)?;
        }
        if data {
            m.load_data(Place::At(info, at(l.function.vector)?))?;
        }
        let rows = m.spill_alloc(self.spills)?;
        self.rows.extend(rows);
        Ok(())
    }

    /// The cold block of the stack test. The spill area is not there yet: the block makes it, so that
    /// each way out drops it.
    pub fn full<M: Mach>(&mut self, m: &mut M) -> Result<(), Refusal> {
        let Some(label) = self.overflow.take() else {
            return Ok(());
        };
        m.bind(label)?;
        m.spill_alloc(self.spills)?;
        m.call_rt(self.req.layout.rt.stack_overflow, 0, RtArg::None)?;
        if self.threaded() {
            self.out(m, Way::Throw(0))
        } else {
            self.finish(m)
        }
    }

    /// Form T: the call `s` of [`Graph::sites`](crate::ir::Graph::sites). The spill area goes for its time, so
    /// the callee has the native stack that it has from T1 text.
    pub fn site<M: Mach>(&mut self, m: &mut M, s: &Site<'_>) -> Result<(), Refusal> {
        m.spill_free(self.spills)?;
        let way = &mut self.sites[usize::from(matches!(s.this, This::New(..)))];
        let way = *way.get_or_insert_with(|| m.new_label());
        m.site_call(s, way)?;
        // The rows have the area already (rule N2).
        m.spill_alloc(self.spills)?;
        Ok(())
    }

    /// The end of a direct call, whose frame is in place (rule L11 of `build/call.rs`). The spill area goes for its
    /// time, as in [`Seams::site`].
    pub fn direct<M: Mach>(
        &mut self,
        m: &mut M,
        off: u32,
        vector: Option<u32>,
    ) -> Result<(), Refusal> {
        m.spill_free(self.spills)?;
        let way = *self.direct.get_or_insert_with(|| m.new_label());
        m.direct_call(off, vector, way)?;
        m.spill_alloc(self.spills)?;
        Ok(())
    }

    /// `r`, the native word of a FunctionInfo, as its address.
    pub fn address<M: Mach>(&self, m: &mut M, r: Gp) -> Result<(), Refusal> {
        Ok(m.untag_native(r, self.native()?)?)
    }

    /// The ways of [`Seams::site`] and of [`Seams::direct`].
    pub fn site_ways<M: Mach>(&mut self, m: &mut M) -> Result<(), Refusal> {
        let l = self.req.layout;
        let [call, new] = std::mem::take(&mut self.sites);
        if let Some(way) = self.direct.take() {
            m.bind(way)?;
            let words = [l.frame.caller_fp, l.frame.return_pc];
            m.direct_way(self.native()?, words, l.function.direct_entry)?;
        }
        if let Some(way) = call {
            m.bind(way)?;
            m.site_way(l.rt.call_site)?;
        }
        if let Some(way) = new {
            m.bind(way)?;
            match l.construct_text {
                [] => m.site_way(l.rt.construct_site)?,
                text => m.asm().put(text),
            }
        }
        Ok(())
    }

    /// A way out. Nothing falls through it.
    pub fn out<M: Mach>(&mut self, m: &mut M, way: Way) -> Result<(), Refusal> {
        let l = self.req.layout;
        let acc = self.machine.acc;
        let [pc, fp] = self.machine.seam;
        match way {
            Way::Return if self.threaded() => {
                if let Some(tail) = self.ret {
                    return Ok(m.jmp(tail)?);
                }
                self.ret = Some(self.here(m)?);
                self.native_word(m, pc, l.frame.return_pc)?;
                self.native_word(m, fp, l.frame.caller_fp)?;
                m.spill_free(self.spills)?;
                // The caller is form T code: back to its site, with the record as it is.
                let other = m.new_label();
                m.br_byte(Place::At(pc, 0), RESUME, false, other)?;
                m.mov(self.machine.vm_fp, fp)?;
                self.native_word(m, self.machine.back, l.frame.function_info)?;
                m.to_site(pc, l.function.vector)?;
                m.bind(other)?;
                self.table(m)
            }
            Way::Return => self.finish(m),
            Way::At(off) => {
                // The leave seam reads the state from the isolate, in both forms.
                m.mov(pc, self.machine.vm_fp)?;
                m.store64(pc, Place::Cx(l.cx.out_fp))?;
                self.function_word(m, pc, l.function.code)?;
                m.add_imm(pc, off)?;
                m.store64(pc, Place::Cx(l.cx.out_pc))?;
                self.leave(m, off)
            }
            Way::Rebuilt => self.leave(m, 0),
            Way::Published(off) => {
                m.load64(acc, Place::Cx(l.cx.out_acc))?;
                if self.threaded() {
                    // 0 is no Value: the entry failed inside, and the walk goes on from this frame.
                    let state = m.new_label();
                    m.br_eq64(acc, Src64::Imm(0), false, state)?;
                    m.call_rt(l.rt.unwind, off, RtArg::None)?;
                    m.bind(state)?;
                }
                self.leave(m, off)
            }
            Way::Throw(off) => {
                let entry = if self.threaded() {
                    l.rt.unwind
                } else {
                    // The caller of form N is no VM frame, so the walk stops at this one.
                    l.rt.unwind_frame
                };
                m.call_rt(entry, off, RtArg::None)?;
                self.leave(m, off)
            }
        }
    }

    /// The leave seam: T0 goes on at the state in the isolate, with the accumulator register.
    fn leave<M: Mach>(&mut self, m: &mut M, off: u32) -> Result<(), Refusal> {
        let l = self.req.layout;
        if !self.threaded() {
            m.call_rt(l.rt.run_t0, off, RtArg::Reg(self.machine.acc))?;
            return self.finish(m);
        }
        if let Some(tail) = self.leave {
            return Ok(m.jmp(tail)?);
        }
        self.leave = Some(self.here(m)?);
        let [pc, fp] = self.machine.seam;
        m.load64(pc, Place::Cx(l.cx.out_pc))?;
        m.load64(fp, Place::Cx(l.cx.out_fp))?;
        self.enter_t0(m)
    }

    /// Form N: the accumulator goes to the caller.
    fn finish<M: Mach>(&mut self, m: &mut M) -> Result<(), Refusal> {
        if let Some(tail) = self.ret {
            return Ok(m.jmp(tail)?);
        }
        self.ret = Some(self.here(m)?);
        m.spill_free(self.spills)?;
        let rows = m.leave_record()?;
        self.rows.extend(rows);
        Ok(())
    }

    /// Form T: the jump into the T0 handler of the bytecode at `seam[0]`, in the frame `seam[1]`.
    fn enter_t0<M: Mach>(&mut self, m: &mut M) -> Result<(), Refusal> {
        m.spill_free(self.spills)?;
        self.table(m)
    }

    /// The same after the spill area.
    fn table<M: Mach>(&mut self, m: &mut M) -> Result<(), Refusal> {
        let [pc, fp] = self.machine.seam;
        let rows = m.leave_t(pc, fp, self.req.layout.cx.table)?;
        self.rows.extend(rows);
        Ok(())
    }

    fn here<M: Mach>(&self, m: &mut M) -> Result<Label, Refusal> {
        let l = m.new_label();
        m.bind(l)?;
        Ok(l)
    }
}

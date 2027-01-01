//! The templates of T1 (the T1 S4 design, sections 4 and 5), written 1 time over the op set.
//!
//! ```text
//!  text    enter seam   pad, the native record, the stack check, the data register, acc = undefined
//!          body         per instruction: its label, its site, [leave_at], [count], its template
//!          return seam  the shared epilogue (leave_record)
//!          routines     per function: the parts of the inline paths that its sites share, then the
//!                       generator steps (`templates/generator.rs`)
//!          cold blocks  per site: an inline miss, a step result 0, a poll, a throw, the overflow
//!          tail         per function: the end of each step result 0
//!          loop entries per loop: where a frame of T0 comes in (`templates/loop_entry.rs`)
//! ```
//!
//! The routines are between the 2 long parts, because both call them: so a call crosses 1 of the
//! parts and not both (aarch64: `adr` and `b.cond` reach 1 MiB).
//!
//! | Block | Code |
//! |---|---|
//! | step result 0 (`Zero`) | for a jump with 1 target: if `out_fp == fp` and `out_pc == code + target`, take the accumulator and jump; else the shared tail of the function (`templates/tail.rs`): the leave seam with the accumulator of `Cx.out_acc` |
//! | another case (`Near`, `NearCases`) | the call of a shared routine (`templates/shared.rs`); a hit goes on in the body, a miss falls into the next block |
//! | inline miss (`Miss`) | the family entry or `step1` with the accumulator; not 0: resume at the next instruction; 0: as `Zero` |
//! | an operand or a result that is no int32 (`Wide`), 2 equal cells (`Same`) | the work, then the next instruction (`templates/number.rs`) |
//! | the jump after a compare (`Jump`) | its plain template (`templates/block.rs`) |
//! | a frame that goes on in T0 (`Leave`) | the shared leave (`templates/tail.rs`) |
//! | poll (`Poll`) | `poll_loop(slot)`; not 0: jump to the loop head; 0: the throw seam |
//! | throw seam (`Throw`) | `acc = unwind_frame(off)` (the walk stops at this frame), then the leave seam |
//! | the leave seam | `acc = run_t0(off, acc)`, then the return seam |
//! | overflow | `stack_overflow(0)`, then the return seam (result 0) |
//!
//! No Value lives in a caller-saved register across a table call (H38 R2): every register
//! of the function is in its frame slot at each boundary (D1), the accumulator is the value
//! operand or the result of each call, and the 3 fixed registers are callee-saved.
//!
//! Form T (`Control::Threaded`, the CALL car) changes the seams only; the body and the step
//! result rule stay:
//!
//! | Block | Form N | Form T |
//! |---|---|---|
//! | enter seam | `bti c`, `enter_record` with `(cx, fp)` | `bti jc` / `endbr64`, `enter_record_t` with `(cx, pc, fp, acc)`, T2 = the FunctionInfo; then DE, where a direct call comes in: the pad, the data register through T2 |
//! | the shared exit (`epilogue`) | `leave_record`: return the accumulator | `leave_t`: jump to `cx.table[*pc]` with (cx, pc = T0, fp = T1, acc); with `VmLayout::cx_far_exit` through the shared jump there |
//! | return seam | jump to the exit | T0 = the frame's return pc, T1 = its caller fp, jump to the exit |
//! | the leave seam | `acc = run_t0(off, acc)`, then the exit | T0 = `Cx.out_pc`, T1 = `Cx.out_fp`, jump to the exit |
//! | throw seam | `unwind_frame(off)`, then the leave | `unwind(off)` (the full walk: the caller is a VM frame), then the leave |
//! | overflow | `stack_overflow(0)`, then the exit (result 0) | `stack_overflow(0)`, then the throw seam |
//! | call | `call_any` (nested) | the arguments above the frame, then `call_site(off, limit)`: it makes the call and gives the address where the text goes on; the jump to it, then R, P and DP in line (`Emitter::call_site`). No cold block |
//! | construct | `construct` (nested) | `construct_frame` (`templates/construct.rs`): not 0 is the code of the callee, whose frame it pushed: the start of the callee, 1 block per function; 0 is a cold `Slow` block that calls `call_push` |
//! | R, P, DP (`Emitter::resume_point`) | - | R: `marker`; P: the pad, the jump to `resume_site`, which pushes the native record; DP: the pad, the data register through T2 |
//! | `Resume` (form T) | - | R, P and DP of a call with no direct way, then the jump to the next instruction |
//! | step result 0 (the tail) | the leave with `Cx.out_acc` | the same; but `Cx.out_acc` 0 (a throw with no handler in this frame: the step entry stopped its walk at this frame) goes to the throw seam first |

mod block;
mod construct;
mod elements;
mod for_in;
mod generator;
mod ic;
mod inline;
mod loop_entry;
mod make;
mod number;
mod seam;
pub(crate) mod shared;
mod step;
mod store;
mod switch;
mod tail;
mod typed;
mod value;

use ep9_bytecode::{Instruction, Opcode, OperandKind};
use ep9_masm::Label;
use ep9_unit::sites::SiteTableBuilder;

use crate::classes::{Class, Family, Miss, class_of};
use crate::ops::known::Known;
use crate::ops::{
    Arg, Base, Cc, OpError, OpResult, Ops, R, STUB_CONSTRUCT, STUB_ENTER, STUB_RESUME, UnwindRow,
};
use crate::request::{Arch, CompileRequest, Control, DataReg, Refusal};
use crate::translate::{CallSite, LoopEntry, Share, TextClass};
use block::{Block, Facts};
use generator::Generators;
use number::{NumberOp, Wide};
use shared::Near;

/// A cold block, emitted after the return seam and the shared routines.
#[derive(Clone, Copy, Debug)]
enum Cold {
    /// A step result 0 of the instruction at `off`; `jump` is its 1 static target.
    Zero {
        label: Label,
        off: u32,
        jump: Option<u32>,
    },
    /// An inline miss: `entry` with the accumulator, then resume at `next`.
    Miss {
        label: Label,
        off: u32,
        entry: u32,
        next: u32,
    },
    /// The same for a named access that can end in the call of a getter or a setter, form T
    /// (`Emitter::access_block`). `call`: with the case of the receiver T2 in T1, or 0, as the shared
    /// routine leaves them. `miss`: a plain miss.
    Access {
        miss: Option<Label>,
        call: Label,
        off: u32,
        after: After,
    },
    /// The call of the shared routine `to` (`templates/shared.rs`), with the frame slot `slot` in
    /// T1 and an IC word in its register: a hit goes on at `done`, a miss at `miss`, or with none it
    /// falls into the `Miss` block that comes next.
    Near {
        label: Label,
        off: u32,
        slot: Option<i64>,
        word: Option<(R, u32)>,
        to: Near,
        done: Label,
        miss: Option<Label>,
        /// A second entry, which loads this frame slot into T0 first.
        again: Option<(Label, i64)>,
    },
    /// The 2 other cases of a named access: `poly` (the ShapeId of the object in T2 is not the one
    /// of the site) and `other` (its handler in T1 is not the one of the inline path). `value` is
    /// the IC word of the handler, `name` the constant of the name, `to` the 2 entries of the shared
    /// routine; then as `Near`.
    NearCases {
        poly: Label,
        other: Label,
        off: u32,
        value: u32,
        name: u32,
        to: [Near; 2],
        done: Label,
        miss: Label,
    },
    /// A named load whose handler (in T1, the object in T0) is no field in the object: a field out
    /// of line, the length of an Array, and with `method` a prototype load, which goes on at `field`
    /// with T0 = the holder and T1 = its field. The rest goes to `other`.
    Field {
        label: Label,
        off: u32,
        method: bool,
        field: Label,
        done: Label,
        other: Label,
        miss: Label,
    },
    /// A named store of a value that is no int32: T2 = the field kinds that hold it, the barrier
    /// test for a cell, then `kind`.
    StoreValue {
        label: Label,
        off: u32,
        kind: Label,
        miss: Label,
    },
    /// A global store of a value that is no int32: the barrier test for a cell, then `store`.
    GlobalValue {
        label: Label,
        off: u32,
        store: Label,
        miss: Label,
    },
    /// 2 operands (T0 and the accumulator) that are not 2 int32: the double path of the number
    /// operator `op`, or `miss`. `cell` is the IC word of its hints.
    Number {
        label: Label,
        off: u32,
        cell: u32,
        op: NumberOp,
        miss: Label,
    },
    /// A keyed load or store of an Array (its elements cell in T0, the key below the bounds in
    /// `store`, or in the accumulator for a load) whose elements cell holds no Values: the
    /// raw f64 elements, or `miss`.
    Doubles {
        label: Label,
        off: u32,
        store: Option<R>,
        next: Label,
        miss: Label,
    },
    /// A keyed store of a non-int32 Value into an Array's `ELEMENTS` cell (in T0; the int32 key
    /// in T1; the old element already checked != hole): verifies the cached Shape in IC `word`
    /// has a Values elements kind (`PACKED_ELEMENTS` or `HOLEY_ELEMENTS`) and runs the write
    /// barrier on T0 when the accumulator is a cell, then jumps to `store`.
    ElementsValue {
        label: Label,
        off: u32,
        word: u32,
        store: Label,
        miss: Label,
    },
    /// The poll of a `JumpLoop` that used up the budget.
    Poll {
        label: Label,
        off: u32,
        slot: u32,
        target: u32,
    },
    /// The throw seam after a call or a poll gave 0.
    Throw { label: Label, off: u32 },
    /// The native stack check of the enter seam failed.
    Overflow { label: Label },
    /// Form T: `access_push` gave 0 at the initializer call at `off` (`Emitter::initializer_call`): the
    /// jump to PUSH (`templates/tail.rs`).
    Pushed {
        label: Label,
        off: u32,
        after: After,
    },
    /// Form T: the way back (`Emitter::resume_point`) of the call at `off` (`Emitter::call_t`) with the
    /// pad P (`pad`), and the jump to `next`.
    Resume { off: u32, pad: Label, next: u32 },
    /// Form T: `construct_frame` gave 0 at the construct at `off` (`Emitter::construct_direct`):
    /// `call_push`, whose way back is the one of the site (its pad P is `pad`). A result goes on at
    /// `next`.
    Slow {
        label: Label,
        off: u32,
        pad: Label,
        next: u32,
    },
    /// The frame goes on in T0 at `off`, through the shared leave (`templates/tail.rs`): a test that
    /// fails for no function of the front end (the receiver and the contexts, `templates/block.rs`), and
    /// the throw for a hole. `trap`: the process stops there (`TestControls::context_trap`).
    Leave { label: Label, off: u32, trap: bool },
    /// The plain template of the jump at `off`, which the compare before it does in its text
    /// (`templates/block.rs`).
    Jump { label: Label, off: u32 },
    /// An equality test of 2 values that are not 2 int32, before the shared routine at `other`: 2
    /// objects, 2 atoms and 2 symbols (`templates/number.rs`).
    Same {
        label: Label,
        off: u32,
        cell: u32,
        other: Label,
        miss: Label,
    },
    /// A number operator whose operands or result are no int32 (`templates/number.rs`). `cell` is the
    /// IC word of its hints.
    Wide {
        label: Label,
        off: u32,
        cell: u32,
        op: Wide,
        next: Label,
        miss: Label,
    },
    /// The left operand of a compare with a constant is no int32 (`Emitter::constant_operand`): the
    /// accumulator gets the constant, and the block falls into the next one.
    Constant { label: Label, off: u32, value: u64 },
    /// The ToBoolean of an accumulator that is no boolean, no undefined, no null and no object
    /// (`templates/value.rs`): `no_cell` for a number, `no_object` for a string, a symbol or a BigInt.
    Truth {
        no_cell: Label,
        no_object: Label,
        off: u32,
        yes: Label,
        no: Label,
    },
}

/// What an instruction still does with the value of the accessor that it calls, and where it goes on
/// (form T).
#[derive(Clone, Copy, Debug)]
enum After {
    /// A getter: the accumulator is the value; the label writes a Star register.
    Load(Label),
    /// A setter: the accumulator is the stored value again, not the result.
    Store(Label),
    /// The class field initializer: the accumulator is undefined.
    Runtime(Label),
}

/// The emitter of one function.
pub(crate) struct Emitter<'r, 'a> {
    pub(crate) ops: Box<dyn Ops>,
    req: &'r CompileRequest<'a>,
    /// The label of each instruction start, by bytecode offset.
    labels: Vec<Option<Label>>,
    epilogue: Label,
    /// Form T: the return exit (`Emitter::return_exit`), before the epilogue.
    ret_exit: Label,
    /// Form T: the start of a callee that `construct_frame` pushed (`Emitter::enter_callee`), when a site
    /// jumps there.
    enter: Option<Label>,
    /// Form T: the state after a result 0 of `call_push` (`Emitter::leave_or_enter`), when a site jumps
    /// there.
    pushed: Option<Label>,
    cold: Vec<Cold>,
    /// The text class of the instruction of each cold block.
    cold_text: Vec<TextClass>,
    sites: SiteTableBuilder,
    pub(crate) calls: Vec<CallSite>,
    pub(crate) unwind: Vec<UnwindRow>,
    pub(crate) share: Share,
    /// The shared tail of a step result 0, when a site uses it, and the jumps to it
    /// (`Translation::tail_jumps`).
    tail: Option<Label>,
    /// The same for a result 0 of `access_push`, and for a named access that is no field
    /// (`Emitter::accessor_tail`).
    push_tail: Option<Label>,
    access_tail: Option<Label>,
    /// The same for a frame that goes on in T0 (`Emitter::leave_tail`).
    leave_tail: Option<Label>,
    pub(crate) tail_jumps: Vec<(u32, u32)>,
    /// The sites that [`Emitter::take_site`] gave an inline path, of each kind (the limit
    /// `IcFacts::sites_max`).
    ic_sites: u32,
    /// The sites of each kind that got a cold path of their own (`SharedFacts::own_sites`).
    own_sites: [u32; 4],
    /// The opcode before the instruction in the text.
    last: Option<Opcode>,
    /// The shared routines that a site calls, with their labels (`templates/shared.rs`).
    near: Vec<(Near, Label)>,
    /// True when [`Emitter::near`] emits external `RelocKind::Stub` calls to a shared routines
    /// slab instead of duplicating `Near` routines inside this function.
    shared_stubs: bool,
    /// The routines of the generator steps (`templates/generator.rs`).
    generators: Generators,
    /// What the bytecode says about each instruction (`templates/block.rs`), and about this one.
    block: Block,
    facts: Facts,
    /// The knowledge of the op set.
    known: Known,
    /// The equality tests with a block of their own (`SharedFacts::own_sites`).
    same_sites: u32,
    /// The jump that the compare before it took out of the body.
    moved: Option<u32>,
    /// The offset of a compare whose right operand is this constant, and not in the accumulator
    /// (`Emitter::constant_operand`).
    constant: Option<(u32, i32)>,
    /// The loop entries ([`crate::Translation::loops`]).
    pub(crate) loops: Vec<LoopEntry>,
}

/// The emit error of an op, as a refusal.
impl From<OpError> for Refusal {
    fn from(_: OpError) -> Refusal {
        Refusal::Emit
    }
}

impl<'r, 'a> Emitter<'r, 'a> {
    pub(crate) fn new(req: &'r CompileRequest<'a>) -> Emitter<'r, 'a> {
        Self::with_shared(req, false)
    }

    pub(crate) fn new_shared(req: &'r CompileRequest<'a>) -> Emitter<'r, 'a> {
        Self::with_shared(req, true)
    }

    fn with_shared(req: &'r CompileRequest<'a>, shared_stubs: bool) -> Emitter<'r, 'a> {
        let mut ops = crate::ops::new(req.arch);
        let epilogue = ops.asm().new_label();
        let ret_exit = ops.asm().new_label();
        let known = Known::default();
        let ops = known.over(ops);
        Emitter {
            ops,
            req,
            labels: vec![None; req.bytecode.len() + 1],
            epilogue,
            ret_exit,
            enter: None,
            pushed: None,
            cold: Vec::new(),
            cold_text: Vec::new(),
            sites: SiteTableBuilder::new(),
            calls: Vec::new(),
            unwind: Vec::new(),
            share: Share::default(),
            tail: None,
            push_tail: None,
            leave_tail: None,
            access_tail: None,
            tail_jumps: Vec::new(),
            ic_sites: 0,
            own_sites: [0; 4],
            last: None,
            near: Vec::new(),
            shared_stubs,
            generators: Generators::default(),
            block: Block::new(req),
            facts: Facts::default(),
            known,
            same_sites: 0,
            moved: None,
            constant: None,
            loops: Vec::new(),
        }
    }

    /// The label of the instruction at `off` (made at the first use).
    fn label(&mut self, off: u32) -> Result<Label, Refusal> {
        let slot = self
            .labels
            .get_mut(off as usize)
            .ok_or(Refusal::Bytecode(off))?;
        Ok(match *slot {
            Some(l) => l,
            None => {
                let l = self.ops.asm().new_label();
                *slot = Some(l);
                l
            }
        })
    }

    fn new_label(&mut self) -> Label {
        self.ops.asm().new_label()
    }

    /// A site of the table here for bytecode offset `off`.
    fn site(&mut self, off: u32) -> Result<(), Refusal> {
        let pc = self.ops.asm().offset();
        self.sites.push(pc, off).map_err(|_| Refusal::Emit)
    }

    /// A table call, recorded for the site walk (R9).
    fn call(&mut self, entry: u32, off: u32, arg: Arg) -> OpResult {
        let ret = match self
            .step_label(entry, off)
            .filter(|_| arg == Arg::R(R::Acc))
        {
            Some(step) => {
                self.ops.set_off(off)?;
                self.ops.near_call(step)?;
                self.ops.asm().offset()
            }
            None => self.ops.call_rt(entry, off, arg)?,
        };
        self.calls.push(CallSite { ret, off, entry });
        Ok(())
    }

    /// The stub of the step of the instruction at `off` in the shared slab, for a call of a step entry
    /// (14, 18 and 19): the same step with an indirect branch of its opcode alone, and a shorter site.
    /// `None` for another entry, for a text with no shared slab, and with [`VmLayout::cx_far_exit`]: there
    /// each indirect branch out of the code range has its price, so all of them share one.
    ///
    /// [`VmLayout::cx_far_exit`]: crate::VmLayout::cx_far_exit
    fn step_label(&self, entry: u32, off: u32) -> Option<Label> {
        let l = &self.req.layout;
        let steps = [l.rt.step1, l.rt.family_number, l.rt.family_access];
        if !self.shared_stubs || l.cx_far_exit != 0 || !steps.contains(&entry) {
            return None;
        }
        let byte = self.req.bytecode.get(off as usize)?;
        Some(shared::step_label(*byte))
    }

    /// The frame slot of register operand `o` (FRAME 2: a negative operand is below the
    /// header).
    fn slot(&self, o: i64) -> i64 {
        if o < 0 {
            o - i64::from(self.req.layout.header_words)
        } else {
            o
        }
    }

    /// `dst = FunctionInfo.code` of the frame (the native word of header slot -4).
    fn code_of(&mut self, dst: R) -> OpResult {
        let l = self.req.layout;
        self.ops.ld(dst, Base::Fp, i64::from(l.fp_function_info))?;
        self.ops.untag_native(dst, l.native_word_offset)?;
        self.ops.ld(dst, Base::R(dst), i64::from(l.fi_code))
    }

    /// True for form T text (`Control::Threaded`).
    fn threaded(&self) -> bool {
        self.req.control == Control::Threaded
    }

    /// The leave seam with the accumulator. Form N: `acc = run_t0(off, acc)`, then return.
    /// Form T: the jump to the state in `Cx.out_pc` and `Cx.out_fp` (the shared exit).
    fn leave(&mut self, off: u32) -> OpResult {
        let l = self.req.layout;
        if self.threaded() {
            self.ops.ld(R::T0, Base::Cx, i64::from(l.cx_out_pc))?;
            self.ops.ld(R::T1, Base::Cx, i64::from(l.cx_out_fp))?;
        } else {
            self.call(l.rt.run_t0, off, Arg::R(R::Acc))?;
        }
        self.ops.jmp(self.epilogue)
    }

    /// The jump to the 1 copy of [`Emitter::leave_or_enter`] for all calls and constructs, at the end of
    /// the text.
    fn pushed(&mut self) -> Label {
        match self.pushed {
            Some(l) => l,
            None => *self.pushed.insert(self.ops.asm().new_label()),
        }
    }

    /// Form T, after `call_push` gave 0: the leave seam, but a pc at the ENTER stub
    /// ([`STUB_ENTER`]) whose callee slot has form T ([`crate::VmLayout::slot_form_threaded`]) is the
    /// start of a callee frame that `call_push` pushed for form T code. Then the jump to the
    /// direct entry DE of that code, with the native record as it is (T1 S6 head 3): its address
    /// comes from the slot of the function of the new frame, which stays in T2 for DE. A non-threaded
    /// callee with the ENTER stub (such as `spike-native` placement (b) code, form 0) leaves through
    /// the shared exit to the 0xFD handler without touching `fp` or `T0`/`T1`/`Acc`. The accumulator is
    /// the one of the next state: undefined at the start of a callee.
    fn leave_or_enter(&mut self) -> OpResult {
        let l = self.req.layout;
        self.ops.ld(R::T0, Base::Cx, i64::from(l.cx_out_pc))?;
        self.ops.ld(R::T1, Base::Cx, i64::from(l.cx_out_fp))?;
        self.ops.is_kind(R::T0, 0, STUB_ENTER, self.epilogue)?;
        self.ops
            .ld(R::T2, Base::R(R::T1), i64::from(l.fp_function_info))?;
        self.ops.untag_native(R::T2, l.native_word_offset)?;
        self.ops
            .is_kind(R::T2, l.fi_slot_form, l.slot_form_threaded, self.epilogue)?;
        self.ops.set_fp(R::T1)?;
        self.ops
            .ld(R::T0, Base::R(R::T2), i64::from(l.fi_slot_entry))?;
        let de = self.ops.direct_entry_off(l.cx_native_limit);
        self.ops.jmp_at(R::T0, de)
    }

    /// Form T, the way back of a call, after a jump: R, then P = R + the marker length (`pad`), then DP.
    /// T0 returns to R, and the handler of 0xFB jumps to P with (cx, P, fp, acc); the code after P
    /// (`resume_site`) pushes the native record and jumps to DP. The return exit of form T code jumps to
    /// DP at once. At DP: fp, the accumulator, the record of the span, and T2 = the FunctionInfo of
    /// this frame.
    fn resume_point(&mut self, pad: Label) -> Result<(), Refusal> {
        let marker = self.ops.asm().offset();
        self.ops.marker()?;
        self.ops.bind(pad)?;
        let l = self.req.layout;
        let rows = self.ops.pad_resume(l.rt_word(l.rt.resume_site))?;
        self.unwind.extend(rows);
        let dp = self.ops.resume_direct_off();
        self.direct_pad(marker, dp)?;
        Ok(self.data_reg()?)
    }

    /// The throw seam, then the leave seam with its result. Form N: `acc = unwind_frame(off)`
    /// (the walk stops at this frame: its caller is Rust). Form T: `acc = unwind(off)`, the
    /// full walk (its caller is a VM frame, whose handlers come next).
    fn throw_seam(&mut self, off: u32) -> OpResult {
        let rt = self.req.layout.rt;
        let entry = if self.threaded() {
            rt.unwind
        } else {
            rt.unwind_frame
        };
        self.call(entry, off, Arg::None)?;
        self.leave(off)
    }

    /// The return seam of form T: the jump to the return exit with the result in the
    /// accumulator. The exit comes right after the last instruction, which needs no jump.
    fn return_t(&mut self, insn: &Instruction<'_>) -> OpResult {
        if insn.next_offset() as usize == self.req.bytecode.len() {
            return Ok(());
        }
        self.ops.jmp(self.ret_exit)
    }

    /// The return exit of form T, 1 per code object (T1 S6 head 3), for the first byte of the
    /// return pc:
    ///
    /// ```text
    /// 0xFB STUB_RESUME     the marker R of form T code: the jump to its direct pad DP, with the
    ///                      caller's frame and the native record as it is
    /// 0xFE STUB_CONSTRUCT  the caller frame is a construct stub frame: the [[Construct]] result
    ///                      check (an object stays; else the receiver of the stub frame), then the
    ///                      same choice for the return pc of the stub frame. A receiver that is the
    ///                      hole (a derived constructor) goes to the shared exit: T0 throws
    /// else                 the shared exit: the jump to `cx.table[*ret]`, as T0's `Return`
    /// ```
    fn return_exit(&mut self) -> OpResult {
        let l = self.req.layout;
        let [other, take, object, last] = [(); 4].map(|()| self.new_label());
        self.ops.bind(self.ret_exit)?;
        self.return_state(Base::Fp)?;
        self.return_direct(other)?;
        self.ops.bind(other)?;
        self.ops.untag_native(R::T1, l.native_word_offset)?;
        self.ops.is_kind(R::T0, 0, STUB_CONSTRUCT, self.epilogue)?;
        self.ops.is_cell(R::Acc, l.values.not_cell_mask, take)?;
        self.ops.kind_outside(
            R::Acc,
            l.heap.kind_off,
            l.heap.kind_object,
            l.heap.kind_object_last,
            take,
        )?;
        self.ops.jmp(object)?;
        self.ops.bind(take)?;
        self.ops
            .ld(R::T2, Base::R(R::T1), i64::from(l.fp_receiver))?;
        self.ops.cmp_imm(R::T2, l.values.hole)?;
        self.ops.jcc(Cc::Eq, self.epilogue)?;
        self.ops.mov(R::Acc, R::T2)?;
        self.ops.bind(object)?;
        self.return_state(Base::R(R::T1))?;
        self.return_direct(last)?;
        self.enter_callee()?;
        self.ops.bind(last)?;
        self.ops.untag_native(R::T1, l.native_word_offset)
    }

    /// The start of the callee of a direct construct (`Emitter::construct_direct`), 1 per code object:
    /// its frame is in T1 and the result of `construct_frame` in the accumulator. The jump to the direct
    /// entry DE, or for a callee in T0 the shared exit with the state in `Cx.out_pc` and `Cx.out_fp`. The
    /// accumulator is undefined, and T2 the FunctionInfo of the callee.
    fn enter_callee(&mut self) -> OpResult {
        let Some(enter) = self.enter else {
            return Ok(());
        };
        let l = self.req.layout;
        let to_t0 = self.new_label();
        self.ops.bind(enter)?;
        self.ops.mov(R::T0, R::Acc)?;
        self.ops.mov_imm(R::Acc, l.values.undefined)?;
        self.ops.cmp_imm(R::T0, l.call_frame.t0)?;
        self.ops.jcc(Cc::Eq, to_t0)?;
        self.ops.set_fp(R::T1)?;
        self.frame_info()?;
        let de = self.ops.direct_entry_off(l.cx_native_limit);
        self.ops.jmp_at(R::T0, de)?;
        self.ops.bind(to_t0)?;
        self.ops.ld(R::T0, Base::Cx, i64::from(l.cx_out_pc))?;
        self.ops.jmp(self.epilogue)
    }

    /// T0 = the return pc, and T1 = the native word of the caller fp, of the frame `frame`.
    fn return_state(&mut self, frame: Base) -> OpResult {
        let l = self.req.layout;
        debug_assert_eq!(l.fp_return_pc, l.fp_caller_fp + 8);
        self.ops
            .ld_pair(R::T1, R::T0, frame, i64::from(l.fp_caller_fp))?;
        self.ops.untag_native(R::T0, l.native_word_offset)
    }

    /// The jump to the form T caller with the return pc T0 and the frame word T1, or to `other` when
    /// T0 is no resume marker.
    fn return_direct(&mut self, other: Label) -> OpResult {
        self.ops.is_kind(R::T0, 0, STUB_RESUME, other)?;
        self.ops
            .untag_native(R::T1, self.req.layout.native_word_offset)?;
        self.ops.set_fp(R::T1)?;
        self.frame_info()?;
        let dp = self.ops.resume_direct_off();
        self.ops.jmp_at(R::T0, dp)
    }

    /// A miss block for the inline path of `insn`: the entry, then resume at the next
    /// instruction.
    fn miss(&mut self, entry: u32, insn: &Instruction<'_>) -> Result<Label, Refusal> {
        let label = self.new_label();
        self.miss_at(label, entry, insn)?;
        Ok(label)
    }

    /// A block that leaves for T0 at the start of `insn`, with the frame and the accumulator as they are
    /// there, or with `trap` stops the process.
    fn leave_block(&mut self, insn: &Instruction<'_>, trap: bool) -> Label {
        let label = self.new_label();
        self.cold.push(Cold::Leave {
            label,
            off: insn.offset,
            trap,
        });
        label
    }

    /// [`Emitter::miss`] with its label: right after a `Near` or `NearCases` block, which falls
    /// into it.
    fn miss_at(&mut self, label: Label, entry: u32, insn: &Instruction<'_>) -> Result<(), Refusal> {
        let next = insn.next_offset();
        self.label(next)?;
        self.cold.push(Cold::Miss {
            label,
            off: insn.offset,
            entry,
            next,
        });
        Ok(())
    }

    /// The cold blocks of the named access `insn` with an inline path: the other cases (`near`, whose
    /// miss is the one here), then the miss. `after`: the access can end in the call of a getter or a
    /// setter. Form T then has its own way to that call ([`Cold::Access`]).
    fn access_blocks(
        &mut self,
        mut near: Cold,
        entry: u32,
        insn: &Instruction<'_>,
        after: Option<After>,
    ) -> Result<(), Refusal> {
        let Cold::NearCases { miss, off, .. } = &mut near else {
            return Err(Refusal::Emit);
        };
        let (label, off) = (*miss, *off);
        let Some(after) = after.filter(|_| self.threaded()) else {
            self.cold.push(near);
            return self.miss_at(label, entry, insn);
        };
        let call = self.new_label();
        // The routine says in T1 what it found, so its miss goes on at `call` too.
        *miss = call;
        self.cold.push(near);
        self.cold.push(Cold::Access {
            miss: Some(label),
            call,
            off,
            after,
        });
        Ok(())
    }

    /// The feedback slot operand of `insn`.
    fn slot_operand(insn: &Instruction<'_>) -> Result<u32, Refusal> {
        let ops = insn.opcode.info().operands;
        let i = ops
            .iter()
            .position(|o| matches!(o.kind, OperandKind::Slot))
            .ok_or(Refusal::Bytecode(insn.offset))?;
        Ok(insn.operand(i) as u32)
    }

    /// The whole function.
    pub(crate) fn emit(&mut self) -> Result<(), Refusal> {
        self.enter_seam()?;
        let mut from = self.text_since(0, TextClass::Other, 0);
        let code = self.req.bytecode;
        for item in ep9_bytecode::Instructions::new(code) {
            let insn = item.map_err(|(at, _)| Refusal::Bytecode(at))?;
            let class = TextClass::of(insn.opcode, self.instruction(&insn)?);
            self.last = Some(insn.opcode);
            self.share.sites[class as usize] += 1;
            from = self.text_since(from, class, 0);
        }
        if self.threaded() {
            self.return_exit()?;
        }
        let epilogue = self.epilogue;
        self.ops.bind(epilogue)?;
        let rows = if self.threaded() {
            let l = self.req.layout;
            self.ops.leave_t(R::T0, R::T1, l.cx_table, l.cx_far_exit)?
        } else {
            self.ops.leave_record()?
        };
        self.unwind.extend(rows);
        from = self.text_since(from, TextClass::Other, 0);
        let cold = std::mem::take(&mut self.cold);
        let text = std::mem::take(&mut self.cold_text);
        let leaf_start = self.ops.asm().offset();
        self.routines(&cold)?;
        self.share.routines = [leaf_start, self.ops.asm().offset()];
        let gen_start = self.ops.asm().offset();
        self.generator_routines()?;
        let leaf_end = self.ops.asm().offset();
        self.share.generator_routines = [gen_start, leaf_end];
        if self.req.arch == Arch::X64 && leaf_start < leaf_end {
            self.unwind.push(UnwindRow::Leaf {
                at: leaf_start,
                end: leaf_end,
            });
        }
        from = self.text_since(from, TextClass::Other, 2);
        let mut falls = false;
        for (c, class) in cold.into_iter().zip(text) {
            let miss = matches!(c, Cold::Miss { .. } | Cold::Access { .. });
            if falls && !miss {
                return Err(Refusal::Emit);
            }
            falls = matches!(c, Cold::Near { miss: None, .. } | Cold::NearCases { .. });
            let column = if miss { 1 } else { 2 };
            self.cold_block(c)?;
            from = self.text_since(from, class, column);
        }
        self.pushed_tail()?;
        self.accessor_tail()?;
        self.leave_tail()?;
        self.tail()?;
        self.loop_entries()?;
        self.text_since(from, TextClass::Other, 2);
        Ok(())
    }

    /// Counts the text from `from` to here for `class` ([`Share::text`]), and gives `class` to
    /// each new cold block. Returns the offset here.
    fn text_since(&mut self, from: u32, class: TextClass, column: usize) -> u32 {
        let at = self.ops.asm().offset();
        self.share.text[class as usize][column] += at - from;
        self.cold_text.resize(self.cold.len(), class);
        at
    }

    /// The enter seam: the pad, the record, the native stack check, the data register, and
    /// the accumulator of a new frame (undefined).
    ///
    /// Form T has a second entry after the stack check, the direct entry DE, for a jump from a call
    /// site or from the text of another form T function (T1 S6 head 3): its pad is at
    /// `Ops::direct_entry_off` in every function. The native record is there already, T2 is the
    /// FunctionInfo and the accumulator undefined.
    fn enter_seam(&mut self) -> Result<(), Refusal> {
        let l = self.req.layout;
        let rows = if self.threaded() {
            self.ops.pad_jc()?;
            self.ops.enter_record_t()?
        } else {
            self.ops.pad()?;
            self.ops.enter_record()?
        };
        self.unwind.extend(rows);
        let overflow = self.new_label();
        self.ops.native_stack_check(l.cx_native_limit, overflow)?;
        self.cold.push(Cold::Overflow { label: overflow });
        self.frame_info()?;
        self.ops.mov_imm(R::Acc, l.values.undefined)?;
        if self.threaded() {
            let at = self.ops.direct_entry_off(l.cx_native_limit);
            self.direct_pad(0, at)?;
        }
        Ok(self.data_reg()?)
    }

    /// T2 = the FunctionInfo of this frame.
    fn frame_info(&mut self) -> OpResult {
        let l = self.req.layout;
        self.ops
            .ld(R::T2, Base::Fp, i64::from(l.fp_function_info))?;
        self.ops.untag_native(R::T2, l.native_word_offset)
    }

    /// Form T: the pad of a direct jump, which other texts reach at `from + off`. Another
    /// distance here refuses the function: a jump to it would miss the pad.
    fn direct_pad(&mut self, from: u32, off: u32) -> Result<(), Refusal> {
        if self.ops.asm().offset() != from + off {
            return Err(Refusal::Emit);
        }
        Ok(self.ops.pad_jc()?)
    }

    /// The load of the data register (H38 D3) at the start of the body and at each DP of form T: T2 is the
    /// FunctionInfo of this frame.
    fn data_reg(&mut self) -> OpResult {
        let l = self.req.layout;
        match self.req.data {
            DataReg::Vector => self.ops.ld_data(Base::R(R::T2), i64::from(l.fi_vector))?,
            DataReg::UnitRw { slot } => {
                self.ops.ld_data(Base::Cx, i64::from(l.cx_unit_data))?;
                self.ops.ld_data(Base::Data, 8 * i64::from(slot))?;
            }
        }
        Ok(())
    }

    /// The state after a result 0 of `call_push`, if a site jumps here.
    fn pushed_tail(&mut self) -> Result<(), Refusal> {
        let Some(label) = self.pushed else {
            return Ok(());
        };
        self.ops.bind(label)?;
        self.site(0)?;
        self.ops
            .ld(R::Acc, Base::Cx, i64::from(self.req.layout.cx_out_acc))?;
        Ok(self.leave_or_enter()?)
    }

    /// One instruction: its label, its site, the test leave, the count, its template. Gives its
    /// class at this place.
    fn instruction(&mut self, insn: &Instruction<'_>) -> Result<Class, Refusal> {
        let off = insn.offset;
        if self.moved_jump(insn)? {
            let class = class_of(insn.opcode);
            self.share.add(class);
            return Ok(class);
        }
        let label = self.label(off)?;
        self.ops.bind(label)?;
        self.site(off)?;
        if self.req.tests.leave_at == Some(off) {
            self.leave_here(off)?;
        }
        self.know(insn)?;
        let class = self.class_here(insn)?;
        if self.req.count {
            let at = self.req.layout.cx_tier_ops + 8 * class.ops_index() as u32;
            self.ops.add_counter(at)?;
        }
        self.share.add(class);
        match class {
            Class::Inline(miss) if self.path(insn, miss)? => {}
            Class::Inline(miss) => self.inline(insn, miss)?,
            Class::Family(f) => {
                let entry = self.family_entry(f);
                if !self.compact(insn, entry)? {
                    self.step_call(entry, insn)?;
                }
            }
            Class::Step if self.is_initializer_call(insn) => self.initializer_call(insn)?,
            Class::Step => {
                let entry = self.req.layout.rt.step1;
                if !self.compact(insn, entry)? {
                    self.step_call(entry, insn)?;
                }
            }
            Class::Seam(s) => self.seam(insn, s)?,
            // `Instructions` decodes a prefix with its instruction.
            Class::Prefix => return Err(Refusal::Bytecode(off)),
        }
        Ok(class)
    }

    /// The class of `insn` at its place: the table row of its opcode, but a site whose operand
    /// the inline path has no form for, or a named access, a global load or a keyed access past
    /// the limits of the request ([`Emitter::take_site`]), keeps the call form that the opcode
    /// had. And `%` and `x / n` have an inline path here and not in the table. Called 1 time per
    /// instruction (it counts those sites).
    fn class_here(&mut self, insn: &Instruction<'_>) -> Result<Class, Refusal> {
        Ok(match insn.opcode {
            // The inline path adds the negated value, which is no int32 for this one.
            Opcode::SubSmi if insn.operand(0) == i64::from(i32::MIN) => {
                Class::Family(Family::Number)
            }
            // 2 int32 with an int32 result (`x % 0` has none).
            Opcode::Mod | Opcode::DivSmi => Class::Inline(Miss::Family(Family::Number)),
            Opcode::ModSmi if insn.operand(0) != 0 => Class::Inline(Miss::Family(Family::Number)),
            Opcode::GetNamedProperty
            | Opcode::GetNamedPropertyStar
            | Opcode::SetNamedProperty
            | Opcode::DefineNamedOwnProperty
            | Opcode::LdaGlobal
            | Opcode::LdaGlobalInsideTypeof => {
                if self.take_site(Self::ic_words(insn)?.map(|(_, value)| value)) {
                    class_of(insn.opcode)
                } else {
                    Class::Family(Family::Access)
                }
            }
            // `LdaConstant` past the reach of a 32-bit displacement.
            Opcode::LdaConstant if insn.operand(0) >= 1 << 27 => Class::Family(Family::Access),
            Opcode::LdaCurrentContextSlot
            | Opcode::LdaImmutableCurrentContextSlot
            | Opcode::LdaCurrentContextSlotStar
            | Opcode::LdaContextSlot
            | Opcode::LdaImmutableContextSlot
            | Opcode::LdaContextSlotStar
            | Opcode::StaCurrentContextSlot
            | Opcode::StaContextSlot
                if !Self::context_inline(insn) =>
            {
                Class::Family(Family::Access)
            }
            Opcode::LdaModuleVariable if self.module_cell_slot(insn).is_none() => Class::Step,
            Opcode::GetKeyedProperty | Opcode::SetKeyedProperty => {
                // A load reads no IC word.
                let word = match insn.opcode {
                    Opcode::GetKeyedProperty => Some(0),
                    _ => Self::ic_words(insn)?.map(|(key, _)| key),
                };
                if self.take_site(word) {
                    class_of(insn.opcode)
                } else {
                    Class::Step
                }
            }
            // The add of a private name; another define keeps the call form.
            Opcode::DefineKeyedOwnProperty => {
                let private =
                    insn.operand(2) == i64::from(self.req.layout.shared.stub.private_flags);
                let word = Self::ic_words(insn)?.map(|(_, value)| value);
                if private && self.take_site(word) {
                    class_of(insn.opcode)
                } else {
                    Class::Step
                }
            }
            Opcode::StaGlobal => {
                if self.take_site(Self::ic_words(insn)?.map(|(_, value)| value)) {
                    class_of(insn.opcode)
                } else {
                    Class::Step
                }
            }
            Opcode::TestInstanceOf if self.hint_word(insn)?.is_none() => Class::Step,
            Opcode::SwitchOnSmi | Opcode::SwitchOnGeneratorState if !self.switch_inline(insn) => {
                Class::Step
            }
            Opcode::SuspendGenerator | Opcode::ResumeGenerator if !self.generator_inline(insn) => {
                Class::Step
            }
            Opcode::CallRuntime if Self::is_resume_mode(insn) => Class::Inline(Miss::Step),
            // Steps of the table with a path in `templates/for_in.rs`.
            Opcode::ForInPrepare
            | Opcode::ForInNext
            | Opcode::ForInStep
            | Opcode::JumpIfForInDone
            | Opcode::SetPendingMessage
            | Opcode::StaInArrayLiteral
            | Opcode::ToString
            | Opcode::TypeOf => self.path_class(insn)?,
            op => class_of(op),
        })
    }

    /// Rule R1 (a test control): leave for T0 at the start of the instruction at `off`, with
    /// the state of that boundary.
    fn leave_here(&mut self, off: u32) -> Result<(), Refusal> {
        let l = self.req.layout;
        self.ops.mov_fp(R::T0)?;
        self.ops.st(R::T0, Base::Cx, i64::from(l.cx_out_fp))?;
        self.code_of(R::T0)?;
        self.ops.add_imm(R::T0, off)?;
        self.ops.st(R::T0, Base::Cx, i64::from(l.cx_out_pc))?;
        self.leave(off)?;
        Ok(())
    }

    fn family_entry(&self, f: Family) -> u32 {
        match f {
            Family::Number => self.req.layout.rt.family_number,
            Family::Access => self.req.layout.rt.family_access,
        }
    }

    fn cold_block(&mut self, c: Cold) -> Result<(), Refusal> {
        let rt = self.req.layout.rt;
        match c {
            Cold::Zero { label, off, jump } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.zero(off, jump)?;
            }
            Cold::Miss {
                label,
                off,
                entry,
                next,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.call(entry, off, Arg::R(R::Acc))?;
                let resume = self.label(next)?;
                self.ops.jnz(R::Acc, resume)?;
                self.jump_to_tail(off)?;
            }
            Cold::Access {
                miss,
                call,
                off,
                after,
            } => {
                self.site(off)?;
                self.access_block(miss, call, off, after)?;
            }
            Cold::Pushed { label, off, after } => {
                self.ops.bind(label)?;
                self.site(off)?;
                let place = self.new_label();
                self.push_block(off, place, after)?;
            }
            Cold::Near {
                label,
                off,
                slot,
                word,
                to,
                done,
                miss,
                again,
            } => {
                if let Some((again, object)) = again {
                    self.ops.bind(again)?;
                    self.ops.ld_slot(R::T0, object)?;
                }
                self.ops.bind(label)?;
                self.site(off)?;
                self.near_block(slot, word, to, done, miss)?;
            }
            Cold::NearCases {
                poly,
                other,
                off,
                value,
                name,
                to,
                done,
                miss,
            } => {
                self.site(off)?;
                self.near_cases_block([poly, other], [value, name], to, done, miss)?;
            }
            Cold::Field {
                label,
                off,
                method,
                field,
                done,
                other,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                if method {
                    self.proto_block(field, other, miss)?;
                }
                self.field_block(done, other, miss)?;
            }
            Cold::StoreValue {
                label,
                off,
                kind,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.store_value_block(kind, miss)?;
            }
            Cold::GlobalValue {
                label,
                off,
                store,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.global_value_block(store, miss)?;
            }
            Cold::Number {
                label,
                off,
                cell,
                op,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.number_block(off, cell, op, miss)?;
            }
            Cold::Doubles {
                label,
                off,
                store,
                next,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.doubles_block(store, next, miss)?;
            }
            Cold::ElementsValue {
                label,
                off,
                word,
                store,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.elements_value_block(word, store, miss)?;
            }
            Cold::Poll {
                label,
                off,
                slot,
                target,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.call(rt.poll_loop, off, Arg::Imm(u64::from(slot)))?;
                let head = self.label(target)?;
                self.ops.cmp_imm(R::Acc, 0)?;
                self.ops.jcc(Cc::Ne, head)?;
                self.throw_seam(off)?;
            }
            Cold::Throw { label, off } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.throw_seam(off)?;
            }
            Cold::Overflow { label } => {
                self.ops.bind(label)?;
                self.site(0)?;
                self.call(rt.stack_overflow, 0, Arg::None)?;
                if self.threaded() {
                    // No Rust caller takes a result 0 here: the throw goes to the handlers.
                    self.throw_seam(0)?;
                } else {
                    let epilogue = self.epilogue;
                    self.ops.jmp(epilogue)?;
                }
            }
            Cold::Resume { off, pad, next } => {
                self.site(off)?;
                self.resume_point(pad)?;
                let to = self.label(next)?;
                self.ops.jmp(to)?;
            }
            Cold::Slow {
                label,
                off,
                pad,
                next,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.push_call(off, pad)?;
                self.ops.cmp_imm(R::Acc, 0)?;
                let to = self.label(next)?;
                self.ops.jcc(Cc::Ne, to)?;
                let pushed = self.pushed();
                self.ops.jmp(pushed)?;
            }
            Cold::Leave { label, off, trap } => {
                self.ops.bind(label)?;
                self.site(off)?;
                if trap {
                    self.ops.mov_imm(R::T0, 0)?;
                    self.ops.ld(R::T0, Base::R(R::T0), 0)?;
                }
                let to = Self::shared_label(&mut self.leave_tail, &mut *self.ops);
                self.jump_with_off(off, to)?;
            }
            Cold::Jump { label, off } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.jump_block(off)?;
            }
            Cold::Same {
                label,
                off,
                cell,
                other,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.same_block(off, cell, other, miss)?;
            }
            Cold::Wide {
                label,
                off,
                cell,
                op,
                next,
                miss,
            } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.wide_block(cell, op, next, miss)?;
            }
            Cold::Constant { label, off, value } => {
                self.ops.bind(label)?;
                self.site(off)?;
                self.ops.mov_imm(R::Acc, value)?;
            }
            Cold::Truth {
                no_cell,
                no_object,
                off,
                yes,
                no,
            } => {
                self.site(off)?;
                self.truth_block([no_cell, no_object], yes, no)?;
            }
        }
        Ok(())
    }

    /// The step result 0 of the instruction at `off`: the jump to its static target when
    /// the state is that target in this frame, else the shared tail (`templates/tail.rs`). The
    /// accumulator comes from `Cx.out_acc` on both paths.
    ///
    /// Form T: a step entry (`step1`, the family entries) keeps the return pc of this frame
    /// (`native::step_return_pc`), so a throw with no handler here walks on to the callers.
    /// Accumulator 0 (the `Exit` stub, exception pending) still comes from an internal error of
    /// the entry, a frame whose slot changed while it ran, or a walk that found no handler. The
    /// caller of a form T frame is a VM frame: so accumulator 0 goes to the throw seam (entry 7,
    /// the full walk from this frame), as a `Throw` does. Value bits are never 0.
    fn zero(&mut self, off: u32, jump: Option<u32>) -> Result<(), Refusal> {
        let l = self.req.layout;
        if let Some(target) = jump {
            let leave = self.new_label();
            let to = self.label(target)?;
            self.ops.ld(R::T0, Base::Cx, i64::from(l.cx_out_fp))?;
            self.ops.mov_fp(R::T1)?;
            self.ops.cmp(R::T0, R::T1)?;
            self.ops.jcc(Cc::Ne, leave)?;
            self.code_of(R::T1)?;
            self.ops.add_imm(R::T1, target)?;
            self.ops.ld(R::T0, Base::Cx, i64::from(l.cx_out_pc))?;
            self.ops.cmp(R::T0, R::T1)?;
            self.ops.jcc(Cc::Ne, leave)?;
            self.ops.ld(R::Acc, Base::Cx, i64::from(l.cx_out_acc))?;
            self.ops.jmp(to)?;
            self.ops.bind(leave)?;
        }
        self.jump_to_tail(off)
    }

    /// The site table bytes.
    pub(crate) fn site_table(&self) -> Vec<u8> {
        self.sites.finish()
    }
}

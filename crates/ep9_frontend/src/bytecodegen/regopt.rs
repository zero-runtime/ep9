//! The register optimizer (M7-P1 REGOPT; plan v12 §4.2, V12-D32, V12-D46): fewer `Ldar`,
//! `Star` and `Mov` instructions, with no new opcode and no ABI change. The model is V8
//! `src/interpreter/bytecode-register-optimizer.cc`: registers that hold the same value form an
//! equivalence set, and a transfer to a temporary is done only when a later instruction needs
//! the value in that place.
//!
//! ```text
//! FnGen --typed emitters--> Emitter: records events --finish--> replay --> FunctionBuilder
//!   (instructions, labels, positions,                  (knows every handler range and every
//!    register allocation, handlers)                     label that a jump uses)
//! ```
//!
//! The replay needs the whole function because BytecodeGen adds a handler after its body
//! (`func.rs` `try_finally`), and because only the whole function tells which labels a jump
//! uses (a loop header is bound before its `JumpLoop`).
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | O1 | A register is *observable* if it is the receiver, a parameter or a named local (a binding, G1). Every write to it is emitted | the frame, the debugger and the arguments object read it |
//! | O2 | A `Mov` from a binding register (a parameter or a named local) is emitted. An `Ldar` from a binding register is *owed*, not emitted, unless an expression position is pending: then it is emitted in place. An `Ldar` from the receiver is owed when it takes a pending statement position; else it is a deferred transfer (O3). An owed `Ldar` puts the accumulator in the set of its register. It is emitted before: an instruction that reads the accumulator or does not write it; an emitted `Star` or `Mov`; a transfer that the replay materializes; a flush (O6); a handler-range start or end label; a throwing instruction inside a handler range (O7); a statement position; the function end. It is left out only when its value is dead: the next instruction writes the accumulator and does not read it, or a second `Ldar` replaces it. A deferred transfer to a temporary (O3) does not end the owed state. So some dead loads stay: before an emitted `Mov`, before a throwing instruction inside a handler range, and the anchor (O9) | H24 R4: no binding folds; a load whose value no instruction reads is left out (M11-P0 LDAR-ELIDE, DL M11-P0-LDAR-VERDICT) |
//! | O3 | A transfer between the accumulator and temporaries is deferred: the destination joins the equivalence set of the source and is not materialized | BytecodeGen copies values to temporaries freely (G4) |
//! | O4 | A register operand that is a temporary reads a materialized equivalent (never the accumulator). A call operand reads only a local, or a parameter or the receiver that the function never writes. A read of the accumulator, of a list, a pair or an in-out register materializes it | V8 `GetInputRegister`; lists and pairs must stay consecutive locals; JIT code passes call operands from frame slots, and a parameter's slot keeps its incoming value (Spike C `tier.rs`) |
//! | O5 | Before a materialized register or the accumulator gets a new value, one other member of its set gets the value if no other member holds it and the member's value is not dead (a scan to its next write or release in the block) | no value is lost; this keeps the G4 hazard `a + (a = 1)` correct; a dead copy costs a `Mov` |
//! | O6 | Flush (materialize every live register, then end every set) before a jump, a switch, `Debugger`, `SuspendGenerator` and `ResumeGenerator`, and at each label that a jump, a jump table or a handler uses | each edge into a join point has the same state |
//! | O7 | Inside a handler range, before an instruction that may throw, materialize every temporary that was allocated at the range start | the handler reads only registers allocated before its range (stack allocation, G1) |
//! | O8 | At a statement position, materialize every temporary that is in a set with an observable register | a debugger write at a breakpoint does not change a temporary copy |
//! | O9 | A transfer with a pending statement position is emitted, except an owed `Ldar`. The statement position of an owed `Ldar` leaves the pending position and is *carried*. It goes to the owed `Ldar` when that is emitted, else to the first instruction that the replay gives the builder. If no instruction took it before the next statement position, flush, handler-range start or end, or the function end, the replay emits the `Ldar` with it (the anchor: the instruction of the plain code; the accumulator is not materialized then, so no value changes). An elided transfer drops a pending expression position, never the carry | each statement that emits code keeps one statement entry (H24 R5); an expression position names its own instruction |
//! | O10 | After a terminator the state is "flushed" with no code: only a label (O6) reaches the next instruction | the state at that label is the flushed state of its jumps |
//! | O11 | A new register whose set holds no value is materialized (its value is dead). A read of a register whose set has no materialized member is an internal error | a BytecodeGen bug (a read after release) must not compile |
//! | O12 | The instruction that takes a carried statement position `o` (O9) gets a statement entry. Its source offset is its own expression position if one is pending (only an instruction of BytecodeGen and an emitted transfer take it), else the throw default if it can throw, else `o` | V8 `BytecodeArrayBuilder::AttachOrEmitDeferredSourceInfo`; the source offset that an instruction gives for a throw does not change (H24 R5) |
//! | O13 | At an emitted `Star` from the accumulator, the builder fuses the last instruction (a producer of the family: `GetNamedProperty`, `LdaCurrentContextSlot`, `LdaContextSlot` and the immutable forms of these two, which run the same code) and the `Star` into one fused opcode if B1-B4 hold (`FunctionBuilder::fuse_star`). This is the one form in every build, table and preset | one dispatch per pair (STAR-DST, DL M11-P3-PICK; merged as the set of 3 opcodes, M11-P3, DL M11-P3-L16-VERDICT) |
//!
//! With the optimizer off ([`Mode::Plain`]), the replay emits every event as recorded, so the
//! output is the same as the output of a plain [`FunctionBuilder`]. The plain mode is the
//! reference of the H24 R4 guard (guard v2: plain against the merged mode). The front end
//! compiles with [`DEFAULT`]: the merged LDAR-ELIDE mode (arm 2, M11-P0) with rule O13 for the
//! whole STAR-DST set (M11-P3, DL M11-P3-L16-VERDICT). It is the one form in every build, table
//! and preset; the front end reads no environment value.
//!
//! Test-only modes (T1, T3): `Mode::Arm0` uses the rules before M11-P0 (O2: every load from a
//! binding register is emitted; O9 and O12: no carry), which give the m10-p5 bytecode, the
//! reference of T1. `Mode::Arm1` owes only an `Ldar` that takes a pending statement position.
//! `Mode::Mutant` breaks one rule on purpose.

use std::cell::Cell;

use ep9_bytecode::{
    BigIntConst, BuilderScratch, ConstIndex, FeedbackSlot, FeedbackSlotKind, FunctionBuilder,
    FunctionCode, FunctionId, FunctionMeta, HandlerKind, Label, MAX_OPERANDS, OPCODE_COUNT,
    OPCODES, Oddball, Opcode, OpcodeFlags, OperandKind, Register, RegisterList, RegisterMark,
    RuntimeId, ScopeId, TextId, TypeOfLiteral, UnitBuilder, UnitString, intern::IdMap,
};

use super::known::Known;
use super::{CodegenError, build_error};
#[cfg(test)]
use crate::buffers::POOL_UNIT;
use crate::buffers::{PVec, pvec, pvec_reserve, release_host, release_pool};

/// One operand of a typed emitter.
#[derive(Clone, Copy, Debug)]
struct Arg {
    /// Its word ([`FunctionBuilder::emit_words`]).
    word: u32,
    list: List,
}

/// The register list of an operand. The word has only its first register.
#[derive(Clone, Copy, Debug)]
enum List {
    /// The operand is no list.
    No,
    /// A list of this length: the next operand has the length too.
    Counted(u32),
    /// A pair or a triple: the length that the list has and the one that it must have.
    Fixed(u32, u32),
}

impl Arg {
    #[inline(always)]
    const fn new(word: u32) -> Self {
        Self {
            word,
            list: List::No,
        }
    }

    #[inline(always)]
    const fn reg(r: Register) -> Self {
        Self::new(r.to_operand() as u32)
    }

    #[inline(always)]
    const fn counted(l: RegisterList) -> Self {
        Self {
            word: l.first().to_operand() as u32,
            list: List::Counted(l.len()),
        }
    }

    #[inline(always)]
    const fn fixed(l: RegisterList, len: u32) -> Self {
        Self {
            word: l.first().to_operand() as u32,
            list: List::Fixed(l.len(), len),
        }
    }
}

/// The operands of an instruction as words; 0 after the last one.
type Words = [u32; MAX_OPERANDS];

/// How an opcode uses the registers that its operands name. The masks have bit `k` for operand
/// `k`; an in-out register is in `reads` and in `writes`.
#[derive(Clone, Copy)]
struct Shape {
    flags: OpcodeFlags,
    acc_reads: bool,
    acc_writes: bool,
    /// [`Replay::dead`] does not look past it.
    stop: bool,
    /// Operand 0 is a label.
    label: bool,
    reads: u8,
    writes: u8,
    /// Operands that name a list, a pair or a triple.
    lists: u8,
    /// The number of registers of the operand; 0: the next operand has it.
    len: [u8; MAX_OPERANDS],
}

/// [`Shape`] of every opcode, computed from the opcode table at compile time.
static SHAPES: [Shape; OPCODE_COUNT] = {
    let mut t = [Shape {
        flags: OPCODES[0].flags,
        acc_reads: false,
        acc_writes: false,
        stop: false,
        label: false,
        reads: 0,
        writes: 0,
        lists: 0,
        len: [0; MAX_OPERANDS],
    }; OPCODE_COUNT];
    const STOP: u16 = OpcodeFlags::JUMP.0
        | OpcodeFlags::SWITCH.0
        | OpcodeFlags::TERMINATOR.0
        | OpcodeFlags::GENERATOR.0;
    assert!(MAX_OPERANDS <= 8);
    let mut op = 0;
    while op < OPCODE_COUNT {
        let info = &OPCODES[op];
        let s = &mut t[op];
        s.flags = info.flags;
        s.acc_reads = info.acc.reads();
        s.acc_writes = info.acc.writes();
        s.stop = info.flags.0 & STOP != 0 || matches!(info.opcode, Opcode::Debugger);
        let mut k = 0;
        while k < info.operands.len() {
            let bit = 1 << k;
            // (it reads, it writes, a list, the length)
            let (r, w, list, len) = match info.operands[k].kind {
                OperandKind::Reg => (bit, 0, 0, 1),
                OperandKind::RegOut => (0, bit, 0, 1),
                OperandKind::RegInOut => (bit, bit, 0, 1),
                OperandKind::RegList => (bit, 0, bit, 0),
                OperandKind::RegPair => (bit, 0, bit, 2),
                OperandKind::RegOutList => (0, bit, bit, 0),
                OperandKind::RegOutPair => (0, bit, bit, 2),
                OperandKind::RegOutTriple => (0, bit, bit, 3),
                OperandKind::JumpFwd | OperandKind::JumpBack => {
                    assert!(k == 0);
                    s.label = true;
                    (0, 0, 0, 0)
                }
                OperandKind::RegCount
                | OperandKind::Imm
                | OperandKind::UImm
                | OperandKind::Const
                | OperandKind::Slot
                | OperandKind::CtxSlot
                | OperandKind::CtxDepth
                | OperandKind::Flag8
                | OperandKind::Flag16
                | OperandKind::Runtime
                | OperandKind::TypeOfLiteral => (0, 0, 0, 0),
            };
            s.reads |= r;
            s.writes |= w;
            s.lists |= list;
            s.len[k] = len;
            k += 1;
        }
        op += 1;
    }
    t
};

impl Shape {
    #[inline(always)]
    fn of(op: Opcode) -> &'static Self {
        &SHAPES[op as usize]
    }

    /// The number of registers that operand `k` names.
    #[inline(always)]
    fn len(&self, words: &Words, k: usize) -> u32 {
        match self.len[k] {
            0 => words[k + 1],
            n => u32::from(n),
        }
    }
}

/// The operand numbers in `mask`, in order.
#[inline(always)]
fn bits(mut mask: u8) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        (mask != 0).then(|| {
            let k = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            k
        })
    })
}

/// One recorded builder call, in program order.
#[derive(Clone, Copy, Debug)]
enum Ev {
    /// An instruction. `throw` is the default position of a throw at it, or [`NO_THROW`]
    /// ([`Emitter::set_throw_position`]).
    Insn {
        op: Opcode,
        throw: u32,
        words: Words,
    },
    Bind(Label),
    Stmt(u32),
    Expr(u32),
    /// Locals `first..first + count` are allocated.
    Alloc {
        first: u32,
        count: u32,
    },
    /// Every local from this index up is free.
    Release(u32),
}

/// An event and its number in the calls of BytecodeGen. A call that sets the throw default has a
/// number too, but no event of its own: its value is in the next `Insn` ([`Replay::dead`] counts
/// its scan window in these numbers).
#[derive(Clone, Copy, Debug)]
struct Event {
    number: u32,
    ev: Ev,
}

/// "No throw default" in [`Ev::Insn`]. No source offset has this value: a text has less than
/// 4 GiB, and an expression starts before its end.
const NO_THROW: u32 = u32::MAX;

/// Label facts ([`Record::labels`]). A jump, a jump table or a handler target uses the label (O6).
const USED: u8 = 1;
/// A handler range starts at the label.
const START: u8 = 2;
/// A handler range ends at the label.
const END: u8 = 4;

#[derive(Clone, Copy, Debug)]
struct Handler {
    start: Label,
    end: Label,
    target: Label,
    context: Register,
    kind: HandlerKind,
}

/// A register allocation state (the [`RegisterMark`] of the builder and the local count).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mark {
    inner: RegisterMark,
    top: u32,
}

/// The register optimizer mode. The front end uses [`DEFAULT`]; [`Mode::Plain`] is the guard
/// reference, and the other modes are test only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The optimizer is off (the reference of the H24 R4 guard).
    Plain,
    /// Test only (T1 reference): the optimizer with the rules before M11-P0 (the m10-p5
    /// output): every load from a binding register is emitted, and no statement is carried.
    #[cfg(test)]
    Arm0,
    /// Test only: arm 0, and a dead `Ldar` from the receiver or a binding at a statement start
    /// is left out (O2, O9, O12).
    #[cfg(test)]
    Arm1,
    /// Arm 1, and each dead `Ldar` from a binding is left out (O2): the merged mode.
    Arm2,
    /// Test only (T3): arm 1 with one rule broken on purpose (`1..=6`: the mutants a-f of the
    /// design, section 3.3; `7`: the O12 throw default is not used; `8`: a 2-entry jump table
    /// gets its labels in the wrong order; `9`: the arm-2 elision rule). `10` is arm 2 with one
    /// rule broken: an owed `Ldar` is not emitted before a `Star` or `Mov` that the replay
    /// makes (O2). `11..=20` are arm 2 with rule O13 (family 2; `20`: family 1) and one rule
    /// broken (the T2 mutants of STAR-DST): `11` B2 is not tested; `12`, `13` B2 is not tested
    /// at a handler-range start or end label; `14` B3 is not tested; `15`, `16` B4 is not
    /// tested for the load or for `dst`; `17` a carried statement position (O9) is forced onto
    /// each `Star` from the accumulator (B3 keeps the pair); `18` the fuse comes before the
    /// owed `Ldar` (O2);
    /// `19` the fused instruction stores to another register; `20` the family mask is not
    /// used (family 1 fuses a context load).
    #[cfg(test)]
    Mutant(u8),
    /// Test only (STAR-DST T1): arm 2 with rule O13 for the family `0..=2` (0: no fuse: the
    /// reference of T1).
    #[cfg(test)]
    Fuse(u8),
}

/// The mode of the front end: the merged LDAR-ELIDE mode (arm 2, M11-P0, DL
/// M11-P0-LDAR-VERDICT) with rule O13 for family 2, the STAR-DST set (`GetNamedProperty`,
/// `LdaCurrentContextSlot` and `LdaContextSlot`; M11-P3, DL M11-P3-L16-VERDICT).
pub(crate) const DEFAULT: Mode = Mode::Arm2;

/// The function builder of BytecodeGen: the [`FunctionBuilder`] API, with the register
/// optimizer between BytecodeGen and the builder.
#[derive(Debug)]
pub(crate) struct Emitter {
    b: FunctionBuilder,
    mode: Mode,
    /// Named locals `r0..named` (bindings, G1). Temporaries follow.
    named: u32,
    s: Box<Scratch>,
    /// The number of the next event ([`Event`]).
    number: u32,
    /// The throw default of the next instruction, or [`NO_THROW`].
    throw: u32,
    /// Added to each source offset ([`Emitter::set_base`]).
    base: u32,
    instructions: u32,
    /// Locals allocated now.
    top: u32,
    /// No instruction yet since the last statement position.
    statement_open: bool,
    labels: usize,
}

/// The buffers of the emitter and its replay. The functions of a unit use the same ones, one
/// after the other (`UnitCtx::scratch`), so a function allocates none of them. The units of a
/// thread do the same, those of one function too (`one.rs`).
#[derive(Debug, Default)]
pub(crate) struct Scratch {
    /// `None` while a function builder has it.
    builder: Option<Box<BuilderScratch>>,
    generator: GenScratch,
    rec: Record,
    work: Work,
    known: Known,
    /// True after [`Scratch::give_back`] released per-function scratch until the next emitter starts.
    function_released: bool,
    /// Of the unit, not of a function.
    pub(crate) tables: super::UnitTables,
}

thread_local! {
    /// The buffers of the last unit on this thread.
    static KEPT: Cell<Option<Box<Scratch>>> = const { Cell::new(None) };
}
/// A thread keeps buffers with room for at most this many events of 32 bytes; individual
/// pool-backed vectors (`>= 256 KiB`) go back to the pool via `release_pool` so idle threads pin
/// no pool blocks.
const EVENTS_KEPT: usize = 1 << 14;

impl Scratch {
    /// The buffers that [`Scratch::keep`] left on this thread, or new ones.
    pub(crate) fn kept() -> Box<Self> {
        KEPT.take().unwrap_or_default()
    }

    /// Keeps the small buffers (`< 256 KiB`) for the next unit on this thread; returns any
    /// pool-backed buffer (`>= 256 KiB`) to the pool immediately so idle threads pin none.
    pub(crate) fn keep(mut self: Box<Self>) {
        if let Some(builder) = &mut self.builder {
            builder.release_pool();
        }
        if !self.function_released {
            self.release_function_pool();
        }
        self.tables.release_pool();
        let builder = self.builder.as_ref().map_or(0, |b| b.capacity());
        let extra = (self.tables.capacity() + self.known.capacity_bytes()) / size_of::<Event>();
        if builder.max(extra) <= EVENTS_KEPT {
            KEPT.set(Some(self));
        }
    }

    fn release_function_pool(&mut self) {
        self.generator.release_pool();
        self.rec.release_pool();
        self.work.release_pool();
        self.known.release_large();
        self.function_released = true;
    }

    /// The buffers for the functions of `unit`: they share its strings.
    pub(crate) fn for_unit(mut self: Box<Self>, unit: &mut UnitBuilder) -> Box<Self> {
        self.builder = Some(unit.take_scratch());
        self
    }

    /// The buffers for a new unit builder.
    pub(crate) fn take_builder(&mut self) -> Box<BuilderScratch> {
        self.builder.take().unwrap_or_default()
    }

    /// Keeps the buffers of a finished unit.
    pub(crate) fn keep_builder(&mut self, builder: Option<Box<BuilderScratch>>) {
        self.builder = builder;
    }

    /// After the last function: the unit gets its strings. Pool-backed function buffers go back to
    /// the pool now and not in [`Scratch::keep`], so the end of the unit (`Kept`) works in their
    /// warm pages.
    pub(crate) fn give_back(&mut self, unit: &mut UnitBuilder) {
        unit.give_scratch(self.take_builder());
        self.release_function_pool();
    }

    /// The string `id` of the unit.
    pub(crate) fn text(&self, id: TextId) -> Option<&UnitString> {
        self.builder.as_ref().map(|b| b.text(id))
    }
}

/// The buffers of the function generator (`func.rs`).
#[derive(Debug, Default)]
pub(crate) struct GenScratch {
    pub(super) contexts: Vec<super::func::Pushed>,
    pub(super) spans: Vec<u32>,
    pub(super) global_slots: IdMap,
}

impl GenScratch {
    fn release_pool(&mut self) {
        release_host(&mut self.contexts);
        release_host(&mut self.spans);
        self.global_slots.release_pool();
    }
}

/// What the emitter records.
#[derive(Debug)]
struct Record {
    events: PVec<Event>,
    /// Per label ([`Label::index`]): [`USED`], [`START`] and [`END`].
    labels: PVec<u8>,
    handlers: Vec<Handler>,
    /// Keys of the parameters and the receiver that an instruction writes (O4; a key may repeat).
    written: Vec<u32>,
    /// One more than the highest local and parameter that an operand names.
    locals: u32,
    params: u32,
    /// An instruction got a register list of a wrong length (a BytecodeGen bug).
    bad_list: Option<Opcode>,
}

impl Default for Record {
    fn default() -> Self {
        Self {
            events: pvec(),
            labels: pvec(),
            handlers: Vec::new(),
            written: Vec::new(),
            locals: 0,
            params: 0,
            bad_list: None,
        }
    }
}

impl Record {
    fn clear(&mut self) {
        self.events.clear();
        self.labels.clear();
        self.handlers.clear();
        self.written.clear();
        self.locals = 0;
        self.params = 0;
        self.bad_list = None;
    }

    fn release_pool(&mut self) {
        release_pool(&mut self.events);
        release_pool(&mut self.labels);
        release_host(&mut self.handlers);
        release_host(&mut self.written);
        self.locals = 0;
        self.params = 0;
        self.bad_list = None;
    }

    /// Adds a fact of the label with the index `i`.
    fn mark_label(&mut self, i: usize, bit: u8) {
        if i >= self.labels.len() {
            self.labels.resize(i + 1, 0);
        }
        self.labels[i] |= bit;
    }
}

impl Emitter {
    /// A builder for a function with `named` named locals, which it allocates.
    #[cfg(test)]
    pub(crate) fn new(meta: FunctionMeta, named: u32, mode: Mode) -> Self {
        Self::with_scratch(meta, named, mode, Box::default())
    }

    /// As `Emitter::new`, with the buffers of an earlier emitter ([`Emitter::finish_scratch`]).
    pub(crate) fn with_scratch(
        meta: FunctionMeta,
        named: u32,
        mode: Mode,
        mut s: Box<Scratch>,
    ) -> Self {
        s.rec.clear();
        s.known.clear();
        s.function_released = false;
        let mut e = Self {
            b: FunctionBuilder::with_scratch(meta, s.builder.take().unwrap_or_default()),
            mode,
            named,
            s,
            number: 0,
            throw: NO_THROW,
            base: 0,
            instructions: 0,
            top: 0,
            statement_open: false,
            labels: 0,
        };
        if named > 0 {
            e.new_register_list(named);
        }
        e
    }

    /// The offsets of the three position calls count from `base` (`UnitCtx::base`).
    pub(crate) fn set_base(&mut self, base: u32) {
        self.base = base;
    }

    /// Pre-reserves room in the event buffer for a large function.
    pub(crate) fn reserve_events(&mut self, count: usize) {
        if self.mode != Mode::Plain {
            pvec_reserve(&mut self.s.rec.events, count);
        }
    }

    /// Pre-reserves underlying `FunctionBuilder` scratch buffers for a large function.
    pub(crate) fn reserve_function(
        &mut self,
        code: usize,
        constants: usize,
        positions: usize,
        feedback: usize,
        const_index: usize,
    ) {
        self.b
            .reserve_scratch(code, constants, positions, feedback, const_index);
    }

    /// The buffers for the generator of this function, empty.
    pub(crate) fn take_generator(&mut self) -> GenScratch {
        let mut g = std::mem::take(&mut self.s.generator);
        g.contexts.clear();
        g.spans.clear();
        g.global_slots.clear();
        g
    }

    /// Gives [`Self::take_generator`] back.
    pub(crate) fn give_generator(&mut self, g: GenScratch) {
        self.s.generator = g;
    }

    fn event(&mut self, ev: Ev) {
        let number = self.number;
        self.number += 1;
        self.s.rec.events.push(Event { number, ev });
    }

    /// See [`FunctionBuilder::set_mapped_parameters`].
    pub(crate) fn set_mapped_parameters(&mut self, scope: ScopeId, slots: &[Option<u32>]) {
        self.b.set_mapped_parameters_slice(scope, slots);
    }

    // ---- Registers ----

    /// Allocates the next local register.
    pub(crate) fn new_register(&mut self) -> Register {
        self.new_register_list(1).first()
    }

    /// Allocates `count` consecutive local registers.
    pub(crate) fn new_register_list(&mut self, count: u32) -> RegisterList {
        let before = self.b.register_mark();
        let list = self.b.new_register_list(count);
        // On a limit error the builder allocates nothing (its `finish` fails).
        if count > 0 && self.b.register_mark() != before {
            let first = list.first().local_index().unwrap_or(0);
            self.event(Ev::Alloc { first, count });
            self.top = first + count;
        }
        list
    }

    /// The current allocation state.
    pub(crate) fn register_mark(&self) -> Mark {
        Mark {
            inner: self.b.register_mark(),
            top: self.top,
        }
    }

    /// Frees every register allocated after `mark`.
    pub(crate) fn release_registers(&mut self, mark: Mark) {
        self.b.release_registers(mark.inner);
        if mark.top <= self.top {
            self.event(Ev::Release(mark.top));
            self.top = mark.top;
        }
    }

    // ---- Constants and feedback (no code; passed through) ----

    pub(crate) fn number_constant(&mut self, v: f64) -> ConstIndex {
        self.b.number_constant(v)
    }

    /// The id of a string of the generator ([`FunctionBuilder::string_id`]).
    pub(crate) fn string_id(&mut self, s: UnitString) -> TextId {
        self.b.string_id(s)
    }

    /// The id of a text of the source ([`FunctionBuilder::text_id`]).
    pub(crate) fn text_id(&mut self, s: &str) -> TextId {
        self.b.text_id(s)
    }

    /// The string `id`.
    pub(crate) fn text(&self, id: TextId) -> &UnitString {
        self.b.text(id)
    }

    pub(crate) fn id_constant(&mut self, id: TextId) -> ConstIndex {
        self.b.id_constant(id)
    }

    /// See [`FunctionBuilder::known_constant`].
    pub(crate) fn known_constant(&self, id: TextId) -> Option<ConstIndex> {
        self.b.known_constant(id)
    }

    /// See [`FunctionBuilder::computed_element`].
    pub(crate) fn computed_element(&self, k: ConstIndex, i: usize) -> bool {
        self.b.computed_element(k, i)
    }

    /// See [`FunctionBuilder::computed_property`].
    pub(crate) fn computed_property(&self, k: ConstIndex, i: usize) -> Option<TextId> {
        self.b.computed_property(k, i)
    }

    /// See [`FunctionBuilder::set_name`].
    pub(crate) fn set_name(&mut self, id: TextId) {
        self.b.set_name(id);
    }

    pub(crate) fn text_constant(&mut self, s: &str) -> ConstIndex {
        self.b.text_constant(s)
    }

    pub(crate) fn bigint_constant(&mut self, v: BigIntConst) -> ConstIndex {
        self.b.bigint_constant(v)
    }

    pub(crate) fn function_constant(&mut self, id: FunctionId) -> ConstIndex {
        self.b.function_constant(id)
    }

    pub(crate) fn scope_constant(&mut self, id: ScopeId) -> ConstIndex {
        self.b.scope_constant(id)
    }

    pub(crate) fn oddball_constant(&mut self, v: Oddball) -> ConstIndex {
        self.b.oddball_constant(v)
    }

    pub(crate) fn array_boilerplate(&mut self, elements: &[Option<ConstIndex>]) -> ConstIndex {
        self.b.array_boilerplate_slice(elements)
    }

    pub(crate) fn object_boilerplate(
        &mut self,
        properties: &[(ConstIndex, Option<ConstIndex>)],
    ) -> ConstIndex {
        self.b.object_boilerplate_slice(properties)
    }

    pub(crate) fn template_object(
        &mut self,
        strings: impl IntoIterator<Item = (UnitString, Option<UnitString>)>,
    ) -> ConstIndex {
        self.b.template_object_iter(strings)
    }

    /// A jump table; a switch uses each of its labels.
    pub(crate) fn jump_table(&mut self, len: u32) -> (ConstIndex, Vec<Label>) {
        let (k, labels) = self.b.jump_table(len);
        for &l in &labels {
            self.s.rec.mark_label(l.index(), USED);
            self.labels = l.index() + 1;
            self.s.known.jump(l);
        }
        #[cfg(test)]
        let labels = if self.mode == Mode::Mutant(8) && len == 2 {
            vec![labels[1], labels[0]]
        } else {
            labels
        };
        (k, labels)
    }

    pub(crate) fn feedback_slot(&mut self, kind: FeedbackSlotKind) -> FeedbackSlot {
        self.b.feedback_slot(kind)
    }

    // ---- Labels, handlers, positions (recorded) ----

    pub(crate) fn new_label(&mut self) -> Label {
        let label = self.b.new_label();
        self.labels = label.index() + 1;
        label
    }

    /// Binds `label` to the next instruction (see [`FunctionBuilder::bind`]). Each jump to it
    /// is made already (but a `JumpLoop`), and so is the handler or the jump table with it.
    pub(crate) fn bind(&mut self, label: Label) {
        self.s.known.bind(label);
        self.event(Ev::Bind(label));
    }

    /// [`Self::bind`] for the place where a suspended frame goes on: only the code before the
    /// suspend point leads there (`known.rs` K5).
    pub(crate) fn bind_resume(&mut self, label: Label) {
        self.event(Ev::Bind(label));
    }

    /// Whether `binding` (a `BindingId`) is surely initialized here (`known.rs`).
    pub(crate) fn known(&self, binding: u32) -> bool {
        self.s.known.has(binding)
    }

    /// `binding` is initialized from here on: its hole check has passed.
    pub(crate) fn set_known(&mut self, binding: u32) {
        self.s.known.add(binding, self.labels);
    }

    /// A new label bound to the next instruction.
    pub(crate) fn bound_label(&mut self) -> Label {
        let l = self.new_label();
        self.bind(l);
        l
    }

    /// See [`FunctionBuilder::add_handler`]. A range with no instruction after the optimizer
    /// gets no table entry (no instruction in it can throw).
    pub(crate) fn add_handler(
        &mut self,
        start: Label,
        end: Label,
        target: Label,
        context: Register,
        kind: HandlerKind,
    ) {
        self.s.known.handler(start, target);
        let rec = &mut self.s.rec;
        rec.mark_label(start.index(), START);
        rec.mark_label(end.index(), END);
        rec.mark_label(target.index(), USED);
        rec.handlers.push(Handler {
            start,
            end,
            target,
            context,
            kind,
        });
    }

    pub(crate) fn set_statement_position(&mut self, offset: u32) {
        self.statement_open = true;
        self.event(Ev::Stmt(offset.wrapping_add(self.base)));
    }

    pub(crate) fn set_expression_position(&mut self, offset: u32) {
        self.event(Ev::Expr(offset.wrapping_add(self.base)));
    }

    pub(crate) fn set_throw_position(&mut self, offset: Option<u32>) {
        self.number += 1;
        self.throw = offset.map_or(NO_THROW, |at| at.wrapping_add(self.base));
    }

    /// The next instruction takes a statement position, and with it the source offset of the
    /// statement: an expression position before it is lost.
    pub(crate) fn at_statement_start(&self) -> bool {
        self.statement_open
    }

    /// Instructions recorded so far (before the optimizer).
    pub(crate) fn instruction_count(&self) -> u32 {
        self.instructions
    }

    /// Records an instruction with the operands `args`, all that `op` has.
    #[inline(always)]
    fn typed<const N: usize>(&mut self, op: Opcode, args: [Arg; N]) {
        let mut words = [0; MAX_OPERANDS];
        let mut good = true;
        for (k, a) in args.iter().enumerate() {
            words[k] = a.word;
            good &= match a.list {
                List::No => true,
                List::Counted(len) => k + 1 < N && args[k + 1].word == len,
                List::Fixed(len, want) => len == want,
            };
        }
        if !good {
            self.s.rec.bad_list = Some(op);
        }
        let [a, b, c, d, e] = words;
        self.push(op, a, b, c, d, e);
    }

    /// The words are arguments of their own: they stay in registers. A copy of an array that the
    /// caller has just filled would wait for the stores.
    fn push(&mut self, op: Opcode, a: u32, b: u32, c: u32, d: u32, e: u32) {
        let words: Words = [a, b, c, d, e];
        let rec = &mut self.s.rec;
        let shape = Shape::of(op);
        for k in bits(shape.reads | shape.writes) {
            let r = Register::from_operand(words[k] as i32);
            if let Some(i) = r.local_index() {
                rec.locals = rec.locals.max(i + shape.len(&words, k));
            } else {
                rec.outer_register(r, shape.writes >> k & 1 != 0);
            }
        }
        if shape.label {
            rec.mark_label(words[0] as usize, USED);
            if op != Opcode::JumpLoop {
                self.s.known.jump_to(words[0] as usize);
            }
        }
        self.event(Ev::Insn {
            op,
            throw: self.throw,
            words: [a, b, c, d, e],
        });
        self.instructions += 1;
        self.statement_open = false;
    }

    // ---- Finish ----

    /// [`Emitter::finish_scratch`] without the buffers: the code has its own strings.
    #[cfg(test)]
    pub(crate) fn finish(self) -> Result<FunctionCode, CodegenError> {
        let (code, s) = self.finish_scratch();
        code.map(|code| code.with_strings(s.builder.unwrap_or_default()))
    }

    /// Replays the events into the builder (through the optimizer when it is on), then
    /// finishes the function. The second value is the buffers, for the next function.
    ///
    /// # Errors
    ///
    /// The builder error ([`build_error`]), or an internal optimizer error (O11).
    pub(crate) fn finish_scratch(self) -> (Result<FunctionCode, CodegenError>, Box<Scratch>) {
        let Self {
            mut b,
            mode,
            named,
            mut s,
            ..
        } = self;
        let Scratch { rec, work, .. } = &mut *s;
        if let Some(op) = rec.bad_list {
            let e = format!("{op:?} with a register list of a wrong length");
            return (Err(CodegenError::Internal(e)), s);
        }
        if mode != Mode::Plain {
            let mut r = Replay::new(&mut b, named, rec, work);
            r.elide = match mode {
                Mode::Arm2 => 2,
                #[cfg(test)]
                Mode::Arm1 => 1,
                #[cfg(test)]
                Mode::Mutant(m) => {
                    r.mutant = m;
                    if matches!(m, 9 | 10) || m >= 11 { 2 } else { 1 }
                }
                #[cfg(test)]
                Mode::Fuse(_) => 2,
                _ => 0,
            };
            // Rule O13 (STAR-DST, M11-P3): the family of the fused `Star`.
            r.fuse = match mode {
                Mode::Arm2 => 2,
                #[cfg(test)]
                Mode::Fuse(f) => f,
                #[cfg(test)]
                Mode::Mutant(20) => 1,
                #[cfg(test)]
                Mode::Mutant(m) if m >= 11 => 2,
                _ => 0,
            };
            r.run();
            r.close();
            if let Some(e) = r.error {
                return (Err(CodegenError::Internal(e)), s);
            }
        } else {
            plain_replay(&mut b, rec);
        }
        for h in &rec.handlers {
            match (b.label_position(h.start), b.label_position(h.end)) {
                (Some(s), Some(e)) if s >= e => continue,
                _ => b.add_handler(h.start, h.end, h.target, h.context, h.kind),
            }
        }
        let (code, b) = b.finish_scratch();
        s.builder = Some(b);
        (code.map_err(build_error), s)
    }
}

impl Record {
    /// Operand `k` of `op` is the receiver or a parameter.
    #[cold]
    /// An operand names `r`, which is not a local. `write`: the instruction writes it.
    fn outer_register(&mut self, r: Register, write: bool) {
        let key = match r.parameter_index() {
            Some(p) => {
                self.params = self.params.max(p + 1);
                2 + p
            }
            None => RECEIVER as u32,
        };
        if write {
            self.written.push(key);
        }
    }
}

/// The replay with the optimizer off: every event as recorded.
fn plain_replay(b: &mut FunctionBuilder, rec: &Record) {
    for e in &rec.events {
        match e.ev {
            Ev::Insn { op, throw, words } => {
                b.set_throw_position(throw_default(throw));
                b.emit_words(op, &words);
            }
            Ev::Bind(l) => b.bind(l),
            Ev::Stmt(o) => b.set_statement_position(o),
            Ev::Expr(o) => b.set_expression_position(o),
            Ev::Alloc { .. } | Ev::Release(_) => {}
        }
    }
}

fn throw_default(throw: u32) -> Option<u32> {
    (throw != NO_THROW).then_some(throw)
}

// ---- Typed emitters (the FunctionBuilder names; one per emittable opcode) ----

macro_rules! regopt_operand_type {
    (Reg) => {
        Register
    };
    (RegOut) => {
        Register
    };
    (RegInOut) => {
        Register
    };
    (RegList) => {
        RegisterList
    };
    (RegOutList) => {
        RegisterList
    };
    (RegPair) => {
        RegisterList
    };
    (RegOutTriple) => {
        RegisterList
    };
    (RegOutPair) => {
        RegisterList
    };
    (RegCount) => {
        u32
    };
    (Imm) => {
        i32
    };
    (UImm) => {
        u32
    };
    (Const) => {
        ConstIndex
    };
    (Slot) => {
        FeedbackSlot
    };
    (CtxSlot) => {
        u32
    };
    (CtxDepth) => {
        u32
    };
    (JumpFwd) => {
        Label
    };
    (JumpBack) => {
        Label
    };
    (Flag8) => {
        u8
    };
    (Flag16) => {
        u16
    };
    (Runtime) => {
        RuntimeId
    };
    (TypeOfLiteral) => {
        TypeOfLiteral
    };
}

macro_rules! regopt_arg {
    (Reg, $v:ident) => {
        Arg::reg($v)
    };
    (RegOut, $v:ident) => {
        Arg::reg($v)
    };
    (RegInOut, $v:ident) => {
        Arg::reg($v)
    };
    (RegList, $v:ident) => {
        Arg::counted($v)
    };
    (RegOutList, $v:ident) => {
        Arg::counted($v)
    };
    (RegPair, $v:ident) => {
        Arg::fixed($v, 2)
    };
    (RegOutTriple, $v:ident) => {
        Arg::fixed($v, 3)
    };
    (RegOutPair, $v:ident) => {
        Arg::fixed($v, 2)
    };
    (JumpFwd, $v:ident) => {
        Arg::new($v.index() as u32)
    };
    (JumpBack, $v:ident) => {
        Arg::new($v.index() as u32)
    };
    (Const, $v:ident) => {
        Arg::new($v.0)
    };
    (Slot, $v:ident) => {
        Arg::new($v.0)
    };
    // RegCount, Imm, UImm, CtxSlot, CtxDepth, Flag8, Flag16, Runtime and TypeOfLiteral.
    ($k:ident, $v:ident) => {
        Arg::new($v as u32)
    };
}

/// Only emittable opcodes get a typed emitter (as in `ep9_bytecode`'s builder).
macro_rules! regopt_if_emittable {
    ([] $($body:tt)*) => { $($body)* };
    ([Reserved $(, $rest:ident)*] $($body:tt)*) => {};
    ([Prefix $(, $rest:ident)*] $($body:tt)*) => {};
    ([$first:ident $(, $rest:ident)*] $($body:tt)*) => {
        regopt_if_emittable!([$($rest),*] $($body)*);
    };
}

macro_rules! regopt_emitters {
    ( []
      $( $(#[$doc:meta])* $name:ident = $code:literal, $snake:ident, acc: $acc:ident,
         flags: [$($flag:ident),*],
         operands: ($($oname:ident : $okind:ident $(($oparam:tt))?),*); )*
    ) => {
        impl Emitter {
            $(
                regopt_if_emittable! { [$($flag),*]
                    // The names are the opcode names (`to_name`, `to_object`, ...).
                    #[allow(dead_code, clippy::too_many_arguments, clippy::wrong_self_convention)]
                    pub(crate) fn $snake(
                        &mut self $(, $oname: regopt_operand_type!($okind))*
                    ) -> &mut Self {
                        self.typed(Opcode::$name, [$( regopt_arg!($okind, $oname) ),*]);
                        self
                    }
                }
            )*
        }
    };
}

ep9_bytecode::for_each_opcode!(regopt_emitters []);

// ---- The replay with the optimizer ----

/// The scan window of [`Replay::dead`], in event numbers. A temporary copy of a value is almost
/// always written again or released within a few instructions.
const DEAD_SCAN: u32 = 32;

/// "No set": the register is alone in its set.
const NONE: u32 = u32::MAX;
/// Key of the accumulator.
const ACC: usize = 0;
/// Key of the receiver. Parameter `a<k>` is key `2 + k`; local `r<i>` is key `base + i`.
const RECEIVER: usize = 1;

/// The state of one key.
#[derive(Clone, Copy, Debug)]
struct Key {
    /// Its set (an index into `sets`), or [`NONE`].
    set: u32,
    /// The register holds its value now.
    mat: bool,
    /// Allocated (the accumulator, the receiver, parameters and named locals always).
    live: bool,
    /// A parameter or the receiver, and the function writes it (O4).
    written: bool,
}

/// The state of a replay that lives in the [`Scratch`] of the emitter.
#[derive(Debug)]
struct Work {
    keys: Vec<Key>,
    /// Keys that may be unmaterialized (a key may repeat; `reset` reads them).
    unmat: Vec<u32>,
    /// Sets of two or more keys, each sorted. The replay uses the first [`Replay::sets`] of them.
    /// Empty entries are free (`free`) and keep their allocations.
    sets: Vec<Vec<u32>>,
    free: Vec<u32>,
    /// Per event: the local count at the start of the innermost handler range around it
    /// (O7), or `u32::MAX`; empty when the function has no handler.
    handler_top: PVec<u32>,
    /// For `handler_tops`.
    ranges: Ranges,
    /// For `save_where`.
    todo: Vec<u32>,
}

impl Default for Work {
    fn default() -> Self {
        Self {
            keys: Vec::new(),
            unmat: Vec::new(),
            sets: Vec::new(),
            free: Vec::new(),
            handler_top: pvec(),
            ranges: Ranges::default(),
            todo: Vec::new(),
        }
    }
}

impl Work {
    fn release_pool(&mut self) {
        release_host(&mut self.keys);
        release_host(&mut self.unmat);
        release_host(&mut self.sets);
        release_host(&mut self.free);
        release_pool(&mut self.handler_top);
        self.ranges.release_pool();
        release_host(&mut self.todo);
    }
}

struct Replay<'b> {
    b: &'b mut FunctionBuilder,
    rec: &'b Record,
    w: &'b mut Work,
    /// The event that the replay is at.
    at: usize,
    named: usize,
    /// Key of `r0`.
    base: usize,
    /// Locals allocated now (the replay copy of the allocation state).
    top: usize,
    /// The number of entries of [`Work::sets`] in use (the highest number of sets so far).
    sets: usize,
    /// A set was made since the last [`Replay::free_all_sets`]. If not, every set is empty and
    /// `free` holds the low indices first.
    joined: bool,
    /// A position for the next emitted instruction of the function (builder rules).
    pending: Option<(u32, bool)>,
    /// LDAR-ELIDE arm: 2 (the merged rules O1-O12); in tests also 0 (the rules before M11-P0)
    /// or 1.
    elide: u8,
    /// O2: the register of the owed `Ldar`. It is valid while the accumulator is not
    /// materialized and is in the set of the register ([`Replay::emit_lazy`]).
    lazy: Option<usize>,
    /// O2 (arm 2): the pending expression position of the owed `Ldar`. The load takes it when
    /// it is emitted (INV-1); it is dropped with the load.
    lazy_expr: Option<u32>,
    /// O9: the carried statement position (the statement offset of an owed `Ldar`).
    carry_stmt: Option<u32>,
    /// O9: the register of the `Ldar` that took the carried statement (for the anchor).
    carry_src: usize,
    /// O12: a copy of the throw default of the builder ([`Ev::Insn`]).
    throw_pos: Option<u32>,
    /// Test only (T3): the broken rule of [`Mode::Mutant`], or 0.
    #[cfg(test)]
    mutant: u8,
    /// Rule O13 (STAR-DST, M11-P3): the family of [`FunctionBuilder::fuse_star`], or 0.
    fuse: u8,
    /// Test only (STAR-DST T2): each bound label and its instruction index.
    #[cfg(test)]
    binds: Vec<(Label, u32)>,
    error: Option<String>,
}

impl<'b> Replay<'b> {
    fn new(b: &'b mut FunctionBuilder, named: u32, rec: &'b Record, w: &'b mut Work) -> Self {
        // Key space: every register that the code names.
        let params = b.meta().parameter_count.max(rec.params) as usize;
        let locals = b.register_count().max(named).max(rec.locals) as usize;
        let base = 2 + params;
        handler_tops(rec, &mut w.ranges, &mut w.handler_top);
        let key = |live| Key {
            set: NONE,
            mat: true,
            live,
            written: false,
        };
        w.keys.clear();
        w.keys.resize(base + named as usize, key(true));
        w.keys.resize(base + locals, key(false));
        for &k in &rec.written {
            w.keys[k as usize].written = true;
        }
        w.unmat.clear();
        w.free.clear();
        Self {
            b,
            rec,
            w,
            at: 0,
            named: named as usize,
            base,
            top: named as usize,
            sets: 0,
            joined: false,
            pending: None,
            elide: 0,
            lazy: None,
            lazy_expr: None,
            carry_stmt: None,
            carry_src: ACC,
            throw_pos: None,
            #[cfg(test)]
            mutant: 0,
            fuse: 0,
            #[cfg(test)]
            binds: Vec::new(),
            error: None,
        }
    }

    fn run(&mut self) {
        let rec = self.rec;
        for (i, e) in rec.events.iter().enumerate() {
            self.at = i;
            match e.ev {
                Ev::Insn {
                    op,
                    throw,
                    ref words,
                } => match op {
                    Opcode::Ldar => self.transfer(self.key(words[0]), ACC),
                    Opcode::Star => self.transfer(ACC, self.key(words[0])),
                    Opcode::Mov => self.transfer(self.key(words[0]), self.key(words[1])),
                    _ => {
                        self.throw_pos = throw_default(throw);
                        self.b.set_throw_position(self.throw_pos);
                        self.instruction(i, op, words);
                    }
                },
                Ev::Bind(l) => {
                    let facts = rec.labels.get(l.index()).copied().unwrap_or(0);
                    if facts & USED != 0 {
                        self.flush();
                    } else if facts & (START | END) != 0 {
                        self.settle();
                    }
                    #[cfg(test)]
                    self.binds.push((l, self.b.instruction_count()));
                    self.b.bind(l);
                }
                Ev::Stmt(o) => {
                    if self.mutant(3) {
                        // T3 (c): the statement with a dead load shares the entry of the
                        // next statement (its own entry is lost).
                        self.lazy = None;
                        self.carry_stmt = None;
                    }
                    self.settle();
                    self.save_binding_copies();
                    self.pending = Some((o, true));
                }
                Ev::Expr(o) => {
                    if !matches!(self.pending, Some((_, true))) {
                        self.pending = Some((o, false));
                    }
                }
                Ev::Alloc { first, count } => {
                    let k = self.base + first as usize;
                    for x in k..k + count as usize {
                        self.w.keys[x].live = true;
                        // A new register whose old value is gone holds no value of the code
                        // (V8 `AllocateRegister`); one whose value is in its set keeps it.
                        if !self.mat(x) && self.holder(x, x, false).is_none() {
                            self.leave(x);
                            self.w.keys[x].mat = true;
                        }
                    }
                    self.top = (first + count) as usize;
                }
                Ev::Release(top) => {
                    let from = (top as usize).max(self.named);
                    if from < self.top {
                        for k in &mut self.w.keys[self.base + from..self.base + self.top] {
                            k.live = false;
                        }
                    }
                    self.top = from;
                }
            }
        }
        // O2, O9: the function end.
        self.settle();
    }

    /// After the replay: the sets are empty for the next function.
    fn close(&mut self) {
        for s in &mut self.w.sets[..self.sets] {
            s.clear();
        }
    }

    #[inline]
    fn mat(&self, k: usize) -> bool {
        self.w.keys[k].mat
    }

    #[inline]
    fn live(&self, k: usize) -> bool {
        self.w.keys[k].live
    }

    /// The set of `k`, or [`NONE`].
    #[inline]
    fn set(&self, k: usize) -> u32 {
        self.w.keys[k].set
    }

    /// Test only (T3): mutant `n` is on.
    #[allow(clippy::unused_self)]
    fn mutant(&self, n: u8) -> bool {
        #[cfg(test)]
        {
            self.mutant == n
        }
        #[cfg(not(test))]
        {
            let _ = n;
            false
        }
    }

    // ---- Keys ----

    /// The key of the register with the operand word `w`: a local is 0 and up, the receiver -1,
    /// parameter `k` is `-2 - k`.
    #[inline(always)]
    fn key(&self, w: u32) -> usize {
        let v = w as i32;
        if v >= 0 {
            self.base + v as usize
        } else {
            v.unsigned_abs() as usize
        }
    }

    /// The operand word of the register with key `k`.
    #[inline(always)]
    fn word(&self, k: usize) -> u32 {
        debug_assert_ne!(k, ACC);
        if k >= self.base {
            (k - self.base) as u32
        } else {
            (k as u32).wrapping_neg()
        }
    }

    fn reg(&self, k: usize) -> Register {
        Register::from_operand(self.word(k) as i32)
    }

    /// O1: the receiver, a parameter or a named local.
    fn observable(&self, k: usize) -> bool {
        k != ACC && k < self.base + self.named
    }

    /// O2: a parameter or a named local.
    fn binding(&self, k: usize) -> bool {
        k >= 2 && k < self.base + self.named
    }

    fn fail(&mut self, what: &str) {
        if self.error.is_none() {
            self.error = Some(format!("register optimizer: {what}"));
        }
    }

    // ---- Sets ----

    fn same(&self, a: usize, b: usize) -> bool {
        a == b || (self.set(a) != NONE && self.set(a) == self.set(b))
    }

    /// The first materialized member of `k`'s set other than `except` (and other than the
    /// accumulator if `not_acc`), in key order.
    fn holder(&self, k: usize, except: usize, not_acc: bool) -> Option<usize> {
        let ok = |m: usize| self.mat(m) && m != except && !(not_acc && m == ACC);
        match self.set(k) {
            NONE => ok(k).then_some(k),
            s => self.members(s).find(|&m| ok(m)),
        }
    }

    /// The keys of set `s`, in order.
    fn members(&self, s: u32) -> impl Iterator<Item = usize> + '_ {
        self.w.sets[s as usize].iter().map(|&m| m as usize)
    }

    fn leave(&mut self, k: usize) {
        let s = self.set(k);
        if s == NONE {
            return;
        }
        self.w.keys[k].set = NONE;
        let v = &mut self.w.sets[s as usize];
        v.retain(|&m| m != k as u32);
        if let [other] = v[..] {
            v.clear();
            self.w.keys[other as usize].set = NONE;
            self.w.free.push(s);
        }
    }

    /// Adds `k` (alone in its set) to the set of `to`.
    fn join(&mut self, k: usize, to: usize) {
        debug_assert!(self.set(k) == NONE && k != to);
        let s = match self.set(to) {
            NONE => {
                self.joined = true;
                let s = self.w.free.pop().unwrap_or_else(|| {
                    self.sets += 1;
                    if self.sets > self.w.sets.len() {
                        self.w.sets.push(Vec::new());
                    }
                    self.sets as u32 - 1
                });
                self.w.sets[s as usize].push(to as u32);
                self.w.keys[to].set = s;
                s
            }
            s => s,
        };
        let v = &mut self.w.sets[s as usize];
        let at = v.partition_point(|&m| m < k as u32);
        v.insert(at, k as u32);
        self.w.keys[k].set = s;
    }

    // ---- Code ----

    /// Emits the transfer `dst = src` (no position of its own; it takes a carried statement
    /// position, O12).
    fn emit_transfer(&mut self, src: usize, dst: usize) {
        #[cfg(test)]
        if src == ACC && self.mutant(17) && self.carry_stmt.is_none() {
            // T2 (17): a carried statement position forced onto the `Star` (B3 keeps the pair).
            self.carry_stmt = Some(0);
        }
        if dst != ACC && !self.mutant(10) {
            // O2: an emitted `Star` or `Mov` comes after the owed `Ldar` (T3 (j): mutant 10 has
            // no such emit).
            self.emit_lazy();
        }
        self.position(false, false);
        if src == ACC {
            let d = self.reg(dst);
            #[cfg(test)]
            if self.mutant_fuse(d) {
                return;
            }
            if self.fuse == 0 || !self.b.fuse_star(d, self.fuse) {
                self.emit_registers(Opcode::Star, [self.word(dst), 0]);
            }
        } else if dst == ACC {
            self.emit_registers(Opcode::Ldar, [self.word(src), 0]);
        } else {
            self.emit_registers(Opcode::Mov, [self.word(src), self.word(dst)]);
        }
    }

    fn emit_registers(&mut self, op: Opcode, [a, b]: [u32; 2]) {
        let mut words = [0; MAX_OPERANDS];
        words[0] = a;
        words[1] = b;
        self.b.emit_words(op, &words);
    }

    /// The position hook: before each instruction that the replay gives the builder. With a
    /// carried statement position: rule O12 (`own`: the instruction takes the pending expression
    /// position; `throws`: it may throw). Else an `own` instruction takes the pending position.
    fn position(&mut self, own: bool, throws: bool) {
        if let Some(o) = self.carry_stmt.take() {
            let at = match self.pending {
                _ if self.mutant(2) => o,
                Some((p, false)) if own => {
                    self.pending = None;
                    p
                }
                _ if own && throws && !self.mutant(7) => self.throw_pos.unwrap_or(o),
                _ => o,
            };
            self.b.set_statement_position(at);
        } else if own {
            self.apply_pending();
        }
    }

    /// Gives the pending position to the next instruction the builder emits.
    fn apply_pending(&mut self) {
        match self.pending.take() {
            Some((o, true)) => self.b.set_statement_position(o),
            Some((o, false)) => self.b.set_expression_position(o),
            None => {}
        }
    }

    /// O5: `k` holds its value and is about to change. If no other member of its set holds
    /// the value, the first live member gets it.
    fn save_value(&mut self, k: usize) {
        let s = self.set(k);
        if s == NONE || self.holder(k, k, false).is_some() {
            return;
        }
        let target = self
            .members(s)
            .find(|&m| m != k && (m == ACC || (self.live(m) && !self.dead(m))));
        if let Some(m) = target {
            self.emit_transfer(k, m);
            self.w.keys[m].mat = true;
        }
    }

    /// O5: no instruction from the current event on reads the value of temporary `k`: the next
    /// access to `k` in this block is a write, or `k` is released first. A jump, a switch, a
    /// terminator, a generator instruction, a label that a jump uses, or a throw into a handler
    /// that may read `k` ends the scan with "not dead"; so does the end of the scan window
    /// ([`DEAD_SCAN`] events), which keeps the compile time linear.
    fn dead(&self, k: usize) -> bool {
        if k < self.base + self.named {
            return false;
        }
        let r = (k - self.base) as u32;
        let end = self.rec.events[self.at].number + DEAD_SCAN;
        for (j, e) in self.rec.events.iter().enumerate().skip(self.at) {
            if e.number >= end {
                return false;
            }
            match e.ev {
                Ev::Insn { op, ref words, .. } => {
                    match op {
                        Opcode::Ldar if words[0] == r => return false,
                        Opcode::Star if words[0] == r => return true,
                        Opcode::Mov if words[0] == r => return false,
                        Opcode::Mov if words[1] == r => return true,
                        Opcode::Ldar | Opcode::Star | Opcode::Mov => continue,
                        _ => {}
                    }
                    let shape = Shape::of(op);
                    if shape.stop {
                        return false;
                    }
                    if shape.flags.contains(OpcodeFlags::THROWS)
                        && self
                            .w
                            .handler_top
                            .get(j)
                            .is_some_and(|&t| t != u32::MAX && r < t)
                    {
                        return false;
                    }
                    // The word of a register that is not a local is above every local. An empty
                    // list names no register.
                    let names = |k: usize| r.wrapping_sub(words[k]) < shape.len(words, k);
                    if bits(shape.reads).any(names) {
                        return false;
                    }
                    if bits(shape.writes).any(names) {
                        return true;
                    }
                }
                Ev::Bind(l)
                    if self
                        .rec
                        .labels
                        .get(l.index())
                        .is_some_and(|f| f & USED != 0) =>
                {
                    return false;
                }
                Ev::Release(top) if r >= top => return true,
                _ => {}
            }
        }
        false
    }

    /// `k` is written next: save its value for its set, then make it a set of its own.
    fn prepare_output(&mut self, k: usize) {
        if k == ACC {
            // O2: an owed `Ldar` that is not emitted now is dead.
            self.lazy = None;
        }
        if self.mat(k) {
            self.save_value(k);
        }
        self.leave(k);
        self.w.keys[k].mat = true;
    }

    /// Makes register (or the accumulator) `k` hold its value.
    fn materialize(&mut self, k: usize) {
        if k == ACC {
            // O2: an owed `Ldar` loads its own register.
            self.emit_lazy();
        }
        if self.mat(k) {
            return;
        }
        match self.holder(k, k, false) {
            Some(m) => {
                self.emit_transfer(m, k);
                self.w.keys[k].mat = true;
            }
            None => {
                let what = if k == ACC {
                    "the accumulator".to_string()
                } else {
                    self.reg(k).to_string()
                };
                let at = self.b.instruction_count();
                self.fail(&format!(
                    "a read of {what} with no value at instruction {at} (read after release?)"
                ));
            }
        }
    }

    /// O4: the register to read for operand `k` (not the accumulator).
    fn input(&mut self, k: usize) -> usize {
        if !self.mat(k) {
            if let Some(m) = self.holder(k, k, true) {
                return m;
            }
            self.materialize(k);
        }
        k
    }

    /// O4 for a call operand: a local, or a parameter or the receiver that the function
    /// never writes. A temporary `k` reads such a materialized member of its set, else it gets
    /// the value itself.
    fn call_input(&mut self, k: usize) -> usize {
        if k >= self.base && !self.mat(k) {
            let local = match self.set(k) {
                NONE => None,
                s => self
                    .members(s)
                    .find(|&m| m != k && m != ACC && self.mat(m) && !self.w.keys[m].written),
            };
            if let Some(m) = local {
                return m;
            }
            self.materialize(k);
        }
        k
    }

    /// O6: every live register holds its value; every set ends.
    fn flush(&mut self) {
        self.settle();
        if !self.joined {
            return;
        }
        for s in 0..self.sets {
            let mut members = std::mem::take(&mut self.w.sets[s]);
            if members.is_empty() {
                self.w.sets[s] = members;
                continue;
            }
            match members.iter().find(|&&m| self.mat(m as usize)) {
                Some(&h) => {
                    for &x in &members {
                        let x = x as usize;
                        if !self.mat(x) && (x == ACC || self.live(x)) {
                            self.emit_transfer(h as usize, x);
                            self.w.keys[x].mat = true;
                        }
                    }
                }
                None => {
                    if members
                        .iter()
                        .any(|&x| x as usize == ACC || self.live(x as usize))
                    {
                        self.fail("a set with live registers and no value");
                    }
                }
            }
            for &x in &members {
                self.w.keys[x as usize].set = NONE;
            }
            // Keep the allocation for the next set.
            members.clear();
            self.w.sets[s] = members;
        }
        self.free_all_sets();
    }

    /// Marks every entry of `sets` free (each is empty) and keeps the allocations. The free
    /// list gives the low indices first, as a new `sets` would.
    fn free_all_sets(&mut self) {
        self.joined = false;
        self.w.free.clear();
        self.w.free.extend((0..self.sets as u32).rev());
    }

    /// Materializes each live, unmaterialized member of a set for which `need` is true, and
    /// keeps the sets. `sets`: only the sets for which it is true.
    fn save_where(
        &mut self,
        sets: impl Fn(&Self, u32) -> bool,
        need: impl Fn(&Self, usize) -> bool,
    ) {
        if !self.joined {
            return;
        }
        let mut todo = std::mem::take(&mut self.w.todo);
        for s in 0..self.sets as u32 {
            todo.clear();
            for x in self.members(s) {
                if x != ACC && !self.mat(x) && self.live(x) && need(self, x) {
                    todo.push(x as u32);
                }
            }
            if todo.is_empty() || !sets(self, s) {
                continue;
            }
            let Some(h) = self.members(s).find(|&m| self.mat(m)) else {
                self.fail("a set with live registers and no value");
                continue;
            };
            for &x in &todo {
                self.emit_transfer(h, x as usize);
                self.w.keys[x as usize].mat = true;
            }
        }
        self.w.todo = todo;
    }

    /// O7: before a throw inside a handler range.
    fn save_for_handler(&mut self, top: u32) {
        let limit = self.base + top as usize;
        self.save_where(|_, _| true, |_, x| x < limit);
    }

    /// O8: at a statement position, temporaries that copy an observable register.
    fn save_binding_copies(&mut self) {
        self.save_where(|r, s| r.members(s).any(|m| r.observable(m)), |_, _| true);
    }

    /// O10: after a terminator.
    fn reset(&mut self) {
        self.lazy = None;
        if self.joined {
            for s in &mut self.w.sets[..self.sets] {
                for &x in s.iter() {
                    self.w.keys[x as usize].set = NONE;
                }
                s.clear();
            }
            self.free_all_sets();
        }
        let keys = &mut self.w.keys;
        self.w.unmat.retain(|&k| {
            let key = &mut keys[k as usize];
            if k as usize == ACC || key.live {
                key.mat = true;
            }
            !key.mat
        });
    }

    /// O2: emits the owed `Ldar` if the accumulator still waits for it. The load reads its own
    /// register, not another member of the set.
    fn emit_lazy(&mut self) {
        if let Some(b) = self.lazy.take()
            && !self.mutant(1)
            && !self.mat(ACC)
            && self.mat(b)
            && self.same(b, ACC)
        {
            if let Some(p) = self.lazy_expr.take() {
                // The load gets its own expression position, as in arm 0; with a carried
                // statement position, the entry takes this offset (O12).
                let next = self.pending.replace((p, false));
                self.position(true, false);
                self.pending = next;
            }
            self.emit_transfer(b, ACC);
            self.w.keys[ACC].mat = true;
        }
    }

    /// O2, O9: emits the owed `Ldar`; then, if no instruction took the carried statement
    /// position, emits the anchor `Ldar` with it.
    fn settle(&mut self) {
        self.emit_lazy();
        if self.mutant(6) {
            // T3 (f): no anchor.
            self.carry_stmt = None;
            return;
        }
        if self.carry_stmt.is_some() {
            // Nothing was emitted since the owed `Ldar`, so the accumulator is not
            // materialized: the anchor changes no value of the code. If it is, the anchor
            // would load over a live value: an internal error (also in a release build).
            if self.mat(ACC) {
                self.carry_stmt = None;
                self.fail("O9 anchor with a materialized accumulator");
                return;
            }
            let src = self.carry_src;
            self.emit_transfer(src, ACC);
        }
    }

    /// `Ldar`, `Star` or `Mov` from BytecodeGen: `dst = src`.
    fn transfer(&mut self, src: usize, dst: usize) {
        if dst == ACC && !self.same(src, ACC) {
            // O2: the accumulator gets a new value: an owed `Ldar` is dead.
            self.lazy = None;
        }
        let mut stmt = matches!(self.pending, Some((_, true)))
            || (self.mutant(4) && self.carry_stmt.is_some());
        // O2: the `Ldar` is owed (arm 1: at a statement start; arm 2: also any binding). Arm 2
        // does not owe a binding `Ldar` with an expression position: it is emitted in place, so
        // the next instruction keeps its source offset (INV-1).
        let owe = dst == ACC
            && match self.elide {
                0 => false,
                1 => stmt && (src == RECEIVER || self.binding(src)),
                _ => {
                    (self.binding(src) && !matches!(self.pending, Some((_, false))))
                        || (stmt && src == RECEIVER)
                }
            };
        // O9: the statement position of an owed `Ldar` leaves `pending`. It is carried from the
        // end of this transfer (an O5 save below comes before the statement, as today).
        let carried = match self.pending {
            Some((o, true)) if owe => {
                self.pending = None;
                stmt = false;
                Some(o)
            }
            _ => None,
        };
        if (self.binding(src) && !owe) || self.observable(dst) || stmt {
            self.real_transfer(src, dst);
            return;
        }
        // O9: the elided transfer drops its expression position. An owed `Ldar` keeps it for
        // the time it is emitted (O2 above owes no binding load with an expression position,
        // so this is a guard only).
        let expr = match self.pending {
            Some((p, false)) if owe => Some(p),
            _ => None,
        };
        self.pending = None;
        if self.mutant(5) {
            // T3 (e): the elided path clears the carry.
            self.carry_stmt = None;
        }
        if owe && self.same(src, ACC) {
            // The accumulator holds the value of the register: it waits for the `Ldar` too.
            if self.mat(ACC) {
                self.w.keys[ACC].mat = false;
                self.w.unmat.push(ACC as u32);
            }
            self.lazy = Some(src);
            self.lazy_expr = expr;
            self.carry(carried, src);
            return;
        }
        if self.same(src, dst) {
            return;
        }
        if self.mat(dst) {
            self.save_value(dst);
        }
        self.leave(dst);
        self.join(dst, src);
        if self.mat(dst) {
            self.w.keys[dst].mat = false;
            self.w.unmat.push(dst as u32);
        }
        if owe {
            // Set last: `save_value` above may emit, and an emit flushes an owed `Ldar`.
            self.lazy = Some(src);
            self.lazy_expr = expr;
            self.carry(carried, src);
        }
    }

    /// O9: starts to carry the statement position `o` of the owed `Ldar` from `src`.
    fn carry(&mut self, o: Option<u32>, src: usize) {
        if let Some(o) = o {
            debug_assert!(self.carry_stmt.is_none(), "O9: two carried statements");
            self.carry_stmt = Some(o);
            self.carry_src = src;
        }
    }

    /// An emitted transfer (O1, O2, O9). The source is any register that holds the value.
    fn real_transfer(&mut self, src: usize, dst: usize) {
        #[cfg(test)]
        if src == ACC && dst != ACC && self.mutant_owed_after(dst) {
            return;
        }
        if dst != ACC {
            // O2: an emitted `Star` or `Mov` comes after the owed `Ldar`.
            self.emit_lazy();
        }
        let from = if src == ACC {
            // `Mov holder, dst` instead of `Ldar holder; Star dst` (V8 OutputRegisterTransfer).
            match (self.mat(ACC), self.holder(ACC, ACC, true)) {
                (false, Some(h)) => h,
                _ => {
                    self.materialize(ACC);
                    ACC
                }
            }
        } else {
            self.input(src)
        };
        let holds = self.same(from, dst) && self.mat(dst);
        if !holds {
            self.prepare_output(dst);
        }
        self.position(true, false);
        self.emit_transfer(from, dst);
        if !holds {
            self.join(dst, from);
        }
    }

    /// Any other instruction (V8 `PrepareForBytecode`, then the operands).
    fn instruction(&mut self, at: usize, op: Opcode, recorded: &Words) {
        let shape = Shape::of(op);
        let flags = shape.flags;
        if shape.acc_reads || !shape.acc_writes {
            // O2: only an instruction that writes the accumulator with no read drops an owed
            // `Ldar`.
            self.emit_lazy();
        }
        if flags.contains(OpcodeFlags::JUMP)
            || flags.contains(OpcodeFlags::SWITCH)
            || matches!(
                op,
                Opcode::Debugger | Opcode::SuspendGenerator | Opcode::ResumeGenerator
            )
        {
            self.flush();
        } else if flags.contains(OpcodeFlags::THROWS) {
            let top = self.w.handler_top.get(at).copied().unwrap_or(u32::MAX);
            if top != u32::MAX {
                self.emit_lazy();
                self.save_for_handler(top);
            }
        }
        if shape.acc_reads {
            self.materialize(ACC);
        }
        if shape.acc_writes || flags.contains(OpcodeFlags::CLOBBER) {
            self.prepare_output(ACC);
        }
        let call = flags.contains(OpcodeFlags::CALL);
        let mut words = *recorded;
        for i in bits(shape.reads) {
            let k = self.key(recorded[i]);
            if (shape.lists | shape.writes) >> i & 1 != 0 {
                // A list or an in-out register: the instruction names the register itself.
                for k in k..k + shape.len(recorded, i) as usize {
                    self.materialize(k);
                }
            } else {
                let from = if call {
                    self.call_input(k)
                } else {
                    self.input(k)
                };
                words[i] = self.word(from);
            }
        }
        // The operands that the instruction writes, after every read.
        for i in bits(shape.writes) {
            let k = self.key(recorded[i]);
            for k in k..k + shape.len(recorded, i) as usize {
                self.prepare_output(k);
            }
        }
        self.position(true, flags.contains(OpcodeFlags::THROWS));
        self.b.emit_words(op, &words);
        if flags.contains(OpcodeFlags::TERMINATOR) {
            self.reset();
        }
    }
}

/// Test only (STAR-DST T2): the mutants 11-20 of rule O13 ([`Mode::Mutant`]).
#[cfg(test)]
impl Replay<'_> {
    /// Mutant 18: at an emitted `Star` from the accumulator while an `Ldar` is owed, the fuse
    /// comes first and the owed `Ldar` after it (the O2 order broken). True if it fused (the
    /// transfer is done).
    fn mutant_owed_after(&mut self, dst: usize) -> bool {
        if !self.mutant(18) || self.lazy.is_none() || self.mat(ACC) {
            return false;
        }
        let d = self.reg(dst);
        if !self.b.fuse_star(d, self.fuse) {
            return false;
        }
        self.emit_lazy();
        if !(self.same(ACC, dst) && self.mat(dst)) {
            self.prepare_output(dst);
            self.join(dst, ACC);
        }
        true
    }

    /// Mutants 11-16, 19 and 20 at the `Star` emit: true if the broken rule fused the `Star`.
    fn mutant_fuse(&mut self, d: Register) -> bool {
        let n = self.b.instruction_count();
        let here = |fact: u8| {
            self.binds.iter().any(|&(l, at)| {
                at == n
                    && self
                        .rec
                        .labels
                        .get(l.index())
                        .is_some_and(|f| f & fact != 0)
            })
        };
        let single = ep9_bytecode::OperandScale::for_signed(d.to_operand())
            == ep9_bytecode::OperandScale::Single;
        let fuse = self.fuse;
        match self.mutant {
            11 => self.b.fuse_star_relaxed(d, fuse, 1),
            12 if here(START) => self.b.fuse_star_relaxed(d, fuse, 1),
            13 if here(END) => self.b.fuse_star_relaxed(d, fuse, 1),
            14 => self.b.fuse_star_relaxed(d, fuse, 2),
            15 if single => self.b.fuse_star_relaxed(d, fuse, 4),
            16 if !single => self.b.fuse_star_relaxed(d, fuse, 4),
            19 => {
                let wrong = if d == Register::RECEIVER {
                    Register::parameter(0)
                } else {
                    Register::RECEIVER
                };
                self.b.fuse_star(wrong, fuse)
            }
            20 => self.b.fuse_star(d, 2),
            _ => false,
        }
    }
}

/// The buffers of [`handler_tops`].
#[derive(Debug)]
struct Ranges {
    /// Per label of a handler range: the event of its last `Bind` and the local count there.
    binds: PVec<Option<(u32, u32)>>,
    /// The start (`false`) and the end (`true`) of each range: its event, and the local count at
    /// the start.
    edges: PVec<(u32, bool, u32)>,
    /// The local counts of the ranges around an event.
    open: PVec<u32>,
}

impl Default for Ranges {
    fn default() -> Self {
        Self {
            binds: pvec(),
            edges: pvec(),
            open: pvec(),
        }
    }
}

impl Ranges {
    fn release_pool(&mut self) {
        release_pool(&mut self.binds);
        release_pool(&mut self.edges);
        release_pool(&mut self.open);
    }
}

/// O7: per event, the local count at the start of the innermost (largest) handler range
/// around it, or `u32::MAX`. Empty when the function has no handler.
fn handler_tops(rec: &Record, r: &mut Ranges, out: &mut PVec<u32>) {
    out.clear();
    if rec.handlers.is_empty() {
        return;
    }
    r.binds.clear();
    r.binds.resize(rec.labels.len(), None);
    let mut top = 0;
    for (i, e) in rec.events.iter().enumerate() {
        match e.ev {
            // `add_handler` marked the labels of the ranges, so each has its place.
            Ev::Bind(l) => {
                if let Some(at) = r.binds.get_mut(l.index()) {
                    *at = Some((i as u32, top));
                }
            }
            Ev::Alloc { first, count } => top = first + count,
            Ev::Release(t) => top = t,
            _ => {}
        }
    }
    r.edges.clear();
    for h in &rec.handlers {
        if let (Some((start, top)), Some((end, _))) =
            (r.binds[h.start.index()], r.binds[h.end.index()])
        {
            r.edges.push((start, false, top));
            r.edges.push((end, true, top));
        }
    }
    // The starts before the ends of the same event: an empty range covers nothing.
    r.edges.sort_unstable();
    r.open.clear();
    for &(at, end, top) in &r.edges {
        out.resize(
            at as usize,
            r.open.iter().copied().max().unwrap_or(u32::MAX),
        );
        if !end {
            r.open.push(top);
        } else if let Some(k) = r.open.iter().rposition(|&t| t == top) {
            r.open.swap_remove(k);
        }
    }
    out.resize(
        rec.events.len(),
        r.open.iter().copied().max().unwrap_or(u32::MAX),
    );
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// `handler_tops` as it was: every event looks at the ranges around it.
    fn plain_tops(events: &[Event], handlers: &[Handler], out: &mut Vec<u32>) {
        out.clear();
        if handlers.is_empty() {
            return;
        }
        // Per label: the event of its last `Bind`.
        let mut bind_at: Vec<Option<usize>> = Vec::new();
        let mut top_at: Vec<u32> = Vec::with_capacity(events.len());
        let mut top = 0;
        for (i, e) in events.iter().enumerate() {
            match e.ev {
                Ev::Bind(l) => {
                    if l.index() >= bind_at.len() {
                        bind_at.resize(l.index() + 1, None);
                    }
                    bind_at[l.index()] = Some(i);
                }
                Ev::Alloc { first, count } => top = first + count,
                Ev::Release(t) => top = t,
                _ => {}
            }
            top_at.push(top);
        }
        let bound = |l: Label| bind_at.get(l.index()).copied().flatten();
        // (event index, top) of each range start and end, sorted by index.
        let mut starts: Vec<(usize, u32)> = Vec::new();
        let mut ends: Vec<(usize, u32)> = Vec::new();
        for h in handlers {
            if let (Some(s), Some(e)) = (bound(h.start), bound(h.end)) {
                starts.push((s, top_at[s]));
                ends.push((e, top_at[s]));
            }
        }
        starts.sort_unstable();
        ends.sort_unstable();
        let mut open: BTreeMap<u32, usize> = BTreeMap::new();
        let (mut si, mut ei) = (0, 0);
        out.resize(events.len(), u32::MAX);
        for (i, slot) in out.iter_mut().enumerate() {
            while si < starts.len() && starts[si].0 <= i {
                *open.entry(starts[si].1).or_insert(0) += 1;
                si += 1;
            }
            while ei < ends.len() && ends[ei].0 <= i {
                if let Some(c) = open.get_mut(&ends[ei].1) {
                    *c -= 1;
                    if *c == 0 {
                        open.remove(&ends[ei].1);
                    }
                }
                ei += 1;
            }
            if let Some((&t, _)) = open.last_key_value() {
                *slot = t;
            }
        }
    }

    /// Random ranges, nested, side by side and empty, in functions with random allocations; the
    /// buffers go from one function to the next.
    #[test]
    fn handler_tops_are_those_of_the_ranges() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = move |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % u64::from(n)) as u32
        };
        let meta = FunctionMeta::entry(ep9_bytecode::CodeKind::Script, false, 0);
        let (mut r, mut tops, mut old) = (Ranges::default(), pvec(), Vec::new());
        let mut covered = 0;
        for _ in 0..2_000 {
            let mut e = Emitter::new(meta.clone(), random(3), Mode::Plain);
            let mut open: Vec<(Label, Mark)> = Vec::new();
            for _ in 0..random(60) {
                match random(8) {
                    0 | 1 => {
                        let start = e.new_label();
                        let mark = e.register_mark();
                        e.bind(start);
                        open.push((start, mark));
                    }
                    2 | 3 => {
                        if let Some((start, mark)) = open.pop() {
                            let (end, target) = (e.new_label(), e.new_label());
                            e.bind(end);
                            e.release_registers(mark);
                            let context = Register::from_operand(0);
                            e.add_handler(start, end, target, context, HandlerKind::Caught);
                            e.bind(target);
                        }
                    }
                    4 | 5 => {
                        e.new_register_list(random(4));
                    }
                    6 => {
                        e.bound_label();
                    }
                    _ => e.set_statement_position(0),
                }
            }
            let rec = &e.s.rec;
            handler_tops(rec, &mut r, &mut tops);
            plain_tops(&rec.events, &rec.handlers, &mut old);
            assert_eq!(tops, old, "{rec:?}");
            covered += tops.iter().filter(|&&t| t != u32::MAX).count();
        }
        assert!(covered > 1_000, "{covered}");
    }

    /// The room for events and for the builder that a thread keeps after a unit of `text`.
    fn room_after(text: String) -> (usize, usize) {
        // The compile runs inline in this job, so its buffers are those of the worker.
        let job = move || {
            crate::compile_script(&text, crate::Strictness::Sloppy).unwrap();
            let kept = Scratch::kept();
            let builder = kept.builder.as_ref().map_or(0, |b| b.capacity());
            let room = (kept.rec.events.capacity(), builder);
            kept.keep();
            room
        };
        crate::worker::run(crate::stack::WORKER_STACK_BYTES, job).unwrap()
    }

    /// A thread keeps the buffers of a small unit, and no large ones.
    #[test]
    fn a_thread_keeps_no_large_buffers() {
        let (events, builder) = room_after("f(1, 'a');".to_owned());
        assert!(events > 0 && builder > 0, "{events} {builder}");
        // Many events; and many strings with few events.
        let calls = format!("function f(a) {{ {} }}", "a.b(1);".repeat(8_000));
        let names: Vec<String> = (0..20_000).map(|i| format!("a{i}")).collect();
        for text in [calls, format!("var {};", names.join(","))] {
            let (events, builder) = room_after(text);
            assert!(
                events <= EVENTS_KEPT && builder <= EVENTS_KEPT,
                "{events} {builder}"
            );
        }
        // Pool-backed tables (`>= 64 KiB`) return to the pool; small ones stay warm.
        for (room, stays) in [(POOL_UNIT - 1, true), (POOL_UNIT, false)] {
            KEPT.set(None);
            let mut scratch = Box::<Scratch>::default();
            scratch.tables = crate::bytecodegen::UnitTables::with_room(room);
            scratch.keep();
            let kept = KEPT.take().expect("small scratch kept");
            assert_eq!(kept.tables.capacity() >= room, stays, "{room}");
        }

        // Oversized `Known` hole-check tables are dropped before caching `Scratch` in TLS.
        KEPT.set(None);
        let mut scratch = Box::<Scratch>::default();
        scratch.known.add(0, 20_000);
        assert!(scratch.known.capacity_bytes() >= 64 << 10);
        scratch.keep();
        let kept = KEPT.take().expect("small scratch kept after known release");
        assert_eq!(kept.known.capacity_bytes(), 0);

        // Branch-heavy function triggering jump relaxation (`BuilderScratch::growth`) must not
        // leave megabytes of host-backed scratch cached in TLS.
        let branches = format!(
            "function f(a) {{ var s = 0; if (a) {{ {} }} return s; }}",
            "if (a) s += 1; ".repeat(4_000)
        );
        let (events, builder) = room_after(branches);
        assert!(
            events <= EVENTS_KEPT && builder <= EVENTS_KEPT,
            "branches kept: {events} {builder}"
        );

        // Many empty statements and large import-only modules must trigger zero speculative
        // codegen reservation (even when padded to >128 source bytes per statement).
        let empty = ";".repeat(100_000);
        crate::with_front_end(
            &empty,
            crate::SourceOpts::script(crate::Strictness::Sloppy),
            |fe| {
                assert_eq!(
                    crate::bytecodegen::speculative_stmt_count(
                        &fe.program.body,
                        0,
                        fe.source.len()
                    ),
                    (0, 0)
                );
                Ok(())
            },
        )
        .expect("empty statements parse");

        let imports = format!("import 'a';{}\n", " ".repeat(140)).repeat(2_000);
        crate::with_front_end(&imports, crate::SourceOpts::module(), |fe| {
            assert_eq!(
                crate::bytecodegen::speculative_stmt_count(&fe.program.body, 0, fe.source.len()),
                (0, 0)
            );
            Ok(())
        })
        .expect("import-only module parses");
    }

    /// Pool-backed buffers (`>= 64 KiB`) are gone before the unit is finished; small ones stay.
    #[test]
    fn large_buffers_are_freed_before_the_unit_is_finished() {
        let opts = ep9_bytecode::UnitOptions {
            code_kind: ep9_bytecode::CodeKind::Script,
            strict: false,
            typescript: None,
            engine_build_id: [0; 16],
            embed_source: true,
        };
        let mut unit = UnitBuilder::new("", opts);
        let mut scratch = Box::<Scratch>::default().for_unit(&mut unit);
        let small_ev = POOL_UNIT / size_of::<Event>() - 1;
        let small_ht = POOL_UNIT / size_of::<u32>() - 1;
        scratch.rec.events.reserve_exact(small_ev);
        scratch.work.handler_top.reserve_exact(small_ht);
        scratch.give_back(&mut unit);
        assert!(scratch.rec.events.capacity() >= small_ev);
        assert!(scratch.work.handler_top.capacity() >= small_ht);

        let mut unit = UnitBuilder::new("", opts);
        let mut scratch = Box::<Scratch>::default().for_unit(&mut unit);
        scratch.rec.events.reserve_exact(small_ev + 1);
        scratch
            .work
            .handler_top
            .reserve_exact(POOL_UNIT / size_of::<u32>());
        scratch.give_back(&mut unit);
        assert_eq!(scratch.rec.events.capacity(), 0);
        assert_eq!(scratch.work.handler_top.capacity(), 0);
    }
}

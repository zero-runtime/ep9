//! The input of [`crate::compile`]: one function, its facts, the VM layout as plain numbers, and
//! the reasons to say no.
//!
//! ```text
//!  bytecode, handlers, constants, slot kinds ──┐
//!  FactSnapshot, exited slots ─────────────────┤
//!  arch, control, target, lowering, guards ────┼──> CompileRequest ──> compile() ──> Product
//!  OptLayout (VM facts, each with its source) ─┤                               └──> Refusal
//!  TestControls ───────────────────────────────┘
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | Q1 | A request is a value: it holds no VM type, no address and no closure. The same request gives the same bytes |
//! | Q2 | Each number of [`OptLayout`] has a name in the VM ([`OptLayout::sources`]). A test finds each name in the VM source; no number of the VM is written in this crate |
//! | Q3 | A refusal is a value ([`Refusal`]) with a cause number. The function stays in its lower tier. No part of the crate panics on a verified function |

use ep9_bytecode::{Constant, FeedbackSlotKind, Handler};
use ep9_facts::{FactSnapshot, FactSource};
use ep9_masm::Arch;

use crate::ir::{FloatCall, Ty};

/// The control form of the code: the two forms of T1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Control {
    /// Form N: `extern "C" (cx, fp) -> acc` (x86-64: the `sysv64` ABI on every OS).
    Nested,
    /// Form T: the T0 handler arguments `(cx, pc, fp, acc)`, entered and left by jumps.
    Threaded,
}

/// Where the code goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    /// The code space of one isolate.
    Jit,
    /// A unit. The data register is the FEEDBACK cell of the function, as in the JIT, so no word of the unit
    /// data is read and `slot` is 0.
    Unit {
        /// The word index in the unit data; not read.
        slot: u32,
    },
}

/// How the graph becomes code. The numbers are those of the function-table variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Lowering {
    /// Run-local ids may be in the code.
    Jit = 0,
    /// Unit text for a build that also has the JIT.
    Hybrid = 1,
    /// Unit text for a build with no JIT.
    Jitless = 2,
}

/// What the code does when a check fails (H32).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Policy {
    /// Leave to T0 through the deopt entry. The value after the check is narrowed.
    Deopt,
    /// Branch to the generic form of the instruction and join. The value is not narrowed.
    SlowPath,
    /// No check at all: the generic form.
    Generic,
}

/// One column of the H32 table, as data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GuardTable {
    /// The policy of a fact from this run.
    pub runtime: Policy,
    /// The policy of a fact from a profile file.
    pub profiled: Policy,
    /// The policy of a fact from a type hint.
    pub hinted: Policy,
    /// Speculation exits of one site before its slot counts as exited.
    pub site_budget: u8,
    /// Speculation exits of one function before it is compiled again or retired.
    pub function_budget: u8,
}

impl GuardTable {
    /// The JIT column: a failed check leaves to T0.
    pub const JIT: GuardTable = GuardTable {
        runtime: Policy::Deopt,
        profiled: Policy::Deopt,
        hinted: Policy::Deopt,
        site_budget: 2,
        function_budget: 8,
    };

    /// The jitless column: a failed check takes the generic form.
    pub const JITLESS: GuardTable = GuardTable {
        runtime: Policy::SlowPath,
        profiled: Policy::SlowPath,
        hinted: Policy::SlowPath,
        site_budget: 0,
        function_budget: 0,
    };

    /// The column of unit text: a failed check leaves to T0, as in the JIT. No process can compile the
    /// function again, so a site has no budget; a function that fails too often gets its second path.
    pub const AOT: GuardTable = GuardTable {
        runtime: Policy::Deopt,
        profiled: Policy::Deopt,
        hinted: Policy::Deopt,
        site_budget: 0,
        function_budget: 16,
    };

    /// The policy for a fact of `source`.
    pub const fn policy(&self, source: FactSource) -> Policy {
        match source {
            FactSource::Runtime => self.runtime,
            FactSource::Profiled => self.profiled,
            FactSource::Hinted => self.hinted,
        }
    }
}

/// Switches of the tests. All off in production ([`TestControls::OFF`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TestControls {
    /// The guard with this index always fails (the index is the exit index: the guards in block
    /// order, [`crate::ir::Graph::guards`]).
    pub fail_guard: Option<u32>,
    /// Before a safepoint, write a poison Value to each frame slot that the code holds dead; after
    /// it, to each register that the code holds dead.
    pub poison: bool,
    /// The poison; `None`: `ir::eval::POISON`, which looks like the address of a cell. In a real heap a
    /// collection reads each slot of a frame, so there it must be a Value.
    pub poison_value: Option<u64>,
    /// `LeaveT0` before the instruction at this offset, in place of the instruction.
    pub leave_at: Option<u32>,
    /// Check the allocation in a release build too. A debug build always does.
    pub check_alloc: bool,
    /// The slow arm of each added field takes the shape after its step for another one.
    pub lose_add: bool,
    /// No loop polls: what the polls cost. Nothing can stop such a loop.
    pub no_poll: bool,
    /// The checks of a loop stay in it: what `pass/hoist.rs` wins.
    pub no_hoist: bool,
}

impl TestControls {
    /// Every switch off.
    pub const OFF: TestControls = TestControls {
        fail_guard: None,
        poison: false,
        poison_value: None,
        leave_at: None,
        check_alloc: false,
        lose_add: false,
        no_poll: false,
        no_hoist: false,
    };
}

/// The run-local side of the facts, as plain numbers: ids that are valid in one isolate only. The code of
/// [`Target::Jit`] has them in it. For a unit they are links (rule I9).
///
/// ```text
///  the IC entry of a slot                    rows of `cases`                          `holders`
///   shape S, field at +24                     { shape S, handler, Own }
///   shape S, holder H, cell V, field +32      { shape S, handler, Proto { H, V } }     H, V
///   shape S -> T, cell V, field +40           { shape S, handler, Add { T, Some(V) } } V
/// ```
///
/// | Rule | Text |
/// |---|---|
/// | I1 | The compiler reads `shape_id`, `handler` and `access`. It never reads [`LiveHolder::cell`]: the code names a cell by its index (`RelocKind::HeapConst`), and `JitEnv::heap_const(index)` gives the address when the code is finalized. So the same request gives the same bytes in every run where the ids are the same |
/// | I2 | **Who keeps the ids alive: the caller.** From the moment it makes the rows until no frame can return into the code and the code is unmapped, it holds a strong root of each shape that `shape_id` or [`LiveAccess`] names and of each cell of `holders`. The IC entry is not enough: its keys and its holders are weak. A shape that dies gives its id to the next shape at that address, and then a check of the id passes for a wrong object |
/// | I3 | No collection runs between the read of the IC entry and the root |
/// | I4 | A cell does not move while the code has its address |
/// | I5 | The rows are what the IC has now. Later changes need no new code: a shape never changes the place, the attributes or the prototype that the row counts on, a field only takes more values than before, and a change on the prototype chain ends the validity cell |
/// | I6 | A row that does not agree with the case of the fact makes its site generic |
/// | I7 | The code knows a callee, and the pair of an accessor, by the address of its cell. So the cell is one of `holders`, and rule I2 keeps it alive: no other function can get its address |
/// | I8 | A row of `methods` says what the field had when the caller read it. JS can store another function there, and no rule of the code counts on the row: it compares the callee of the call with the cell |
/// | I9 | **A unit has names in place of ids.** For [`Target::Unit`] each ShapeId and each cell index is the number of a link: a value word behind the slots of the FEEDBACK cell of the function ([`FeedbackFacts`]). The code reads the link where the code of the JIT has the number. Who loads the unit puts a shape or a cell there only when each row that names the link is true for it, and one shape is in one link only (rule K6 of `ir/keep.rs`). A link with nothing in it has a word that equals no ShapeId and no Value; in the link of a cell it is the address of a cell whose word at `validity_state` does not say valid |
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveIds {
    /// One row for each live shape of an IC entry, sorted by slot. Two rows can name one case of the
    /// fact: two shapes with equal descriptions.
    pub cases: Vec<LiveCase>,
    /// The cells that the rows name by index: prototype holders, validity cells, functions and pairs of
    /// accessors.
    pub holders: Vec<LiveHolder>,
    /// One row for each call site whose one callee the graph can have in it, sorted by slot.
    pub calls: Vec<LiveCall>,
    /// The functions that the fields of the prototype holders have, sorted by holder: for a site that calls
    /// a method of objects with more than one prototype (rule I8).
    pub methods: Vec<LiveMethod>,
    /// One row for each call site that always calls one function of bytecode, sorted by slot: also one that is too
    /// large for the graph.
    pub direct: Vec<LiveDirect>,
    /// The ShapeId of the result objects of the builtin iterators, if one of the calls is
    /// [`Callee::ArrayNext`]: `value` is their first field and `done` the second one.
    pub iter_result: Option<u32>,
    /// One row for each `Construct` site with one constructor whose objects the graph can make, sorted by slot.
    pub news: Vec<LiveNew>,
}

/// What the frame of a call needs of the function (rule L11 of `build/call.rs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Signature {
    /// Its parameters.
    pub parameter_count: u32,
    /// Its registers.
    pub register_count: u32,
    /// The flag bits of its FunctionInfo.
    pub flags: u32,
}

/// The one function of bytecode that a call site calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LiveDirect {
    /// The feedback slot.
    pub slot: u32,
    /// The function: an index of [`LiveIds::holders`].
    pub callee: u32,
    /// What its frame needs.
    pub is: Signature,
}

/// The function that a field of a prototype holder has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LiveMethod {
    /// The holder: an index of [`LiveIds::holders`].
    pub holder: u32,
    /// The field: the handler of the load, as in [`LiveCase::handler`].
    pub handler: u64,
    /// The function: an index of [`LiveIds::holders`]; for a unit its number in the unit.
    pub callee: u32,
    /// What it is.
    pub is: Callee,
}

/// The one callee of a call site.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LiveCall {
    /// The feedback slot.
    pub slot: u32,
    /// The function: an index of [`LiveIds::holders`].
    pub callee: u32,
    /// What it is.
    pub is: Callee,
}

/// What a callee is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Callee {
    /// A function of `Math`. The caller has this from the `BuiltinId` of the function.
    Math(MathFn),
    /// The function `parseInt`, by its `BuiltinId` too.
    ParseInt,
    /// `String.prototype.charCodeAt`.
    CharCodeAt,
    /// The function `next` of the iterators of an Array, by its `BuiltinId`.
    ArrayNext,
    /// A JS function: an index of [`CompileRequest::inlinees`].
    Body(u32),
    /// One that is in no body, because it is too large: only a row of [`LiveIds::methods`] has this.
    Large(Signature),
}

/// The functions of `Math` that the graph has nodes for: the closed list of H36, and those that the VM computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MathFn {
    /// `Math.abs`.
    Abs,
    /// `Math.ceil`.
    Ceil,
    /// `Math.clz32`.
    Clz32,
    /// `Math.floor`.
    Floor,
    /// `Math.fround`.
    Fround,
    /// `Math.imul`.
    Imul,
    /// `Math.max`.
    Max,
    /// `Math.min`.
    Min,
    /// `Math.round`.
    Round,
    /// `Math.sign`.
    Sign,
    /// `Math.sqrt`.
    Sqrt,
    /// `Math.trunc`.
    Trunc,
    /// A function that the VM computes.
    Call(FloatCall),
}

impl MathFn {
    /// The function with the name `name` in JS.
    pub fn named(name: &str) -> Option<MathFn> {
        let own = MathFn::ALL.iter().find(|f| f.0 == name).map(|f| f.1);
        let call = || FloatCall::ALL.iter().find(|f| f.0 == name);
        own.or_else(|| call().map(|f| MathFn::Call(f.1)))
    }

    /// Every function that is no call, with its name in JS.
    pub const ALL: [(&'static str, MathFn); 12] = [
        ("abs", MathFn::Abs),
        ("ceil", MathFn::Ceil),
        ("clz32", MathFn::Clz32),
        ("floor", MathFn::Floor),
        ("fround", MathFn::Fround),
        ("imul", MathFn::Imul),
        ("max", MathFn::Max),
        ("min", MathFn::Min),
        ("round", MathFn::Round),
        ("sign", MathFn::Sign),
        ("sqrt", MathFn::Sqrt),
        ("trunc", MathFn::Trunc),
    ];
}

/// A JS function whose body can go into the graph in place of its call (`build/leaf.rs` says when).
///
/// | Rule | Text |
/// |---|---|
/// | L1 | Plain values, as those of the request. They are read during the compile only: the code has no address of the callee's bytecode, constants or feedback. So the caller keeps them alive until the compile ends: the function cell holds its FunctionInfo, which holds the bytecode and the constants, and a compile in another thread has the pin of the function (M-R7) |
/// | L2 | The cell indices of `live` are those of [`LiveIds::holders`] of the **request**: there is one table for one code. Its own list is not read |
/// | L3 | The function is of the realm of the request: a global in the body is a global of that realm. The caller gives no other function |
/// | L4 | `exited` are the slots of the callee's own exits. An exit in the body counts at the call site, never at a slot of the callee |
#[derive(Clone, Copy, Debug)]
pub struct Inlinee<'a> {
    /// The stable function id in its unit: the key of `facts`.
    pub function: u32,
    /// The verified bytecode.
    pub bytecode: &'a [u8],
    /// The handler table. A function with one is not taken in.
    pub handlers: &'a [Handler],
    /// The constant pool.
    pub constants: &'a [Constant],
    /// The kind of each feedback slot.
    pub slot_kinds: &'a [FeedbackSlotKind],
    /// The local registers.
    pub register_count: u32,
    /// The formal parameters, with no receiver.
    pub parameter_count: u32,
    /// The `FunctionInfo` flag bits.
    pub flags: u32,
    /// The records of its unit.
    pub facts: &'a FactSnapshot,
    /// Its feedback slots with a speculation exit, sorted.
    pub exited: &'a [u32],
    /// Its rows (rule L2).
    pub live: Option<&'a LiveIds>,
    /// True if it has its feedback vector: it ran often enough. One that has it keeps it.
    pub has_vector: bool,
}

/// One live shape of an IC entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LiveCase {
    /// The feedback slot.
    pub slot: u32,
    /// The case index in the fact as the snapshot has it: `FactSnapshot::insert` sorts the cases. 0 for a
    /// global and for the `length` of a string, which have no case there.
    pub case: u32,
    /// The ShapeId of the receiver in this isolate. 0 for the `length` of a string.
    pub shape_id: u32,
    /// The place of the field as an int32 handler Value: `kind | offset << shift`. At a store the kind
    /// says which values the field takes. For a prototype load the place is in the holder. For an access
    /// with no field it is 0. For an added field the kind is that of the last field of the new shape. The
    /// caller makes it: the ADD handler of the IC has the place alone.
    pub handler: u64,
    /// What the row does.
    pub access: LiveAccess,
}

/// What a [`LiveCase`] does. A cell is an index of [`LiveIds::holders`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LiveAccess {
    /// A field of the receiver.
    Own,
    /// A data field of an object on the prototype chain, as long as the validity cell is valid.
    Proto {
        /// The object that has the field.
        holder: u32,
        /// The validity cell.
        valid: u32,
    },
    /// No object on the chain has the property, as long as the validity cell is valid.
    Missing {
        /// The validity cell.
        valid: u32,
    },
    /// A store that adds the field and gives the receiver the shape `to`. `valid`: the chain has no setter
    /// and no read-only property of the name as long as the cell is valid; `None` where the chain is not
    /// asked (`DefineNamedOwnProperty`).
    Add {
        /// The ShapeId after the store.
        to: u32,
        /// The validity cell.
        valid: Option<u32>,
    },
    /// A getter or a setter: the field has the pair of the accessor, and the handler of the row is the one of
    /// a load of that field, also for a store. `chain` is the holder and the validity cell; `None` for a
    /// property of the receiver itself.
    Accessor {
        /// The object on the prototype chain that has the property, and the validity cell.
        chain: Option<(u32, u32)>,
        /// The pair.
        pair: u32,
        /// The function that the access runs: an index of [`CompileRequest::inlinees`].
        body: u32,
    },
    /// The `length` of a string.
    StringLength,
    /// A field of `holder`, a prototype of a string, while the cell `valid` says so. The receiver is a string, and
    /// [`LiveCase::shape_id`] says nothing.
    OfString {
        /// The cell index of the prototype.
        holder: u32,
        /// The cell index of the validity cell.
        valid: u32,
    },
    /// A binding of the global lexical record; `shape_id` is the shape of the record.
    Lexical,
    /// A data property of the global object; `shape_id` is its shape.
    Global {
        /// The shape of the lexical record: it has no binding of the name.
        lexical: u32,
    },
}

/// The one constructor of a `Construct` site, and what its objects are at the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveNew {
    /// The feedback slot.
    pub slot: u32,
    /// The function: an index of [`LiveIds::holders`]. It is a base constructor with bytecode.
    pub callee: u32,
    /// Its body: an index of [`CompileRequest::inlinees`].
    pub body: u32,
    /// The ShapeId of a new object of it: an ordinary object with no property.
    pub first: u32,
    /// The fields inside such an object.
    pub capacity: u16,
    /// The bytes of its cell.
    pub size: u16,
    /// Where the value of its `prototype` is; `None` if that never changes.
    pub prototype: Option<LivePrototype>,
    /// The field initializer of a class: its cell, if it is known, and its body as `body`. `None`: it has none.
    pub initializer: Option<(Option<u32>, u32)>,
}

/// The `prototype` of a constructor that can get another one ([`Op::CheckPrototype`](crate::ir::Op)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LivePrototype {
    /// The offset of the field in the SLOTS cell of the constructor.
    pub offset: u32,
    /// The object that the field must have: an index of [`LiveIds::holders`].
    pub value: u32,
}

/// One cell of [`LiveIds`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LiveHolder {
    /// The feedback slot.
    pub slot: u32,
    /// The case index in the fact.
    pub case: u32,
    /// The cell. The caller keeps it alive as long as the code (rule I2 of [`LiveIds`]).
    pub cell: u64,
}

impl LiveIds {
    /// The rows of one feedback slot.
    pub fn of(&self, slot: u32) -> &[LiveCase] {
        let from = self.cases.partition_point(|c| c.slot < slot);
        let to = self.cases.partition_point(|c| c.slot <= slot);
        self.cases.get(from..to).unwrap_or(&[])
    }

    /// The functions of the holder `holder`.
    pub fn methods_of(&self, holder: u32) -> &[LiveMethod] {
        let from = self.methods.partition_point(|m| m.holder < holder);
        let to = self.methods.partition_point(|m| m.holder <= holder);
        self.methods.get(from..to).unwrap_or(&[])
    }

    /// The one function of bytecode that the call site at `slot` calls.
    pub fn direct(&self, slot: u32) -> Option<&LiveDirect> {
        let i = self.direct.binary_search_by_key(&slot, |c| c.slot).ok()?;
        self.direct.get(i)
    }

    /// The constructor of the site at `slot`.
    pub fn constructor(&self, slot: u32) -> Option<&LiveNew> {
        let i = self.news.binary_search_by_key(&slot, |c| c.slot).ok()?;
        self.news.get(i)
    }

    /// The one callee of the call site at `slot`.
    pub fn call(&self, slot: u32) -> Option<&LiveCall> {
        let i = self.calls.binary_search_by_key(&slot, |c| c.slot).ok()?;
        self.calls.get(i)
    }
}

/// One compile.
#[derive(Clone, Copy, Debug)]
pub struct CompileRequest<'a> {
    /// The stable function id in its unit; the key of `facts`.
    pub function: u32,
    /// The verified bytecode.
    pub bytecode: &'a [u8],
    /// The handler table of the function.
    pub handlers: &'a [Handler],
    /// The constant pool of the function.
    pub constants: &'a [Constant],
    /// The kind of each feedback slot.
    pub slot_kinds: &'a [FeedbackSlotKind],
    /// The local registers `r0..`.
    pub register_count: u32,
    /// The formal parameters `a0..`, with no receiver.
    pub parameter_count: u32,
    /// The `FunctionInfo` flag bits (the masks are in [`FunctionFacts`]).
    pub flags: u32,
    /// True if a breakpoint or a debug session needs T0.
    pub debug: bool,
    /// The code starts at the loop header at this bytecode offset, for a frame that is there already
    /// (`cfg.rs`, rules L1 to L4); `None`: at the start of the function, as each call. Form T only.
    pub osr: Option<u32>,
    /// True if the function has its FEEDBACK cell. The entry loads the data register from it.
    pub has_vector: bool,
    /// True for a forced tier: [`crate::pass::worth`] is not asked.
    pub force: bool,
    /// The records of the function.
    pub facts: &'a FactSnapshot,
    /// The feedback slots with a speculation exit, sorted: no guard there.
    pub exited: &'a [u32],
    /// The run-local ids; for a unit the numbers of links. Without them a named load is typed by its IC cell,
    /// and a named store and a global are generic.
    pub live: Option<&'a LiveIds>,
    /// The functions that the rows of `live` name as callees, getters and setters.
    pub inlinees: &'a [Inlinee<'a>],
    /// The functions of the unit, by id, for text that has no live ids; empty: none is known.
    pub signatures: &'a [Signature],
    /// The CPU.
    pub arch: Arch,
    /// The control form.
    pub control: Control,
    /// Where the code goes.
    pub target: Target,
    /// How the graph becomes code.
    pub lowering: Lowering,
    /// What a failed check does.
    pub guards: GuardTable,
    /// The VM facts.
    pub layout: &'a OptLayout,
    /// The test switches.
    pub tests: TestControls,
}

/// The longest bytecode that T2 compiles, in bytes.
pub const MAX_BYTECODE: usize = 8 * 1024;

/// The most local registers and parameters of a function that T2 compiles. It bounds the liveness
/// table and keeps each frame offset inside the short load forms.
pub const MAX_REGISTERS: u32 = 1024;

/// What the caller did not give. [`Refusal::Missing`] names it, so a compile never gives wrong code
/// in place of missing code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// The offset of a native word, which the entry seam needs. It is not in [`OptLayout`]: H25 has
    /// one feed of it into native code (that of `ep9_baseline`), and a second one is a change of H25
    /// and of its lint first.
    NativeFeed,
}

/// Why the compiler gave no code. The function stays in its lower tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Refusal {
    /// A sync or async generator.
    Generator,
    /// An async function.
    Async,
    /// The function makes a mapped arguments object: its cells and the frame slots are the same
    /// variables.
    MappedArguments,
    /// A breakpoint or a debug session needs T0.
    Debug,
    /// More bytecode than [`MAX_BYTECODE`], or more registers than [`MAX_REGISTERS`].
    TooLarge,
    /// Too little typed code in the graph, or too much generic code.
    NotWorth,
    /// The bytecode at this offset does not decode, or its control flow is not a tree of loops.
    Bytecode(u32),
    /// An operand did not fit its encoding, or the stream refused the code.
    Emit,
    /// The graph or the allocation broke this rule.
    Verify(crate::ir::Rule),
    /// The function has no FEEDBACK cell.
    NoVector,
    /// The target, the lowering and the guard table do not go together, or that form is not built.
    Mode,
    /// The code needs this part, and the request does not have it.
    Missing(Part),
}

impl Refusal {
    /// The cause number for the tier manager: 1 to [`Refusal::LAST_CAUSE`]; 0 is no refusal.
    pub const fn cause(self) -> u8 {
        match self {
            Refusal::Generator => 1,
            Refusal::Async => 2,
            Refusal::MappedArguments => 3,
            Refusal::Debug => 4,
            Refusal::TooLarge => 5,
            Refusal::NotWorth => 6,
            Refusal::Bytecode(_) => 7,
            Refusal::Emit => 8,
            Refusal::Verify(_) => 9,
            Refusal::NoVector => 10,
            Refusal::Mode => 11,
            Refusal::Missing(_) => 12,
        }
    }

    /// The highest cause number.
    pub const LAST_CAUSE: u8 = 12;
}

/// The refusals that need no look at the bytecode, in the order of the causes.
pub fn check(req: &CompileRequest<'_>) -> Result<(), Refusal> {
    let f = &req.layout.function;
    if req.flags & (f.flag_generator | f.flag_async_generator) != 0 {
        return Err(Refusal::Generator);
    }
    if req.flags & f.flag_async != 0 {
        return Err(Refusal::Async);
    }
    if req.debug {
        return Err(Refusal::Debug);
    }
    if req.bytecode.len() > MAX_BYTECODE
        || req.register_count > MAX_REGISTERS
        || req.parameter_count > MAX_REGISTERS
    {
        return Err(Refusal::TooLarge);
    }
    if !req.has_vector {
        return Err(Refusal::NoVector);
    }
    let deopt = |p: Policy| p != Policy::SlowPath;
    let g = &req.guards;
    // Unit text names nothing of one run: its live ids are links (rule I9 of `LiveIds`).
    let mode = match req.target {
        Target::Jit => req.lowering == Lowering::Jit,
        Target::Unit { .. } => req.lowering != Lowering::Jit,
    };
    if !mode || !(deopt(g.runtime) && deopt(g.profiled) && deopt(g.hinted)) {
        return Err(Refusal::Mode);
    }
    Ok(())
}

/// A group of layout facts: a plain struct, plus the name of the VM source of each field. A name
/// is `layout::X` (a constant of `ep9_vm::layout`) or `Value::X` (a constant or a constructor of
/// `ep9_value::Value`).
macro_rules! facts {
    (
        $(#[$doc:meta])*
        pub struct $name:ident {
            $( $(#[$fdoc:meta])* $field:ident : $ty:ty = $source:literal, )*
        }
    ) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub struct $name {
            $( $(#[$fdoc])* pub $field: $ty, )*
        }

        impl $name {
            /// Each field with the name of its VM source.
            pub const SOURCES: &'static [(&'static str, &'static str)] =
                &[ $( (stringify!($field), $source), )* ];
        }
    };
}

facts! {
    /// Byte offsets from the isolate register.
    pub struct CxFacts {
        /// The interrupt budget (64 bits): a loop takes 1 for each back edge.
        budget: u32 = "layout::CX_BUDGET",
        /// The lowest native stack pointer.
        native_limit: u32 = "layout::CX_NATIVE_LIMIT",
        /// The end of the last VM frame at most.
        stack_limit: u32 = "layout::CX_STACK_LIMIT",
        /// The VM frame that a table call published.
        out_fp: u32 = "layout::CX_OUT_FP",
        /// The bytecode address that a table call published.
        out_pc: u32 = "layout::CX_OUT_PC",
        /// The accumulator that a table call published.
        out_acc: u32 = "layout::CX_OUT_ACC",
        /// The T0 handler table (256 words).
        table: u32 = "layout::CX_TABLE",
        /// The copy of the runtime table in the isolate: entry i is at `rt_inline + 8 i`.
        rt_inline: u32 = "layout::CX_RT_INLINE",
        /// The word that holds the address of the heap.
        heap: u32 = "layout::CX_HEAP",
        /// The global object of the current realm.
        global_this: u32 = "layout::CX_GLOBAL_THIS",
        /// The REALM cell of the current realm.
        realm: u32 = "layout::CX_REALM",
        /// The word that holds the address of the root table.
        roots: u32 = "layout::CX_ROOTS",
    }
}

facts! {
    /// Byte offsets from the VM frame pointer. Local `r<i>` is at `8 i`; parameter `a<k>` is at
    /// `receiver - 8 (k + 1)`.
    pub struct FrameFacts {
        /// The caller's VM frame pointer.
        caller_fp: i32 = "layout::FP_CALLER_FP",
        /// The caller's bytecode address.
        return_pc: i32 = "layout::FP_RETURN_PC",
        /// The function that runs.
        callee: i32 = "layout::FP_CALLEE",
        /// The argument count.
        argc: i32 = "layout::FP_ARGC",
        /// The FunctionInfo word: a native word, so `Mach::untag_native` makes its address.
        function_info: i32 = "layout::FP_FUNCTION_INFO",
        /// `new.target`.
        new_target: i32 = "layout::FP_NEW_TARGET",
        /// The current context.
        context: i32 = "layout::FP_CONTEXT",
        /// The bytecode offset of the last safepoint.
        bytecode_offset: i32 = "layout::FP_BYTECODE_OFFSET",
        /// The receiver.
        receiver: i32 = "layout::FP_RECEIVER",
        /// The header words between the receiver and `r0`.
        header_words: u32 = "layout::FRAME_HEADER_WORDS",
        /// What the bits of a native word of the frame are moved by: the caller's frame pointer, the
        /// return address and the FunctionInfo. Only [`Mach::untag_native`](crate::mach::Mach::untag_native)
        /// takes it (H25).
        native_word_offset: u64 = "layout::NATIVE_WORD_OFFSET",
    }
}

facts! {
    /// Byte offsets from the FunctionInfo.
    pub struct FunctionFacts {
        /// The FEEDBACK cell.
        vector: u32 = "layout::FI_VECTOR",
        /// The first bytecode byte.
        code: u32 = "layout::FI_CODE",
        /// The constant pool words.
        consts: u32 = "layout::FI_CONSTS",
        /// The flag bit of a sync generator.
        flag_generator: u32 = "layout::FI_FLAG_GENERATOR",
        /// The flag bit of an async function.
        flag_async: u32 = "layout::FI_FLAG_ASYNC",
        /// The flag bit of an async generator.
        flag_async_generator: u32 = "layout::FI_FLAG_ASYNC_GENERATOR",
        /// The flag bit of a class constructor: a call of it throws.
        flag_class_constructor: u32 = "layout::FI_FLAG_CLASS_CONSTRUCTOR",
        /// The flag bit of a strict function: it gets its receiver as it is.
        flag_strict: u32 = "layout::FI_FLAG_STRICT",
        /// The bytes of a FunctionInfo. Those of a unit are 1 array, in the order of the function ids.
        size: u32 = "layout::FI_SIZE",
        /// The entry of the code in the dispatch slot.
        slot_entry: u32 = "layout::FI_SLOT_ENTRY",
        /// The byte with the bit [`push_t0`](FunctionFacts::push_t0).
        push: u32 = "layout::FI_PUSH_BITS",
        /// Set if the function has no code of form T.
        push_t0: u8 = "layout::PUSH_T0",
        /// The distance from the entry of code of form T to the entry of a call.
        direct_entry: u32 = "layout::DIRECT_ENTRY",
    }
}

facts! {
    /// The runtime table: the index of each entry (the source is its byte offset; the caller
    /// divides by 8).
    pub struct RtFacts {
        /// `(cx, fp, off, new.target) -> acc or 0`: any call opcode, nested. The last argument is `undefined`
        /// for a call.
        call_any: u32 = "layout::RT_CALL_ANY",
        /// `(cx, fp, off)`: the native stack is full.
        stack_overflow: u32 = "layout::RT_STACK_OVERFLOW",
        /// `(cx, fp, off)`: unwind to a handler; the state is in `Cx`.
        unwind: u32 = "layout::RT_UNWIND",
        /// `(cx, fp, off)`: unwind this frame only (form N).
        unwind_frame: u32 = "layout::RT_UNWIND_FRAME",
        /// `(cx, fp, off, acc) -> acc or 0`: one instruction in T0.
        step1: u32 = "layout::RT_STEP1",
        /// The step of the number family.
        family_number: u32 = "layout::RT_FAMILY_NUMBER",
        /// The step of the access family.
        family_access: u32 = "layout::RT_FAMILY_ACCESS",
        /// `(cx, fp, off, acc) -> acc`: run T0 until the frame returns (form N).
        run_t0: u32 = "layout::RT_RUN_T0",
        /// `(cx, fp, off, slot) -> 0 or not`: the poll of a loop.
        poll_loop: u32 = "layout::RT_POLL_LOOP",
        /// `(cx, fp, pc offset, dump, native fp) -> acc`: rebuild the frame. The code object is
        /// the one whose start is `dump[31]`.
        deopt_code: u32 = "layout::RT_DEOPT_CODE",
        /// Form T: the call of a site of T1 text. 0: no such entry, so each call goes to `call_any`.
        call_site: u32 = "layout::RT_CALL_SITE",
        /// Form T: the construct of a site of T1 text. 0 with `call_site`.
        construct_site: u32 = "layout::RT_CONSTRUCT_SITE",
        /// `(cx, fp, off, ShapeId) -> the cell`: a new ordinary object with `undefined` in each field.
        new_object: u32 = "layout::RT_NEW_OBJECT",
        /// The runtime table entry of the functions of [`FloatCall`].
        math: u32 = "layout::RT_MATH",
        /// The runtime table entry of a code unit of a string.
        code_unit: u32 = "layout::RT_CODE_UNIT",
    }
}

facts! {
    /// The Value encoding.
    pub struct ValueBits {
        /// `undefined`.
        undefined: u64 = "Value::UNDEFINED",
        /// `null`.
        null: u64 = "Value::NULL",
        /// `true`.
        true_: u64 = "Value::TRUE",
        /// `false`.
        false_: u64 = "Value::FALSE",
        /// The hole: an element that is not there, or a binding before its declaration ran.
        hole: u64 = "layout::HOLE",
        /// `Value::int32(0)`: the tag of an int32. Every number has a bit of it.
        int32_tag: u64 = "Value::int32",
        /// A word with a bit of this mask is not a cell.
        not_cell_mask: u64 = "Value::NULL",
        /// What the bits of a double are moved by.
        double_offset: u64 = "Value::number",
        /// The one NaN that a Value may hold.
        nan: u64 = "Value::number",
    }
}

facts! {
    /// The cell facts of the checked field load.
    pub struct ObjectFacts {
        /// The offset of the 32-bit ShapeId in a cell.
        shape_id: u32 = "layout::SHAPE_ID_BYTE",
        /// The offset of the kind byte in a cell.
        kind: u32 = "layout::KIND_BYTE",
        /// The offset of the GC state byte in a cell.
        gc_state: u32 = "layout::GC_STATE_BYTE",
        /// The offset of the SLOTS cell in an object.
        slots: u32 = "layout::OBJECT_SLOTS",
        /// The alignment of the shape cage: a shape is at `cell & -align | shape id`.
        cage_align: u64 = "layout::SHAPE_CAGE_ALIGN",
        /// The offset of the counts word in a shape. The elements kind is in it.
        shape_counts: u32 = "layout::SHAPE_COUNTS",
        /// The first bit of the elements kind (4 bits) in the counts word.
        shape_kind_shift: u32 = "layout::SHAPE_ELEMENTS_KIND_SHIFT",
        /// The offset of the flags word in a shape.
        shape_flags: u32 = "layout::SHAPE_FLAGS",
        /// The flag of a frozen array: it takes no element store.
        frozen: i32 = "layout::SHAPE_FLAG_FROZEN",
        /// The offset of field 0 in an ordinary object.
        fields: u32 = "layout::OBJECT_FIELDS",
        /// The offset of field 0 in a SLOTS cell: the first field above the in-object capacity.
        slots_data: u32 = "layout::SLOTS_DATA",
        /// The kind byte of a SLOTS cell. An object in dictionary mode has a cell of another kind there.
        slots_kind: u8 = "layout::KIND_SLOTS",
        /// The offset of the capacity of a SLOTS cell (an int32 Value).
        slots_capacity: u32 = "layout::SLOTS_CAPACITY",
        /// The last kind byte of a string cell; the first one is 1.
        string_last: u8 = "layout::KIND_STRING_LAST",
        /// The kind byte of the first object cell. A cell that is a language value and has a lower one is no
        /// object: a string, a symbol, a BigInt.
        first_object: u8 = "layout::KIND_OBJECT",
        /// The offset of the context of a function cell (a Value).
        function_context: u32 = "layout::FUNCTION_CONTEXT",
        /// The offset of the FunctionInfo word of a function cell. The frame has the same word.
        function_info: u32 = "layout::FUNCTION_INFO",
        /// The kind byte of a function cell.
        function_kind: u8 = "layout::KIND_FUNCTION",
        /// The kind byte of an ITERATOR cell.
        iterator_kind: u8 = "layout::KIND_ITERATOR",
        /// The offset of the object that it goes over.
        iterator_object: u32 = "layout::ITERATOR_OBJECT",
        /// The offset of the next index (an int32 Value).
        iterator_next: u32 = "layout::ITERATOR_NEXT",
        /// The offset of what it gives (an int32 Value); 0: values.
        iterator_gives: u32 = "layout::ITERATOR_GIVES",
        /// The offset of the length of a string cell (32 bits).
        string_length: u32 = "layout::STRING_CELL_LENGTH",
        /// The kind byte of a string cell of 16-bit units. The lower one is that of 8-bit units.
        string_wide: u8 = "layout::KIND_SEQ_UTF16",
        /// The kind byte of a slice of a string.
        string_slice: u8 = "layout::KIND_SLICED",
        /// The last kind byte of a string that has other ones in it: a rope and a thin string begin with the one
        /// at `string_first`.
        string_linked: u8 = "layout::KIND_THIN",
        /// The offset of that string.
        string_first: u32 = "layout::STRING_FIRST",
        /// The offset of the units.
        string_data: u32 = "layout::STRING_DATA",
        /// The kind byte of a BigInt cell.
        bigint: u8 = "layout::KIND_BIGINT",
        /// The offset of the word of a BigInt cell with its digit count and its sign (32 bits). It is 0 for `0n`
        /// and for no other BigInt.
        bigint_length: u32 = "layout::BIGINT_CELL_LENGTH",
        /// The offset of the state word of a validity cell.
        validity_state: u32 = "layout::VALIDITY_STATE",
        /// The state word of a valid cell. The low half says it: no other state has it.
        validity_valid: u64 = "layout::VALIDITY_VALID",
        /// The offset of the global lexical record in a REALM cell.
        realm_lexical: u32 = "layout::REALM_GLOBAL_LEXICAL",
    }
}

facts! {
    /// The room for new cells, and word 0 of a new object.
    pub struct TlabFacts {
        /// The offset of the address of the next cell, from the heap word of the isolate.
        cursor: u32 = "layout::HEAP_TLAB_CURSOR",
        /// The offset of the end of the room.
        limit: u32 = "layout::HEAP_TLAB_LIMIT",
        /// The binary logarithm of the size of a page. A page is at a multiple of its size.
        page: u32 = "layout::HEAP_PAGE_LOG2",
        /// The offset in a page of the bits of its cells: 1 bit for 8 bytes.
        bits: u32 = "layout::HEAP_VO_BITS",
        /// The high half of word 0 of a new ordinary object with no field inside. Their number is in its top 16
        /// bits.
        header: u32 = "layout::NEW_OBJECT_HEADER",
    }
}

facts! {
    /// Arrays and their elements cells. The two forms of the elements cell have one capacity
    /// offset and one data offset.
    pub struct ArrayFacts {
        /// The kind byte of an Array.
        kind: u8 = "layout::KIND_ARRAY",
        /// The offset of `length` (an int32 Value).
        length: u32 = "layout::ARRAY_LENGTH",
        /// The offset of the elements cell.
        elements: u32 = "layout::ARRAY_ELEMENTS",
        /// The kind byte of an elements cell of Values.
        kind_values: u8 = "layout::KIND_ELEMENTS",
        /// The kind byte of an elements cell of raw doubles.
        kind_doubles: u8 = "layout::KIND_ELEMENTS_DOUBLE",
        /// The offset of the capacity (32 bits).
        capacity: u32 = "layout::ELEMENTS_CAPACITY",
        /// The offset of element 0.
        data: u32 = "layout::ELEMENTS_DATA",
        /// The raw double that stands for a hole.
        double_hole: u64 = "layout::ELEMENTS_DOUBLE_HOLE",
        /// The bit of the flags word of the shape that an extensible object has.
        extensible_bit: u32 = "layout::SHAPE_EXTENSIBLE_BIT",
        /// The byte of the header with the flag of an object that is the prototype of another one, and the bit
        /// in it.
        prototype: (u32, u32) = "layout::HEADER_PROTOTYPE",
        /// Root table: the FUSE cell of the realm.
        fuses: u32 = "layout::ROOTS_FUSES",
        /// FUSE cell: the word (32 bits) that is `intact` while no prototype has an index key.
        no_elements: u32 = "layout::FUSE_NO_ELEMENTS",
        /// See `no_elements`.
        intact: u32 = "layout::FUSE_INTACT",
    }
}

facts! {
    /// Typed arrays: a view of the bytes of a buffer.
    pub struct ViewFacts {
        /// The kind byte of an Int8Array. The one of another type is this and its
        /// [`number`](crate::ir::ViewType::number).
        first: u8 = "layout::KIND_FIRST_VIEW",
        /// The kind byte of a Float64Array, the last one.
        last: u8 = "layout::KIND_LAST_VIEW",
        /// The offset of the buffer.
        buffer: u32 = "layout::VIEW_BUFFER",
        /// The offset of the address of element 0: a native word, so `Mach::untag_native` makes the address.
        data: u32 = "layout::VIEW_DATA",
        /// The offset of the length: a number Value.
        length: u32 = "layout::VIEW_LENGTH",
        /// The elements kind of the shape of a view with a fixed length.
        fixed: u8 = "layout::ELEMENTS_KIND_TYPED_FIXED",
        /// The offset of the class of a buffer (an int32 Value).
        buffer_class: u32 = "layout::SLOT_OBJECT_CLASS",
        /// The class of a buffer whose bytes another thread can write.
        shared: i32 = "layout::CLASS_SHARED_BUFFER",
    }
}

facts! {
    /// The handler cell of a getter on the prototype chain, and the builtin that it calls.
    pub struct GetterFacts {
        /// The kind byte of a handler cell.
        handler: u8 = "layout::KIND_IC_HANDLER",
        /// The offset of the sort of the handler (an int32 Value).
        sort: u32 = "layout::IC_HANDLER_KIND",
        /// The sort of a getter.
        getter: i32 = "layout::IC_HANDLER_GETTER",
        /// The offset of the validity cell of the chain; an int32 for a getter of the object itself.
        valid: u32 = "layout::IC_HANDLER_CELL",
        /// The offset of the holder; `undefined` when it died.
        holder: u32 = "layout::IC_HANDLER_REF",
        /// The offset of the place of the pair in the holder: a handler of a field ([`FeedbackFacts`]).
        location: u32 = "layout::IC_HANDLER_LOCATION",
        /// The offset of the getter in the pair.
        get: u32 = "layout::ACCESSOR_PAIR_GETTER",
        /// The kind byte of a function.
        function: u8 = "layout::KIND_FUNCTION",
        /// The offset of the FunctionInfo of a function: a native word.
        info: u32 = "layout::FUNCTION_INFO",
        /// The offset of the function id in the FunctionInfo (32 bits).
        id: u32 = "layout::FI_FUNCTION_ID",
        /// The bit of the function id of a builtin; the low bits are the number that a fact has.
        builtin: u32 = "layout::FUNCTION_ID_BUILTIN",
        /// The number of the getter of `%TypedArray%.prototype.length`.
        view_length: u32 = "layout::BUILTIN_TYPED_ARRAY_LENGTH",
    }
}

facts! {
    /// CONTEXT cells.
    pub struct ContextFacts {
        /// The kind byte.
        kind: u8 = "layout::KIND_CONTEXT",
        /// The offset of the next context outward.
        previous: u32 = "layout::CONTEXT_PREVIOUS",
        /// The offset of the slot count (32 bits).
        length: u32 = "layout::CONTEXT_LENGTH",
        /// The offset of slot 0.
        slots: u32 = "layout::CONTEXT_SLOTS",
    }
}

facts! {
    /// The FEEDBACK cell and the int32 handlers of a named load. Word 2s of the slots is the key
    /// of slot s and word 2s + 1 its value; a [`crate::ir::CellRef`] is a word index.
    pub struct FeedbackFacts {
        /// The offset of word 0.
        slots: u32 = "layout::FEEDBACK_SLOTS",
        /// The bytes of one slot.
        slot_size: u32 = "layout::FEEDBACK_SLOT_SIZE",
        /// The offset of the key in a slot.
        key: u32 = "layout::FEEDBACK_KEY",
        /// The offset of the value in a slot.
        value: u32 = "layout::FEEDBACK_VALUE",
        /// The bits of an int32 handler that hold its kind.
        kind_mask: i32 = "layout::SMI_KIND_MASK",
        /// The first bit of the offset in an int32 handler.
        shift: u32 = "layout::SMI_SHIFT",
        /// The handler kind of a field in the object.
        in_object: i32 = "layout::SMI_FIELD_IN_OBJECT",
        /// The handler kind of a field in the SLOTS cell.
        out_of_line: i32 = "layout::SMI_FIELD_OUT_OF_LINE",
        /// The handler kind of the `length` of an Array.
        array_length: i32 = "layout::SMI_ARRAY_LENGTH",
        /// The handler kind of a store into a field in the object that takes int32 values only. This
        /// kind and the 2 below plus 1: the same field in the SLOTS cell.
        store_int32: i32 = "layout::SMI_FIELD_INT32_IN_OBJECT",
        /// The same for a field that takes numbers only.
        store_number: i32 = "layout::SMI_FIELD_NUMBER_IN_OBJECT",
        /// The same for a field that takes no number.
        store_heap: i32 = "layout::SMI_FIELD_HEAP_IN_OBJECT",
    }
}

facts! {
    /// The store barrier and the register dump of an exit.
    pub struct RuntimeFacts {
        /// The bit of the slot argument of `poll_loop` that says: this is optimized text.
        poll_bit: u64 = "layout::POLL_OPTIMIZED",
        /// The offset of the threshold byte in the heap. A store barrier runs when the state byte
        /// of the host is not above it.
        barrier_threshold: u32 = "layout::HEAP_BARRIER_THRESHOLD",
        /// The bytes of the general register dump.
        dump_bytes: u32 = "layout::DUMP_BYTES",
        /// The limit operand of `call_site`: the first bit of the argument count.
        site_argc_shift: u32 = "layout::CALL_SITE_ARGC_SHIFT",
        /// The limit operand of `call_site`: the bits below the argument count.
        site_low_bits: u32 = "layout::CALL_SITE_LOW_BITS",
        /// The words of the frame of the construct stub, which is below that of the constructor.
        construct_stub: u32 = "layout::CONSTRUCT_FRAME_STUB",
        /// The most words that the frames of bodies may have above the registers of a function (`build/leaf.rs`, rule
        /// T12): the VM stack has that room past its limit, and the exit entry makes such frames. 0: no such frame.
        inline_room: u32 = "layout::INLINE_ROOM",
    }
}

/// The VM facts that the code has in it. `ep9_tier` fills it from `ep9_vm::layout`; this crate
/// knows no other number of the VM.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OptLayout {
    /// The isolate.
    pub cx: CxFacts,
    /// The VM frame.
    pub frame: FrameFacts,
    /// The FunctionInfo.
    pub function: FunctionFacts,
    /// The runtime table.
    pub rt: RtFacts,
    /// The Value encoding.
    pub values: ValueBits,
    /// Objects and shapes.
    pub object: ObjectFacts,
    /// New cells.
    pub tlab: TlabFacts,
    /// Arrays.
    pub array: ArrayFacts,
    /// Typed arrays.
    pub view: ViewFacts,
    /// Getters.
    pub getter: GetterFacts,
    /// Contexts.
    pub context: ContextFacts,
    /// Feedback cells and handlers.
    pub feedback: FeedbackFacts,
    /// The barrier and the dump.
    pub runtime: RuntimeFacts,
    /// The text of a construct (`layout::construct_text`): it runs at any address and makes the object and the 2
    /// frames with no Rust. Empty: each one goes to the entry `construct_site`.
    pub construct_text: &'static [u8],
}

/// One group of [`OptLayout::sources`]: its name, and each field with its VM source.
pub type SourceGroup = (&'static str, &'static [(&'static str, &'static str)]);

impl OptLayout {
    /// Every group with the VM source of each field.
    pub const fn sources() -> [SourceGroup; 13] {
        [
            ("cx", CxFacts::SOURCES),
            ("frame", FrameFacts::SOURCES),
            ("function", FunctionFacts::SOURCES),
            ("rt", RtFacts::SOURCES),
            ("values", ValueBits::SOURCES),
            ("object", ObjectFacts::SOURCES),
            ("tlab", TlabFacts::SOURCES),
            ("array", ArrayFacts::SOURCES),
            ("view", ViewFacts::SOURCES),
            ("getter", GetterFacts::SOURCES),
            ("context", ContextFacts::SOURCES),
            ("feedback", FeedbackFacts::SOURCES),
            ("runtime", RuntimeFacts::SOURCES),
        ]
    }
}

impl FrameFacts {
    /// The byte offset of the slot of register `r` from the VM frame pointer.
    pub fn slot(&self, r: ep9_bytecode::Register) -> i32 {
        match (r.local_index(), r.parameter_index()) {
            (Some(i), _) => 8 * i as i32,
            (_, Some(k)) => self.receiver - 8 * (k as i32 + 1),
            _ => self.receiver,
        }
    }
}

impl ValueBits {
    /// The Value of an int32.
    pub const fn int32(&self, i: i32) -> u64 {
        self.int32_tag | i as u32 as u64
    }

    /// The Value of a boolean.
    pub const fn boolean(&self, b: bool) -> u64 {
        if b { self.true_ } else { self.false_ }
    }

    /// The Value of a number, in the one form that the VM makes: an int32 if the number is one and
    /// is not -0, else the double with one NaN.
    pub fn number(&self, d: f64) -> u64 {
        let i = d as i32;
        if f64::from(i) == d && (i != 0 || d.is_sign_positive()) {
            self.int32(i)
        } else if d.is_nan() {
            self.nan
        } else {
            d.to_bits().wrapping_add(self.double_offset)
        }
    }

    /// True for an int32 Value.
    pub const fn is_int32(&self, v: u64) -> bool {
        v & self.int32_tag == self.int32_tag
    }

    /// True for an int32 or a double Value.
    pub const fn is_number(&self, v: u64) -> bool {
        v & self.int32_tag != 0
    }

    /// The number of a Value, if it is one.
    pub fn as_number(&self, v: u64) -> Option<f64> {
        if self.is_int32(v) {
            Some(f64::from(v as u32 as i32))
        } else if self.is_number(v) {
            Some(f64::from_bits(v.wrapping_sub(self.double_offset)))
        } else {
            None
        }
    }

    /// True for the address of a cell.
    pub const fn is_cell(&self, v: u64) -> bool {
        v & self.not_cell_mask == 0 && v != 0
    }

    /// The type of an immediate Value. A cell gives every cell type.
    pub fn type_of(&self, v: u64) -> Ty {
        if self.is_int32(v) {
            Ty::INT32
        } else if self.is_number(v) {
            Ty::NUMBER
        } else if v == self.undefined {
            Ty::UNDEFINED
        } else if v == self.null {
            Ty::NULL
        } else if v == self.true_ || v == self.false_ {
            Ty::BOOL
        } else if v == self.hole {
            Ty::HOLE
        } else {
            Ty::CELL
        }
    }

    /// The short text of an immediate Value in a printed graph.
    pub fn text(&self, v: u64) -> String {
        if v == self.undefined {
            "undefined".into()
        } else if v == self.null {
            "null".into()
        } else if v == self.true_ {
            "true".into()
        } else if v == self.false_ {
            "false".into()
        } else if v == self.hole {
            "hole".into()
        } else if self.is_int32(v) {
            format!("{}", v as u32 as i32)
        } else if let Some(d) = self.as_number(v) {
            format!("{d:?}")
        } else {
            format!("{v:#x}")
        }
    }
}

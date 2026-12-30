//! Builders for BytecodeGen: [`FunctionBuilder`] (one function) and [`UnitBuilder`] (the unit).
//!
//! ```text
//! let mut b = FunctionBuilder::new(meta);         // meta: kind, flags, name, parent, ...
//! let r = b.new_register();                       // registers: r0, r1, ...
//! let k = b.string_constant("x");                 // constants (deduplicated)
//! let s = b.feedback_slot(FeedbackSlotKind::LoadGlobal);
//! b.set_statement_position(12);                   // latched onto the next instruction
//! b.lda_global(k, s).star(r);                     // typed emitters, one per opcode
//! let done = b.new_label();
//! b.jump_if_to_boolean_false(done);               // forward jump to a label
//! ...
//! b.bind(done);
//! b.lda_undefined().return_();
//! let code = b.finish()?;                         // relaxes jump sizes, encodes
//! unit.set_function(FunctionId(0), code);
//! let verified = unit.finish()?;                  // interns strings, verifies
//! ```
//!
//! One pass: [`FunctionBuilder::emit`] encodes the instruction at the smallest scale that its
//! operands need. The distance of a jump is not known then, so a jump counts as short:
//!
//! ```text
//! emit    code:  ... [Jump 00] ... [GetNamedProperty r0, k1, s2] ...
//!         jumps: (offset of the jump, label)     labels, positions: code offsets
//! finish  every distance fits its operand -> write the distances                (most functions)
//!         else -> grow jumps to a fixpoint, copy the code around the longer jumps, and move the
//!                 labels and positions after them
//! ```
//!
//! Determinism: output order is insertion order everywhere. Hash maps only answer "seen
//! before?"; the builder never iterates one. The unit string table order is fixed at
//! [`UnitBuilder::finish`]: scopes in id order, then functions in id order, then the module
//! records (ABI 5). So the bytes do not depend on the order in which BytecodeGen finishes
//! functions.

use std::collections::HashMap;

use ep9_mem::{CollectKept, KBox, KVec, Kept, kvec, kvec_from};

use crate::decode::{instruction_size, operand_at, read_operand};
use crate::feedback::{FeedbackSlotKind, RuntimeId, TypeOfLiteral};
use crate::intern::{
    IdMap, PVec, StringPool, pvec, pvec_filled, pvec_reserve, release_host, release_pool,
};
use crate::opcodes::{
    MAX_INSTRUCTION_SIZE, MAX_OPERANDS, OPCODE_COUNT, OPCODES, Opcode, OpcodeFlags,
};
use crate::operand::{
    ConstIndex, FeedbackSlot, FunctionId, OperandKind, OperandScale, Register, RegisterList,
    ScopeId, StringId,
};
use crate::sha256::sha256;
use crate::source_hash::SourceHash;
use crate::source_text::SourceText;
use crate::string::UnitString;
use crate::unit::{
    BigIntConst, CodeKind, CompiledUnit, Constant, Function, FunctionFlags, FunctionKind, Handler,
    HandlerKind, MappedParameters, ModuleRecords, NumberBits, Oddball, PositionEntry, Scope,
    ScopeFlags, ScopeKind, ScopeSlot, TsFlags, UnitHeader, VariableMode, VerifiedUnit,
};
use crate::verify::{MAX_REGISTERS, VerifyError, verify};

/// A jump target inside one [`FunctionBuilder`]. Bind it with [`FunctionBuilder::bind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Label(u32);

impl Label {
    /// The index of the label in its builder: 0, 1, ... in the order of the calls that make them.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// A saved register allocation state; see [`FunctionBuilder::release_registers`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegisterMark(u32);

/// Why a build failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildError {
    /// The opcode cannot be emitted (prefix, `Illegal` or reserved).
    ReservedOpcode(Opcode),
    /// Operand `operand` of `opcode` does not fit: a list length differs from its count, a pair
    /// or triple has the wrong length, or a value does not fit 32 bits.
    Operand {
        /// The opcode.
        opcode: Opcode,
        /// Operand index.
        operand: usize,
    },
    /// A label was bound twice.
    LabelBoundTwice(Label),
    /// A label is used but never bound.
    UnboundLabel(Label),
    /// A jump goes the wrong way: only `JumpLoop` may go backward, and a forward jump (or a
    /// jump-table entry) must land on a later instruction.
    JumpDirection {
        /// The jump opcode.
        opcode: Opcode,
        /// Its instruction index in the builder.
        instruction: u32,
    },
    /// A jump table is not used by exactly one switch instruction.
    JumpTableUse(ConstIndex),
    /// `release_registers` got a mark above the current allocation.
    RegisterRelease,
    /// More than [`MAX_REGISTERS`] registers, or another size limit.
    Limit(&'static str),
    /// A function id was given twice.
    DuplicateFunction(FunctionId),
    /// A function id below the highest one was never given.
    MissingFunction(FunctionId),
    /// The finished unit fails verification (a BytecodeGen bug).
    Verify(VerifyError),
}

impl core::fmt::Display for BuildError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for BuildError {}

/// Function metadata that BytecodeGen knows before it emits code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionMeta {
    /// Kind.
    pub kind: FunctionKind,
    /// Flags.
    pub flags: FunctionFlags,
    /// Name, if any.
    pub name: Option<UnitString>,
    /// Enclosing function; `None` for function 0.
    pub parent: Option<FunctionId>,
    /// Scope in which closures of this function are created.
    pub outer_scope: Option<ScopeId>,
    /// Source range start (UTF-8 byte offset).
    pub source_start: u32,
    /// Source range end (exclusive).
    pub source_end: u32,
    /// Formal parameter count (receiver not counted).
    pub parameter_count: u32,
    /// The `length` property value.
    pub length: u32,
}

impl FunctionMeta {
    /// Metadata for an entry function of `code_kind` over `0..source_len`.
    pub fn entry(code_kind: CodeKind, strict: bool, source_len: u32) -> FunctionMeta {
        FunctionMeta {
            kind: code_kind.entry_function_kind(),
            flags: if strict {
                FunctionFlags::STRICT
            } else {
                FunctionFlags::default()
            },
            name: None,
            parent: None,
            outer_scope: None,
            source_start: 0,
            source_end: source_len,
            parameter_count: 0,
            length: 0,
        }
    }
}

/// An operand before its instruction is encoded. A value is the 32 bits of its `u32` or `i32`.
#[derive(Clone, Copy, Debug)]
enum Pending {
    Value(u32),
    List { first: u32, len: u32 },
    Label(Label),
}

/// Converts a typed emitter argument into a pending operand.
#[doc(hidden)]
pub trait IntoOperand {
    #[doc(hidden)]
    fn into_pending(self) -> PendingOperand;
}

/// Opaque operand of the typed emitters.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct PendingOperand(Pending);

macro_rules! into_value {
    ($($t:ty => |$v:ident| $e:expr;)*) => {
        $( impl IntoOperand for $t {
            fn into_pending(self) -> PendingOperand {
                let $v = self;
                PendingOperand(Pending::Value($e))
            }
        } )*
    };
}

into_value! {
    Register => |r| r.to_operand() as u32;
    u32 => |v| v;
    i32 => |v| v as u32;
    u8 => |v| u32::from(v);
    u16 => |v| u32::from(v);
    ConstIndex => |k| k.0;
    FeedbackSlot => |s| s.0;
    RuntimeId => |id| id as u32;
    TypeOfLiteral => |t| t as u32;
}

impl IntoOperand for RegisterList {
    fn into_pending(self) -> PendingOperand {
        PendingOperand(Pending::List {
            first: self.first().to_operand() as u32,
            len: self.len(),
        })
    }
}

impl IntoOperand for Label {
    fn into_pending(self) -> PendingOperand {
        PendingOperand(Pending::Label(self))
    }
}

/// The Rust type of a typed-emitter argument for an operand kind.
macro_rules! operand_type {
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

/// An encoded instruction.
#[derive(Clone, Copy, Debug)]
struct Insn {
    opcode: Opcode,
    /// The smallest scale that holds every operand but a jump distance.
    scale: OperandScale,
    /// Offset of its first byte in the code of `emit`.
    at: u32,
}

/// A jump whose distance `finish` writes. Its label is operand 0 (`decode.rs` `jump_target`).
#[derive(Clone, Copy, Debug)]
struct PendingJump {
    insn: Insn,
    /// Its index in the function.
    index: u32,
    label: Label,
    /// `relax`: the scale so far, and how many jumps start before its target.
    grown: OperandScale,
    before_target: u32,
}

/// A label that is not bound.
const UNBOUND: u32 = u32::MAX;

/// The largest code size.
const MAX_CODE: usize = (u32::MAX / 2) as usize;

#[derive(Clone, Copy, Debug)]
struct PendingHandler {
    start: Label,
    end: Label,
    target: Label,
    context: Register,
    kind: HandlerKind,
}

/// The buffers of a [`FunctionBuilder`]. The functions of a unit can use the same ones, one
/// after the other ([`FunctionBuilder::with_scratch`]): they grow a few times per unit, not per
/// function.
#[derive(Clone, Debug)]
pub struct BuilderScratch {
    /// The code; each jump has the scale of its other operands and no distance yet.
    code: PVec<u8>,
    /// Per label: the code offset it is bound to, or [`UNBOUND`].
    labels: PVec<u32>,
    jumps: PVec<PendingJump>,
    /// The instructions with a jump table: (instruction, its index in the function, constant).
    switches: Vec<(Insn, u32, u32)>,
    feedback: PVec<FeedbackSlotKind>,
    handlers: Vec<PendingHandler>,
    positions: PVec<PositionEntry>,
    /// The constant pool. A string is its pool id, and a jump table is empty (`tables`).
    constants: PVec<Constant>,
    /// (constant, its first label in `table_labels`), in order.
    tables: Vec<(u32, u32)>,
    table_labels: Vec<Label>,
    /// The strings of the functions so far, and per string: (function number, its constant).
    pool: StringPool,
    string_consts: PVec<(u32, u32)>,
    /// The number of this function; 0 is no function.
    function: u32,
    /// [`const_key`] -> constant.
    const_index: IdMap,
    /// The BigInts of the functions so far, with (function number, its constant) as for the
    /// strings. It is not cleared per function: a clear costs the size of the table, so one
    /// function with many BigInts would make each later one slow.
    bigints: HashMap<BigIntConst, (u32, u32)>,
    /// `relax`: the new code, and per jump how much the jumps before it grow (one more entry:
    /// all of them).
    relaxed: PVec<u8>,
    growth: Vec<u64>,
    /// For [`UnitStrings`].
    placed: PVec<u32>,
    order: PVec<u32>,
    /// Of the unit: [`UnitBuilder::scopes`] and [`UnitBuilder::functions`], empty.
    scopes: PVec<Scope>,
    functions: PVec<Option<FunctionCode>>,
}

impl Default for BuilderScratch {
    fn default() -> Self {
        Self {
            code: pvec(),
            labels: pvec(),
            jumps: pvec(),
            switches: Vec::new(),
            feedback: pvec(),
            handlers: Vec::new(),
            positions: pvec(),
            constants: pvec(),
            tables: Vec::new(),
            table_labels: Vec::new(),
            pool: StringPool::default(),
            string_consts: pvec(),
            function: 0,
            const_index: IdMap::default(),
            bigints: HashMap::new(),
            relaxed: pvec(),
            growth: Vec::new(),
            placed: pvec(),
            order: pvec(),
            scopes: pvec(),
            functions: pvec(),
        }
    }
}

/// A unit with more scopes has them in its own table from the start ([`UnitBuilder::reserve`]): a copy at the end
/// would be megabytes at the moment when a compile has the most memory. One with fewer gets a copy of the right
/// size, and the buffer stays for the next unit.
const SCOPES_COPIED: usize = 64;

/// The size of a [`FunctionCode`] in strings.
const FUNCTION_WEIGHT: usize = size_of::<FunctionCode>() / size_of::<UnitString>();

impl BuilderScratch {
    /// The most instructions or strings that the buffers have room for: for a caller that keeps
    /// them. A function counts as the strings that would fill its bytes.
    pub fn capacity(&self) -> usize {
        let strings = self.pool.capacity().max(self.bigints.capacity());
        let aux = self
            .growth
            .capacity()
            .max(self.switches.capacity())
            .max(self.handlers.capacity())
            .max(self.tables.capacity())
            .max(self.table_labels.capacity());
        strings
            .max(aux)
            .max(self.code.capacity() / 4)
            .max(self.functions.capacity() * FUNCTION_WEIGHT)
    }

    fn clear(&mut self) {
        self.code.clear();
        self.labels.clear();
        self.jumps.clear();
        self.switches.clear();
        self.feedback.clear();
        self.handlers.clear();
        self.positions.clear();
        self.constants.clear();
        self.tables.clear();
        self.table_labels.clear();
        self.const_index.clear();
        self.function = self.function.wrapping_add(1);
        if self.function == 0 {
            self.function = 1;
            self.string_consts.clear();
            self.bigints.clear();
        }
    }

    /// Returns any pool-backed buffers (`>= 256 KiB`) to the pool and drops oversized host-backed
    /// scratch vectors (`>= 64 KiB`) while keeping small buffers warm.
    pub fn release_pool(&mut self) {
        release_pool(&mut self.code);
        release_pool(&mut self.labels);
        release_pool(&mut self.jumps);
        release_host(&mut self.switches);
        release_pool(&mut self.feedback);
        release_host(&mut self.handlers);
        release_pool(&mut self.positions);
        release_pool(&mut self.constants);
        release_host(&mut self.tables);
        release_host(&mut self.table_labels);
        self.pool.release_pool();
        release_pool(&mut self.string_consts);
        self.const_index.release_pool();
        release_pool(&mut self.relaxed);
        release_host(&mut self.growth);
        release_pool(&mut self.placed);
        release_pool(&mut self.order);
        release_pool(&mut self.scopes);
        release_pool(&mut self.functions);
    }
}

/// A string of the unit under construction: its place among the strings that the functions of
/// the unit share ([`BuilderScratch`]). One text has one id. A string that no function uses does
/// not get into the unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextId(u32);

impl TextId {
    /// The id as a number.
    pub fn number(self) -> u32 {
        self.0
    }
}

impl BuilderScratch {
    /// The string `id`.
    pub fn text(&self, id: TextId) -> &UnitString {
        self.pool.get(id.0)
    }
}

/// The key of a constant that is not a string or a BigInt: the bits of a number, else a NaN that
/// is not canonical (no number has it) with a tag and the id.
fn const_key(c: &Constant) -> Option<u64> {
    let tagged = |tag: u64, id: u32| Some(0xffff_0000_0000_0000 | tag << 32 | u64::from(id));
    match c {
        Constant::Number(n) => Some(n.bits()),
        Constant::Function(id) => tagged(1, id.0),
        Constant::Scope(id) => tagged(2, id.0),
        Constant::Oddball(o) => tagged(3, *o as u32),
        _ => None,
    }
}

/// Builds the bytecode and side tables of one function.
#[derive(Clone, Debug)]
pub struct FunctionBuilder {
    meta: FunctionMeta,
    s: Box<BuilderScratch>,
    /// Instructions so far.
    count: u32,
    /// The last instruction (rule O13 B1).
    last: Option<Insn>,
    /// A label is bound after the last instruction (rule O13 B2).
    bound_here: bool,
    pending_position: Option<(u32, bool)>,
    throw_position: Option<u32>,
    next_register: u32,
    max_registers: u32,
    mapped_parameters: Option<KBox<MappedParameters>>,
    name: Option<TextId>,
    error: Option<BuildError>,
}

impl FunctionBuilder {
    /// A builder for a function with this metadata.
    pub fn new(meta: FunctionMeta) -> Self {
        Self::with_scratch(meta, Box::default())
    }

    /// [`FunctionBuilder::new`] with the buffers of an earlier builder
    /// ([`FunctionBuilder::finish_scratch`]). The output does not depend on them. For a unit,
    /// start with the buffers of its [`UnitBuilder::take_scratch`]: the functions then share
    /// its strings.
    pub fn with_scratch(meta: FunctionMeta, mut scratch: Box<BuilderScratch>) -> Self {
        scratch.clear();
        Self {
            meta,
            s: scratch,
            count: 0,
            last: None,
            bound_here: false,
            pending_position: None,
            throw_position: None,
            next_register: 0,
            max_registers: 0,
            mapped_parameters: None,
            name: None,
            error: None,
        }
    }

    /// (ABI 5.) Sets the mapped-parameter list ([`MappedParameters`]): for formal parameter
    /// `i`, the context slot of `scope` that holds it, or `None` when a later duplicate name
    /// shadows it. An empty `slots` clears the list. The verifier checks it against `scope`.
    pub fn set_mapped_parameters(&mut self, scope: ScopeId, slots: Vec<Option<u32>>) {
        self.set_mapped_parameters_slice(scope, &slots);
    }

    /// [`FunctionBuilder::set_mapped_parameters`] from a slice.
    pub fn set_mapped_parameters_slice(&mut self, scope: ScopeId, slots: &[Option<u32>]) {
        let some = !slots.is_empty();
        self.mapped_parameters = some.then(|| {
            let slots = kvec_from(slots);
            Box::new_in(MappedParameters { scope, slots }, Kept)
        });
    }

    /// Pre-reserves scratch buffers for a large function (best-effort, fallible) so megabyte
    /// tables do not double repeatedly without risking OOM abort on speculative capacity.
    pub fn reserve_scratch(
        &mut self,
        code: usize,
        constants: usize,
        positions: usize,
        feedback: usize,
        const_index: usize,
    ) {
        pvec_reserve(&mut self.s.code, code);
        pvec_reserve(&mut self.s.constants, constants);
        pvec_reserve(&mut self.s.positions, positions);
        pvec_reserve(&mut self.s.feedback, feedback);
        if const_index > 0 {
            self.s.const_index.try_reserve(const_index);
        }
    }

    /// The metadata.
    pub fn meta(&self) -> &FunctionMeta {
        &self.meta
    }

    fn fail(&mut self, e: BuildError) {
        if self.error.is_none() {
            self.error = Some(e);
        }
    }

    // ---- Registers ----

    /// Parameter register `a<index>`.
    pub fn parameter(&self, index: u32) -> Register {
        Register::parameter(index)
    }

    /// The receiver register.
    pub fn receiver(&self) -> Register {
        Register::RECEIVER
    }

    /// Allocates the next local register.
    pub fn new_register(&mut self) -> Register {
        self.new_register_list(1).first()
    }

    /// Allocates `count` consecutive local registers.
    pub fn new_register_list(&mut self, count: u32) -> RegisterList {
        let first = self.next_register;
        match first.checked_add(count) {
            Some(next) if next <= MAX_REGISTERS => {
                self.next_register = next;
                self.max_registers = self.max_registers.max(next);
            }
            _ => self.fail(BuildError::Limit("too many registers")),
        }
        RegisterList::new(first, count)
    }

    /// The current allocation state.
    pub fn register_mark(&self) -> RegisterMark {
        RegisterMark(self.next_register)
    }

    /// Frees every register allocated after `mark`. The frame keeps its maximum size.
    pub fn release_registers(&mut self, mark: RegisterMark) {
        if mark.0 > self.next_register {
            self.fail(BuildError::RegisterRelease);
        } else {
            self.next_register = mark.0;
        }
    }

    /// The frame size so far (largest number of locals ever allocated).
    pub fn register_count(&self) -> u32 {
        self.max_registers
    }

    // ---- Constants ----

    fn push_const(&mut self, c: Constant) -> ConstIndex {
        self.s.constants.push(c);
        ConstIndex(self.s.constants.len() as u32 - 1)
    }

    /// The constant `c`; one entry per value.
    fn add_const(&mut self, c: Constant) -> ConstIndex {
        let key = const_key(&c).expect("a constant with a key");
        if let Some(i) = self.s.const_index.get(key) {
            return ConstIndex(i);
        }
        let k = self.push_const(c);
        self.s.const_index.insert(key, k.0);
        k
    }

    fn pool_constant(&mut self, id: u32) -> ConstIndex {
        let s = &mut *self.s;
        let i = id as usize;
        if i >= s.string_consts.len() {
            s.string_consts.resize(s.pool.len(), (0, 0));
        }
        if let (function, k) = s.string_consts[i]
            && function == s.function
        {
            return ConstIndex(k);
        }
        s.string_consts[i] = (s.function, s.constants.len() as u32);
        self.push_const(Constant::String(StringId(id)))
    }

    /// A Number constant. Any NaN becomes the canonical NaN.
    pub fn number_constant(&mut self, v: f64) -> ConstIndex {
        self.add_const(Constant::Number(NumberBits::from_f64(v)))
    }

    /// A String constant.
    pub fn string_constant(&mut self, s: impl Into<UnitString>) -> ConstIndex {
        let id = self.string_id(s.into());
        self.id_constant(id)
    }

    /// A String constant. It allocates only when the unit does not have the string yet.
    pub fn text_constant(&mut self, s: &str) -> ConstIndex {
        let id = self.text_id(s);
        self.id_constant(id)
    }

    /// The id of a string. Not a constant yet.
    pub fn string_id(&mut self, s: UnitString) -> TextId {
        TextId(self.s.pool.intern(s))
    }

    /// The id of a text. It allocates only when the unit does not have the string yet.
    pub fn text_id(&mut self, s: &str) -> TextId {
        TextId(self.s.pool.intern_text(s))
    }

    /// The string `id`.
    pub fn text(&self, id: TextId) -> &UnitString {
        self.s.text(id)
    }

    /// The String constant of `id`.
    pub fn id_constant(&mut self, id: TextId) -> ConstIndex {
        self.pool_constant(id.0)
    }

    /// The String constant of `id`, if this function has it already.
    pub fn known_constant(&self, id: TextId) -> Option<ConstIndex> {
        let &(function, k) = self.s.string_consts.get(id.0 as usize)?;
        (function == self.s.function).then_some(ConstIndex(k))
    }

    /// The function name, in place of [`FunctionMeta::name`].
    pub fn set_name(&mut self, id: TextId) {
        self.name = Some(id);
    }

    /// A BigInt constant.
    pub fn bigint_constant(&mut self, v: BigIntConst) -> ConstIndex {
        let s = &mut *self.s;
        if let Some(&(function, k)) = s.bigints.get(&v)
            && function == s.function
        {
            return ConstIndex(k);
        }
        let new = (s.function, s.constants.len() as u32);
        s.bigints.insert(v.clone(), new);
        self.push_const(Constant::BigInt(v))
    }

    /// A nested-function constant for `CreateClosure`. `id` must be a direct child.
    pub fn function_constant(&mut self, id: FunctionId) -> ConstIndex {
        self.add_const(Constant::Function(id))
    }

    /// A scope constant for context creation.
    pub fn scope_constant(&mut self, id: ScopeId) -> ConstIndex {
        self.add_const(Constant::Scope(id))
    }

    /// An oddball constant (boilerplate values only).
    pub fn oddball_constant(&mut self, v: Oddball) -> ConstIndex {
        self.add_const(Constant::Oddball(v))
    }

    /// An array literal boilerplate. Elements refer to earlier constants; `None` = computed.
    pub fn array_boilerplate(&mut self, elements: Vec<Option<ConstIndex>>) -> ConstIndex {
        self.array_boilerplate_slice(&elements)
    }

    /// [`FunctionBuilder::array_boilerplate`] from a slice.
    pub fn array_boilerplate_slice(&mut self, elements: &[Option<ConstIndex>]) -> ConstIndex {
        self.push_const(Constant::ArrayBoilerplate(kvec_from(elements).into()))
    }

    /// True if element `i` of array boilerplate `k` is computed (not a constant in the boilerplate).
    pub fn computed_element(&self, k: ConstIndex, i: usize) -> bool {
        let Some(Constant::ArrayBoilerplate(elements)) = self.s.constants.get(k.0 as usize) else {
            return false;
        };
        matches!(elements.get(i), Some(None))
    }

    /// An object literal boilerplate: (key, value) with earlier constants; `None` = computed.
    pub fn object_boilerplate(
        &mut self,
        properties: Vec<(ConstIndex, Option<ConstIndex>)>,
    ) -> ConstIndex {
        self.object_boilerplate_slice(&properties)
    }

    /// [`FunctionBuilder::object_boilerplate`] from a slice.
    pub fn object_boilerplate_slice(
        &mut self,
        properties: &[(ConstIndex, Option<ConstIndex>)],
    ) -> ConstIndex {
        self.push_const(Constant::ObjectBoilerplate(kvec_from(properties).into()))
    }

    /// The key of property `i` of the object boilerplate `k`, if its value is computed.
    pub fn computed_property(&self, k: ConstIndex, i: usize) -> Option<TextId> {
        let constants = &self.s.constants;
        let Constant::ObjectBoilerplate(properties) = constants.get(k.0 as usize)? else {
            return None;
        };
        match properties.get(i)? {
            (key, None) => match constants[key.0 as usize] {
                Constant::String(id) => Some(TextId(id.0)),
                _ => None,
            },
            _ => None,
        }
    }

    /// A tagged-template description: (raw, cooked) per string; `None` cooked = undefined.
    pub fn template_object(
        &mut self,
        strings: Vec<(UnitString, Option<UnitString>)>,
    ) -> ConstIndex {
        self.template_object_iter(strings)
    }

    /// [`FunctionBuilder::template_object`] from any iterator.
    pub fn template_object_iter(
        &mut self,
        strings: impl IntoIterator<Item = (UnitString, Option<UnitString>)>,
    ) -> ConstIndex {
        let mut id = |s| StringId(self.s.pool.intern(s));
        let ids = strings
            .into_iter()
            .map(|(raw, cooked)| (id(raw), cooked.map(&mut id)))
            .collect_kept();
        self.push_const(Constant::TemplateObject(ids.into()))
    }

    /// A jump table with `len` entries for one `SwitchOnSmi` (or, later,
    /// `SwitchOnGeneratorState`). Bind each returned label to its case.
    pub fn jump_table(&mut self, len: u32) -> (ConstIndex, Vec<Label>) {
        let labels: Vec<Label> = (0..len).map(|_| self.new_label()).collect();
        let k = self.push_const(Constant::JumpTable(kvec().into()));
        self.s.tables.push((k.0, self.s.table_labels.len() as u32));
        self.s.table_labels.extend_from_slice(&labels);
        (k, labels)
    }

    // ---- Feedback ----

    /// Adds a feedback slot of `kind`.
    pub fn feedback_slot(&mut self, kind: FeedbackSlotKind) -> FeedbackSlot {
        self.s.feedback.push(kind);
        FeedbackSlot(self.s.feedback.len() as u32 - 1)
    }

    // ---- Labels, handlers, positions ----

    /// A new, unbound label.
    pub fn new_label(&mut self) -> Label {
        self.s.labels.push(UNBOUND);
        Label(self.s.labels.len() as u32 - 1)
    }

    /// Binds `label` to the next instruction emitted (or to the end of the code).
    pub fn bind(&mut self, label: Label) {
        let at = self.s.code.len() as u32;
        self.bound_here = true;
        match &mut self.s.labels[label.index()] {
            slot @ &mut UNBOUND => *slot = at,
            _ => self.fail(BuildError::LabelBoundTwice(label)),
        }
    }

    /// Where `label` is bound: a number that grows with each instruction emitted before it. Two
    /// labels with no instruction between them give the same number. `None`: not bound.
    pub fn label_position(&self, label: Label) -> Option<u32> {
        let at = self.s.labels.get(label.index()).copied();
        at.filter(|&at| at != UNBOUND)
    }

    /// A new label bound to the next instruction (a loop header for `JumpLoop`).
    pub fn bound_label(&mut self) -> Label {
        let l = self.new_label();
        self.bind(l);
        l
    }

    /// Adds an exception handler: a throw in `start..end` jumps to `target` with the
    /// exception in the accumulator and the context restored from `context`. The table is
    /// sorted at `finish` (start asc, end desc, stable). Add an outer handler before its inner
    /// ones (at try entry, as V8 does): for two equal ranges the later one is the inner one.
    pub fn add_handler(
        &mut self,
        start: Label,
        end: Label,
        target: Label,
        context: Register,
        kind: HandlerKind,
    ) {
        self.s.handlers.push(PendingHandler {
            start,
            end,
            target,
            context,
            kind,
        });
    }

    /// The next instruction gets a statement position at source byte `offset`.
    pub fn set_statement_position(&mut self, offset: u32) {
        self.pending_position = Some((offset, true));
    }

    /// The next instruction gets an expression position, unless a statement position is
    /// already pending (the statement position wins, as in V8).
    pub fn set_expression_position(&mut self, offset: u32) {
        if !matches!(self.pending_position, Some((_, true))) {
            self.pending_position = Some((offset, false));
        }
    }

    /// From now on, an instruction that may throw ([`OpcodeFlags::THROWS`]) and has no pending
    /// position gets an expression position at source byte `offset`; `None` turns this off.
    /// BytecodeGen sets it to the expression it is generating, so every throwing instruction
    /// has its own position entry (M0 exit 7: a throw reports file:line:col).
    pub fn set_throw_position(&mut self, offset: Option<u32>) {
        self.throw_position = offset;
    }

    /// Number of instructions emitted so far.
    pub fn instruction_count(&self) -> u32 {
        self.count
    }

    // ---- Emit ----

    /// Emits `opcode` with operands from the typed emitters (generic form, used by tests and
    /// tools; BytecodeGen calls the typed emitters).
    pub fn emit(&mut self, opcode: Opcode, operands: &[PendingOperand]) -> &mut Self {
        let info = opcode.info();
        if info.flags.contains(OpcodeFlags::RESERVED) || info.flags.contains(OpcodeFlags::PREFIX) {
            self.fail(BuildError::ReservedOpcode(opcode));
            return self;
        }
        if operands.len() != info.operands.len() {
            self.fail(BuildError::Operand {
                opcode,
                operand: operands.len().min(info.operands.len()),
            });
            return self;
        }
        let mut words = [0; MAX_OPERANDS];
        for (k, (o, spec)) in operands.iter().zip(info.operands).enumerate() {
            let word = match (spec.kind, o.0) {
                (OperandKind::RegList | OperandKind::RegOutList, Pending::List { first, len }) => {
                    let count = operands.get(k + 1);
                    matches!(count, Some(PendingOperand(Pending::Value(n))) if *n == len)
                        .then_some(first)
                }
                (OperandKind::RegPair | OperandKind::RegOutPair, Pending::List { first, len }) => {
                    (len == 2).then_some(first)
                }
                (OperandKind::RegOutTriple, Pending::List { first, len }) => {
                    (len == 3).then_some(first)
                }
                (OperandKind::JumpFwd | OperandKind::JumpBack, Pending::Label(l)) => Some(l.0),
                (
                    OperandKind::RegList
                    | OperandKind::RegOutList
                    | OperandKind::RegPair
                    | OperandKind::RegOutPair
                    | OperandKind::RegOutTriple
                    | OperandKind::JumpFwd
                    | OperandKind::JumpBack,
                    Pending::Value(_),
                ) => None,
                (_, Pending::Value(v)) => Some(v),
                _ => None,
            };
            let Some(word) = word else {
                self.fail(BuildError::Operand { opcode, operand: k });
                return self;
            };
            words[k] = word;
        }
        self.emit_words(opcode, &words);
        self
    }

    /// [`emit`](Self::emit) for an opcode with a typed emitter and operands that have the right
    /// types: the caller made them from typed values. A word is the encoded value; for a list,
    /// a pair or a triple its first register; for a jump the [`Label::index`]. The words after
    /// the last operand are not used.
    #[doc(hidden)]
    pub fn emit_words(&mut self, opcode: Opcode, words: &[u32; MAX_OPERANDS]) {
        let form = &FORMS[opcode as usize];
        debug_assert!(!form.flags.contains(OpcodeFlags::RESERVED));
        debug_assert!(!form.flags.contains(OpcodeFlags::PREFIX));
        // The bits that the scalable operands need. One operand after the other: the caller has
        // just written the words, and a wider load would wait for those stores.
        let mut need = 0;
        for (bits, &w) in form.bits[..usize::from(form.count)].iter().zip(words) {
            need |= bits.of(w);
        }
        if self.s.code.len() > MAX_CODE {
            self.fail(CODE_LIMIT);
            return;
        }
        let s = &mut *self.s;
        let insn = Insn {
            opcode,
            scale: OperandScale::for_unsigned(need),
            at: s.code.len() as u32,
        };
        let position = self.pending_position.take().or_else(|| {
            form.flags
                .contains(OpcodeFlags::THROWS)
                .then_some(self.throw_position)
                .flatten()
                .map(|src| (src, false))
        });
        if let Some((src, stmt)) = position {
            s.positions.push(PositionEntry {
                bytecode_offset: insn.at,
                source_offset: src,
                is_statement: stmt,
            });
        }
        if form.jump {
            s.jumps.push(PendingJump {
                insn,
                index: self.count,
                label: Label(words[0]),
                grown: insn.scale,
                before_target: 0,
            });
        } else if form.flags.contains(OpcodeFlags::SWITCH) {
            for (spec, &v) in opcode.info().operands.iter().zip(words) {
                if spec.kind == OperandKind::Const {
                    s.switches.push((insn, self.count, v));
                }
            }
        }
        encode(&mut s.code, opcode, insn.scale, words);
        self.count += 1;
        self.last = Some(insn);
        self.bound_here = false;
    }

    // ---- Finish ----

    /// Resolves labels, picks the smallest jump scales (jump relaxation) and builds the side
    /// tables.
    pub fn finish(self) -> Result<FunctionCode, BuildError> {
        let (code, scratch) = self.finish_scratch();
        code.map(|code| code.with_strings(scratch))
    }

    /// [`FunctionBuilder::finish`] with the buffers, for the next function. They hold the strings
    /// of the code: the unit of the code must get them ([`UnitBuilder::give_scratch`]).
    pub fn finish_scratch(self) -> (Result<FunctionCode, BuildError>, Box<BuilderScratch>) {
        let mut s = self.s;
        let tables = match self.error {
            Some(e) => Err(e),
            None => s.finish_tables(),
        };
        let code = tables.map(|t| FunctionCode {
            meta: self.meta,
            name: self.name,
            register_count: self.max_registers,
            bytecode: t.bytecode,
            constants: t.constants,
            strings: None,
            feedback_slots: t.feedback_slots,
            handlers: t.handlers,
            positions: t.positions,
            mapped_parameters: self.mapped_parameters,
        });
        (code, s)
    }
}

/// What the buffers give to a [`FunctionCode`].
struct Tables {
    bytecode: KVec<u8>,
    constants: KVec<Constant>,
    feedback_slots: KVec<FeedbackSlotKind>,
    handlers: KVec<Handler>,
    positions: KVec<PositionEntry>,
}

impl BuilderScratch {
    fn finish_tables(&mut self) -> Result<Tables, BuildError> {
        let s = self;
        let relax = s.write_short_jumps()?;
        // Jump tables: exactly one switch each; entries are later instructions.
        let mut table_user: Vec<Option<(Insn, u32)>> = Vec::new();
        if !s.switches.is_empty() {
            table_user.resize(s.constants.len(), None);
            for &(insn, index, c) in &s.switches {
                // The verifier reports a bad index.
                if let Some(user) = table_user.get_mut(c as usize)
                    && user.replace((insn, index)).is_some()
                {
                    return Err(BuildError::JumpTableUse(ConstIndex(c)));
                }
            }
        }
        for (i, &(c, _)) in s.tables.iter().enumerate() {
            let Some((user, index)) = table_user.get(c as usize).copied().flatten() else {
                return Err(BuildError::JumpTableUse(ConstIndex(c)));
            };
            for &l in s.table_labels(i) {
                let t = s.bound(l)?;
                if t <= user.at || t as usize >= s.code.len() {
                    return Err(BuildError::JumpDirection {
                        opcode: user.opcode,
                        instruction: index,
                    });
                }
            }
        }
        if relax {
            s.relax()?;
        }
        // Jump tables become offsets from their switch instruction.
        for i in 0..s.tables.len() {
            let c = s.tables[i].0 as usize;
            let (user, _) = table_user[c].expect("checked above");
            let base = s.final_offset(user.at, relax);
            let mut t = Vec::with_capacity_in(s.table_labels(i).len(), Kept);
            for &l in s.table_labels(i) {
                t.push(s.final_offset(s.bound(l)?, relax) - base);
            }
            s.constants[c] = Constant::JumpTable(t.into());
        }
        let mut constants = Vec::with_capacity_in(s.constants.len(), Kept);
        while let Some(c) = s.constants.pop() {
            constants.push(c);
        }
        constants.reverse();
        // Handlers, sorted (start asc, end desc); stable for equal ranges.
        let mut handlers = Vec::with_capacity_in(s.handlers.len(), Kept);
        for h in &s.handlers {
            handlers.push(Handler {
                start: s.final_offset(s.bound(h.start)?, relax),
                end: s.final_offset(s.bound(h.end)?, relax),
                target: s.final_offset(s.bound(h.target)?, relax),
                context: h.context,
                kind: h.kind,
            });
        }
        handlers.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
        Ok(Tables {
            bytecode: kvec_from(&s.code),
            constants,
            feedback_slots: kvec_from(&s.feedback),
            handlers,
            positions: kvec_from(&s.positions),
        })
    }
}

const CODE_LIMIT: BuildError = BuildError::Limit("bytecode larger than 2 GiB");

/// The bits of an operand that its scale must hold, as an unsigned value: the scale of an
/// instruction is [`OperandScale::for_unsigned`] of the bits of all its operands together. For a
/// signed value `v`: `2 * v`, or `2 * !v` if it is negative (127 and -128 give 254, 128 and -129
/// give 256). 0 for an operand of a fixed size.
#[derive(Clone, Copy)]
struct Bits {
    /// All ones for a signed operand.
    signed: u32,
    /// All ones for a scalable operand.
    scalable: u32,
}

impl Bits {
    const NONE: Self = Self {
        signed: 0,
        scalable: 0,
    };

    const fn new(kind: OperandKind) -> Self {
        Self {
            signed: if kind.is_signed() { u32::MAX } else { 0 },
            scalable: if kind.is_scalable() { u32::MAX } else { 0 },
        }
    }

    #[inline(always)]
    const fn of(self, value: u32) -> u32 {
        let sign = ((value as i32) >> 31) as u32 & self.signed;
        ((value ^ sign) << (self.signed & 1)) & self.scalable
    }
}

/// What [`FunctionBuilder::emit_words`] needs to know of an opcode.
#[derive(Clone, Copy)]
struct Form {
    flags: OpcodeFlags,
    /// Operand 0 is a jump distance. `finish` writes it: its word is a label, and its bits are
    /// [`Bits::NONE`].
    jump: bool,
    /// The number of operands.
    count: u8,
    bits: [Bits; MAX_OPERANDS],
}

/// [`Form`] of every opcode, computed from the opcode table at compile time.
static FORMS: [Form; OPCODE_COUNT] = {
    let mut t = [Form {
        flags: OPCODES[0].flags,
        jump: false,
        count: 0,
        bits: [Bits::NONE; MAX_OPERANDS],
    }; OPCODE_COUNT];
    let mut op = 0;
    while op < OPCODE_COUNT {
        let info = &OPCODES[op];
        t[op].flags = info.flags;
        t[op].count = info.operands.len() as u8;
        let mut k = 0;
        while k < info.operands.len() {
            let kind = info.operands[k].kind;
            if matches!(kind, OperandKind::JumpFwd | OperandKind::JumpBack) {
                assert!(k == 0);
                t[op].jump = true;
            } else {
                t[op].bits[k] = Bits::new(kind);
            }
            k += 1;
        }
        op += 1;
    }
    t
};

/// Appends one instruction.
fn encode<A: std::alloc::Allocator>(
    code: &mut Vec<u8, A>,
    opcode: Opcode,
    scale: OperandScale,
    values: &[u32; MAX_OPERANDS],
) {
    // Four bytes at the place of each operand: the next operand, or the cut at the end, takes
    // back the bytes that this one does not have. The place of an operand that the opcode does
    // not have is the end. The bytes go straight to their place: a copy from a buffer would wait
    // for the small stores into it.
    const ROOM: usize = 32;
    const _: () = assert!(MAX_INSTRUCTION_SIZE + 4 <= ROOM);
    let start = code.len();
    code.extend_from_slice(&[0; ROOM]);
    let bytes = &mut code[start..start + ROOM];
    match Opcode::prefix_for(scale) {
        Some(p) => {
            bytes[0] = p as u8;
            bytes[1] = opcode as u8;
        }
        None => bytes[0] = opcode as u8,
    }
    for (k, v) in values.iter().enumerate() {
        let at = operand_at(opcode, scale, k);
        bytes[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    code.truncate(start + instruction_size(opcode, scale));
}

impl BuilderScratch {
    /// The labels of jump table `i`.
    fn table_labels(&self, i: usize) -> &[Label] {
        let from = self.tables[i].1 as usize;
        match self.tables.get(i + 1) {
            Some(next) => &self.table_labels[from..next.1 as usize],
            None => &self.table_labels[from..],
        }
    }

    /// The code offset of `l`, as `emit` saw it.
    fn bound(&self, l: Label) -> Result<u32, BuildError> {
        match self.labels[l.index()] {
            UNBOUND => Err(BuildError::UnboundLabel(l)),
            at => Ok(at),
        }
    }

    /// Checks the jump directions and writes each distance that fits the scale of its
    /// instruction. True if one does not fit: then `relax` writes them all.
    fn write_short_jumps(&mut self) -> Result<bool, BuildError> {
        let mut relax = false;
        for i in 0..self.jumps.len() {
            let PendingJump {
                insn, index, label, ..
            } = self.jumps[i];
            let t = self.bound(label)?;
            let ok = match insn.opcode.info().operands[0].kind {
                OperandKind::JumpFwd => t > insn.at && (t as usize) < self.code.len(),
                _ => t <= insn.at,
            };
            if !ok {
                return Err(BuildError::JumpDirection {
                    opcode: insn.opcode,
                    instruction: index,
                });
            }
            let distance = t.abs_diff(insn.at);
            if OperandScale::for_unsigned(distance) > insn.scale {
                relax = true;
            } else {
                write_distance(&mut self.code, insn, distance);
            }
        }
        Ok(relax)
    }

    /// Grows jumps to a fixpoint. Sizes only grow, so distances only grow, so the loop ends and
    /// every scale is minimal. Then it moves the code and the positions, and writes every
    /// distance.
    fn relax(&mut self) -> Result<(), BuildError> {
        let grows = |j: &PendingJump| {
            let op = j.insn.opcode;
            (instruction_size(op, j.grown) - instruction_size(op, j.insn.scale)) as u64
        };
        for i in 0..self.jumps.len() {
            let t = self.bound(self.jumps[i].label)?;
            let before = self.jumps.partition_point(|j| j.insn.at < t);
            self.jumps[i].before_target = before as u32;
        }
        loop {
            self.growth.clear();
            let mut sum = 0;
            for j in &self.jumps {
                self.growth.push(sum);
                sum += grows(j);
            }
            self.growth.push(sum);
            let mut changed = false;
            for (j, before) in self.jumps.iter_mut().zip(&self.growth) {
                let t = self.labels[j.label.index()];
                let to = u64::from(t) + self.growth[j.before_target as usize];
                let d = to.abs_diff(u64::from(j.insn.at) + before);
                let need = OperandScale::for_unsigned(u32::try_from(d).unwrap_or(u32::MAX));
                if need > j.grown {
                    j.grown = need;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let sum = self.growth[self.jumps.len()];
        if self.code.len() as u64 + sum > MAX_CODE as u64 {
            return Err(CODE_LIMIT);
        }
        // The code: a jump that grew is encoded again, the bytes between two of them are copied.
        self.relaxed.clear();
        pvec_reserve(&mut self.relaxed, self.code.len() + sum as usize + 32);
        let mut from = 0;
        for j in self.jumps.iter().filter(|j| j.grown > j.insn.scale) {
            let at = j.insn.at as usize;
            self.relaxed.extend_from_slice(&self.code[from..at]);
            let values = values_at(&self.code, j.insn);
            encode(&mut self.relaxed, j.insn.opcode, j.grown, &values);
            from = at + instruction_size(j.insn.opcode, j.insn.scale);
        }
        self.relaxed.extend_from_slice(&self.code[from..]);
        std::mem::swap(&mut self.code, &mut self.relaxed);
        for (j, before) in self.jumps.iter().zip(&self.growth) {
            let t = self.labels[j.label.index()];
            let to = u64::from(t) + self.growth[j.before_target as usize];
            let at = u64::from(j.insn.at) + before;
            let insn = Insn {
                opcode: j.insn.opcode,
                scale: j.grown,
                at: at as u32,
            };
            write_distance(&mut self.code, insn, to.abs_diff(at) as u32);
        }
        // The positions are in code order, as the jumps.
        let mut i = 0;
        for p in &mut self.positions {
            while i < self.jumps.len() && self.jumps[i].insn.at < p.bytecode_offset {
                i += 1;
            }
            p.bytecode_offset += self.growth[i] as u32;
        }
        Ok(())
    }

    /// Where the instruction at `at` in the code of `emit` is in the final code (`relaxed`: after
    /// `relax`).
    fn final_offset(&self, at: u32, relaxed: bool) -> u32 {
        if !relaxed {
            return at;
        }
        at + self.growth[self.jumps.partition_point(|j| j.insn.at < at)] as u32
    }
}

/// Writes the distance operand of the jump `insn`.
fn write_distance(code: &mut [u8], insn: Insn, distance: u32) {
    let at = insn.at as usize + operand_at(insn.opcode, insn.scale, 0);
    let n = insn.scale.bytes();
    code[at..at + n].copy_from_slice(&distance.to_le_bytes()[..n]);
}

/// The operands of `insn` in `code`.
fn values_at(code: &[u8], insn: Insn) -> [u32; MAX_OPERANDS] {
    let mut values = [0; MAX_OPERANDS];
    for (k, spec) in insn.opcode.info().operands.iter().enumerate() {
        let at = insn.at as usize + operand_at(insn.opcode, insn.scale, k);
        values[k] = read_operand(&code[at..], spec.kind, insn.scale) as u32;
    }
    values
}

/// Only emittable opcodes get a typed emitter: tt-munch the flags for `Prefix`/`Reserved`.
macro_rules! if_emittable {
    ([] $($body:tt)*) => { $($body)* };
    ([Reserved $(, $rest:ident)*] $($body:tt)*) => {};
    ([Prefix $(, $rest:ident)*] $($body:tt)*) => {};
    ([$first:ident $(, $rest:ident)*] $($body:tt)*) => { if_emittable!([$($rest),*] $($body)*); };
}

macro_rules! define_emitters {
    ( []
      $( $(#[$doc:meta])* $name:ident = $code:literal, $snake:ident, acc: $acc:ident,
         flags: [$($flag:ident),*],
         operands: ($($oname:ident : $okind:ident $(($oparam:tt))?),*); )*
    ) => {
        /// Typed emitters: one method per emittable opcode, named after the opcode's snake
        /// name, with one argument per operand.
        impl FunctionBuilder {
            $(
                if_emittable! { [$($flag),*]
                    $(#[$doc])*
                    #[allow(clippy::too_many_arguments)]
                    pub fn $snake(&mut self $(, $oname: operand_type!($okind))*) -> &mut Self {
                        self.emit(Opcode::$name, &[$( IntoOperand::into_pending($oname) ),*])
                    }
                }
            )*
        }
    };
}

crate::for_each_opcode!(define_emitters []);

/// A finished function, ready for [`UnitBuilder::set_function`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionCode {
    meta: FunctionMeta,
    /// The name, in place of the one in `meta`; an id as in `constants`.
    name: Option<TextId>,
    register_count: u32,
    bytecode: KVec<u8>,
    /// The strings are ids of `strings`, or of the pool that `finish_scratch` gave back.
    constants: KVec<Constant>,
    strings: Option<Box<StringPool>>,
    feedback_slots: KVec<FeedbackSlotKind>,
    handlers: KVec<Handler>,
    positions: KVec<PositionEntry>,
    mapped_parameters: Option<KBox<MappedParameters>>,
}

impl FunctionCode {
    /// The code `LdaUndefined; Throw` with the constants `numbers`: that of a [`FunctionBuilder`]
    /// with these 3 steps, and no buffers. A lazy unit has it for each function that is not
    /// compiled yet ([`crate::is_stub`]). `numbers`: no two are equal.
    pub fn stub(meta: FunctionMeta, numbers: &[f64]) -> Self {
        let number = |&n: &f64| Constant::Number(NumberBits::from_f64(n));
        Self {
            meta,
            name: None,
            register_count: 0,
            bytecode: kvec_from(&[Opcode::LdaUndefined as u8, Opcode::Throw as u8]),
            constants: numbers.iter().map(number).collect_kept(),
            strings: None,
            feedback_slots: kvec(),
            handlers: kvec(),
            positions: kvec(),
            mapped_parameters: None,
        }
    }

    /// The code with the strings of its buffers ([`FunctionBuilder::finish_scratch`]), for a unit
    /// that does not get the buffers.
    pub fn with_strings(self, scratch: Box<BuilderScratch>) -> Self {
        Self {
            strings: Some(Box::new(scratch.pool)),
            ..self
        }
    }

    /// The encoded bytecode.
    pub fn bytecode(&self) -> &[u8] {
        &self.bytecode
    }

    /// The frame size.
    pub fn register_count(&self) -> u32 {
        self.register_count
    }

    /// The metadata.
    pub fn meta(&self) -> &FunctionMeta {
        &self.meta
    }
}

/// Unit-wide options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnitOptions {
    /// Code kind of the entry function.
    pub code_kind: CodeKind,
    /// Top-level strictness (true for modules).
    pub strict: bool,
    /// TS flags for TypeScript source (H3); `None` for JavaScript.
    pub typescript: Option<TsFlags>,
    /// Engine build id (not covered by the content hash).
    pub engine_build_id: [u8; 16],
    /// Embed the source text (always for AOT units, H5).
    pub embed_source: bool,
}

/// The name of a slot of a scope around the function of a fragment unit, when that function does
/// not use the name of the slot (`function_request.rs`). No binding has it.
pub const BLANK_NAME: &str = "";

/// Builds a [`CompiledUnit`] from finished functions.
#[derive(Clone, Debug)]
pub struct UnitBuilder {
    opts: UnitOptions,
    source_hash: SourceHash,
    source_len: u32,
    source: Option<SourceText>,
    /// The slot names are ids of the pool in `scratch`.
    scopes: PVec<Scope>,
    /// All scopes, in place of `scopes`: a unit with more than [`SCOPES_COPIED`].
    many_scopes: Option<KVec<Scope>>,
    /// `None` from `take_scratch` to `give_scratch`.
    scratch: Option<Box<BuilderScratch>>,
    functions: PVec<Option<FunctionCode>>,
    hints: Option<Vec<u8>>,
    module_records: Option<ModuleRecords<UnitString>>,
    /// [`CompiledUnit::places`].
    places: KVec<(ScopeId, KBox<[u32]>)>,
    /// Of [`UnitBuilder::fragment_of`]: the names of the outer scopes are the last strings.
    fragment: bool,
    error: Option<BuildError>,
}

impl UnitBuilder {
    /// A builder for the unit compiled from the decoded `source`.
    pub fn new(source: &str, opts: UnitOptions) -> Self {
        Self::with_scratch(source, opts, Box::default())
    }

    /// [`UnitBuilder::new`] with the buffers of an earlier unit ([`UnitBuilder::finish_scratch`]):
    /// the unit does not depend on them.
    pub fn with_scratch(source: &str, opts: UnitOptions, scratch: Box<BuilderScratch>) -> Self {
        if opts.embed_source {
            return Self::with_text(source.into(), opts, scratch);
        }
        // Without its text the unit cannot take the hash later.
        let hash = sha256(source.as_bytes()).into();
        Self::of_source(hash, source.len(), None, opts, scratch)
    }

    /// [`UnitBuilder::with_scratch`] for a unit that has its source (`opts.embed_source`): `text`
    /// itself, not a copy.
    pub fn with_text(text: SourceText, opts: UnitOptions, scratch: Box<BuilderScratch>) -> Self {
        debug_assert!(opts.embed_source);
        Self::of_source(SourceHash::of(&text), text.len(), Some(text), opts, scratch)
    }

    fn of_source(
        source_hash: SourceHash,
        len: usize,
        source: Option<SourceText>,
        opts: UnitOptions,
        mut scratch: Box<BuilderScratch>,
    ) -> Self {
        let source_len = u32::try_from(len);
        let mut b = Self {
            opts,
            source_hash,
            source_len: source_len.unwrap_or(0),
            source,
            scopes: std::mem::replace(&mut scratch.scopes, pvec()),
            many_scopes: None,
            functions: std::mem::replace(&mut scratch.functions, pvec()),
            scratch: Some(scratch),
            hints: None,
            module_records: None,
            places: kvec(),
            fragment: false,
            error: None,
        };
        if source_len.is_err() {
            b.error = Some(BuildError::Limit("source larger than 4 GiB"));
        }
        b
    }

    /// A builder for a fragment unit of `unit` (`function_request.rs`): the source text, its hash
    /// and the header are those of `unit`. The text is not copied and not hashed again. The names
    /// that only the outer scopes have come last in the string table: the VM needs no atoms for
    /// them. `scratch` is new or of an earlier [`UnitBuilder::finish_scratch`]; the unit does not
    /// depend on it.
    pub fn fragment_of(unit: &CompiledUnit, mut scratch: Box<BuilderScratch>) -> Self {
        let h = &unit.header;
        let opts = UnitOptions {
            code_kind: h.code_kind,
            strict: h.strict,
            typescript: h.typescript,
            engine_build_id: h.engine_build_id,
            embed_source: false,
        };
        Self {
            opts,
            source_hash: h.source_hash.clone(),
            source_len: h.source_len,
            source: unit.source.clone(),
            scopes: std::mem::replace(&mut scratch.scopes, pvec()),
            many_scopes: None,
            functions: std::mem::replace(&mut scratch.functions, pvec()),
            scratch: Some(scratch),
            hints: None,
            module_records: None,
            places: kvec(),
            fragment: true,
            error: None,
        }
    }

    /// The source length in bytes.
    pub fn source_len(&self) -> u32 {
        self.source_len
    }

    /// Reserves room for `scopes` more scope descriptors and `functions` more functions
    /// (a capacity hint: the unit does not change).
    pub fn reserve(&mut self, scopes: usize, functions: usize) {
        let all = self.scopes.len() + scopes;
        if let Some(many) = &mut self.many_scopes {
            many.reserve_exact(scopes);
        } else if all > SCOPES_COPIED {
            let mut many = Vec::with_capacity_in(all, Kept);
            many.extend(std::mem::replace(&mut self.scopes, pvec()));
            self.many_scopes = Some(many);
        } else {
            // The buffer of the next unit too: no growth step by step.
            self.scopes.reserve_exact(SCOPES_COPIED - self.scopes.len());
        }
        pvec_reserve(&mut self.functions, functions);
    }

    /// Reserves room in the unit's string pool and unit-string maps for at least `names` unique strings.
    pub fn reserve_strings(&mut self, names: usize) {
        if let Some(s) = &mut self.scratch {
            s.pool.reserve(names);
            pvec_reserve(&mut s.string_consts, names);
            pvec_reserve(&mut s.order, names);
        }
    }

    fn add(&mut self, scope: Scope) -> ScopeId {
        let index = match &mut self.many_scopes {
            Some(many) => {
                many.push(scope);
                many.len() - 1
            }
            None => {
                self.scopes.push(scope);
                self.scopes.len() - 1
            }
        };
        ScopeId(index as u32)
    }

    /// Adds a scope descriptor. `outer` must be an earlier scope.
    ///
    /// # Panics
    ///
    /// Panics between [`UnitBuilder::take_scratch`] and [`UnitBuilder::give_scratch`].
    pub fn add_scope(
        &mut self,
        kind: ScopeKind,
        flags: ScopeFlags,
        outer: Option<ScopeId>,
        slots: Vec<(UnitString, VariableMode)>,
    ) -> ScopeId {
        self.push_scope(kind, flags, outer, slots, |pool, name| pool.intern(name))
    }

    /// [`UnitBuilder::add_scope`] with the slot names as texts.
    ///
    /// # Panics
    ///
    /// As [`UnitBuilder::add_scope`].
    pub fn add_scope_texts<'t>(
        &mut self,
        kind: ScopeKind,
        flags: ScopeFlags,
        outer: Option<ScopeId>,
        slots: impl IntoIterator<Item = (&'t str, VariableMode)>,
    ) -> ScopeId {
        self.push_scope(kind, flags, outer, slots, StringPool::intern_text)
    }

    /// Adds a copy of `scope`, a scope around the function of a fragment unit, below `outer`.
    /// `name` gives the names that the function can use, by slot; a slot with `None` gets
    /// [`BLANK_NAME`].
    ///
    /// # Panics
    ///
    /// As [`UnitBuilder::add_scope`].
    pub fn add_scope_around<'t>(
        &mut self,
        scope: &Scope,
        outer: Option<ScopeId>,
        mut name: impl FnMut(usize) -> Option<&'t str>,
    ) -> ScopeId {
        let scratch = self.scratch.as_mut().expect("the unit has its buffers");
        let pool = &mut scratch.pool;
        let mut blank = None;
        let slots = scope.slots.iter().enumerate().map(|(i, slot)| {
            let id = match name(i) {
                Some(name) => pool.intern_text(name),
                None => *blank.get_or_insert_with(|| pool.intern_text(BLANK_NAME)),
            };
            ScopeSlot {
                name: StringId(id),
                mode: slot.mode,
            }
        });
        let slots = slots.collect_kept();
        self.add(Scope {
            outer,
            slots,
            kind: scope.kind,
            flags: scope.flags,
        })
    }

    /// Adds `scope`, a scope around the function of a fragment unit of a file, below `outer`, with
    /// only the `slots` that the function can use: the context slot of each one in ascending order,
    /// and its name.
    ///
    /// # Panics
    ///
    /// As [`UnitBuilder::add_scope`].
    pub fn add_part_of_scope<'t>(
        &mut self,
        scope: &Scope,
        outer: Option<ScopeId>,
        slots: impl IntoIterator<Item = (u32, &'t str, VariableMode)>,
    ) -> ScopeId {
        let scratch = self.scratch.as_mut().expect("the unit has its buffers");
        let pool = &mut scratch.pool;
        let slot = |(place, name, mode)| {
            let name = StringId(pool.intern_text(name));
            (ScopeSlot { name, mode }, place)
        };
        let (slots, places): (Vec<_>, Vec<_>) = slots.into_iter().map(slot).unzip();
        let (slots, places) = (kvec_from(&slots), kvec_from(&places));
        let id = self.add(Scope {
            outer,
            slots,
            kind: scope.kind,
            flags: scope.flags,
        });
        self.places.push((id, places.into()));
        id
    }

    fn push_scope<N>(
        &mut self,
        kind: ScopeKind,
        flags: ScopeFlags,
        outer: Option<ScopeId>,
        slots: impl IntoIterator<Item = (N, VariableMode)>,
        intern: impl Fn(&mut StringPool, N) -> u32,
    ) -> ScopeId {
        let scratch = self.scratch.as_mut().expect("the unit has its buffers");
        let slots = slots
            .into_iter()
            .map(|(name, mode)| ScopeSlot {
                name: StringId(intern(&mut scratch.pool, name)),
                mode,
            })
            .collect_kept();
        self.add(Scope {
            kind,
            flags,
            outer,
            slots,
        })
    }

    /// The buffers for the builders of the functions of this unit, with its strings
    /// ([`FunctionBuilder::with_scratch`], then [`FunctionBuilder::finish_scratch`]). Add every
    /// scope before this call, and give the buffers back before `finish`.
    ///
    /// # Panics
    ///
    /// Panics at a second call without [`UnitBuilder::give_scratch`].
    pub fn take_scratch(&mut self) -> Box<BuilderScratch> {
        self.scratch.take().expect("the unit has its buffers")
    }

    /// Gives the buffers back after the last function.
    pub fn give_scratch(&mut self, scratch: Box<BuilderScratch>) {
        self.scratch = Some(scratch);
    }

    /// Sets the code of function `id` (its preorder index).
    pub fn set_function(&mut self, id: FunctionId, code: FunctionCode) {
        let i = id.index();
        if i >= self.functions.len() {
            self.functions.resize(i + 1, None);
        }
        if self.functions[i].is_some() {
            if self.error.is_none() {
                self.error = Some(BuildError::DuplicateFunction(id));
            }
            return;
        }
        self.functions[i] = Some(code);
    }

    /// Sets the hint section bytes (format owned by `ep9_facts`).
    pub fn set_hints(&mut self, bytes: Vec<u8>) {
        self.hints = Some(bytes);
    }

    /// (ABI 5.) Sets the module records of a module unit. Without this call a module unit gets
    /// empty records. Their strings are interned after the function strings.
    pub fn set_module_records(&mut self, records: ModuleRecords<UnitString>) {
        self.module_records = Some(records);
    }

    /// Interns strings, assembles the unit and verifies it.
    pub fn finish(self) -> Result<VerifiedUnit, BuildError> {
        self.finish_scratch().0
    }

    /// [`UnitBuilder::finish`], and the buffers for [`UnitBuilder::fragment_of`].
    pub fn finish_scratch(
        mut self,
    ) -> (
        Result<VerifiedUnit, BuildError>,
        Option<Box<BuilderScratch>>,
    ) {
        let mut scratch = self.scratch.take();
        let unit = self.finish_in(scratch.as_deref_mut());
        if let Some(scratch) = &mut scratch {
            scratch.pool.clear();
            scratch.scopes.clear();
            scratch.functions.clear();
        }
        (unit, scratch)
    }

    fn finish_in(
        mut self,
        scratch: Option<&mut BuilderScratch>,
    ) -> Result<VerifiedUnit, BuildError> {
        if let Some(e) = self.error {
            return Err(e);
        }
        let Some(scratch) = scratch else {
            return Err(BuildError::Limit("the buffers of the unit are not back"));
        };
        let mut scopes = match self.many_scopes {
            Some(scopes) => {
                self.scopes.clear();
                scopes
            }
            None => {
                let mut scopes = Vec::with_capacity_in(self.scopes.len(), Kept);
                while let Some(s) = self.scopes.pop() {
                    scopes.push(s);
                }
                scopes.reverse();
                scopes
            }
        };
        scratch.scopes = self.scopes;
        let (pool, placed, order) = (&mut scratch.pool, &mut scratch.placed, &mut scratch.order);
        let mut strings = UnitStrings::new(pool, placed, order);
        if !self.fragment {
            for slot in scopes.iter_mut().flat_map(|s| &mut s.slots) {
                slot.name = strings.place(slot.name.0);
            }
        }
        let mut functions = Vec::with_capacity_in(self.functions.len(), Kept);
        for (i, slot) in self.functions.iter_mut().enumerate() {
            let Some(f) = slot.take() else {
                return Err(BuildError::MissingFunction(FunctionId(i as u32)));
            };
            // The ids of a function with a pool of its own, as ids of the unit pool.
            let own: Option<Vec<u32>> = f.strings.map(|p| {
                let own = p.into_strings().into_iter();
                own.map(|s| strings.pool.intern(s)).collect()
            });
            let mut place = |s: &mut StringId| {
                let id = own.as_ref().map_or(s.0, |own| own[s.index()]);
                *s = strings.place(id);
            };
            let name = match (f.name, f.meta.name) {
                (Some(id), _) => {
                    let mut name = StringId(id.0);
                    place(&mut name);
                    Some(name)
                }
                (None, Some(name)) => Some(strings.intern(name)),
                (None, None) => None,
            };
            let mut place = |s: &mut StringId| {
                let id = own.as_ref().map_or(s.0, |own| own[s.index()]);
                *s = strings.place(id);
            };
            let mut constants = f.constants;
            for c in &mut constants {
                match c {
                    Constant::String(s) => place(s),
                    Constant::TemplateObject(t) => {
                        for (raw, cooked) in t.iter_mut() {
                            place(raw);
                            if let Some(cooked) = cooked {
                                place(cooked);
                            }
                        }
                    }
                    _ => {}
                }
            }
            functions.push(Function {
                kind: f.meta.kind,
                flags: f.meta.flags,
                name,
                parent: f.meta.parent,
                outer_scope: f.meta.outer_scope,
                source_start: f.meta.source_start,
                source_end: f.meta.source_end,
                parameter_count: f.meta.parameter_count,
                length: f.meta.length,
                register_count: f.register_count,
                bytecode: f.bytecode,
                constants,
                feedback_slots: f.feedback_slots,
                handlers: f.handlers,
                positions: f.positions.into(),
                mapped_parameters: f.mapped_parameters,
            });
        }
        self.functions.clear();
        scratch.functions = self.functions;
        if self.fragment {
            // Most of the slots around the function have the blank name, one after the other.
            let mut last = None;
            for slot in scopes.iter_mut().rev().flat_map(|s| &mut s.slots) {
                slot.name = match last {
                    Some((name, id)) if name == slot.name => id,
                    _ => {
                        let id = strings.place(slot.name.0);
                        last = Some((slot.name, id));
                        id
                    }
                };
            }
        }
        let module_records = match (self.module_records, self.opts.code_kind) {
            (Some(m), _) => Some(m.map_strings(|s| strings.intern(s))),
            (None, CodeKind::Module) => Some(ModuleRecords::default()),
            (None, _) => None,
        };
        let unit = CompiledUnit {
            header: UnitHeader {
                code_kind: self.opts.code_kind,
                strict: self.opts.strict,
                typescript: self.opts.typescript,
                engine_build_id: self.opts.engine_build_id,
                source_hash: self.source_hash,
                source_len: self.source_len,
            },
            strings: strings.finish(),
            scopes,
            functions,
            source: self.source,
            hints: self.hints,
            module_records,
            places: self.places,
        };
        verify(unit).map_err(BuildError::Verify)
    }
}

/// The string table of the unit: the strings of the pool that the unit uses, in the order of
/// their first use ([`UnitBuilder::finish`]).
struct UnitStrings<'p> {
    pool: &'p mut StringPool,
    /// Per pool id: the id in the unit, or [`UNPLACED`].
    placed: &'p mut PVec<u32>,
    /// The pool ids in unit order.
    order: &'p mut PVec<u32>,
}

const UNPLACED: u32 = u32::MAX;

impl<'p> UnitStrings<'p> {
    fn new(pool: &'p mut StringPool, placed: &'p mut PVec<u32>, order: &'p mut PVec<u32>) -> Self {
        let n = pool.len();
        if placed.capacity() < n {
            *placed = pvec_filled(UNPLACED, n);
        } else {
            placed.clear();
            placed.resize(n, UNPLACED);
        }
        order.clear();
        pvec_reserve(order, n);
        Self {
            pool,
            placed,
            order,
        }
    }

    fn intern(&mut self, s: UnitString) -> StringId {
        let id = self.pool.intern(s);
        self.place(id)
    }

    /// The unit id of string `id` of the pool.
    fn place(&mut self, id: u32) -> StringId {
        let i = id as usize;
        if i >= self.placed.len() {
            self.placed.resize(self.pool.len(), UNPLACED);
        }
        if self.placed[i] == UNPLACED {
            self.placed[i] = self.order.len() as u32;
            self.order.push(id);
        }
        StringId(self.placed[i])
    }

    fn finish(self) -> KVec<UnitString> {
        let strings = self.order.iter().map(|&id| self.pool.take(id));
        strings.collect_kept()
    }
}

// ---- Rule O13: the fused `Star` (the STAR-DST probe, DL M11-P3-PICK) ----

impl FunctionBuilder {
    /// Rule O13 of the register optimizer: emits `Star dst` by fusing it into the last
    /// instruction, if the last instruction is a load of `family` (1: `GetNamedProperty`;
    /// 2: also `LdaCurrentContextSlot`, `LdaContextSlot` and their immutable forms, which
    /// load the same way) and these conditions hold:
    ///
    /// - B1: an instruction was emitted, and its opcode is in `family`;
    /// - B2: no [`bind`](Self::bind) since that instruction (no label is on the `Star`, used or
    ///   not);
    /// - B3: no position is pending (the `Star` would take a position entry);
    /// - B4: every scalable operand of the load, and `dst`, fits [`OperandScale::Single`].
    ///
    /// Then the opcode of the last instruction becomes its `*Star` twin with `dst` appended as
    /// the last operand, and the call returns true. The instruction index, the position entry
    /// of the load and the instruction count do not change. Else nothing changes and the call
    /// returns false: emit the `Star` then.
    pub fn fuse_star(&mut self, dst: Register, family: u8) -> bool {
        self.fuse_star_relaxed(dst, family, 0)
    }

    /// Test hook (the T2 mutants of the front end): [`fuse_star`](Self::fuse_star) with the
    /// conditions of `skip` not tested (bit 0: B2, bit 1: B3, bit 2: B4). With a set bit the
    /// output can be wrong; production code calls `fuse_star`.
    #[doc(hidden)]
    pub fn fuse_star_relaxed(&mut self, dst: Register, family: u8, skip: u8) -> bool {
        let Some(last) = self.last else {
            return false;
        };
        let twin = match (last.opcode, family) {
            (Opcode::GetNamedProperty, 1 | 2) => Opcode::GetNamedPropertyStar,
            (Opcode::LdaCurrentContextSlot | Opcode::LdaImmutableCurrentContextSlot, 2) => {
                Opcode::LdaCurrentContextSlotStar
            }
            (Opcode::LdaContextSlot | Opcode::LdaImmutableContextSlot, 2) => {
                Opcode::LdaContextSlotStar
            }
            _ => return false,
        };
        if skip & 1 == 0 && self.bound_here {
            return false;
        }
        if skip & 2 == 0 && self.pending_position.is_some() {
            return false;
        }
        let dst = dst.to_operand() as u32;
        let bits = Bits::new(OperandKind::RegOut).of(dst);
        let scale = last.scale.max(OperandScale::for_unsigned(bits));
        if skip & 4 == 0 && scale != OperandScale::Single {
            return false;
        }
        let code = &mut self.s.code;
        let end = code.len() as u32;
        let mut values = values_at(code, last);
        values[last.opcode.info().operands.len()] = dst;
        code.truncate(last.at as usize);
        encode(code, twin, scale, &values);
        if self.bound_here {
            // Only without B2: the label stays on the next instruction.
            let new_end = code.len() as u32;
            for l in self.s.labels.iter_mut().filter(|l| **l == end) {
                *l = new_end;
            }
        }
        self.last = Some(Insn {
            opcode: twin,
            scale,
            at: last.at,
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::Instructions;

    fn script_unit(src: &str) -> UnitBuilder {
        UnitBuilder::new(
            src,
            UnitOptions {
                code_kind: CodeKind::Script,
                strict: false,
                typescript: None,
                engine_build_id: [0; 16],
                embed_source: true,
            },
        )
    }

    fn entry(src_len: u32) -> FunctionBuilder {
        FunctionBuilder::new(FunctionMeta::entry(CodeKind::Script, false, src_len))
    }

    #[test]
    fn minimal_unit() {
        let src = "1";
        let mut b = entry(1);
        b.set_statement_position(0);
        b.lda_smi(1).return_();
        let code = b.finish().unwrap();
        assert_eq!(
            code.bytecode(),
            &[Opcode::LdaSmi as u8, 1, Opcode::Return as u8]
        );
        let mut u = script_unit(src);
        u.set_function(FunctionId(0), code);
        let v = u.finish().unwrap();
        assert_eq!(v.functions.len(), 1);
        assert_eq!(v.functions[0].positions.len(), 1);
    }

    /// The lists of a unit builder stay with the buffers and do not change a unit, also after a unit
    /// that fails. The unit has its scopes in memory of their size.
    #[test]
    fn units_one_after_the_other_in_the_same_lists() {
        // A chain of `n` scopes around `n` functions; function 0 only with `whole`.
        let unit = |n: u32, whole: bool, scratch: Box<BuilderScratch>| {
            let opts = script_unit("").opts;
            let mut u = UnitBuilder::with_scratch("abc", opts, scratch);
            u.reserve(n as usize, n as usize);
            for i in 0..n {
                let (kind, outer) = match i.checked_sub(1) {
                    None => (ScopeKind::Script, None),
                    Some(outer) => (ScopeKind::Block, Some(ScopeId(outer))),
                };
                let name = format!("v{i}");
                let slots = [(&name[..], VariableMode::Let)];
                let slots = slots.into_iter().take(usize::from(i > 0));
                u.add_scope_texts(kind, ScopeFlags::default(), outer, slots);
            }
            for i in (u32::from(!whole)..n).rev() {
                let meta = FunctionMeta::entry(CodeKind::Script, false, 3);
                let meta = if i == 0 {
                    meta
                } else {
                    FunctionMeta {
                        kind: FunctionKind::Normal,
                        parent: Some(FunctionId(0)),
                        outer_scope: Some(ScopeId(i)),
                        ..meta
                    }
                };
                u.set_function(FunctionId(i), FunctionCode::stub(meta, &[f64::from(i)]));
            }
            u.finish_scratch()
        };
        let sizes = [1, 3, 64, 65, 2, 300, 1, 64];
        let new = |n| unit(n, true, Box::default()).0;
        for before in [None, Some(3), Some(100)] {
            let mut scratch = Some(Box::<BuilderScratch>::default());
            for n in sizes {
                if let Some(n) = before {
                    let (made, buffers) = unit(n, false, scratch.take().unwrap());
                    assert_eq!(made, Err(BuildError::MissingFunction(FunctionId(0))));
                    scratch = buffers;
                }
                let (made, buffers) = unit(n, true, scratch.take().unwrap());
                assert_eq!(made, new(n));
                assert_eq!(made.unwrap().into_inner().scopes.capacity(), n as usize);
                let buffers = buffers.unwrap();
                assert!(buffers.scopes.is_empty() && buffers.functions.is_empty());
                assert!(buffers.capacity() >= n as usize * FUNCTION_WEIGHT);
                scratch = Some(buffers);
            }
        }
    }

    /// The unit has the text that it is given, and not a copy.
    #[test]
    fn a_unit_shares_its_text() {
        let text: SourceText = "abc".into();
        let mut u = UnitBuilder::with_text(text.clone(), script_unit("").opts, Box::default());
        let meta = FunctionMeta::entry(CodeKind::Script, false, 3);
        u.set_function(FunctionId(0), FunctionCode::stub(meta.clone(), &[]));
        let shared = u.finish().unwrap();
        assert!(shared.source.as_ref().unwrap().is_same(&text));
        let mut u = script_unit("abc");
        u.set_function(FunctionId(0), FunctionCode::stub(meta, &[]));
        assert_eq!(u.finish().unwrap(), shared);
    }

    #[test]
    fn throw_position_marks_only_throwing_instructions() {
        let src = "a.b";
        let mut b = entry(3);
        b.set_statement_position(0);
        b.set_throw_position(Some(2));
        let r = b.new_register();
        let k = b.string_constant("b");
        let s = b.feedback_slot(FeedbackSlotKind::LoadNamed);
        // LdaUndefined: statement position; Star: none (cannot throw);
        // GetNamedProperty: the default throw position.
        b.lda_undefined().star(r).get_named_property(r, k, s);
        // An explicit expression position wins over the default.
        b.set_expression_position(1);
        b.get_named_property(r, k, s);
        b.set_throw_position(None);
        b.get_named_property(r, k, s).return_();
        let code = b.finish().unwrap();
        let mut u = script_unit(src);
        u.set_function(FunctionId(0), code);
        let v = u.finish().unwrap();
        let p: Vec<_> = v.functions[0]
            .positions
            .iter()
            .map(|p| (p.bytecode_offset, p.source_offset, p.is_statement))
            .collect();
        assert_eq!(p, vec![(0, 0, true), (3, 2, false), (7, 1, false)]);
    }

    #[test]
    fn operand_scales_are_minimal() {
        let mut b = entry(0);
        b.lda_smi(127)
            .lda_smi(128)
            .lda_smi(-129)
            .lda_smi(40000)
            .lda_smi(-1);
        b.return_();
        let code = b.finish().unwrap();
        let scales: Vec<_> = Instructions::new(code.bytecode())
            .map(|i| i.unwrap().scale)
            .collect();
        use OperandScale::*;
        assert_eq!(scales, vec![Single, Wide, Wide, ExtraWide, Single, Single]);
    }

    #[test]
    fn jump_relaxation() {
        // A forward jump over 300 bytes needs Wide; a short one stays Single.
        let mut b = entry(0);
        let far = b.new_label();
        let near = b.new_label();
        b.jump_if_true(near);
        b.bind(near);
        b.jump_if_false(far);
        for _ in 0..150 {
            b.lda_smi(1);
        }
        b.bind(far);
        let header = b.bound_label();
        let slot = b.feedback_slot(FeedbackSlotKind::JumpLoop);
        b.lda_zero();
        b.jump_loop(header, 0, slot);
        let code = b.finish().unwrap();
        let insns: Vec<_> = Instructions::new(code.bytecode())
            .map(|i| i.unwrap())
            .collect();
        assert_eq!(insns[0].scale, OperandScale::Single);
        assert_eq!(insns[0].jump_target(), Some(insns[1].offset));
        assert_eq!(insns[1].scale, OperandScale::Wide);
        assert_eq!(insns[1].jump_target(), Some(insns[152].offset));
        let jl = insns.last().unwrap();
        assert_eq!(jl.opcode, Opcode::JumpLoop);
        assert_eq!(jl.jump_target(), Some(insns[152].offset));
    }

    /// Random code with many jumps near the 255 and 65,535 byte limits, against the plain
    /// algorithm: every size again after each jump that grows. Labels, positions and handlers
    /// move with the code. The buffers go from one function to the next.
    #[test]
    fn jump_relaxation_equals_the_plain_fixpoint() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut scratch = Box::default();
        let (mut wide, mut extra_wide) = (0, 0);
        for round in 0..300 {
            let n = [40, 200, 600, if round < 40 { 40_000 } else { 600 }][round % 4];
            let mut b = FunctionBuilder::with_scratch(
                FunctionMeta::entry(CodeKind::Script, false, 1 << 20),
                std::mem::take(&mut scratch),
            );
            let slot = b.feedback_slot(FeedbackSlotKind::JumpLoop);
            let ctx = b.new_register();
            // Per instruction: its label, its size without a jump, the target of its jump.
            let labels: Vec<Label> = (0..=n).map(|_| b.new_label()).collect();
            let mut insns: Vec<(Opcode, usize, Option<usize>)> = Vec::new();
            for i in 0..n {
                b.bind(labels[i]);
                b.set_statement_position(i as u32);
                let reach = if random(8) == 0 { n as u64 } else { 130 };
                let near = 1 + random(reach) as usize;
                match random(4) {
                    0 if i + 2 < n => {
                        let to = (i + near).min(n - 1);
                        b.jump_if_true(labels[to]);
                        insns.push((Opcode::JumpIfTrue, 2, Some(to)));
                    }
                    1 => {
                        let to = i.saturating_sub(near - 1);
                        b.jump_loop(labels[to], 0, slot);
                        insns.push((Opcode::JumpLoop, 4, Some(to)));
                    }
                    k => {
                        let v = [1, 300, 70_000][random(3) as usize * usize::from(k == 2)];
                        b.lda_smi(v);
                        let size = [2, 4, 6][usize::from(v > 127) + usize::from(v > 32_767)];
                        insns.push((Opcode::LdaSmi, size, None));
                    }
                }
            }
            b.bind(labels[n]);
            b.return_();
            insns.push((Opcode::Return, 1, None));
            let ends = [random(n as u64) as usize, n];
            b.add_handler(
                labels[0],
                labels[ends[0].max(1)],
                labels[n],
                ctx,
                HandlerKind::Caught,
            );
            let (code, buffers) = b.finish_scratch();
            scratch = buffers;
            let code = code.unwrap();

            let mut size: Vec<usize> = insns.iter().map(|i| i.1).collect();
            let mut at = vec![0; insns.len() + 1];
            loop {
                for i in 0..insns.len() {
                    at[i + 1] = at[i] + size[i];
                }
                let before = size.clone();
                for (i, &(op, _, to)) in insns.iter().enumerate() {
                    if let Some(to) = to {
                        let scale = OperandScale::for_unsigned(at[i].abs_diff(at[to]) as u32);
                        size[i] = size[i].max(op.info().size(scale));
                    }
                }
                if size == before {
                    break;
                }
            }
            let decoded: Vec<_> = Instructions::new(&code.bytecode)
                .map(|i| i.unwrap())
                .collect();
            assert_eq!(decoded.len(), insns.len());
            assert_eq!(code.bytecode.len(), at[insns.len()]);
            for (i, d) in decoded.iter().enumerate() {
                assert_eq!((d.opcode, d.offset as usize), (insns[i].0, at[i]));
                assert_eq!(d.jump_target(), insns[i].2.map(|to| at[to] as u32));
                wide += usize::from(d.scale == OperandScale::Wide && insns[i].2.is_some());
                extra_wide +=
                    usize::from(d.scale == OperandScale::ExtraWide && insns[i].2.is_some());
            }
            let positions: Vec<usize> = code
                .positions
                .iter()
                .map(|p| p.bytecode_offset as usize)
                .collect();
            assert_eq!(positions, at[..n]);
            let h = code.handlers[0];
            assert_eq!(
                (h.end as usize, h.target as usize),
                (at[ends[0].max(1)], at[n])
            );
        }
        assert!(wide > 1000 && extra_wide > 100, "{wide} {extra_wide}");
    }

    #[test]
    fn build_errors() {
        // Unbound label.
        let mut b = entry(0);
        let l = b.new_label();
        b.jump(l);
        assert_eq!(b.finish().unwrap_err(), BuildError::UnboundLabel(l));
        // Backward Jump is not allowed.
        let mut b = entry(0);
        let l = b.bound_label();
        b.jump(l);
        assert!(matches!(b.finish(), Err(BuildError::JumpDirection { .. })));
        // List length differs from the count.
        let mut b = entry(0);
        let f = b.new_register();
        let args = b.new_register_list(2);
        let s = b.feedback_slot(FeedbackSlotKind::Call);
        b.call_undefined_receiver(f, args, 3, s);
        assert!(matches!(
            b.finish(),
            Err(BuildError::Operand { operand: 1, .. })
        ));
        // Reserved opcodes have no typed emitter; the generic path rejects them.
        let mut b = entry(0);
        b.emit(Opcode::TailCall, &[]);
        assert_eq!(
            b.finish().unwrap_err(),
            BuildError::ReservedOpcode(Opcode::TailCall)
        );
        // Releasing above the allocation.
        let mut b = entry(0);
        let m = b.register_mark();
        b.new_register();
        let m2 = b.register_mark();
        b.release_registers(m);
        b.release_registers(m2);
        assert_eq!(b.finish().unwrap_err(), BuildError::RegisterRelease);
    }

    #[test]
    fn constants_are_deduplicated_in_order() {
        let mut b = entry(0);
        let a = b.string_constant("a");
        let n = b.number_constant(1.5);
        let a2 = b.string_constant(UnitString::new("a"));
        let nan1 = b.number_constant(f64::NAN);
        let nan2 = b.number_constant(-f64::NAN);
        let z = b.number_constant(0.0);
        let mz = b.number_constant(-0.0);
        assert_eq!((a, n, a2), (ConstIndex(0), ConstIndex(1), ConstIndex(0)));
        assert_eq!(nan1, nan2);
        assert_ne!(z, mz);
    }

    /// The functions of a unit share the table of BigInts: a function gets the constants that it
    /// gets alone, and the start of a function does not clear the table (one function with n
    /// BigInts and n small functions took n * n steps).
    #[test]
    fn functions_share_the_bigint_table() {
        let add = |b: &mut FunctionBuilder, values: &[u64]| -> Vec<u32> {
            b.string_constant("first");
            let one = |&v: &u64| {
                b.bigint_constant(BigIntConst::new(v % 2 == 1, &[v, v / 7]))
                    .0
            };
            values.iter().map(one).collect()
        };
        let many: Vec<u64> = (0..1000).collect();
        let functions: [&[u64]; 6] = [&many, &[1], &[], &[999, 1, 999, 2000], &[1, 1], &many];
        let mut scratch: Box<BuilderScratch> = Box::default();
        // The function numbers start again on the way.
        scratch.function = u32::MAX - 3;
        for (i, values) in functions.into_iter().enumerate() {
            let meta = FunctionMeta::entry(CodeKind::Script, false, 0);
            let mut b = FunctionBuilder::with_scratch(meta, scratch);
            let mut alone = entry(0);
            assert_eq!(add(&mut b, values), add(&mut alone, values), "function {i}");
            assert_eq!(b.s.constants, alone.s.constants, "function {i}");
            b.lda_undefined().return_();
            let (code, s) = b.finish_scratch();
            code.unwrap();
            scratch = s;
            let kept = [1000, 1000, 1000, 3, 3, 1001][i];
            assert_eq!(scratch.bigints.len(), kept, "function {i}");
        }
    }

    #[test]
    fn registers_and_marks() {
        let mut b = entry(0);
        let r0 = b.new_register();
        let m = b.register_mark();
        let list = b.new_register_list(3);
        assert_eq!(r0, Register::local(0));
        assert_eq!(list.first(), Register::local(1));
        b.release_registers(m);
        let r1 = b.new_register();
        assert_eq!(r1, Register::local(1));
        assert_eq!(b.register_count(), 4);
    }

    #[test]
    fn handlers_sorted_and_strings_interned_in_id_order() {
        let src = "try { x } catch (e) {}";
        let mut b = entry(src.len() as u32);
        let ctx = b.new_register();
        let (outer_s, inner_s, inner_e, outer_e, h_in, h_out) = (
            b.new_label(),
            b.new_label(),
            b.new_label(),
            b.new_label(),
            b.new_label(),
            b.new_label(),
        );
        // Inner handler added first; the table must still be outer first.
        b.add_handler(inner_s, inner_e, h_in, ctx, HandlerKind::Caught);
        b.add_handler(outer_s, outer_e, h_out, ctx, HandlerKind::Uncaught);
        b.bind(outer_s);
        b.lda_zero();
        b.bind(inner_s);
        let name = b.string_constant("x");
        let slot = b.feedback_slot(FeedbackSlotKind::LoadGlobal);
        b.lda_global(name, slot);
        b.bind(inner_e);
        b.lda_zero();
        b.bind(outer_e);
        b.return_();
        b.bind(h_in);
        b.return_();
        b.bind(h_out);
        b.re_throw();
        let code = b.finish().unwrap();
        let mut u = script_unit(src);
        // Function names are interned after scopes, in function-id order.
        let scope = u.add_scope(
            ScopeKind::Script,
            ScopeFlags::default(),
            None,
            vec![(UnitString::new("x"), VariableMode::Var)],
        );
        assert_eq!(scope, ScopeId(0));
        u.set_function(FunctionId(0), code);
        let v = u.finish().unwrap();
        let hs = &v.functions[0].handlers;
        assert_eq!(hs.len(), 2);
        assert!(hs[0].start <= hs[1].start && hs[0].end >= hs[1].end);
        assert_eq!(hs[0].kind, HandlerKind::Uncaught);
        assert_eq!(v.strings, vec![UnitString::new("x")]);
    }

    /// [`FunctionCode::stub`] against a builder: the same function in a unit.
    #[test]
    fn a_stub_is_what_a_builder_makes() {
        let numbers = [f64::from(7) * 4_294_967_296.0 + 3.0, 0.0, -3.0];
        let unit = |stub: &dyn Fn(FunctionMeta) -> FunctionCode| {
            let mut unit = script_unit("function f() {}");
            let mut main = entry(15);
            main.string_constant("x");
            main.lda_undefined().return_();
            unit.set_function(FunctionId(0), main.finish().unwrap());
            let meta = FunctionMeta {
                kind: FunctionKind::Normal,
                name: Some("f".into()),
                parent: Some(FunctionId(0)),
                ..FunctionMeta::entry(CodeKind::Script, false, 15)
            };
            unit.set_function(FunctionId(1), stub(meta));
            unit.finish().expect("a unit")
        };
        let made = unit(&|meta| FunctionCode::stub(meta, &numbers));
        assert!(crate::is_stub(&made.functions[1]));
        let built = unit(&|meta| {
            let mut b = FunctionBuilder::new(meta);
            for n in numbers {
                b.number_constant(n);
            }
            b.lda_undefined();
            b.throw();
            b.finish().expect("a stub")
        });
        assert_eq!(made, built);
    }

    #[test]
    fn missing_and_duplicate_functions() {
        let mut u = script_unit("");
        let mut b = entry(0);
        b.lda_undefined().return_();
        let code = b.finish().unwrap();
        u.set_function(FunctionId(1), code.clone());
        assert_eq!(
            u.clone().finish().unwrap_err(),
            BuildError::MissingFunction(FunctionId(0))
        );
        u.set_function(FunctionId(1), code);
        assert_eq!(
            u.finish().unwrap_err(),
            BuildError::DuplicateFunction(FunctionId(1))
        );
    }

    #[test]
    fn release_pool_drops_oversized_host_scratch() {
        let mut s = BuilderScratch::default();
        s.growth.reserve(20_000);
        s.table_labels.reserve(20_000);
        assert!(s.capacity() >= 20_000);
        s.release_pool();
        assert_eq!(s.growth.capacity(), 0);
        assert_eq!(s.table_labels.capacity(), 0);
        assert_eq!(s.capacity(), 0);
    }
}

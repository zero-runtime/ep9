//! The bytecode verifier (H2). It runs on every unit before the VM sees it: on builder output
//! and on every deserialized unit.
//!
//! A [`VerifiedUnit`] guarantees (the interpreter may read without checks):
//!
//! | Rule | Detail |
//! |---|---|
//! | Decoding | Every instruction decodes, inside its function; no undefined, `Illegal` or reserved opcode; a generator opcode only in a function with the `GENERATOR` or `ASYNC` flag (ABI 3) |
//! | Prefixes | A prefix precedes an opcode with a scalable operand; never two; never a larger scale than the operands need |
//! | Registers | Local `r<i>`: `i < register_count`. Parameter `a<k>`: `k < parameter_count`. Lists, pairs (read or written) and triples: locals only, inside the frame; an empty list is `r0, 0` |
//! | Constants | Index in range; the kind matches the operand (`Const(..)` parameter) |
//! | Feedback | Slot index in range; the slot kind matches the operand (`Slot(..)` parameter) |
//! | Flags | `Flag8`/`Flag16` use only defined bits; `TypeOfLiteral` and `Runtime` ids are defined; `CallRuntime` and `CallRuntimeForPair` pass the arity; a function that returns a pair only through `CallRuntimeForPair`, every other one only through `CallRuntime` |
//! | Jumps | Target is an instruction start in the same function. Only `JumpLoop` goes backward (or to itself); all other jumps and every jump-table entry go forward |
//! | Fall-through | The last instruction is a terminator, so execution never runs off the end |
//! | Contexts | `CreateFunctionContext`/`CreateEvalContext` slot count equals the scope's slot count |
//! | Handlers | Ranges on instruction starts, nested or disjoint, ordered (start asc, end desc); target an instruction start at or after the range end, so a throw only goes forward and every loop inside a function passes a `JumpLoop` (an interrupt poll); context register is a local |
//! | Positions | Bytecode offsets strictly increase and are instruction starts; source offsets <= source length |
//! | Entry frame | Function 0 only, kind = the unit's code kind, 0 parameters, no arguments object, rest parameter or new.target. Every other function is not an entry kind and is a closure target only of its parent |
//! | Tree | Function ids are a preorder of the parent links; scopes point only to earlier scopes |
//! | Reader rules | Strings are canonical; scope and function flags use only defined bits. The reader checks the same, so a verified unit loads back |
//! | Parameter env (ABI 5) | `PARAMETER_ENV` only with `CALLS_SLOPPY_EVAL`, on a `Function` scope that is not strict |
//! | Mapped parameters (ABI 5) | A list only in a function that has `CreateMappedArguments` and makes a context of the list's scope with `CreateFunctionContext`, and always in such a function with formal parameters; one entry per formal parameter; the scope is a `Function` scope with `NEEDS_CONTEXT`; each slot is in that scope and holds a `var`; no slot twice |
//! | Module records (ABI 5) | Present exactly in a module unit; string ids and request indices in range; attribute keys sorted (UTF-16 code units) and unique; module cells not 0 |
//!
//! Not checked (VM duty, ADR H02 open questions): context slot and depth against the actual
//! context chain (only a unit-wide bound is checked), module cell indices (only "not 0" is
//! checked), register initialization.

use std::cell::Cell;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::beside::{HASH_BESIDE, MORE_THREADS, beside, share};
use crate::decode::{DecodeError, decode_at};
use crate::feedback::{RuntimeId, TypeOfLiteral};
use crate::opcodes::{MAX_OPERANDS, OPCODE_COUNT, OPCODES, Opcode, OpcodeFlags};
use crate::operand::{ConstOperand, OperandKind, OperandParam, OperandScale, Register};
use crate::unit::{
    CodeKind, CompiledUnit, Constant, ExportImportName, Function, FunctionFlags, FunctionKind,
    ImportName, ScopeFlags, ScopeKind, VariableMode, VerifiedUnit,
};

/// Largest `register_count` of a function.
pub const MAX_REGISTERS: u32 = 1 << 24;
/// Largest `parameter_count` of a function (V8 also allows 65534 formal parameters).
pub const MAX_PARAMETERS: u32 = 65534;

/// What the verifier found wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifyErrorKind {
    /// The unit has no function.
    NoFunctions,
    /// A module unit is not strict, or a strict function has a sloppy child, or the entry's
    /// strictness differs from the header.
    Strictness,
    /// The embedded source does not match the header's length or hash.
    Source,
    /// A function kind breaks the entry rule (function 0 = the code kind; others not entry).
    EntryKind,
    /// The entry function breaks a frame rule.
    EntryFrame(&'static str),
    /// Parent links are not a preorder tree.
    Tree,
    /// A string id is out of range.
    StringId(u32),
    /// String `n` is UTF-16 but fits Latin-1 (not canonical).
    NonCanonicalString(u32),
    /// Scope `n` sets undefined flag bits.
    ScopeFlags(u32),
    /// A scope id is out of range, or a scope's outer scope is not earlier.
    ScopeId(u32),
    /// Function flags set undefined bits or do not fit the function kind.
    FunctionFlags,
    /// Source range out of order or past the source length.
    SourceRange,
    /// Too many registers or parameters, or `length > parameter_count`.
    Limits,
    /// The function has no bytecode.
    EmptyBytecode,
    /// Bytes do not decode.
    Decode(DecodeError),
    /// A prefix is larger than the operands need.
    NonMinimalScale,
    /// `Illegal` or a reserved opcode.
    ReservedOpcode(Opcode),
    /// A generator opcode in a function that is neither a generator nor async (ABI 3).
    GeneratorOpcode(Opcode),
    /// Operand `n` is an invalid register, list, pair or triple.
    Register(usize),
    /// Operand `n` is an invalid constant index or names the wrong constant kind.
    ConstantOperand(usize),
    /// Operand `n` is an invalid feedback slot or names the wrong slot kind.
    FeedbackSlot(usize),
    /// Operand `n` sets undefined flag bits or names an undefined enum value.
    FlagValue(usize),
    /// `CallRuntime` argument count differs from the runtime function's arity.
    RuntimeArity,
    /// `CallRuntime` names a function that returns a pair, or `CallRuntimeForPair` one that
    /// does not.
    RuntimePair,
    /// Operand `n` is a jump to a bad target or in a bad direction.
    Jump(usize),
    /// Entry `n` of a jump table goes to a bad target.
    JumpTable(usize),
    /// Operand `n` is a context slot or depth out of range, or a context slot count differs
    /// from its scope.
    Context(usize),
    /// The last instruction can fall through.
    FallsOffEnd,
    /// Constant pool entry is invalid.
    Constant(u32, &'static str),
    /// Handler table entry is invalid.
    Handler(u32, &'static str),
    /// Position table entry is invalid.
    Position(u32, &'static str),
    /// The mapped-parameter list is invalid (ABI 5).
    MappedParameters(&'static str),
    /// The module records are invalid (ABI 5).
    ModuleRecords(&'static str),
}

/// A verifier error with its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyError {
    /// Function id, if the error is inside a function.
    pub function: Option<u32>,
    /// Bytecode offset, if the error is at an instruction.
    pub offset: Option<u32>,
    /// What is wrong.
    pub kind: VerifyErrorKind,
}

impl core::fmt::Display for VerifyError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if let Some(func) = self.function {
            write!(f, "f{func}: ")?;
        }
        if let Some(off) = self.offset {
            write!(f, "@{off}: ")?;
        }
        write!(f, "{:?}", self.kind)
    }
}

impl std::error::Error for VerifyError {}

fn unit_err<T>(kind: VerifyErrorKind) -> Result<T, VerifyError> {
    Err(VerifyError {
        function: None,
        offset: None,
        kind,
    })
}

/// Verifies `unit` and wraps it as a [`VerifiedUnit`].
pub fn verify(unit: CompiledUnit) -> Result<VerifiedUnit, VerifyError> {
    verify_ref(&unit)?;
    Ok(VerifiedUnit::passed(unit))
}

/// Verifies `unit` in place.
pub fn verify_ref(unit: &CompiledUnit) -> Result<(), VerifyError> {
    let mut scan = SCAN.take();
    let result = verify_unit(unit, &mut scan);
    let used = [
        scan.chain.capacity(),
        scan.starts.bits.capacity(),
        scan.targets.capacity(),
    ];
    if used.iter().all(|&n| n <= SCAN_KEPT) {
        SCAN.set(scan);
    }
    result
}

fn verify_unit(unit: &CompiledUnit, scan: &mut Scan) -> Result<(), VerifyError> {
    let h = &unit.header;
    if unit.functions.is_empty() {
        return unit_err(VerifyErrorKind::NoFunctions);
    }
    if h.code_kind == CodeKind::Module && !h.strict {
        return unit_err(VerifyErrorKind::Strictness);
    }
    let Some(src) = &unit.source else {
        return verify_tables(unit, scan);
    };
    if src.len() != h.source_len as usize {
        return unit_err(VerifyErrorKind::Source);
    }
    // The hash of a big text is made on a second thread. The hash that the unit builder made of this
    // text object needs no second look.
    let big = src.len() >= HASH_BESIDE && !h.source_hash.is_made_of(src);
    beside(
        big,
        || h.source_hash.is_of(src),
        || verify_tables(unit, scan),
    )
    .unwrap_or_else(|| unit_err(VerifyErrorKind::Source))
}

/// The checks behind the one of the source.
fn verify_tables(unit: &CompiledUnit, scan: &mut Scan) -> Result<(), VerifyError> {
    let h = &unit.header;
    if let Some(i) = unit.strings.iter().position(|s| !s.is_canonical()) {
        return unit_err(VerifyErrorKind::NonCanonicalString(i as u32));
    }
    // Scopes: defined flags, names valid, outer scope earlier.
    for (i, s) in unit.scopes.iter().enumerate() {
        if !s.flags.is_defined() {
            return unit_err(VerifyErrorKind::ScopeFlags(i as u32));
        }
        // ABI 5: the parameter environment of a sloppy function's parameter-list eval.
        if s.flags.contains(ScopeFlags::PARAMETER_ENV)
            && (s.kind != ScopeKind::Function
                || !s.flags.contains(ScopeFlags::CALLS_SLOPPY_EVAL)
                || s.flags.contains(ScopeFlags::STRICT))
        {
            return unit_err(VerifyErrorKind::ScopeFlags(i as u32));
        }
        if let Some(o) = s.outer
            && o.index() >= i
        {
            return unit_err(VerifyErrorKind::ScopeId(o.0));
        }
        for slot in &s.slots {
            if slot.name.index() >= unit.strings.len() {
                return unit_err(VerifyErrorKind::StringId(slot.name.0));
            }
        }
    }
    // Scopes in ascending order, with one place for each slot, in ascending order.
    if !unit.places.is_sorted_by(|(a, _), (b, _)| a.0 < b.0) {
        return unit_err(VerifyErrorKind::ScopeId(unit.places[0].0.0));
    }
    let mut places_end = 0;
    for (s, places) in &unit.places {
        let slots = unit.scopes.get(s.index()).map(|s| s.slots.len());
        if slots != Some(places.len()) || !places.is_sorted_by(|a, b| a < b) {
            return unit_err(VerifyErrorKind::ScopeId(s.0));
        }
        places_end = places_end.max(places.last().map_or(0, |&last| u64::from(last) + 1));
    }
    let max_ctx_slots = unit.scopes.iter().map(|s| s.slots.len()).max().unwrap_or(0) as u64;
    let max_ctx_slots = max_ctx_slots.max(places_end);
    // Function tree: preorder of the parent links. `chain` is the ancestor chain of the
    // previous function, root first.
    let chain = &mut scan.chain;
    chain.clear();
    for (i, f) in unit.functions.iter().enumerate() {
        let i = i as u32;
        let ferr = |kind| {
            Err(VerifyError {
                function: Some(i),
                offset: None,
                kind,
            })
        };
        match (i, f.parent) {
            (0, None) => {}
            (0, Some(_)) | (_, None) => return ferr(VerifyErrorKind::Tree),
            (_, Some(p)) => {
                // The parent must be on the chain of the previous function (or be it).
                while chain.last().is_some_and(|&top| top != p.0) {
                    chain.pop();
                }
                if chain.is_empty() {
                    return ferr(VerifyErrorKind::Tree);
                }
                let parent = &unit.functions[p.index()];
                if parent.flags.contains(FunctionFlags::STRICT)
                    && !f.flags.contains(FunctionFlags::STRICT)
                {
                    return ferr(VerifyErrorKind::Strictness);
                }
            }
        }
        chain.push(i);
        if i == 0 {
            if f.kind != h.code_kind.entry_function_kind() {
                return ferr(VerifyErrorKind::EntryKind);
            }
            if f.flags.contains(FunctionFlags::STRICT) != h.strict {
                return ferr(VerifyErrorKind::Strictness);
            }
            if f.parameter_count != 0 {
                return ferr(VerifyErrorKind::EntryFrame("entry function has parameters"));
            }
        } else if f.kind.is_entry() {
            return ferr(VerifyErrorKind::EntryKind);
        }
    }
    // Function bodies, after the whole tree is known to be valid.
    verify_functions(unit, max_ctx_slots, scan)?;
    verify_module_records(unit)
}

/// The code of a unit that is worth one more thread, in bytes: about 0.3 ms of [`verify_function`].
const CODE_PER_THREAD: usize = 64 << 10;
/// The functions that a thread takes at a time.
const FUNCTIONS_AT_A_TIME: usize = 32;

/// [`verify_function`] of each function: the first error, in the order of the functions.
fn verify_functions(
    unit: &CompiledUnit,
    max_ctx_slots: u64,
    scan: &mut Scan,
) -> Result<(), VerifyError> {
    let all = unit.functions.len();
    let check = |ids: Range<usize>, scan: &mut Scan| {
        for (i, f) in ids.clone().zip(&unit.functions[ids]) {
            verify_function(unit, i as u32, f, max_ctx_slots, scan)?;
        }
        Ok(())
    };
    let code: usize = unit.functions.iter().map(|f| f.bytecode.len()).sum();
    let parts = all.div_ceil(FUNCTIONS_AT_A_TIME);
    let more = (code / CODE_PER_THREAD).min(MORE_THREADS).min(parts - 1);
    if more == 0 {
        return check(0..all, scan);
    }
    // The threads take the functions in their order, and one that found an error takes no more. So
    // when the last one ends, each function before the first error was taken, and has none.
    let next = AtomicUsize::new(0);
    let errors = share(more, || {
        let mut scan = Scan::default();
        loop {
            let from = next.fetch_add(FUNCTIONS_AT_A_TIME, Ordering::Relaxed);
            if from >= all {
                return None;
            }
            let to = all.min(from + FUNCTIONS_AT_A_TIME);
            if let Err(e) = check(from..to, &mut scan) {
                next.fetch_max(all, Ordering::Relaxed);
                return Some((from, e));
            }
        }
    });
    let first = errors.into_iter().flatten().min_by_key(|(from, _)| *from);
    first.map_or(Ok(()), |(_, e)| Err(e))
}

/// ABI 5: the module records section (present exactly in a module unit).
fn verify_module_records(unit: &CompiledUnit) -> Result<(), VerifyError> {
    let bad = |what| unit_err(VerifyErrorKind::ModuleRecords(what));
    let m = match (&unit.module_records, unit.header.code_kind) {
        (None, CodeKind::Module) => return bad("module unit without module records"),
        (Some(_), CodeKind::Script | CodeKind::Eval) => {
            return bad("module records in a script or eval unit");
        }
        (None, _) => return Ok(()),
        (Some(m), CodeKind::Module) => m,
    };
    let string_ok = |s: crate::StringId| s.index() < unit.strings.len();
    let request_ok = |r: u32| (r as usize) < m.requested_modules.len();
    for r in &m.requested_modules {
        if !string_ok(r.specifier)
            || !r
                .attributes
                .iter()
                .all(|&(k, v)| string_ok(k) && string_ok(v))
        {
            return bad("string id");
        }
        let sorted = r.attributes.windows(2).all(|w| {
            unit.string(w[0].0).cmp_code_units(unit.string(w[1].0)) == core::cmp::Ordering::Less
        });
        if !sorted {
            return bad("attribute keys not sorted or not unique");
        }
    }
    for e in &m.import_entries {
        let name_ok = match e.import_name {
            ImportName::Namespace => true,
            ImportName::Name(n) => string_ok(n),
        };
        if !name_ok || !string_ok(e.local_name) {
            return bad("string id");
        }
        if !request_ok(e.module_request) {
            return bad("request index");
        }
        if e.cell == 0 {
            return bad("module cell 0");
        }
    }
    for e in &m.local_export_entries {
        if !string_ok(e.export_name) || !string_ok(e.local_name) {
            return bad("string id");
        }
        if e.cell == 0 {
            return bad("module cell 0");
        }
    }
    for e in &m.indirect_export_entries {
        let name_ok = match e.import_name {
            ExportImportName::All => true,
            ExportImportName::Name(n) => string_ok(n),
        };
        if !name_ok || !string_ok(e.export_name) {
            return bad("string id");
        }
        if !request_ok(e.module_request) {
            return bad("request index");
        }
    }
    if !m.star_export_entries.iter().all(|&r| request_ok(r)) {
        return bad("request index");
    }
    Ok(())
}

fn flags_fit_kind(f: &Function) -> bool {
    let generator = f.flags.contains(FunctionFlags::GENERATOR);
    let is_async = f.flags.contains(FunctionFlags::ASYNC);
    let gen_ok = matches!(f.kind, FunctionKind::Normal | FunctionKind::Method);
    let async_ok = matches!(
        f.kind,
        FunctionKind::Normal | FunctionKind::Method | FunctionKind::Arrow | FunctionKind::Module
    );
    (!generator || gen_ok) && (!is_async || async_ok)
}

struct Ctx<'a> {
    unit: &'a CompiledUnit,
    func: &'a Function,
    id: u32,
}

impl Ctx<'_> {
    fn err<T>(&self, offset: Option<u32>, kind: VerifyErrorKind) -> Result<T, VerifyError> {
        Err(VerifyError {
            function: Some(self.id),
            offset,
            kind,
        })
    }

    fn register_ok(&self, r: Register) -> bool {
        match (r.local_index(), r.parameter_index()) {
            (Some(i), _) => i < self.func.register_count,
            (_, Some(k)) => k < self.func.parameter_count,
            _ => true, // receiver
        }
    }

    /// A run of `n` locals from `first`.
    fn locals_ok(&self, first: i64, n: u64) -> bool {
        first >= 0 && (first as u64) + n <= u64::from(self.func.register_count)
    }
}

/// The checks of one operand, from the opcode table ([`CHECKS`]).
#[derive(Clone, Copy)]
struct Check {
    kind: OperandKind,
    param: OperandParam,
    signed: bool,
    /// Per scale: how to read it.
    read: [Read; 3],
}

/// Reads an operand of 1, 2 or 4 bytes as the low bytes of a word.
#[derive(Clone, Copy)]
struct Read {
    /// Its place from the first byte of the instruction.
    at: u8,
    /// The bits of the word above it.
    shift: u8,
}

/// One opcode.
#[derive(Clone, Copy)]
struct Checks {
    opcode: Opcode,
    flags: OpcodeFlags,
    /// The size with no prefix; 0 for a prefix.
    size: u8,
    count: u8,
    /// The opcode uses the arguments or `new.target` of the frame.
    frame: bool,
    /// [`Operands::check_rule`] has a rule for the opcode.
    rule: bool,
    operands: [Check; MAX_OPERANDS],
}

/// Per opcode, next to each other: the scan of a function reads no other part of the opcode
/// table.
static CHECKS: [Checks; OPCODE_COUNT] = {
    const NONE: Check = Check {
        kind: OperandKind::Imm,
        param: OperandParam::None,
        signed: false,
        read: [Read { at: 0, shift: 0 }; 3],
    };
    let scales = [
        OperandScale::Single,
        OperandScale::Wide,
        OperandScale::ExtraWide,
    ];
    let mut t = [Checks {
        opcode: OPCODES[0].opcode,
        flags: OPCODES[0].flags,
        size: 0,
        count: 0,
        frame: false,
        rule: false,
        operands: [NONE; MAX_OPERANDS],
    }; OPCODE_COUNT];
    let mut op = 0;
    while op < OPCODE_COUNT {
        let info = &OPCODES[op];
        let c = &mut t[op];
        c.opcode = info.opcode;
        c.flags = info.flags;
        c.frame = matches!(
            info.opcode,
            Opcode::CreateMappedArguments
                | Opcode::CreateUnmappedArguments
                | Opcode::CreateRestParameter
                | Opcode::LdaNewTarget
        );
        c.rule = matches!(
            info.opcode,
            Opcode::CreateFunctionContext
                | Opcode::CreateEvalContext
                | Opcode::CreateMappedArguments
                | Opcode::JumpLoop
        );
        if info.opcode.prefix_scale().is_none() {
            let size = info.size(OperandScale::Single);
            assert!(size < 256);
            c.size = size as u8;
        }
        c.count = info.operands.len() as u8;
        let mut k = 0;
        while k < info.operands.len() {
            let kind = info.operands[k].kind;
            c.operands[k].kind = kind;
            c.operands[k].param = info.operands[k].param;
            c.operands[k].signed = kind.is_signed();
            let mut i = 0;
            while i < 3 {
                let prefix = if i == 0 { 0 } else { 1 };
                let at = prefix + info.operand_offset(k, scales[i]);
                assert!(at < 256);
                c.operands[k].read[i] = Read {
                    at: at as u8,
                    shift: 32 - 8 * kind.size(scales[i]) as u8,
                };
                i += 1;
            }
            k += 1;
        }
        op += 1;
    }
    t
};

/// An instruction of the scan: it decodes.
#[derive(Clone, Copy)]
struct Scanned<'a> {
    code: &'a [u8],
    at: u32,
    scale: OperandScale,
    checks: &'static Checks,
}

impl<'a> Scanned<'a> {
    /// The instruction at `at`, which is in the code, and its size. The usual one has no prefix;
    /// [`decode_at`] has the rules for the others and the errors.
    #[inline(always)]
    fn decode(code: &'a [u8], at: u32) -> Result<(Self, u32), DecodeError> {
        let start = at as usize;
        if let Some(checks) = CHECKS.get(usize::from(code[start]))
            && checks.size != 0
            && start + usize::from(checks.size) <= code.len()
        {
            let scale = OperandScale::Single;
            let insn = Self {
                code,
                at,
                scale,
                checks,
            };
            return Ok((insn, u32::from(checks.size)));
        }
        let insn = decode_at(code, at)?;
        let scanned = Self {
            code,
            at,
            scale: insn.scale,
            checks: &CHECKS[insn.opcode as usize],
        };
        Ok((scanned, insn.size()))
    }

    /// The value of operand `k`, as [`Instruction::operand`](crate::Instruction::operand) gives.
    #[inline(always)]
    fn operand(&self, k: usize) -> i64 {
        self.read(&self.checks.operands[k])
    }

    #[inline(always)]
    fn read(&self, op: &Check) -> i64 {
        let Read { at, shift } = op.read[self.scale.index()];
        let at = self.at as usize + usize::from(at);
        let word = match self.code.get(at..at + 4) {
            Some(b) => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            None => self.last_word(at),
        };
        let top = word << shift;
        if op.signed {
            i64::from(top as i32 >> shift)
        } else {
            i64::from(top >> shift)
        }
    }

    /// The word at `at` in the last bytes of the code.
    #[cold]
    fn last_word(&self, at: usize) -> u32 {
        let bytes = self.code[at..].iter().rev();
        bytes.fold(0, |w, &b| w << 8 | u32::from(b))
    }

    /// The smallest scale that its operands fit in.
    #[cold]
    fn required_scale(&self) -> OperandScale {
        let mut s = OperandScale::Single;
        let count = usize::from(self.checks.count);
        for op in &self.checks.operands[..count] {
            if !op.kind.is_scalable() {
                continue;
            }
            let v = self.read(op);
            let need = if op.signed {
                OperandScale::for_signed(v as i32)
            } else {
                OperandScale::for_unsigned(v as u32)
            };
            s = s.max(need);
        }
        s
    }
}

thread_local! {
    /// The buffers of the last unit on this thread.
    static SCAN: Cell<Scan> = Cell::default();
}
/// A thread keeps buffers with room for this many entries: the code of a function of 256 KB.
const SCAN_KEPT: usize = 1 << 12;

/// What the scan of a function collects. The functions of a unit use the same buffers, and so do
/// the units of a thread.
#[derive(Default)]
struct Scan {
    /// The functions around the last one, the outermost first (`verify_unit`).
    chain: Vec<u32>,
    starts: Starts,
    /// The jump targets, in code order. Which offsets are instruction starts is known at the end
    /// of the scan.
    targets: Vec<Target>,
}

/// The offsets at which an instruction starts: one bit per byte of code.
#[derive(Default)]
struct Starts {
    bits: Vec<u64>,
    len: usize,
}

impl Starts {
    fn reset(&mut self, len: usize) {
        self.bits.clear();
        self.bits.resize(len.div_ceil(64), 0);
        self.len = len;
    }

    #[inline]
    fn mark(&mut self, at: u32) {
        self.bits[at as usize / 64] |= 1 << (at % 64);
    }

    #[inline]
    fn has(&self, at: i64) -> bool {
        // A negative offset is above every length.
        let at = at as u64;
        at < self.len as u64 && self.bits[at as usize / 64] >> (at % 64) & 1 != 0
    }
}

/// Where the instruction at `at` goes.
struct Target {
    at: u32,
    to: To,
}

enum To {
    /// Operand `operand` is a jump to this offset.
    Offset { to: i64, operand: usize },
    /// Every entry of the jump table at this constant.
    Table { constant: usize },
}

impl Target {
    /// Its place is an instruction start (each place of a table: a later one).
    fn check(&self, f: &Function, starts: &Starts) -> Result<(), VerifyErrorKind> {
        match self.to {
            To::Offset { to, operand } => {
                if !starts.has(to) {
                    return Err(VerifyErrorKind::Jump(operand));
                }
            }
            To::Table { constant } => {
                let Constant::JumpTable(t) = &f.constants[constant] else {
                    unreachable!("checked by the scan")
                };
                let bad = |&e: &u32| e == 0 || !starts.has(i64::from(self.at) + i64::from(e));
                if let Some(j) = t.iter().position(bad) {
                    return Err(VerifyErrorKind::JumpTable(j));
                }
            }
        }
        Ok(())
    }
}

/// The checks of one function, in the order of their errors:
///
/// ```text
/// 1. the metadata, the constants
/// 2. every instruction: it decodes, it may be here, its scale is minimal
/// 3. the last instruction does not fall through
/// 4. every instruction: its operands
/// 5. the handlers, the positions, the mapped parameters
/// ```
///
/// One scan does 2 and 4. An error of 4 waits until 2 and 3 are done, and until the jump targets
/// before it are checked: the error is the same as with one pass per line.
fn verify_function(
    unit: &CompiledUnit,
    id: u32,
    f: &Function,
    max_ctx_slots: u64,
    scan: &mut Scan,
) -> Result<(), VerifyError> {
    let cx = Ctx { unit, func: f, id };
    // Metadata.
    if let Some(n) = f.name
        && n.index() >= unit.strings.len()
    {
        return cx.err(None, VerifyErrorKind::StringId(n.0));
    }
    if let Some(s) = f.outer_scope
        && s.index() >= unit.scopes.len()
    {
        return cx.err(None, VerifyErrorKind::ScopeId(s.0));
    }
    if f.source_start > f.source_end || f.source_end > unit.header.source_len {
        return cx.err(None, VerifyErrorKind::SourceRange);
    }
    if !f.flags.is_defined() || !flags_fit_kind(f) {
        return cx.err(None, VerifyErrorKind::FunctionFlags);
    }
    if f.register_count > MAX_REGISTERS
        || f.parameter_count > MAX_PARAMETERS
        || f.length > f.parameter_count
    {
        return cx.err(None, VerifyErrorKind::Limits);
    }
    if f.bytecode.is_empty() {
        return cx.err(None, VerifyErrorKind::EmptyBytecode);
    }
    if u32::try_from(f.bytecode.len()).is_err() {
        return cx.err(None, VerifyErrorKind::Limits);
    }
    verify_constants(&cx)?;
    // The rest holds for the code of every stub: its 2 instructions have no operand, may be in
    // each kind of function, and the last one is a terminator. A lazy unit is mostly stubs.
    if crate::is_stub(f) && f.mapped_parameters.is_none() {
        return Ok(());
    }

    let len = f.bytecode.len();
    let Scan {
        starts, targets, ..
    } = scan;
    starts.reset(len);
    targets.clear();
    let mut operands = Operands {
        cx: &cx,
        max_ctx_slots,
        max_ctx_depth: unit.scopes.len() as u64,
        targets,
        mapped_scope: f.mapped_parameters.as_ref().map(|m| m.scope),
        mapped_ok: false,
        has_mapped_args: false,
    };
    // H02 F10: generator opcodes only in generator and async functions.
    let resumable =
        f.flags.contains(FunctionFlags::GENERATOR) || f.flags.contains(FunctionFlags::ASYNC);
    let special = OpcodeFlags::RESERVED.0 | OpcodeFlags::GENERATOR.0;
    let mut last = (0, OpcodeFlags::default());
    let mut operand_error = None;
    let code = &f.bytecode[..];
    let mut at = 0;
    while (at as usize) < len {
        let (insn, size) = match Scanned::decode(code, at) {
            Ok(i) => i,
            Err(e) => return cx.err(Some(at), VerifyErrorKind::Decode(e)),
        };
        let &Checks { opcode, flags, .. } = insn.checks;
        if flags.0 & special != 0 {
            if flags.contains(OpcodeFlags::RESERVED) {
                return cx.err(Some(at), VerifyErrorKind::ReservedOpcode(opcode));
            }
            if !resumable {
                return cx.err(Some(at), VerifyErrorKind::GeneratorOpcode(opcode));
            }
        }
        if insn.scale != OperandScale::Single && insn.required_scale() < insn.scale {
            return cx.err(Some(at), VerifyErrorKind::NonMinimalScale);
        }
        if id == 0 && insn.checks.frame {
            return cx.err(
                Some(at),
                VerifyErrorKind::EntryFrame("entry function uses its arguments or new.target"),
            );
        }
        starts.mark(at);
        last = (at, flags);
        if operand_error.is_none()
            && let Err(kind) = operands.check(&insn)
        {
            operand_error = Some((at, kind));
        }
        at += size;
    }
    let Operands {
        mapped_ok,
        has_mapped_args,
        ..
    } = operands;
    if !last.1.contains(OpcodeFlags::TERMINATOR) {
        return cx.err(Some(last.0), VerifyErrorKind::FallsOffEnd);
    }
    for t in targets.iter() {
        if let Err(kind) = t.check(f, starts) {
            return cx.err(Some(t.at), kind);
        }
    }
    if let Some((at, kind)) = operand_error {
        return cx.err(Some(at), kind);
    }
    verify_handlers(&cx, starts)?;
    verify_positions(&cx, starts)?;
    if let Some(m) = &f.mapped_parameters {
        verify_mapped_parameters(&cx, m, mapped_ok, has_mapped_args)?;
    } else if has_mapped_args && f.parameter_count > 0 {
        // The consumer of `CreateMappedArguments` maps each formal parameter through the list;
        // only a function with no formal parameter has none.
        return cx.err(
            None,
            VerifyErrorKind::MappedParameters("CreateMappedArguments without a list"),
        );
    }
    Ok(())
}

/// The operand checks of one function.
struct Operands<'a> {
    cx: &'a Ctx<'a>,
    max_ctx_slots: u64,
    max_ctx_depth: u64,
    targets: &'a mut Vec<Target>,
    mapped_scope: Option<crate::ScopeId>,
    /// The function makes a context of the mapped-parameter list's scope (ABI 5).
    mapped_ok: bool,
    /// The function has `CreateMappedArguments`.
    has_mapped_args: bool,
}

impl Operands<'_> {
    /// Checks the operands of `insn`; its jump targets go to `targets`.
    #[inline(always)]
    fn check(&mut self, insn: &Scanned<'_>) -> Result<(), VerifyErrorKind> {
        let cx = self.cx;
        let f = cx.func;
        let checks = insn.checks;
        for (k, op) in checks.operands[..usize::from(checks.count)]
            .iter()
            .enumerate()
        {
            let v = insn.read(op);
            let ok = match op.kind {
                OperandKind::Reg | OperandKind::RegOut | OperandKind::RegInOut => {
                    cx.register_ok(Register::from_operand(v as i32))
                }
                OperandKind::RegList | OperandKind::RegOutList => {
                    let n = insn.operand(k + 1) as u64;
                    if n == 0 { v == 0 } else { cx.locals_ok(v, n) }
                }
                OperandKind::RegPair | OperandKind::RegOutPair => cx.locals_ok(v, 2),
                OperandKind::RegOutTriple => cx.locals_ok(v, 3),
                OperandKind::RegCount => true, // checked with its list
                OperandKind::Imm | OperandKind::UImm => true,
                OperandKind::Const => {
                    let OperandParam::Const(want) = op.param else {
                        unreachable!("opcode table: Const without parameter")
                    };
                    if !const_matches(f, v, want) {
                        return Err(VerifyErrorKind::ConstantOperand(k));
                    }
                    if want == ConstOperand::JumpTable {
                        let constant = v as usize;
                        self.targets.push(Target {
                            at: insn.at,
                            to: To::Table { constant },
                        });
                    }
                    true
                }
                OperandKind::Slot => {
                    let OperandParam::Slot(want) = op.param else {
                        unreachable!("opcode table: Slot without parameter")
                    };
                    if f.feedback_slots.get(v as usize) != Some(&want) {
                        return Err(VerifyErrorKind::FeedbackSlot(k));
                    }
                    true
                }
                OperandKind::CtxSlot => {
                    if (v as u64) >= self.max_ctx_slots {
                        return Err(VerifyErrorKind::Context(k));
                    }
                    true
                }
                OperandKind::CtxDepth => {
                    if (v as u64) > self.max_ctx_depth {
                        return Err(VerifyErrorKind::Context(k));
                    }
                    true
                }
                OperandKind::JumpFwd | OperandKind::JumpBack => {
                    let forward = op.kind == OperandKind::JumpFwd;
                    if forward && v <= 0 {
                        return Err(VerifyErrorKind::Jump(k));
                    }
                    let to = i64::from(insn.at) + if forward { v } else { -v };
                    self.targets.push(Target {
                        at: insn.at,
                        to: To::Offset { to, operand: k },
                    });
                    true
                }
                OperandKind::Flag8 | OperandKind::Flag16 => {
                    let OperandParam::FlagMask(mask) = op.param else {
                        unreachable!("opcode table: flag without mask")
                    };
                    if v as u64 & !u64::from(mask) != 0 {
                        return Err(VerifyErrorKind::FlagValue(k));
                    }
                    true
                }
                OperandKind::Runtime => {
                    let Some(id) = RuntimeId::from_u16(v as u16) else {
                        return Err(VerifyErrorKind::FlagValue(k));
                    };
                    // CallRuntime(id, args, argc) and CallRuntimeForPair(id, args, argc, out):
                    // argc is operand k + 2.
                    if let Some(arity) = id.info().arity
                        && insn.operand(k + 2) != i64::from(arity)
                    {
                        return Err(VerifyErrorKind::RuntimeArity);
                    }
                    if id.info().returns_pair != (checks.opcode == Opcode::CallRuntimeForPair) {
                        return Err(VerifyErrorKind::RuntimePair);
                    }
                    true
                }
                OperandKind::TypeOfLiteral => TypeOfLiteral::from_u8(v as u8).is_some(),
            };
            if !ok {
                return Err(if op.kind.is_register() {
                    VerifyErrorKind::Register(k)
                } else {
                    VerifyErrorKind::FlagValue(k)
                });
            }
        }
        if checks.rule {
            return self.check_rule(insn);
        }
        Ok(())
    }

    /// Opcode-specific rules.
    #[inline(never)]
    fn check_rule(&mut self, insn: &Scanned<'_>) -> Result<(), VerifyErrorKind> {
        let cx = self.cx;
        let opcode = insn.checks.opcode;
        match opcode {
            Opcode::CreateFunctionContext | Opcode::CreateEvalContext => {
                let Constant::Scope(s) = cx.func.constants[insn.operand(0) as usize] else {
                    unreachable!("checked above")
                };
                // The context of a scope with places is never made here.
                let slots = cx.unit.scopes[s.index()].slots.len() as i64;
                if insn.operand(1) != slots || cx.unit.places_of(s).is_some() {
                    return Err(VerifyErrorKind::Context(1));
                }
                if opcode == Opcode::CreateFunctionContext && self.mapped_scope == Some(s) {
                    self.mapped_ok = true;
                }
            }
            Opcode::CreateMappedArguments => self.has_mapped_args = true,
            Opcode::JumpLoop if insn.operand(1) < 0 => {
                return Err(VerifyErrorKind::FlagValue(1));
            }
            _ => {}
        }
        Ok(())
    }
}

/// ABI 5: the mapped-parameter list (P0-D16). The VM-ARGS role reads it at
/// `CreateMappedArguments`, with the context of `m.scope` current.
fn verify_mapped_parameters(
    cx: &Ctx<'_>,
    m: &crate::unit::MappedParameters,
    makes_scope_context: bool,
    has_mapped_args: bool,
) -> Result<(), VerifyError> {
    let bad = |what| cx.err(None, VerifyErrorKind::MappedParameters(what));
    if !has_mapped_args {
        return bad("list in a function without CreateMappedArguments");
    }
    if m.slots.is_empty() || m.slots.len() as u64 != u64::from(cx.func.parameter_count) {
        return bad("length differs from the parameter count");
    }
    let Some(scope) = cx.unit.scopes.get(m.scope.index()) else {
        return bad("scope id");
    };
    if scope.kind != ScopeKind::Function || !scope.flags.contains(ScopeFlags::NEEDS_CONTEXT) {
        return bad("scope is not a function scope with a context");
    }
    if !makes_scope_context {
        return bad("the function makes no context of the scope");
    }
    let mut seen = vec![false; scope.slots.len()];
    for slot in m.slots.iter().flatten() {
        let Some(s) = scope.slots.get(*slot as usize) else {
            return bad("slot out of range");
        };
        if s.mode != VariableMode::Var {
            return bad("slot is not a var binding");
        }
        if std::mem::replace(&mut seen[*slot as usize], true) {
            return bad("slot twice");
        }
    }
    Ok(())
}

#[inline]
fn const_matches(f: &Function, index: i64, want: ConstOperand) -> bool {
    let Some(c) = usize::try_from(index).ok().and_then(|i| f.constants.get(i)) else {
        return false;
    };
    match want {
        ConstOperand::Value => matches!(
            c,
            Constant::Number(_) | Constant::String(_) | Constant::BigInt(_)
        ),
        ConstOperand::String => matches!(c, Constant::String(_)),
        ConstOperand::Function => matches!(c, Constant::Function(_)),
        ConstOperand::Scope => matches!(c, Constant::Scope(_)),
        ConstOperand::JumpTable => matches!(c, Constant::JumpTable(_)),
        ConstOperand::ArrayBoilerplate => matches!(c, Constant::ArrayBoilerplate(_)),
        ConstOperand::ObjectBoilerplate => matches!(c, Constant::ObjectBoilerplate(_)),
        ConstOperand::TemplateObject => matches!(c, Constant::TemplateObject(_)),
    }
}

fn verify_constants(cx: &Ctx<'_>) -> Result<(), VerifyError> {
    let unit = cx.unit;
    let f = cx.func;
    let string_ok = |s: crate::StringId| s.index() < unit.strings.len();
    for (i, c) in f.constants.iter().enumerate() {
        let bad = |what| cx.err(None, VerifyErrorKind::Constant(i as u32, what));
        // An earlier entry that may be a boilerplate value.
        let value_ok =
            |k: crate::ConstIndex| k.index() < i && f.constants[k.index()].is_boilerplate_value();
        match c {
            Constant::Number(n) => {
                if crate::NumberBits::from_bits(n.bits()).is_none() {
                    return bad("non-canonical NaN");
                }
            }
            Constant::String(s) => {
                if !string_ok(*s) {
                    return bad("string id");
                }
            }
            Constant::BigInt(b) => {
                if !b.is_canonical() {
                    return bad("non-canonical BigInt");
                }
            }
            Constant::Function(id) => {
                let ok = unit
                    .functions
                    .get(id.index())
                    .is_some_and(|child| child.parent == Some(crate::FunctionId(cx.id)));
                if !ok {
                    return bad("function is not a direct child");
                }
            }
            Constant::Scope(s) => {
                if s.index() >= unit.scopes.len() {
                    return bad("scope id");
                }
            }
            Constant::JumpTable(t) => {
                if t.is_empty() {
                    return bad("empty jump table");
                }
            }
            Constant::ArrayBoilerplate(e) => {
                if !e.iter().flatten().all(|&k| value_ok(k)) {
                    return bad("array element");
                }
            }
            Constant::ObjectBoilerplate(p) => {
                for &(k, v) in p.iter() {
                    let key_ok = k.index() < i
                        && matches!(
                            f.constants[k.index()],
                            Constant::String(_) | Constant::Number(_)
                        );
                    if !key_ok || !v.is_none_or(value_ok) {
                        return bad("object property");
                    }
                }
            }
            Constant::TemplateObject(p) => {
                if p.is_empty()
                    || !p
                        .iter()
                        .all(|&(raw, cooked)| string_ok(raw) && cooked.is_none_or(string_ok))
                {
                    return bad("template strings");
                }
            }
            Constant::Oddball(_) => {}
        }
    }
    Ok(())
}

fn verify_handlers(cx: &Ctx<'_>, starts: &Starts) -> Result<(), VerifyError> {
    let f = cx.func;
    let len = starts.len as u32;
    let start_or_end = |o: u32| o == len || starts.has(i64::from(o));
    let mut open: Vec<(u32, u32)> = Vec::new();
    let mut prev: Option<(u32, u32)> = None;
    for (j, h) in f.handlers.iter().enumerate() {
        let bad = |what| cx.err(None, VerifyErrorKind::Handler(j as u32, what));
        if h.start >= h.end || !start_or_end(h.start) || h.start == len || !start_or_end(h.end) {
            return bad("range");
        }
        if !starts.has(i64::from(h.target)) {
            return bad("target");
        }
        // A throw goes forward, as every jump but `JumpLoop` does (H02 F6). A target before
        // the range end is a back edge without an interrupt poll: a `Throw` loop that
        // termination never stops.
        if h.target < h.end {
            return bad("target before the range end");
        }
        if !h
            .context
            .local_index()
            .is_some_and(|i| i < f.register_count)
        {
            return bad("context register");
        }
        if let Some((ps, pe)) = prev
            && (h.start < ps || (h.start == ps && h.end > pe))
        {
            return bad("order");
        }
        prev = Some((h.start, h.end));
        while open.last().is_some_and(|&(_, e)| e <= h.start) {
            open.pop();
        }
        if let Some(&(_, e)) = open.last()
            && h.end > e
        {
            return bad("partial overlap");
        }
        open.push((h.start, h.end));
    }
    Ok(())
}

fn verify_positions(cx: &Ctx<'_>, starts: &Starts) -> Result<(), VerifyError> {
    let source_len = cx.unit.header.source_len;
    let mut prev: Option<u32> = None;
    let mut error = None;
    cx.func.positions.all(|j, p| {
        let what = if prev.is_some_and(|q| q >= p.bytecode_offset) {
            "offsets not increasing"
        } else if !starts.has(i64::from(p.bytecode_offset)) {
            "not an instruction start"
        } else if p.source_offset > source_len {
            "source offset past the end"
        } else {
            prev = Some(p.bytecode_offset);
            return true;
        };
        error = Some(VerifyErrorKind::Position(j as u32, what));
        false
    });
    error.map_or(Ok(()), |kind| cx.err(None, kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scan reads every operand of every opcode at every scale as the decoder does, also in
    /// the last bytes of the code, and finds the same instructions and errors.
    #[test]
    fn the_scan_decodes_as_the_decoder() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        };
        let (mut good, mut bad) = (0, 0);
        for first in 0..=255u8 {
            for second in 0..=255u8 {
                let mut code = vec![first, second];
                code.extend((0..30).map(|_| random()));
                let want = decode_at(&code, 0);
                // As the last instruction, one byte too short, and with more code after it.
                let size = want.as_ref().map_or(3, |i| i.bytes.len());
                for len in [size, size - 1, size + 1, code.len()] {
                    let code = &code[..len.max(1)];
                    match (decode_at(code, 0), Scanned::decode(code, 0)) {
                        (Ok(want), Ok((got, size))) => {
                            assert_eq!(got.checks.opcode, want.opcode);
                            assert_eq!((got.scale, size), (want.scale, want.size()));
                            assert_eq!(usize::from(got.checks.count), want.operand_count());
                            for k in 0..want.operand_count() {
                                assert_eq!(got.operand(k), want.operand(k), "{want:?} {k}");
                            }
                            good += 1;
                        }
                        (Err(want), Err(got)) => {
                            assert_eq!(got, want);
                            bad += 1;
                        }
                        (want, got) => panic!("{want:?}, but {:?}", got.map(|g| g.1)),
                    }
                }
            }
        }
        assert!(good > 10_000 && bad > 10_000, "{good} {bad}");
    }

    /// A unit with `count` functions of about `size` bytes and a text of `text` bytes.
    fn wide(count: u32, size: usize, text: usize) -> CompiledUnit {
        let text = " ".repeat(text);
        let mut unit = crate::UnitBuilder::new(
            &text,
            crate::UnitOptions {
                code_kind: CodeKind::Script,
                strict: false,
                typescript: None,
                engine_build_id: [0; 16],
                embed_source: true,
            },
        );
        let entry = crate::FunctionMeta::entry(CodeKind::Script, false, text.len() as u32);
        let mut code = crate::FunctionBuilder::new(entry.clone());
        for id in 1..count {
            let k = code.function_constant(crate::FunctionId(id));
            let slot = code.feedback_slot(crate::FeedbackSlotKind::CreateClosure);
            code.create_closure(k, slot, 0);
        }
        code.return_();
        unit.set_function(crate::FunctionId(0), code.finish().unwrap());
        for id in 1..count {
            let mut code = crate::FunctionBuilder::new(crate::FunctionMeta {
                kind: FunctionKind::Normal,
                parent: Some(crate::FunctionId(0)),
                ..entry.clone()
            });
            for _ in 0..size {
                code.lda_zero();
            }
            code.return_();
            unit.set_function(crate::FunctionId(id), code.finish().unwrap());
        }
        unit.finish().unwrap().into_inner()
    }

    /// The threads of a big unit find the error that one thread finds: the first function with one.
    #[test]
    fn many_threads_find_the_first_error() {
        let good = wide(1_500, 200, 100);
        assert!(
            good.functions
                .iter()
                .map(|f| f.bytecode.len())
                .sum::<usize>()
                > 3 * CODE_PER_THREAD
        );
        assert_eq!(verify_functions(&good, 0, &mut Scan::default()), Ok(()));
        let breaks: [fn(&mut Function); 4] = [
            |f| f.bytecode[3] = 0xff,
            |f| f.bytecode.truncate(4),
            |f| f.bytecode.clear(),
            |f| f.register_count = u32::MAX,
        ];
        let mut found = std::collections::BTreeSet::new();
        for round in 0..60_usize {
            let mut bad = good.clone();
            let places = [
                round * 7 % 1_500,
                round * 389 % 1_500,
                round * 1_013 % 1_500,
            ];
            for (i, at) in places.into_iter().take(round % 3 + 1).enumerate() {
                breaks[(round + i) % 4](&mut bad.functions[at]);
            }
            let mut scan = Scan::default();
            let want = (0..)
                .zip(&bad.functions)
                .try_for_each(|(i, f)| verify_function(&bad, i, f, 0, &mut scan));
            assert!(want.is_err());
            found.insert(want.as_ref().unwrap_err().function);
            assert_eq!(verify_functions(&bad, 0, &mut Scan::default()), want);
        }
        assert!(found.len() > 20, "{found:?}");
    }

    /// The hash of a big text is made beside the other checks, and its error comes first.
    #[test]
    fn a_wrong_big_text_comes_before_the_errors_behind_it() {
        for text in [100, HASH_BESIDE] {
            let good = wide(3, 10, text);
            let source = |e: Result<(), VerifyError>| e == unit_err(VerifyErrorKind::Source);
            let check = |unit: &CompiledUnit| verify_unit(unit, &mut Scan::default());
            // From here on the text is another object than the one that the builder hashed.
            let mut bad = CompiledUnit {
                source: good.source.as_deref().map(Into::into),
                ..good
            };
            assert_eq!(check(&bad), Ok(()));
            bad.functions[1].bytecode.clear();
            assert!(check(&bad).is_err_and(|e| e.function == Some(1)));
            let other = format!("{};", &" ".repeat(text)[1..]);
            bad.source = Some(other.as_str().into());
            assert!(source(check(&bad)));
            bad.source = Some(" ".repeat(text + 1).as_str().into());
            assert!(source(check(&bad)));
        }
    }

    /// The room of the 3 buffers that this thread keeps after a unit of `functions`: the chain,
    /// the starts and the targets.
    fn room_after(functions: Vec<crate::FunctionCode>) -> [usize; 3] {
        let opts = crate::UnitOptions {
            code_kind: CodeKind::Script,
            strict: false,
            typescript: None,
            engine_build_id: [0; 16],
            embed_source: true,
        };
        let mut unit = crate::UnitBuilder::new("", opts);
        for (id, code) in functions.into_iter().enumerate() {
            unit.set_function(crate::FunctionId(id as u32), code);
        }
        unit.finish().unwrap();
        let scan = SCAN.take();
        let room = [
            scan.chain.capacity(),
            scan.starts.bits.capacity(),
            scan.targets.capacity(),
        ];
        SCAN.set(scan);
        room
    }

    /// A thread keeps the buffers of a small unit, and none of a unit that made one of them large.
    #[test]
    fn a_thread_keeps_no_large_scan_buffers() {
        let entry = || crate::FunctionMeta::entry(CodeKind::Script, false, 0);
        // Function 0 with so many loads and jumps.
        let code = |loads: usize, jumps: usize| {
            let mut b = crate::FunctionBuilder::new(entry());
            for _ in 0..loads {
                b.lda_zero();
            }
            for _ in 0..jumps {
                let next = b.new_label();
                b.jump_if_true(next);
                b.bind(next);
            }
            b.return_();
            b.finish().unwrap()
        };
        let inner = |id: u32| {
            let meta = crate::FunctionMeta {
                kind: FunctionKind::Normal,
                parent: Some(crate::FunctionId(id - 1)),
                ..entry()
            };
            crate::FunctionCode::stub(meta, &[])
        };
        let small = |room: [usize; 3]| room.iter().all(|&n| (1..=SCAN_KEPT).contains(&n));
        let few = || vec![code(1, 1), inner(1)];
        let room = room_after(few());
        assert!(small(room), "{room:?}");
        let deep = [code(1, 1)].into_iter().chain((1..6_000).map(inner));
        for large in [vec![code(300_000, 0)], vec![code(1, 6_000)], deep.collect()] {
            assert_eq!(room_after(large), [0; 3]);
            let room = room_after(few());
            assert!(small(room), "{room:?}");
        }
    }
}

//! Loaded units. Function infos (the v0 SharedFunctionInfo) are in `function_info.rs`.
//!
//! ```text
//! VerifiedUnit --load--> LoadedUnit (boxed, never freed while the isolate lives)
//!                          strings:  [Slot]       unit string table as atoms         (root range)
//!                          consts:   [[Slot]]     constant pool per function          (root ranges)
//!                          infos:    [FunctionInfo] { dispatch slot, code, counts, consts, unit }
//!                          feedback: UnitFeedback  per-function feedback (H16, lazy)
//!                          context_scopes: [ContextScope] { unit, scope } per unit scope (C5)
//! ```
//!
//! A context's SCOPE word points at its [`ContextScope`] (object.rs, OBJECT_LAYOUT 2), so
//! the context names its unit and scope descriptor: `object::context_scope`.
//!
//! Constant pool entries become Values: Number → number, String → its atom, BigInt → a
//! BIGINT cell (`bigint.rs`; made eagerly, as the atoms), Oddball → its value. The other kinds
//! keep their index as an int32 marker, and handlers read the `Constant` from the unit.

use core::{cell::OnceCell, ptr::NonNull};

use ep9_bytecode::{Constant, EvalContext, LineTable, Oddball, Scope, VerifiedUnit};
use ep9_heap::{RootId, RootStrength, Slot};
use ep9_value::Value;

use crate::atoms;
use crate::dispatch::{CodeEntry, CodeRegistry, DispatchKind};
use crate::feedback::UnitFeedback;
use crate::frame::{FALSE, HOLE, NULL, TRUE, UNDEFINED, int32_bits};
use crate::runtime::{Runtime, val};

pub(crate) use crate::function_info::FunctionInfo;

/// The VM-side record that a context's SCOPE word points at (C5): the unit and one of its
/// scope descriptors. A `&Scope` alone cannot name its slots: a slot name is a unit
/// `StringId`, which only the loaded unit maps to a heap string ([`LoadedUnit::string`]).
pub(crate) struct ContextScope {
    pub unit: *const LoadedUnit,
    pub scope: *const Scope,
}

/// The receiver flags of PerformEval step 8 (§19.2.1.1) that direct eval code was compiled
/// with: `in_function`, `in_method`, `in_derived_ctor`, `in_class_field_init` of its
/// [`EvalContext`]. All false for every other unit (global code: a script, a module, indirect
/// eval, `Function()`). A direct eval in the unit's function 0, or in an arrow inside it, has
/// the same GetThisEnvironment, so it takes them over (`interp/slow/eval.rs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct EvalReceiver {
    pub in_function: bool,
    pub in_method: bool,
    pub in_derived_ctor: bool,
    pub in_class_field_init: bool,
}

impl EvalReceiver {
    /// The receiver flags of `ctx`.
    pub fn of(ctx: &EvalContext) -> EvalReceiver {
        EvalReceiver {
            in_function: ctx.in_function,
            in_method: ctx.in_method,
            in_derived_ctor: ctx.in_derived_ctor,
            in_class_field_init: ctx.in_class_field_init,
        }
    }
}

/// (M3-P4, CX2-E9-1) A private name that direct eval code may use from its caller's classes
/// (the running PrivateEnvironment at the eval call, PerformEval step 10.b), and where its
/// class context is: `depth` contexts out from the eval's site context (the context that
/// function 0 of the eval unit closes over). `interp/slow/eval.rs` computes the list when it
/// compiles the eval code; `interp/slow/lookup.rs` resolves a `#x` of the eval code with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EvalPrivateName {
    /// The name without the `#`.
    pub name: String,
    /// A private method (not an accessor).
    pub method: bool,
    /// A private accessor (a getter, a setter or both).
    pub accessor: bool,
    /// A static method or static accessor.
    pub is_static: bool,
    /// Hops from the site context to the class context that binds the name.
    pub depth: u32,
}

/// The sloppy eval prologue of a unit function (`interp/slow/eval.rs` `prologue`): the byte
/// range of its first `CallRuntime DeclareEval*`, and its declarations in call order (the
/// constant index of the name, a function).
pub(crate) struct EvalPrologue {
    pub first: Option<(u32, u32)>,
    pub decls: Vec<(u32, bool)>,
}

/// A unit the isolate loaded. Boxed and kept until the isolate drops: frames, function cells
/// and dispatch slots point into it.
pub(crate) struct LoadedUnit {
    pub index: u32,
    pub file: String,
    pub unit: VerifiedUnit,
    pub infos: Box<[FunctionInfo]>,
    /// One record per unit scope, in scope id order (stable, like `infos`): contexts point at them.
    pub context_scopes: Box<[ContextScope]>,
    /// Per-function feedback (H16; `feedback.rs`).
    pub feedback: UnitFeedback,
    /// The receiver flags of direct eval code ([`EvalReceiver`]); set before the unit is pushed.
    pub eval_receiver: EvalReceiver,
    /// (CX2-E9-1) The caller's private names of direct eval code ([`EvalPrivateName`]), or empty.
    pub eval_private: Box<[EvalPrivateName]>,
    /// The [`EvalPrologue`] of function 0, decoded at its first `DeclareEval*` call. Every
    /// eval loads a new unit, so a run decodes its prologue once, not once per call.
    pub eval_prologue: OnceCell<EvalPrologue>,
    /// The ScriptOrModule of a `CodeKind::Eval` unit (eval code, `Function()`) for `import()` in
    /// it and its functions (`module::EvalReferrer`); set before the push. Else `None`.
    pub script_or_module: Option<crate::module::EvalReferrer>,
    /// Lone surrogates of eval or `Function()` source ([`LoneUnit`]); set after the push.
    pub lone: OnceCell<std::rc::Rc<[LoneUnit]>>,
    strings: Box<[Slot]>,
    consts: Box<[Box<[Slot]>]>,
    roots: Vec<RootId>,
    lines: OnceCell<LineTable>,
    /// (A1 EVAL-LAZY prototype) The record of a lazy eval unit (its functions other than 0
    /// are stubs with the `LAZY` slot kind, `lazy_eval.rs`); set once, at the load.
    pub lazy: OnceCell<Box<crate::lazy_eval::LazyRecord>>,
    /// (A1 EVAL-LAZY prototype) For the eager unit of a lazy eval unit: the lazy unit's index.
    /// Contexts that the lazy unit's function 0 made are the eval code's own contexts for the
    /// eager unit's functions ([`LoadedUnit::same_code`]).
    pub lazy_twin: Option<u32>,
}

impl LoadedUnit {
    /// Loads `unit`: materializes strings and constants (GC points; everything is rooted
    /// before the first allocation), builds function infos and registers bytecode ranges.
    pub fn load(rt: &Runtime, unit: VerifiedUnit, file: String, index: u32) -> Box<LoadedUnit> {
        let undefined = || Slot::new(Value::UNDEFINED);
        let feedback = UnitFeedback::new(rt, unit.functions.len());
        let mut lu = Box::new(LoadedUnit {
            index,
            file,
            strings: (0..unit.strings.len()).map(|_| undefined()).collect(),
            consts: unit
                .functions
                .iter()
                .map(|f| (0..f.constants.len()).map(|_| undefined()).collect())
                .collect(),
            roots: Vec::with_capacity(1 + unit.functions.len()),
            unit,
            infos: Box::new([]),
            context_scopes: Box::new([]),
            feedback,
            eval_receiver: EvalReceiver::default(),
            eval_private: Box::new([]),
            eval_prologue: OnceCell::new(),
            script_or_module: None,
            lone: OnceCell::new(),
            lines: OnceCell::new(),
            lazy: OnceCell::new(),
            lazy_twin: None,
        });
        // SAFETY: the slices live in boxes that the LoadedUnit owns. LoadedUnit has no Drop and
        // nothing removes these ranges (`roots` only records the ids). The Runtime keeps every
        // LoadedUnit until it drops (`Runtime::units` only grows), and it declares `heap`
        // before `units`, so the heap and its range table drop before the boxes. The slices
        // hold `undefined` now and Value bits later (never 0).
        unsafe {
            let id = rt
                .heap
                .add_root_range(NonNull::from(&lu.strings[..]), RootStrength::Strong);
            lu.roots.push(id);
            for c in lu.consts.iter() {
                let id = rt
                    .heap
                    .add_root_range(NonNull::from(&c[..]), RootStrength::Strong);
                lu.roots.push(id);
            }
        }
        // Every unit string is an atom (H19): one cell per text in the isolate, so a name
        // from two units, or from a unit and ToPropertyKey, is one key (bits compare).
        for (i, s) in lu.unit.strings.iter().enumerate() {
            let b = match s {
                ep9_bytecode::UnitString::Latin1(b) => atoms::intern_latin1(rt, b),
                ep9_bytecode::UnitString::Utf16(u) => atoms::intern_utf16(rt, u),
            };
            lu.strings[i].init(val(b));
        }
        for (fi, f) in lu.unit.functions.iter().enumerate() {
            for (k, c) in f.constants.iter().enumerate() {
                let b = match c {
                    Constant::Number(n) => Value::number(n.value()).to_bits(),
                    Constant::String(id) => lu.strings[id.index()].bits(),
                    // A literal: no size check (`load` cannot throw). A literal above MAX_BITS
                    // loads; a result above MAX_BITS throws (`bigint::from_result`). GC
                    // point: every const slot is a strong root range and holds undefined or a
                    // Value before the first allocation (above).
                    Constant::BigInt(c) => crate::bigint::alloc_literal(rt, c.negative, &c.limbs),
                    Constant::Oddball(o) => match o {
                        Oddball::Undefined => UNDEFINED,
                        Oddball::Null => NULL,
                        Oddball::True => TRUE,
                        Oddball::False => FALSE,
                        Oddball::Hole => HOLE,
                    },
                    _ => int32_bits(k as i32),
                };
                lu.consts[fi][k].init(val(b));
            }
        }
        // A raw pointer straight from the box (`&raw const`, no shared reborrow): the writes to
        // `lu.infos` and `lu.context_scopes` below go through the box, and a `&*lu` pointer would
        // be frozen and lose its permission at the first one (Miri, Tree Borrows).
        // `object::context_scope` later makes a `&LoadedUnit` from it.
        let unit_ptr: *const LoadedUnit = &raw const *lu;
        let infos: Box<[FunctionInfo]> = lu
            .unit
            .functions
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let name = f
                    .name
                    .map(|id| match &lu.unit.strings[id.index()] {
                        ep9_bytecode::UnitString::Latin1(b) => {
                            b.iter().map(|&c| char::from(c)).collect()
                        }
                        ep9_bytecode::UnitString::Utf16(u) => String::from_utf16_lossy(u),
                    })
                    .unwrap_or_default();
                FunctionInfo::bytecode(f, i as u32, lu.consts[i].as_ptr(), unit_ptr, name)
            })
            .collect();
        lu.infos = infos;
        // The scope table of a VerifiedUnit never changes (no DerefMut), and the box does not
        // move, so these pointers stay valid as long as the unit.
        let scopes: Box<[ContextScope]> = lu
            .unit
            .scopes
            .iter()
            .map(|scope| ContextScope {
                unit: unit_ptr,
                scope,
            })
            .collect();
        lu.context_scopes = scopes;
        let mut reg = rt.registry.borrow_mut();
        for info in lu.infos.iter() {
            // Empty bytecode never verifies, so len >= 1.
            let _ = reg.register(CodeEntry {
                kind: DispatchKind::Interp,
                start: info.code.addr(),
                len: info.code_len as usize,
                function: core::ptr::from_ref(info).addr(),
            });
        }
        lu
    }

    /// The heap string for unit string `id`.
    pub fn string(&self, id: usize) -> u64 {
        self.strings[id].bits()
    }

    /// 1-based line and UTF-16 column of a UTF-8 source offset, if the unit embeds source.
    ///
    /// The unit's [`LineTable`] (the field `lines`) is built at the first call, that is at the
    /// first stack text, `Error.prototype.stack` read or uncaught-error report that names the
    /// unit, and is kept as long as the unit: one scan of the source per unit, not one per
    /// frame (route ERR-STACK-LINES). Its size is in [`LineTable`]; a unit that never names a
    /// position pays only the empty cell. No GC point.
    pub fn line_column(&self, offset: u32) -> Option<(u32, u32)> {
        let src = self.unit.source.as_deref()?;
        let lc = self
            .lines
            .get_or_init(|| LineTable::new(src))
            .line_column(src, offset);
        Some((lc.line, lc.column))
    }

    /// Whether [`Self::line_column`] has built the line table (tests of ERR-STACK-LINES).
    #[cfg(test)]
    pub fn lines_built(&self) -> bool {
        self.lines.get().is_some()
    }

    /// The heap bytes of the line table, 0 before [`Self::line_column`] builds it (tests of
    /// ERR-STACK-LINES).
    #[cfg(test)]
    pub fn line_table_bytes(&self) -> usize {
        self.lines.get().map_or(0, LineTable::heap_bytes)
    }
}

impl LoadedUnit {
    /// (A1 EVAL-LAZY prototype) Whether `self` and `other` are the same eval code: the same
    /// unit, or a lazy unit and its eager unit (`lazy_twin`). The private-name walks
    /// (`slow/lookup.rs` `resolve_private`, `slow/eval.rs` `private_environment`) use it: a
    /// function of the eager unit runs in contexts that the lazy unit's function 0 made.
    pub fn same_code(&self, other: &LoadedUnit) -> bool {
        self.index == other.index
            || self.lazy_twin == Some(other.index)
            || other.lazy_twin == Some(self.index)
    }
}

/// (SHIM-TOSTRING; 07-runtime.md §7, the VM part; H05-Q3) One lone surrogate of the JS string
/// that an eval or `Function()` unit was compiled from: the unit source (the decoded text, H05
/// A2) has U+FFFD at the byte offset `at`, where the string had the code unit `unit`.
/// `Cx::load_kept` keeps the list in [`LoadedUnit::lone`] (`abi/script.rs` `lone_units`), set
/// once right after the push; the units of eval-cache hits share the list of the kept unit.
/// `Cx::function_source_text` puts the code units back ([`with_lone_units`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LoneUnit {
    pub at: u32,
    pub unit: u16,
}

impl LoadedUnit {
    /// The kept lone surrogates with `start <= at < end` ([`LoneUnit`]): none for a unit that
    /// keeps no list (every unit but eval or `Function()` code from a string with one).
    pub fn lone_within(&self, start: u32, end: u32) -> &[LoneUnit] {
        lone_in(self.lone.get().map_or(&[], |l| &l[..]), start, end)
    }
}

/// The part of `lone` (sorted by `at`) with `start <= at < end`.
pub(crate) fn lone_in(lone: &[LoneUnit], start: u32, end: u32) -> &[LoneUnit] {
    let a = lone.partition_point(|l| l.at < start);
    let b = lone.partition_point(|l| l.at < end);
    &lone[a..b]
}

/// The UTF-16 code units of `text`, the bytes from `start` on of a unit source, with the code
/// unit of each of `lone` (sorted by `at`) where the text has its U+FFFD. An entry that does
/// not name a U+FFFD of the text changes nothing.
pub(crate) fn with_lone_units(text: &str, start: u32, lone: &[LoneUnit]) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len());
    let mut next = lone.iter().peekable();
    let mut buf = [0u16; 2];
    for (i, c) in text.char_indices() {
        let at = start as usize + i;
        while next.next_if(|l| (l.at as usize) < at).is_some() {}
        if c == char::REPLACEMENT_CHARACTER
            && let Some(l) = next.next_if(|l| l.at as usize == at)
        {
            out.push(l.unit);
        } else {
            out.extend_from_slice(c.encode_utf16(&mut buf));
        }
    }
    out
}

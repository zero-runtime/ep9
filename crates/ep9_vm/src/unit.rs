//! Loaded units. Function infos (the v0 SharedFunctionInfo) are in `function_info.rs`.
//!
//! ```text
//! VerifiedUnit --load--> LoadedUnit (boxed, never freed while the isolate lives)
//!                          slots:    [Slot]       unit string table as atoms, then the
//!                                                 constant pool of each function     (root range)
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

use core::cell::{Cell, OnceCell};
use core::ops::Range;
use core::ptr::NonNull;

use ep9_bytecode::{
    Constant, EvalContext, Function, Latin1, LineTable, Oddball, Scope, UnitString, VerifiedUnit,
};
use ep9_heap::{RootStrength, Slot};
use ep9_mem::{CollectKept, KBox, KVec, Kept, kvec};
use ep9_value::Value;

use crate::atoms;
use crate::dispatch::{CodeEntry, DispatchKind};
use crate::feedback::UnitFeedback;
use crate::frame::{FALSE, HOLE, NULL, TRUE, UNDEFINED, int32_bits};
use crate::runtime::{Runtime, val};

use crate::function_info::FnName;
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
    /// [`EvalContext::direct`], for the debugger (`debug/`): the code finds `this` by its name.
    pub direct: bool,
}

impl EvalReceiver {
    /// The receiver flags of `ctx`.
    pub fn of(ctx: &EvalContext) -> EvalReceiver {
        EvalReceiver {
            in_function: ctx.in_function,
            in_method: ctx.in_method,
            in_derived_ctor: ctx.in_derived_ctor,
            in_class_field_init: ctx.in_class_field_init,
            direct: ctx.direct,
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
    /// (A1 EVAL-LAZY, `lazy_eval.rs` Z6) The index of the unit that stands for the code of this
    /// one: the lazy unit, for a unit that holds a part or all of the same eval code; else its own.
    pub code: u32,
    pub file: String,
    pub unit: VerifiedUnit,
    pub infos: KBox<[FunctionInfo]>,
    /// One record per unit scope, in scope id order (stable, like `infos`): contexts point at them.
    pub context_scopes: KBox<[ContextScope]>,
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
    pub script_or_module: Option<std::rc::Rc<crate::module::EvalReferrer>>,
    /// Lone surrogates of the source ([`LoneUnit`] names the units); set after the push.
    pub lone: OnceCell<std::rc::Rc<[LoneUnit]>>,
    /// The first `names` unit strings, then the constant pool of each function, in function id
    /// order: one strong root range.
    slots: KBox<[Slot]>,
    /// The root of the JS string whose bytes the source is, if the source is no copy (`eval_text.rs`).
    pub text: OnceCell<Box<crate::eval_text::TextRoot>>,
    /// The unit strings with a slot: all, or the ones that the code of a fragment reads
    /// ([`names_read`]).
    names: usize,
    lines: OnceCell<LineTable>,
    /// The characters at the start of line 1 that the host put there: the file does not have them
    /// (HH-5, `Cx::run_script_in_wrapper`).
    pub head: Cell<u32>,
    /// For eval code and `Function()` code, with the stack API (`stack_frames.rs`): the function that
    /// called eval and the bytecode offset of the call. A FunctionInfo lives as long as the isolate.
    pub origin: Cell<Option<(*const FunctionInfo, u32)>>,
    /// Where the name of a `sourceURL` comment of eval code stands in its text, once a stack trace needed it
    /// (`stack_frames.rs`): the search reads the whole text.
    pub source_url: OnceCell<Option<Range<usize>>>,
    /// Whether the frames of this unit are in no stack trace; `None`: nobody asked the host yet
    /// (`StackHooks::is_hidden`).
    pub hidden: Cell<Option<bool>>,
    /// (A1 EVAL-LAZY) The record of a lazy eval unit or of a fragment of one (they have stubs
    /// with the `LAZY` slot kind, `lazy_eval.rs`); set once, at the load.
    pub lazy: OnceCell<Box<crate::lazy_eval::LazyRecord>>,
    /// The native part of a unit file, in an isolate that runs unit code (`unit_hot.rs`); set once,
    /// at the end of the load.
    pub native: OnceCell<Box<crate::unit_hot::HotCode>>,
}

impl LoadedUnit {
    /// Loads `unit`: materializes strings and constants (GC points; everything is rooted
    /// before the first allocation), builds function infos and registers bytecode ranges.
    ///
    /// ```text
    /// slots   string 0 .. string s-1 | constants of function 0 | of function 1 | ...
    ///                                  ^ FunctionInfo::consts    ^
    /// ```
    pub fn load(rt: &Runtime, unit: VerifiedUnit, file: String, index: u32) -> KBox<LoadedUnit> {
        let names = unit.strings.len();
        Self::load_names(rt, unit, file, index, names)
    }

    /// [`LoadedUnit::load`] of a fragment (`lazy_eval.rs`): only the names that its code reads
    /// become atoms ([`names_read`]).
    pub fn load_fragment(
        rt: &Runtime,
        unit: VerifiedUnit,
        file: String,
        index: u32,
    ) -> KBox<LoadedUnit> {
        let names = names_read(&unit);
        Self::load_names(rt, unit, file, index, names)
    }

    fn load_names(
        rt: &Runtime,
        unit: VerifiedUnit,
        file: String,
        index: u32,
        names: usize,
    ) -> KBox<LoadedUnit> {
        // T3 of `eval_text.rs`.
        debug_assert!(
            crate::eval_text::is_of(rt, unit.source.as_ref()),
            "a unit with the text of a string of another isolate"
        );
        let constants: usize = unit.functions.iter().map(|f| f.constants.len()).sum();
        let feedback = UnitFeedback::new(rt, unit.functions.len());
        let new = LoadedUnit {
            index,
            code: index,
            file,
            names,
            slots: (0..names + constants)
                .map(|_| Slot::new(Value::UNDEFINED))
                .collect_kept()
                .into(),
            unit,
            infos: kvec().into(),
            context_scopes: kvec().into(),
            feedback,
            eval_receiver: EvalReceiver::default(),
            eval_private: Box::new([]),
            eval_prologue: OnceCell::new(),
            script_or_module: None,
            lone: OnceCell::new(),
            text: OnceCell::new(),
            lines: OnceCell::new(),
            head: Cell::new(0),
            origin: Cell::new(None),
            source_url: OnceCell::new(),
            hidden: Cell::new(None),
            lazy: OnceCell::new(),
            native: OnceCell::new(),
        };
        let mut lu = Box::new_in(new, Kept);
        // SAFETY: the slice lives in a box that the LoadedUnit owns. LoadedUnit has no Drop and
        // nothing removes this range or replaces the box. The Runtime keeps every LoadedUnit
        // until it drops (`Runtime::units` only grows), and it declares `heap` before `units`,
        // so the heap and its range table drop before the box. The slice holds `undefined` now
        // and Value bits later (never 0).
        let range = unsafe {
            rt.heap
                .add_root_range(NonNull::from(&lu.slots[..]), RootStrength::Strong)
        };
        // Every unit string is an atom (H19): one cell per text in the isolate, so a name
        // from two units, or from a unit and ToPropertyKey, is one key (bits compare).
        for (i, s) in lu.unit.strings[..names].iter().enumerate() {
            let b = match s {
                ep9_bytecode::UnitString::Latin1(b) => atoms::intern_latin1(rt, b),
                ep9_bytecode::UnitString::Utf16(u) => atoms::intern_utf16(rt, u),
            };
            lu.slots[i].init(val(b));
        }
        let mut pool = names;
        for f in &lu.unit.functions {
            for (k, c) in f.constants.iter().enumerate() {
                let b = match c {
                    Constant::Number(n) => Value::number(n.value()).to_bits(),
                    Constant::String(id) => lu.string(id.index()),
                    // A literal: no size check (`load` cannot throw). A literal above MAX_BITS
                    // loads; a result above MAX_BITS throws (`bigint::from_result`). GC
                    // point: every const slot is in a strong root range and holds undefined or
                    // a Value before the first allocation (above).
                    Constant::BigInt(c) => crate::bigint::alloc_literal(rt, c.negative, &c.limbs),
                    Constant::Oddball(o) => match o {
                        Oddball::Undefined => UNDEFINED,
                        Oddball::Null => NULL,
                        Oddball::True => TRUE,
                        Oddball::False => FALSE,
                        Oddball::Hole => HOLE,
                    },
                    // CLOSURE-SITE: the fast bodies of `closure_site.rs` read the id here.
                    Constant::Function(id) => int32_bits(id.index() as i32),
                    Constant::Scope(id) => int32_bits(id.index() as i32),
                    _ => int32_bits(k as i32),
                };
                lu.slots[pool + k].init(val(b));
            }
            pool += f.constants.len();
        }
        // SAFETY: the 2 loops above are the only stores into the slots (`string` and
        // `FunctionInfo::constant` read them), so from here on no slot changes.
        let fixed = unsafe { rt.heap.fix_root_range(range) };
        debug_assert!(fixed, "the range of the unit is a strong range");
        // A raw pointer straight from the box (`&raw const`, no shared reborrow): the writes to
        // `lu.infos` and `lu.context_scopes` below go through the box, and a `&*lu` pointer would
        // be frozen and lose its permission at the first one (Miri, Tree Borrows).
        // `object::context_scope` later makes a `&LoadedUnit` from it.
        let unit_ptr: *const LoadedUnit = &raw const *lu;
        let mut pool = names;
        let records = crate::tier::first_mark(rt);
        let infos = lu
            .unit
            .functions
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let name = match f.name {
                    // SAFETY: the infos are dropped with the unit, whose strings never change (no
                    // DerefMut) and stay where they are when the box is moved.
                    Some(id) => unsafe { FnName::in_unit(&lu.unit.strings[id.index()]) },
                    None => FnName::InUnit(""),
                };
                let consts = &lu.slots[pool..pool + f.constants.len()];
                pool += consts.len();
                FunctionInfo::bytecode(f, i as u32, consts.as_ptr(), unit_ptr, name, records)
            })
            .collect_kept();
        lu.infos = infos.into();
        // The scope table of a VerifiedUnit never changes (no DerefMut), and the box does not
        // move, so these pointers stay valid as long as the unit.
        let scopes = lu
            .unit
            .scopes
            .iter()
            .map(|scope| ContextScope {
                unit: unit_ptr,
                scope,
            })
            .collect_kept();
        lu.context_scopes = scopes.into();
        let entries = lu.infos.iter().map(|info| CodeEntry {
            kind: DispatchKind::Interp,
            start: info.code.addr(),
            // Empty bytecode never verifies, so this is 1 or more.
            len: info.code_len as usize,
            function: core::ptr::from_ref(info).addr(),
        });
        rt.registry.borrow_mut().register_unit(entries);
        crate::unit_hot::attach(rt, &lu);
        lu
    }

    /// The heap string for unit string `id`.
    pub fn string(&self, id: usize) -> u64 {
        self.slots[..self.names][id].bits()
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
        if lc.line == 1 {
            // A position in the text of the host is the start of the file.
            return Some((1, lc.column.saturating_sub(self.head.get()).max(1)));
        }
        Some((lc.line, lc.column))
    }

    /// The bytes of this unit and of its tables, without its text ([`crate::Isolate::off_heap_bytes`]). It
    /// leaves out what few units have and what is small: the import and export records, the hints of
    /// types, the record of lazy eval code.
    pub fn table_bytes(&self) -> usize {
        fn table<T>(v: &KVec<T>) -> usize {
            v.capacity() * size_of::<T>()
        }
        let string = |s: &UnitString| match s {
            // A short one lies in the table of the strings.
            UnitString::Latin1(s) if s.len() <= Latin1::SHORT => 0,
            UnitString::Latin1(s) => s.len(),
            UnitString::Utf16(s) => size_of_val(&**s),
        };
        let constant = |c: &Constant| match c {
            Constant::BigInt(c) => size_of_val(&*c.limbs),
            Constant::JumpTable(t) => size_of_val(&**t),
            Constant::ArrayBoilerplate(t) => size_of_val(&**t),
            Constant::ObjectBoilerplate(t) => size_of_val(&**t),
            Constant::TemplateObject(t) => size_of_val(&**t),
            _ => 0,
        };
        let function = |f: &Function| {
            f.bytecode.capacity()
                + table(&f.constants)
                + f.constants.iter().map(constant).sum::<usize>()
                + table(&f.feedback_slots)
                + table(&f.handlers)
                + f.positions.heap_bytes()
        };
        let unit = &self.unit;
        size_of::<LoadedUnit>()
            + self.file.capacity()
            + table(&unit.strings)
            + unit.strings.iter().map(string).sum::<usize>()
            + table(&unit.scopes)
            + unit.scopes.iter().map(|s| table(&s.slots)).sum::<usize>()
            + table(&unit.functions)
            + unit.functions.iter().map(function).sum::<usize>()
            + size_of_val(&*self.infos)
            + size_of_val(&*self.context_scopes)
            + size_of_val(&*self.slots)
            + self.lines.get().map_or(0, LineTable::heap_bytes)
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
    /// (A1 EVAL-LAZY) Whether `self` and `other` are the same eval code: the same unit, or 2 of
    /// a lazy unit, its fragments and its eager unit ([`LoadedUnit::code`]). The private-name walks
    /// (`slow/lookup.rs` `resolve_private`, `slow/eval.rs` `private_environment`) use it: a
    /// function of one of them runs in contexts that functions of the others made.
    pub fn same_code(&self, other: &LoadedUnit) -> bool {
        self.code == other.code
    }

    /// (A1 EVAL-LAZY) Whether this is a fragment of a lazy eval unit. No unit file has one, so
    /// no fact snapshot names its functions, and nobody hashes its content (it has the whole
    /// text of the eval code).
    pub fn is_fragment(&self) -> bool {
        self.lazy.get().is_some_and(|r| r.is_fragment())
    }
}

/// The number of strings of the fragment `unit`, from the first one, that hold every string that
/// its code can read: the constants, the function names, and the slot names of the scopes from
/// function 1 on. The names of the scopes around function 1 are for the front end and for the
/// checks at the load: at run time, a name of an outer scope is read through a context, and that
/// is a context of the unit whose function made it (`object::context_scope`). `UnitBuilder` puts
/// the strings that only these scopes have at the end of the table.
fn names_read(unit: &ep9_bytecode::CompiledUnit) -> usize {
    let mut names = 0;
    let mut read = |id: ep9_bytecode::StringId| names = names.max(id.index() + 1);
    for f in &unit.functions {
        f.name.into_iter().for_each(&mut read);
        for c in &f.constants {
            match c {
                Constant::String(id) => read(*id),
                Constant::TemplateObject(strings) => {
                    for &(raw, cooked) in strings {
                        read(raw);
                        cooked.into_iter().for_each(&mut read);
                    }
                }
                // Strings of a boilerplate are constants of their own.
                Constant::ArrayBoilerplate(_) | Constant::ObjectBoilerplate(_) => {}
                Constant::Number(_)
                | Constant::BigInt(_)
                | Constant::Function(_)
                | Constant::Scope(_)
                | Constant::JumpTable(_)
                | Constant::Oddball(_) => {}
            }
        }
    }
    let outer = unit.functions.get(1).and_then(|f| f.outer_scope);
    let first = outer.map_or(0, |s| s.index() + 1);
    for slot in unit.scopes[first..].iter().flat_map(|s| &s.slots) {
        read(slot.name);
    }
    names
}

/// (SHIM-TOSTRING; 07-runtime.md §7, the VM part; H05-Q3) One lone surrogate of the JS string
/// that an eval or `Function()` unit, or a Script unit of `Cx::run_script_from_code_units`, was
/// compiled from: the unit source (the decoded text, H05 A2) has U+FFFD at the byte offset
/// `at`, where the string had the code unit `unit`. `Cx::load_kept` keeps the list in
/// [`LoadedUnit::lone`] (`abi/script.rs` `lone_units`), set once right after the push; the
/// units of eval-cache hits share it. `Cx::function_source_text` puts the code units back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LoneUnit {
    pub at: u32,
    pub unit: u16,
}

impl LoadedUnit {
    /// The kept lone surrogates with `start <= at < end` ([`LoneUnit`]): none for a unit that
    /// keeps no list (every unit but the ones that [`LoneUnit`] names, from a string with one).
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

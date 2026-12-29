//! A1 EVAL-LAZY (lane L1, R37 section 5.6): the lazy unit U of eval code. Function 0
//! is generated as today; every other function gets a stub, but for those that run at once (L7).
//! The VM keeps U's stubs out of every call path (its LAZY slot kind) and, at the first call of a
//! closure of one, asks for that function alone (`one.rs`, [`generate_one`]: the fragment unit F)
//! or compiles the same text eagerly (unit E), and runs that function.
//!
//! [`LazyEval`] is the switch of the hosts, and [`LazyEval::DEFAULT`] the one place of its
//! default. `ep9_vm` does not link this crate, and its config types are Frozen (H20), so the
//! host reads the default and gives the isolate the hooks
//! (`ep9_vm::Isolate::set_lazy_eval_hooks`).
//!
//! ```text
//! generate_unit(.., Some(lazy))   (mod.rs; one function: the eager unit)
//!   function 0: gen_job(Job::Program), as today
//!   Auto and function 0 holds a JS call (H-CALL, `runs_calls`) -> its child jobs go on the
//!                                                                 queue: the eager unit E
//!   else then_stubs:
//!         each child job of a compiled function
//!           in Lazy::eager            -> compiled, its child jobs too (L7)
//!           else                      -> stub(job_meta(job), notes)  (exact meta: name, length,
//!                                                                     source range, flags)
//!         every other function        -> stub(function_meta(.., None, None))
//!         -> U (`true`)
//! generate_one                    F: function 0 a stub, function 1 the function, then_stubs
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | L1 | U's function 0 is E's function 0, byte for byte, with the same scope table and the same string ids for them | Both come from the same `gen_job(Job::Program)` over the same `UnitCtx`; `UnitBuilder::finish` interns the scope names, then function 0's strings, before any other function |
//! | L2 | A stub is `LdaUndefined; Throw` with the function's meta (`ep9_bytecode::is_stub`): no registers, feedback slots or positions, and no constants but the notes (L8) | It verifies (a terminator last), and if any path ran it, it throws (fail-loud) |
//! | L3 | A child of a compiled function gets the meta of its job; the others get the scope-pass meta with no name and no parameters | Only the compiled functions run in U, so only their children get closures (name, `length`, `toString` read the meta) |
//! | L4 | H-CALL, only for a text with no skeleton unit: a `Call*`, `Construct*` or `GetIterator` op in function 0, or a `CallRuntime` of `ResolvePossiblyDirectEval` or `RunClassFieldsInitializer` | A speed rule only: a text whose top level calls its own functions would compile twice. A static block and a static field initializer run through `CallProperty0` (class_fields.rs). The functions of a skeleton unit (L6) compile one by one |
//! | L5 | MIN_TEXT: in Auto a text under [`LazyEval::MIN_TEXT`] is eager (`compile_lazy_at`, before the parse) | A speed rule only, as L4 |
//! | L6 | A skeleton unit (`recognize`, `eval.rs` `skeleton_unit`): the parse text has blanks for the skipped function bodies, and the scope pass gets what they use. The unit has no function and no scope of a skipped body. Its function 0 is E's but for the ids in the constant pool, and the outer scopes of each function that function 0 makes are E's ([`skeleton_matches`]) | Function 0's code depends on its own AST and on the bindings that inner functions use; nothing else of a skipped body reaches it |
//! | L7 | The functions of [`Lazy::eager`] are compiled in U and in F, each if the function around it is. Their code is E's as function 0's is (L6) | They run as soon as the code around them does (`recognize`: the hints of a call). Alone, each costs a parse and a unit more |
//! | L8 | A stub that a closure can have holds the notes ([`Notes`]) of what `one.rs` needs and the tables of the unit do not say | A slot with the mode `Var` does not tell whether it has a hole check (`this` of a derived constructor, a class name) |
//! | L9 | In a file the notes also name each slot with a TDZ that the function uses with no hole check | A closure that is made after the declaration needs none (`scope/resolve.rs` T2), and in the unit of the function alone no table has the place of the declaration. The scope pass of U has it, also for the names in a skipped body |
//! | L11 | In a module the notes name the cell of each exported `let`, `const` and class that the function uses, with its hole check, and that of an `import * as`, which has none | The records of the module say which name has which cell, and not what the name is |
//! | L10 | The two hidden functions of a class (its fields and its static elements), a default constructor, and the constructor of a class with an instance initializer compile with the class | The first three have no text of their own, and the last one calls the initializer: alone it does not see that there is one |

use ep9_bytecode::{
    BLANK_NAME, CodeKind, CompiledUnit, Constant, FunctionCode, FunctionId, FunctionMeta,
    Instructions, Opcode, OpcodeFlags, RuntimeId, ScopeId, StringId, UnitBuilder, UnitString,
    VariableMode, VerifiedUnit, is_stub,
};
use ep9_mem::AVec;

use super::regopt::Scratch;
use super::{
    CodegenError, CompileOptions, Job, Parsed, UnitCtx, build_error, function_meta, gen_job,
    gen_with_meta, job_meta, nameless_meta,
};
use crate::buffers::with_compile_arena;
use crate::scope::{
    BindingKind, BindingLocation, FunctionInfo, FunctionKind, Resolution, ScopeAnalysis,
};

/// When the lazy entries (`compile_eval_lazy`, `compile_function_ctor_lazy`) give stubs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LazyMode {
    /// Stubs, unless the text is under [`LazyEval::MIN_TEXT`], or function 0 holds a JS call
    /// (H-CALL) and the recognizer does not take the text: then the eager unit.
    Auto,
    /// Stubs whenever the unit has more than one function (tests, the information column).
    Force,
}

/// The lazy-eval switch of a host (`--lazy-eval`): which texts of an isolate go through the
/// lazy entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LazyEval {
    /// None: every eval and `Function()` unit is eager.
    Off,
    /// Eval code, in [`LazyMode::Auto`]; `Function()` bodies are eager.
    On,
    /// Eval code and `Function()` bodies, in [`LazyMode::Force`].
    Force,
}

impl LazyEval {
    /// The default of every host: `ep9`, `ep9 --reprl`, `ep9rt` and the other users of
    /// `ep9_rt`, and the test262 runner. Change it only here.
    pub const DEFAULT: LazyEval = LazyEval::On;

    /// The default of the same hosts, but for REPRL, for the files of a program (`--lazy-files`,
    /// [`crate::set_lazy_files`]). Change it only here. Off: H04-Q1 and H01 B2 say that scripts and
    /// modules stay eager and that only eval code runs through the recognizer; the change to `On` is
    /// a change of these texts too.
    pub const FILES: LazyEval = LazyEval::Off;

    /// [`LazyMode::Auto`] takes a text of this many bytes or more; a shorter one is eager: it
    /// compiles in less time than its functions one by one, if they run. The value is a choice:
    /// far above a text of a few small functions, and far below a small library (8 KB).
    pub const MIN_TEXT: usize = 1024;

    /// Every value, in the order of the names in the usage texts.
    pub const ALL: [LazyEval; 3] = [LazyEval::Off, LazyEval::On, LazyEval::Force];

    /// The name of the value in flags, env settings and reports.
    pub fn name(self) -> &'static str {
        match self {
            LazyEval::Off => "off",
            LazyEval::On => "on",
            LazyEval::Force => "force",
        }
    }

    /// The value of that [`name`](LazyEval::name).
    pub fn from_name(name: &str) -> Option<LazyEval> {
        LazyEval::ALL.into_iter().find(|l| l.name() == name)
    }

    /// The mode of eval code (`compile_eval_lazy`); `None`: the eager entry.
    pub fn eval_mode(self) -> Option<LazyMode> {
        match self {
            LazyEval::Off => None,
            LazyEval::On => Some(LazyMode::Auto),
            LazyEval::Force => Some(LazyMode::Force),
        }
    }

    /// The mode of `Function()` bodies (`compile_function_ctor_lazy`); `None`: the eager entry.
    pub fn function_mode(self) -> Option<LazyMode> {
        match self {
            LazyEval::Off | LazyEval::On => None,
            LazyEval::Force => Some(LazyMode::Force),
        }
    }
}

/// Which functions of a lazy unit are compiled.
#[derive(Clone, Copy)]
pub(crate) struct Lazy<'f> {
    /// `Auto`: with the H-CALL rule (L4).
    pub(crate) mode: LazyMode,
    /// The functions that compile with the code around them (L7), by the start of their body, or
    /// of the function for an arrow function: `recognize::Recognized::eager`.
    pub(crate) eager: &'f [u32],
}

/// [`super::generate_unit`] with the register optimizer on (the eval entry, `eval.rs`).
pub(crate) fn generate_lazy(
    parsed: Parsed<'_>,
    sa: &ScopeAnalysis,
    options: CompileOptions,
    lazy: Option<Lazy<'_>>,
) -> Result<(VerifiedUnit, bool), CodegenError> {
    super::generate_unit(parsed, sa, options, super::regopt::DEFAULT, lazy)
}

/// The lazy part of `generate_unit`: pops `Job::Program` from `queue` and sets function 0. Then
/// either (H-CALL in `Auto`) queues its child jobs and returns `false`, so the caller's loop
/// makes the eager unit, or sets every other function ([`then_stubs`]) and returns `true` (the
/// queue is empty and `done` all true).
pub(super) fn program_then_stubs<'a, 's>(
    cx: &'s UnitCtx<'s>,
    parsed: Parsed<'a>,
    unit: &mut UnitBuilder,
    queue: &mut AVec<'s, Job<'a>>,
    head: &mut usize,
    done: &mut [bool],
    lazy: Lazy<'_>,
) -> Result<bool, CodegenError> {
    if *head >= queue.len() {
        return Err(CodegenError::Internal(
            "lazy unit: no function 0 job".into(),
        ));
    }
    let job = queue[*head];
    *head += 1;
    let (id, code, jobs) = gen_job(cx, parsed, job).map_err(|e| *e)?;
    if id.0 != 0 {
        return Err(CodegenError::Internal(format!(
            "lazy unit: the first job is function {}",
            id.0
        )));
    }
    let calls = lazy.mode == LazyMode::Auto && runs_calls(&code);
    unit.set_function(FunctionId(0), code);
    done[0] = true;
    if calls {
        queue.extend(jobs);
        return Ok(false);
    }
    then_stubs(cx, parsed, unit, jobs, done, lazy.eager)?;
    Ok(true)
}

/// Sets the functions that `done` lacks. `jobs` are those that the code of the unit makes so far:
/// each one in `eager` is compiled, and so are its functions in `eager`; every other one gets a
/// stub.
fn then_stubs<'a, 's>(
    cx: &'s UnitCtx<'s>,
    parsed: Parsed<'a>,
    unit: &mut UnitBuilder,
    mut jobs: AVec<'s, Job<'a>>,
    done: &mut [bool],
    eager: &[u32],
) -> Result<(), CodegenError> {
    let sa = cx.sa;
    let notes = Notes::of(cx);
    let mut head = 0usize;
    let mut note_buf: AVec<'s, f64> = Vec::new_in(cx.arena);
    while head < jobs.len() {
        let job = jobs[head];
        head += 1;
        let (id, start) = match &job {
            Job::Program => {
                return Err(CodegenError::Internal(
                    "lazy unit: a child job of function 0".into(),
                ));
            }
            Job::Function { id, node, .. } => (*id, node.body.as_ref().map(|b| b.span.start)),
            Job::Arrow { id, node, .. } => (*id, Some(node.span.start)),
            Job::DefaultConstructor { id, .. } => (*id, None),
        };
        // L10.
        let f = sa.function(id);
        let with_class = match f.kind {
            FunctionKind::ClassConstructor | FunctionKind::DerivedConstructor => {
                has_initializer(sa, f)
            }
            kind => kind.is_synthetic(),
        };
        if std::mem::replace(&mut done[id.index()], true) {
            return Err(CodegenError::Internal(format!(
                "function {} generated twice",
                id.0
            )));
        }
        let code = if with_class || start.is_some_and(|at| eager.binary_search(&at).is_ok()) {
            let (_, code, children) = gen_job(cx, parsed, job).map_err(|e| *e)?;
            jobs.extend(children);
            code
        } else {
            note_buf.clear();
            notes.for_function(sa, id, &mut note_buf);
            FunctionCode::stub(job_meta(cx, &job), &note_buf)
        };
        unit.set_function(FunctionId(id.0), code);
    }
    for (i, d) in done.iter_mut().enumerate() {
        if !std::mem::replace(d, true) {
            let meta = function_meta(cx, &sa.functions()[i], None, None);
            unit.set_function(FunctionId(i as u32), FunctionCode::stub(meta, &[]));
        }
    }
    Ok(())
}

/// Whether `f` is the function `g`, which has no smaller id, or one around it.
fn is_around(sa: &ScopeAnalysis, f: crate::scope::FunctionId, g: u32) -> bool {
    let mut g = Some(crate::scope::FunctionId(g));
    while let Some(at) = g
        && at.0 > f.0
    {
        g = sa.function(at).parent;
    }
    g == Some(f)
}

/// The class whose constructor is `f` has an instance initializer.
fn has_initializer(sa: &ScopeAnalysis, f: &FunctionInfo) -> bool {
    let class = f.outer_scope.and_then(|s| sa.scope(s).class.as_ref());
    class.is_some_and(|c| c.instance_initializer.is_some())
}

/// The notes of the stubs of a unit (L8): what a compile of the function alone (`one.rs`) needs
/// and what the tables of the unit do not say. They are numbers in the constant pool of the stub:
/// `-flags`, or a slot as `scope * 2^32 + slot`: one whose mode shows no TDZ and that has one, or
/// with [`NOTE_NO_CHECK`] one whose mode shows a TDZ and that the function uses with no hole check.
struct Notes<'c, 's> {
    cx: &'c UnitCtx<'s>,
    /// The context slots whose mode is `Var` and that have a TDZ, in the order of the scopes.
    tdz: AVec<'s, (ScopeId, u32)>,
    /// L9, in a file: the function, and a context slot with a TDZ that it uses with no hole check.
    /// Sorted.
    no_check: AVec<'s, (u32, ScopeId, u32)>,
    /// L11, in a module: the function, and the note of a cell that it uses. Sorted.
    cells: AVec<'s, (u32, u64)>,
}

/// The function is a function expression with a name: it has a scope for that name.
pub(crate) const NOTE_NAMED: u32 = 1;
/// The function never compiles alone.
pub(crate) const NOTE_NOT_ALONE: u32 = 2;
const NOTE_SLOTS: f64 = 4_294_967_296.0;
/// Added to the number of a slot (L9). A scope that a note names is below 2^20.
const NOTE_NO_CHECK: u64 = 1 << 52;

/// The scope in the note of a module cell; [`Notes::for_function`] names no scope with this number.
const NOTE_CELLS: u32 = (1 << 20) - 1;
/// In the slot of such a note: the binding is a `const`. The bits below [`NOTE_IMPORT`] are the cell
/// without its sign.
const NOTE_CONSTANT: u32 = 1 << 31;
/// The cell is below 0.
const NOTE_IMPORT: u32 = 1 << 30;

/// How far the notes look up the scopes, and how many slots they name. Past it: not alone. (A
/// text can have many functions below many scopes.)
const NOTE_WALK: usize = 256;
const NOTE_COUNT: usize = 64;
/// The same in a file, where a function that does not compile alone costs the whole file again.
const NOTE_COUNT_FILE: usize = 4096;

/// A note about a name that the function uses.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Note {
    /// A context slot.
    Slot {
        scope: u32,
        slot: u32,
        checked: bool,
    },
    /// The module cell of an exported `let`, `const` or class, or of `import * as` (below 0).
    Cell {
        cell: i32,
        constant: bool,
        checked: bool,
    },
}

/// What the notes `constants` of a stub say: its flags, and the names to `note`.
pub(crate) fn read_notes(constants: &[Constant], mut note: impl FnMut(Note)) -> u32 {
    let mut flags = 0;
    for c in constants {
        match c {
            Constant::Number(n) if n.value() < 0.0 => flags |= -n.value() as u32,
            Constant::Number(n) => {
                // An integer: the scope times `NOTE_SLOTS` (2^32), plus the slot. Not `%` on
                // floats, which is `fmod` or an FMA (H36).
                let n = n.value() as u64;
                let scope = (n & (NOTE_NO_CHECK - 1)) >> 32;
                let (scope, slot, checked) = (scope as u32, n as u32, n & NOTE_NO_CHECK == 0);
                note(if scope == NOTE_CELLS {
                    let cell = (slot & (NOTE_IMPORT - 1)) as i32;
                    Note::Cell {
                        cell: if slot & NOTE_IMPORT == 0 { cell } else { -cell },
                        constant: slot & NOTE_CONSTANT != 0,
                        checked,
                    }
                } else {
                    Note::Slot {
                        scope,
                        slot,
                        checked,
                    }
                });
            }
            _ => flags |= NOTE_NOT_ALONE,
        }
    }
    flags
}

impl<'c, 's> Notes<'c, 's> {
    fn of(cx: &'c UnitCtx<'s>) -> Self {
        let sa = cx.sa;
        let arena = cx.arena;
        let mut tdz: AVec<'s, _> = Vec::new_in(arena);
        tdz.extend(
            sa.bindings()
                .iter()
                .filter(|b| b.tdz && super::variable_mode(b.kind) == VariableMode::Var)
                .filter_map(|b| match b.location {
                    BindingLocation::Context { scope, slot } => Some((ScopeId(scope.0), slot)),
                    _ => None,
                }),
        );
        tdz.sort_unstable();
        let (mut no_check, mut cells) = (Vec::new_in(arena), Vec::new_in(arena));
        // For each binding, once with no hole check and once with it: a function that has the note,
        // as every function has that is around it, plus 1. 0: none.
        let mut noted: AVec<'s, u32> = Vec::new_in(arena);
        if cx.code != CodeKind::Eval {
            for r in sa.references() {
                let Resolution::Binding {
                    binding,
                    hole_check,
                    ..
                } = r.resolution
                else {
                    continue;
                };
                let b = sa.binding(binding);
                if !(b.tdz || b.kind.has_tdz()) {
                    continue;
                }
                let slot = match b.location {
                    BindingLocation::Context { scope, slot } if !hole_check => {
                        Some((ScopeId(scope.0), slot))
                    }
                    // An import that has a check, as most have, needs no note.
                    BindingLocation::Module if b.kind != BindingKind::Import || !hole_check => None,
                    _ => continue,
                };
                // Every function from the one of the reference out to the one of the binding, but for
                // those that have the note: a text can have many references below many functions.
                let owner = sa.scope(b.scope).function;
                if noted.is_empty() {
                    noted.resize(2 * sa.bindings().len(), 0);
                }
                let noted = &mut noted[2 * binding.index() + usize::from(hole_check)];
                let last = std::mem::replace(noted, r.function.0 + 1);
                if last > r.function.0 && is_around(sa, r.function, last - 1) {
                    continue;
                }
                let last = if last > r.function.0 { 0 } else { last };
                let mut f = r.function;
                // The ids are in preorder: a function around this one that comes before the last one,
                // which comes before this one, is around the last one too.
                while f != owner && f.0 >= last {
                    if let Some((scope, slot)) = slot {
                        no_check.push((f.0, scope, slot));
                    } else {
                        let cell = cx.cells[binding.index()];
                        let mut note = u64::from(cell.unsigned_abs());
                        if b.kind == BindingKind::Const {
                            note |= u64::from(NOTE_CONSTANT);
                        }
                        if cell < 0 {
                            note |= u64::from(NOTE_IMPORT);
                        }
                        note |= u64::from(NOTE_CELLS) << 32;
                        if !hole_check {
                            note |= NOTE_NO_CHECK;
                        }
                        cells.push((f.0, note));
                    }
                    let Some(parent) = sa.function(f).parent else {
                        break;
                    };
                    f = parent;
                }
            }
            no_check.sort_unstable();
            no_check.dedup();
            cells.sort_unstable();
            cells.dedup();
        }
        Self {
            cx,
            tdz,
            no_check,
            cells,
        }
    }

    fn for_function(
        &self,
        sa: &ScopeAnalysis,
        id: crate::scope::FunctionId,
        out: &mut AVec<'s, f64>,
    ) {
        let info = sa.function(id);
        let mut flags = 0;
        if info.name_scope.is_some() {
            flags |= NOTE_NAMED;
        }
        if info.kind == FunctionKind::Arrow && !self.arrow_alone(sa, info) {
            flags |= NOTE_NOT_ALONE;
        }
        let of_function = |f: u32| self.no_check.partition_point(|n| n.0 < f);
        let no_check = &self.no_check[of_function(id.0)..of_function(id.0 + 1)];
        let most = match self.cx.code {
            CodeKind::Eval => NOTE_COUNT,
            CodeKind::Script | CodeKind::Module => NOTE_COUNT_FILE,
        };
        let any = !(self.tdz.is_empty() && no_check.is_empty());
        let mut at = info.outer_scope.filter(|_| any);
        let mut steps = 0;
        while let Some(s) = at {
            let of = |s: u32| self.tdz.partition_point(|&(t, _)| t.0 < s);
            let slots = &self.tdz[of(s.0)..of(s.0 + 1)];
            steps += 1;
            let of = |s: u32| no_check.partition_point(|&(_, t, _)| t.0 < s);
            let unchecked = &no_check[of(s.0)..of(s.0 + 1)];
            let count = slots.len() + unchecked.len();
            if steps > NOTE_WALK || out.len() + count > most || s.0 >= NOTE_CELLS - 1 {
                flags |= NOTE_NOT_ALONE;
                out.clear();
                break;
            }
            // The id in the unit.
            let id = f64::from(self.cx.context_scope(s).0) * NOTE_SLOTS;
            let checked = |slot: &u32| unchecked.binary_search_by_key(slot, |n| n.2).is_err();
            let slots = slots.iter().map(|&(_, slot)| slot).filter(checked);
            out.extend(slots.map(|slot| id + f64::from(slot)));
            let bindings = &sa.scope(s).context_slots;
            let shows = |&&(_, _, slot): &&(u32, ScopeId, u32)| {
                let b = bindings.get(slot as usize);
                b.is_none_or(|&b| super::variable_mode(sa.binding(b).kind) != VariableMode::Var)
            };
            let unchecked = unchecked.iter().filter(shows);
            let no_check = NOTE_NO_CHECK as f64;
            out.extend(unchecked.map(|&(_, _, slot)| no_check + id + f64::from(slot)));
            at = sa.scope(s).parent;
        }
        let of_function = |f: u32| self.cells.partition_point(|n| n.0 < f);
        let cells = &self.cells[of_function(id.0)..of_function(id.0 + 1)];
        if flags & NOTE_NOT_ALONE == 0 {
            out.extend(cells.iter().map(|&(_, note)| note as f64));
        }
        if flags != 0 {
            out.push(-f64::from(flags));
        }
    }

    /// The arrow function does not stand in the constructor of a class with an instance
    /// initializer: a `super()` in it calls that.
    fn arrow_alone(&self, sa: &ScopeAnalysis, arrow: &FunctionInfo) -> bool {
        let mut f = arrow;
        for _ in 0..NOTE_WALK {
            if f.kind != FunctionKind::Arrow {
                return !f.kind.is_derived_constructor() || !has_initializer(sa, f);
            }
            let Some(parent) = f.parent else { return false };
            f = sa.function(parent);
        }
        false
    }
}

/// The function that [`generate_one`] compiles.
pub(crate) struct OneJob<'u, 'a> {
    /// Of the unit with the stub ([`UnitBuilder::fragment_of`]). It has the scopes around the
    /// function.
    pub(crate) unit: UnitBuilder,
    /// How many scopes those are: the first ones of the analysis.
    pub(crate) around: usize,
    /// The metadata of the stub, but for the ids.
    pub(crate) stub: FunctionMeta,
    /// The kind of the unit with the stub.
    pub(crate) code: CodeKind,
    /// The code of the unit is strict.
    pub(crate) strict: bool,
    /// The function in the AST of its text.
    pub(crate) job: Job<'a>,
    /// Where the text of the AST starts in the source of the unit (wrapping).
    pub(crate) base: u32,
    /// As [`Lazy::eager`].
    pub(crate) eager: &'u [u32],
    /// In a module: the cell of each binding that lives in one, in the order of the bindings.
    pub(crate) cells: &'u [i32],
    /// New buffers, or those that an earlier [`generate_one`] gave back.
    pub(crate) scratch: Box<Scratch>,
}

/// The fragment unit (`ep9_bytecode::FragmentUnit`) of one function from the analysis of its text
/// (`scope::outer::analyze_one`), and the buffers. `None`: the function is not the one of the
/// stub.
pub(crate) fn generate_one(
    parsed: Parsed<'_>,
    sa: &ScopeAnalysis,
    mut one: OneJob<'_, '_>,
) -> Result<Option<(VerifiedUnit, Box<Scratch>)>, CodegenError> {
    with_compile_arena(|arena| {
        let code = one.code;
        let mut tables = std::mem::take(&mut one.scratch.tables);
        tables.fill(sa);
        let cx = UnitCtx {
            arena,
            source: parsed.source,
            sa,
            module: code == CodeKind::Module,
            code,
            depth: sa.depths(),
            needs_hole: tables.needs_hole,
            needs_entry_ctx: tables.needs_entry_ctx,
            cells: cells_of(sa, one.cells),
            script_ctx_scope: None,
            lines: std::cell::OnceCell::new(),
            source_texts: super::SourceTexts::of(parsed, sa),
            regopt: super::regopt::DEFAULT,
            scratch: std::cell::Cell::new(None),
            base: one.base,
        };
        let found = nameless_meta(&cx, &one.job);
        let meta = FunctionMeta {
            parent: found.parent,
            outer_scope: found.outer_scope,
            name: None,
            ..one.stub
        };
        if meta != found {
            return Ok(None);
        }
        let meta = FunctionMeta {
            name: one.stub.name,
            ..meta
        };

        let mut unit = one.unit;
        super::add_scopes(&mut unit, sa, code, one.around);
        cx.scratch.set(Some(one.scratch.for_unit(&mut unit)));
        let entry = FunctionMeta::entry(code, one.strict, unit.source_len());
        unit.set_function(FunctionId(0), FunctionCode::stub(entry, &[]));
        let mut done = tables.done;
        done[0] = true;
        let (id, code, jobs) = gen_with_meta(&cx, parsed, one.job, meta).map_err(|e| *e)?;
        if id.0 != 1 {
            return Err(CodegenError::Internal(format!(
                "one function: its id is {}",
                id.0
            )));
        }
        unit.set_function(FunctionId(1), code);
        done[1] = true;
        then_stubs(&cx, parsed, &mut unit, jobs, &mut done, one.eager)?;
        let mut scratch = cx.scratch.take().unwrap_or_default();
        scratch.give_back(&mut unit);
        scratch.tables = super::UnitTables {
            needs_hole: cx.needs_hole,
            needs_entry_ctx: cx.needs_entry_ctx,
            done,
        };
        let (unit, builder) = unit.finish_scratch();
        scratch.keep_builder(builder);
        Ok(Some((unit.map_err(build_error)?, scratch)))
    })
}

/// [`UnitCtx::cells`]: the cell of each binding, with 0 for one that has none.
fn cells_of(sa: &ScopeAnalysis, cells: &[i32]) -> Vec<i32> {
    if cells.is_empty() {
        return Vec::new();
    }
    let mut cells = cells.iter().copied();
    let cell = |b: &crate::scope::Binding| match b.location {
        BindingLocation::Module => cells.next().expect("a cell for each such binding"),
        _ => 0,
    };
    sa.bindings().iter().map(cell).collect()
}

/// H-CALL (L4): whether `code` holds an op that runs JS of the unit. A decode error counts as a
/// call (the eager unit).
pub(crate) fn runs_calls(code: &FunctionCode) -> bool {
    for insn in Instructions::new(code.bytecode()) {
        let Ok(insn) = insn else {
            return true;
        };
        if !insn.opcode.info().flags.contains(OpcodeFlags::CALL) {
            continue;
        }
        match insn.opcode {
            Opcode::CallRuntime | Opcode::CallRuntimeForPair => {
                let id = u16::try_from(insn.operand(0))
                    .ok()
                    .and_then(RuntimeId::from_u16);
                if matches!(
                    id,
                    Some(
                        RuntimeId::ResolvePossiblyDirectEval | RuntimeId::RunClassFieldsInitializer
                    )
                ) {
                    return true;
                }
            }
            _ => return true,
        }
    }
    false
}

/// The U-against-E check (the tests, and the fuzz host `ep9 --reprl`; the VM checks the scopes
/// and the meta again at a resolve):
/// `lazy` is the lazy unit of the text and `eager` its eager unit. The header, the source, the
/// scope table and function 0 are equal (with the same strings at the ids they use, L1); each
/// direct child of function 0 (a `Function` constant of it) has the same meta, with the same
/// name text; the function counts are equal; every other function of `lazy` is a stub. A unit
/// with other tables is a skeleton unit (L6, `skeleton_matches`).
///
/// # Errors
///
/// The first difference, as text.
pub fn lazy_unit_matches(lazy: &CompiledUnit, eager: &CompiledUnit) -> Result<(), String> {
    let stubs = lazy.functions.iter().skip(1).all(is_stub);
    if stubs && lazy.functions.len() == eager.functions.len() && lazy.scopes == eager.scopes {
        whole_unit_matches(lazy, eager)
    } else {
        skeleton_matches(lazy, eager)
    }
}

/// The header and the source of a lazy unit of either form.
fn same_frame(lazy: &CompiledUnit, eager: &CompiledUnit) -> Result<(), String> {
    if lazy.header != eager.header {
        return Err("headers differ".into());
    }
    if lazy.source != eager.source {
        return Err("sources differ".into());
    }
    Ok(())
}

/// Two units of one source. An id of each one is read in its own unit: a string by its text, a
/// scope with all scopes around it.
#[derive(Clone, Copy)]
struct Pair<'u> {
    u: &'u CompiledUnit,
    e: &'u CompiledUnit,
}

impl Pair<'_> {
    fn same_text(self, a: StringId, b: StringId) -> bool {
        let a = self.u.strings.get(a.index());
        a.is_some() && a == self.e.strings.get(b.index())
    }

    fn same_name(self, a: Option<StringId>, b: Option<StringId>) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => self.same_text(a, b),
            (a, b) => a.is_none() && b.is_none(),
        }
    }

    fn same_scopes(self, mut a: Option<ScopeId>, mut b: Option<ScopeId>) -> bool {
        while let (Some(x), Some(y)) = (a, b) {
            // Q8 of `function_request.rs`: a fragment of a file has only the slots that it can use.
            let places = self.u.places_of(x);
            let (x, y) = (&self.u.scopes[x.index()], &self.e.scopes[y.index()]);
            let whole = places.is_some() || x.slots.len() == y.slots.len();
            if (x.kind, x.flags) != (y.kind, y.flags) || !whole {
                return false;
            }
            // Q6: a fragment of eval code has no name for a slot that it cannot use.
            let blank = |a: StringId| {
                let name = self.u.strings.get(a.index());
                name.is_some_and(|n| *n == UnitString::from(BLANK_NAME))
            };
            let mut slots = x.slots.iter().enumerate();
            if !slots.all(|(i, a)| {
                let b = y.slots.get(places.map_or(i, |places| places[i] as usize));
                let name = |b| blank(a.name) || self.same_text(a.name, b);
                b.is_some_and(|b| a.mode == b.mode && name(b.name))
            }) {
                return false;
            }
            (a, b) = (x.outer, y.outer);
        }
        a.is_none() && b.is_none()
    }

    /// The metadata but for the parent.
    fn same_meta(self, a: &ep9_bytecode::Function, b: &ep9_bytecode::Function) -> bool {
        (a.kind, a.flags, a.source_start, a.source_end)
            == (b.kind, b.flags, b.source_start, b.source_end)
            && (a.parameter_count, a.length) == (b.parameter_count, b.length)
            && self.same_name(a.name, b.name)
            && self.same_scopes(a.outer_scope, b.outer_scope)
    }

    /// The code (Q2 of `function_request.rs`). `child`: whether two functions that they make are
    /// the same one.
    fn same_code(
        self,
        a: &ep9_bytecode::Function,
        b: &ep9_bytecode::Function,
        mut child: impl FnMut(FunctionId, FunctionId) -> bool,
    ) -> Result<(), String> {
        for (same, what) in [
            (a.bytecode == b.bytecode, "bytecode"),
            (a.register_count == b.register_count, "register count"),
            (a.feedback_slots == b.feedback_slots, "feedback slots"),
            (a.handlers == b.handlers, "handlers"),
            (a.positions == b.positions, "positions"),
            (a.constants.len() == b.constants.len(), "constant pool"),
        ] {
            if !same {
                return Err(format!("another {what}"));
            }
        }
        let same = match (&a.mapped_parameters, &b.mapped_parameters) {
            (Some(a), Some(b)) => {
                a.slots == b.slots && self.same_scopes(Some(a.scope), Some(b.scope))
            }
            (a, b) => a.is_none() && b.is_none(),
        };
        if !same {
            return Err("another list of mapped parameters".into());
        }
        for (i, (a, b)) in a.constants.iter().zip(&b.constants).enumerate() {
            let same = match (a, b) {
                (Constant::Function(a), Constant::Function(b)) => child(*a, *b),
                (Constant::Scope(a), Constant::Scope(b)) => self.same_scopes(Some(*a), Some(*b)),
                (Constant::String(a), Constant::String(b)) => self.same_text(*a, *b),
                (Constant::TemplateObject(a), Constant::TemplateObject(b)) => {
                    a.len() == b.len()
                        && a.iter()
                            .zip(b.iter())
                            .all(|(a, b)| self.same_text(a.0, b.0) && self.same_name(a.1, b.1))
                }
                (a, b) => a == b,
            };
            if !same {
                return Err(format!("another constant {i}"));
            }
        }
        Ok(())
    }
}

/// L6: `u` lacks the functions and the scopes of skipped bodies.
///
/// # Errors
///
/// The first difference, as text.
fn skeleton_matches(u: &CompiledUnit, e: &CompiledUnit) -> Result<(), String> {
    let map = part_map(u, e, 0, 0)?;
    if map.first() != Some(&0) {
        return Err("function 0 is not function 0 of the eager unit".into());
    }
    let records = |u: &CompiledUnit| {
        let records = u.module_records.clone();
        records.map(|m| m.map_strings(|s| u.string(s).clone()))
    };
    if records(u) != records(e) {
        return Err("the module records differ".into());
    }
    part_matches(u, e, &map)
}

/// The check of a fragment unit (`one.rs`): function 1 of `one` is function `function` of the
/// eager unit `eager` of the whole text, as [`skeleton_matches`] says it of function 0. Gives the
/// functions of `eager` that the functions of `one` are.
///
/// # Errors
///
/// The first difference, as text.
#[cfg(test)]
pub(crate) fn fragment_matches(
    one: &CompiledUnit,
    eager: &CompiledUnit,
    function: usize,
) -> Result<Vec<usize>, String> {
    let map = part_map(one, eager, 1, function)?;
    if map.get(1) != Some(&function) || is_stub(&one.functions[1]) || !is_stub(&one.functions[0]) {
        return Err("function 1 is not the function".into());
    }
    let (a, b) = (&one.functions[1], &eager.functions[function]);
    if !(Pair { u: one, e: eager }).same_meta(a, b) {
        return Err("the meta of function 1 differs".into());
    }
    part_matches(one, eager, &map)?;
    Ok(map)
}

/// The functions of `e` that the functions of `u` are, from function `first` of `u` and `from`
/// of `e` on: some of them, in the same order, by the source range and the kind.
fn part_map(
    u: &CompiledUnit,
    e: &CompiledUnit,
    first: usize,
    from: usize,
) -> Result<Vec<usize>, String> {
    same_frame(u, e)?;
    let place = |f: &ep9_bytecode::Function| (f.source_start, f.source_end, f.kind);
    let mut map = vec![0; first];
    let mut rest = e.functions.iter().enumerate().skip(from);
    for (i, f) in u.functions.iter().enumerate().skip(first) {
        match rest.find(|(_, g)| place(g) == place(f)) {
            Some((j, _)) => map.push(j),
            None => return Err(format!("function {i} is not in the eager unit")),
        }
    }
    Ok(map)
}

/// Each function of `u` that is no stub is equal to its function of `e`, with each id read in its
/// own unit ([`Pair`]). Each function that they make has the same meta and the same outer scopes.
/// Every other function of `e` stands in a function that is a stub.
fn part_matches(u: &CompiledUnit, e: &CompiledUnit, map: &[usize]) -> Result<(), String> {
    let pair = Pair { u, e };
    let mut children = Vec::new();
    for (i, f) in u.functions.iter().enumerate() {
        if is_stub(f) {
            continue;
        }
        let g = &e.functions[map[i]];
        let child = |a: FunctionId, b: FunctionId| {
            children.push(a.index());
            map.get(a.index()) == Some(&b.index())
        };
        pair.same_code(f, g, child)
            .map_err(|what| format!("function {i} differs: {what}"))?;
        if !pair.same_name(f.name, g.name) {
            return Err(format!("function {i} differs: another name"));
        }
    }
    for i in children {
        let (a, b) = (&u.functions[i], &e.functions[map[i]]);
        let parent = a.parent.map(|p| map[p.index()]) == b.parent.map(FunctionId::index);
        if !parent || !pair.same_meta(a, b) {
            return Err(format!("the meta of function {i} differs"));
        }
    }
    // What U lacks is no child of a function that runs in it.
    let mut runs = vec![false; e.functions.len()];
    for (i, f) in u.functions.iter().enumerate() {
        runs[map[i]] |= !is_stub(f);
    }
    let lacks = |j: &usize| map.binary_search(j).is_err();
    let runs = |j: &usize| e.functions[*j].parent.is_some_and(|p| runs[p.index()]);
    match (1..e.functions.len()).filter(lacks).find(runs) {
        Some(j) => Err(format!(
            "the lazy unit lacks function {j} of the eager unit"
        )),
        None => Ok(()),
    }
}

/// [`lazy_unit_matches`] for a unit of the whole text (L1 to L3).
fn whole_unit_matches(lazy: &CompiledUnit, eager: &CompiledUnit) -> Result<(), String> {
    same_frame(lazy, eager)?;
    if lazy.scopes != eager.scopes {
        return Err("scope tables differ".into());
    }
    if lazy.functions.len() != eager.functions.len() {
        return Err(format!(
            "function counts differ: {} and {}",
            lazy.functions.len(),
            eager.functions.len()
        ));
    }
    let (Some(u0), Some(e0)) = (lazy.functions.first(), eager.functions.first()) else {
        return Err("no function 0".into());
    };
    if u0 != e0 {
        return Err("function 0 differs".into());
    }
    let text = |u: &CompiledUnit, id: StringId| u.strings.get(id.index()).cloned();
    let mut ids: Vec<StringId> = lazy
        .scopes
        .iter()
        .flat_map(|s| s.slots.iter().map(|slot| slot.name))
        .collect();
    ids.extend(u0.name);
    for c in &u0.constants {
        match c {
            Constant::String(id) => ids.push(*id),
            Constant::TemplateObject(t) => {
                for (raw, cooked) in t.iter() {
                    ids.push(*raw);
                    ids.extend(*cooked);
                }
            }
            _ => {}
        }
    }
    for id in ids {
        if text(lazy, id).is_none() || text(lazy, id) != text(eager, id) {
            return Err(format!("string {} differs", id.index()));
        }
    }
    let children: Vec<usize> = u0
        .constants
        .iter()
        .filter_map(|c| match c {
            Constant::Function(id) => Some(id.index()),
            _ => None,
        })
        .collect();
    for (i, (u, e)) in lazy
        .functions
        .iter()
        .zip(&eager.functions)
        .enumerate()
        .skip(1)
    {
        let meta = |f: &ep9_bytecode::Function, unit: &CompiledUnit| {
            (
                f.kind,
                f.flags,
                f.parent,
                f.outer_scope,
                f.source_start,
                f.source_end,
                f.parameter_count,
                f.length,
                f.name.and_then(|n| text(unit, n)),
            )
        };
        if children.contains(&i) && meta(u, lazy) != meta(e, eager) {
            return Err(format!("the meta of function {i} differs"));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use ep9_bytecode::EvalContext;

    use super::*;

    fn eager(src: &str) -> Result<VerifiedUnit, CodegenError> {
        crate::compile_eval(src, &EvalContext::default(), CompileOptions::default())
    }

    /// The lazy entry as the hosts call it: a skeleton unit when the recognizer accepts `src`.
    fn lazy(src: &str, mode: LazyMode) -> Result<(VerifiedUnit, bool), CodegenError> {
        crate::eval::compile_lazy_at(
            src,
            &EvalContext::default(),
            CompileOptions::default(),
            crate::l1::WORKER,
            Some(mode),
        )
    }

    /// The same without the recognizer: a unit of the whole text.
    fn lazy_whole(src: &str, mode: LazyMode) -> Result<(VerifiedUnit, bool), CodegenError> {
        crate::recognize::OFF_HERE.set(true);
        let unit = lazy(src, mode);
        crate::recognize::OFF_HERE.set(false);
        unit
    }

    /// The names go round, and each value has its 2 modes. The default is one of the values;
    /// no test names which (a revert of the default must not need a test change).
    #[test]
    fn lazy_eval_names_and_modes() {
        for l in LazyEval::ALL {
            assert_eq!(LazyEval::from_name(l.name()), Some(l));
        }
        for bad in ["", "On", "yes", "off "] {
            assert_eq!(LazyEval::from_name(bad), None, "{bad:?}");
        }
        assert_eq!(
            LazyEval::ALL.map(|l| (l.name(), l.eval_mode(), l.function_mode())),
            [
                ("off", None, None),
                ("on", Some(LazyMode::Auto), None),
                ("force", Some(LazyMode::Force), Some(LazyMode::Force)),
            ]
        );
        assert!(LazyEval::ALL.contains(&LazyEval::DEFAULT));
    }

    /// A stub verifies and has the meta it was given.
    #[test]
    fn a_stub_verifies_with_its_meta() {
        let src = "function f(a, b = 1) { return a; } var g = (x) => x; class C { m() {} }";
        let e = eager(src).expect("compiles");
        let (u, stubs) = lazy(src, LazyMode::Force).expect("compiles");
        assert!(stubs);
        lazy_unit_matches(&u, &e).expect("U matches E");
        // f: length 1 (the default stops the count), 2 parameters.
        let named = |name: &str| {
            u.functions
                .iter()
                .find(|f| f.name.map(|n| u.string(n)) == Some(&ep9_bytecode::UnitString::new(name)))
                .expect("a function of that name")
        };
        let f = named("f");
        assert_eq!((f.parameter_count, f.length), (2, 1));
        assert!(is_stub(f));
    }

    /// H-CALL: a call at the top level of a text that the recognizer does not take keeps the unit
    /// eager in Auto, not in Force; a text without one is lazy in both. A text that the
    /// recognizer takes is lazy in both.
    #[test]
    fn h_call_keeps_a_calling_top_level_eager() {
        for (src, auto) in [
            ("(function () { return 1; })()", false),
            ("function t() { return 1; }", true),
            ("function t() {} t();", false),
            ("function t() {} new t();", false),
            ("function t() {} for (var x of [1]) {}", false),
            ("function t() {} eval('1');", false),
            ("class C { static x = 1; }", false),
            ("var o = { m() { return 2; } };", true),
        ] {
            let long = padded(src, LazyEval::MIN_TEXT);
            let (_, a) = lazy_whole(&long, LazyMode::Auto).expect(src);
            assert_eq!(a, auto, "{src}");
            // The recognizer refuses a direct eval and a static field.
            let taken = !src.contains("eval") && !src.contains("static");
            let (_, a) = lazy(&long, LazyMode::Auto).expect(src);
            // One function that is compiled at once: the eager unit.
            assert_eq!(a, auto || (taken && !src.starts_with("(function")), "{src}");
            for lazy in [lazy, lazy_whole] {
                let (u, f) = lazy(src, LazyMode::Force).expect(src);
                assert!(f, "{src}");
                lazy_unit_matches(&u, &eager(src).expect(src)).expect(src);
            }
        }
    }

    /// L6: what the skipped bodies use decides function 0's code (registers or context slots,
    /// hole checks, home objects), and the unit lacks only what stands inside them.
    #[test]
    fn a_skeleton_unit_has_the_function_0_of_the_eager_unit() {
        for (src, functions) in [
            ("let a = 1, b = 2; function f() { return a; } b", 2),
            ("let a = 1; { let a = 2; o = { f() { a++ } } } a", 2),
            ("{ x = function () { return y; }; let y; }", 2),
            ("const a = 1; class C { m() { return () => a + C; } }", 3),
            (
                "for (let i = 0; i < 3; i++) o[i] = function () { return i; };",
                2,
            ),
            ("o = { m() { return super.x; }, n() { return 1; } };", 3),
            (
                "class A { m() { () => super.x; } static n() {} get g() { return 1; } }",
                5,
            ),
            ("o = () => { let a; return function () { a; b; }; };", 3),
            (
                "o = function (a = () => b, c) { var b; return () => a + c; };",
                3,
            ),
            (
                "function f() { function g() {} { class X { y() {} } } } function h() {}",
                3,
            ),
            (
                "var a = 'x', b = `y`; function f() { 'only here'; } a = 'z';",
                2,
            ),
            ("'use strict'; { function f() { return f; } o = f; }", 2),
            (
                "function f() { 'use strict'; return this; } var g = (a) => { let x = a; };",
                3,
            ),
            ("try { a } catch (e) { o = function () { return e; }; }", 2),
            // Classes with no constructor that function 0 does not make itself: the source range
            // of their constructor is the class.
            ("o = () => { class A { m() { return () => 1; } } };", 4),
            (
                "o = () => { class A {} }; function g() { return () => 2; }",
                4,
            ),
            (
                "o = { 1: (e, t) => { t.x = class { m() { () => t; } }; } };",
                4,
            ),
            (
                "o = function (C = class { m() { return () => 5; } }) {};",
                4,
            ),
            ("o = B => class extends B { m() { return () => B; } };", 4),
            ("class A extends (class { m() { return () => 1; } }) {}", 4),
        ] {
            let (u, stubs) = lazy(src, LazyMode::Force).expect(src);
            assert!(stubs, "{src}");
            let e = eager(src).expect(src);
            lazy_unit_matches(&u, &e).expect(src);
            assert_eq!(u.functions.len(), functions, "{src}");
            let (whole, _) = lazy_whole(src, LazyMode::Force).expect(src);
            assert_eq!(whole.functions.len(), e.functions.len(), "{src}");
            whole_unit_matches(&whole, &e).expect(src);
        }
    }

    /// [`skeleton_matches`] sees a wrong unit: the unit of a text whose functions use another
    /// name, or that has one function more or less at the top.
    #[test]
    fn the_skeleton_check_sees_a_wrong_unit() {
        let unit = |src: &str| lazy(src, LazyMode::Force).expect(src).0;
        let good = "let a; let b; function f() { return function () { return a; }; } a = b;";
        let e = eager(good).expect(good);
        lazy_unit_matches(&unit(good), &e).expect("fits");
        for (bad, difference) in [
            // `b` in the context slot, not `a`.
            (good.replace("return a;", "return b;"), "function 0 differs"),
            (good.replace("return a;", "return 1;"), "function 0 differs"),
        ] {
            let mut u = unit(&bad).into_inner();
            u.source.clone_from(&e.source);
            u.header = e.header.clone();
            let found = lazy_unit_matches(&u, &e).expect_err(&bad);
            assert!(found.starts_with(difference), "{found}: {bad}");
        }
        let mut u = unit(good).into_inner();
        u.functions[1].length = 3;
        let meta = "the meta of function 1 differs";
        assert_eq!(lazy_unit_matches(&u, &e), Err(meta.into()));
        u.functions[1].source_end -= 1;
        let gone = "function 1 is not in the eager unit";
        assert_eq!(lazy_unit_matches(&u, &e), Err(gone.into()));
        // The scope table and the constants of function 0.
        let tamper = |change: &dyn Fn(&mut CompiledUnit)| {
            let mut u = unit(good).into_inner();
            change(&mut u);
            lazy_unit_matches(&u, &e)
        };
        let scope = |u: &CompiledUnit| {
            let outer = u.functions[1].outer_scope.expect("f stands in a scope");
            assert!(!u.scopes[outer.index()].slots.is_empty(), "with a slot");
            outer.index()
        };
        let other_name = |u: &mut CompiledUnit| {
            u.strings.push(ep9_bytecode::UnitString::new("other"));
            StringId(u.strings.len() as u32 - 1)
        };
        assert_eq!(tamper(&|_| ()), Ok(()));
        for wrong in [
            tamper(&|u| {
                let s = scope(u);
                u.scopes[s].slots.pop();
            }),
            tamper(&|u| {
                let (s, name) = (scope(u), other_name(u));
                u.scopes[s].slots[0].name = name;
            }),
            tamper(&|u| {
                let name = other_name(u);
                let mut pool = u.functions[0].constants.clone();
                let i = pool.iter().position(|c| matches!(c, Constant::String(_)));
                pool[i.expect("a string")] = Constant::String(name);
                u.functions[0].constants = pool;
            }),
            tamper(&|u| {
                let mut pool = u.functions[0].constants.clone();
                pool.push(Constant::Function(FunctionId(1)));
                u.functions[0].constants = pool;
            }),
        ] {
            assert!(wrong.is_err());
        }
    }

    /// MIN_TEXT (L5): in Auto a text of one byte less is the eager unit and a text of that length
    /// is lazy; Force has no limit. The limit counts bytes, not characters.
    #[test]
    fn auto_takes_texts_from_the_size_limit_on() {
        let src = "function t() { return 1; }";
        for (bytes, auto) in [
            (src.len(), false),
            (LazyEval::MIN_TEXT - 1, false),
            (LazyEval::MIN_TEXT, true),
            (LazyEval::MIN_TEXT + 1, true),
        ] {
            let text = padded(src, bytes);
            let (u, a) = lazy(&text, LazyMode::Auto).expect(src);
            assert_eq!(a, auto, "{bytes} bytes");
            let e = eager(&text).expect(src);
            if a {
                lazy_unit_matches(&u, &e).expect("U matches E");
            } else {
                assert_eq!(u, e, "{bytes} bytes");
            }
            assert!(lazy(&text, LazyMode::Force).expect(src).1, "{bytes} bytes");
        }
        let wide = format!("{src} /*{}*/", "\u{e9}".repeat(LazyEval::MIN_TEXT / 2));
        assert!(wide.chars().count() < LazyEval::MIN_TEXT);
        assert!(lazy(&wide, LazyMode::Auto).expect(src).1);
    }

    /// `src` with spaces at the end, `bytes` long.
    fn padded(src: &str, bytes: usize) -> String {
        format!("{src}{}", " ".repeat(bytes - src.len()))
    }

    /// One function: never lazy; the unit is the eager one.
    #[test]
    fn one_function_is_the_eager_unit() {
        let (u, lazy_now) = lazy("1 + 2", LazyMode::Force).expect("compiles");
        assert!(!lazy_now);
        assert_eq!(u, eager("1 + 2").expect("compiles"));
    }

    /// The corpus lazy check alone (26 s in release, against 3 min for the whole corpus run).
    #[test]
    #[ignore = "corpus lazy check; needs third_party checkouts; run on demand"]
    fn corpus_lazy_units_match_the_eager_units() {
        let files = super::super::corpus::corpus_files();
        check_corpus(files.iter().map(|(p, _, _)| p.as_path()).collect());
    }

    /// The corpus lazy check (H04-Q2; the release run of `bytecodegen::corpus` calls it, so CI
    /// runs it): every corpus file as an indirect eval text, eager against Force. (a) both Err:
    /// the same error; (b) eager Unsupported, Limit or Internal and lazy Ok: counted (R2,
    /// allowed); (c) eager Ok and lazy Err: a failure; (d) both Ok: `lazy_unit_matches`, and
    /// lazy exactly when E has more than one function. Then the eager entry once more, after the
    /// lazy one: its unit (from the kept parse state, keep.rs) has the bytes of the first eager
    /// unit, or the same error. `kept` counts these units; `over-cap` the lazy texts with no state
    /// (a large arena), at most 1 in 100. A test build also runs each walk that eval code skips
    /// and compares (`check_skip` in eval.rs): another result is a panic, so a failure. Last, the
    /// lazy entry with the recognizer: the same result, and a skeleton unit (`skeleton` counts
    /// them) fits E (L6). The same for the text inside an arrow function of the top level
    /// (`in-arrow` counts these skeleton units): there function 0 makes none of its functions.
    pub(in super::super) fn check_corpus(files: Vec<&Path>) {
        let next = AtomicUsize::new(0);
        let bad = Mutex::new(Vec::<String>::new());
        let counts = Mutex::new([0usize; 4]);
        let (kept, over_cap) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let (skeleton, in_arrow) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let threads = std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .min(12);
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(path) = files.get(i) else {
                            break;
                        };
                        let Ok(src) = std::fs::read_to_string(path) else {
                            continue;
                        };
                        let e = std::panic::catch_unwind(|| eager(&src));
                        let u = std::panic::catch_unwind(|| lazy_whole(&src, LazyMode::Force));
                        let resumed = crate::keep_counts().resumed;
                        let again = std::panic::catch_unwind(|| eager(&src));
                        let resumed = crate::keep_counts().resumed - resumed;
                        let k = std::panic::catch_unwind(|| lazy(&src, LazyMode::Force));
                        kept.fetch_add(resumed as usize, Ordering::Relaxed);
                        if resumed == 0 && matches!(&u, Ok(Ok((_, true)))) {
                            over_cap.fetch_add(1, Ordering::Relaxed);
                        }
                        let again = match (&e, &again) {
                            (Ok(Ok(a)), Ok(Ok(b))) => a.to_bytes() == b.to_bytes(),
                            (Ok(Err(a)), Ok(Err(b))) => a == b,
                            _ => false,
                        };
                        let name = path.display().to_string();
                        let first = match &e {
                            Ok(e) => e.clone(),
                            Err(_) => Err(CodegenError::Internal("panic".into())),
                        };
                        let (class, problem) = match (e, u) {
                            (Err(_), _) | (_, Err(_)) => (3, Some("panic".to_string())),
                            (Ok(Err(a)), Ok(Err(b))) => {
                                (0, (a != b).then(|| format!("errors differ: {a:?} / {b:?}")))
                            }
                            (Ok(Err(a)), Ok(Ok(_))) => match a {
                                CodegenError::Unsupported(_)
                                | CodegenError::Limit(_)
                                | CodegenError::Internal(_) => (1, None),
                                CodegenError::Compile(_) => {
                                    (3, Some(format!("eager early error, lazy Ok: {a:?}")))
                                }
                            },
                            (Ok(Ok(_)), Ok(Err(b))) => (3, Some(format!("lazy Err: {b:?}"))),
                            (Ok(Ok(e)), Ok(Ok((u, l)))) => {
                                let mut p = if l {
                                    lazy_unit_matches(&u, &e).err()
                                } else {
                                    (u != e).then(|| "an eager lazy unit differs".to_string())
                                };
                                let want = e.functions.len() > 1 && !src.contains('\u{FDD0}');
                                if p.is_none() && l != want {
                                    p = Some(format!(
                                        "lazy {l} with {} functions",
                                        e.functions.len()
                                    ));
                                }
                                (2, p)
                            }
                        };
                        let problem = problem.or_else(|| {
                            (!again)
                                .then(|| format!("eager after lazy differs (resumed {resumed})"))
                        });
                        let problem = problem.or_else(|| match (&first, k) {
                            (Ok(a), Ok(Ok((u, true)))) => {
                                let lacks = u.functions.len() < a.functions.len();
                                skeleton.fetch_add(usize::from(lacks), Ordering::Relaxed);
                                lazy_unit_matches(&u, a).err()
                            }
                            (Ok(a), Ok(Ok((u, false)))) if u == *a => None,
                            (Err(a), Ok(Err(b))) if *a == b => None,
                            // R2, as above.
                            (Err(CodegenError::Compile(_)), _) => Some("lazy Ok".into()),
                            (Err(_), Ok(Ok(_))) => None,
                            _ => Some("another result with the recognizer".to_string()),
                        });
                        let problem = problem.or_else(|| {
                            let text = format!("var f = () => {{ {src}\n}};");
                            let parked = crate::keep_counts().parked;
                            // A test build compares the units itself (`check_skeleton_unit`).
                            let u = std::panic::catch_unwind(|| lazy(&text, LazyMode::Force));
                            let whole = crate::keep_counts().parked > parked;
                            let made = matches!(u, Ok(Ok((_, true)))) && !whole;
                            in_arrow.fetch_add(usize::from(made), Ordering::Relaxed);
                            u.is_err().then(|| "panic in an arrow function".to_string())
                        });
                        counts.lock().unwrap()[class] += 1;
                        if let Some(p) = problem {
                            bad.lock().unwrap().push(format!("{name}: {p}"));
                        }
                    }
                });
            }
        });
        let counts = counts.into_inner().unwrap();
        let bad = bad.into_inner().unwrap();
        println!(
            "EVAL-LAZY-CORPUS files {} both-err {} r2-eager-err-lazy-ok {} both-ok {} kept {} \
             over-cap {} skeleton {} in-arrow {} bad {}",
            files.len(),
            counts[0],
            counts[1],
            counts[2],
            kept.load(Ordering::Relaxed),
            over_cap.load(Ordering::Relaxed),
            skeleton.load(Ordering::Relaxed),
            in_arrow.load(Ordering::Relaxed),
            bad.len()
        );
        for b in bad.iter().take(40) {
            println!("EVAL-LAZY-CORPUS BAD {b}");
        }
        assert!(bad.is_empty(), "{} files differ", bad.len());
        let (kept, over_cap) = (kept.into_inner(), over_cap.into_inner());
        assert!(
            files.is_empty() || kept > 0 && over_cap * 100 <= kept,
            "{over_cap} lazy texts kept no state, {kept} did: see KEEP_MAX_ARENA"
        );
        assert!(
            files.is_empty() || skeleton.into_inner() > 0 && in_arrow.into_inner() > 0,
            "no skeleton unit"
        );
    }
}

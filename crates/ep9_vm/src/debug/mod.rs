//! The debugger of the VM (H24): breakpoints, steps, pauses, the frames and scopes of a pause, and
//! evaluation in a frame. An embedder attaches a [`DebugHost`] (`ep9_rt/src/inspect/` has one that
//! speaks the Chrome DevTools Protocol); nothing here knows a protocol.
//!
//! ```text
//! breakpoint, `debugger`, step --> reselect(O): slot {DEBUG_COPY, D}      O: the function, D: its copy
//! call of O --slot kind 6: cold--> twin(O) --> a frame of D: fp-4 = D, pc in the bytes of D
//! byte OP_DEBUG_TRAP in D --> trap(cx, pc, fp, acc)
//!     pause?  --> DebugHost::paused(DebugCx) --> Go
//!     then the instruction itself: old byte back, interp::step_one::step, trap byte back
//! interrupt poll of bytecode --> at_poll --> DebugHost::poll(DebugCx)      requests of a client
//! call from Rust, a request waits --> to_serve --> a frame of D with a one-shot trap at byte 0 --> the same
//! throw --> at_throw --> pause?
//! ```
//!
//! | File | What |
//! |---|---|
//! | `twin.rs` | the debug copy: a second FunctionInfo with bytes of its own |
//! | `trap.rs` | the armed instruction, the polls, the throws, the pause itself |
//! | `condition.rs` | the condition of a breakpoint, which compiles once |
//! | `step.rs` | steps: one-shot traps at every break location of the frames (and of each entered function) |
//! | `locations.rs` | the break locations of a function; lines and columns |
//! | `frames.rs` | the frames of a pause; a frame that moves to the copy of its function |
//! | `scopes.rs` | the scopes of a frame: read and write a binding |
//! | `eval.rs` | evaluation in a frame and at the top level |
//! | `park.rs` | no machine code of a debuggable function starts while a debugger is connected |
//! | `leave.rs` | the frames of T1 code that a connect finds go on in the interpreter |
//!
//! With no host attached: one null test per interrupt poll of bytecode, per last budget unit of a call
//! from Rust, per throw, per load of a unit, per eval and per tier sample. No handler, no frame and no
//! field of a function is different.
//!
//! Rules:
//! - A debuggable script is one that the host names ([`DebugHost::script`]). No other code pauses,
//!   and no frame of it is listed.
//! - Code that the host runs in a [`DebugCx`] never pauses (`DebugState::busy`).
//! - A copy lives as long as the isolate: a frame, a suspended generator or a return pc can name it.

use core::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ep9_bytecode::{DebugInfo, EvalContext};
use ep9_value::{JsResult, Throw};

use crate::abi::{Cx, Local};
use crate::fuse::{self, FuseRef};
use crate::interp::interrupt;
use crate::isolate::Isolate;
use crate::runtime::Runtime;
use crate::unit::{FunctionInfo, LoadedUnit};

mod condition;
mod eval;
mod frames;
mod leave;
mod locations;
mod park;
mod scopes;
mod step;
mod trap;
mod twin;

pub(crate) use condition::direct_eval;
#[cfg(debug_assertions)]
pub(crate) use frames::is_held;
pub(crate) use frames::pc_of_throw;
pub(crate) use leave::{
    after_call, after_poll, after_step, call_after_poll, is_back, left, waits_in_t0,
};
pub use scopes::{BindingHome, Scope, ScopeKind, WriteError};
pub(crate) use trap::{at_poll, at_throw, caught, job_runs, pc_after_poll, trap};
pub(crate) use twin::{origin, runs, to_serve, twin};

use condition::Condition;
use frames::RawFrame;
use locations::{Lines, Location};
use twin::Twin;

/// A place in the text of a script, as a client counts it: lines and UTF-16 columns from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Place {
    /// The script ([`ScriptInfo::id`]).
    pub script: u32,
    /// The line.
    pub line: u32,
    /// The column in UTF-16 code units.
    pub column: u32,
}

/// What a break location is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaceKind {
    /// The start of a statement: a step stops here.
    Statement,
    /// A `debugger` statement: it pauses by itself.
    Debugger,
    /// Where a function returns: a step stops here.
    Return,
    /// A call, also one that is a statement. A step stops at a call inside a statement only if it comes
    /// from another frame.
    Call,
}

/// What a unit is that the isolate loads: the question of [`DebugHost::script`].
#[derive(Clone, Copy, Debug)]
pub struct UnitNote<'a> {
    /// A number of the unit: the same in each question about it, and lower for an older unit.
    pub unit: u32,
    /// The name that the embedder gave the unit.
    pub file: &'a str,
    /// Its text.
    pub source: &'a str,
    /// Module code.
    pub module: bool,
    /// Strict from its first statement, by its text or by its caller.
    pub strict: bool,
    /// Eval code or the text of a `Function()` call.
    pub eval: Option<EvalNote<'a>>,
}

/// How a text came to be eval code.
#[derive(Clone, Copy, Debug)]
pub struct EvalNote<'a> {
    /// The script whose code made it.
    pub script: Option<u32>,
    /// What the compiler got with the text; `None`: the text of a `Function()` call.
    pub context: Option<&'a EvalContext>,
}

/// The answer of [`DebugHost::script`] for a script that a client may see.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptNote {
    /// The URL (empty for eval code).
    pub url: String,
    /// The bytes that the embedder put in front of the text, on its first line. Then function 0 of
    /// the unit is the embedder's own and has no break location.
    pub head: u32,
    /// The bytes that it put behind the text.
    pub tail: u32,
}

/// A debuggable script.
#[derive(Clone, Debug)]
pub struct ScriptInfo {
    /// The id, from 1.
    pub id: u32,
    /// The URL ([`ScriptNote::url`]).
    pub url: String,
    /// The length of its text in UTF-16 code units.
    pub length: u32,
    /// Module code.
    pub module: bool,
    /// The place of its end.
    pub end: Place,
}

/// What a pause is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// The first instruction after [`Debugger::break_on_start`].
    Start,
    /// These breakpoints (never empty).
    Breakpoints(Vec<u32>),
    /// A `debugger` statement.
    DebuggerStatement,
    /// The end of a step.
    Step,
    /// [`Debugger::request_pause`].
    Request,
    /// A throw ([`DebugCx::exception`] has the value).
    Exception {
        /// No `catch` of the program will see it, and it rejects no promise that has a handler now.
        uncaught: bool,
        /// It rejects a promise: it leaves an async function, or a function that a promise job calls.
        rejects: bool,
    },
}

/// How the program goes on after a pause.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Go {
    /// Until the next pause.
    #[default]
    Resume,
    /// To the next break location of any script.
    Into,
    /// To the next break location of this frame, or of a caller when it returns.
    Over,
    /// To the next break location of a caller.
    Out,
}

/// Which throws pause.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PauseOnThrow {
    /// None.
    #[default]
    None,
    /// The ones that are [`Why::Exception::uncaught`].
    Uncaught,
    /// Every throw.
    All,
}

/// The embedder's side of the debugger. The methods take `&self`: code that a client evaluates in a
/// pause can load a unit, so a call can come inside another one.
pub trait DebugHost {
    /// The name of a unit for a client, or `None` for a unit that no client may see (the
    /// embedder's own code).
    fn script(&self, unit: &UnitNote<'_>) -> Option<ScriptNote>;

    /// A new debuggable script, before any of its code runs: the time to set the breakpoints that
    /// a client asked for by URL.
    fn script_loaded(&self, debugger: &Debugger<'_>, script: u32);

    /// The scopes and spans of a text that compiled (`ep9_frontend::debug_info`).
    fn debug_info(&self, unit: &UnitNote<'_>) -> Option<DebugInfo>;

    /// A poll after [`DebugHandle::request`], or [`Cx::debug_poll`]: the time to serve requests.
    fn poll(&self, cx: &mut DebugCx<'_, '_>);

    /// The program is paused until this returns.
    fn paused(&self, cx: &mut DebugCx<'_, '_>, why: &Why) -> Go;
}

/// Asks an isolate to call [`DebugHost::poll`] at the next interrupt poll of bytecode. For any
/// thread.
#[derive(Clone, Debug)]
pub struct DebugHandle(Arc<AtomicU32>);

impl DebugHandle {
    /// Asks. The isolate calls the host one time for the requests up to that call.
    pub fn request(&self) {
        // A match of a regular expression looks for `REQUEST` (`regexp::Poll`), and its interrupt sees
        // `DEBUG`: the poll behind the match serves the client. Not for each request of a waiting client:
        // the match starts again each time. While `DEBUG` is set, `REQUEST` is too, or the budget has at
        // most 1 unit (`slow::interrupt`, `trap::client_ended`), or code of the client runs.
        if self.0.fetch_or(interrupt::DEBUG, Ordering::Release) & interrupt::DEBUG == 0 {
            self.0.fetch_or(interrupt::REQUEST, Ordering::Release);
        }
    }
}

/// A breakpoint.
struct Breakpoint {
    function: *const FunctionInfo,
    offset: u32,
    condition: Option<Rc<Condition>>,
}

/// A step that runs: `docs` in `step.rs`.
#[derive(Clone, Copy)]
struct Step {
    go: Go,
    why: StepWhy,
    /// The frame that it started from.
    fp: usize,
    /// A poll came with no trap since the step began (`trap::pause_at_poll`).
    polled: bool,
}

/// What the end of a [`Step`] is for a client.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StepWhy {
    Step,
    Start,
    Request,
}

/// A debuggable script of the isolate.
struct Script {
    /// The index of its unit. For eval code that ran again with the same text: of the last run
    /// ([`runs_again`]).
    unit: Cell<u32>,
    /// The top frame when that unit was loaded. The frame of eval code lies above it.
    above: Cell<usize>,
    note: ScriptNote,
    module: bool,
    /// Its [`EvalNote`].
    eval: Option<(Option<u32>, Option<EvalContext>)>,
    lines: Lines,
    /// The byte offset of the end of the text (the tail left out).
    end: u32,
    /// None of its code can run any more ([`Script::has_ended`]).
    gone: Cell<bool>,
    info: core::cell::OnceCell<Option<Rc<DebugInfo>>>,
    locations: RefCell<HashMap<u32, Rc<[Location]>>>,
}

impl Script {
    /// The first function that is the program's.
    fn first_function(&self) -> u32 {
        u32::from(self.note.head != 0)
    }

    /// Whether it is the code of a direct eval: function 0 has the `this` of its caller.
    fn is_direct_eval(&self) -> bool {
        matches!(&self.eval, Some((_, Some(ctx))) if ctx.direct)
    }

    /// Whether none of its code can run any more: eval code with no function in it, which ran. (V8 has
    /// collected such a script. A loop of `eval` makes one at each step.) `running`: the units with a
    /// frame on the stack.
    fn has_ended(&self, unit: &LoadedUnit, running: &[u32]) -> bool {
        self.eval.is_some() && unit.infos.len() == 1 && !running.contains(&self.unit.get())
    }

    /// The question about it for the host, with the text and the name of its unit.
    fn unit_note<'a>(&'a self, unit: &'a LoadedUnit) -> Option<UnitNote<'a>> {
        Some(UnitNote {
            unit: self.unit.get(),
            file: &unit.file,
            source: unit.unit.source.as_deref()?,
            module: self.module,
            strict: unit.unit.header.strict,
            eval: eval_note(&self.eval),
        })
    }
}

fn eval_note(eval: &Option<(Option<u32>, Option<EvalContext>)>) -> Option<EvalNote<'_>> {
    eval.as_ref().map(|(script, context)| EvalNote {
        script: *script,
        context: context.as_ref(),
    })
}

/// What the compiler got with the text of an eval unit; `None`: it is the text of a `Function()` call.
fn eval_context(unit: &LoadedUnit) -> Option<EvalContext> {
    if unit.file == crate::abi::FUNCTION_FILE {
        return None;
    }
    let r = unit.eval_receiver;
    let mut ctx = EvalContext {
        strict: unit.unit.header.strict,
        direct: r.direct,
        in_function: r.in_function,
        in_method: r.in_method,
        in_derived_ctor: r.in_derived_ctor,
        in_class_field_init: r.in_class_field_init,
        // (`interp/slow/eval.rs` `eval_context`)
        new_target_ok: r.in_function,
        super_property_ok: r.in_method,
        super_call_ok: r.in_derived_ctor,
        ..EvalContext::default()
    };
    for e in &unit.eval_private {
        ctx.private_names.push(e.name.clone());
        if e.accessor {
            ctx.private_accessors.push(e.name.clone());
        } else if e.method {
            ctx.private_methods.push(e.name.clone());
        }
        if e.is_static {
            ctx.private_static.push(e.name.clone());
        }
    }
    Some(ctx)
}

/// The values that a client holds, as GC roots.
#[derive(Default)]
struct Held {
    values: RefCell<HashMap<u32, Cell<u64>>>,
    next: Cell<u32>,
    /// The generator object of the frame that a step over started from, 0 for none: its later
    /// activations are the same frame for the step.
    generator: Cell<u64>,
}

/// The debugger state of an isolate (`Runtime::debug`): empty until [`Isolate::attach_debugger`].
pub(crate) struct DebugState {
    host: RefCell<Option<Rc<dyn DebugHost>>>,
    connected: Cell<bool>,
    /// Test mode: each function runs its copy, with a trap at every instruction and no pause.
    stress: Cell<bool>,
    /// The host runs code, or a pause is on: no pause, no poll.
    busy: Cell<bool>,
    /// By the address of the function. Each box came from `Box::into_raw`.
    twins: RefCell<HashMap<usize, *mut Twin>>,
    scripts: RefCell<Vec<Rc<Script>>>,
    /// Unit index -> index in `scripts`.
    by_unit: RefCell<HashMap<u32, usize>>,
    /// Eval code with no function: the address of its text -> index in `scripts`. (The unit keeps the
    /// text for good, and the next unit from the eval cache has the same one.)
    by_text: RefCell<HashMap<usize, usize>>,
    breakpoints: RefCell<BTreeMap<u32, Breakpoint>>,
    next_breakpoint: Cell<u32>,
    /// False: breakpoints and `debugger` statements do not pause.
    active: Cell<bool>,
    throws: Cell<PauseOnThrow>,
    /// The exception that unwinds to Rust now, already offered to the host.
    unwinding: Cell<u64>,
    /// The promise that the job that runs now settles, else undefined ([`trap::job_runs`]).
    job: Cell<u64>,
    /// The condition that is evaluated now ([`condition::direct_eval`]).
    condition: RefCell<Option<Rc<Condition>>>,
    step: Cell<Option<Step>>,
    /// Every function of every script goes to its copy (a step into).
    all: Cell<bool>,
    /// The copies with one-shot traps.
    flooded: RefCell<Vec<*const Twin>>,
    /// By the address of the function.
    parked: RefCell<HashMap<usize, park::Parked>>,
    /// The frame of T1 code whose poll or call entry gave 0 with no exception ([`leave::left`]).
    left: Cell<usize>,
    /// The poll that runs served a request of the client, which can have run JS ([`leave::after_poll`]).
    served: Cell<bool>,
    held: Rc<Held>,
}

impl Drop for DebugState {
    fn drop(&mut self) {
        for (_, twin) in self.twins.get_mut().drain() {
            // SAFETY: the pointer is from `Box::into_raw` (`twin::make`), once per entry, and no
            // code of the isolate runs any more.
            drop(unsafe { Box::from_raw(twin) });
        }
    }
}

impl DebugState {
    fn new(rt: &Runtime, stress: bool) -> DebugState {
        let held = Rc::new(Held::default());
        let roots = Rc::clone(&held);
        rt.heap.add_root_source(move |t| {
            for v in roots.values.borrow().values() {
                t.visit_bits(v.get());
            }
            if roots.generator.get() != 0 {
                t.visit_bits(roots.generator.get());
            }
        });
        DebugState {
            host: RefCell::new(None),
            connected: Cell::new(false),
            stress: Cell::new(stress),
            busy: Cell::new(false),
            twins: RefCell::default(),
            scripts: RefCell::default(),
            by_unit: RefCell::default(),
            by_text: RefCell::default(),
            breakpoints: RefCell::default(),
            next_breakpoint: Cell::new(1),
            active: Cell::new(true),
            throws: Cell::default(),
            unwinding: Cell::new(0),
            job: Cell::new(crate::frame::UNDEFINED),
            condition: RefCell::default(),
            step: Cell::new(None),
            all: Cell::new(false),
            flooded: RefCell::default(),
            parked: RefCell::default(),
            left: Cell::new(0),
            served: Cell::new(false),
            held,
        }
    }

    fn host(&self) -> Option<Rc<dyn DebugHost>> {
        self.host.borrow().clone()
    }

    /// The script of unit `unit`, with its id.
    fn script_of(&self, unit: u32) -> Option<(u32, Rc<Script>)> {
        let index = *self.by_unit.borrow().get(&unit)?;
        let script = Rc::clone(&self.scripts.borrow()[index]);
        Some((id_of(index), script))
    }

    fn script(&self, id: u32) -> Option<Rc<Script>> {
        let index = (id as usize).checked_sub(1)?;
        self.scripts.borrow().get(index).cloned()
    }
}

fn id_of(index: usize) -> u32 {
    u32::try_from(index + 1).expect("fewer than 2^32 scripts")
}

/// The state, if a debugger is attached.
#[inline(always)]
fn state(rt: &Runtime) -> Option<&DebugState> {
    rt.debug.get().map(|d| &**d)
}

/// Whether a client is connected (`tier.rs`: no new machine code then).
#[inline(always)]
pub(crate) fn connected(rt: &Runtime) -> bool {
    state(rt).is_some_and(|d| d.connected.get() || d.stress.get())
}

/// Whether the client's code runs: no host forbids it the code from strings that it is
/// (`host::ensure_can_compile_strings`).
pub(crate) fn evaluates(rt: &Runtime) -> bool {
    state(rt).is_some_and(|d| d.busy.get())
}

/// Whether a request of the client waits and its code does not run now.
#[inline(always)]
pub(crate) fn is_asked(rt: &Runtime) -> bool {
    rt.terminate.load(Ordering::Relaxed) & interrupt::DEBUG != 0 && !evaluates(rt)
}

/// Whether an embedder attached a debugger.
#[inline(always)]
pub(crate) fn is_attached(rt: &Runtime) -> bool {
    state(rt).is_some()
}

/// After a unit joined the isolate, the last one of `rt.units`, before any of its code runs.
#[inline(always)]
pub(crate) fn unit_loaded(rt: &Runtime) {
    if let Some(d) = state(rt) {
        unit_loaded_now(rt, d);
    }
}

#[cold]
#[inline(never)]
fn unit_loaded_now(rt: &Runtime, d: &DebugState) {
    let index = u32::try_from(rt.units.borrow().len() - 1).expect("fewer than 2^32 units");
    if d.stress.get() {
        // SAFETY: a unit lives until the isolate drops, and its box does not move.
        let unit = unsafe { &*rt.unit(index) };
        for info in &unit.infos {
            twin::reselect(d, info);
        }
    }
    // SAFETY: as above.
    let unit = unsafe { &*rt.unit(index) };
    // A text that the debugger itself runs is no script; a file that this text loads is one.
    let is_own =
        || unit.file.is_empty() || unit.unit.header.code_kind == ep9_bytecode::CodeKind::Eval;
    if !(d.busy.get() && is_own()) {
        register(rt, d, index);
    }
}

/// The script whose code is the eval unit `unit` once more: the same text from the eval cache, by the same
/// code, and no function in it, so nothing of the last run is left. The unit takes the place of the last one,
/// with its breakpoints. (V8 has one script for a text in its cache. A loop of `eval` would make a script and
/// an event at each step.)
fn runs_again(
    rt: &Runtime,
    d: &DebugState,
    unit: &LoadedUnit,
    text: usize,
    eval: &Option<(Option<u32>, Option<EvalContext>)>,
) -> Option<u32> {
    let i = *d.by_text.borrow().get(&text)?;
    let script = Rc::clone(&d.scripts.borrow()[i]);
    // A frame of the last run is above the frame that was the top one then.
    let top = rt.stack().fp().addr();
    if script.eval != *eval || top > script.above.get() {
        return None;
    }
    script.above.set(top);
    let last = script.unit.replace(unit.index);
    {
        let mut by_unit = d.by_unit.borrow_mut();
        by_unit.remove(&last);
        by_unit.insert(unit.index, i);
    }
    // SAFETY: a unit lives until the isolate drops, and its box does not move.
    let old: *const FunctionInfo = unsafe { &(&(*rt.unit(last)).infos)[0] };
    for b in d.breakpoints.borrow_mut().values_mut() {
        if core::ptr::eq(b.function, old) {
            b.function = &unit.infos[0];
            twin::arm(rt, d, &unit.infos[0], b.offset, twin::USER);
        }
    }
    Some(id_of(i))
}

/// Makes the unit `index` a debuggable script if the host names it. From the attach on, not from the
/// connect: only the stack at its load knows who made an eval unit.
fn register(rt: &Runtime, d: &DebugState, index: u32) {
    let (Some(host), false) = (d.host(), d.by_unit.borrow().contains_key(&index)) else {
        return;
    };
    // SAFETY: as in `unit_loaded_now`.
    let unit = unsafe { &*rt.unit(index) };
    // The functions of a lazy eval unit are in other units (it is one from before the attach).
    let (Some(source), None) = (unit.unit.source.as_deref(), unit.lazy.get()) else {
        return;
    };
    let eval = (unit.unit.header.code_kind == ep9_bytecode::CodeKind::Eval)
        .then(|| (frames::nearest_script(rt, d), eval_context(unit)));
    let text = (eval.is_some() && unit.infos.len() == 1).then(|| source.as_ptr().addr());
    let again = text.and_then(|text| runs_again(rt, d, unit, text, &eval));
    let id = match again {
        Some(id) => id,
        None => {
            let module = unit.unit.header.code_kind == ep9_bytecode::CodeKind::Module;
            let Some(note) = host.script(&UnitNote {
                unit: index,
                file: &unit.file,
                source,
                module,
                strict: unit.unit.header.strict,
                eval: eval_note(&eval),
            }) else {
                return;
            };
            let len = u32::try_from(source.len()).expect("a text of less than 4 GiB");
            let mut scripts = d.scripts.borrow_mut();
            scripts.push(Rc::new(Script {
                unit: Cell::new(index),
                above: Cell::new(rt.stack().fp().addr()),
                module,
                eval,
                lines: Lines::new(),
                end: len.saturating_sub(note.tail),
                gone: Cell::new(false),
                note,
                info: core::cell::OnceCell::new(),
                locations: RefCell::default(),
            }));
            let i = scripts.len() - 1;
            d.by_unit.borrow_mut().insert(index, i);
            if let Some(text) = text {
                d.by_text.borrow_mut().insert(text, i);
            }
            id_of(i)
        }
    };
    let script = d.script(id).expect("a script");
    // Also with no client: the next one can come while this code runs.
    let was_gone = script.gone.replace(false);
    if !d.connected.get() {
        return;
    }
    park::park(d, unit);
    twin::arm_debugger_statements(rt, d, &script);
    if d.all.get() {
        twin::reselect_script(rt, d, &script);
    }
    // (the client knows the script from its last run)
    if again.is_none() || was_gone {
        host.script_loaded(&Debugger { rt, d }, id);
    }
}

impl Isolate {
    /// Attaches `host` as the debugger of this isolate. Nothing changes for the program until the
    /// host calls [`Debugger::connect`]. The handle asks for a call of [`DebugHost::poll`].
    pub fn attach_debugger(&mut self, host: Rc<dyn DebugHost>) -> DebugHandle {
        let d = self
            .rt
            .debug
            .get_or_init(|| Box::new(DebugState::new(&self.rt, false)));
        *d.host.borrow_mut() = Some(host);
        DebugHandle(Arc::clone(&self.rt.terminate))
    }

    /// Test mode of the debugger: from now on every function that the isolate loads runs its debug
    /// copy with a trap at every instruction, and nothing pauses. The program must behave as it
    /// does without.
    #[doc(hidden)]
    pub fn debug_stress(&mut self) {
        self.rt
            .debug
            .get_or_init(|| Box::new(DebugState::new(&self.rt, true)))
            .stress
            .set(true);
    }
}

impl<'s> Cx<'s> {
    /// The operations that run no JS, if a debugger is attached.
    pub fn debugger(&self) -> Option<Debugger<'_>> {
        let rt = self.rt();
        state(rt).map(|d| Debugger { rt, d })
    }

    /// Keeps `value` alive for a client, until [`Debugger::release`] of the id or
    /// [`Debugger::release_all`]. Panics if no debugger is attached.
    pub fn debug_hold(&mut self, value: impl Into<Local<'s>>) -> u32 {
        let held = &state(self.rt()).expect("a debugger is attached").held;
        let id = held.next.get() + 1;
        held.next.set(id);
        let value = Cell::new(value.into().bits());
        held.values.borrow_mut().insert(id, value);
        id
    }

    /// The value of an id of [`Cx::debug_hold`].
    pub fn debug_held(&self, id: u32) -> Option<Local<'s>> {
        let values = state(self.rt())?.held.values.borrow();
        values.get(&id).map(|v| Local::from_bits(v.get()))
    }

    /// Calls [`DebugHost::poll`] now, if a debugger is attached and [`DebugHandle::request`] asked for
    /// it: for an embedder that waits, with no JS on the stack.
    ///
    /// # Errors
    ///
    /// The isolate terminates.
    pub fn debug_poll(&mut self) -> JsResult<()> {
        match trap::poll_now(self.inner()) {
            0 => Err(Throw),
            _ => Ok(()),
        }
    }
}

/// The operations of the debugger that run no JS.
pub struct Debugger<'r> {
    rt: &'r Runtime,
    d: &'r DebugState,
}

impl Debugger<'_> {
    /// Starts a session: the scripts that are loaded already become debuggable (with a call of
    /// [`DebugHost::script_loaded`] for each), and no machine code of one starts.
    pub fn connect(&self) {
        let (rt, d) = (self.rt, self.d);
        if d.connected.replace(true) {
            return;
        }
        pop_fuse(rt, INSPECTOR_SESSION);
        self.forget_ended();
        let mut known: Vec<_> = d.scripts.borrow().iter().cloned().enumerate().collect();
        known.retain(|(_, s)| !s.gone.get());
        for (_, script) in &known {
            // SAFETY: a unit lives until the isolate drops, and its box does not move.
            park::park(d, unsafe { &*rt.unit(script.unit.get()) });
            twin::arm_debugger_statements(rt, d, script);
        }
        if let Some(host) = d.host() {
            for (i, _) in &known {
                host.script_loaded(&Debugger { rt, d }, id_of(*i));
            }
        }
        // The units from before the attach. (An eval unit among the others is one that the host did not
        // name, or a text of an earlier client.)
        let units = u32::try_from(rt.units.borrow().len()).expect("fewer than 2^32 units");
        for index in 0..units {
            // SAFETY: as above.
            let kind = unsafe { &*rt.unit(index) }.unit.header.code_kind;
            if kind != ep9_bytecode::CodeKind::Eval {
                register(rt, d, index);
            }
        }
        leave::waiting_frames(rt, d);
        // The `debugger` statements of the frames that wait in the interpreter.
        frames::move_to_copies(rt, d);
    }

    /// Ends the session: no breakpoint, no step; machine code can run again. The held values stay
    /// ([`Debugger::release_all`]).
    pub fn disconnect(&self) {
        let (rt, d) = (self.rt, self.d);
        if !d.connected.replace(false) {
            return;
        }
        step::end(rt, d);
        d.breakpoints.borrow_mut().clear();
        d.active.set(true);
        d.throws.set(PauseOnThrow::None);
        twin::disarm_all(d);
        for script in d.scripts.borrow().iter() {
            twin::reselect_script(rt, d, script);
        }
        park::unpark(rt, d);
    }

    /// Eval code with no function that ran to its end is no script any more ([`Debugger::script`] gives
    /// `None`), so a list of the scripts for a client does not have it. [`Debugger::connect`] does this
    /// too.
    pub fn forget_ended(&self) {
        let running = frames::units(self.rt);
        for script in self.d.scripts.borrow().iter() {
            // SAFETY: as in `connect`.
            let unit = unsafe { &*self.rt.unit(script.unit.get()) };
            if script.has_ended(unit, &running) {
                script.gone.set(true);
            }
        }
    }

    /// Whether a session is on.
    pub fn is_connected(&self) -> bool {
        self.d.connected.get()
    }

    /// The number of scripts; their ids are 1 to this number.
    pub fn script_count(&self) -> u32 {
        id_of(self.d.scripts.borrow().len()) - 1
    }

    /// The script `id`. `None` also for eval code that ended ([`Debugger::forget_ended`]).
    pub fn script(&self, id: u32) -> Option<ScriptInfo> {
        let script = self.d.script(id).filter(|s| !s.gone.get())?;
        let text = self.text(&script);
        Some(ScriptInfo {
            id,
            url: script.note.url.clone(),
            length: script.lines.length(text, script.end) - script.note.head,
            module: script.module,
            end: self.place(id, &script, script.end),
        })
    }

    /// The text of the script `id` with nothing in front or behind.
    pub fn source(&self, id: u32) -> Option<&str> {
        let script = self.d.script(id)?;
        self.text(&script)
            .get(script.note.head as usize..script.end as usize)
    }

    /// The frames of debuggable scripts now, the innermost first: for a host function that the
    /// program called.
    pub fn stack(&self) -> Vec<Frame> {
        let frames = frames::collect(self.rt, self.d, usize::MAX);
        frames.iter().map(|f| f.describe(self)).collect()
    }

    /// For tests: the number of frames on the stack that run the debug copy of their function, which has
    /// no inline caches.
    #[doc(hidden)]
    pub fn copies_on_stack(&self) -> usize {
        frames::copies(self.rt)
    }

    /// The scopes and spans of the script; made at the first use.
    fn info(&self, script: &Script) -> Option<Rc<DebugInfo>> {
        let make = || {
            // SAFETY: a unit lives until the isolate drops, and its box does not move.
            let unit = unsafe { &*self.rt.unit(script.unit.get()) };
            let info = self.d.host()?.debug_info(&script.unit_note(unit)?)?;
            // The same text gives the same functions; another text would give wrong registers.
            (info.functions.len() == unit.unit.functions.len()).then(|| Rc::new(info))
        };
        script.info.get_or_init(make).clone()
    }

    fn text(&self, script: &Script) -> &str {
        // SAFETY: a unit lives until the isolate drops, and its box does not move.
        let unit = unsafe { &*self.rt.unit(script.unit.get()) };
        unit.unit.source.as_deref().unwrap_or_default()
    }

    /// The place of the byte `offset` of the unit text; the embedder's bytes behind the text are at
    /// its end.
    fn place(&self, id: u32, script: &Script, offset: u32) -> Place {
        let offset = offset.min(script.end);
        let (line, column) = script.lines.place(self.text(script), offset);
        Place {
            script: id,
            line,
            column: if line == 0 {
                column.saturating_sub(script.note.head)
            } else {
                column
            },
        }
    }

    /// The byte offset in the unit text of a line and column of the script.
    fn offset(&self, script: &Script, line: u32, column: u32) -> u32 {
        let column = if line == 0 {
            column.saturating_add(script.note.head)
        } else {
            column
        };
        script
            .lines
            .offset(self.text(script), line, column)
            .min(script.end)
    }

    /// Sets a breakpoint at the first break location at or after (`line`, `column`) of the script,
    /// in the innermost function there or in one inside of it, or at the last one of the script. The
    /// result is its id and its place; `None`: the script has no such line or no location. With a `condition`
    /// it pauses only when that expression is truthy in the frame.
    pub fn set_breakpoint(
        &self,
        script: u32,
        line: u32,
        column: u32,
        condition: Option<&str>,
    ) -> Option<(u32, Place)> {
        let s = self.d.script(script)?;
        if line > self.place(script, &s, s.end).line {
            return None;
        }
        let at = self.offset(&s, line, column);
        let (function, location) = locations::nearest(self.rt, self.d, &s, at)?;
        let id = self.d.next_breakpoint.get();
        self.d.next_breakpoint.set(id + 1);
        self.d.breakpoints.borrow_mut().insert(
            id,
            Breakpoint {
                function,
                offset: location.offset,
                condition: condition.and_then(Condition::new),
            },
        );
        // SAFETY: the info of a unit function lives until the isolate drops.
        let function_info = unsafe { &*function };
        twin::arm(self.rt, self.d, function_info, location.offset, twin::USER);
        frames::move_to_copies(self.rt, self.d);
        Some((id, self.place(script, &s, location.source)))
    }

    /// Removes the breakpoint `id`; false: there is none.
    pub fn remove_breakpoint(&self, id: u32) -> bool {
        let Some(b) = self.d.breakpoints.borrow_mut().remove(&id) else {
            return false;
        };
        let more = self
            .d
            .breakpoints
            .borrow()
            .values()
            .any(|o| core::ptr::eq(o.function, b.function) && o.offset == b.offset);
        if !more {
            // SAFETY: as in `set_breakpoint`.
            twin::disarm(self.d, unsafe { &*b.function }, b.offset, twin::USER);
        }
        true
    }

    /// The break locations of the script from one line and column to another (`None`: its end), in
    /// text order.
    pub fn places(
        &self,
        script: u32,
        from: (u32, u32),
        to: Option<(u32, u32)>,
    ) -> Vec<(Place, PlaceKind)> {
        let Some(s) = self.d.script(script) else {
            return Vec::new();
        };
        let start = self.offset(&s, from.0, from.1);
        let end = to.map_or(u32::MAX, |(line, column)| self.offset(&s, line, column));
        let mut found = locations::all(self.rt, self.d, &s);
        found.retain(|l| start <= l.source && l.source < end);
        found.sort_by_key(|l| l.source);
        // A statement that is a call is one location.
        found.dedup_by(|next, kept| {
            let is_same = next.source == kept.source;
            if is_same && matches!(kept.kind, PlaceKind::Statement | PlaceKind::Call) {
                kept.kind = next.kind;
            }
            is_same
        });
        found
            .iter()
            .map(|l| (self.place(script, &s, l.source), l.kind))
            .collect()
    }

    /// Whether breakpoints and `debugger` statements pause (they do at the start of a session).
    pub fn set_breakpoints_active(&self, active: bool) {
        self.d.active.set(active);
    }

    /// Which throws pause.
    pub fn pause_on_throw(&self, which: PauseOnThrow) {
        self.d.throws.set(which);
    }

    /// Pauses at the next chance, for [`Why::Request`]: at the next break location, or at the next
    /// interrupt poll of a frame that runs no copy.
    pub fn request_pause(&self) {
        step::enter_all(self.rt, self.d, StepWhy::Request);
    }

    /// Pauses at the first break location of a script that runs from now on, for [`Why::Start`].
    pub fn break_on_start(&self) {
        step::enter_all(self.rt, self.d, StepWhy::Start);
    }

    /// Lets go of the value `id` of [`Cx::debug_hold`].
    pub fn release(&self, id: u32) {
        self.d.held.values.borrow_mut().remove(&id);
    }

    /// Lets go of every held value.
    pub fn release_all(&self) {
        self.d.held.values.borrow_mut().clear();
    }
}

/// The static fuses of H31 that a session pops.
const INSPECTOR_SESSION: u32 = 9;
const DEBUGGER_BINDING_WRITE: u32 = 10;

const _: () = {
    let (a, b) = (
        fuse::STATIC[INSPECTOR_SESSION as usize].as_bytes(),
        fuse::STATIC[DEBUGGER_BINDING_WRITE as usize].as_bytes(),
    );
    assert!(a.len() == "InspectorSession".len() && a[0] == b'I');
    assert!(b.len() == "DebuggerBindingWrite".len() && b[0] == b'D');
};

fn pop_fuse(rt: &Runtime, index: u32) {
    rt.fuses.pop(rt, FuseRef::Static(index));
}

/// A frame of a pause, for a client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The name of the function (empty for a function with none).
    pub function: String,
    /// Where the frame is.
    pub place: Place,
    /// The start of the function.
    pub start: Place,
    /// Whether a register of the frame can be written. Not in a frame of optimized or AOT code.
    pub writable: bool,
}

/// The debugger with the program stopped: everything of [`Debugger`], and the operations that run JS
/// or read a frame. Frame 0 is the innermost one; there is none outside of a pause and of a poll with
/// JS on the stack.
pub struct DebugCx<'c, 's> {
    cx: &'c mut Cx<'s>,
    frames: Vec<RawFrame>,
    exception: Option<Local<'s>>,
}

impl<'s> DebugCx<'_, 's> {
    /// The context of the current realm.
    pub fn cx(&mut self) -> &mut Cx<'s> {
        self.cx
    }

    /// The operations that run no JS.
    pub fn debugger(&self) -> Debugger<'_> {
        self.cx.debugger().expect("a debugger is attached")
    }

    /// The frames of debuggable scripts.
    pub fn frames(&self) -> Vec<Frame> {
        let debugger = self.debugger();
        self.frames.iter().map(|f| f.describe(&debugger)).collect()
    }

    /// The value of a pause at a throw.
    pub fn exception(&self) -> Option<Local<'s>> {
        self.exception
    }

    /// Whether another thread asked the isolate to stop: the host ends the pause then.
    pub fn is_terminating(&self) -> bool {
        // A poll of the code that the host runs takes the bit and leaves the mark.
        let rt = self.cx.rt();
        rt.terminating.get() || rt.terminate.load(Ordering::Relaxed) & interrupt::TERMINATE != 0
    }
}

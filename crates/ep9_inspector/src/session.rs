//! The debug-session model (lane L4 item C2-a; plan 09 M4 exit 5; H24, H31).
//!
//! One [`Session`] is the state of one inspector client: attach, the Runtime and Debugger
//! domains, the breakpoint set keyed by script and position, the pause and its reason, steps,
//! scope reads, binding writes, evaluation and resume. It is plain data with no engine hook. It
//! takes a [`Request`] (from the client, through the CDP server W9) or an [`Event`] (from the
//! engine, C2-b) and gives an [`Outcome`] (the reply and the [`Effect`]s that the engine must
//! do, in order, on the isolate thread) or a [`Refusal`] (the state does not change).
//!
//! ```text
//!               Attach (R1)              RunIfWaiting (R6)
//!   Detached ─────────────► Waiting ─────────────────────► Running ◄─────────────────┐
//!      ▲                                                      │                      │ Resume (R10), Step (R11),
//!      │ Detach (R2), from any attached state                 │ Paused event (E2)    │ Disable(Debugger) (R5)
//!      │                                                      ▼                      │
//!      └─────────────────────────────────────────────────── Paused ─────────────────┘
//! ```
//!
//! `Session::new(Start::Running)` has no wait: Attach goes to Running. A session that is not
//! attached keeps its run state (Waiting or Running) for the next Attach.
//!
//! # Transitions
//!
//! Requests (state is the run state of an attached session; "any" = Waiting, Running or Paused):
//!
//! | ID | Request | From | To | Effects, in order | Refusals, checked in this order |
//! |---|---|---|---|---|---|
//! | R1 | `Attach` | Detached | the kept run state | `PopFuse(InspectorSession)` | AlreadyAttached |
//! | R2 | `Detach` | any | Detached (Paused: Running) | `Disarm` of each armed (breakpoint, script); `Resume` if Paused. Domains off; breakpoints, scripts, pending pause and step dropped | NotAttached |
//! | R3 | `Enable(d)` | any | same | none (already on: none) | NotAttached |
//! | R4 | `Disable(Runtime)` | any | same | none | NotAttached |
//! | R5 | `Disable(Debugger)` | any | same (Paused: Running) | as R2, but the session stays attached and Runtime keeps its flag; exception pauses off | NotAttached |
//! | R6 | `RunIfWaiting` | Waiting | Running | `Start { break_on_start: Debugger on }` (Running, Paused: none); [`Session::starts`] asks again when the program starts | NotAttached |
//! | R7 | `SetBreakpoint` | any | same | `PopFuse(DebuggerBindingWrite)` when it has a condition (S8); `Arm` for each known script that the key names | NotAttached, DebuggerNotEnabled, DuplicateBreakpoint, UnknownScript |
//! | R8 | `RemoveBreakpoint` | any | same | `Disarm` for each armed script (unknown id: none) | NotAttached, DebuggerNotEnabled |
//! | R9 | `Pause` | Waiting, Running | same | `RequestPause` (none when one is pending; Paused: none) | NotAttached, DebuggerNotEnabled |
//! | R10 | `Resume` | Paused | Running | `Resume` | NotAttached, NotPaused |
//! | R11 | `Step(k)` | Paused | Running | `Step(k)` | NotAttached, NotPaused |
//! | R12 | `PauseOnExceptions(m)` | any | same | none | NotAttached, DebuggerNotEnabled |
//! | R13 | `ReadScope` | Paused | same | `ReadScope` | NotAttached, NotPaused, UnknownFrame, UnknownScope |
//! | R14 | `SetVariable` | Paused | same | the write rule below | NotAttached, DebuggerNotEnabled, NotPaused, UnknownFrame, UnknownScope, ObjectScope, UnknownVariable, FrameNotT0 |
//! | R15 | `EvaluateOnFrame` | Paused | same | `PopFuse(DebuggerBindingWrite)`, `Evaluate { Frame, locals }` | NotAttached, NotPaused, UnknownFrame |
//! | R16 | `Evaluate` | any | same | `PopFuse(DebuggerBindingWrite)`, `Evaluate { Global(Now) }` (Running: `AtInterruptPoll`) | NotAttached |
//!
//! Events from the engine:
//!
//! | ID | Event | From | To | Effects | Refusals, checked in this order |
//! |---|---|---|---|---|---|
//! | E1 | `ScriptParsed` | any | same | `Arm` for each URL breakpoint with this URL | NotAttached, DebuggerNotEnabled, DuplicateScript |
//! | E2 | `Paused` | Running | Paused; the pending step or start gives the pause its lead (the pause rule), then the pending pause, step and start are dropped; an exception pause keeps the pending step and start | none | NotAttached, DebuggerNotEnabled, NotStarted (Waiting), AlreadyPaused, NoFrames, UnknownScript, Unrequested, HitMismatch, UnknownBreakpoint, TopFrameNotT0 |
//!
//! The pause rule (E2; [`Session::cdp_reason`], [`Session::cdp_reasons`]). The engine reports
//! what it stopped at; the session adds the step or the start that was pending (the lead). Each
//! hit must be armed in the top frame's script (else UnknownBreakpoint); a pause with a hit
//! needs a T0 top frame (S6):
//!
//! | Reason (engine) | Hits | Pending at the pause (lead) | CDP `reason` | CDP `data.reasons` |
//! |---|---|---|---|---|
//! | `Step`, `BreakOnStart` | none | that step, the start | `step`, `Break on start` | none |
//! | `Step`, `BreakOnStart` | 1 or more: it ends on a breakpoint | that step, the start | `ambiguous` | `step` or `Break on start`, then `other` |
//! | `Breakpoint` (1 or more hits; none: HitMismatch), `DebuggerStatement`, `PauseRequest` (none, else HitMismatch) | as the reason | no step, no start | `other` | none |
//! | `Breakpoint`, `DebuggerStatement`, `PauseRequest` | as the reason | a step | `ambiguous` | `step`, `other` |
//! | `Breakpoint`, `DebuggerStatement` | as the reason | the start | `ambiguous` | `Break on start`, `other` |
//! | `Exception` | none (else HitMismatch) | any; a step or the start stays pending | `exception` | none |
//! | `PromiseRejection`: `Exception` of a throw that rejects a promise | none (else HitMismatch) | as `Exception` | `promiseRejection` | none |
//!
//! M: node 24.22.1 pauses once with reason `ambiguous` when stepOver, stepInto or the start stops
//! on a breakpoint (with the hit), when a stepOver stops at a breakpoint in a called function
//! (with the hit), when stepOver or the start stops on a `debugger` statement (no hit), and when
//! `Debugger.pause` comes while a stepOver runs (no hit). V8 agrees: `src/debug/debug.cc`
//! `OnDebugBreak` adds the step reason to any break while a step is set, and the agent `didPause`
//! keeps one reason per cause and says `ambiguous` for more than one. So the engine reports a
//! break at a breakpoint during a step as `Breakpoint` or as `Step` with the hits: both give
//! node's reply.
//!
//! An exception pause has one reason and keeps a pending step and the pending start. M: node
//! 24.22.1 pauses with `exception` alone (no `data.reasons`) when a stepOver or a stepOut runs
//! into a caught throw; after `Debugger.resume` the step goes on: it ends with a `step` pause, or
//! a `debugger` statement on the way gives `ambiguous` [`step`, `other`]. A caught throw in a
//! preload (`-r`) after `runIfWaitingForDebugger` gives `exception`, then the start comes
//! (`Break on start`). V8 agrees: `Debug::OnException` does not clear the step (no
//! `ClearStepping`), and only `OnDebugBreak` adds the step reason.
//!
//! Not in the model (C2-b): a pause request with the start pending (node pauses twice: in its
//! bootstrap code, then at the start); a pause request that is still pending when a step or the
//! start ends; a pause request that is still pending at an exception pause (the model drops it;
//! node 24.22.1 serves the request before the throw, both while JS runs and while it is idle, so
//! no node run shows this case: M).
//!
//! The write rule (R14; H24 Decision and R3). The binding comes from the frame's kept scope
//! (H24 R6), named by `scope` and `name`. A frame of T1 that the client found goes on in T0 (H24
//! Decision: "its frames deopt lazily"), so the engine reports it as a T0 frame:
//!
//! | Binding home | T0 frame | T2 or AOT frame |
//! |---|---|---|
//! | `Frame` (a parameter or a register local) | `WriteBinding` | refused: FrameNotT0 (a CDP protocol error) |
//! | `Context`, `Module`, `Script` | `PopFuse(DebuggerBindingWrite)`, `WriteBinding` | the same |
//! | an object scope (`Global`, `With`) | refused: ObjectScope (-32603) | the same |
//!
//! M for the object scope row: node 24.22.1 answers -32603 to a write to a `with` object's
//! property and to a global property, and both values stay; V8 `src/debug/debug-scopes.cc`
//! `ScopeIterator::SetVariableValue` returns false for both scope types.
//!
//! # Decisions
//!
//! Marks: M = read in a file or seen in a node run, D = derived, G = guess. "V8" is the local
//! clone at 932ddd7ca4, `src/inspector/v8-debugger-agent-impl.cc` ("agent" below).
//!
//! | ID | Decision | Mark and reason |
//! |---|---|---|
//! | S1 | Sans-IO: requests and events in, replies, effects and refusals out. No engine type, no thread, no clock | D: C2-a is off the switch list with no engine hook; C2-b runs the effects, W9 maps CDP. Each transition is a unit test |
//! | S2 | Attach pops `InspectorSession`, every time. A second pop is a no-op in the registry (a pop is one-way) | M: H24 Decision ("Session connect pops the InspectorSession fuse"); H31 (one-way pops); fuse index 9 (`crates/ep9_vm/src/fuse.rs`, tested) |
//! | S3 | A breakpoint key is a script id (`Debugger.setBreakpoint`) or an exact URL (`Debugger.setBreakpointByUrl`) plus a position. Two breakpoints with one key and one position are refused, whatever their conditions | M: agent `generateBreakpointId` (type, selector, line, column; no condition) and the two "already exists" checks; seen in node 24.22.1 |
//! | S4 | Positions are CDP positions: 0-based line, 0-based UTF-16 column. The engine resolves a position to a function and a statement offset (H24 R5) when it runs `Arm` | D: the model has no source text; H24 R5 computes line and column only when asked |
//! | S5 | `Arm` makes the function's code set hold a breakpoint, so `select()` picks the Interp debug copy; the last `Disarm` of a function drops it | M: H24-Q3 fill, doc 13 T11 (engine work, C2-b) |
//! | S6 | `Paused` with reason Breakpoint or DebuggerStatement, or with a hit, needs a T0 top frame: a BreakOnStart or Step pause with a hit stops at a breakpoint. A Step or BreakOnStart pause with no hit, PauseRequest and Exception pauses may stop in any tier | M: H24 Decision ("Breakpoints and `debugger` statements deopt to T0 before the pause"); D for a hit and for steps: a step ends at a one-shot breakpoint of a T0 frame, or, in a frame of T2 or AOT code that ran before the client came, at its next interrupt poll |
//! | S7 | A local or parameter write on a T2 or AOT frame is refused (FrameNotT0); a context, module or script binding write pops `DebuggerBindingWrite` first on every tier | M: H24 R3 and Decision; H31 fuse index 10 |
//! | S8 | Each evaluation (`Evaluate`, `EvaluateOnFrame`) pops `DebuggerBindingWrite` first. A breakpoint condition is an evaluation too: `SetBreakpoint` with a condition pops it before its first `Arm` (a pop is one-way, so a later `Arm` of that breakpoint by E1 needs no new pop). An evaluation can store to any binding in scope, and the model cannot see its stores. On a frame that is not T0 the evaluation gets read-only locals; a condition runs in the breakpoint's frame, a T0 frame (S5, S6) | D from H24 R3 ("first pops"): the pop comes before any store. M for conditions: node 24.22.1 runs a condition `(k = 42, false)` at each break: the captured local changes and no pause comes (V8 `Debug::CheckBreakPoint` evaluates it with side effects allowed). Cost: session-aware code loses PROVEN binding facts at the first evaluation or condition of a session (G: small, a debug run). A pop at the store itself is a C2-b choice |
//! | S9 | `Evaluate` while Running runs at the next interrupt poll (`AtInterruptPoll`); while Waiting or Paused it runs now. No domain needs to be on | M: H24 Decision ("every interrupt poll is a heap effect point"); R18 interrupt probe (no `Runtime.enable`, no `Debugger.enable`) |
//! | S10 | Refusal order and texts follow the agent: the domain check first where the agent has one (setBreakpoint, removeBreakpoint, pause, setVariableValue, setPauseOnExceptions), the pause check only for resume, the steps and evaluateOnCallFrame | M: agent guards (`enabled()`, `isPaused()`); node 24.22.1 replies. [`Refusal::cdp_error`] gives the code and text |
//! | S11 | Node's no-error cases stay no-error: `Pause` while paused, `RemoveBreakpoint` of an unknown id, `RunIfWaiting` when not waiting, `Enable` twice, `Disable` when off | M: node 24.22.1 replies; agent `pause()`, `removeBreakpoint` |
//! | S12 | `Disable(Debugger)` drops breakpoints, scripts, exception pauses and resumes a pause; the next `Enable` gets the scripts again by `ScriptParsed` | M: agent `disable()` clears `m_urlBreakpoints`, `m_scripts`, the exception state; node resumes on disable |
//! | S13 | Engine events are checked: a pause that nothing asked for (Step, PauseRequest, BreakOnStart, Exception with exception pauses off), a hit that the reason does not allow (the pause rule table), a hit breakpoint that is not armed in the top frame's script, a frame in an unknown script. A Step or BreakOnStart pause with a hit, and a pause while a step or the start is pending, are not bugs: they are node's `ambiguous` pauses | D: each is an engine bug that a CDP client would see as a wrong pause; the check makes C2-b tests fail early. M for the `ambiguous` pauses (the pause rule above) |
//! | S14 | One client per `Session`. Several clients (node allows them) are several `Session`s; the engine joins their breakpoints per function | D: H24 names no session count; out of scope for C2-a (route C2-MULTI) |
use std::collections::{BTreeMap, BTreeSet};

/// A script that the engine compiled (CDP `Runtime.ScriptId`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScriptId(pub u32);

/// A breakpoint of one session (CDP `Debugger.BreakpointId`). A session never reuses an id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BreakpointId(pub u32);

/// A source position: 0-based line, 0-based UTF-16 column (CDP; decision S4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    /// 0-based line.
    pub line: u32,
    /// 0-based UTF-16 column.
    pub column: u32,
}

/// Which scripts a breakpoint applies to (decision S3).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BreakpointKey {
    /// One script (`Debugger.setBreakpoint`).
    Script(ScriptId),
    /// Every script with this exact URL, also scripts parsed later (`Debugger.setBreakpointByUrl`).
    Url(String),
}

/// A breakpoint request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BreakpointSpec {
    /// The scripts.
    pub key: BreakpointKey,
    /// The position in each script.
    pub at: Position,
    /// A JS condition; the engine pauses only when it is truthy. Not part of the key (S3).
    pub condition: Option<String>,
}

/// A CDP domain that a client turns on and off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Domain {
    /// `Runtime`: console and execution-context events.
    Runtime,
    /// `Debugger`: scripts, breakpoints, pauses.
    Debugger,
}

/// Why the isolate paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseReason {
    /// The first statement after `RunIfWaiting` (`--inspect-brk`).
    BreakOnStart,
    /// An armed breakpoint (the pause names it in `hit`).
    Breakpoint,
    /// A `debugger` statement.
    DebuggerStatement,
    /// The end of a `Step`.
    Step,
    /// A `Pause` request, at the next interrupt poll.
    PauseRequest,
    /// A thrown exception, with exception pauses on.
    Exception,
    /// The same, and the exception rejects a promise.
    PromiseRejection,
}

impl PauseReason {
    /// The CDP `Debugger.paused` reason of a pause with this one reason (M: node 24.22.1 gives
    /// "Break on start", "other" for a breakpoint, a `debugger` statement and a pause request,
    /// "step" after a step). A pause can have two reasons (the pause rule of the module doc):
    /// [`Session::cdp_reason`] gives the reason of the current pause.
    pub const fn cdp(self) -> &'static str {
        match self {
            PauseReason::BreakOnStart => "Break on start",
            PauseReason::Breakpoint
            | PauseReason::DebuggerStatement
            | PauseReason::PauseRequest => "other",
            PauseReason::Step => "step",
            PauseReason::Exception => "exception",
            PauseReason::PromiseRejection => "promiseRejection",
        }
    }

    /// Whether a throw paused.
    pub const fn is_throw(self) -> bool {
        matches!(self, PauseReason::Exception | PauseReason::PromiseRejection)
    }
}

/// A step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// `Debugger.stepInto`: into a call, else as Over.
    Into,
    /// `Debugger.stepOver`: to the next statement of this frame or a caller.
    Over,
    /// `Debugger.stepOut`: to the caller.
    Out,
}

/// When exceptions pause (`Debugger.setPauseOnExceptions`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExceptionPauses {
    /// No exception pauses (the start value and the value after `Disable(Debugger)`).
    #[default]
    None,
    /// Caught exceptions only.
    Caught,
    /// Uncaught exceptions only.
    Uncaught,
    /// Every exception.
    All,
}

/// The code a frame runs (H24 R3: only T0 frames take local writes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// The interpreter, also its debug copy (H24-Q3).
    T0,
    /// JIT code (T1, T2).
    Jit,
    /// AOT unit code.
    Aot,
}

/// A scope of a paused frame (the CDP `Debugger.Scope` types that the engine can give).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeKind {
    /// The function's own scope.
    Local,
    /// A block scope.
    Block,
    /// A `catch` parameter scope.
    Catch,
    /// An outer function's scope.
    Closure,
    /// A `with` object (an object scope).
    With,
    /// The var scope of a sloppy direct `eval`.
    Eval,
    /// The top-level `let`, `const` and `class` bindings of scripts.
    Script,
    /// A module's scope.
    Module,
    /// The global object (an object scope).
    Global,
}

impl ScopeKind {
    /// The CDP `Debugger.Scope.type` string.
    pub const fn cdp(self) -> &'static str {
        match self {
            ScopeKind::Local => "local",
            ScopeKind::Block => "block",
            ScopeKind::Catch => "catch",
            ScopeKind::Closure => "closure",
            ScopeKind::With => "with",
            ScopeKind::Eval => "eval",
            ScopeKind::Script => "script",
            ScopeKind::Module => "module",
            ScopeKind::Global => "global",
        }
    }

    /// True for `Global` and `With`: the scope is an object, so any name is a property. A write
    /// to it is refused (R14, ObjectScope).
    pub const fn is_object(self) -> bool {
        matches!(self, ScopeKind::Global | ScopeKind::With)
    }
}

/// Where a binding lives (from the kept ScopeInfo, H24 R6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingHome {
    /// A parameter or a local in a frame register: writable on T0 frames only (H24 R3).
    Frame,
    /// A context slot (a captured local, a block, catch or eval binding in a context).
    Context,
    /// A module binding.
    Module,
    /// A script binding (top-level `let`, `const`, `class` of a script).
    Script,
}

/// A named binding of a scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    /// The name.
    pub name: String,
    /// Where it lives.
    pub home: BindingHome,
}

/// A scope of a paused frame, innermost first in [`Frame::scopes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    /// The kind.
    pub kind: ScopeKind,
    /// The bindings. Empty for an object scope (its names are properties).
    pub bindings: Vec<Binding>,
}

/// A frame of a pause, top first in [`Pause::frames`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The code the frame runs.
    pub tier: Tier,
    /// The script of the frame's function.
    pub script: ScriptId,
    /// The frame's current position.
    pub at: Position,
    /// The scope chain, innermost first.
    pub scopes: Vec<Scope>,
}

/// What the engine reports when the isolate pauses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pause {
    /// Why.
    pub reason: PauseReason,
    /// The JS frames, top first.
    pub frames: Vec<Frame>,
    /// The breakpoints hit, each armed in the top frame's script: 1 or more for Breakpoint; 0 or
    /// more for Step and BreakOnStart (the step or the start ends on a breakpoint); none for the
    /// other reasons (the pause rule of the module doc).
    pub hit: Vec<BreakpointId>,
}

impl Pause {
    /// True when the pause has a cause that CDP calls "other": a breakpoint hit, a `debugger`
    /// statement or a pause request.
    fn other_cause(&self) -> bool {
        matches!(
            self.reason,
            PauseReason::Breakpoint | PauseReason::DebuggerStatement | PauseReason::PauseRequest
        ) || !self.hit.is_empty()
    }
}

/// A fuse of the H31 static list that a session pops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fuse {
    /// Pops on session connect (H24 Decision).
    InspectorSession,
    /// Pops before a debugger write to a context, module or script binding (H24 Decision).
    DebuggerBindingWrite,
}

impl Fuse {
    /// The index in the static fuse list (`crates/ep9_vm/src/fuse.rs` `STATIC`, append-only by
    /// H31; `tests/session.rs` reads that file).
    pub const fn static_index(self) -> usize {
        match self {
            Fuse::InspectorSession => 9,
            Fuse::DebuggerBindingWrite => 10,
        }
    }

    /// The name in the static fuse list.
    pub const fn name(self) -> &'static str {
        match self {
            Fuse::InspectorSession => "InspectorSession",
            Fuse::DebuggerBindingWrite => "DebuggerBindingWrite",
        }
    }
}

/// When a global evaluation runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Now: the isolate is waiting or paused, so no JS runs.
    Now,
    /// At the next interrupt poll of the running JS (a loop back edge or a function entry).
    AtInterruptPoll,
}

/// What a frame evaluation may do to the frame's locals (H24 R3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locals {
    /// A T0 frame: locals can be read and written.
    ReadWrite,
    /// A T1, T2 or AOT frame: a write to a local is an error of the evaluation.
    ReadOnly,
}

/// Where an evaluation runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvalSite {
    /// The global scope (`Runtime.evaluate`).
    Global(When),
    /// A frame of the pause, by index from the top (`Debugger.evaluateOnCallFrame`).
    Frame {
        /// The frame index.
        frame: usize,
        /// The local access.
        locals: Locals,
    },
}

/// An action for the engine (C2-b). The engine does the effects of one outcome in order, on
/// the isolate thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Pop a fuse (one-way; a second pop does nothing).
    PopFuse(Fuse),
    /// Start the script that waits for the debugger; pause at its first statement if asked.
    Start {
        /// Pause with reason BreakOnStart.
        break_on_start: bool,
    },
    /// Place a breakpoint in a script (decisions S4, S5).
    Arm {
        /// The breakpoint.
        id: BreakpointId,
        /// The script.
        script: ScriptId,
        /// The position.
        at: Position,
        /// The condition. The engine evaluates it in the breakpoint's frame (T0) each time the
        /// break is reached, and pauses when it is truthy. It is an evaluation (S8): R7 gave
        /// `PopFuse(DebuggerBindingWrite)` before the first `Arm` with it.
        condition: Option<String>,
    },
    /// Remove a breakpoint from a script.
    Disarm {
        /// The breakpoint.
        id: BreakpointId,
        /// The script.
        script: ScriptId,
    },
    /// Pause at the next interrupt poll or statement.
    RequestPause,
    /// Leave the pause.
    Resume,
    /// Leave the pause and pause again at the end of the step.
    Step(StepKind),
    /// Read the bindings of a scope of a paused frame.
    ReadScope {
        /// The frame index.
        frame: usize,
        /// The scope index.
        scope: usize,
    },
    /// Write a binding (the value comes with the request to the CDP server).
    WriteBinding {
        /// The frame index.
        frame: usize,
        /// The scope index.
        scope: usize,
        /// The name.
        name: String,
    },
    /// Evaluate an expression (the text comes with the request to the CDP server).
    Evaluate(EvalSite),
}

/// A client request (one CDP command; the CDP server keeps the values and texts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// The client connects.
    Attach,
    /// The client disconnects.
    Detach,
    /// `Runtime.enable`, `Debugger.enable`.
    Enable(Domain),
    /// `Runtime.disable`, `Debugger.disable`.
    Disable(Domain),
    /// `Runtime.runIfWaitingForDebugger`.
    RunIfWaiting,
    /// `Debugger.setBreakpoint`, `Debugger.setBreakpointByUrl`.
    SetBreakpoint(BreakpointSpec),
    /// `Debugger.removeBreakpoint`.
    RemoveBreakpoint(BreakpointId),
    /// `Debugger.pause`.
    Pause,
    /// `Debugger.resume`.
    Resume,
    /// `Debugger.stepInto`, `stepOver`, `stepOut`.
    Step(StepKind),
    /// `Debugger.setPauseOnExceptions`.
    PauseOnExceptions(ExceptionPauses),
    /// A scope read of a paused frame (`Runtime.getProperties` on a scope object).
    ReadScope {
        /// The frame index, 0 = top.
        frame: usize,
        /// The scope index in the frame's chain, 0 = innermost.
        scope: usize,
    },
    /// `Debugger.setVariableValue`.
    SetVariable {
        /// The frame index, 0 = top.
        frame: usize,
        /// The scope index, 0 = innermost.
        scope: usize,
        /// The binding name.
        name: String,
    },
    /// `Debugger.evaluateOnCallFrame`.
    EvaluateOnFrame {
        /// The frame index, 0 = top.
        frame: usize,
    },
    /// `Runtime.evaluate`.
    Evaluate,
}

/// An engine report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The engine compiled a script (CDP `Debugger.scriptParsed`).
    ScriptParsed {
        /// The id.
        id: ScriptId,
        /// The URL (may be empty).
        url: String,
    },
    /// The isolate paused (CDP `Debugger.paused`).
    Paused(Pause),
}

/// The reply value of a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// Done; nothing to return.
    Done,
    /// The id of a new breakpoint.
    Breakpoint(BreakpointId),
}

/// The result of an accepted request or event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// The reply (events: always `Done`).
    pub reply: Reply,
    /// The effects, in order.
    pub effects: Vec<Effect>,
}

/// Why a request or an event is refused. The state does not change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No client is attached.
    NotAttached,
    /// A client is attached.
    AlreadyAttached,
    /// The Debugger domain is off.
    DebuggerNotEnabled,
    /// The request needs a pause.
    NotPaused,
    /// The key and position of a breakpoint of this session (S3).
    DuplicateBreakpoint,
    /// A script id that no `ScriptParsed` named.
    UnknownScript(ScriptId),
    /// No frame with this index in the pause.
    UnknownFrame(usize),
    /// No scope with this index in the frame.
    UnknownScope(usize),
    /// A write to an object scope (`Global`, `With`): V8 refuses it (the write rule of the
    /// module doc).
    ObjectScope(ScopeKind),
    /// No binding with this name in the scope.
    UnknownVariable,
    /// A local or parameter write on a frame that does not run in T0 (H24 R3).
    FrameNotT0(Tier),
    /// (Event) `ScriptParsed` with a known id.
    DuplicateScript(ScriptId),
    /// (Event) `Paused` before `RunIfWaiting`.
    NotStarted,
    /// (Event) `Paused` while paused.
    AlreadyPaused,
    /// (Event) `Paused` with no frame.
    NoFrames,
    /// (Event) a pause that nothing asked for (S13).
    Unrequested(PauseReason),
    /// (Event) reason Breakpoint with no hit, or a DebuggerStatement, PauseRequest or Exception
    /// pause with a hit (the pause rule of the module doc).
    HitMismatch,
    /// (Event) a hit breakpoint that is not armed in the top frame's script.
    UnknownBreakpoint(BreakpointId),
    /// (Event) a Breakpoint or DebuggerStatement pause, or a pause with a hit, whose top frame is
    /// not T0 (S6).
    TopFrameNotT0(Tier),
}

impl Refusal {
    /// The CDP error code and message (decision S10). The texts of the V8 agent where it has
    /// one (M); ep9 texts for the H24 refusal and the engine-event refusals (an engine event that
    /// is refused is an internal error for the client).
    pub const fn cdp_error(&self) -> (i32, &'static str) {
        const SERVER: i32 = -32000;
        const INTERNAL: i32 = -32603;
        match self {
            Refusal::NotAttached => (SERVER, "No inspector session is attached."),
            Refusal::AlreadyAttached => (SERVER, "An inspector session is already attached."),
            Refusal::DebuggerNotEnabled => (SERVER, "Debugger agent is not enabled"),
            Refusal::NotPaused => (SERVER, "Can only perform operation while paused."),
            Refusal::DuplicateBreakpoint => {
                (SERVER, "Breakpoint at specified location already exists.")
            }
            Refusal::UnknownScript(_) => (SERVER, "Could not resolve breakpoint"),
            Refusal::UnknownFrame(_) => (SERVER, "Could not find call frame with given id"),
            Refusal::UnknownScope(_) => (SERVER, "Could not find scope with given number"),
            Refusal::ObjectScope(_) | Refusal::UnknownVariable => (INTERNAL, "Internal error"),
            Refusal::FrameNotT0(_) => (
                SERVER,
                "Can only write a local or parameter of an interpreter frame.",
            ),
            Refusal::DuplicateScript(_)
            | Refusal::NotStarted
            | Refusal::AlreadyPaused
            | Refusal::NoFrames
            | Refusal::Unrequested(_)
            | Refusal::HitMismatch
            | Refusal::UnknownBreakpoint(_)
            | Refusal::TopFrameNotT0(_) => (INTERNAL, "Internal error"),
        }
    }
}

/// How the isolate starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// It waits for `RunIfWaiting` (node `--inspect-brk`).
    Waiting,
    /// It runs (node `--inspect`).
    Running,
}

/// The observable state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// No client.
    Detached,
    /// A client; the script waits for `RunIfWaiting`.
    Waiting,
    /// A client; JS runs (or the isolate is idle between tasks).
    Running,
    /// A client; the isolate is paused.
    Paused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Run {
    Waiting,
    Running,
    /// The pause and its lead: Step or BreakOnStart when a step or the start was pending at the
    /// pause (the pause rule of the module doc).
    Paused(Pause, Option<PauseReason>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Breakpoint {
    spec: BreakpointSpec,
    armed: BTreeSet<ScriptId>,
}

/// One client's debug session (see the module doc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    attached: bool,
    run: Run,
    runtime: bool,
    debugger: bool,
    exceptions: ExceptionPauses,
    scripts: BTreeMap<ScriptId, String>,
    breakpoints: BTreeMap<BreakpointId, Breakpoint>,
    next_breakpoint: u32,
    pending_pause: bool,
    pending_step: Option<StepKind>,
    pending_start: bool,
}

fn done(effects: Vec<Effect>) -> Result<Outcome, Refusal> {
    Ok(Outcome {
        reply: Reply::Done,
        effects,
    })
}

impl Session {
    /// A session with no client; the isolate starts as `start` says.
    pub fn new(start: Start) -> Session {
        Session {
            attached: false,
            run: match start {
                Start::Waiting => Run::Waiting,
                Start::Running => Run::Running,
            },
            runtime: false,
            debugger: false,
            exceptions: ExceptionPauses::None,
            scripts: BTreeMap::new(),
            breakpoints: BTreeMap::new(),
            next_breakpoint: 1,
            pending_pause: false,
            pending_step: None,
            pending_start: false,
        }
    }

    /// The observable state.
    pub fn state(&self) -> State {
        match (&self.run, self.attached) {
            (_, false) => State::Detached,
            (Run::Waiting, true) => State::Waiting,
            (Run::Running, true) => State::Running,
            (Run::Paused(..), true) => State::Paused,
        }
    }

    /// Whether the script waits for `RunIfWaiting`, with a client or without.
    pub fn waits(&self) -> bool {
        self.run == Run::Waiting
    }

    /// The program starts now, some time after `RunIfWaiting`, or its first statement did not run yet:
    /// whether it pauses there. It does when the Debugger domain is on now, as in node: a client can have turned it
    /// off or on since the request.
    pub fn starts(&mut self) -> bool {
        self.pending_start = self.attached && self.debugger;
        self.pending_start
    }

    /// Whether a domain is on.
    pub fn enabled(&self, d: Domain) -> bool {
        match d {
            Domain::Runtime => self.runtime,
            Domain::Debugger => self.debugger,
        }
    }

    /// The exception pause mode.
    pub fn exception_pauses(&self) -> ExceptionPauses {
        self.exceptions
    }

    /// The current pause.
    pub fn pause(&self) -> Option<&Pause> {
        match &self.run {
            Run::Paused(p, _) => Some(p),
            _ => None,
        }
    }

    /// The CDP `Debugger.paused` reason of the current pause (the pause rule of the module doc):
    /// "ambiguous" when a pending step or start leads it and it has another cause (a hit, a
    /// `debugger` statement, a pause request), else [`PauseReason::cdp`]. None when not paused.
    pub fn cdp_reason(&self) -> Option<&'static str> {
        match &self.run {
            Run::Paused(p, Some(_)) if p.other_cause() => Some("ambiguous"),
            Run::Paused(p, _) => Some(p.reason.cdp()),
            _ => None,
        }
    }

    /// The CDP `data.reasons` list of an "ambiguous" pause, in V8 order: the step or the start,
    /// then "other" (M: node 24.22.1). Empty for other pauses and when not paused.
    pub fn cdp_reasons(&self) -> &'static [&'static str] {
        match &self.run {
            Run::Paused(p, Some(PauseReason::Step)) if p.other_cause() => &["step", "other"],
            Run::Paused(p, Some(PauseReason::BreakOnStart)) if p.other_cause() => {
                &["Break on start", "other"]
            }
            _ => &[],
        }
    }

    /// The URL of a known script.
    pub fn script(&self, id: ScriptId) -> Option<&str> {
        self.scripts.get(&id).map(String::as_str)
    }

    /// The breakpoints in id order: id, spec and the scripts where it is armed.
    pub fn breakpoints(
        &self,
    ) -> impl Iterator<Item = (BreakpointId, &BreakpointSpec, &BTreeSet<ScriptId>)> {
        self.breakpoints
            .iter()
            .map(|(id, b)| (*id, &b.spec, &b.armed))
    }

    /// Applies a client request.
    pub fn request(&mut self, r: Request) -> Result<Outcome, Refusal> {
        match r {
            Request::Attach if self.attached => Err(Refusal::AlreadyAttached),
            Request::Attach => {
                self.attached = true;
                done(vec![Effect::PopFuse(Fuse::InspectorSession)])
            }
            _ if !self.attached => Err(Refusal::NotAttached),
            Request::Detach => {
                let effects = self.drop_debugger_state();
                self.attached = false;
                self.runtime = false;
                done(effects)
            }
            Request::Enable(d) => {
                match d {
                    Domain::Runtime => self.runtime = true,
                    Domain::Debugger => self.debugger = true,
                }
                done(vec![])
            }
            Request::Disable(Domain::Runtime) => {
                self.runtime = false;
                done(vec![])
            }
            Request::Disable(Domain::Debugger) => done(self.drop_debugger_state()),
            Request::RunIfWaiting => {
                if self.run != Run::Waiting {
                    return done(vec![]);
                }
                self.run = Run::Running;
                self.pending_start = self.debugger;
                done(vec![Effect::Start {
                    break_on_start: self.debugger,
                }])
            }
            Request::SetBreakpoint(spec) => self.set_breakpoint(spec),
            Request::RemoveBreakpoint(id) => {
                self.need_debugger()?;
                let Some(b) = self.breakpoints.remove(&id) else {
                    return done(vec![]);
                };
                done(
                    b.armed
                        .iter()
                        .map(|&script| Effect::Disarm { id, script })
                        .collect(),
                )
            }
            Request::Pause => {
                self.need_debugger()?;
                if matches!(self.run, Run::Paused(..)) || self.pending_pause {
                    return done(vec![]);
                }
                self.pending_pause = true;
                done(vec![Effect::RequestPause])
            }
            Request::Resume => {
                self.need_pause()?;
                self.run = Run::Running;
                done(vec![Effect::Resume])
            }
            Request::Step(k) => {
                self.need_pause()?;
                self.run = Run::Running;
                self.pending_step = Some(k);
                done(vec![Effect::Step(k)])
            }
            Request::PauseOnExceptions(m) => {
                self.need_debugger()?;
                self.exceptions = m;
                done(vec![])
            }
            Request::ReadScope { frame, scope } => {
                let p = self.need_pause()?;
                scope_of(p, frame, scope)?;
                done(vec![Effect::ReadScope { frame, scope }])
            }
            Request::SetVariable { frame, scope, name } => {
                self.need_debugger()?;
                let p = self.need_pause()?;
                let (f, s) = scope_of(p, frame, scope)?;
                if s.kind.is_object() {
                    return Err(Refusal::ObjectScope(s.kind));
                }
                let b = s
                    .bindings
                    .iter()
                    .find(|b| b.name == name)
                    .ok_or(Refusal::UnknownVariable)?;
                let mut effects = Vec::new();
                match b.home {
                    BindingHome::Frame if f.tier != Tier::T0 => {
                        return Err(Refusal::FrameNotT0(f.tier));
                    }
                    BindingHome::Frame => {}
                    BindingHome::Context | BindingHome::Module | BindingHome::Script => {
                        effects.push(Effect::PopFuse(Fuse::DebuggerBindingWrite));
                    }
                }
                effects.push(Effect::WriteBinding { frame, scope, name });
                done(effects)
            }
            Request::EvaluateOnFrame { frame } => {
                let p = self.need_pause()?;
                let f = p.frames.get(frame).ok_or(Refusal::UnknownFrame(frame))?;
                let locals = if f.tier == Tier::T0 {
                    Locals::ReadWrite
                } else {
                    Locals::ReadOnly
                };
                done(vec![
                    Effect::PopFuse(Fuse::DebuggerBindingWrite),
                    Effect::Evaluate(EvalSite::Frame { frame, locals }),
                ])
            }
            Request::Evaluate => {
                let when = if self.run == Run::Running {
                    When::AtInterruptPoll
                } else {
                    When::Now
                };
                done(vec![
                    Effect::PopFuse(Fuse::DebuggerBindingWrite),
                    Effect::Evaluate(EvalSite::Global(when)),
                ])
            }
        }
    }

    /// Applies an engine report.
    pub fn event(&mut self, e: Event) -> Result<Outcome, Refusal> {
        if !self.attached {
            return Err(Refusal::NotAttached);
        }
        self.need_debugger()?;
        match e {
            Event::ScriptParsed { id, url } => {
                if self.scripts.contains_key(&id) {
                    return Err(Refusal::DuplicateScript(id));
                }
                let mut effects = Vec::new();
                for (&bid, b) in &mut self.breakpoints {
                    if matches!(&b.spec.key, BreakpointKey::Url(u) if *u == url) {
                        b.armed.insert(id);
                        effects.push(Effect::Arm {
                            id: bid,
                            script: id,
                            at: b.spec.at,
                            condition: b.spec.condition.clone(),
                        });
                    }
                }
                self.scripts.insert(id, url);
                done(effects)
            }
            Event::Paused(p) => {
                self.check_pause(&p)?;
                let lead = self.lead(p.reason);
                // An exception pause keeps a pending step and the pending start (the pause rule).
                if !p.reason.is_throw() {
                    self.pending_step = None;
                    self.pending_start = false;
                }
                self.run = Run::Paused(p, lead);
                self.pending_pause = false;
                done(vec![])
            }
        }
    }

    fn need_debugger(&self) -> Result<(), Refusal> {
        if self.debugger {
            Ok(())
        } else {
            Err(Refusal::DebuggerNotEnabled)
        }
    }

    fn need_pause(&self) -> Result<&Pause, Refusal> {
        self.pause().ok_or(Refusal::NotPaused)
    }

    /// R2 and R5: drop the breakpoints, scripts and pending requests; leave a pause.
    fn drop_debugger_state(&mut self) -> Vec<Effect> {
        let mut effects: Vec<Effect> = Vec::new();
        for (&id, b) in &self.breakpoints {
            effects.extend(b.armed.iter().map(|&script| Effect::Disarm { id, script }));
        }
        if matches!(self.run, Run::Paused(..)) {
            self.run = Run::Running;
            effects.push(Effect::Resume);
        }
        self.breakpoints.clear();
        self.scripts.clear();
        self.debugger = false;
        self.exceptions = ExceptionPauses::None;
        self.pending_pause = false;
        self.pending_step = None;
        self.pending_start = false;
        effects
    }

    fn set_breakpoint(&mut self, spec: BreakpointSpec) -> Result<Outcome, Refusal> {
        self.need_debugger()?;
        if self
            .breakpoints
            .values()
            .any(|b| b.spec.key == spec.key && b.spec.at == spec.at)
        {
            return Err(Refusal::DuplicateBreakpoint);
        }
        let armed: BTreeSet<ScriptId> = match &spec.key {
            BreakpointKey::Script(id) => {
                if !self.scripts.contains_key(id) {
                    return Err(Refusal::UnknownScript(*id));
                }
                BTreeSet::from([*id])
            }
            BreakpointKey::Url(url) => self
                .scripts
                .iter()
                .filter(|(_, u)| *u == url)
                .map(|(id, _)| *id)
                .collect(),
        };
        let id = BreakpointId(self.next_breakpoint);
        self.next_breakpoint += 1;
        // A condition is an evaluation that can store to a binding (S8): the pop comes first.
        let mut effects = Vec::new();
        if spec.condition.is_some() {
            effects.push(Effect::PopFuse(Fuse::DebuggerBindingWrite));
        }
        effects.extend(armed.iter().map(|&script| Effect::Arm {
            id,
            script,
            at: spec.at,
            condition: spec.condition.clone(),
        }));
        self.breakpoints.insert(id, Breakpoint { spec, armed });
        Ok(Outcome {
            reply: Reply::Breakpoint(id),
            effects,
        })
    }

    /// E2 checks, in the order of the module doc table.
    fn check_pause(&self, p: &Pause) -> Result<(), Refusal> {
        match self.run {
            Run::Waiting => return Err(Refusal::NotStarted),
            Run::Paused(..) => return Err(Refusal::AlreadyPaused),
            Run::Running => {}
        }
        let top = p.frames.first().ok_or(Refusal::NoFrames)?;
        if let Some(f) = p
            .frames
            .iter()
            .find(|f| !self.scripts.contains_key(&f.script))
        {
            return Err(Refusal::UnknownScript(f.script));
        }
        let asked = match p.reason {
            PauseReason::BreakOnStart => self.pending_start,
            PauseReason::Step => self.pending_step.is_some(),
            PauseReason::PauseRequest => self.pending_pause,
            PauseReason::Exception | PauseReason::PromiseRejection => {
                self.exceptions != ExceptionPauses::None
            }
            PauseReason::Breakpoint | PauseReason::DebuggerStatement => true,
        };
        if !asked {
            return Err(Refusal::Unrequested(p.reason));
        }
        let hit_allowed = match p.reason {
            PauseReason::Breakpoint => !p.hit.is_empty(),
            PauseReason::Step | PauseReason::BreakOnStart => true,
            PauseReason::DebuggerStatement
            | PauseReason::PauseRequest
            | PauseReason::Exception
            | PauseReason::PromiseRejection => p.hit.is_empty(),
        };
        if !hit_allowed {
            return Err(Refusal::HitMismatch);
        }
        if let Some(&id) = p.hit.iter().find(|&&id| {
            !self
                .breakpoints
                .get(&id)
                .is_some_and(|b| b.armed.contains(&top.script))
        }) {
            return Err(Refusal::UnknownBreakpoint(id));
        }
        let needs_t0 = matches!(
            p.reason,
            PauseReason::Breakpoint | PauseReason::DebuggerStatement
        ) || !p.hit.is_empty();
        if needs_t0 && top.tier != Tier::T0 {
            return Err(Refusal::TopFrameNotT0(top.tier));
        }
        Ok(())
    }

    /// The lead of a pause with this reason (the pause rule of the module doc): a pending step
    /// leads every pause but an exception pause (it stays pending there); the pending start
    /// leads a BreakOnStart, Breakpoint or DebuggerStatement pause.
    fn lead(&self, reason: PauseReason) -> Option<PauseReason> {
        match reason {
            PauseReason::Exception | PauseReason::PromiseRejection => None,
            _ if self.pending_step.is_some() => Some(PauseReason::Step),
            PauseReason::BreakOnStart
            | PauseReason::Breakpoint
            | PauseReason::DebuggerStatement
                if self.pending_start =>
            {
                Some(PauseReason::BreakOnStart)
            }
            _ => None,
        }
    }
}

/// The frame and scope of a pause, or the refusal for a bad index.
fn scope_of(p: &Pause, frame: usize, scope: usize) -> Result<(&Frame, &Scope), Refusal> {
    let f = p.frames.get(frame).ok_or(Refusal::UnknownFrame(frame))?;
    let s = f.scopes.get(scope).ok_or(Refusal::UnknownScope(scope))?;
    Ok((f, s))
}

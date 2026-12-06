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
//! | R6 | `RunIfWaiting` | Waiting | Running | `Start { break_on_start: Debugger on }` (Running, Paused: none) | NotAttached |
//! | R7 | `SetBreakpoint` | any | same | `Arm` for each known script that the key names | NotAttached, DebuggerNotEnabled, DuplicateBreakpoint, UnknownScript |
//! | R8 | `RemoveBreakpoint` | any | same | `Disarm` for each armed script (unknown id: none) | NotAttached, DebuggerNotEnabled |
//! | R9 | `Pause` | Waiting, Running | same | `RequestPause` (none when one is pending; Paused: none) | NotAttached, DebuggerNotEnabled |
//! | R10 | `Resume` | Paused | Running | `Resume` | NotAttached, NotPaused |
//! | R11 | `Step(k)` | Paused | Running | `Step(k)` | NotAttached, NotPaused |
//! | R12 | `PauseOnExceptions(m)` | any | same | none | NotAttached, DebuggerNotEnabled |
//! | R13 | `ReadScope` | Paused | same | `ReadScope` | NotAttached, NotPaused, UnknownFrame, UnknownScope |
//! | R14 | `SetVariable` | Paused | same | the write rule below | NotAttached, DebuggerNotEnabled, NotPaused, UnknownFrame, UnknownScope, UnknownVariable, FrameNotT0 |
//! | R15 | `EvaluateOnFrame` | Paused | same | `PopFuse(DebuggerBindingWrite)`, `Evaluate { Frame, locals }` | NotAttached, NotPaused, UnknownFrame |
//! | R16 | `Evaluate` | any | same | `PopFuse(DebuggerBindingWrite)`, `Evaluate { Global(Now) }` (Running: `AtInterruptPoll`) | NotAttached |
//!
//! Events from the engine:
//!
//! | ID | Event | From | To | Effects | Refusals, checked in this order |
//! |---|---|---|---|---|---|
//! | E1 | `ScriptParsed` | any | same | `Arm` for each URL breakpoint with this URL | NotAttached, DebuggerNotEnabled, DuplicateScript |
//! | E2 | `Paused` | Running | Paused; the pending pause, step and start dropped | none | NotAttached, DebuggerNotEnabled, NotStarted (Waiting), AlreadyPaused, NoFrames, UnknownScript, Unrequested, HitMismatch, UnknownBreakpoint, TopFrameNotT0 |
//!
//! The pause rule (E2; [`Pause::cdp_reason`]). Each hit must be armed in the top frame's script
//! (else UnknownBreakpoint); a pause with a hit needs a T0 top frame (S6):
//!
//! | Reason | Hits | CDP `reason` | CDP `data.reasons` |
//! |---|---|---|---|
//! | `Breakpoint` | 1 or more (none: HitMismatch) | `other` | none |
//! | `Step`, `BreakOnStart` | none | `step`, `Break on start` | none |
//! | `Step`, `BreakOnStart` | 1 or more: the step or the start ends on a breakpoint | `ambiguous` | `step` or `Break on start`, then `other` |
//! | `DebuggerStatement`, `PauseRequest` | none (else HitMismatch) | `other` | none |
//! | `Exception` | none (else HitMismatch) | `exception` | none |
//!
//! M: node 24.22.1 gives `ambiguous` with the hit when stepOver, stepInto or the start stops on
//! a breakpoint; the agent `didPause` keeps one reason per cause and says `ambiguous` for more
//! than one. A break at a breakpoint while a step runs is a Step pause, also in a deeper frame
//! (M: node; V8 `src/debug/debug.cc` `OnDebugBreak` adds the step reason to any break while a
//! step is set). The model does not check that the engine reports it so (C2-b). Not in the
//! model: a step or the start that ends on a `debugger` statement is also `ambiguous` in node,
//! with no hit (M); a pause with one reason and no hit cannot say it (C2-b).
//!
//! The write rule (R14; H24 Decision and R3). The binding comes from the frame's kept scope
//! (H24 R6), named by `scope` and `name`:
//!
//! | Binding home | T0 frame | T1, T2 or AOT frame |
//! |---|---|---|
//! | `Frame` (a parameter or a register local) | `WriteBinding` | refused: FrameNotT0 (a CDP protocol error) |
//! | `Context`, `Module`, `Script` | `PopFuse(DebuggerBindingWrite)`, `WriteBinding` | the same |
//! | an object scope (`Global`, `With`): any name is a property | `WriteBinding` | the same |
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
//! | S6 | `Paused` with reason Breakpoint, DebuggerStatement or Step, or with a hit, needs a T0 top frame. A step is a one-shot breakpoint, so the H24 rule covers it; a BreakOnStart pause with a hit stops at a breakpoint. BreakOnStart with no hit, PauseRequest and Exception pauses may stop in any tier | M: H24 Decision ("Breakpoints and `debugger` statements deopt to T0 before the pause"); D for steps (V8 steps flood the function with one-shot breaks) and for a hit |
//! | S7 | A local or parameter write on a T1, T2 or AOT frame is refused (FrameNotT0); a context, module or script binding write pops `DebuggerBindingWrite` first on every tier | M: H24 R3 and Decision; H31 fuse index 10 |
//! | S8 | Each evaluation (`Evaluate`, `EvaluateOnFrame`) pops `DebuggerBindingWrite` first. An evaluation can store to any binding in scope, and the model cannot see its stores. On a frame that is not T0 the evaluation gets read-only locals | D from H24 R3 ("first pops"): the pop comes before any store. Cost: session-aware code loses PROVEN binding facts at the first evaluation of a session (G: small, a debug run). A pop at the store itself is a C2-b choice |
//! | S9 | `Evaluate` while Running runs at the next interrupt poll (`AtInterruptPoll`); while Waiting or Paused it runs now. No domain needs to be on | M: H24 Decision ("every interrupt poll is a heap effect point"); R18 interrupt probe (no `Runtime.enable`, no `Debugger.enable`) |
//! | S10 | Refusal order and texts follow the agent: the domain check first where the agent has one (setBreakpoint, removeBreakpoint, pause, setVariableValue, setPauseOnExceptions), the pause check only for resume, the steps and evaluateOnCallFrame | M: agent guards (`enabled()`, `isPaused()`); node 24.22.1 replies. [`Refusal::cdp_error`] gives the code and text |
//! | S11 | Node's no-error cases stay no-error: `Pause` while paused, `RemoveBreakpoint` of an unknown id, `RunIfWaiting` when not waiting, `Enable` twice, `Disable` when off | M: node 24.22.1 replies; agent `pause()`, `removeBreakpoint` |
//! | S12 | `Disable(Debugger)` drops breakpoints, scripts, exception pauses and resumes a pause; the next `Enable` gets the scripts again by `ScriptParsed` | M: agent `disable()` clears `m_urlBreakpoints`, `m_scripts`, the exception state; node resumes on disable |
//! | S13 | Engine events are checked: a pause that nothing asked for (Step, PauseRequest, BreakOnStart, Exception with exception pauses off), a hit that the reason does not allow (the pause rule table), a hit breakpoint that is not armed in the top frame's script, a frame in an unknown script. A Step or BreakOnStart pause with a hit is not a bug: it is node's `ambiguous` pause | D: each is an engine bug that a CDP client would see as a wrong pause; the check makes C2-b tests fail early. M for the `ambiguous` pause (the pause rule above) |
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
}

impl PauseReason {
    /// The CDP `Debugger.paused` reason of a pause with this one reason (M: node 24.22.1 gives
    /// "Break on start", "other" for a breakpoint, a `debugger` statement and a pause request,
    /// "step" after a step). A Step or BreakOnStart pause with a hit has two reasons:
    /// [`Pause::cdp_reason`] gives the reason of a pause.
    pub const fn cdp(self) -> &'static str {
        match self {
            PauseReason::BreakOnStart => "Break on start",
            PauseReason::Breakpoint
            | PauseReason::DebuggerStatement
            | PauseReason::PauseRequest => "other",
            PauseReason::Step => "step",
            PauseReason::Exception => "exception",
        }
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

    /// True for `Global` and `With`: the scope is an object, so any name is a property.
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
    /// True when the pause has two reasons: a Step or BreakOnStart pause with a hit.
    fn ambiguous(&self) -> bool {
        matches!(self.reason, PauseReason::Step | PauseReason::BreakOnStart) && !self.hit.is_empty()
    }

    /// The CDP `Debugger.paused` reason: "ambiguous" for a Step or BreakOnStart pause with a hit
    /// (M: node 24.22.1), else [`PauseReason::cdp`].
    pub fn cdp_reason(&self) -> &'static str {
        if self.ambiguous() {
            "ambiguous"
        } else {
            self.reason.cdp()
        }
    }

    /// The CDP `data.reasons` list of an "ambiguous" pause, in V8 order: the step or start
    /// reason, then "other" for the breakpoint (M: node 24.22.1). Empty for other pauses.
    pub fn cdp_reasons(&self) -> &'static [&'static str] {
        match self.reason {
            PauseReason::Step if self.ambiguous() => &["step", "other"],
            PauseReason::BreakOnStart if self.ambiguous() => &["Break on start", "other"],
            _ => &[],
        }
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
        /// The condition.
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
    /// (Event) a Breakpoint, DebuggerStatement or Step pause, or a pause with a hit, whose top
    /// frame is not T0 (S6).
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
            Refusal::UnknownVariable => (INTERNAL, "Internal error"),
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
    Paused(Pause),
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
            (Run::Paused(_), true) => State::Paused,
        }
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
            Run::Paused(p) => Some(p),
            _ => None,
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
                if matches!(self.run, Run::Paused(_)) || self.pending_pause {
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
                let mut effects = Vec::new();
                if !s.kind.is_object() {
                    let b = s
                        .bindings
                        .iter()
                        .find(|b| b.name == name)
                        .ok_or(Refusal::UnknownVariable)?;
                    match b.home {
                        BindingHome::Frame if f.tier != Tier::T0 => {
                            return Err(Refusal::FrameNotT0(f.tier));
                        }
                        BindingHome::Frame => {}
                        BindingHome::Context | BindingHome::Module | BindingHome::Script => {
                            effects.push(Effect::PopFuse(Fuse::DebuggerBindingWrite));
                        }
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
                self.run = Run::Paused(p);
                self.pending_pause = false;
                self.pending_step = None;
                self.pending_start = false;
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
        if matches!(self.run, Run::Paused(_)) {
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
        let effects = armed
            .iter()
            .map(|&script| Effect::Arm {
                id,
                script,
                at: spec.at,
                condition: spec.condition.clone(),
            })
            .collect();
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
            Run::Paused(_) => return Err(Refusal::AlreadyPaused),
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
            PauseReason::Exception => self.exceptions != ExceptionPauses::None,
            PauseReason::Breakpoint | PauseReason::DebuggerStatement => true,
        };
        if !asked {
            return Err(Refusal::Unrequested(p.reason));
        }
        let hit_allowed = match p.reason {
            PauseReason::Breakpoint => !p.hit.is_empty(),
            PauseReason::Step | PauseReason::BreakOnStart => true,
            PauseReason::DebuggerStatement | PauseReason::PauseRequest | PauseReason::Exception => {
                p.hit.is_empty()
            }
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
            PauseReason::Breakpoint | PauseReason::DebuggerStatement | PauseReason::Step
        ) || !p.hit.is_empty();
        if needs_t0 && top.tier != Tier::T0 {
            return Err(Refusal::TopFrameNotT0(top.tier));
        }
        Ok(())
    }
}

/// The frame and scope of a pause, or the refusal for a bad index.
fn scope_of(p: &Pause, frame: usize, scope: usize) -> Result<(&Frame, &Scope), Refusal> {
    let f = p.frames.get(frame).ok_or(Refusal::UnknownFrame(frame))?;
    let s = f.scopes.get(scope).ok_or(Refusal::UnknownScope(scope))?;
    Ok((f, s))
}

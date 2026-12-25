//! The protocol: texts of a client in, texts for it out.
//!
//! ```text
//! text --> Agent::message --> method --> session::Session (may it?) --> Engine (does it) --> reply, events
//! Engine --> Agent::{script_loaded, paused}, Events::{console, thrown, context_gone} --> events
//! ```
//!
//! [`Agent`] is for one client at a time and has no IO. The [`Engine`] owns the values of the program:
//! a value goes to the client as the `Runtime.RemoteObject` that the engine made of it.
//!
//! | Method | Notes |
//! |---|---|
//! | `Runtime.enable`, `disable`, `runIfWaitingForDebugger` | |
//! | `Runtime.evaluate`, `Debugger.evaluateOnCallFrame` | with `throwOnSideEffect` the answer is V8's `EvalError`, also for a text with no side effect; `awaitPromise` gives the promise |
//! | `Runtime.getProperties`, `releaseObject`, `releaseObjectGroup` | no getter and no proxy trap runs |
//! | `Debugger.enable`, `disable`, `pause`, `resume`, `stepInto`, `stepOver`, `stepOut` | |
//! | `Debugger.setBreakpoint`, `setBreakpointByUrl`, `removeBreakpoint`, `setBreakpointsActive`, `getPossibleBreakpoints` | by `url` only: `urlRegex` and `scriptHash` are an error |
//! | `Debugger.getScriptSource`, `setPauseOnExceptions`, `setVariableValue` | |
//! | `Debugger.setAsyncCallStackDepth`, `setBlackboxPatterns`, `Profiler.enable`, `Profiler.disable`, `Profiler.setSamplingInterval` | nothing happens: `node inspect` starts with them |
//! | every other one | error -32601 |

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::json::{self, Json};
use crate::session::{
    BreakpointId, BreakpointKey, BreakpointSpec, Domain, Effect, Event, ExceptionPauses, Frame,
    Outcome, Pause, PauseReason, Position, Refusal, Reply, Request, ScopeKind, ScriptId, Session,
    Start, State, StepKind,
};

/// The one execution context.
const CONTEXT: u32 = 1;

/// An error answer: a code of JSON-RPC and a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The code.
    pub code: i32,
    /// The text.
    pub message: String,
}

impl Failure {
    /// An error of the server (-32000).
    pub fn server(message: impl Into<String>) -> Failure {
        Failure {
            code: -32000,
            message: message.into(),
        }
    }

    fn parameter(name: &str) -> Failure {
        Failure {
            code: -32602,
            message: format!("Invalid parameters: {name}"),
        }
    }
}

impl From<Refusal> for Failure {
    fn from(r: Refusal) -> Failure {
        let (code, message) = r.cdp_error();
        Failure {
            code,
            message: message.to_owned(),
        }
    }
}

/// A script of the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    /// Its URL (empty for eval code).
    pub url: String,
    /// Module code.
    pub module: bool,
    /// The length of its text in UTF-16 code units.
    pub length: u32,
    /// Where it ends.
    pub end: Position,
}

/// What a break location is, as `Debugger.BreakLocation.type` says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocationKind {
    /// A statement: no type.
    Statement,
    /// `debuggerStatement`
    Debugger,
    /// `return`
    Return,
    /// `call`
    Call,
}

/// A frame of a pause.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameNote {
    /// The name of the function.
    pub function: String,
    /// Its start.
    pub start: Position,
    /// `this`, as a `Runtime.RemoteObject`.
    pub this: Json,
    /// The place, the tier and the scopes.
    pub frame: Frame,
    /// For each scope the name of its function and its range in the text, if it has them.
    pub ranges: Vec<(String, Option<(Position, Position)>)>,
}

/// The options of an evaluation that change its answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Evaluation {
    /// The text.
    pub expression: String,
    /// The group of the values of the answer.
    pub group: String,
    /// The value itself, not a handle.
    pub by_value: bool,
    /// With `Runtime.ObjectPreview`.
    pub preview: bool,
}

/// Which properties `Runtime.getProperties` gives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PropertyFilter {
    /// Not those of the prototypes.
    pub own: bool,
    /// Only accessors.
    pub accessors: bool,
    /// With `Runtime.ObjectPreview`.
    pub preview: bool,
}

/// The operations of the engine that run no code of the program.
pub trait Control {
    /// The number of scripts: their ids are 1 to this number.
    fn script_count(&self) -> u32;
    /// The script `id`, if there is one still.
    fn script(&self, id: u32) -> Option<Script>;
    /// Before a list of all scripts: eval code that can never run again is no script any more.
    fn forget_ended(&self);
    /// The text of the script `id`.
    fn source(&self, id: u32) -> Option<String>;
    /// Sets a breakpoint at the first location at or after `at`: its id in the engine and its
    /// place.
    fn arm(&self, script: u32, at: Position, condition: Option<&str>) -> Option<(u32, Position)>;
    /// Removes a breakpoint by its id in the engine.
    fn disarm(&self, id: u32);
    /// The break locations of a script in a range (`None`: to its end).
    fn locations(
        &self,
        script: u32,
        from: Position,
        to: Option<Position>,
    ) -> Vec<(Position, LocationKind)>;
    /// Whether breakpoints and `debugger` statements pause.
    fn set_active(&self, active: bool);
    /// Which throws pause ([`ExceptionPauses::Caught`] is as `All`).
    fn pause_on_throw(&self, mode: ExceptionPauses);
    /// Pauses as soon as it can.
    fn request_pause(&self);
    /// Pauses at the first statement of the program, which did not run yet.
    fn break_on_start(&self);
    /// Starts a session: the engine makes the program debuggable.
    fn connect(&self);
    /// Ends it: no breakpoint, no step.
    fn disconnect(&self);
}

/// The operations of the engine that need the program to stand still.
pub trait Engine: Control {
    /// Runs a text, in a frame of the pause or at the top level. The answer is that of the protocol:
    /// `result` and perhaps `exceptionDetails`.
    ///
    /// # Errors
    ///
    /// The value has no JSON (`by_value`).
    fn evaluate(&mut self, frame: Option<usize>, e: &Evaluation) -> Result<Json, Failure>;
    /// The answer of `Runtime.getProperties` for the object of a `Runtime.RemoteObjectId` that the
    /// engine gave.
    ///
    /// # Errors
    ///
    /// There is no such object.
    fn properties(&mut self, object: &str, which: PropertyFilter) -> Result<Json, Failure>;
    /// The answer of `Runtime.getProperties` for a scope.
    fn scope_properties(&mut self, frame: usize, scope: usize, which: PropertyFilter) -> Json;
    /// Stores a `Runtime.CallArgument` in a binding.
    ///
    /// # Errors
    ///
    /// The argument names no value, or the binding cannot be written.
    fn write(&mut self, frame: usize, scope: usize, name: &str, to: &Json) -> Result<(), Failure>;
    /// Lets go of an object.
    ///
    /// # Errors
    ///
    /// The id is not one of the engine.
    fn release(&mut self, object: &str) -> Result<(), Failure>;
    /// Lets go of every object of a group.
    fn release_group(&mut self, group: &str);
    /// Lets go of every object.
    fn release_all(&mut self);
    /// The frames of the pause, the innermost first.
    fn frames(&mut self) -> Vec<FrameNote>;
}

/// The group of the values of a `Debugger.paused` event: they live until the program goes on.
pub const PAUSE_GROUP: &str = "backtrace";

/// How the program goes on after a pause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoOn {
    /// Until the next pause.
    Resume,
    /// A step.
    Step(StepKind),
}

/// A breakpoint of the client in one script.
struct Armed {
    breakpoint: BreakpointId,
    /// Its id in the engine.
    engine: u32,
}

/// The events of the Runtime domain, for code that runs while the [`Agent`] serves a message: a
/// `console` call of an evaluated text.
#[derive(Clone)]
pub struct Events {
    id: String,
    /// The Runtime domain is on.
    on: Rc<Cell<bool>>,
    out: Rc<RefCell<Vec<String>>>,
}

/// The pause at the first statement of the program.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FirstPause {
    /// None is to come.
    None,
    /// `Runtime.runIfWaitingForDebugger` came, and the program did not start yet.
    Asked,
    /// The program started, and the engine pauses before its first statement runs.
    Armed,
}

/// The protocol state of one endpoint.
pub struct Agent {
    session: Session,
    name: String,
    id: String,
    armed: Vec<Armed>,
    /// The number of the pause, in the ids of its frames and scopes.
    pause: u32,
    go: Option<GoOn>,
    first_pause: FirstPause,
    /// `Debugger.disable` came while the first pause was to come ([`Agent::expects_enable`]).
    turned_off: bool,
    active: bool,
    /// It has the events and replies that wait to be sent.
    events: Events,
}

fn place(script: u32, at: Position) -> Json {
    Json::object([
        ("scriptId", Some(script.to_string().into())),
        ("lineNumber", Some(at.line.into())),
        ("columnNumber", Some(at.column.into())),
    ])
}

fn text<'a>(params: &'a Json, name: &str) -> Result<&'a str, Failure> {
    params
        .get(name)
        .and_then(Json::as_str)
        .ok_or_else(|| Failure::parameter(name))
}

/// An optional parameter of the type that `read` takes.
fn optional<'a, T>(
    params: &'a Json,
    name: &str,
    read: impl Fn(&'a Json) -> Option<T>,
) -> Result<Option<T>, Failure> {
    match params.get(name) {
        None => Ok(None),
        Some(v) => read(v).map(Some).ok_or_else(|| Failure::parameter(name)),
    }
}

fn flag(params: &Json, name: &str) -> Result<bool, Failure> {
    optional(params, name, Json::as_bool).map(Option::unwrap_or_default)
}

fn position(params: &Json) -> Result<Position, Failure> {
    let line = optional(params, "lineNumber", Json::as_index)?;
    Ok(Position {
        line: line.ok_or_else(|| Failure::parameter("lineNumber"))?,
        column: optional(params, "columnNumber", Json::as_index)?.unwrap_or(0),
    })
}

/// A `Debugger.Location`. A script id that is no number names no script: 0.
fn location(params: &Json, name: &str) -> Result<(u32, Position), Failure> {
    let l = params.get(name).ok_or_else(|| Failure::parameter(name))?;
    let script = text(l, "scriptId")?.parse().unwrap_or(0);
    Ok((script, position(l)?))
}

impl Agent {
    /// An agent with no client. `start`: whether the program waits for one. `name` and `id`: of the
    /// execution context.
    pub fn new(start: Start, name: &str, id: &str) -> Agent {
        Agent {
            session: Session::new(start),
            name: name.to_owned(),
            id: id.to_owned(),
            armed: Vec::new(),
            pause: 0,
            go: None,
            first_pause: FirstPause::None,
            turned_off: false,
            active: true,
            events: Events {
                id: id.to_owned(),
                on: Rc::default(),
                out: Rc::default(),
            },
        }
    }

    /// The events that need no agent, and all texts to send.
    pub fn events(&self) -> Events {
        self.events.clone()
    }

    /// Whether the program waits for `Runtime.runIfWaitingForDebugger`.
    pub fn is_waiting(&self) -> bool {
        self.session.waits()
    }

    /// Whether the program must pause at its first statement; asked once, before it starts.
    pub fn take_break_on_start(&mut self) -> bool {
        let pauses = self.first_pause == FirstPause::Asked && self.session.starts();
        self.first_pause = if pauses {
            FirstPause::Armed
        } else {
            FirstPause::None
        };
        pauses
    }

    /// Whether the client turned the Debugger domain off before the first statement ran. If it turns
    /// it on again at once, the first pause comes all the same, as in node; so the program waits a
    /// moment for that message.
    pub fn expects_enable(&self) -> bool {
        self.turned_off
    }

    /// The message did not come: the program starts with no pause.
    pub fn drop_first_pause(&mut self) {
        (self.first_pause, self.turned_off) = (FirstPause::None, false);
    }

    /// Whether a client is connected.
    pub fn is_attached(&self) -> bool {
        self.session.state() != State::Detached
    }

    /// A client came.
    pub fn attach(&mut self, engine: &dyn Control) {
        if self.session.request(Request::Attach).is_ok() {
            engine.connect();
            // Until `Debugger.enable`.
            engine.set_active(false);
        }
    }

    /// The client went.
    pub fn detach(&mut self, engine: &mut dyn Engine) {
        let was_paused = self.session.state() == State::Paused;
        if self.session.request(Request::Detach).is_err() {
            return;
        }
        if was_paused {
            self.go = Some(GoOn::Resume);
        }
        self.armed.clear();
        self.drop_first_pause();
        self.active = true;
        self.events.on.set(false);
        self.events.out.take();
        engine.disconnect();
        engine.release_all();
    }

    /// Answers a text of the client after the end of the program.
    pub fn refuse(&mut self, message: &str) {
        let id = json::parse(message).ok().and_then(|m| m.get("id").cloned());
        let gone = Failure::server("The program ended");
        self.events
            .push(&answer(id.unwrap_or(Json::Null), Err(gone)));
    }

    /// Serves a text of the client; the answer goes to [`Agent::events`].
    pub fn message(&mut self, engine: &mut dyn Engine, message: &str) {
        let bad = |code, message: String| Err(Failure { code, message });
        let reply = match json::parse(message) {
            Err(at) => answer(Json::Null, bad(-32700, format!("Bad JSON at byte {at}"))),
            Ok(m) => {
                let id = m.get("id").filter(|id| id.as_f64().is_some());
                match (id, m.get("method").and_then(Json::as_str)) {
                    (None, _) => answer(Json::Null, bad(-32600, "No number `id`".to_owned())),
                    (Some(id), None) => {
                        answer(id.clone(), bad(-32600, "No string `method`".to_owned()))
                    }
                    (Some(id), Some(method)) => {
                        let none = Json::Object(Vec::new());
                        let params = m.get("params").unwrap_or(&none);
                        answer(id.clone(), self.method(engine, method, params))
                    }
                }
            }
        };
        self.events.push(&reply);
        self.events.on.set(self.session.enabled(Domain::Runtime));
        // V8 says it after the answer.
        if self.go.is_some() && self.session.enabled(Domain::Debugger) {
            self.event("Debugger.resumed", Json::Object(Vec::new()));
        }
    }

    fn event(&mut self, method: &str, params: Json) {
        self.events.event(method, params);
    }

    fn method(
        &mut self,
        engine: &mut dyn Engine,
        method: &str,
        params: &Json,
    ) -> Result<Json, Failure> {
        let done = Json::Object(Vec::new());
        match method {
            "Runtime.enable" => {
                let first = !self.session.enabled(Domain::Runtime);
                self.session.request(Request::Enable(Domain::Runtime))?;
                if first {
                    self.context_created();
                }
            }
            "Runtime.disable" => {
                self.session.request(Request::Disable(Domain::Runtime))?;
            }
            "Runtime.runIfWaitingForDebugger" => {
                let r = self.session.request(Request::RunIfWaiting)?;
                if !r.effects.is_empty() {
                    self.first_pause = FirstPause::Asked;
                }
            }
            "Runtime.evaluate" => {
                self.session.request(Request::Evaluate)?;
                return self.evaluate(engine, None, params);
            }
            "Runtime.getProperties" => return self.properties(engine, params),
            "Runtime.releaseObject" => {
                let id = text(params, "objectId")?;
                if self.scope(id).is_none() {
                    engine.release(id)?;
                }
            }
            "Runtime.releaseObjectGroup" => {
                engine.release_group(text(params, "objectGroup")?);
            }

            "Debugger.enable" => {
                if !self.session.enabled(Domain::Debugger) {
                    self.session.request(Request::Enable(Domain::Debugger))?;
                    engine.set_active(self.active);
                    self.turned_off = false;
                    if self.first_pause == FirstPause::Armed && self.session.starts() {
                        engine.break_on_start();
                    }
                    engine.forget_ended();
                    for id in 1..=engine.script_count() {
                        self.script_loaded(engine, id);
                    }
                }
                return Ok(Json::object([(
                    "debuggerId",
                    Some(self.id.as_str().into()),
                )]));
            }
            "Debugger.disable" => {
                if self.session.enabled(Domain::Debugger) {
                    let r = self.session.request(Request::Disable(Domain::Debugger))?;
                    if r.effects.contains(&Effect::Resume) {
                        self.go = Some(GoOn::Resume);
                    }
                    self.armed.clear();
                    self.active = true;
                    self.turned_off = self.first_pause != FirstPause::None;
                    // This drops the breakpoints and a step. The objects stay: they are those of the
                    // Runtime domain (and of a pause, which `take_go` drops).
                    engine.disconnect();
                    engine.connect();
                    engine.set_active(false);
                }
            }
            "Debugger.setBreakpoint" => return self.set_breakpoint(engine, params),
            "Debugger.setBreakpointByUrl" => return self.set_breakpoint_by_url(engine, params),
            "Debugger.removeBreakpoint" => {
                let id = text(params, "breakpointId")?;
                // An id that is not ours is no error (S11).
                let id = BreakpointId(id.parse().unwrap_or(0));
                self.session.request(Request::RemoveBreakpoint(id))?;
                self.disarm(engine, id);
            }
            "Debugger.setBreakpointsActive" => {
                let active = params.get("active").and_then(Json::as_bool);
                let active = active.ok_or_else(|| Failure::parameter("active"))?;
                self.need_debugger()?;
                self.active = active;
                engine.set_active(active);
            }
            "Debugger.getPossibleBreakpoints" => return self.locations(engine, params),
            "Debugger.getScriptSource" => {
                self.need_debugger()?;
                let id = text(params, "scriptId")?;
                let source = id.parse().ok().and_then(|id| engine.source(id));
                let source =
                    source.ok_or_else(|| Failure::server(format!("No script for id: {id}")))?;
                return Ok(Json::object([("scriptSource", Some(source.into()))]));
            }
            "Debugger.pause" => {
                let r = self.session.request(Request::Pause)?;
                if r.effects.contains(&Effect::RequestPause) {
                    engine.request_pause();
                }
            }
            "Debugger.resume" => {
                self.session.request(Request::Resume)?;
                self.go = Some(GoOn::Resume);
            }
            "Debugger.stepInto" => self.step(StepKind::Into)?,
            "Debugger.stepOver" => self.step(StepKind::Over)?,
            "Debugger.stepOut" => self.step(StepKind::Out)?,
            "Debugger.setPauseOnExceptions" => {
                let state = text(params, "state")?;
                let mode = match state {
                    "none" => ExceptionPauses::None,
                    "caught" => ExceptionPauses::Caught,
                    "uncaught" => ExceptionPauses::Uncaught,
                    "all" => ExceptionPauses::All,
                    _ => {
                        return Err(Failure::server(format!(
                            "Unknown pause on exceptions mode: {state}"
                        )));
                    }
                };
                self.session.request(Request::PauseOnExceptions(mode))?;
                engine.pause_on_throw(mode);
            }
            "Debugger.evaluateOnCallFrame" => {
                self.need_pause()?;
                let frame = self.frame(text(params, "callFrameId")?)?;
                self.session.request(Request::EvaluateOnFrame { frame })?;
                return self.evaluate(engine, Some(frame), params);
            }
            "Debugger.setVariableValue" => {
                let name = text(params, "variableName")?;
                let scope = optional(params, "scopeNumber", Json::as_index)?;
                let scope = scope.ok_or_else(|| Failure::parameter("scopeNumber"))? as usize;
                let to = params
                    .get("newValue")
                    .ok_or_else(|| Failure::parameter("newValue"))?;
                let id = text(params, "callFrameId")?;
                self.need_debugger()?;
                self.need_pause()?;
                let frame = self.frame(id)?;
                let name = name.to_owned();
                self.session.request(Request::SetVariable {
                    frame,
                    scope,
                    name: name.clone(),
                })?;
                engine.write(frame, scope, &name, to)?;
            }

            "Debugger.setAsyncCallStackDepth"
            | "Debugger.setBlackboxPatterns"
            | "Profiler.enable"
            | "Profiler.disable"
            | "Profiler.setSamplingInterval" => {}
            _ => {
                return Err(Failure {
                    code: -32601,
                    message: format!("'{method}' wasn't found"),
                });
            }
        }
        Ok(done)
    }

    fn need_debugger(&self) -> Result<(), Failure> {
        if self.session.enabled(Domain::Debugger) {
            Ok(())
        } else {
            Err(Refusal::DebuggerNotEnabled.into())
        }
    }

    fn need_pause(&self) -> Result<(), Failure> {
        if self.session.state() == State::Paused {
            Ok(())
        } else {
            Err(Refusal::NotPaused.into())
        }
    }

    fn step(&mut self, kind: StepKind) -> Result<(), Failure> {
        self.session.request(Request::Step(kind))?;
        self.go = Some(GoOn::Step(kind));
        Ok(())
    }

    /// The index of a frame of this pause by its `callFrameId`.
    fn frame(&self, id: &str) -> Result<usize, Failure> {
        let mut parts = id.split('.').map(str::parse::<u32>);
        match (parts.next(), parts.next(), parts.next()) {
            (Some(Ok(pause)), Some(Ok(frame)), None) => {
                let known = self.session.pause().map_or(0, |p| p.frames.len());
                if pause == self.pause && (frame as usize) < known {
                    Ok(frame as usize)
                } else {
                    Err(Refusal::UnknownFrame(frame as usize).into())
                }
            }
            _ => Err(Failure::server("Invalid call frame id")),
        }
    }

    /// The pause, the frame and the scope of the object id of a scope; `None`: it is no such id.
    fn scope(&self, id: &str) -> Option<(u32, usize, usize)> {
        let mut parts = id.strip_prefix("scope.")?.split('.').map(str::parse::<u32>);
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(Ok(pause)), Some(Ok(frame)), Some(Ok(scope)), None) => {
                Some((pause, frame as usize, scope as usize))
            }
            _ => None,
        }
    }

    fn evaluate(
        &mut self,
        engine: &mut dyn Engine,
        frame: Option<usize>,
        params: &Json,
    ) -> Result<Json, Failure> {
        let group = optional(params, "objectGroup", Json::as_str)?;
        let e = Evaluation {
            expression: text(params, "expression")?.to_owned(),
            group: group.unwrap_or_default().to_owned(),
            by_value: flag(params, "returnByValue")?,
            preview: flag(params, "generatePreview")?,
        };
        if flag(params, "throwOnSideEffect")? {
            // The engine cannot tell whether a text has one.
            let error = Json::object([
                ("type", Some("object".into())),
                ("subtype", Some("error".into())),
                ("className", Some("EvalError".into())),
                (
                    "description",
                    Some("EvalError: Possible side-effect in debug-evaluate".into()),
                ),
            ]);
            return Ok(Json::object([
                ("result", Some(error.clone())),
                ("exceptionDetails", Some(exception_details(error, None))),
            ]));
        }
        engine.evaluate(frame, &e)
    }

    fn properties(&mut self, engine: &mut dyn Engine, params: &Json) -> Result<Json, Failure> {
        let id = text(params, "objectId")?;
        let which = PropertyFilter {
            own: flag(params, "ownProperties")?,
            accessors: flag(params, "accessorPropertiesOnly")?,
            preview: flag(params, "generatePreview")?,
        };
        let Some((pause, frame, scope)) = self.scope(id) else {
            return engine.properties(id, which);
        };
        let request = Request::ReadScope { frame, scope };
        if pause != self.pause || self.session.request(request).is_err() {
            return Err(Failure::server("Could not find object with given id"));
        }
        Ok(engine.scope_properties(frame, scope, which))
    }

    // ---- breakpoints -----------------------------------------------------------------------------

    /// Sets the breakpoints of `outcome` in the engine: the script and the place of each.
    fn arm(&mut self, engine: &dyn Control, outcome: &Outcome) -> Vec<(BreakpointId, Json)> {
        let mut set = Vec::new();
        for effect in &outcome.effects {
            let Effect::Arm {
                id,
                script,
                at,
                condition,
            } = effect
            else {
                continue;
            };
            if let Some((number, found)) = engine.arm(script.0, *at, condition.as_deref()) {
                self.armed.push(Armed {
                    breakpoint: *id,
                    engine: number,
                });
                set.push((*id, place(script.0, found)));
            }
        }
        set
    }

    fn disarm(&mut self, engine: &dyn Control, id: BreakpointId) {
        self.armed.retain(|a| {
            if a.breakpoint == id {
                engine.disarm(a.engine);
            }
            a.breakpoint != id
        });
    }

    fn request_breakpoint(
        &mut self,
        engine: &dyn Control,
        key: BreakpointKey,
        at: Position,
        params: &Json,
    ) -> Result<(BreakpointId, Vec<Json>), Failure> {
        let condition = optional(params, "condition", Json::as_str)?;
        let outcome = self
            .session
            .request(Request::SetBreakpoint(BreakpointSpec {
                key,
                at,
                condition: condition.filter(|c| !c.is_empty()).map(str::to_owned),
            }))?;
        let Reply::Breakpoint(id) = outcome.reply else {
            return Err(Failure::server("No breakpoint"));
        };
        let set = self.arm(engine, &outcome);
        Ok((id, set.into_iter().map(|(_, place)| place).collect()))
    }

    fn set_breakpoint(&mut self, engine: &dyn Control, params: &Json) -> Result<Json, Failure> {
        let (script, at) = location(params, "location")?;
        let key = BreakpointKey::Script(ScriptId(script));
        let (id, places) = self.request_breakpoint(engine, key, at, params)?;
        let Some(place) = places.into_iter().next() else {
            self.session.request(Request::RemoveBreakpoint(id))?;
            return Err(Failure::server("Could not resolve breakpoint"));
        };
        Ok(Json::object([
            ("breakpointId", Some(id.0.to_string().into())),
            ("actualLocation", Some(place)),
        ]))
    }

    fn set_breakpoint_by_url(
        &mut self,
        engine: &dyn Control,
        params: &Json,
    ) -> Result<Json, Failure> {
        let at = position(params)?;
        self.need_debugger()?;
        let url = optional(params, "url", Json::as_str)?;
        let url = url.ok_or_else(|| {
            Failure::server("Only a breakpoint by url: urlRegex and scriptHash are not supported")
        })?;
        let key = BreakpointKey::Url(url.to_owned());
        let (id, places) = self.request_breakpoint(engine, key, at, params)?;
        Ok(Json::object([
            ("breakpointId", Some(id.0.to_string().into())),
            ("locations", Some(places.into())),
        ]))
    }

    fn locations(&self, engine: &dyn Control, params: &Json) -> Result<Json, Failure> {
        let (script, from) = location(params, "start")?;
        let to = match params.get("end") {
            None => None,
            Some(_) => {
                let (end, to) = location(params, "end")?;
                if end != script {
                    return Err(Failure::server(
                        "Locations should contain the same scriptId",
                    ));
                }
                Some(to)
            }
        };
        self.need_debugger()?;
        if self.session.script(ScriptId(script)).is_none() {
            return Err(Failure::server("Script not found"));
        }
        let found = engine.locations(script, from, to).into_iter();
        let found = found.map(|(at, kind)| {
            let kind = match kind {
                LocationKind::Statement => None,
                LocationKind::Debugger => Some("debuggerStatement"),
                LocationKind::Return => Some("return"),
                LocationKind::Call => Some("call"),
            };
            Json::object([
                ("scriptId", Some(script.to_string().into())),
                ("lineNumber", Some(at.line.into())),
                ("columnNumber", Some(at.column.into())),
                ("type", kind.map(Json::from)),
            ])
        });
        Ok(Json::object([(
            "locations",
            Some(found.collect::<Vec<_>>().into()),
        )]))
    }

    // ---- events of the engine --------------------------------------------------------------------

    fn context_created(&mut self) {
        let context = Json::object([
            ("id", Some(CONTEXT.into())),
            ("origin", Some("".into())),
            ("name", Some(self.name.as_str().into())),
            ("uniqueId", Some(self.id.as_str().into())),
            (
                "auxData",
                Some(Json::object([("isDefault", Some(true.into()))])),
            ),
        ]);
        self.event(
            "Runtime.executionContextCreated",
            Json::object([("context", Some(context))]),
        );
    }

    /// The engine has a new script: the client hears of it, and its breakpoints by URL are set
    /// before any code of the script runs.
    pub fn script_loaded(&mut self, engine: &dyn Control, id: u32) {
        let Some(script) = engine.script(id) else {
            return;
        };
        let Ok(outcome) = self.session.event(Event::ScriptParsed {
            id: ScriptId(id),
            url: script.url.clone(),
        }) else {
            return;
        };
        self.event(
            "Debugger.scriptParsed",
            Json::object([
                ("scriptId", Some(id.to_string().into())),
                ("url", Some(script.url.into())),
                ("startLine", Some(0.into())),
                ("startColumn", Some(0.into())),
                ("endLine", Some(script.end.line.into())),
                ("endColumn", Some(script.end.column.into())),
                ("executionContextId", Some(CONTEXT.into())),
                ("hash", Some("".into())),
                ("buildId", Some("".into())),
                (
                    "executionContextAuxData",
                    Some(Json::object([("isDefault", Some(true.into()))])),
                ),
                ("isLiveEdit", Some(false.into())),
                ("sourceMapURL", Some("".into())),
                ("hasSourceURL", Some(false.into())),
                ("isModule", Some(script.module.into())),
                ("length", Some(script.length.into())),
                ("scriptLanguage", Some("JavaScript".into())),
            ]),
        );
        for (breakpoint, place) in self.arm(engine, &outcome) {
            self.event(
                "Debugger.breakpointResolved",
                Json::object([
                    ("breakpointId", Some(breakpoint.0.to_string().into())),
                    ("location", Some(place)),
                ]),
            );
        }
    }

    /// The program paused for `reason`; `hits`: breakpoints by their ids in the engine; `exception`:
    /// the value of a throw and whether nothing catches it. False: the client wants no pause here.
    pub fn paused(
        &mut self,
        engine: &mut dyn Engine,
        reason: PauseReason,
        hits: &[u32],
        exception: Option<(Json, bool)>,
    ) -> bool {
        if !self.session.enabled(Domain::Debugger) {
            return false;
        }
        if reason.is_throw()
            && self.session.exception_pauses() == ExceptionPauses::Caught
            && exception.as_ref().is_some_and(|&(_, uncaught)| uncaught)
        {
            return false;
        }
        let notes = engine.frames();
        let hit: Vec<BreakpointId> = self
            .armed
            .iter()
            .filter(|a| hits.contains(&a.engine))
            .map(|a| a.breakpoint)
            .collect();
        let pause = Pause {
            reason,
            frames: notes.iter().map(|n| n.frame.clone()).collect(),
            hit: hit.clone(),
        };
        if let Err(refusal) = self.session.event(Event::Paused(pause)) {
            // An error of the engine (S13): the program goes on.
            debug_assert!(false, "a pause that the session refuses: {refusal:?}");
            return false;
        }
        if !reason.is_throw() {
            self.first_pause = FirstPause::None;
        }
        self.pause += 1;
        self.go = None;
        let reasons = self.session.cdp_reasons();
        let data = match exception {
            Some((Json::Object(mut value), uncaught)) => {
                value.push(("uncaught".to_owned(), uncaught.into()));
                Some(Json::Object(value))
            }
            _ if !reasons.is_empty() => {
                let reasons = reasons
                    .iter()
                    .map(|&r| Json::object([("reason", Some(r.into()))]));
                Some(Json::object([(
                    "reasons",
                    Some(reasons.collect::<Vec<_>>().into()),
                )]))
            }
            _ => None,
        };
        let hit = hit.iter().map(|id| Json::from(id.0.to_string()));
        let event = Json::object([
            ("callFrames", Some(self.call_frames(notes).into())),
            ("reason", self.session.cdp_reason().map(Json::from)),
            ("data", data),
            ("hitBreakpoints", Some(hit.collect::<Vec<_>>().into())),
        ]);
        self.event("Debugger.paused", event);
        true
    }

    fn call_frames(&self, notes: Vec<FrameNote>) -> Vec<Json> {
        let frame = |(i, note): (usize, FrameNote)| {
            let script = note.frame.script.0;
            let scopes = note.frame.scopes.iter().zip(&note.ranges).enumerate();
            let scopes = scopes.map(|(k, (scope, (name, range)))| {
                Json::object([
                    ("type", Some(scope.kind.cdp().into())),
                    ("object", Some(self.scope_object(i, k, scope.kind))),
                    ("name", (!name.is_empty()).then(|| name.as_str().into())),
                    ("startLocation", range.map(|r| place(script, r.0))),
                    ("endLocation", range.map(|r| place(script, r.1))),
                ])
            });
            Json::object([
                ("callFrameId", Some(format!("{}.{i}", self.pause).into())),
                ("functionName", Some(note.function.into())),
                ("functionLocation", Some(place(script, note.start))),
                ("location", Some(place(script, note.frame.at))),
                ("url", Some("".into())),
                ("scopeChain", Some(scopes.collect::<Vec<_>>().into())),
                ("this", Some(note.this)),
            ])
        };
        notes.into_iter().enumerate().map(frame).collect()
    }

    fn scope_object(&self, frame: usize, index: usize, kind: ScopeKind) -> Json {
        let class = if kind == ScopeKind::Global {
            "global"
        } else {
            "Object"
        };
        let id = format!("scope.{}.{frame}.{index}", self.pause);
        Json::object([
            ("type", Some("object".into())),
            ("className", Some(class.into())),
            ("description", Some(class.into())),
            ("objectId", Some(id.into())),
        ])
    }

    /// How the program goes on, once a message or the end of the session said it. The values of the
    /// pause are gone then.
    pub fn take_go(&mut self, engine: &mut dyn Engine) -> Option<GoOn> {
        let go = self.go.take()?;
        engine.release_group(PAUSE_GROUP);
        Some(go)
    }
}

/// The answer to the message `id`.
fn answer(id: Json, r: Result<Json, Failure>) -> Json {
    match r {
        Ok(result) => Json::object([("id", Some(id)), ("result", Some(result))]),
        Err(f) => {
            let error = Json::object([
                ("code", Some(f64::from(f.code).into())),
                ("message", Some(f.message.into())),
            ]);
            Json::object([("id", Some(id)), ("error", Some(error))])
        }
    }
}

impl Events {
    fn push(&self, message: &Json) {
        let mut text = String::new();
        message.write(&mut text);
        self.out.borrow_mut().push(text);
    }

    fn event(&self, method: &str, params: Json) {
        self.push(&Json::object([
            ("method", Some(method.into())),
            ("params", Some(params)),
        ]));
    }

    /// The texts to send, in order.
    pub fn take(&self) -> Vec<String> {
        self.out.take()
    }

    /// Whether the client wants these events.
    pub fn wanted(&self) -> bool {
        self.on.get()
    }

    /// A call of a `console` method: `kind` as `Runtime.consoleAPICalled` names it, the arguments,
    /// the time in milliseconds since 1970 and the frames of the call.
    pub fn console(&self, kind: &str, args: Vec<Json>, time: f64, stack: Option<Json>) {
        if !self.wanted() {
            return;
        }
        let event = Json::object([
            ("type", Some(kind.into())),
            ("args", Some(args.into())),
            ("executionContextId", Some(CONTEXT.into())),
            ("timestamp", Some(time.into())),
            ("stackTrace", stack),
        ]);
        self.event("Runtime.consoleAPICalled", event);
    }

    /// An error that ends the program.
    pub fn thrown(&self, value: Json, time: f64) {
        if !self.wanted() {
            return;
        }
        let event = Json::object([
            ("timestamp", Some(time.into())),
            ("exceptionDetails", Some(exception_details(value, None))),
        ]);
        self.event("Runtime.exceptionThrown", event);
    }

    /// The program ended.
    pub fn context_gone(&self) {
        if !self.wanted() {
            return;
        }
        let event = Json::object([
            ("executionContextId", Some(CONTEXT.into())),
            ("executionContextUniqueId", Some(self.id.as_str().into())),
        ]);
        self.event("Runtime.executionContextDestroyed", event);
    }
}

/// A `Runtime.ExceptionDetails` of the thrown value.
pub fn exception_details(value: Json, stack: Option<Json>) -> Json {
    Json::object([
        ("exceptionId", Some(1.into())),
        ("text", Some("Uncaught".into())),
        ("lineNumber", Some(0.into())),
        ("columnNumber", Some(0.into())),
        ("stackTrace", stack),
        ("exception", Some(value)),
    ])
}

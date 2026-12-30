//! The methods and events of the protocol, with an engine that writes down what the agent asks of it.
//! The answers and errors are those of node 24.22.1.

use std::cell::RefCell;

use ep9_inspector::agent::{
    self, Agent, Control, Engine, Evaluation, Failure, FrameNote, GoOn, LocationKind, PAUSE_GROUP,
    PropertyFilter, Script,
};
use ep9_inspector::json::{self, Json};
use ep9_inspector::session::{
    Binding, BindingHome, ExceptionPauses, Frame, PauseReason, Position, Scope, ScopeKind,
    ScriptId, Start, StepKind, Tier,
};

#[derive(Default)]
struct Fake {
    scripts: Vec<&'static str>,
    calls: RefCell<Vec<String>>,
}

impl Fake {
    fn say(&self, call: impl Into<String>) {
        self.calls.borrow_mut().push(call.into());
    }

    fn calls(&self) -> Vec<String> {
        self.calls.take()
    }
}

/// Each script has 10 lines, with one location at column 2 of each line below 5.
impl Control for Fake {
    fn script_count(&self) -> u32 {
        self.scripts.len() as u32
    }

    fn script(&self, id: u32) -> Option<Script> {
        let url = *self.scripts.get(id as usize - 1)?;
        Some(Script {
            url: url.to_owned(),
            module: url.ends_with(".mjs"),
            length: 100,
            end: Position {
                line: 10,
                column: 3,
            },
        })
    }

    fn forget_ended(&self) {}

    fn source(&self, id: u32) -> Option<String> {
        self.scripts.get(id as usize - 1).map(|_| "text".to_owned())
    }

    fn arm(&self, script: u32, at: Position, condition: Option<&str>) -> Option<(u32, Position)> {
        self.say(format!("arm {script} {} {condition:?}", at.line));
        let place = Position {
            line: at.line,
            column: 2,
        };
        (at.line < 5).then_some((script * 100 + at.line, place))
    }

    fn disarm(&self, id: u32) {
        self.say(format!("disarm {id}"));
    }

    fn locations(
        &self,
        _script: u32,
        from: Position,
        _to: Option<Position>,
    ) -> Vec<(Position, LocationKind)> {
        [
            LocationKind::Statement,
            LocationKind::Call,
            LocationKind::Return,
            LocationKind::Debugger,
        ]
        .map(|kind| (from, kind))
        .to_vec()
    }

    fn set_active(&self, active: bool) {
        self.say(format!("active {active}"));
    }

    fn pause_on_throw(&self, mode: ExceptionPauses) {
        self.say(format!("throws {mode:?}"));
    }

    fn request_pause(&self) {
        self.say("pause");
    }

    fn break_on_start(&self) {
        self.say("break on start");
    }

    fn connect(&self) {
        self.say("connect");
    }

    fn disconnect(&self) {
        self.say("disconnect");
    }
}

fn number(n: u32) -> Json {
    Json::object([("type", Some("number".into())), ("value", Some(n.into()))])
}

impl Engine for Fake {
    fn evaluate(&mut self, frame: Option<usize>, e: &Evaluation) -> Result<Json, Failure> {
        self.say(format!("evaluate {frame:?} {e:?}"));
        Ok(Json::object([("result", Some(number(1)))]))
    }

    fn properties(&mut self, object: &str, which: PropertyFilter) -> Result<Json, Failure> {
        self.say(format!("properties {object} {}", which.own));
        Ok(Json::object([]))
    }

    fn scope_properties(&mut self, frame: usize, scope: usize, _which: PropertyFilter) -> Json {
        self.say(format!("scope {frame} {scope}"));
        Json::object([])
    }

    fn write(&mut self, frame: usize, scope: usize, name: &str, _to: &Json) -> Result<(), Failure> {
        self.say(format!("write {frame} {scope} {name}"));
        Ok(())
    }

    fn release(&mut self, object: &str) -> Result<(), Failure> {
        self.say(format!("release {object}"));
        Ok(())
    }

    fn release_group(&mut self, group: &str) {
        self.say(format!("release group {group}"));
    }

    fn release_all(&mut self) {
        self.say("release all");
    }

    fn frames(&mut self) -> Vec<FrameNote> {
        let at = Position { line: 3, column: 2 };
        let binding = |name: &str, home| Binding {
            name: name.to_owned(),
            home,
        };
        [("f", Tier::T0), ("", Tier::Jit)]
            .map(|(function, tier)| FrameNote {
                function: function.to_owned(),
                start: Position { line: 0, column: 0 },
                this: number(5),
                frame: Frame {
                    tier,
                    script: ScriptId(1),
                    at,
                    scopes: vec![
                        Scope {
                            kind: ScopeKind::Local,
                            bindings: vec![
                                binding("r", BindingHome::Frame),
                                binding("c", BindingHome::Context),
                            ],
                        },
                        Scope {
                            kind: ScopeKind::Global,
                            bindings: Vec::new(),
                        },
                    ],
                },
                ranges: vec![("f".to_owned(), Some((at, at))), (String::new(), None)],
            })
            .to_vec()
    }
}

struct Client {
    agent: Agent,
    engine: Fake,
    id: u32,
    /// The events that came with the answers.
    events: Vec<Json>,
}

impl Client {
    fn new(start: Start, scripts: &[&'static str]) -> Client {
        let mut c = Client {
            agent: Agent::new(start, "ep9[1]", "the-id"),
            engine: Fake {
                scripts: scripts.to_vec(),
                ..Fake::default()
            },
            id: 0,
            events: Vec::new(),
        };
        assert!(!c.agent.is_attached());
        c.agent.attach(&c.engine);
        assert!(c.agent.is_attached());
        assert_eq!(c.engine.calls(), ["connect", "active false"]);
        c
    }

    fn enabled(scripts: &[&'static str]) -> Client {
        let mut c = Client::new(Start::Running, scripts);
        c.ok("Runtime.enable", "{}");
        c.ok("Debugger.enable", "{}");
        c.engine.calls();
        c.events();
        c
    }

    /// Reads the texts that the agent sent: the answer, if there is one; the events stay.
    fn read(&mut self) -> Option<Json> {
        let mut answer = None;
        for text in self.agent.events().take() {
            let m = json::parse(&text).unwrap();
            if m.get("id").is_some() {
                assert_eq!(answer.replace(m), None);
            } else {
                self.events.push(m);
            }
        }
        answer
    }

    /// The names of the events since the last call, and the parameters of the last one.
    fn events(&mut self) -> (Vec<String>, Json) {
        assert_eq!(self.read(), None);
        let events = std::mem::take(&mut self.events);
        let name = |e: &Json| e.get("method").and_then(Json::as_str).unwrap().to_owned();
        let last = events.last().and_then(|e| e.get("params")).cloned();
        (
            events.iter().map(name).collect(),
            last.unwrap_or(Json::Null),
        )
    }

    fn message(&mut self, text: &str) -> Json {
        self.agent.message(&mut self.engine, text);
        self.read().expect("an answer")
    }

    fn send(&mut self, method: &str, params: &str) -> Json {
        self.id += 1;
        let id = self.id;
        let reply = self.message(&format!(
            r#"{{"id":{id},"method":"{method}","params":{params}}}"#
        ));
        assert_eq!(reply.get("id"), Some(&id.into()));
        reply
    }

    fn ok(&mut self, method: &str, params: &str) -> String {
        let reply = self.send(method, params);
        assert_eq!(reply.get("error"), None, "{method} {params}");
        text(reply.get("result").unwrap())
    }

    fn error(&mut self, method: &str, params: &str) -> (i64, String) {
        error_of(&self.send(method, params))
    }

    fn go(&mut self) -> Option<GoOn> {
        self.agent.take_go(&mut self.engine)
    }

    /// The engine pauses.
    fn pause(&mut self, reason: PauseReason, hits: &[u32]) -> Json {
        assert!(self.agent.paused(&mut self.engine, reason, hits, None));
        let (names, params) = self.events();
        assert_eq!(names, ["Debugger.paused"]);
        params
    }
}

fn text(v: &Json) -> String {
    let mut text = String::new();
    v.write(&mut text);
    text
}

fn error_of(reply: &Json) -> (i64, String) {
    assert_eq!(reply.get("result"), None);
    let e = reply.get("error").unwrap();
    let message = e.get("message").and_then(Json::as_str).unwrap().to_owned();
    (
        e.get("code").and_then(Json::as_f64).unwrap() as i64,
        message,
    )
}

fn server(message: &str) -> (i64, String) {
    (-32000, message.to_owned())
}

const PAUSED: (i64, &str) = (-32000, "Can only perform operation while paused.");

#[test]
fn texts_that_are_no_request() {
    let mut c = Client::new(Start::Running, &[]);
    for (message, code, id) in [
        ("{", -32700, Json::Null),
        ("[]", -32600, Json::Null),
        ("{}", -32600, Json::Null),
        (
            r#"{"id":"1","method":"Runtime.enable"}"#,
            -32600,
            Json::Null,
        ),
        (r#"{"id":7}"#, -32600, 7.into()),
        (r#"{"id":7,"method":5}"#, -32600, 7.into()),
        (r#"{"id":7,"method":"Runtime.nope"}"#, -32601, 7.into()),
        (r#"{"id":7,"method":"Runtime.evaluate"}"#, -32602, 7.into()),
        (
            r#"{"id":7,"method":"Runtime.evaluate","params":{"expression":5}}"#,
            -32602,
            7.into(),
        ),
        (
            r#"{"id":7,"method":"Runtime.evaluate","params":{"expression":"1","returnByValue":1}}"#,
            -32602,
            7.into(),
        ),
    ] {
        let reply = c.message(message);
        assert_eq!(error_of(&reply).0, code, "{message}");
        assert_eq!(reply.get("id"), Some(&id), "{message}");
    }
    assert_eq!(c.engine.calls(), <[String; 0]>::default());
    // No parameters are no error where all are optional.
    let reply = c.message(r#"{"id":7,"method":"Runtime.enable"}"#);
    assert_eq!(text(&reply), r#"{"id":7,"result":{}}"#);
}

#[test]
fn the_start_with_inspect_brk() {
    let mut c = Client::new(Start::Waiting, &[]);
    assert!(c.agent.is_waiting());
    c.ok("Runtime.enable", "{}");
    let (names, params) = c.events();
    assert_eq!(names, ["Runtime.executionContextCreated"]);
    assert_eq!(
        text(&params),
        r#"{"context":{"id":1,"origin":"","name":"ep9[1]","uniqueId":"the-id","auxData":{"isDefault":true}}}"#
    );
    // A second time says nothing again.
    c.ok("Runtime.enable", "{}");
    assert_eq!(c.events().0, <[String; 0]>::default());
    assert_eq!(c.ok("Debugger.enable", "{}"), r#"{"debuggerId":"the-id"}"#);
    assert!(c.agent.is_waiting());
    c.ok("Runtime.runIfWaitingForDebugger", "{}");
    assert!(!c.agent.is_waiting());
    assert!(c.agent.take_break_on_start());
    assert!(!c.agent.take_break_on_start());

    // With no Debugger domain the program starts and does not pause; so it does when a client goes.
    let mut c = Client::new(Start::Waiting, &[]);
    c.ok("Runtime.runIfWaitingForDebugger", "{}");
    assert!(!c.agent.is_waiting() && !c.agent.take_break_on_start());
    assert!(!c.agent.expects_enable());
}

/// `Debugger.disable` and `Debugger.enable` before the first statement ran: the pause comes.
#[test]
fn the_debugger_domain_off_and_on_at_the_start() {
    let start = || {
        let mut c = Client::new(Start::Waiting, &["file:///a.js"]);
        c.ok("Debugger.enable", "{}");
        c.ok("Runtime.runIfWaitingForDebugger", "{}");
        assert!(!c.agent.expects_enable());
        c
    };
    let off_and_on = |c: &mut Client| {
        c.ok("Debugger.disable", "{}");
        assert!(c.agent.expects_enable());
        c.engine.calls();
        c.ok("Debugger.enable", "{}");
        assert!(!c.agent.expects_enable());
        c.events();
        c.engine.calls()
    };
    // Before the program starts.
    let mut c = start();
    assert_eq!(off_and_on(&mut c), ["active true"]);
    assert!(c.agent.take_break_on_start());
    c.pause(PauseReason::BreakOnStart, &[]);

    // After it, and then again: the engine lost its step each time.
    let mut c = start();
    assert!(c.agent.take_break_on_start());
    for _ in 0..2 {
        assert_eq!(off_and_on(&mut c), ["active true", "break on start"]);
    }
    c.pause(PauseReason::BreakOnStart, &[]);
    // After the pause it is over.
    c.ok("Debugger.disable", "{}");
    assert!(!c.agent.expects_enable());
    c.engine.calls();
    c.ok("Debugger.enable", "{}");
    assert_eq!(c.engine.calls(), ["active true"]);

    // The second message does not come, or the client goes.
    for goes in [false, true] {
        let mut c = start();
        assert!(c.agent.take_break_on_start());
        c.ok("Debugger.disable", "{}");
        if goes {
            c.agent.detach(&mut c.engine);
        } else {
            c.agent.drop_first_pause();
            c.engine.calls();
            c.ok("Debugger.enable", "{}");
            assert_eq!(c.engine.calls(), ["active true"]);
        }
        assert!(!c.agent.expects_enable() && !c.agent.take_break_on_start());
    }
}

#[test]
fn scripts_and_breakpoints() {
    let mut c = Client::new(Start::Running, &["file:///a.js", ""]);
    let by_url = r#"{"url":"file:///b.mjs","lineNumber":3,"condition":"x"}"#;
    let off = server("Debugger agent is not enabled");
    assert_eq!(c.error("Debugger.setBreakpointByUrl", by_url), off);
    c.ok("Debugger.enable", "{}");
    let (names, last) = c.events();
    assert_eq!(names, ["Debugger.scriptParsed"; 2]);
    assert_eq!(last.get("url"), Some(&"".into()));
    assert_eq!(last.get("scriptId"), Some(&"2".into()));
    assert_eq!(last.get("endLine"), Some(&10.into()));
    assert_eq!(last.get("endColumn"), Some(&3.into()));
    assert_eq!(c.engine.calls(), ["active true"]);

    // Before the script is there: it resolves when the engine loads it, before `script_loaded` ends.
    let set = c.ok("Debugger.setBreakpointByUrl", by_url);
    assert_eq!(set, r#"{"breakpointId":"1","locations":[]}"#);
    let again = server("Breakpoint at specified location already exists.");
    assert_eq!(c.error("Debugger.setBreakpointByUrl", by_url), again);
    c.engine.scripts.push("file:///b.mjs");
    c.agent.script_loaded(&c.engine, 3);
    assert_eq!(c.engine.calls(), [r#"arm 3 3 Some("x")"#]);
    let (names, last) = c.events();
    assert_eq!(
        names,
        ["Debugger.scriptParsed", "Debugger.breakpointResolved"]
    );
    assert_eq!(
        text(&last),
        r#"{"breakpointId":"1","location":{"scriptId":"3","lineNumber":3,"columnNumber":2}}"#
    );

    // In a script that is there.
    let set = c.ok(
        "Debugger.setBreakpointByUrl",
        r#"{"url":"file:///a.js","lineNumber":1,"condition":""}"#,
    );
    assert_eq!(
        set,
        r#"{"breakpointId":"2","locations":[{"scriptId":"1","lineNumber":1,"columnNumber":2}]}"#
    );
    let set = c.ok(
        "Debugger.setBreakpoint",
        r#"{"location":{"scriptId":"1","lineNumber":2}}"#,
    );
    assert_eq!(
        set,
        r#"{"breakpointId":"3","actualLocation":{"scriptId":"1","lineNumber":2,"columnNumber":2}}"#
    );
    // A place with no location, a script that is not there, one that is no number.
    for at in [
        r#"{"location":{"scriptId":"1","lineNumber":7}}"#,
        r#"{"location":{"scriptId":"9","lineNumber":1}}"#,
        r#"{"location":{"scriptId":"x","lineNumber":1}}"#,
    ] {
        let e = server("Could not resolve breakpoint");
        assert_eq!(c.error("Debugger.setBreakpoint", at), e, "{at}");
    }
    let (code, _) = c.error(
        "Debugger.setBreakpointByUrl",
        r#"{"urlRegex":"a","lineNumber":1}"#,
    );
    assert_eq!(code, -32000);

    c.engine.calls();
    c.ok("Debugger.removeBreakpoint", r#"{"breakpointId":"1"}"#);
    c.ok("Debugger.removeBreakpoint", r#"{"breakpointId":"1"}"#);
    c.ok("Debugger.removeBreakpoint", r#"{"breakpointId":"no"}"#);
    assert_eq!(c.engine.calls(), ["disarm 303"]);

    let places = c.ok(
        "Debugger.getPossibleBreakpoints",
        r#"{"start":{"scriptId":"1","lineNumber":4,"columnNumber":1},"end":{"scriptId":"1","lineNumber":5}}"#,
    );
    let at = r#"{"scriptId":"1","lineNumber":4,"columnNumber":1"#;
    assert_eq!(
        places,
        format!(
            r#"{{"locations":[{at}}},{at},"type":"call"}},{at},"type":"return"}},{at},"type":"debuggerStatement"}}]}}"#
        )
    );
    let other =
        r#"{"start":{"scriptId":"1","lineNumber":4},"end":{"scriptId":"2","lineNumber":5}}"#;
    let e = server("Locations should contain the same scriptId");
    assert_eq!(c.error("Debugger.getPossibleBreakpoints", other), e);
    assert_eq!(
        c.ok("Debugger.getScriptSource", r#"{"scriptId":"1"}"#),
        r#"{"scriptSource":"text"}"#
    );
    let e = server("No script for id: 9");
    assert_eq!(
        c.error("Debugger.getScriptSource", r#"{"scriptId":"9"}"#),
        e
    );

    c.engine.calls();
    c.ok("Debugger.setBreakpointsActive", r#"{"active":false}"#);
    assert_eq!(c.engine.calls(), ["active false"]);
    // The end of the domain drops the breakpoints and the switch.
    c.ok("Debugger.disable", "{}");
    c.ok("Debugger.enable", "{}");
    assert_eq!(
        c.engine.calls(),
        ["disconnect", "connect", "active false", "active true"]
    );
    c.ok("Debugger.setBreakpointByUrl", by_url);
}

#[test]
fn a_pause() {
    let mut c = Client::enabled(&["file:///a.js"]);
    for method in ["resume", "stepInto", "stepOver", "stepOut"] {
        let e = (PAUSED.0, PAUSED.1.to_owned());
        assert_eq!(c.error(&format!("Debugger.{method}"), "{}"), e);
    }
    let on_frame = r#"{"callFrameId":"1.0","expression":"1"}"#;
    let e = (PAUSED.0, PAUSED.1.to_owned());
    assert_eq!(c.error("Debugger.evaluateOnCallFrame", on_frame), e);
    c.ok(
        "Debugger.setBreakpointByUrl",
        r#"{"url":"file:///a.js","lineNumber":3}"#,
    );
    c.engine.calls();

    let params = c.pause(PauseReason::Breakpoint, &[103]);
    let place =
        |line, column| format!(r#"{{"scriptId":"1","lineNumber":{line},"columnNumber":{column}}}"#);
    let (here, start) = (place(3, 2), place(0, 0));
    let object = |class: &str, id: &str| {
        format!(
            r#"{{"type":"object","className":"{class}","description":"{class}","objectId":"{id}"}}"#
        )
    };
    let frame = |i: u32, name: &str| {
        let local = object("Object", &format!("scope.1.{i}.0"));
        let global = object("global", &format!("scope.1.{i}.1"));
        format!(
            r#"{{"callFrameId":"1.{i}","functionName":"{name}","functionLocation":{start},"location":{here},"url":"","scopeChain":[{{"type":"local","object":{local},"name":"f","startLocation":{here},"endLocation":{here}}},{{"type":"global","object":{global}}}],"this":{{"type":"number","value":5}}}}"#
        )
    };
    let (f, g) = (frame(0, "f"), frame(1, ""));
    assert_eq!(
        text(&params),
        format!(r#"{{"callFrames":[{f},{g}],"reason":"other","hitBreakpoints":["1"]}}"#)
    );
    assert_eq!(c.go(), None);

    c.ok("Debugger.evaluateOnCallFrame", on_frame);
    c.ok(
        "Runtime.evaluate",
        r#"{"expression":"2","objectGroup":"g","returnByValue":true,"generatePreview":true}"#,
    );
    c.ok(
        "Runtime.getProperties",
        r#"{"objectId":"scope.1.1.0","ownProperties":true}"#,
    );
    c.ok("Runtime.getProperties", r#"{"objectId":"value.4"}"#);
    c.ok("Runtime.releaseObject", r#"{"objectId":"value.4"}"#);
    c.ok("Runtime.releaseObject", r#"{"objectId":"scope.1.1.0"}"#);
    c.ok("Runtime.releaseObjectGroup", r#"{"objectGroup":"g"}"#);
    assert_eq!(
        c.engine.calls(),
        [
            r#"evaluate Some(0) Evaluation { expression: "1", group: "", by_value: false, preview: false }"#,
            r#"evaluate None Evaluation { expression: "2", group: "g", by_value: true, preview: true }"#,
            "scope 1 0",
            "properties value.4 false",
            "release value.4",
            "release group g",
        ]
    );
    // V8's answer, and no code runs.
    let answer = c.ok(
        "Debugger.evaluateOnCallFrame",
        r#"{"callFrameId":"1.0","expression":"a = 1","throwOnSideEffect":true}"#,
    );
    assert!(answer.contains("EvalError: Possible side-effect in debug-evaluate"));
    assert!(answer.contains("exceptionDetails"));
    assert_eq!(c.engine.calls(), <[String; 0]>::default());

    for id in ["1.2", "2.0", "0.0"] {
        let params = format!(r#"{{"callFrameId":"{id}","expression":"1"}}"#);
        let e = server("Could not find call frame with given id");
        assert_eq!(c.error("Debugger.evaluateOnCallFrame", &params), e, "{id}");
    }
    let bad = r#"{"callFrameId":"zz","expression":"1"}"#;
    let e = server("Invalid call frame id");
    assert_eq!(c.error("Debugger.evaluateOnCallFrame", bad), e);
    for id in ["scope.1.0.2", "scope.1.2.0", "scope.0.0.0"] {
        let params = format!(r#"{{"objectId":"{id}"}}"#);
        let e = server("Could not find object with given id");
        assert_eq!(c.error("Runtime.getProperties", &params), e, "{id}");
    }

    let write = |frame: u32, scope: u32, name: &str| {
        format!(
            r#"{{"callFrameId":"1.{frame}","scopeNumber":{scope},"variableName":"{name}","newValue":{{"value":1}}}}"#
        )
    };
    c.ok("Debugger.setVariableValue", &write(0, 0, "r"));
    c.ok("Debugger.setVariableValue", &write(0, 0, "c"));
    c.ok("Debugger.setVariableValue", &write(1, 0, "c"));
    assert_eq!(
        c.engine.calls(),
        ["write 0 0 r", "write 0 0 c", "write 1 0 c"]
    );
    for (params, e) in [
        // A register of a frame that machine code runs (H24).
        (
            write(1, 0, "r"),
            server("Can only write a local or parameter of an interpreter frame."),
        ),
        (
            write(0, 9, "r"),
            server("Could not find scope with given number"),
        ),
        (write(0, 1, "r"), (-32603, "Internal error".to_owned())),
        (write(0, 0, "no"), (-32603, "Internal error".to_owned())),
    ] {
        let got = c.error("Debugger.setVariableValue", &params);
        assert_eq!(got, e, "{params}");
    }
    assert_eq!(c.engine.calls(), <[String; 0]>::default());

    c.ok("Debugger.stepOver", "{}");
    assert_eq!(c.events().0, ["Debugger.resumed"]);
    assert_eq!(c.go(), Some(GoOn::Step(StepKind::Over)));
    assert_eq!(c.go(), None);
    let released = format!("release group {PAUSE_GROUP}");
    assert_eq!(c.engine.calls(), [released.as_str()]);
    let e = (PAUSED.0, PAUSED.1.to_owned());
    assert_eq!(c.error("Debugger.evaluateOnCallFrame", on_frame), e);

    // The ids of the first pause are no ids of the second one.
    let params = c.pause(PauseReason::Step, &[]);
    assert_eq!(params.get("hitBreakpoints"), Some(&Json::Array(Vec::new())));
    let e = server("Could not find call frame with given id");
    assert_eq!(c.error("Debugger.evaluateOnCallFrame", on_frame), e);
    c.ok("Debugger.resume", "{}");
    assert_eq!(c.go(), Some(GoOn::Resume));
}

#[test]
fn a_pause_that_the_client_asks_for() {
    let mut c = Client::enabled(&["file:///a.js"]);
    c.ok("Debugger.pause", "{}");
    c.ok("Debugger.pause", "{}");
    assert_eq!(c.engine.calls(), ["pause"]);
    c.pause(PauseReason::PauseRequest, &[]);
    c.ok("Debugger.pause", "{}");
    assert_eq!(c.engine.calls(), <[String; 0]>::default());
}

#[test]
fn throws() {
    let mut c = Client::enabled(&["file:///a.js"]);
    let mode = |c: &mut Client, state: &str| {
        let params = format!(r#"{{"state":"{state}"}}"#);
        c.ok("Debugger.setPauseOnExceptions", &params);
    };
    let throw = |c: &mut Client, uncaught| {
        let value = Some((number(7), uncaught));
        let paused = c
            .agent
            .paused(&mut c.engine, PauseReason::Exception, &[], value);
        let (_, params) = c.events();
        if paused {
            c.ok("Debugger.resume", "{}");
            c.events();
            c.go();
        }
        paused.then_some(params)
    };
    mode(&mut c, "caught");
    assert_eq!(throw(&mut c, true), None);
    assert!(throw(&mut c, false).is_some());
    mode(&mut c, "all");
    let params = throw(&mut c, true).unwrap();
    assert_eq!(params.get("reason"), Some(&"exception".into()));
    assert_eq!(
        text(params.get("data").unwrap()),
        r#"{"type":"number","value":7,"uncaught":true}"#
    );
    assert_eq!(
        c.error("Debugger.setPauseOnExceptions", r#"{"state":"no"}"#),
        server("Unknown pause on exceptions mode: no")
    );
}

#[test]
fn a_client_that_goes_in_a_pause() {
    let mut c = Client::enabled(&["file:///a.js"]);
    c.ok(
        "Debugger.setBreakpointByUrl",
        r#"{"url":"file:///a.js","lineNumber":3}"#,
    );
    c.pause(PauseReason::Breakpoint, &[103]);
    c.engine.calls();
    c.agent.detach(&mut c.engine);
    assert!(!c.agent.is_attached());
    assert_eq!(c.engine.calls(), ["disconnect", "release all"]);
    assert_eq!(c.go(), Some(GoOn::Resume));
    // Nobody gets an event now, and a pause has no client.
    assert!(!c.agent.events().wanted());
    c.agent.events().console("log", Vec::new(), 0.0, None);
    assert!(
        !c.agent
            .paused(&mut c.engine, PauseReason::DebuggerStatement, &[], None)
    );
    assert_eq!(c.events().0, <[String; 0]>::default());
    // The next client starts with nothing: the breakpoint is not there.
    c.engine.calls();
    c.agent.attach(&c.engine);
    c.ok("Debugger.enable", "{}");
    c.ok(
        "Debugger.setBreakpointByUrl",
        r#"{"url":"file:///a.js","lineNumber":3}"#,
    );
    assert_eq!(
        c.engine.calls(),
        ["connect", "active false", "active true", "arm 1 3 None"]
    );
}

#[test]
fn the_debugger_domain_goes_off_in_a_pause() {
    let mut c = Client::enabled(&["file:///a.js"]);
    c.pause(PauseReason::DebuggerStatement, &[]);
    c.ok("Debugger.disable", "{}");
    assert_eq!(c.go(), Some(GoOn::Resume));
}

#[test]
fn events_of_the_runtime_domain() {
    let mut c = Client::new(Start::Running, &[]);
    let events = c.agent.events();
    events.console("log", vec![number(1)], 5.0, None);
    events.thrown(number(1), 5.0);
    events.context_gone();
    assert_eq!(c.events().0, <[String; 0]>::default());
    c.ok("Runtime.enable", "{}");
    c.events();
    events.console("log", vec![number(1)], 5.5, None);
    let (names, params) = c.events();
    assert_eq!(names, ["Runtime.consoleAPICalled"]);
    assert_eq!(
        text(&params),
        r#"{"type":"log","args":[{"type":"number","value":1}],"executionContextId":1,"timestamp":5.5}"#
    );
    events.thrown(number(1), 5.0);
    events.context_gone();
    assert_eq!(
        c.events().0,
        [
            "Runtime.exceptionThrown",
            "Runtime.executionContextDestroyed"
        ]
    );
    c.agent.refuse(r#"{"id":3,"method":"Runtime.enable"}"#);
    let answer = c.read().unwrap();
    assert_eq!(answer.get("id"), Some(&3.into()));
    assert_eq!(error_of(&answer), server("The program ended"));
    let details = agent::exception_details(number(1), None);
    assert_eq!(details.get("text"), Some(&"Uncaught".into()));
}

/// What `node inspect` sends at its start (`lib/internal/debugger/inspect_repl.js`).
#[test]
fn the_start_of_the_node_client() {
    let mut c = Client::new(Start::Waiting, &["file:///a.js"]);
    for (method, params) in [
        ("Runtime.enable", "{}"),
        ("Profiler.enable", "{}"),
        ("Profiler.setSamplingInterval", r#"{"interval":100}"#),
        ("Debugger.enable", "{}"),
        ("Debugger.setAsyncCallStackDepth", r#"{"maxDepth":0}"#),
        ("Debugger.setBlackboxPatterns", r#"{"patterns":[]}"#),
        ("Debugger.setPauseOnExceptions", r#"{"state":"none"}"#),
        ("Runtime.runIfWaitingForDebugger", "{}"),
    ] {
        c.ok(method, params);
    }
    assert!(!c.agent.is_waiting());
}

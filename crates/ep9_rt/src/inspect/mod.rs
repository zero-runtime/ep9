//! The debugger of a program: `--inspect` and `--inspect-brk` (M4 exit 5; H24).
//!
//! ```text
//!  client ──TCP──► server.rs: threads ──► Inbox ──ring: DebugHandle, Waker──┐
//!     ▲                                                                     ▼  isolate thread
//!     └── Outbox ◄── Events ◄── ep9_inspector::agent ◄── Endpoint::serve ──┤ (a) before_entry: --inspect-brk
//!                                   │  ▲                                    │ (b) VmHost::polled: the idle loop
//!                                   ▼  │ Engine (engine.rs)                 │ (c) DebugHost::poll: bytecode polls
//!                               ep9_vm::debug ──DebugHost: paused, script───┘ (d) DebugHost::paused
//! ```
//!
//! [`Endpoint`] is the [`DebugHost`] of the isolate. With no `--inspect` flag there is none, and the
//! runtime tests one empty cell at a POLL of the loop and at a `console` call.
//!
//! | Unit | For the client |
//! |---|---|
//! | a file that the loader read; `[eval]`; a `vm.Script` | a script; an absolute path gives a `file:` URL |
//! | a CommonJS module | without the wrapper around it: function 0 is not the program's |
//! | eval code and `Function()` texts of a script above | a script with no URL |
//! | the runtime's own scripts (`node:`, `ep9:`, the boot script) | nothing: no pause, no frame |
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod engine;
mod flags;
mod server;

use std::cell::{Cell, RefCell};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ep9_bytecode::DebugInfo;
use ep9_frontend::{DebugGoal, Strictness};
use ep9_inspector::agent::{Agent, Events, GoOn};
use ep9_inspector::guard::Id;
use ep9_inspector::json::Json;
use ep9_inspector::session::{PauseReason, Start, StepKind};
use ep9_vm::debug::{DebugCx, DebugHandle, DebugHost, Debugger, Go, ScriptNote, UnitNote, Why};
use ep9_vm::{Args, Cx, Exception, Isolate};

use crate::loop_::Turn;
use crate::module::{BOOT_NAME, WRAP_NAME, cjs, file_url};
use crate::state::{self, Shared};
use crate::turn::{EntryJob, VmHost};
use engine::{CONSOLE_GROUP, Describer, Handles, Running, Stopped};
pub(crate) use flags::Flags;
use flags::HOST;
pub use flags::InspectOptions;
use server::{Inbox, Item, Outbox, Program, Server};

/// The isolate thread looks for a termination this often while it waits for the client.
const SLICE: Duration = Duration::from_millis(100);

/// Which unit is the entry, if the entry is a script: it compiles without a completion value, and the
/// registers of its function 0 are other ones than those of a `vm.Script` of the same text.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryScript {
    /// The entry is no script.
    None,
    /// The next script unit.
    Next,
    Unit(u32),
}

/// The debugger of a runtime.
pub(crate) struct Endpoint {
    agent: RefCell<Agent>,
    events: Events,
    handles: RefCell<Handles>,
    inbox: Arc<Inbox>,
    outbox: RefCell<Option<Outbox>>,
    /// Scripts that a text of the client loaded: the agent hears of them after its answer.
    late: RefCell<Vec<u32>>,
    entry: Cell<EntryScript>,
    _server: Server,
}

/// Starts the endpoint of `shared`'s runtime. If it cannot listen, a line on stderr says so and the
/// program runs with no debugger, as in node.
pub(crate) fn start(o: &InspectOptions, isolate: &mut Isolate, shared: &Shared) {
    let bits = || u128::from(RandomState::new().build_hasher().finish());
    let id = Id::new(bits() << 64 | bits());
    let file = shared.proc.argv.get(1).cloned();
    let program = Program {
        id: id.clone(),
        title: file.clone().unwrap_or_else(|| "[eval]".to_owned()),
        url: file.map_or_else(String::new, |f| url_of(&f)),
    };
    let handle: Arc<OnceLock<DebugHandle>> = Arc::default();
    let (bell, waker) = (Arc::clone(&handle), shared.lp.waker());
    let inbox = Arc::new(Inbox::new(Box::new(move || {
        if let Some(h) = bell.get() {
            h.request();
        }
        waker.wake();
    })));
    let server = match Server::start(o.port, program, Arc::clone(&inbox)) {
        Ok(server) => server,
        Err(e) => {
            let why = match e.kind() {
                std::io::ErrorKind::AddrInUse => "address already in use".to_owned(),
                _ => e.to_string(),
            };
            let port = o.port;
            let text = format!("Starting inspector on {HOST}:{port} failed: {why}");
            shared.out.error_line(&text);
            return;
        }
    };
    let address = server.address();
    let start = if o.brk {
        Start::Waiting
    } else {
        Start::Running
    };
    let name = format!("{}[{}]", shared.proc.exec_path, std::process::id());
    let agent = Agent::new(start, &name, id.as_str());
    let inspector = Rc::new(Endpoint {
        events: agent.events(),
        agent: RefCell::new(agent),
        handles: RefCell::default(),
        inbox,
        outbox: RefCell::default(),
        late: RefCell::default(),
        entry: Cell::new(EntryScript::None),
        _server: server,
    });
    let host = Rc::clone(&inspector) as Rc<dyn DebugHost>;
    let _ = handle.set(isolate.attach_debugger(host));
    // A client that came before the handle was there.
    if let Some(h) = handle.get() {
        h.request();
    }
    let _ = shared.inspect.set(inspector);
    let id = id.as_str();
    shared
        .out
        .error_line(&format!("Debugger listening on ws://{address}/{id}"));
}

fn url_of(file: &str) -> String {
    let is_path = std::path::Path::new(file).is_absolute();
    let url = is_path.then(|| file_url(file, cfg!(windows))).flatten();
    url.unwrap_or_else(|| file.to_owned())
}

/// The milliseconds since 1970.
fn now() -> f64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.map_or(0.0, |t| t.as_secs_f64() * 1000.0)
}

impl Endpoint {
    /// The client sent something.
    pub(crate) fn has_items(&self) -> bool {
        !self.inbox.is_empty()
    }

    /// The next thing that the client sent, if it is there. Before the first statement it can be one
    /// to wait for.
    fn next_item(&self) -> Option<Item> {
        let item = self.inbox.pop();
        if item.is_some() || !self.agent.borrow().expects_enable() {
            return item;
        }
        self.inbox.wait(SLICE);
        let item = self.inbox.pop();
        if item.is_none() {
            self.agent.borrow_mut().drop_first_pause();
        }
        item
    }

    /// Serves what the client sent, up to a message that lets the program go on.
    fn serve(&self, cx: &mut DebugCx<'_, '_>) -> Option<GoOn> {
        while let Some(item) = self.next_item() {
            let mut engine = Stopped {
                cx,
                handles: &self.handles,
            };
            // `script` and `script_loaded` can come inside of these calls, a pause cannot.
            let mut agent = self.agent.borrow_mut();
            match item {
                Item::Attach(outbox) => {
                    *self.outbox.borrow_mut() = Some(outbox);
                    agent.attach(&engine);
                    if let Some(shared) = state::current() {
                        shared.out.error_line("Debugger attached.");
                    }
                }
                Item::Text(text) => agent.message(&mut engine, &text),
                Item::Detach => {
                    agent.detach(&mut engine);
                    self.outbox.take();
                }
            }
            for id in self.late.take() {
                agent.script_loaded(&engine, id);
            }
            let go = agent.take_go(&mut engine);
            drop(agent);
            self.send();
            if go.is_some() {
                return go;
            }
        }
        None
    }

    fn send(&self) {
        let texts = self.events.take();
        if let Some(out) = &*self.outbox.borrow() {
            for text in texts {
                out.text(&text);
            }
        }
    }

    /// The program ended: the client hears of it, and the process stays until the client is gone (it
    /// may still read what it got), as in node.
    pub(crate) fn end(&self, shared: &Shared) {
        let mut said = false;
        loop {
            while let Some(item) = self.inbox.pop() {
                match item {
                    Item::Attach(outbox) => {
                        *self.outbox.borrow_mut() = Some(outbox);
                    }
                    Item::Text(text) => {
                        self.agent.borrow_mut().refuse(&text);
                        self.send();
                    }
                    Item::Detach => {
                        self.outbox.take();
                    }
                }
            }
            if self.outbox.borrow().is_none() {
                return;
            }
            if !said {
                said = true;
                self.events.context_gone();
                self.send();
                let text = "Waiting for the debugger to disconnect...";
                shared.out.error_line(text);
            }
            self.inbox.wait(SLICE);
        }
    }

    /// The event of a `console` call with the frames of the program.
    fn console(&self, cx: &mut Cx<'_>, kind: &str, args: Vec<Json>) {
        let mut frames: Vec<Json> = Vec::new();
        if let Some(debugger) = cx.debugger() {
            for f in debugger.stack().into_iter().take(10) {
                let id = f.place.script;
                frames.push(Json::object([
                    ("functionName", Some(f.function.into())),
                    ("scriptId", Some(id.to_string().into())),
                    ("url", debugger.script(id).map(|s| s.url.into())),
                    ("lineNumber", Some(f.place.line.into())),
                    ("columnNumber", Some(f.place.column.into())),
                ]));
            }
        }
        let stack = Json::object([("callFrames", Some(frames.into()))]);
        self.events.console(kind, args, now(), Some(stack));
        self.send();
    }

    fn is_own(file: &str) -> bool {
        file.is_empty()
            || file.starts_with("node:")
            || file.starts_with("ep9:")
            || file == BOOT_NAME
            || file == WRAP_NAME
    }
}

impl DebugHost for Endpoint {
    fn script(&self, unit: &UnitNote<'_>) -> Option<ScriptNote> {
        if let Some(caller) = unit.eval {
            return caller.script.map(|_| ScriptNote::default());
        }
        if Self::is_own(unit.file) {
            return None;
        }
        let (head, tail) = match cjs::wrapper_of(unit.source) {
            Some(wrapper) if !unit.module => wrapper,
            _ => (0, 0),
        };
        if !unit.module && head == 0 && self.entry.get() == EntryScript::Next {
            self.entry.set(EntryScript::Unit(unit.unit));
        }
        Some(ScriptNote {
            url: url_of(unit.file),
            head,
            tail,
        })
    }

    fn script_loaded(&self, debugger: &Debugger<'_>, script: u32) {
        match self.agent.try_borrow_mut() {
            Ok(mut agent) => {
                agent.script_loaded(&Running(debugger), script);
                drop(agent);
                self.send();
            }
            Err(_) => self.late.borrow_mut().push(script),
        }
    }

    fn debug_info(&self, unit: &UnitNote<'_>) -> Option<DebugInfo> {
        let goal = if let Some(eval) = unit.eval {
            eval.context.map_or(DebugGoal::Function, DebugGoal::Eval)
        } else if unit.module {
            DebugGoal::Module
        } else if self.entry.get() == EntryScript::Unit(unit.unit) {
            DebugGoal::Script(Strictness::Sloppy)
        } else {
            DebugGoal::ScriptWithCompletion(Strictness::Sloppy)
        };
        ep9_frontend::debug_info(unit.source, goal).ok()
    }

    fn poll(&self, cx: &mut DebugCx<'_, '_>) {
        while self.serve(cx).is_some() {}
    }

    fn paused(&self, cx: &mut DebugCx<'_, '_>, why: &Why) -> Go {
        let (reason, hits) = match why {
            Why::Start => (PauseReason::BreakOnStart, &[][..]),
            Why::Breakpoints(ids) => (PauseReason::Breakpoint, &ids[..]),
            Why::DebuggerStatement => (PauseReason::DebuggerStatement, &[][..]),
            Why::Step => (PauseReason::Step, &[][..]),
            Why::Request => (PauseReason::PauseRequest, &[][..]),
            Why::Exception { rejects: true, .. } => (PauseReason::PromiseRejection, &[][..]),
            Why::Exception { rejects: false, .. } => (PauseReason::Exception, &[][..]),
        };
        let mut engine = Stopped {
            cx,
            handles: &self.handles,
        };
        let exception = match (why, engine.cx.exception()) {
            (Why::Exception { uncaught, .. }, Some(v)) => Some((engine.thrown(v), *uncaught)),
            _ => None,
        };
        let is_wanted = {
            let mut agent = self.agent.borrow_mut();
            agent.paused(&mut engine, reason, hits, exception)
        };
        self.send();
        if !is_wanted {
            return Go::Resume;
        }
        loop {
            // (Later items are for the program that runs: their ring asked for a poll.)
            if let Some(go) = self.serve(cx) {
                return match go {
                    GoOn::Resume => Go::Resume,
                    GoOn::Step(StepKind::Into) => Go::Into,
                    GoOn::Step(StepKind::Over) => Go::Over,
                    GoOn::Step(StepKind::Out) => Go::Out,
                };
            }
            if cx.is_terminating() {
                return Go::Resume;
            }
            self.inbox.wait(SLICE);
        }
    }
}

/// Before `job` runs. With `--inspect-brk` it waits until the client says that the program starts.
/// [`Turn::Exit`]: a text of the client ended the program.
pub(crate) fn before_entry(host: &mut VmHost<'_>, job: &EntryJob) -> Turn {
    let Some(inspector) = state::current().and_then(|s| s.inspect.get().map(Rc::clone)) else {
        return Turn::Continue;
    };
    if matches!(job, EntryJob::Script { .. } | EntryJob::Eval { .. }) {
        inspector.entry.set(EntryScript::Next);
    }
    while inspector.agent.borrow().is_waiting() {
        inspector.inbox.wait(SLICE);
        if inspector.has_items()
            && let Turn::Exit(status) = host.serve_debugger()
        {
            return Turn::Exit(status);
        }
    }
    let is_break = inspector.agent.borrow_mut().take_break_on_start();
    if is_break {
        return host.turn(|cx, _| {
            if let Some(debugger) = cx.debugger() {
                debugger.break_on_start();
            }
            Ok(())
        });
    }
    Turn::Continue
}

/// The inspector of this thread, if a client wants the events of the Runtime domain.
fn listening() -> Option<Rc<Endpoint>> {
    let inspector = Rc::clone(state::current()?.inspect.get()?);
    inspector.events.wanted().then_some(inspector)
}

/// A call of a `console` method with the arguments from `from` on. The event has V8's name of the
/// method.
pub(crate) fn console<'s>(cx: &mut Cx<'s>, args: &Args<'s>, from: usize) {
    let Some(inspector) = listening() else {
        return;
    };
    let name = cx.initial_name(args.callee());
    let name = name.and_then(|n| engine::quiet(cx, |cx| cx.to_rust_string(n)));
    let name = name.unwrap_or_default();
    let mut d = Describer {
        handles: &inspector.handles,
        group: CONSOLE_GROUP.to_owned(),
        preview: true,
        made: Vec::new(),
    };
    let mut list: Vec<Json> = Vec::new();
    for i in from..args.len() {
        list.push(d.describe(cx, args.get(i)));
    }
    let old = inspector.handles.borrow_mut().old_console(&d.made);
    if let Some(debugger) = cx.debugger() {
        for id in old {
            debugger.release(id);
        }
    }
    let kind = match name.as_str() {
        "warn" => "warning",
        "group" => "startGroup",
        "groupCollapsed" => "startGroupCollapsed",
        "groupEnd" => "endGroup",
        name => name,
    };
    inspector.console(cx, kind, list);
}

/// A line that a `console` method made by itself; `method`: its name.
pub(crate) fn console_text(cx: &mut Cx<'_>, method: &str, text: &str) {
    let Some(inspector) = listening() else {
        return;
    };
    let kind = match method {
        "timeLog" => "log",
        name => name,
    };
    let value = [
        ("type", Some("string".into())),
        ("value", Some(text.into())),
    ];
    inspector.console(cx, kind, vec![Json::object(value)]);
}

/// An error that ends the program, when its report is written.
/// `place`: the lines that show where a text does not compile, if its stack has none.
pub(crate) fn thrown(e: &Exception, place: Option<&str>) {
    let Some(inspector) = listening() else {
        return;
    };
    let text = e.stack.as_deref().unwrap_or(&e.message);
    let text = place.map_or_else(|| text.to_owned(), |p| format!("{p}\n\n{text}"));
    let value = Json::object([
        ("type", Some("object".into())),
        ("subtype", Some("error".into())),
        ("className", Some("Error".into())),
        ("description", Some(text.into())),
    ]);
    inspector.events.thrown(value, now());
    inspector.send();
}

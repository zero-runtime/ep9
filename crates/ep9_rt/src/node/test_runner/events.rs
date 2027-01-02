//! `TestsStream`: the stream of the events of a run (node's `lib/internal/test_runner/tests_stream.js`), and what
//! each event has in it.

use ep9_vm::{Args, Cx, HostTable, JsResult, Local};

use super::config::number_text;
use super::tree::{self, J, Kind, Test};
use super::{
    Data, Item, V, at, calls, data, func, invoke, item, length, none, object, push, snapshot,
};

/// The three events that say only which test it is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Event {
    Enqueue,
    Dequeue,
    Start,
}

impl Event {
    fn name(self) -> &'static str {
        match self {
            Event::Enqueue => "test:enqueue",
            Event::Dequeue => "test:dequeue",
            Event::Start => "test:start",
        }
    }
}

// ---- the class -------------------------------------------------------------------------------------------

fn table(t: &mut HostTable) {
    t.file("node:internal/test_runner/tests_stream");
    t.class("TestsStream", 0, new_stream);
    t.method("_read", 0, read);
}

/// The class is made at the first root.
pub(super) fn make(_cx: &mut Cx<'_>, _d: Data<'_>) -> JsResult<()> {
    Ok(())
}

fn class<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<V<'s>> {
    let made = d.item(cx, Item::Stream);
    if !made.is_undefined() {
        return Ok(made);
    }
    let stream = super::module(cx, "node:stream")?;
    let parent = calls::read(cx, stream, "Readable")?;
    let class = cx.new_host_class(table, d.value(), parent.as_function())?;
    d.put(cx, Item::Stream, class)?;
    Ok(class.into())
}

fn new_stream<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let options = object(
        cx,
        &[
            ("objectMode", Local::boolean(true)),
            ("highWaterMark", Local::number(9_007_199_254_740_991.0)),
        ],
    )?;
    let o = cx.construct_super(args.callee(), &[options.into()], new_target)?;
    let id = d.key(cx, Item::Id)?;
    cx.private_define(o, id, args.get(0));
    Ok(o.into())
}

/// The stream of a new root.
pub(super) fn give_stream(cx: &mut Cx<'_>, root: Test) -> JsResult<()> {
    let d = data(cx)?;
    let class = class(cx, d)?;
    let stream = calls::construct(cx, class, &[root.value()])?;
    root.set(cx, J::Stream, stream)
}

fn read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let id = d.key(cx, Item::Id)?;
    let root = Test::of(cx.private_get(this, id).unwrap_or(none()));
    root.harness(|h| h.can_push = true);
    let list = root.js(cx, J::Buffer)?;
    if list.is_undefined() {
        return Ok(none());
    }
    root.set(cx, J::Buffer, none())?;
    for i in 0..length(cx, list) {
        let message = at(cx, list, i)?;
        try_push(cx, root, message)?;
    }
    Ok(none())
}

/// `this.#tryPush(message)`.
fn try_push<'s>(cx: &mut Cx<'s>, root: Test, message: V<'s>) -> JsResult<()> {
    if !root.harness(|h| h.can_push) {
        let mut list = root.js(cx, J::Buffer)?;
        if list.is_undefined() {
            list = cx.new_record(&[]).into();
            root.set(cx, J::Buffer, list)?;
        }
        return push(cx, list, message);
    }
    let stream = root.js(cx, J::Stream)?;
    let can = invoke(cx, stream, "push", &[message])?;
    let can = cx.to_boolean(can);
    root.harness(|h| h.can_push = can);
    Ok(())
}

/// `reporter[kEmitMessage](type, data)`.
pub(super) fn emit<'s>(cx: &mut Cx<'s>, root: Test, kind: V<'s>, data: V<'s>) -> JsResult<()> {
    let stream = root.js(cx, J::Stream)?;
    super::report::note_rerun(cx, root, kind, data)?;
    invoke(cx, stream, "emit", &[kind, data])?;
    let message = cx.new_object();
    calls::add(cx, message, "type", kind)?;
    calls::add(cx, message, "data", data)?;
    try_push(cx, root, message.into())
}

// ---- the events ------------------------------------------------------------------------------------------

/// The members of an event. They stand on the stack, where the collector finds them.
pub(super) struct EventRow<'s> {
    n: usize,
    all: [(&'static str, V<'s>); 16],
}

impl<'s> EventRow<'s> {
    pub(super) fn new() -> EventRow<'s> {
        EventRow {
            n: 0,
            all: [("", Local::undefined()); 16],
        }
    }

    pub(super) fn add(&mut self, name: &'static str, v: V<'s>) {
        if let Some(one) = self.all.get_mut(self.n) {
            *one = (name, v);
            self.n += 1;
        }
    }

    fn number(&mut self, name: &'static str, n: u32) {
        self.add(name, Local::number(f64::from(n)));
    }

    /// `...loc`.
    pub(super) fn place(&mut self, cx: &mut Cx<'s>, test: Test) -> JsResult<()> {
        if let Some(loc) = test.get(|n| n.loc.clone()) {
            self.number("line", loc.line);
            self.number("column", loc.column);
            let file = file_text(cx, test)?;
            self.add("file", file);
        }
        Ok(())
    }

    fn ids(&mut self, test: Test) {
        let (id, parent) = test.get(|n| (n.test_id, n.parent));
        self.number("testId", id);
        let parent = parent.map(|p| p.get(|p| p.test_id));
        self.add(
            "parentId",
            parent.map_or(none(), |id| Local::number(f64::from(id))),
        );
    }

    fn tags(&mut self, cx: &mut Cx<'s>, test: Test) -> JsResult<()> {
        let tags = test
            .get(|n| Some(std::rc::Rc::clone(&n.tags)))
            .unwrap_or_default();
        let list = match tags.is_empty() {
            true => cx.new_array(),
            false => calls::texts(cx, &mut tags.iter().map(String::as_str))?,
        };
        self.add("tags", list.into());
        Ok(())
    }

    pub(super) fn send(&self, cx: &mut Cx<'s>, root: Test, kind: &str) -> JsResult<()> {
        let o = self.object(cx)?;
        let kind = cx.key(kind).value();
        emit(cx, root, kind, o)
    }

    pub(super) fn object(&self, cx: &mut Cx<'s>) -> JsResult<V<'s>> {
        Ok(object(cx, self.all.get(..self.n).unwrap_or_default())?.into())
    }
}

/// The path of the file of a test, made once for the tests of a file.
pub(super) fn file_text<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<V<'s>> {
    let made = test.js(cx, J::File)?;
    if !made.is_undefined() {
        return Ok(made);
    }
    let Some(loc) = test.get(|n| n.loc.clone()) else {
        return Ok(none());
    };
    let like = test
        .parent()
        .filter(|p| p.get(|p| p.loc.as_ref().is_some_and(|l| l.file == loc.file)));
    let file = match like {
        Some(parent) => file_text(cx, parent)?,
        None => calls::text(cx, &loc.file)?,
    };
    test.set(cx, J::File, file)?;
    Ok(file)
}

/// The root whose stream gets the events of `test`. `None`: nobody reads them.
fn reader(test: Test) -> Option<Test> {
    test.get(|n| (!n.filtered && !n.silent && n.hook.is_none()).then_some(n.root))
}

pub(super) fn tell_simple(cx: &mut Cx<'_>, test: Test, event: Event, kind: Kind) -> JsResult<()> {
    let Some(root) = reader(test) else {
        return Ok(());
    };
    let mut row = EventRow::new();
    row.number("nesting", test.get(|n| n.nesting));
    let name = test.name(cx)?;
    row.add("name", name);
    if event != Event::Start {
        row.add("type", cx.key(kind.text()).value());
    }
    row.ids(test);
    row.tags(cx, test)?;
    row.place(cx, test)?;
    row.send(cx, root, event.name())
}

/// `this.reportStarted()`: those above come first.
fn tell_started(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    let Some(parent) = test.parent() else {
        return Ok(());
    };
    if test.edit(|n| std::mem::replace(&mut n.started, true)) {
        return Ok(());
    }
    tell_started(cx, parent)?;
    tell_simple(cx, test, Event::Start, Kind::Test)
}

/// `this.report()`.
pub(super) fn report(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    if test.get(|n| n.kind) == Kind::File && super::runner::end_of_file(cx, test)? {
        return Ok(());
    }
    count(test);
    let subtests = test.get(|n| (n.reported_subtests, n.subtests.first().copied()));
    match subtests {
        (n, Some(first)) if n > 0 => {
            if let Some(root) = reader(test) {
                plan(cx, root, test, first.get(|f| f.nesting), n)?;
            }
        }
        _ => tell_started(cx, test)?,
    }
    let Some(root) = reader(test) else {
        return Ok(());
    };
    let kind = match test.get(|n| n.passed) {
        true => "test:pass",
        false => "test:fail",
    };
    let row = result(cx, test, false)?;
    row.send(cx, root, kind)?;
    tell_diagnostics(cx, root, test)
}

fn plan(cx: &mut Cx<'_>, root: Test, test: Test, nesting: u32, n: u32) -> JsResult<()> {
    let mut row = EventRow::new();
    row.number("nesting", nesting);
    row.number("count", n);
    row.place(cx, test)?;
    row.send(cx, root, "test:plan")
}

fn tell_diagnostics(cx: &mut Cx<'_>, root: Test, test: Test) -> JsResult<()> {
    let list = test.js(cx, J::Diagnostics)?;
    for i in 0..length(cx, list) {
        let message = at(cx, list, i)?;
        diagnostic(cx, root, test, message)?;
    }
    Ok(())
}

fn diagnostic<'s>(cx: &mut Cx<'s>, root: Test, test: Test, message: V<'s>) -> JsResult<()> {
    let mut row = EventRow::new();
    row.number("nesting", test.get(|n| n.nesting));
    row.add("message", message);
    row.add("level", cx.key("info").value());
    row.place(cx, test)?;
    row.send(cx, root, "test:diagnostic")
}

/// `reporter.complete(..)`.
pub(super) fn complete(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    let Some(root) = reader(test) else {
        return Ok(());
    };
    let row = result(cx, test, true)?;
    row.send(cx, root, "test:complete")
}

/// `getReportDetails()` and the members around it, for `test:pass`, `test:fail` and `test:complete`.
fn result<'s>(cx: &mut Cx<'s>, test: Test, is_complete: bool) -> JsResult<EventRow<'s>> {
    let mut row = EventRow::new();
    let name = test.name(cx)?;
    row.add("name", name);
    row.number("nesting", test.get(|n| n.nesting));
    row.number("testNumber", test.get(|n| n.test_number));
    row.ids(test);
    let mut details = EventRow::new();
    details.add("duration_ms", Local::number(tree::duration(test)));
    let (kind, passed) = test.get(|n| (n.kind, n.passed));
    details.add("type", cx.key(kind.text()).value());
    if !passed {
        let error = test.js(cx, J::Error)?;
        let error = if error.is_undefined() {
            Local::null()
        } else {
            error
        };
        details.add("error", error);
    }
    let (attempt, on) = test.get(|n| (n.attempt, n.passed_attempt));
    if let Some(n) = attempt {
        details.number("attempt", n);
    }
    if let Some(n) = on {
        details.add("passed_on_attempt", Local::number(n));
    }
    let class = class_name(cx, test)?;
    if let Some(class) = class {
        details.add("classname", class);
    }
    if is_complete {
        details.add("passed", Local::boolean(passed));
    }
    let details = details.object(cx)?;
    row.add("details", details);
    row.tags(cx, test)?;
    if let Some(class) = class.filter(|_| !is_complete) {
        row.add("classname", class);
    }
    row.place(cx, test)?;
    let (skipped, todo, expected) = test.get(|n| (n.skipped, n.todo, n.expect_failure));
    let yes = Local::boolean(true);
    if skipped || todo {
        let message = test.js(cx, J::Message)?;
        let message = if message.is_undefined_or_null() {
            yes
        } else {
            message
        };
        row.add(if skipped { "skip" } else { "todo" }, message);
    } else if expected {
        let label = test.js(cx, J::Label)?;
        let label = if label.is_undefined_or_null() {
            yes
        } else {
            label
        };
        row.add("expectFailure", label);
    }
    Ok(row)
}

/// The names of the tests above, for the reporter `junit`: `outer.inner`.
fn class_name<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<Option<V<'s>>> {
    let mut text = String::new();
    let mut above = test.parent();
    while let Some(t) = above.filter(|t| t.parent().is_some()) {
        let name = t.name(cx)?;
        let name = super::show(cx, name)?;
        text = match text.is_empty() {
            true => name,
            false => format!("{name}.{text}"),
        };
        above = t.parent();
    }
    match text.is_empty() {
        true => Ok(None),
        false => calls::text(cx, &text).map(Some),
    }
}

/// `countCompletedTest(test)`.
pub(super) fn count(test: Test) {
    let (nesting, kind, passed, todo, skipped, cancelled) =
        test.get(|n| (n.nesting, n.kind, n.passed, n.todo, n.skipped, n.cancelled));
    let root = test.root();
    root.harness(|h| {
        add_one(
            h,
            nesting == 0,
            kind == Kind::Suite,
            [passed, todo, skipped, cancelled],
        );
    });
}

/// The same for a test that a child process tells of.
pub(super) fn add_one(
    h: &mut tree::Root,
    is_top: bool,
    is_suite: bool,
    [passed, todo, skipped, cancelled]: [bool; 4],
) {
    h.counts.top_level += u32::from(is_top);
    if is_suite {
        h.counts.suites += 1;
        h.success &= passed || todo;
        return;
    }
    let place = if skipped {
        &mut h.counts.skipped
    } else if todo {
        &mut h.counts.todo
    } else if cancelled {
        h.success = false;
        &mut h.counts.cancelled
    } else if passed {
        &mut h.counts.passed
    } else {
        h.success = false;
        &mut h.counts.failed
    };
    *place += 1;
    h.counts.tests += 1;
}

/// `test.log(message, data)`.
pub(super) fn log<'s>(cx: &mut Cx<'s>, test: Test, message: V<'s>, data: V<'s>) -> JsResult<()> {
    let Some(root) = reader(test) else {
        return Ok(());
    };
    let mut row = EventRow::new();
    let name = test.name(cx)?;
    row.add("name", name);
    row.number("nesting", test.get(|n| n.nesting));
    row.ids(test);
    row.add("message", message);
    row.add("data", data);
    row.place(cx, test)?;
    row.send(cx, root, "test:log")
}

/// An `after` hook of the root failed: it counts as a test of its own (node's `TestHook.postRun`).
pub(super) fn hook_failed<'s>(
    cx: &mut Cx<'s>,
    root: Test,
    hook: Test,
    error: V<'s>,
) -> JsResult<()> {
    let n = root.get(|r| r.subtests.len());
    let file = file_text(cx, hook)?;
    let mut details = EventRow::new();
    details.add("duration_ms", Local::number(tree::duration(hook)));
    details.add("error", error);
    let details = details.object(cx)?;
    let mut row = EventRow::new();
    row.add("name", file);
    row.number("nesting", 0);
    row.number("testNumber", u32::try_from(n).unwrap_or(0) + 1);
    row.add("testId", none());
    row.add("parentId", none());
    row.add("details", details);
    row.tags(cx, root)?;
    row.place(cx, hook)?;
    row.send(cx, root, "test:fail")
}

/// The report of the root: `postRun` of the test with no parent.
pub(super) fn end_of_run(cx: &mut Cx<'_>, root: Test) -> JsResult<()> {
    let n = root.harness(|h| h.counts.top_level);
    plan(cx, root, root, root.get(|r| r.nesting), n)?;
    snapshot::write_files(cx, root)?;
    tell_diagnostics(cx, root, root)?;
    let counts = root.harness(|h| h.counts);
    let duration = tree::duration(root);
    let time = number_text(cx, duration)?;
    for (name, n) in [
        ("tests", counts.tests),
        ("suites", counts.suites),
        ("pass", counts.passed),
        ("fail", counts.failed),
        ("cancelled", counts.cancelled),
        ("skipped", counts.skipped),
        ("todo", counts.todo),
    ] {
        let text = calls::text(cx, &format!("{name} {n}"))?;
        diagnostic(cx, root, root, text)?;
    }
    let text = calls::text(cx, &format!("duration_ms {time}"))?;
    diagnostic(cx, root, root, text)?;
    let success = root.harness(|h| h.success);
    let file = file_text(cx, root)?;
    summary(cx, root, success, counts, duration, file)?;
    super::report::end_reruns(cx, root)?;
    try_push(cx, root, Local::null())
}

/// `reporter.summary(..)`.
pub(super) fn summary<'s>(
    cx: &mut Cx<'s>,
    root: Test,
    success: bool,
    counts: tree::Counts,
    duration: f64,
    file: V<'s>,
) -> JsResult<()> {
    let mut all = EventRow::new();
    for (name, n) in [
        ("tests", counts.tests),
        ("failed", counts.failed),
        ("passed", counts.passed),
        ("cancelled", counts.cancelled),
        ("skipped", counts.skipped),
        ("todo", counts.todo),
        ("topLevel", counts.top_level),
        ("suites", counts.suites),
    ] {
        all.number(name, n);
    }
    let all = all.object(cx)?;
    let mut row = EventRow::new();
    row.add("success", Local::boolean(success));
    row.add("counts", all);
    row.add("duration_ms", Local::number(duration));
    row.add("file", file);
    row.send(cx, root, "test:summary")
}

/// `reporter.interrupted(findRunningTests(root))`. False: no test runs.
pub(super) fn interrupted(cx: &mut Cx<'_>, root: Test) -> JsResult<bool> {
    let list = cx.new_array();
    find_running(cx, root, list.into())?;
    if length(cx, list.into()) == 0 {
        return Ok(false);
    }
    let mut row = EventRow::new();
    row.add("tests", list.into());
    row.send(cx, root, "test:interrupted")?;
    Ok(true)
}

/// The tests that run now and have no test below them that runs.
fn find_running<'s>(cx: &mut Cx<'s>, test: Test, list: V<'s>) -> JsResult<()> {
    let (runs, n, active) =
        test.get(|n| (n.start.is_some() && !n.finished, n.subtests.len(), n.active));
    if !runs {
        return Ok(());
    }
    for i in 0..n {
        if let Some(sub) = test.get(|n| n.subtests.get(i).copied()) {
            find_running(cx, sub, list)?;
        }
    }
    if active != 0 || test.is_root() {
        return Ok(());
    }
    let mut row = EventRow::new();
    let name = test.name(cx)?;
    row.add("name", name);
    row.number("nesting", test.get(|n| n.nesting));
    let loc = test.get(|n| n.loc.clone());
    let file = file_text(cx, test)?;
    row.add("file", file);
    let number = |n: Option<u32>| n.map_or(none(), |n| Local::number(f64::from(n)));
    row.add("line", number(loc.as_ref().map(|l| l.line)));
    row.add("column", number(loc.as_ref().map(|l| l.column)));
    let o = row.object(cx)?;
    push(cx, list, o)
}

/// `globalRoot.reporter.on('test:summary', ..)`: a run that failed ends the process with 1.
pub(super) fn watch_summary(cx: &mut Cx<'_>, root: Test) -> JsResult<()> {
    let f = func(cx, on_summary, none());
    on(cx, root, "test:summary", f)
}

pub(super) fn on<'s>(cx: &mut Cx<'s>, root: Test, name: &str, f: V<'s>) -> JsResult<()> {
    let stream = root.js(cx, J::Stream)?;
    let name = calls::text(cx, name)?;
    invoke(cx, stream, "on", &[name, f])?;
    Ok(())
}

fn on_summary<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let success = calls::read(cx, args.get(0), "success")?;
    if !cx.to_boolean(success) {
        super::fail_process(cx)?;
    }
    Ok(none())
}

/// The store of the reporters: `test()` in one of them is an error.
pub(super) fn reporter_frame<'s>(cx: &mut Cx<'s>) -> JsResult<V<'s>> {
    let store = item(cx, Item::Store)?;
    crate::node::async_hooks::storage::frame_with(cx, store, Local::number(-1.0))
}

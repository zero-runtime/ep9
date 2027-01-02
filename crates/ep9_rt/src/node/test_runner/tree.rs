//! The tests: what each one is, and the steps that wait for nothing (node's `lib/internal/test_runner/test.js`).
//!
//! ```text
//!  create ─► start ─► a place is free ─► run (run.rs) ─► post_run ─► its turn to report ─► finalize ─► report
//!                 └─► pending: the parent takes it when a place is free
//!  waiting_on: the number of the test whose report comes next. A test that is done before its turn stays in `ready`.
//! ```

use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::time::Instant;

use ep9_vm::{Cx, JsArray, JsResult, Local, PropertyDescriptor};

use super::events::{self, Event};
use super::{
    Data, Item, V, at, calls, caught, config::Config, data, invoke, is_text, item, none, object,
    push, resolve, run, show, text_of, with,
};
use crate::node::errors::{self, validate};
use crate::node::inspect;

/// The largest delay of a timer (node's `TIMEOUT_MAX`).
pub(super) const TIMEOUT_MAX: f64 = 2_147_483_647.0;

/// What `err.failureType` says.
pub(super) mod why {
    pub(in super::super) const BOTH: &str = "callbackAndPromisePresent";
    pub(in super::super) const CANCELLED: &str = "cancelledByParent";
    pub(in super::super) const ABORTED: &str = "testAborted";
    pub(in super::super) const PARENT_DONE: &str = "parentAlreadyFinished";
    pub(in super::super) const SUBTESTS: &str = "subtestsFailed";
    pub(in super::super) const CODE: &str = "testCodeFailure";
    pub(in super::super) const TIMEOUT: &str = "testTimeoutFailure";
    pub(in super::super) const EXPECTED: &str = "expectedFailure";
    pub(in super::super) const HOOK: &str = "hookFailed";
    pub(in super::super) const CALLBACK: &str = "multipleCallbackInvocations";
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Kind {
    #[default]
    Test,
    Suite,
    Hook,
    File,
}

impl Kind {
    pub(super) fn text(self) -> &'static str {
        match self {
            Kind::Test | Kind::File => "test",
            Kind::Suite => "suite",
            Kind::Hook => "hook",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(super) enum HookKind {
    Before,
    After,
    BeforeEach,
    AfterEach,
}

impl HookKind {
    pub(super) const ALL: [HookKind; 4] = [
        HookKind::Before,
        HookKind::After,
        HookKind::BeforeEach,
        HookKind::AfterEach,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            HookKind::Before => "before",
            HookKind::After => "after",
            HookKind::BeforeEach => "beforeEach",
            HookKind::AfterEach => "afterEach",
        }
    }
}

/// `test.skip`, `test.todo`, ..: the option that the name of the function sets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Keyword {
    ExpectFailure,
    Skip,
    Todo,
    Only,
}

/// The option `only`: node tells `false` from "not given".
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Only {
    #[default]
    Unset,
    No,
    Yes,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Loc {
    pub(super) line: u32,
    pub(super) column: u32,
    pub(super) file: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Plan {
    pub(super) expected: f64,
    pub(super) actual: f64,
    /// `options.wait`: `None` = not given or false, `Some(None)` = for ever.
    pub(super) wait: Option<Option<f64>>,
}

/// The JS values of a test: the items of its record.
#[derive(Clone, Copy, Debug)]
#[repr(u8)]
pub(super) enum J {
    Name,
    Fn,
    Ctx,
    Error,
    Controller,
    OuterSignal,
    OuterListener,
    /// The text of `skip` or `todo`.
    Message,
    /// The label of `expectFailure` and what the error must match.
    Label,
    Match,
    Mock,
    /// `scope::keep`: the async context and ids of the test.
    Kept,
    /// Active stop promise(s) of this test (one promise, or a list for concurrent hooks).
    Stop,
    /// `subtestsPromise`.
    Done,
    /// The promise that `start` gave for a test that waits for a place.
    Pending,
    /// `buildSuite`.
    Build,
    PlanPromise,
    PlanTimer,
    Tags,
    /// A list of texts.
    Diagnostics,
    /// The context that a hook gets.
    HookCtx,
    /// The promise of the one run of a `before` or `after` hook.
    Ran,
    /// What the channels of `node:diagnostics_channel` get.
    Channel,
    PublishEnd,
    PublishError,
    Asserts,
    /// The text of its file, which each event has.
    File,
    // ---- a root -----------------------------------------------------------------------------------
    Stream,
    Bootstrap,
    BuildPhase,
    BuildSuites,
    Teardown,
    NamePatterns,
    SkipPatterns,
    PreviousRuns,
    /// What goes into the file of `--test-rerun-failures`.
    Reruns,
    OnUncaught,
    OnRejection,
    OnBeforeExit,
    OnSignal,
    /// The events that the stream could not take.
    Buffer,
    /// A child process: the events that wait for the turn of its file.
    Reports,
    Count,
}

/// A root and a file have all items, a test those before.
const TEST_ITEMS: usize = J::Stream as usize;

pub(super) struct Node {
    pub(super) kind: Kind,
    pub(super) parent: Option<Test>,
    pub(super) root: Test,
    pub(super) nesting: u32,
    pub(super) test_id: u32,
    pub(super) child_number: u32,
    pub(super) test_number: u32,
    pub(super) reported_subtests: u32,
    pub(super) concurrency: f64,
    pub(super) timeout: Option<f64>,
    pub(super) only: Only,
    pub(super) entry_file: Option<Rc<str>>,
    pub(super) loc: Option<Rc<Loc>>,
    pub(super) tags: Rc<[String]>,
    pub(super) filtered: bool,
    pub(super) by_name: bool,
    pub(super) by_tag: bool,
    pub(super) has_only: bool,
    pub(super) run_only: bool,
    pub(super) skipped: bool,
    pub(super) todo: bool,
    pub(super) expect_failure: bool,
    /// `expectFailure: true`: with no label and no check.
    pub(super) expect_is_true: bool,
    pub(super) cancelled: bool,
    pub(super) passed: bool,
    pub(super) failed: bool,
    pub(super) aborted: bool,
    pub(super) finished: bool,
    pub(super) reported: bool,
    /// Its `test:start` is out.
    pub(super) started: bool,
    /// A suite: its function ran.
    pub(super) built: bool,
    pub(super) no_report: bool,
    pub(super) attempt: Option<u32>,
    pub(super) passed_attempt: Option<f64>,
    pub(super) replay: Option<u64>,
    /// The time of its start and of its end, in nanoseconds.
    pub(super) start: Option<u64>,
    pub(super) end: Option<u64>,
    pub(super) plan: Option<Plan>,
    pub(super) expected_plan: Option<f64>,
    pub(super) active: u32,
    pub(super) pending: VecDeque<Test>,
    pub(super) pending_later: bool,
    pub(super) ready: BTreeMap<u32, Test>,
    pub(super) unfinished: u32,
    pub(super) waits_in_parent: bool,
    pub(super) subtests: Vec<Test>,
    pub(super) next_order: u32,
    pub(super) order: u32,
    pub(super) waiting_on: u32,
    pub(super) hooks: [Vec<Test>; 4],
    pub(super) own_after_each: usize,
    pub(super) hook: Option<HookKind>,
    /// A hook: the test that it belongs to. (It is no subtest: it has no parent.)
    pub(super) above: Option<Test>,
    /// A test that a hook made: no stream gets its events.
    pub(super) silent: bool,
    pub(super) random: Option<u32>,
    /// A file: how many tests its process told of, and whether one failed.
    pub(super) children: u32,
    pub(super) failed_children: bool,
}

/// What a root has more (node's harness).
pub(super) struct Root {
    pub(super) root: Test,
    pub(super) config: Rc<Config>,
    pub(super) counts: Counts,
    pub(super) success: bool,
    pub(super) next_test_id: u32,
    pub(super) by_name: bool,
    pub(super) by_only: bool,
    pub(super) by_tags: bool,
    pub(super) waits_for_build: bool,
    pub(super) can_push: bool,
    /// How many tests a place of a file has (`--test-rerun-failures`).
    pub(super) places: BTreeMap<String, u32>,
    pub(super) snapshots: bool,
}

#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Counts {
    pub(super) tests: u32,
    pub(super) failed: u32,
    pub(super) passed: u32,
    pub(super) cancelled: u32,
    pub(super) skipped: u32,
    pub(super) todo: u32,
    pub(super) top_level: u32,
    pub(super) suites: u32,
}

/// The number of a test.
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub(super) struct Test(pub(super) u32);

// (a test that is not there: no number of this module names one)
impl Default for Test {
    fn default() -> Test {
        Test(u32::MAX)
    }
}

/// What a new test is made of.
pub(super) struct NewNode<'s> {
    pub(super) kind: Kind,
    pub(super) name: V<'s>,
    pub(super) func: V<'s>,
    /// The options as the program gave them, copied; undefined: none.
    pub(super) options: V<'s>,
    pub(super) keyword: Option<Keyword>,
    pub(super) loc: Option<Rc<Loc>>,
}

/// The time now in nanoseconds (`process.hrtime.bigint`).
pub(super) fn now() -> u64 {
    thread_local! {
        static START: Instant = Instant::now();
    }
    START.with(|s| u64::try_from(s.elapsed().as_nanos()).unwrap_or(u64::MAX))
}

impl Test {
    pub(super) fn get<R: Default>(self, f: impl FnOnce(&Node) -> R) -> R {
        with(|s| s.nodes.borrow().get(self.0 as usize).map(f)).unwrap_or_default()
    }

    pub(super) fn edit<R: Default>(self, f: impl FnOnce(&mut Node) -> R) -> R {
        with(|s| s.nodes.borrow_mut().get_mut(self.0 as usize).map(f)).unwrap_or_default()
    }

    fn record<'s>(self, cx: &mut Cx<'s>) -> JsResult<Data<'s>> {
        let d = data(cx)?;
        let list = d.object(cx, Item::Tests)?;
        let record = cx.dense_element(list, u64::from(self.0));
        match record.and_then(Data::from) {
            Some(record) => Ok(record),
            None => Err(super::broken(cx)),
        }
    }

    pub(super) fn js<'s>(self, cx: &mut Cx<'s>, item: J) -> JsResult<V<'s>> {
        Ok(self.record(cx)?.item(cx, item as u64))
    }

    pub(super) fn set<'s>(self, cx: &mut Cx<'s>, item: J, v: impl Into<V<'s>>) -> JsResult<()> {
        self.record(cx)?.put(cx, item as u64, v)
    }

    /// The value of a closure or a private field.
    pub(super) fn value<'s>(self) -> V<'s> {
        Local::number(f64::from(self.0))
    }

    pub(super) fn of(v: V<'_>) -> Test {
        let n = v.as_number().filter(|n| *n >= 0.0 && n.fract() == 0.0);
        n.map_or(Test::default(), |n| Test(n as u32))
    }

    pub(super) fn exists(self) -> bool {
        self != Test::default()
    }

    pub(super) fn parent(self) -> Option<Test> {
        self.get(|n| n.parent)
    }

    pub(super) fn root(self) -> Test {
        self.get(|n| n.root)
    }

    pub(super) fn is_root(self) -> bool {
        self.get(|n| n.parent.is_none() && n.kind != Kind::Hook)
    }

    pub(super) fn name<'s>(self, cx: &mut Cx<'s>) -> JsResult<V<'s>> {
        self.js(cx, J::Name)
    }

    /// `f` with the harness of the root of this test.
    pub(super) fn harness<R: Default>(self, f: impl FnOnce(&mut Root) -> R) -> R {
        let root = self.root();
        with(|s| {
            let mut roots = s.roots.borrow_mut();
            roots.iter_mut().rev().find(|r| r.root == root).map(f)
        })
        .unwrap_or_default()
    }

    pub(super) fn config(self) -> Option<Rc<Config>> {
        self.harness(|h| Some(Rc::clone(&h.config)))
    }
}

// ---- errors ------------------------------------------------------------------------------------------

/// `new ERR_TEST_FAILURE(error, failureType)`.
pub(super) fn failure<'s>(cx: &mut Cx<'s>, error: V<'s>, why: &str) -> JsResult<V<'s>> {
    let mut message = match error.is_undefined_or_null() {
        true => none(),
        false => calls::read(cx, error, "message")?,
    };
    if message.is_undefined_or_null() {
        message = error;
    }
    let message = match message.as_string() {
        Some(text) => text,
        None => inspect::inspect_js(cx, message, 2)?,
    };
    let why = calls::text(cx, why)?;
    errors::test_failure(cx, message, why, error)
}

pub(super) fn failure_text<'s>(cx: &mut Cx<'s>, text: &str, why: &str) -> JsResult<V<'s>> {
    let text = calls::text(cx, text)?;
    failure(cx, text, why)
}

/// `isTestFailureError(err)`.
pub(super) fn is_failure<'s>(cx: &mut Cx<'s>, e: V<'s>) -> JsResult<bool> {
    if !e.is_object() || cx.error_note(e).as_bool() != Some(true) {
        return Ok(false);
    }
    let code = calls::read(cx, e, "code")?;
    is_text(cx, code, "ERR_TEST_FAILURE")
}

/// `err.failureType`.
pub(super) fn failure_type<'s>(cx: &mut Cx<'s>, e: V<'s>) -> JsResult<Option<String>> {
    if !e.is_object() {
        return Ok(None);
    }
    let kind = calls::read(cx, e, "failureType")?;
    text_of(cx, kind)
}

// ---- a new test -----------------------------------------------------------------------------------

/// The value of an option.
fn option<'s>(cx: &mut Cx<'s>, options: V<'s>, name: &str) -> JsResult<V<'s>> {
    match options.is_object() {
        true => calls::read(cx, options, name),
        false => Ok(none()),
    }
}

pub(super) fn new_node(kind: Kind, parent: Option<Test>, root: Test) -> Node {
    Node {
        kind,
        parent,
        root,
        nesting: 0,
        test_id: 0,
        child_number: 0,
        test_number: 0,
        reported_subtests: 0,
        concurrency: 1.0,
        timeout: None,
        only: Only::Unset,
        entry_file: None,
        loc: None,
        tags: Rc::new([]),
        filtered: false,
        by_name: false,
        by_tag: false,
        has_only: false,
        run_only: false,
        skipped: false,
        todo: false,
        expect_failure: false,
        expect_is_true: false,
        cancelled: false,
        passed: false,
        failed: false,
        aborted: false,
        finished: false,
        reported: false,
        started: false,
        built: false,
        no_report: false,
        attempt: None,
        passed_attempt: None,
        replay: None,
        start: None,
        end: None,
        plan: None,
        expected_plan: None,
        active: 0,
        pending: VecDeque::new(),
        pending_later: false,
        ready: BTreeMap::new(),
        unfinished: 0,
        waits_in_parent: false,
        subtests: Vec::new(),
        next_order: 1,
        order: 0,
        waiting_on: 0,
        hooks: Default::default(),
        own_after_each: 0,
        hook: None,
        above: None,
        silent: false,
        random: None,
        children: 0,
        failed_children: false,
    }
}

/// Puts a test into the list, with its name and its function; the async resource of a test is made here.
pub(super) fn add<'s>(cx: &mut Cx<'s>, mut node: Node, name: V<'s>, func: V<'s>) -> JsResult<Test> {
    let n = with(|s| s.nodes.borrow().len());
    let test = Test(u32::try_from(n).unwrap_or(u32::MAX - 1));
    let is_root = node.parent.is_none() && node.kind != Kind::Hook;
    if is_root {
        node.root = test;
    }
    let record = match is_root || node.kind == Kind::File {
        true => Data::new::<{ J::Count as usize }>(cx),
        false => Data::new::<TEST_ITEMS>(cx),
    };
    let d = data(cx)?;
    let list = d.item(cx, Item::Tests);
    push(cx, list, record.value())?;
    record.put(cx, J::Name as u64, name)?;
    record.put(cx, J::Fn as u64, func)?;
    with(|s| s.nodes.borrow_mut().push(node));
    let kept = run::new_scope(cx, d, test)?;
    record.put(cx, J::Kept as u64, kept)?;
    Ok(test)
}

/// `new Test({ name, fn, parent, ...options, ...overrides })`.
pub(super) fn create<'s>(cx: &mut Cx<'s>, parent: Test, init: NewNode<'s>) -> JsResult<Test> {
    let d = data(cx)?;
    let o = init.options;
    let word = |cx: &mut Cx<'s>, name: &str, k: Keyword| match init.keyword == Some(k) {
        true => Ok(Local::boolean(true)),
        false => option(cx, o, name),
    };
    let mut func = init.func;
    if !func.is_callable() {
        func = cx.intrinsic(ep9_vm::IntrinsicId::FunctionPrototype).into();
    }
    let concurrency = option(cx, o, "concurrency")?;
    let expect = word(cx, "expectFailure", Keyword::ExpectFailure)?;
    let only = word(cx, "only", Keyword::Only)?;
    let timeout = option(cx, o, "timeout")?;
    let todo = word(cx, "todo", Keyword::Todo)?;
    let skip = word(cx, "skip", Keyword::Skip)?;
    let signal = option(cx, o, "signal")?;
    let plan = option(cx, o, "plan")?;
    let tags = option(cx, o, "tags")?;
    let mut name = init.name;
    let is_named = name.as_string().is_some_and(|s| cx.string_len(s) > 0);
    if !is_named {
        name = calls::read(cx, func, "name")?;
        if !cx.to_boolean(name) {
            name = calls::text(cx, "<anonymous>")?;
        }
    }
    let root = parent.root();
    let mut node = new_node(init.kind, Some(parent), root);
    let own_tags = match tags.is_undefined() {
        true => Vec::new(),
        false => tags_of(cx, tags, "options.tags")?,
    };
    node.tags = parent.get(|p| Some(Rc::clone(&p.tags))).unwrap_or_default();
    if !own_tags.is_empty() {
        let mut all = node.tags.to_vec();
        let new = own_tags.into_iter().filter(|t| !node.tags.contains(t));
        all.extend(new.collect::<Vec<String>>());
        node.tags = all.into();
    }
    let parent_run_only = parent.edit(|p| {
        node.nesting = p.nesting + u32::from(p.parent.is_some());
        node.concurrency = p.concurrency;
        node.child_number = u32::try_from(p.subtests.len()).unwrap_or(0) + 1;
        node.timeout = p.timeout;
        node.entry_file = p.entry_file.clone();
        node.silent = p.silent || p.hook.is_some();
        p.run_only
    });
    let config = parent.config().unwrap_or_default();
    let (by_name, by_only, by_tags) = parent.harness(|h| {
        node.test_id = h.next_test_id;
        h.next_test_id += 1;
        (h.by_name, h.by_only, h.by_tags)
    });
    node.only = match only.as_bool() {
        Some(false) => Only::No,
        _ if cx.to_boolean(only) => Only::Yes,
        _ => Only::Unset,
    };
    if by_name && init.kind != Kind::Hook {
        node.by_name = filtered_by_name(cx, parent, name)?;
        if !node.by_name {
            clear_up(parent, |n| std::mem::take(&mut n.by_name));
        }
    }
    if by_tags && init.kind != Kind::File {
        let filters = config.tag_filters.as_deref().unwrap_or_default();
        node.by_tag = filters.iter().any(|f| !node.tags.contains(f));
        if !node.by_tag {
            clear_up(parent, |n| std::mem::take(&mut n.by_tag));
        }
    }
    let mut note = None;
    let noop = cx.intrinsic(ep9_vm::IntrinsicId::FunctionPrototype).into();
    if by_only {
        match node.only {
            Only::Yes => {
                let goes_up = parent.edit(|p| {
                    p.run_only = true;
                    p.parent.is_none() || p.start.is_none()
                });
                if goes_up {
                    clear_up(parent, |n| !std::mem::replace(&mut n.has_only, true));
                }
            }
            Only::No => func = noop,
            Only::Unset => {}
        }
    } else if node.only == Only::Yes || parent_run_only {
        note = Some("'only' and 'runOnly' require the --test-only command-line option.");
    }
    if let Some(n) = concurrency.as_number() {
        validate::integer(
            cx,
            concurrency,
            "options.concurrency".into(),
            (1.0, 4_294_967_295.0),
        )?;
        node.concurrency = n;
    } else if let Some(b) = concurrency.as_bool() {
        node.concurrency = if b { f64::INFINITY } else { 1.0 };
    } else if !concurrency.is_undefined_or_null() {
        return Err(arg_type(
            cx,
            "options.concurrency",
            &["boolean", "number"],
            concurrency,
        ));
    }
    set_timeout_option(cx, &mut node, timeout, &config)?;
    if cx.to_boolean(skip) {
        func = noop;
    }
    validate::abort_signal(cx, signal, "options.signal".into())?;
    node.expected_plan = plan.as_number();
    let [label, check] = expect_failure(cx, &mut node, parent, expect)?;
    node.skipped = !skip.is_undefined() && skip.as_bool() != Some(false);
    node.todo = (!todo.is_undefined() && todo.as_bool() != Some(false)) || parent.get(|p| p.todo);
    node.loc = init.loc;
    node.random = config.randomize.then(|| config.seed);
    if init.kind == Kind::Suite {
        if !cx.to_boolean(timeout) && timeout.is_undefined_or_null() {
            node.timeout = None;
        }
        let root = parent.root();
        let both = !root.js(cx, J::NamePatterns)?.is_undefined()
            && !root.js(cx, J::SkipPatterns)?.is_undefined();
        if both && !cx.to_boolean(skip) {
            if init.func.is_callable() {
                func = init.func;
            }
            node.skipped = false;
        }
    }
    if init.kind == Kind::File {
        node.timeout = None;
    }
    let message = [skip, todo].into_iter().find(|v| v.is_string());
    let test = add(cx, node, name, func)?;
    for (item, v) in [
        (J::Label, label),
        (J::Match, check),
        (J::Message, message.unwrap_or(Local::null())),
    ] {
        if !v.is_undefined() {
            test.set(cx, item, v)?;
        }
    }
    if !signal.is_undefined() {
        listen(cx, d, test, signal)?;
    }
    if let Some(note) = note {
        let note = calls::text(cx, note)?;
        diagnostic(cx, test, note)?;
    }
    super::report::previous_run(cx, test)?;
    if init.kind == Kind::Suite {
        run::build_suite(cx, test)?;
    }
    Ok(test)
}

fn set_timeout_option<'s>(
    cx: &mut Cx<'s>,
    node: &mut Node,
    timeout: V<'s>,
    config: &Config,
) -> JsResult<()> {
    if timeout.is_undefined_or_null() {
        if let Some(t) = config.timeout {
            let v = Local::number(t);
            validate::number(
                cx,
                v,
                "this.config.timeout".into(),
                Some(0.0),
                Some(TIMEOUT_MAX),
            )?;
            node.timeout = Some(t);
        }
    } else if timeout.as_number() != Some(f64::INFINITY) {
        let max = Some(TIMEOUT_MAX);
        let t = validate::number(cx, timeout, "options.timeout".into(), Some(0.0), max)?;
        node.timeout = Some(t);
    }
    Ok(())
}

/// The options of the root of `run({ concurrency, timeout, signal })`.
pub(super) fn root_options<'s>(cx: &mut Cx<'s>, root: Test, options: V<'s>) -> JsResult<()> {
    let concurrency = option(cx, options, "concurrency")?;
    let timeout = option(cx, options, "timeout")?;
    let signal = option(cx, options, "signal")?;
    let config = root.config().unwrap_or_default();
    if let Some(n) = concurrency.as_number() {
        validate::integer(
            cx,
            concurrency,
            "options.concurrency".into(),
            (1.0, 4_294_967_295.0),
        )?;
        root.edit(|r| r.concurrency = n);
    } else if let Some(b) = concurrency.as_bool() {
        let many = (super::config::parallelism() - 1.0).max(1.0);
        root.edit(|r| r.concurrency = if b { many } else { 1.0 });
    } else if !concurrency.is_undefined_or_null() {
        return Err(arg_type(
            cx,
            "options.concurrency",
            &["boolean", "number"],
            concurrency,
        ));
    }
    let mut node = new_node(Kind::Test, None, root);
    set_timeout_option(cx, &mut node, timeout, &config)?;
    root.edit(|r| r.timeout = node.timeout);
    validate::abort_signal(cx, signal, "options.signal".into())?;
    if !signal.is_undefined() {
        let d = data(cx)?;
        listen(cx, d, root, signal)?;
    }
    Ok(())
}

/// Every test from `from` up to the root, while `f` gives true.
fn clear_up(from: Test, mut f: impl FnMut(&mut Node) -> bool) {
    let mut t = Some(from);
    while let Some(test) = t {
        if !test.edit(&mut f) {
            return;
        }
        t = test.parent();
    }
}

pub(super) fn arg_type<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    expected: &[&str],
    v: V<'s>,
) -> ep9_vm::Throw {
    let expected: Vec<errors::Word<'_>> = expected.iter().map(|&e| e.into()).collect();
    errors::invalid_arg_type(cx, &name.into(), &expected, v)
}

pub(super) fn arg_value<'s>(cx: &mut Cx<'s>, name: &str, v: V<'s>, reason: &str) -> ep9_vm::Throw {
    errors::invalid_arg_value(cx, &name.into(), v, &reason.into())
}

/// `parseExpectFailure(expectFailure) || parent.expectFailure`: the label and the check.
fn expect_failure<'s>(
    cx: &mut Cx<'s>,
    node: &mut Node,
    parent: Test,
    v: V<'s>,
) -> JsResult<[V<'s>; 2]> {
    if v.is_undefined() || v.as_bool() == Some(false) {
        if parent.get(|p| p.expect_failure) {
            node.expect_failure = true;
            node.expect_is_true = parent.get(|p| p.expect_is_true);
            return Ok([parent.js(cx, J::Label)?, parent.js(cx, J::Match)?]);
        }
        return Ok([none(); 2]);
    }
    node.expect_failure = true;
    if v.is_string() {
        return Ok([v, none()]);
    }
    if v.is_callable() || is_regexp(cx, v) {
        return Ok([none(), v]);
    }
    if v.is_null() {
        // (`Object.keys(null)` in node)
        return Err(calls::type_error(
            cx,
            "Cannot convert undefined or null to object",
        ));
    }
    let Some(o) = v.as_object() else {
        return Ok([none(); 2]);
    };
    let keys = cx.own_property_keys(o)?;
    let (mut all, mut only_known) = (0, true);
    for i in 0..length_of(cx, keys) {
        let key = at(cx, keys.into(), i)?;
        let Some(name) = text_of(cx, key)? else {
            continue;
        };
        let own = cx.get_own_property(o, name.as_str())?;
        if own.is_some_and(|d| d.enumerable == Some(true)) {
            all += 1;
            only_known &= name == "match" || name == "label";
        }
    }
    if all == 0 {
        return Err(arg_value(
            cx,
            "options.expectFailure",
            v,
            "must not be an empty object",
        ));
    }
    if only_known {
        let label = calls::read(cx, v, "label")?;
        return Ok([label, calls::read(cx, v, "match")?]);
    }
    Ok([none(), v])
}

fn length_of<'s>(cx: &Cx<'s>, list: Local<'s, JsArray>) -> u64 {
    cx.array_length(list).unwrap_or(0)
}

pub(super) fn is_regexp<'s>(cx: &Cx<'s>, v: V<'s>) -> bool {
    v.as_object()
        .is_some_and(|o| cx.object_class(o) == Some(ep9_vm::ObjectClass::RegExp))
}

/// `outerSignal.addEventListener('abort', abortHandler, { [kResistStopPropagation]: true })`.
fn listen<'s>(cx: &mut Cx<'s>, d: Data<'s>, test: Test, signal: V<'s>) -> JsResult<()> {
    let f = super::func(cx, on_outer_abort, test.value());
    test.set(cx, J::OuterSignal, signal)?;
    test.set(cx, J::OuterListener, f)?;
    let options = object(cx, &[])?;
    let resist = d.key(cx, Item::Resist)?;
    cx.create_data_property_or_throw(options, resist, Local::boolean(true))?;
    let name = calls::text(cx, "abort")?;
    invoke(cx, signal, "addEventListener", &[name, f, options.into()])?;
    Ok(())
}

fn on_outer_abort<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: ep9_vm::Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let test = Test::of(cx.closure_data(args.callee()));
    abort_handler(cx, test)?;
    Ok(none())
}

/// node's `#abortHandler`.
pub(super) fn abort_handler(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    let signal = test.js(cx, J::OuterSignal)?;
    let mut error = match signal.is_object() {
        true => calls::read(cx, signal, "reason")?,
        false => none(),
    };
    if !cx.to_boolean(error) {
        let text = calls::text(cx, "The test was aborted")?;
        error = super::abort_error(cx, text, None)?;
    }
    let kind = calls::text(cx, why::ABORTED)?;
    cx.put(error, "failureType", kind)?;
    cancel(cx, test, error)
}

/// `this[kShouldAbort]()`.
pub(super) fn should_abort(cx: &mut Cx<'_>, test: Test) -> JsResult<bool> {
    let mut is = test.get(|n| n.aborted);
    if !is {
        let signal = test.js(cx, J::OuterSignal)?;
        if signal.is_object() {
            let v = calls::read(cx, signal, "aborted")?;
            is = cx.to_boolean(v);
        }
    }
    if is {
        abort_handler(cx, test)?;
    }
    Ok(is)
}

/// node's `#cancel(error)`; undefined: the parent is done.
pub(super) fn cancel<'s>(cx: &mut Cx<'s>, test: Test, error: V<'s>) -> JsResult<()> {
    if test.get(|n| n.end.is_some() || n.failed) {
        return Ok(());
    }
    let error = match cx.to_boolean(error) {
        true => error,
        false => {
            let text = "test did not finish before its parent and was cancelled";
            failure_text(cx, text, why::CANCELLED)?
        }
    };
    fail(cx, test, error)?;
    test.edit(|n| n.cancelled = true);
    run::abort(cx, test)
}

/// `this.fail(err)`.
pub(super) fn fail<'s>(cx: &mut Cx<'s>, test: Test, error: V<'s>) -> JsResult<()> {
    let (failed, expected) = test.get(|n| (n.failed, n.expect_failure));
    if failed {
        return Ok(());
    }
    if expected {
        let check = test.js(cx, J::Match)?;
        if !check.is_undefined() {
            let mut found = error;
            if is_failure(cx, error)? && failure_type(cx, error)?.as_deref() == Some(why::CODE) {
                let cause = calls::read(cx, error, "cause")?;
                if cx.to_boolean(cause) {
                    found = cause;
                }
            }
            let thrower = super::func(cx, throw_it, found);
            let thrown = super::call_of(cx, "node:assert", "throws", &[thrower, check]);
            if let Err(e) = caught(cx, thrown)? {
                let text = "The test failed, but the error did not match the expected validation";
                let error = failure_text(cx, text, why::CODE)?;
                cx.put(error, "cause", e)?;
                test.edit(|n| (n.passed, n.failed) = (false, true));
                return test.set(cx, J::Error, error);
            }
        }
    }
    test.edit(|n| (n.passed, n.failed) = (expected, true));
    test.set(cx, J::Error, error)
}

/// `() => { throw e; }`
fn throw_it<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: ep9_vm::Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let e = cx.closure_data(args.callee());
    Err(cx.throw(e))
}

/// `this.pass()`.
pub(super) fn pass(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    let (failed, expected, skipped) = test.get(|n| (n.failed, n.expect_failure, n.skipped));
    if !failed && expected && !skipped {
        let text = "test was expected to fail but passed";
        let error = failure_text(cx, text, why::EXPECTED)?;
        test.edit(|n| (n.passed, n.failed) = (false, true));
        return test.set(cx, J::Error, error);
    }
    if !failed {
        test.edit(|n| n.passed = true);
    }
    Ok(())
}

pub(super) fn diagnostic<'s>(cx: &mut Cx<'s>, test: Test, text: V<'s>) -> JsResult<()> {
    let mut list = test.js(cx, J::Diagnostics)?;
    if list.is_undefined() {
        list = cx.new_record(&[]).into();
        test.set(cx, J::Diagnostics, list)?;
    }
    push(cx, list, text)
}

// ---- filters ----------------------------------------------------------------------------------------

/// The names of the tests above `test` and its own: " grandparent parent test" (the root gives no name).
fn full_name(cx: &mut Cx<'_>, test: Test) -> JsResult<String> {
    let Some(parent) = test.parent() else {
        return Ok(String::new());
    };
    let name = test.name(cx)?;
    Ok(format!("{} {}", full_name(cx, parent)?, show(cx, name)?))
}

/// `testMatchesPattern` for a test with this name below `parent`.
fn matches<'s>(
    cx: &mut Cx<'s>,
    parent: Option<Test>,
    name: V<'s>,
    full: &str,
    patterns: V<'s>,
) -> JsResult<bool> {
    let exec = item(cx, Item::Exec)?;
    let any = |cx: &mut Cx<'s>, text: V<'s>| -> JsResult<bool> {
        for i in 0..super::length(cx, patterns) {
            let re = at(cx, patterns, i)?;
            if !calls::call(cx, exec, re, &[text])?.is_null() {
                return Ok(true);
            }
        }
        Ok(false)
    };
    if any(cx, name)? {
        return Ok(true);
    }
    if let Some(parent) = parent {
        let above = parent.name(cx)?;
        let text = full_name(cx, parent)?;
        if matches(cx, parent.parent(), above, &text, patterns)? {
            return Ok(true);
        }
    }
    let text = calls::text(cx, full.trim())?;
    any(cx, text)
}

fn filtered_by_name<'s>(cx: &mut Cx<'s>, parent: Test, name: V<'s>) -> JsResult<bool> {
    let root = parent.root();
    let full = format!("{} {}", full_name(cx, parent)?, show(cx, name)?);
    let wanted = root.js(cx, J::NamePatterns)?;
    if !wanted.is_undefined() && !matches(cx, Some(parent), name, &full, wanted)? {
        return Ok(true);
    }
    let unwanted = root.js(cx, J::SkipPatterns)?;
    Ok(!unwanted.is_undefined() && matches(cx, Some(parent), name, &full, unwanted)?)
}

/// node's `validateAndCanonicalizeTagValues`.
fn tags_of<'s>(cx: &mut Cx<'s>, tags: V<'s>, name: &str) -> JsResult<Vec<String>> {
    validate::array(cx, tags, name.into())?;
    let n = calls::read(cx, tags, "length")?;
    let n = cx.to_length(n)?;
    if n == 0 {
        return Ok(Vec::new());
    }
    tell_tags(cx)?;
    let mut all: Vec<String> = Vec::new();
    for i in 0..n {
        let tag = at(cx, tags, i)?;
        let tag = tag_filter(cx, tag, &format!("{name}[{i}]"))?;
        if !all.contains(&tag) {
            all.push(tag);
        }
    }
    Ok(all)
}

/// `emitExperimentalWarning('Test tags')`, once.
pub(super) fn tell_tags(cx: &mut Cx<'_>) -> JsResult<()> {
    match with(|s| s.tags_told.replace(true)) {
        true => Ok(()),
        false => super::experimental_warning(cx, "Test tags"),
    }
}

/// node's `validateAndCanonicalizeTagFilter`.
pub(super) fn tag_filter<'s>(cx: &mut Cx<'s>, tag: V<'s>, name: &str) -> JsResult<String> {
    validate::string(cx, tag, name.into())?;
    let text = show(cx, tag)?;
    if text.is_empty() {
        return Err(arg_value(cx, name, tag, "must not be empty"));
    }
    Ok(text.to_lowercase())
}

/// `test.tags`: a frozen list, made once.
pub(super) fn tags_list<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<V<'s>> {
    let made = test.js(cx, J::Tags)?;
    if !made.is_undefined() {
        return Ok(made);
    }
    let tags = test.get(|n| Some(Rc::clone(&n.tags))).unwrap_or_default();
    let list = match tags.is_empty() {
        true => item(cx, Item::NoTags)?,
        false => {
            let list = calls::texts(cx, &mut tags.iter().map(String::as_str))?;
            crate::node::process::freeze_one(cx, list.into())?;
            list.into()
        }
    };
    test.set(cx, J::Tags, list)?;
    Ok(list)
}

/// `this.applyFilters()`.
fn apply_filters(test: Test) {
    let by_only = test.harness(|h| h.by_only);
    let above = test.parent().unwrap_or_default();
    let (run_only, has_only) = above.get(|p| (p.run_only, p.has_only));
    test.edit(|n| {
        if n.failed {
            return;
        }
        let is_out = by_only
            && n.only != Only::Yes
            && !n.has_only
            && (run_only || has_only || n.only == Only::No);
        n.filtered = n.by_name || is_out || n.by_tag;
    });
}

// ---- the subtests ----------------------------------------------------------------------------------

/// `parent.createSubtest(Factory, name, options, fn, overrides)`.
pub(super) fn create_subtest<'s>(
    cx: &mut Cx<'s>,
    above: Test,
    kind: Kind,
    [mut name, mut options, mut func]: [V<'s>; 3],
    keyword: Option<Keyword>,
    loc: Option<Rc<Loc>>,
) -> JsResult<Test> {
    if name.is_callable() {
        func = name;
    } else if name.is_object() {
        func = options;
        options = name;
    } else if options.is_callable() {
        func = options;
    }
    let mut parent = above;
    let too_late = above.get(|n| n.finished || n.built);
    if too_late {
        parent = above.root();
    }
    let mut copy = none();
    if options.is_object() && !options.is_callable() {
        // (`{ fn, name, parent, ...options }`: the own members, each read once)
        let o = object(cx, &[("fn", func), ("name", name)])?;
        super::spread(cx, o, options)?;
        func = calls::read(cx, o.into(), "fn")?;
        name = calls::read(cx, o.into(), "name")?;
        copy = o.into();
    }
    let test = create(
        cx,
        parent,
        NewNode {
            kind,
            name,
            func,
            options: copy,
            keyword,
            loc,
        },
    )?;
    if parent.get(|p| p.waiting_on) == 0 {
        let number = test.get(|n| n.child_number);
        parent.edit(|p| p.waiting_on = number);
        let done = super::promise(cx);
        parent.set(cx, J::Done, done)?;
    }
    if too_late {
        let text = "test could not be started because its parent finished";
        let error = failure_text(cx, text, why::PARENT_DONE)?;
        fail(cx, test, error)?;
    }
    parent.edit(|p| p.subtests.push(test));
    Ok(test)
}

fn has_room(test: Test) -> bool {
    test.get(|n| n.concurrency > f64::from(n.active))
}

/// Gives the promise of a run, or of the place that the test waits for.
pub(super) fn start<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<V<'s>> {
    apply_filters(test);
    let parent = test.parent().unwrap_or_default();
    if !test.get(|n| n.filtered) {
        let number = parent.edit(|p| {
            p.reported_subtests += 1;
            p.reported_subtests
        });
        test.edit(|n| n.test_number = number);
    }
    parent.edit(|p| p.unfinished += 1);
    test.edit(|n| n.waits_in_parent = true);
    events::tell_simple(cx, test, Event::Enqueue, test.get(|n| n.kind))?;
    let builds = !test.root().js(cx, J::BuildPhase)?.is_undefined();
    let random = parent.get(|p| p.random.is_some());
    if builds || !has_room(parent) || random {
        let promise = super::promise(cx);
        test.set(cx, J::Pending, promise)?;
        parent.edit(|p| p.pending.push_back(test));
        if !builds
            && random
            && has_room(parent)
            && !parent.edit(|p| std::mem::replace(&mut p.pending_later, true))
        {
            let f = super::func(cx, pending_now, parent.value());
            crate::node::async_hooks::queue_microtask(cx, f)?;
        }
        return Ok(promise.into());
    }
    give_order(test);
    events::tell_simple(cx, test, Event::Dequeue, test.get(|n| n.kind))?;
    run::run(cx, test, none())
}

fn pending_now<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: ep9_vm::Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parent = Test::of(cx.closure_data(args.callee()));
    parent.edit(|p| p.pending_later = false);
    run::process_pending(cx, parent)
}

/// `assignReportOrder`.
fn give_order(test: Test) {
    if test.get(|n| n.order) != 0 {
        return;
    }
    let parent = test.parent().unwrap_or_default();
    let order = parent.edit(|p| {
        p.next_order += 1;
        p.next_order - 1
    });
    test.edit(|n| n.order = order);
}

/// The next subtest of `parent` that gets a place, if there is one and a place is free.
pub(super) fn next_pending(cx: &mut Cx<'_>, parent: Test) -> JsResult<Option<Test>> {
    if !has_room(parent) {
        return Ok(None);
    }
    let test = parent.edit(|p| {
        let n = p.pending.len();
        match &mut p.random {
            Some(state) if n > 1 => {
                let at = (super::config::random(state) * n as f64) as usize;
                p.pending.remove(at)
            }
            _ => p.pending.pop_front(),
        }
    });
    let Some(test) = test else {
        return Ok(None);
    };
    give_order(test);
    // (node names the kind of the parent here)
    events::tell_simple(cx, test, Event::Dequeue, parent.get(|n| n.kind))?;
    Ok(Some(test))
}

/// `this.addReadySubtest(subtest)`.
fn add_ready(cx: &mut Cx<'_>, parent: Test, test: Test) -> JsResult<()> {
    give_order(test);
    let order = test.get(|n| n.order);
    let waited = test.edit(|n| std::mem::take(&mut n.waits_in_parent));
    let all_done = parent.edit(|p| {
        p.ready.insert(order, test);
        if waited {
            p.unfinished = p.unfinished.saturating_sub(1);
        }
        waited && p.unfinished == 0
    });
    if all_done {
        let done = parent.js(cx, J::Done)?;
        resolve(cx, done, none())?;
    }
    Ok(())
}

/// Whether the report of `test` would be the next one of the whole run.
pub(super) fn is_clear(test: Test) -> bool {
    let mut test = test;
    while let Some(parent) = test.parent() {
        if parent.get(|p| p.waiting_on) != test.get(|n| n.order) {
            return false;
        }
        test = parent;
    }
    true
}

/// `this.processReadySubtestRange(canSend)`.
fn report_ready(cx: &mut Cx<'_>, parent: Test, mut can: bool) -> JsResult<()> {
    let (start, n) = parent.get(|p| (p.waiting_on, p.ready.len()));
    for order in (start..).take(n) {
        let Some(test) = parent.get(|p| p.ready.get(&order).copied()) else {
            return Ok(());
        };
        can = can || is_clear(parent);
        if !can {
            return Ok(());
        }
        finalize(cx, test)?;
        parent.edit(|p| p.ready.remove(&order).is_some());
    }
    Ok(())
}

fn finalize(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    report_ready(cx, test, true)?;
    if !test.get(|n| n.no_report) {
        events::report(cx, test)?;
    }
    let parent = test.parent().unwrap_or_default();
    let all_done = parent.edit(|p| {
        p.waiting_on += 1;
        p.parent.is_none() && p.hook.is_none() && p.waiting_on as usize > p.subtests.len()
    });
    test.edit(|n| n.finished = true);
    if all_done {
        run::run(cx, parent, none())?;
    }
    Ok(())
}

/// `this.duration()` in milliseconds.
pub(super) fn duration(test: Test) -> f64 {
    let (start, end) = test.get(|n| (n.start.unwrap_or(0), n.end.unwrap_or(0)));
    (end as f64 - start as f64) / 1_000_000.0
}

/// `this.postRun(pendingSubtestsError)`.
pub(super) fn post_run<'s>(cx: &mut Cx<'s>, test: Test, error: V<'s>) -> JsResult<()> {
    if test.get(|n| n.hook.is_some()) {
        return hook_done(cx, test);
    }
    let time = now();
    let n = test.edit(|n| {
        let end = *n.end.get_or_insert(time);
        n.start.get_or_insert(end);
        n.pending.clear();
        n.subtests.len()
    });
    let mut failed = 0;
    for i in 0..n {
        let Some(sub) = test.get(|t| t.subtests.get(i).copied()) else {
            break;
        };
        if !sub.get(|s| s.finished) {
            cancel(cx, sub, error)?;
            post_run(cx, sub, error)?;
        }
        failed += u32::from(sub.get(|s| !s.passed && !s.todo));
    }
    let is_root = test.is_root();
    if (test.get(|n| n.passed) || is_root) && failed > 0 {
        let s = if failed > 1 { "s" } else { "" };
        let e = failure_text(cx, &format!("{failed} subtest{s} failed"), why::SUBTESTS)?;
        fail(cx, test, e)?;
    }
    let signal = test.js(cx, J::OuterSignal)?;
    if signal.is_object() {
        let f = test.js(cx, J::OuterListener)?;
        let name = calls::text(cx, "abort")?;
        invoke(cx, signal, "removeEventListener", &[name, f])?;
    }
    let mock = test.js(cx, J::Mock)?;
    if mock.is_object() {
        invoke(cx, mock, "reset", &[])?;
    }
    if let Some(parent) = test.parent() {
        if !test.get(|n| n.filtered) {
            if test.get(|n| n.test_number) == 0 {
                let number = parent.edit(|p| {
                    p.reported_subtests += 1;
                    p.reported_subtests
                });
                test.edit(|n| n.test_number = number);
            }
            events::complete(cx, test)?;
            parent.edit(|p| p.active = p.active.saturating_sub(1));
        }
        add_ready(cx, parent, test)?;
        report_ready(cx, parent, false)?;
        run::process_pending(cx, parent)?;
        return Ok(());
    }
    if !test.edit(|n| std::mem::replace(&mut n.reported, true)) {
        events::end_of_run(cx, test)?;
    }
    Ok(())
}

/// The `postRun` of a hook: a failure of an `after` hook of the root is a failure of its own.
fn hook_done(cx: &mut Cx<'_>, hook: Test) -> JsResult<()> {
    let (root, kind) = hook.get(|n| (n.root, n.hook));
    let above = hook.get(|n| n.above);
    let error = hook.js(cx, J::Error)?;
    if !hook.get(|n| n.failed) || above != Some(root) || kind != Some(HookKind::After) {
        return Ok(());
    }
    if is_failure(cx, error)? {
        let kind = calls::text(cx, why::HOOK)?;
        cx.put(error, "failureType", kind)?;
    }
    let time = now();
    hook.edit(|n| n.end.get_or_insert(time) != &0);
    events::hook_failed(cx, root, hook, error)
}

/// `this.createHook(name, fn, options)`.
pub(super) fn create_hook<'s>(
    cx: &mut Cx<'s>,
    above: Test,
    kind: HookKind,
    func: V<'s>,
    options: V<'s>,
    loc: Option<Rc<Loc>>,
) -> JsResult<()> {
    let root = above.root();
    let mut node = new_node(Kind::Hook, None, root);
    node.hook = Some(kind);
    node.above = Some(above);
    node.loc = loc;
    let config = above.config().unwrap_or_default();
    let (timeout, signal) = match options.is_undefined_or_null() {
        true => (none(), none()),
        false => (
            calls::read(cx, options, "timeout")?,
            calls::read(cx, options, "signal")?,
        ),
    };
    set_timeout_option(cx, &mut node, timeout, &config)?;
    validate::abort_signal(cx, signal, "options.signal".into())?;
    let func = match func.is_callable() {
        true => func,
        false => cx.intrinsic(ep9_vm::IntrinsicId::FunctionPrototype).into(),
    };
    let mut name = calls::read(cx, func, "name")?;
    if !cx.to_boolean(name) {
        name = calls::text(cx, "<anonymous>")?;
    }
    let hook = add(cx, node, name, func)?;
    if !signal.is_undefined() {
        let d = data(cx)?;
        listen(cx, d, hook, signal)?;
    }
    if kind == HookKind::Before && above.get(|n| n.start.is_some()) {
        run::hook_at_once(cx, above, hook)?;
    }
    above.edit(|n| {
        let Some(list) = n.hooks.get_mut(kind as usize) else {
            return;
        };
        if kind == HookKind::AfterEach {
            // Those of the test run in the order of their calls, before those of the tests above.
            list.insert(n.own_after_each.min(list.len()), hook);
            n.own_after_each += 1;
        } else {
            list.push(hook);
        }
    });
    Ok(())
}

pub(super) fn hooks_of(test: Test, kind: HookKind) -> usize {
    test.get(|n| n.hooks.get(kind as usize).map_or(0, Vec::len))
}

/// `this.computeInheritedHooks()`.
pub(super) fn inherit_hooks(test: Test) {
    let Some(parent) = test.parent() else {
        return;
    };
    let [_, _, before, after] = parent.get(|p| p.hooks.clone());
    test.edit(|n| {
        let [_, _, own_before, own_after] = &mut n.hooks;
        own_before.splice(0..0, before);
        own_after.extend(after);
    });
}

/// An own data property that no getter of a prototype sees.
pub(super) fn hidden<'s>(v: V<'s>) -> PropertyDescriptor<'s> {
    PropertyDescriptor::data(v, true, false, true)
}

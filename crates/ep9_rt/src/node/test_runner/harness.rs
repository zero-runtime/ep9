//! The tree of tests of a program: how it starts, what the process tells it, how it ends (node's
//! `lib/internal/test_runner/harness.js`, and the reporters of `utils.js`).
//!
//! ```text
//!  test() at the top of a file ─► lazy_root ─► create_tree ─► bootstrap: the global setup, the reporters
//!        │                                                        │
//!        └─► start_subtest: waits for the bootstrap ─► a microtask later the suites of the file are built ─► start
//!
//!  uncaughtException, unhandledRejection ─► the test that runs fails
//!  beforeExit ─► the tests that never end are cancelled ─► the report of the root ─► the global teardown
//! ```

use std::rc::Rc;

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local, PromiseState};

use super::config::{self, Config};
use super::context::{self, caller};
use super::tree::{
    self, Counts, HookKind, J, Keyword, Kind, Loc, TIMEOUT_MAX, Test, create_subtest, fail,
    failure, failure_text, new_node, why,
};
use super::{
    Data, Item, V, at, calls, caught, data, events, func, invoke, item, length, none, object,
    promise, push, report, resolve, run, show, text_of, with,
};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::node::async_hooks;
use crate::node::errors::validate;

type Step<'s> = JsResult<Next<'s>>;

// ---- node:test --------------------------------------------------------------------------------------------

/// What a function of the module starts: bits 0 to 2 the keyword, bit 3 a suite.
const SUITE: i32 = 8;

const KEYWORDS: [(&str, Option<Keyword>); 5] = [
    ("", None),
    ("expectFailure", Some(Keyword::ExpectFailure)),
    ("skip", Some(Keyword::Skip)),
    ("todo", Some(Keyword::Todo)),
    ("only", Some(Keyword::Only)),
];

/// `test` or `suite` with its four members.
fn starter<'s>(cx: &mut Cx<'s>, suite: i32) -> JsResult<Local<'s, JsObject>> {
    let mut made = None;
    for (i, (name, _)) in (0..).zip(KEYWORDS) {
        let own = if name.is_empty() { "test" } else { name };
        let own = if i == 0 { own } else { "" };
        let f = calls::closure(cx, start_test, own, 3, Local::int32(i | suite));
        match made {
            None => made = f.as_object(),
            Some(test) => calls::add(cx, test, name, f)?,
        }
    }
    made.ok_or_else(|| super::broken(cx))
}

/// The function `test` with all exports of `node:test`.
pub(super) fn exports<'s>(cx: &mut Cx<'s>, _d: Data<'s>) -> JsResult<V<'s>> {
    let test = starter(cx, 0)?;
    let suite = starter(cx, SUITE)?;
    let hook = |cx: &mut Cx<'s>, kind: HookKind| {
        calls::closure(cx, module_hook, "", 2, Local::int32(kind as i32))
    };
    let members: [(&str, V<'s>); 10] = [
        ("after", hook(cx, HookKind::After)),
        ("afterEach", hook(cx, HookKind::AfterEach)),
        ("before", hook(cx, HookKind::Before)),
        ("beforeEach", hook(cx, HookKind::BeforeEach)),
        ("describe", suite.into()),
        (
            "getTestContext",
            calls::closure(cx, get_test_context, "getTestContext", 0, none()),
        ),
        ("it", test.into()),
        (
            "run",
            calls::closure(cx, super::runner::run_fn, "run", 0, none()),
        ),
        ("suite", suite.into()),
        ("test", test.into()),
    ];
    for (name, v) in members {
        calls::add(cx, test, name, v)?;
    }
    super::lazy_members(cx, test)?;
    Ok(test.into())
}

/// The test that a call of the module belongs to.
fn parent_now(cx: &mut Cx<'_>) -> JsResult<Test> {
    match run::current(cx)? {
        Some(test) if test.exists() => Ok(test),
        // (node's sentinel of the reporters has no such member)
        Some(_) => Err(calls::type_error(
            cx,
            "parent.createSubtest is not a function",
        )),
        None => lazy_root(cx),
    }
}

fn start_test<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let what = cx.closure_data(args.callee()).as_int32().unwrap_or(0);
    let keyword = KEYWORDS.get((what & 7) as usize).and_then(|k| k.1);
    let kind = match what & SUITE {
        0 => Kind::Test,
        _ => Kind::Suite,
    };
    let loc = caller(cx, &args);
    let parent = parent_now(cx)?;
    let given = [args.get(0), args.get(1), args.get(2)];
    let sub = create_subtest(cx, parent, kind, given, keyword, loc)?;
    if parent.get(|p| p.kind == Kind::Suite) {
        let p = promise(cx);
        resolve(cx, p.into(), none())?;
        return Ok(p.into());
    }
    start_subtest(cx, sub)
}

fn module_hook<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let kind = cx.closure_data(args.callee()).as_int32().unwrap_or(0);
    let kind = HookKind::ALL
        .get(kind as usize)
        .copied()
        .unwrap_or(HookKind::Before);
    let loc = caller(cx, &args);
    let parent = parent_now(cx)?;
    tree::create_hook(cx, parent, kind, args.get(0), args.get(1), loc)?;
    Ok(none())
}

fn get_test_context<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // (the code of a file that a run loads is in no test, as in node; a hook of the root has the context of the root)
    match run::current(cx)?.filter(|t| t.exists() && !t.is_root()) {
        Some(test) => context::of_test(cx, test),
        None => Ok(none()),
    }
}

/// `startSubtestAfterBootstrap(subtest)`: item 0 the test.
struct Begin;

impl Begin {
    fn build<'s>(cx: &mut Cx<'s>, test: Test, root: Test) -> Step<'s> {
        let built = test.js(cx, J::Build)?;
        if !built.is_undefined() {
            let mut list = root.js(cx, J::BuildSuites)?;
            if list.is_undefined() {
                list = cx.new_record(&[]).into();
                root.set(cx, J::BuildSuites, list)?;
            }
            push(cx, list, built)?;
        }
        if !root.harness(|h| std::mem::replace(&mut h.waits_for_build, true)) {
            let f = func(cx, wait_for_build, root.value());
            async_hooks::queue_microtask(cx, f)?;
        }
        Ok(flow::wait(root.js(cx, J::BuildPhase)?, 2))
    }
}

impl Flow for Begin {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> Step<'s> {
        let test = Test::of(s.get(cx, 0));
        let root = test.root();
        got.value(cx)?;
        match at {
            0 => {
                if root.js(cx, J::BuildPhase)?.is_undefined() {
                    return Ok(flow::wait(tree::start(cx, test)?, 3));
                }
                let boot = root.js(cx, J::Bootstrap)?;
                match boot.is_undefined() {
                    true => Begin::build(cx, test, root),
                    false => Ok(flow::wait(boot, 1)),
                }
            }
            1 => {
                root.set(cx, J::Bootstrap, none())?;
                Begin::build(cx, test, root)
            }
            2 => {
                root.set(cx, J::BuildPhase, none())?;
                Ok(flow::wait(tree::start(cx, test)?, 3))
            }
            _ => Ok(flow::done(none())),
        }
    }
}

pub(super) fn start_subtest<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<V<'s>> {
    begin::<Begin>(cx, &[test.value()])
}

fn begin<'s, F: Flow>(cx: &mut Cx<'s>, items: &[V<'s>]) -> JsResult<V<'s>> {
    Ok(flow::start::<F>(cx, (none(), none()), items)?.into())
}

/// `async waitForBuildPhase()`: item 0 the root.
struct WaitForBuild;

impl Flow for WaitForBuild {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> Step<'s> {
        let root = Test::of(s.get(cx, 0));
        got.value(cx)?;
        let list = root.js(cx, J::BuildSuites)?;
        if at == 0 && length(cx, list) > 0 {
            return Ok(flow::wait(run::wait_all(cx, list)?, 1));
        }
        // (a suite that is made while these wait is not one of this phase)
        let p = root.js(cx, J::BuildPhase)?;
        resolve(cx, p, none())?;
        Ok(flow::done(none()))
    }
}

fn wait_for_build<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let root = cx.closure_data(args.callee());
    begin::<WaitForBuild>(cx, &[root])?;
    Ok(none())
}

// ---- a new tree -------------------------------------------------------------------------------------------

/// What a new root is made of.
pub(super) struct NewTree<'s> {
    /// `{ concurrency, timeout, signal }`, or undefined.
    pub(super) options: V<'s>,
    pub(super) config: Config,
    /// Lists of RegExps, or undefined.
    pub(super) names: V<'s>,
    pub(super) skips: V<'s>,
    /// The file of the program.
    pub(super) entry: Option<String>,
}

/// `createTestTree(rootTestOptions, globalOptions)`.
pub(super) fn create_tree<'s>(cx: &mut Cx<'s>, new: NewTree<'s>) -> JsResult<Test> {
    let setup = new.config.global_setup.clone();
    let dir = new.config.cwd.clone();
    let config = Rc::new(new.config);
    let mut node = new_node(Kind::Test, None, Test::default());
    node.run_only = config.only;
    node.random = config.randomize.then_some(config.seed);
    if let Some(file) = &new.entry {
        node.entry_file = Some(file.as_str().into());
        node.loc = Some(Rc::new(Loc {
            line: 1,
            column: 1,
            file: context::path_of(file.clone()),
        }));
    }
    let name = calls::text(cx, "<root>")?;
    let noop = cx.intrinsic(ep9_vm::IntrinsicId::FunctionPrototype);
    let root = tree::add(cx, node, name, noop.into())?;
    let by_only = !config.only_by_flag || config.only;
    with(|s| {
        s.roots.borrow_mut().push(tree::Root {
            root,
            counts: Counts::default(),
            success: true,
            next_test_id: 1,
            by_name: !new.names.is_undefined() || !new.skips.is_undefined(),
            by_only,
            by_tags: config.tag_filters.is_some(),
            waits_for_build: false,
            can_push: false,
            places: Default::default(),
            snapshots: false,
            config: Rc::clone(&config),
        });
    });
    for (item, v) in [(J::NamePatterns, new.names), (J::SkipPatterns, new.skips)] {
        if !v.is_undefined() {
            root.set(cx, item, v)?;
        }
    }
    let p = promise(cx);
    root.set(cx, J::BuildPhase, p)?;
    events::give_stream(cx, root)?;
    let boot = bootstrap(cx, root, setup, &dir)?;
    root.set(cx, J::Bootstrap, boot)?;
    tree::root_options(cx, root, new.options)?;
    with(|s| s.global_root.set(Some(root)));
    watch_process(cx, root, &config)?;
    if config.coverage {
        // (ep9 is as a node that was built with no inspector)
        let text = "The inspector is disabled, coverage could not be collected";
        super::warning(cx, text)?;
    }
    report::begin_reruns(cx, root, &config)?;
    let time = tree::now();
    root.edit(|r| r.start = Some(time));
    Ok(root)
}

/// A diagnostic of the root that makes the run fail.
pub(super) fn not_ready(cx: &mut Cx<'_>, root: Test, text: &str) -> JsResult<()> {
    let text = calls::text(cx, text)?;
    tree::diagnostic(cx, root, text)?;
    root.harness(|h| h.success = false);
    super::fail_process(cx)
}

/// The patterns of `--test-name-pattern` and `--test-skip-pattern`: lists of RegExps, or undefined.
pub(super) fn flag_patterns<'s>(cx: &mut Cx<'s>) -> JsResult<[V<'s>; 2]> {
    let o = config::options();
    let names = config::patterns(cx, &o.name_patterns, "--test-name-pattern")?;
    Ok([
        names,
        config::patterns(cx, &o.skip_patterns, "--test-skip-pattern")?,
    ])
}

/// `lazyBootstrapRoot()`.
pub(super) fn lazy_root(cx: &mut Cx<'_>) -> JsResult<Test> {
    if let Some(root) = with(|s| s.global_root.get()) {
        return Ok(root);
    }
    let process = item(cx, Item::Process)?;
    let argv = calls::read(cx, process, "argv")?;
    let entry = match argv.is_undefined_or_null() {
        true => none(),
        false => calls::read(cx, argv, "1")?,
    };
    let entry = text_of(cx, entry)?.filter(|t| !t.is_empty());
    let config = config::command_line(cx)?;
    let mut patterns = [none(), none()];
    if !config.is_test_runner || config.no_isolation {
        patterns = flag_patterns(cx)?;
    }
    let [names, skips] = patterns;
    let tree = NewTree {
        options: none(),
        config,
        names,
        skips,
        entry,
    };
    let root = create_tree(cx, tree)?;
    events::watch_summary(cx, root)?;
    let boot = root.js(cx, J::Bootstrap)?;
    let ready = set_up_reporters(cx, root)?;
    let both = cx.new_record(&[boot, ready]);
    let both = run::wait_all(cx, both.into())?;
    root.set(cx, J::Bootstrap, both)?;
    Ok(root)
}

// ---- the global setup -------------------------------------------------------------------------------------

/// `import(specifier)`: a bare name resolves from the current directory.
pub(super) fn import<'s>(cx: &mut Cx<'s>, specifier: V<'s>) -> JsResult<V<'s>> {
    let source = crate::runtime::BOOT_SOURCE;
    let f = crate::node::run_lib_ts(cx, crate::module::EVAL_NAME, source)?;
    calls::call(cx, f, none(), &[specifier])
}

/// The URL of a file, seen from the directory `dir`.
pub(super) fn file_url(dir: &str, path: &str) -> String {
    let path = std::path::Path::new(dir).join(path);
    let path = std::path::absolute(&path)
        .unwrap_or(path)
        .display()
        .to_string();
    crate::module::file_url(&path, cfg!(windows)).unwrap_or(path)
}

fn bootstrap<'s>(cx: &mut Cx<'s>, root: Test, path: Option<String>, dir: &str) -> JsResult<V<'s>> {
    let url = match path.filter(|_| !with(|s| s.setup_ran.replace(true))) {
        Some(path) => calls::text(cx, &file_url(dir, &path))?,
        None => none(),
    };
    begin::<Bootstrap>(cx, &[root.value(), url])
}

/// `runBootstrap()`: items 0 the root, 1 the URL of the file.
struct Bootstrap;

impl Flow for Bootstrap {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> Step<'s> {
        let module = got.value(cx)?;
        let url = s.get(cx, 1);
        if at == 0 {
            return match url.is_undefined() {
                true => Ok(flow::done(none())),
                false => Ok(flow::wait(import(cx, url)?, 1)),
            };
        }
        if at == 2 {
            return Ok(flow::done(none()));
        }
        let setup = calls::read(cx, module, "globalSetup")?;
        if cx.to_boolean(setup) {
            validate::function(cx, setup, "globalSetupModule.globalSetup".into())?;
        }
        let teardown = calls::read(cx, module, "globalTeardown")?;
        if cx.to_boolean(teardown) {
            validate::function(cx, teardown, "globalSetupModule.globalTeardown".into())?;
            Test::of(s.get(cx, 0)).set(cx, J::Teardown, teardown)?;
        }
        match cx.to_boolean(setup) {
            true => Ok(flow::wait(calls::call(cx, setup, none(), &[])?, 2)),
            false => Ok(flow::done(none())),
        }
    }
}

// ---- the reporters ----------------------------------------------------------------------------------------

/// `globalOptions.setup(reporter)`, in the scope of the reporters.
pub(super) fn set_up_reporters<'s>(cx: &mut Cx<'s>, root: Test) -> JsResult<V<'s>> {
    let frame = events::reporter_frame(cx)?;
    let before = cx.swap_async_context(frame);
    let ready = begin::<SetUpReporters>(cx, &[root.value(), none()]);
    cx.swap_async_context(before);
    ready
}

/// Items 0 the root, 1 the list of `{ reporter, destination }`.
struct SetUpReporters;

impl Flow for SetUpReporters {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> Step<'s> {
        got.value(cx)?;
        let root = Test::of(s.get(cx, 0));
        if at == 0 {
            let config = root.config().unwrap_or_default();
            let (list, all) = (cx.new_record(&[]), cx.new_record(&[]));
            s.set(cx, 1, list);
            for (name, destination) in config.reporters.iter().zip(&config.destinations) {
                let pair = object(cx, &[])?;
                push(cx, list.into(), pair.into())?;
                let name = calls::text(cx, name)?;
                let destination = calls::text(cx, destination)?;
                let one = begin::<LoadReporter>(cx, &[name, destination, pair.into()])?;
                push(cx, all.into(), one)?;
            }
            return Ok(flow::wait(run::wait_all(cx, all.into())?, 1));
        }
        let list = s.get(cx, 1);
        let stream = root.js(cx, J::Stream)?;
        for i in 0..length(cx, list) {
            let pair = at_pair(cx, list, i)?;
            pipe_reporter(cx, stream, pair)?;
        }
        data(cx)?.put(cx, Item::Reporters, list)?;
        Ok(flow::done(none()))
    }
}

/// `[reporter, destination]`.
fn at_pair<'s>(cx: &mut Cx<'s>, list: V<'s>, i: u64) -> JsResult<[V<'s>; 2]> {
    let pair = at(cx, list, i)?;
    Ok([
        calls::read(cx, pair, "reporter")?,
        calls::read(cx, pair, "destination")?,
    ])
}

/// Items 0 the name of a reporter, 1 the name of its destination, 2 the pair that gets both.
struct LoadReporter;

impl Flow for LoadReporter {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> Step<'s> {
        let (name, pair) = (s.get(cx, 0), s.get(cx, 2));
        let Some(pair) = pair.as_object() else {
            return Err(super::broken(cx));
        };
        let mut reporter = got.value(cx)?;
        let text = show(cx, name)?;
        if at == 0 {
            let to = s.get(cx, 1);
            let process = item(cx, Item::Process)?;
            let to = match show(cx, to)?.as_str() {
                "stdout" => calls::read(cx, process, "stdout")?,
                "stderr" => calls::read(cx, process, "stderr")?,
                _ => {
                    let options = object(cx, &[("flush", Local::boolean(true))])?;
                    super::call_of(cx, "node:fs", "createWriteStream", &[to, options.into()])?
                }
            };
            calls::add(cx, pair, "destination", to)?;
            let built_in = match text.as_str() {
                "spec" => Some(report::new_spec(cx)?),
                "lcov" => Some(report::new_lcov(cx, none())?),
                "dot" | "tap" | "junit" => Some(super::lib(cx, &text)?),
                // (only a child process of a run has it)
                "v8-serializer" if config::is_child(cx)? => Some(super::lib(cx, "v8")?),
                _ => None,
            };
            if let Some(made) = built_in {
                calls::add(cx, pair, "reporter", made)?;
                return Ok(flow::done(none()));
            }
            return Ok(flow::wait(import(cx, name)?, 1));
        }
        if !reporter.is_undefined_or_null() {
            let default = calls::read(cx, reporter, "default")?;
            if cx.to_boolean(default) {
                reporter = default;
            }
        }
        if !reporter.is_undefined_or_null() {
            let proto = calls::read(cx, reporter, "prototype")?;
            let is_class = match proto.as_object() {
                Some(proto) => cx.get_own_property(proto, "constructor")?.is_some(),
                None => false,
            };
            if is_class {
                reporter = calls::construct(cx, reporter, &[])?;
            }
        }
        if !cx.to_boolean(reporter) {
            return Err(tree::arg_value(
                cx,
                "Reporter",
                name,
                "is not a valid reporter",
            ));
        }
        calls::add(cx, pair, "reporter", reporter)?;
        Ok(flow::done(none()))
    }
}

/// What node's `duplexify` says of an object that is no stream.
const NO_REPORTER: [&str; 9] = [
    "Blob",
    "ReadableStream",
    "WritableStream",
    "Stream",
    "Iterable",
    "AsyncIterable",
    "Function",
    "{ readable, writable } pair",
    "Promise",
];

/// node's `isNodeStream`.
fn is_stream<'s>(cx: &mut Cx<'s>, v: V<'s>) -> JsResult<bool> {
    if !v.is_object() {
        return Ok(false);
    }
    let on = calls::read(cx, v, "on")?.is_callable();
    Ok(on
        && (calls::read(cx, v, "write")?.is_callable()
            || calls::read(cx, v, "pipe")?.is_callable()))
}

/// `compose(source, reporter).pipe(destination)`. A function gets a stream of its own to read from.
pub(super) fn pipe_reporter<'s>(
    cx: &mut Cx<'s>,
    source: V<'s>,
    [reporter, destination]: [V<'s>; 2],
) -> JsResult<()> {
    let stream = super::module(cx, "node:stream")?;
    if !reporter.is_callable() {
        if !is_stream(cx, reporter)? {
            return Err(tree::arg_type(cx, "body", &NO_REPORTER, reporter));
        }
        let out = invoke(cx, source, "pipe", &[reporter])?;
        invoke(cx, out, "pipe", &[destination])?;
        return Ok(());
    }
    let class = calls::read(cx, stream, "PassThrough")?;
    let options = object(cx, &[("objectMode", Local::boolean(true))])?;
    let own = calls::construct(cx, class, &[options.into()])?;
    invoke(cx, source, "pipe", &[own])?;
    let texts = calls::call(cx, reporter, none(), &[own])?;
    if cx.is_promise(texts) {
        // (an async function: it writes by itself)
        return Ok(());
    }
    let mut is_list = false;
    if !texts.is_undefined_or_null() {
        for name in ["asyncIterator", "iterator"] {
            let symbol = crate::node::inspect::sym_well_known(cx, name)?;
            is_list |= cx.get_v(texts, symbol)?.is_callable();
        }
    }
    if !is_list {
        let want = "Iterable, AsyncIterable or AsyncFunction";
        return Err(crate::node::errors::invalid_return_value(
            cx, want, "body", texts,
        ));
    }
    let class = calls::read(cx, stream, "Readable")?;
    let out = invoke(cx, class, "from", &[texts])?;
    invoke(cx, out, "pipe", &[destination])?;
    Ok(())
}

/// The end of the process with `--test-force-exit`: a promise for the last text of each reporter.
pub(super) fn close_reporters<'s>(cx: &mut Cx<'s>) -> JsResult<V<'s>> {
    let list = data(cx)?.item(cx, Item::Reporters);
    let all = cx.new_record(&[]);
    for i in 0..length(cx, list) {
        let [_, destination] = at_pair(cx, list, i)?;
        let p = promise(cx);
        let parts = cx.new_record(&[p.into(), destination]);
        let f = func(cx, unpiped, parts.into());
        let name = calls::text(cx, "unpipe")?;
        invoke(cx, destination, "on", &[name, f])?;
        push(cx, all.into(), p.into())?;
    }
    run::wait_all(cx, all.into())
}

fn unpiped<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = Data::of(cx, &args)?;
    let (p, destination) = (parts.item(cx, 0_u64), parts.item(cx, 1_u64));
    let closed = calls::read(cx, destination, "closed")?;
    let close = calls::read(cx, destination, "close")?;
    if !cx.to_boolean(closed) && close.is_callable() {
        let done = func(cx, settle, p);
        calls::call(cx, close, destination, &[done])?;
    } else {
        resolve(cx, p, none())?;
    }
    Ok(none())
}

/// `resolve()` of the promise in the closure data.
pub(super) fn settle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let p = cx.closure_data(args.callee());
    if let Some(o) = p.as_object().filter(|_| cx.is_promise(p))
        && cx.promise_state(o)? == PromiseState::Pending
    {
        resolve(cx, p, args.get(0))?;
    }
    Ok(none())
}

// ---- what the process tells -------------------------------------------------------------------------------

/// The listeners of a root, in the order in which node adds them. The last two only for a run of files.
const LISTENERS: [(&str, J, HostFn); 5] = [
    ("uncaughtException", J::OnUncaught, on_uncaught),
    ("unhandledRejection", J::OnRejection, on_rejection),
    ("beforeExit", J::OnBeforeExit, on_before_exit),
    ("SIGINT", J::OnSignal, on_signal),
    ("SIGTERM", J::OnSignal, on_signal),
];

fn watch_process(cx: &mut Cx<'_>, root: Test, config: &Config) -> JsResult<()> {
    let process = item(cx, Item::Process)?;
    let n = if config.is_test_runner { 5 } else { 3 };
    for (name, place, f) in LISTENERS.into_iter().take(n) {
        let mut listener = root.js(cx, place)?;
        if listener.is_undefined() {
            listener = func(cx, f, root.value());
            root.set(cx, place, listener)?;
        }
        let name = calls::text(cx, name)?;
        invoke(cx, process, "on", &[name, listener])?;
    }
    Ok(())
}

fn leave_process(cx: &mut Cx<'_>, root: Test) -> JsResult<()> {
    let process = item(cx, Item::Process)?;
    for (name, place, _) in LISTENERS {
        let listener = root.js(cx, place)?;
        if !listener.is_undefined() {
            let name = calls::text(cx, name)?;
            invoke(cx, process, "removeListener", &[name, listener])?;
        }
    }
    Ok(())
}

fn on_uncaught<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    on_error(cx, &args, "uncaughtException")
}

fn on_rejection<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    on_error(cx, &args, "unhandledRejection")
}

/// `createProcessEventHandler(eventName, rootTest)`.
fn on_error<'s>(cx: &mut Cx<'s>, args: &Args<'s>, event: &str) -> JsResult<Local<'s>> {
    let root = Test::of(cx.closure_data(args.callee()));
    let e = args.get(0);
    // A run that did not start: it cannot report the error.
    if !root.js(cx, J::Bootstrap)?.is_undefined() {
        return Err(cx.throw(e));
    }
    let test = run::current(cx)?;
    // A reporter threw.
    if test.is_some_and(|t| !t.exists()) {
        return Err(cx.throw(e));
    }
    if let Some(test) = test.filter(|t| t.get(|n| !n.finished && n.hook.is_none())) {
        let e = failure(cx, e, event)?;
        fail(cx, test, e)?;
        run::abort(cx, test)?;
        return Ok(none());
    }
    let shown = show(cx, e)?;
    let text = match test {
        Some(test) => {
            let name = match test.get(|n| n.hook) {
                Some(hook) => format!("Test hook \"{}\"", hook.name()),
                None => {
                    let name = test.name(cx)?;
                    format!("Test \"{}\"", show(cx, name)?)
                }
            };
            let mut place = String::new();
            if let Some(loc) = test.get(|n| n.loc.clone()) {
                let dir = root.config().unwrap_or_default();
                let file = relative(cx, &dir.cwd, &loc.file)?;
                place = format!(" at {file}:{}:{}", loc.line, loc.column);
            }
            format!(
                "Error: {name}{place} generated asynchronous activity after the test ended. This \
                 activity created the error \"{shown}\" and would have caused the test to fail, but \
                 instead triggered an {event} event."
            )
        }
        None => format!(
            "Error: A resource generated asynchronous activity after the test ended. This activity \
             created the error \"{shown}\" which triggered an {event} event, caught by the test runner."
        ),
    };
    not_ready(cx, root, &text)?;
    Ok(none())
}

/// `path.relative(from, to)`.
pub(super) fn relative(cx: &mut Cx<'_>, from: &str, to: &str) -> JsResult<String> {
    let (from, to) = (calls::text(cx, from)?, calls::text(cx, to)?);
    let text = super::call_of(cx, "node:path", "relative", &[from, to])?;
    show(cx, text)
}

// ---- the end ----------------------------------------------------------------------------------------------

/// `async exitHandler(kill)`: items 0 the root, 1 `kill`, 2 the timer that keeps the process.
struct End;

impl Flow for End {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> Step<'s> {
        let root = Test::of(s.get(cx, 0));
        got.value(cx)?;
        let hooks = tree::hooks_of(root, HookKind::Before) + tree::hooks_of(root, HookKind::After);
        if at == 0 && hooks > 0 && root.get(|r| r.subtests.is_empty()) {
            // The hooks run also in a program with no tests.
            return Ok(flow::wait(run::run(cx, root, none())?, 1));
        }
        if at <= 1 && s.get(cx, 1).as_bool() != Some(true) {
            let done = root.js(cx, J::Done)?;
            if !done.is_undefined() {
                let set = item(cx, Item::SetInterval)?;
                let noop = func(cx, settle, none());
                let timer = calls::call(cx, set, none(), &[noop, Local::number(TIMEOUT_MAX)])?;
                s.set(cx, 2, timer);
                return Ok(flow::wait(done, 2));
            }
        }
        if at <= 2 {
            let timer = s.get(cx, 2);
            if !timer.is_undefined() {
                let clear = item(cx, Item::ClearInterval)?;
                calls::call(cx, clear, none(), &[timer])?;
            }
            let text =
                "Promise resolution is still pending but the event loop has already resolved";
            let e = failure_text(cx, text, why::CANCELLED)?;
            tree::post_run(cx, root, e)?;
            let teardown = root.js(cx, J::Teardown)?;
            if !teardown.is_undefined() {
                let done = calls::call(cx, teardown, none(), &[])?;
                return Ok(flow::wait(done, 3));
            }
        }
        root.set(cx, J::Teardown, none())?;
        leave_process(cx, root)?;
        Ok(flow::done(none()))
    }
}

/// `harness.teardown()`.
pub(super) fn tear_down<'s>(cx: &mut Cx<'s>, root: Test) -> JsResult<V<'s>> {
    begin::<End>(cx, &[root.value(), none(), none()])
}

fn on_before_exit<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let root = Test::of(cx.closure_data(args.callee()));
    tear_down(cx, root)
}

fn on_signal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let root = cx.closure_data(args.callee());
    begin::<Interrupt>(cx, &[root])
}

/// `async terminationHandler()`: item 0 the root.
struct Interrupt;

impl Flow for Interrupt {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> Step<'s> {
        let root = Test::of(s.get(cx, 0));
        got.value(cx)?;
        if at == 0 && events::interrupted(cx, root)? {
            // The reporter writes what the event says.
            let p = promise(cx);
            let f = func(cx, settle, p.into());
            let set = item(cx, Item::SetImmediate)?;
            calls::call(cx, set, none(), &[f])?;
            return Ok(flow::wait(p, 1));
        }
        if at <= 1 {
            let yes = Local::boolean(true);
            return Ok(flow::wait(
                begin::<End>(cx, &[root.value(), yes, none()])?,
                2,
            ));
        }
        let process = item(cx, Item::Process)?;
        invoke(cx, process, "exit", &[])?;
        Ok(flow::done(none()))
    }
}

/// Whether the promise of a start is over, for a wait that wants no error of it.
pub(super) fn settled_all<'s>(cx: &mut Cx<'s>, list: V<'s>) -> JsResult<V<'s>> {
    let all = cx.new_record(&[]);
    for i in 0..length(cx, list) {
        let one = at(cx, list, i)?;
        let p = promise(cx);
        let f = func(cx, settle, p.into());
        super::when(cx, one, f, f)?;
        push(cx, all.into(), p.into())?;
    }
    run::wait_all(cx, all.into())
}

/// What a call gives; its throw as a rejected promise.
pub(super) fn as_promise<'s>(cx: &mut Cx<'s>, r: JsResult<V<'s>>) -> JsResult<V<'s>> {
    match caught(cx, r)? {
        Ok(v) => Ok(v),
        Err(e) => {
            let p = promise(cx);
            super::reject(cx, p.into(), e)?;
            Ok(p.into())
        }
    }
}

//! `run()` and `ep9 run --test`: many files, each in a process of its own or all in this one (node's
//! `lib/internal/test_runner/runner.js` and `lib/internal/main/test_runner.js`).
//!
//! ```text
//!  run(options) ─► the checks ─► create_tree ─► RunChain: the global setup ─► setup(stream) ─┬─► run_file, each file
//!       ▲                                                                                    └─► RunHere: import, each file
//!  main (--test)
//!
//!  run_file ─► a test of the kind File ─► spawn(execPath, args) ─► stdout ─► wire.rs ─► add_to_report ─► the stream
//! ```
//!
//! The events of a file wait for the turn of the file ([`J::Reports`]), but those that tell what happens now.

use std::rc::Rc;

use ep9_vm::{Args, Cx, JsResult, Local};

use super::config::{self, Config, parallelism};
use super::harness::{self, NewTree};
use super::tree::{
    self, J, Kind, Loc, Test, arg_type, arg_value, create_subtest, fail, failure_text, is_regexp,
    tag_filter, tell_tags, why,
};
use super::wire::{self, Input, Part};
use super::{
    Data, Item, V, at, calls, cwd, events, func, invoke, is_text, item, length, none, object,
    promise, push, report, resolve, run, show, text_of, with,
};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::keep;
use crate::node::buffer::ViewBytes;
use crate::node::errors::validate;
use crate::node::fs::test_files;
use crate::node::{line, shared};

type Step<'s> = JsResult<Next<'s>>;

// ---- the options ------------------------------------------------------------------------------------------

/// The items of the record of a run.
#[derive(Clone, Copy)]
#[repr(u8)]
enum O {
    Root,
    Files,
    /// The arguments of a child process before and behind the name of its file.
    Head,
    Tail,
    Env,
    Cwd,
    Signal,
    Setup,
    NoIsolation,
    /// How many numbers of workers there are, and how many files got one.
    Workers,
    Started,
    Count,
}

/// `options[name]`, for an option that can be null too.
fn given<'s>(cx: &mut Cx<'s>, options: V<'s>, name: &str) -> JsResult<Option<V<'s>>> {
    let v = calls::read(cx, options, name)?;
    Ok((!v.is_undefined_or_null()).then_some(v))
}

fn flag<'s>(cx: &mut Cx<'s>, v: Option<V<'s>>, name: &str) -> JsResult<Option<bool>> {
    if let Some(v) = v {
        validate::boolean(cx, v, name.into())?;
    }
    Ok(v.and_then(|v| v.as_bool()))
}

/// The texts of an Array of strings; node's `validateStringArray`. undefined: none.
fn strings<'s>(cx: &mut Cx<'s>, v: V<'s>, name: &str) -> JsResult<Vec<String>> {
    if v.is_undefined() {
        return Ok(Vec::new());
    }
    validate::array(cx, v, name.into())?;
    let mut all = Vec::new();
    for i in 0..length(cx, v) {
        let one = at(cx, v, i)?;
        validate::string(cx, one, (&*format!("{name}[{i}]")).into())?;
        all.push(show(cx, one)?);
    }
    Ok(all)
}

/// node's `validatePath`, and the path as a text.
fn path<'s>(cx: &mut Cx<'s>, v: V<'s>, name: &str) -> JsResult<String> {
    let text = match text_of(cx, v)? {
        Some(text) => text,
        None => {
            let Some(bytes) = ViewBytes::of_uint8(cx, v)? else {
                return Err(arg_type(cx, name, &["string", "Buffer", "URL"], v));
            };
            let mut all = Vec::new();
            bytes.read_into(cx, &mut all)?;
            String::from_utf8_lossy(&all).into_owned()
        }
    };
    if text.contains('\0') {
        let why = "must be a string, Uint8Array, or URL without null bytes";
        return Err(arg_value(cx, name, v, why));
    }
    Ok(text)
}

/// The value as a list: `Array.isArray(v) ? v : [v]`.
fn listed<'s>(cx: &mut Cx<'s>, v: V<'s>) -> JsResult<V<'s>> {
    if v.is_object() && cx.is_array_or_throw(v)? {
        return Ok(v);
    }
    let list = cx.new_array();
    push(cx, list.into(), v)?;
    Ok(list.into())
}

/// `options.testNamePatterns` and `testSkipPatterns`: a list of RegExps; undefined: none.
fn patterns<'s>(cx: &mut Cx<'s>, v: Option<V<'s>>, name: &str) -> JsResult<V<'s>> {
    let Some(v) = v else {
        return Ok(none());
    };
    let (all, v) = (cx.new_record(&[]), listed(cx, v)?);
    for i in 0..length(cx, v) {
        let one = at(cx, v, i)?;
        let name = format!("{name}[{i}]");
        let re = match one.is_string() {
            _ if is_regexp(cx, one) => one,
            true => config::regexp(cx, one, &name)?,
            false => return Err(arg_type(cx, &name, &["string", "RegExp"], one)),
        };
        push(cx, all.into(), re)?;
    }
    Ok(all.into())
}

/// An option of a run that another one rules out.
fn excluded<'s>(cx: &mut Cx<'s>, name: &str, v: Option<V<'s>>, with: &str) -> JsResult<()> {
    match v {
        Some(v) if cx.to_boolean(v) || v.is_number() => Err(arg_value(
            cx,
            name,
            v,
            &format!("is not supported with {with}"),
        )),
        _ => Ok(()),
    }
}

/// `options.shard`: the files `i` with `i % total == index - 1`.
fn shard<'s>(cx: &mut Cx<'s>, v: Option<V<'s>>) -> JsResult<Option<(f64, f64)>> {
    let Some(v) = v else {
        return Ok(None);
    };
    validate::object(cx, v, "options.shard".into(), 0)?;
    let (index, total) = (calls::read(cx, v, "index")?, calls::read(cx, v, "total")?);
    let most = validate::SAFE.1;
    let total = validate::integer(cx, total, "options.shard.total".into(), (1.0, most))?;
    let index = validate::integer(cx, index, "options.shard.index".into(), (1.0, total))?;
    Ok(Some((index, total)))
}

/// `validateOneOf(isolation, 'options.isolation', ['process', 'none'])`: whether it is "none".
fn isolation<'s>(cx: &mut Cx<'s>, v: V<'s>) -> JsResult<bool> {
    if v.is_undefined() {
        return Ok(false);
    }
    let allowed = calls::texts(cx, &mut ["process", "none"].into_iter())?;
    validate::one_of(cx, v, "options.isolation".into(), allowed)?;
    is_text(cx, v, "none")
}

/// `run(options)`.
pub(super) fn run_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut options = args.get(0);
    if options.is_undefined() {
        options = object(cx, &[])?.into();
    }
    validate::object(cx, options, "options".into(), 0)?;
    let root = start(cx, options)?;
    root.js(cx, J::Stream)
}

/// node's `run`, with the members of `options` read once.
fn start<'s>(cx: &mut Cx<'s>, options: V<'s>) -> JsResult<Test> {
    let read = calls::read;
    let names = given(cx, options, "testNamePatterns")?;
    let skips = given(cx, options, "testSkipPatterns")?;
    let tags = given(cx, options, "testTagFilters")?;
    let shard_given = given(cx, options, "shard")?;
    let [excludes, includes] = [
        given(cx, options, "coverageExcludeGlobs")?,
        given(cx, options, "coverageIncludeGlobs")?,
    ];
    let concurrency = read(cx, options, "concurrency")?;
    let timeout = read(cx, options, "timeout")?;
    let signal = read(cx, options, "signal")?;
    let files = given(cx, options, "files")?;
    let force_exit = given(cx, options, "forceExit")?;
    let isolation_given = read(cx, options, "isolation")?;
    let watch = given(cx, options, "watch")?;
    let setup = given(cx, options, "setup")?;
    let global_setup = given(cx, options, "globalSetupPath")?;
    let only = given(cx, options, "only")?;
    let globs = given(cx, options, "globPatterns")?;
    let coverage = read(cx, options, "coverage")?;
    let least = [
        ("options.lineCoverage", read(cx, options, "lineCoverage")?),
        (
            "options.branchCoverage",
            read(cx, options, "branchCoverage")?,
        ),
        (
            "options.functionCoverage",
            read(cx, options, "functionCoverage")?,
        ),
    ];
    let randomize_given = given(cx, options, "randomize")?;
    let seed_given = given(cx, options, "randomSeed")?;
    let exec_argv = read(cx, options, "execArgv")?;
    let argv = read(cx, options, "argv")?;
    let dir = read(cx, options, "cwd")?;
    let rerun = read(cx, options, "rerunFailuresFilePath")?;
    let env = given(cx, options, "env")?;

    if let Some(files) = files {
        validate::array(cx, files, "options.files".into())?;
    }
    let watches = flag(cx, watch, "options.watch")? == Some(true);
    let forces = flag(cx, force_exit, "options.forceExit")? == Some(true);
    if forces && watches {
        let why = "is not supported with watch mode";
        return Err(arg_value(
            cx,
            "options.forceExit",
            Local::boolean(true),
            why,
        ));
    }
    let is_only = flag(cx, only, "options.only")?;
    if let Some(globs) = globs {
        validate::array(cx, globs, "options.globPatterns".into())?;
    }
    let mut randomize = flag(cx, randomize_given, "options.randomize")? == Some(true);
    let mut seed = None;
    if let Some(v) = seed_given {
        let n = validate::integer(cx, v, "options.randomSeed".into(), validate::UINT32)?;
        seed = Some(n as u32);
        randomize = true;
    }
    if watches {
        excluded(cx, "options.randomSeed", seed_given, "watch mode")?;
        excluded(cx, "options.randomize", randomize_given, "watch mode")?;
    }
    let rerun = match cx.to_boolean(rerun) {
        true => {
            let file = path(cx, rerun, "options.rerunFailuresFilePath")?;
            excluded(cx, "options.randomSeed", seed_given, "rerun failures mode")?;
            excluded(
                cx,
                "options.randomize",
                randomize_given,
                "rerun failures mode",
            )?;
            Some(file)
        }
        false => None,
    };
    if randomize && seed.is_none() {
        seed = Some(config::new_seed(cx)?);
    }
    let dir = match dir.is_undefined() {
        true => cwd(cx)?,
        false => {
            validate::string(cx, dir, "options.cwd".into())?;
            show(cx, dir)?
        }
    };
    if let (Some(globs), Some(files)) = (globs, files)
        && length(cx, globs) > 0
        && length(cx, files) > 0
    {
        let why = "is not supported when specifying 'options.files'";
        return Err(arg_value(cx, "options.globPatterns", globs, why));
    }
    let shard = shard(cx, shard_given)?;
    if shard.is_some()
        && let Some(watch) = watch
        && watches
    {
        let why = "shards not supported with watch mode";
        return Err(arg_value(cx, "options.shard", watch, why));
    }
    if let Some(setup) = setup {
        validate::function(cx, setup, "options.setup".into())?;
    }
    let names = patterns(cx, names, "options.testNamePatterns")?;
    let skips = patterns(cx, skips, "options.testSkipPatterns")?;
    let tags = tag_filters(cx, tags)?;
    let no_isolation = isolation(cx, isolation_given)?;
    let coverage = match coverage.is_undefined() {
        true => false,
        false => flag(cx, Some(coverage), "options.coverage")? == Some(true),
    };
    for (globs, name) in [
        (excludes, "options.coverageExcludeGlobs"),
        (includes, "options.coverageIncludeGlobs"),
    ] {
        if let Some(globs) = globs {
            let globs = listed(cx, globs)?;
            strings(cx, globs, name)?;
        }
    }
    for (name, v) in least {
        if !v.is_undefined() {
            validate::integer(cx, v, name.into(), (0.0, 100.0))?;
        }
    }
    let argv = strings(cx, argv, "options.argv")?;
    let exec_argv = strings(cx, exec_argv, "options.execArgv")?;
    let global_setup = match global_setup {
        Some(v) => Some(path(cx, v, "options.globalSetupPath")?),
        None => None,
    };
    if let Some(env) = env {
        validate::object(cx, env, "options.env".into(), 0)?;
        if no_isolation {
            let why = "is not supported with isolation='none'";
            return Err(arg_value(cx, "options.env", env, why));
        }
    }
    if watches {
        return Err(calls::error(cx, "ep9 has no watch mode of node:test yet"));
    }

    // (`{ ...parseCommandLine(), ... }`)
    let own = config::command_line(cx)?;
    let mut tree_names = [none(), none()];
    if !own.is_test_runner || own.no_isolation {
        tree_names = harness::flag_patterns(cx)?;
    }
    if no_isolation {
        for (to, v) in tree_names.iter_mut().zip([names, skips]) {
            if !v.is_undefined() {
                *to = v;
            }
        }
    }
    let workers = match own.is_test_runner && !own.no_isolation {
        false => 1.0,
        true => own
            .concurrency
            .unwrap_or_else(|| (parallelism() - 1.0).max(1.0)),
    };
    let config = Config {
        cwd: dir.clone(),
        only: match is_only {
            Some(only) if no_isolation => only,
            _ => own.only,
        },
        coverage,
        rerun,
        global_setup,
        randomize,
        seed: seed.unwrap_or(0),
        tag_filters: tags,
        ..own
    };
    let head = child_args(cx, &config, [names, skips], is_only == Some(true), forces)?;
    let options = object(
        cx,
        &[
            ("concurrency", concurrency),
            ("timeout", timeout),
            ("signal", signal),
        ],
    )?;
    let [names, skips] = tree_names;
    let root = harness::create_tree(
        cx,
        NewTree {
            options: options.into(),
            config,
            names,
            skips,
            entry: None,
        },
    )?;
    let files = match files {
        Some(files) => files,
        None => found_files(cx, globs, &dir)?,
    };
    if randomize {
        let text = format!("Randomized test order seed: {}", seed.unwrap_or(0));
        let text = calls::text(cx, &text)?;
        tree::diagnostic(cx, root, text)?;
    }
    let files = one_shard(cx, files, shard)?;

    let run = Data::new::<{ O::Count as usize }>(cx);
    run.put(cx, O::Root as u64, root.value())?;
    run.put(cx, O::Files as u64, files)?;
    run.put(cx, O::Setup as u64, setup.unwrap_or(none()))?;
    run.put(cx, O::Signal as u64, signal)?;
    run.put(cx, O::Env as u64, env.unwrap_or(none()))?;
    let dir = calls::text(cx, &dir)?;
    run.put(cx, O::Cwd as u64, dir)?;
    run.put(cx, O::NoIsolation as u64, Local::boolean(no_isolation))?;
    run.put(cx, O::Workers as u64, Local::number(workers))?;
    let mut head = head;
    if let Some(ms) = root.get(|r| r.timeout) {
        head.push(format!("--test-timeout={}", config::number_text(cx, ms)?));
    }
    let more = more_args(root, randomize, seed);
    head.extend(more.into_iter().chain(exec_argv));
    for (place, texts) in [(O::Head, &head), (O::Tail, &argv)] {
        let list = calls::texts(cx, &mut texts.iter().map(String::as_str))?;
        run.put(cx, place as u64, list)?;
    }
    if no_isolation {
        let process = item(cx, Item::Process)?;
        let env = calls::read(cx, process, "env")?;
        let one = calls::text(cx, "1")?;
        cx.put(env, "NODE_TEST_WORKER_ID", one)?;
    } else if config::env_text(cx, "NODE_TEST_CONTEXT")?.is_some() {
        let process = item(cx, Item::Process)?;
        let text = "node:test run() is being called recursively within a test file. skipping running files.";
        let text = calls::text(cx, text)?;
        invoke(cx, process, "emitWarning", &[text])?;
        tree::post_run(cx, root, none())?;
        return Ok(root);
    }
    flow::start::<RunChain>(cx, (none::<'s>(), none()), &[run.value()])?;
    Ok(root)
}

fn tag_filters<'s>(cx: &mut Cx<'s>, v: Option<V<'s>>) -> JsResult<Option<Vec<String>>> {
    let Some(v) = v else {
        return Ok(None);
    };
    let v = listed(cx, v)?;
    let n = length(cx, v);
    if n == 0 {
        return Ok(None);
    }
    tell_tags(cx)?;
    let mut all = Vec::new();
    for i in 0..n {
        let one = at(cx, v, i)?;
        all.push(tag_filter(
            cx,
            one,
            &format!("options.testTagFilters[{i}]"),
        )?);
    }
    Ok(Some(all))
}

// ---- the files --------------------------------------------------------------------------------------------

/// The files that a run with no pattern takes (node's `kDefaultPattern`).
fn default_pattern(typescript: bool) -> String {
    let more = if typescript { ",ts,mts,cts" } else { "" };
    format!("**/{{test,test/**/*,test-*,*[._-]test}}.{{js,mjs,cjs{more}}}")
}

/// `createTestFileList(patterns, cwd)`; undefined: no patterns.
fn found_files<'s>(cx: &mut Cx<'s>, globs: Option<V<'s>>, dir: &str) -> JsResult<V<'s>> {
    let mut given = match globs {
        Some(globs) => strings(cx, globs, "patterns")?,
        None => Vec::new(),
    };
    if given.is_empty() {
        given.push(default_pattern(shared(cx)?.node.on("--strip-types")));
    }
    let k = super::keep(cx)?;
    let patterns = calls::texts(cx, &mut given.iter().map(String::as_str))?;
    let (files, has_magic) = test_files(cx, k, patterns.into(), dir)?;
    if globs.is_some() && length(cx, files) == 0 && !has_magic {
        let text = calls::text(cx, &format!("Could not find '{}'", given.join(", ")))?;
        super::call_of(cx, "node:console", "error", &[text])?;
        let process = item(cx, Item::Process)?;
        invoke(cx, process, "exit", &[Local::int32(1)])?;
    }
    // (the order of the code units: `sort` of an array with no function)
    invoke(cx, files, "sort", &[])
}

/// The files of this shard, as a list of its own.
fn one_shard<'s>(cx: &mut Cx<'s>, files: V<'s>, shard: Option<(f64, f64)>) -> JsResult<V<'s>> {
    let all = cx.new_record(&[]);
    for i in 0..length(cx, files) {
        if shard.is_none_or(|(index, total)| i as f64 % total == index - 1.0) {
            let file = at(cx, files, i)?;
            push(cx, all.into(), file)?;
        }
    }
    Ok(all.into())
}

/// `getRunArgs(..)` up to the time of a test.
fn child_args<'s>(
    cx: &mut Cx<'s>,
    config: &Config,
    [names, skips]: [V<'s>; 2],
    only: bool,
    force_exit: bool,
) -> JsResult<Vec<String>> {
    let mut all = config::options().flags;
    if force_exit {
        all.push("--test-force-exit".into());
    }
    for (list, flag) in [
        (names, "--test-name-pattern"),
        (skips, "--test-skip-pattern"),
    ] {
        for i in 0..length(cx, list) {
            let re = at(cx, list, i)?;
            all.push(format!("{flag}={}", show(cx, re)?));
        }
    }
    for tag in config.tag_filters.iter().flatten() {
        all.push(format!("--experimental-test-tag-filter={tag}"));
    }
    if only {
        all.push("--test-only".into());
    }
    Ok(all)
}

/// The arguments behind the time.
fn more_args(root: Test, randomize: bool, seed: Option<u32>) -> Vec<String> {
    let mut all = Vec::new();
    if let Some(file) = root.config().and_then(|c| c.rerun.clone()) {
        all.push(format!("--test-rerun-failures={file}"));
    }
    if randomize {
        all.push("--test-randomize".into());
    }
    if let Some(seed) = seed {
        all.push(format!("--test-random-seed={seed}"));
    }
    all
}

// ---- the run ----------------------------------------------------------------------------------------------

/// `async runChain()`: item 0 the record of the run.
struct RunChain;

impl Flow for RunChain {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at_step: u32, got: Got<'s>) -> Step<'s> {
        let Some(run) = Data::from(s.get(cx, 0)) else {
            return Err(super::broken(cx));
        };
        let root = Test::of(run.item(cx, O::Root as u64));
        let is_here = run.item(cx, O::NoIsolation as u64).as_bool() == Some(true);
        got.value(cx)?;
        if at_step == 0 {
            let boot = root.js(cx, J::Bootstrap)?;
            if !boot.is_undefined() {
                return Ok(flow::wait(boot, 1));
            }
        }
        if at_step <= 1 {
            let setup = run.item(cx, O::Setup as u64);
            if setup.is_callable() {
                let stream = root.js(cx, J::Stream)?;
                return Ok(flow::wait(calls::call(cx, setup, none(), &[stream])?, 2));
            }
        }
        if at_step <= 2 {
            if is_here {
                let zero = Local::int32(0);
                let items = [run.value(), zero, zero, none(), zero];
                let here = flow::start::<RunHere>(cx, (none::<'s>(), none()), &items)?;
                return Ok(flow::wait(here, 3));
            }
            root.set(cx, J::Bootstrap, none())?;
            root.set(cx, J::BuildPhase, none())?;
            let files = run.item(cx, O::Files as u64);
            let all = cx.new_record(&[]);
            for i in 0..length(cx, files) {
                let file = at(cx, files, i)?;
                let done = run_file(cx, run, root, file);
                let done = harness::as_promise(cx, done)?;
                push(cx, all.into(), done)?;
            }
            return Ok(flow::wait(harness::settled_all(cx, all.into())?, 3));
        }
        if !is_here {
            tree::post_run(cx, root, none())?;
            harness::tear_down(cx, root)?;
        }
        Ok(flow::done(none()))
    }
}

/// `path.resolve(path)`.
fn full_path<'s>(cx: &mut Cx<'s>, file: V<'s>) -> JsResult<String> {
    let full = super::call_of(cx, "node:path", "resolve", &[file])?;
    show(cx, full)
}

fn place_of<'s>(cx: &mut Cx<'s>, file: V<'s>) -> JsResult<Option<Rc<Loc>>> {
    Ok(Some(Rc::new(Loc {
        line: 1,
        column: 1,
        file: full_path(cx, file)?,
    })))
}

/// The files in this process (`isolation: 'none'`): items 0 the record of the run, 1 the next file, 2 the tests that
/// the root has, 3 the promise for the end of the imports, 4 the next module of `--import`. The modules of `--require`
/// and `--import` come first: their hooks belong to the root.
struct RunHere;

impl Flow for RunHere {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at_step: u32, got: Got<'s>) -> Step<'s> {
        let Some(run) = Data::from(s.get(cx, 0)) else {
            return Err(super::broken(cx));
        };
        let root = Test::of(run.item(cx, O::Root as u64));
        let files = run.item(cx, O::Files as u64);
        let next = s.get(cx, 1).as_int32().unwrap_or(0);
        if at_step == 2 {
            got.value(cx)?;
            return Ok(flow::done(none()));
        }
        if at_step == 0 {
            let p = promise(cx).into();
            s.set(cx, 3, p);
            let boot = root.js(cx, J::Bootstrap)?;
            let boot = match boot.is_undefined() {
                true => p,
                false => {
                    let both = cx.new_record(&[boot, p]);
                    run::wait_all(cx, both.into())?
                }
            };
            root.set(cx, J::Bootstrap, boot)?;
            if with(|s| s.options.test) {
                let loaded = run::in_scope(cx, root, |cx| {
                    let (k, rt) = (keep::of_global(cx)?, shared(cx)?);
                    let cwd = rt.proc.cwd.to_path_buf();
                    line::require_all(cx, k, &rt.node, &cwd).map(|()| none())
                })?;
                loaded.map_err(|e| cx.throw(e))?;
            }
        }
        if matches!(at_step, 0 | 3) {
            got.value(cx)?;
            if with(|s| s.options.test) {
                let next = s.get(cx, 4).as_int32().unwrap_or(0);
                let rt = shared(cx)?;
                if let Some(name) = rt.node.list("--import").get(next as usize) {
                    s.set(cx, 4, Local::int32(next + 1));
                    let name = calls::text(cx, name)?;
                    let loaded = run::in_scope(cx, root, |cx| harness::import(cx, name))?;
                    let loaded = loaded.map_err(|e| cx.throw(e));
                    return Ok(flow::wait(harness::as_promise(cx, loaded)?, 3));
                }
            }
        } else {
            let before = s.get(cx, 2).as_int32().unwrap_or(0);
            let now = root.get(|r| r.subtests.len());
            if now == before as usize {
                // The file has no tests: it is one itself.
                let file = at(cx, files, next as u64 - 1)?;
                let place = place_of(cx, file)?;
                let given = [file, none(), none()];
                let test = create_subtest(cx, root, Kind::Test, given, None, place)?;
                if let Got::Rejected(e) = got {
                    fail(cx, test, e)?;
                }
                harness::start_subtest(cx, test)?;
            }
            let now = root.get(|r| r.subtests.len());
            s.set(cx, 2, Local::number(now as f64));
        }
        if (next as u64) < length(cx, files) {
            s.set(cx, 1, Local::int32(next + 1));
            let file = at(cx, files, next as u64)?;
            let dir = run.item(cx, O::Cwd as u64);
            let (dir, text) = (show(cx, dir)?, show(cx, file)?);
            let full = full_path(cx, file)?;
            root.edit(|r| r.entry_file = Some(full.as_str().into()));
            let url = calls::text(cx, &harness::file_url(&dir, &text))?;
            let loaded = run::in_scope(cx, root, |cx| harness::import(cx, url))?;
            let loaded = loaded.map_err(|e| cx.throw(e));
            return Ok(flow::wait(harness::as_promise(cx, loaded)?, 1));
        }
        root.edit(|r| r.entry_file = None);
        let p = s.get(cx, 3);
        resolve(cx, p, none())?;
        Ok(flow::wait(run::process_pending(cx, root)?, 2))
    }
}

// ---- a file in a process of its own -----------------------------------------------------------------------

/// `runTestFile(path, null, opts)`.
fn run_file<'s>(cx: &mut Cx<'s>, run: Data<'s>, root: Test, file: V<'s>) -> JsResult<V<'s>> {
    let signal = run.item(cx, O::Signal as u64);
    let options = object(cx, &[("signal", signal)])?;
    let parts = cx.new_record(&[run.value(), file, none()]);
    let body = calls::closure(cx, file_body, "", 1, parts.into());
    let place = place_of(cx, file)?;
    let given = [file, options.into(), body];
    let test = create_subtest(cx, root, Kind::File, given, None, place)?;
    cx.set_index(parts, 2, test.value(), true)?;
    with(|s| {
        s.inputs
            .borrow_mut()
            .insert(test.0, Input::default())
            .is_none()
    });
    tree::start(cx, test)
}

/// The function of the test of a file.
fn file_body<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = cx.closure_data(args.callee());
    let items = [parts, args.get(0), none(), none(), none()];
    Ok(flow::start::<FileRun>(cx, (args.callee(), none()), &items)?.into())
}

/// Items 0 the parts of [`run_file`], 1 the context of the test, 2 the child, 3 the lines of its stderr, 4 a record
/// with the error that it told of.
struct FileRun;

impl Flow for FileRun {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at_step: u32, got: Got<'s>) -> Step<'s> {
        let parts = s.get(cx, 0);
        let (run, file) = (at(cx, parts, 0)?, at(cx, parts, 1)?);
        let test = Test::of(at(cx, parts, 2)?);
        let Some(run) = Data::from(run) else {
            return Err(super::broken(cx));
        };
        if at_step == 0 {
            let t = s.get(cx, 1);
            let signal = calls::read(cx, t, "signal")?;
            let child = spawn(cx, run, file, signal)?;
            s.set(cx, 2, child);
            let told = cx.new_record(&[none()]);
            s.set(cx, 4, told);
            let f = func(cx, child_error, told.into());
            on(cx, child, "error", f)?;
            let stdout = calls::read(cx, child, "stdout")?;
            let f = func(cx, child_data, test.value());
            on(cx, stdout, "data", f)?;
            let stderr = calls::read(cx, child, "stderr")?;
            let input = object(cx, &[("input", stderr)])?;
            let lines = super::call_of(cx, "node:readline", "createInterface", &[input.into()])?;
            s.set(cx, 3, lines);
            let data = cx.new_record(&[file, test.value()]);
            let f = func(cx, child_line, data.into());
            on(cx, lines, "line", f)?;
            let options = object(cx, &[("signal", signal)])?;
            let name = calls::text(cx, "exit")?;
            let exit = super::call_of(cx, "node:events", "once", &[child, name, options.into()])?;
            let options = object(cx, &[("signal", signal)])?;
            let out_end = super::call_of(
                cx,
                "node:stream/promises",
                "finished",
                &[stdout, options.into()],
            )?;
            let options = object(cx, &[("signal", signal)])?;
            let err_end = super::call_of(
                cx,
                "node:stream/promises",
                "finished",
                &[stderr, options.into()],
            )?;
            let all = cx.new_record(&[exit, out_end, err_end]);
            return Ok(flow::wait(run::wait_all(cx, all.into())?, 1));
        }
        let (child, lines, told) = (s.get(cx, 2), s.get(cx, 3), s.get(cx, 4));
        invoke(cx, lines, "close", &[])?;
        got.value(cx)?;
        let code = calls::read(cx, child, "exitCode")?;
        let signal = calls::read(cx, child, "signalCode")?;
        if code.as_number() == Some(0.0) && signal.is_null() {
            return Ok(flow::done(none()));
        }
        let mut e = at(cx, told, 0)?;
        if !cx.to_boolean(e) {
            let kind = match test.get(|n| n.failed_children) {
                true => why::SUBTESTS,
                false => why::CODE,
            };
            e = failure_text(cx, "test failed", kind)?;
            cx.put(e, "exitCode", code)?;
            cx.put(e, "signal", signal)?;
            // (the failures are those of the tests in the child)
            cx.put(e, "stack", none())?;
        }
        Err(cx.throw(e))
    }
}

fn on<'s>(cx: &mut Cx<'s>, emitter: V<'s>, name: &str, f: V<'s>) -> JsResult<()> {
    let name = calls::text(cx, name)?;
    invoke(cx, emitter, "on", &[name, f]).map(drop)
}

/// The child process of a file.
fn spawn<'s>(cx: &mut Cx<'s>, run: Data<'s>, file: V<'s>, signal: V<'s>) -> JsResult<V<'s>> {
    let list = cx.new_array();
    for place in [O::Head, O::Count, O::Tail] {
        if matches!(place, O::Count) {
            push(cx, list.into(), file)?;
            continue;
        }
        let some = run.item(cx, place as u64);
        for i in 0..length(cx, some) {
            let one = at(cx, some, i)?;
            push(cx, list.into(), one)?;
        }
    }
    let process = item(cx, Item::Process)?;
    let context = calls::text(cx, "child-v8")?;
    let env = object(cx, &[("NODE_TEST_CONTEXT", context)])?;
    let mut from = run.item(cx, O::Env as u64);
    if from.is_undefined() {
        from = calls::read(cx, process, "env")?;
    }
    super::spread(cx, env, from)?;
    let started = run.item(cx, O::Started as u64).as_number().unwrap_or(0.0);
    run.put(cx, O::Started as u64, Local::number(started + 1.0))?;
    let workers = run.item(cx, O::Workers as u64).as_number().unwrap_or(1.0);
    let id = calls::text(cx, &format!("{}", started % workers + 1.0))?;
    calls::add(cx, env, "NODE_TEST_WORKER_ID", id)?;
    let root = Test::of(run.item(cx, O::Root as u64));
    let config = root.config().unwrap_or_default();
    if report::colors_files(cx, &config)? {
        let one = calls::text(cx, "1")?;
        calls::add(cx, env, "FORCE_COLOR", one)?;
    }
    let stdio = calls::texts(cx, &mut ["pipe"; 3].into_iter())?;
    let encoding = calls::text(cx, "utf8")?;
    let options = object(
        cx,
        &[
            ("signal", signal),
            ("encoding", encoding),
            ("env", env.into()),
            ("stdio", stdio.into()),
            ("cwd", run.item(cx, O::Cwd as u64)),
        ],
    )?;
    let program = calls::read(cx, process, "execPath")?;
    let given = [program, list.into(), options.into()];
    super::call_of(cx, "node:child_process", "spawn", &given)
}

fn child_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Data::of(cx, &args)?.put(cx, 0_u64, args.get(0))?;
    Ok(none())
}

/// A chunk of the stdout of a child.
fn child_data<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let test = Test::of(cx.closure_data(args.callee()));
    if let Some(chunk) = ViewBytes::of_uint8(cx, args.get(0))? {
        let mut bytes = Vec::new();
        chunk.read_into(cx, &mut bytes)?;
        with(|s| {
            if let Some(input) = s.inputs.borrow_mut().get_mut(&test.0) {
                input.feed(&bytes);
            }
        });
        take_parts(cx, test, false)?;
    }
    Ok(none())
}

/// A line of the stderr of a child.
fn child_line<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let (file, test) = (data.item(cx, 0_u64), Test::of(data.item(cx, 1_u64)));
    let line = show(cx, args.get(0))?;
    let line = calls::text(cx, &format!("{line}\n"))?;
    text_event(cx, test, "test:stderr", [file, line])?;
    Ok(none())
}

// ---- the events of a file ---------------------------------------------------------------------------------

/// Makes events of what the child wrote. `is_end`: of all of it.
fn take_parts(cx: &mut Cx<'_>, test: Test, is_end: bool) -> JsResult<()> {
    loop {
        cx.poll_interrupt()?;
        let part = with(|s| {
            s.inputs
                .borrow_mut()
                .get_mut(&test.0)
                .and_then(|i| i.next(is_end))
        });
        let text = match part {
            None => return Ok(()),
            Some(Part::Message(bytes)) => {
                let event = wire::event(cx, bytes)?;
                let (kind, data) = (
                    calls::read(cx, event, "type")?,
                    calls::read(cx, event, "data")?,
                );
                add_to_report(cx, test, kind, data)?;
                continue;
            }
            Some(Part::Text(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
            Some(Part::Byte(byte)) => char::from(byte).to_string(),
        };
        let (name, text) = (test.name(cx)?, calls::text(cx, &text)?);
        text_event(cx, test, "test:stdout", [name, text])?;
    }
}

fn text_event<'s>(
    cx: &mut Cx<'s>,
    test: Test,
    kind: &str,
    [file, message]: [V<'s>; 2],
) -> JsResult<()> {
    let data = object(cx, &[("file", file), ("message", message)])?;
    let kind = calls::text(cx, kind)?;
    add_to_report(cx, test, kind, data.into())
}

/// The events that say what happens now: they wait for no turn.
const AT_ONCE: [&str; 4] = ["test:enqueue", "test:dequeue", "test:complete", "test:log"];

fn nesting<'s>(cx: &mut Cx<'s>, data: V<'s>) -> JsResult<Option<f64>> {
    Ok(calls::read(cx, data, "nesting")?.as_number())
}

/// `addToReport(item)`.
fn add_to_report<'s>(cx: &mut Cx<'s>, test: Test, kind: V<'s>, data: V<'s>) -> JsResult<()> {
    let name = show(cx, kind)?;
    if AT_ONCE.contains(&name.as_str()) {
        return handle(cx, test, kind, data);
    }
    let failed = name == "test:fail";
    if failed || name == "test:pass" {
        let is_top = nesting(cx, data)? == Some(0.0);
        test.edit(|n| {
            n.children += 1;
            n.failed_children |= failed && is_top;
        });
    }
    if tree::is_clear(test) {
        drain(cx, test)?;
        return handle(cx, test, kind, data);
    }
    let mut list = test.js(cx, J::Reports)?;
    if list.is_undefined() {
        list = cx.new_record(&[]).into();
        test.set(cx, J::Reports, list)?;
    }
    let pair = cx.new_record(&[kind, data]);
    push(cx, list, pair.into())
}

/// `#drainReportBuffer()`.
fn drain(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    let list = test.js(cx, J::Reports)?;
    if list.is_undefined() {
        return Ok(());
    }
    test.set(cx, J::Reports, none())?;
    for i in 0..length(cx, list) {
        let pair = at(cx, list, i)?;
        let (kind, data) = (at(cx, pair, 0)?, at(cx, pair, 1)?);
        handle(cx, test, kind, data)?;
    }
    Ok(())
}

/// Whether the tests of the file say all: the file itself is no test of the report.
fn is_told(cx: &mut Cx<'_>, test: Test) -> JsResult<bool> {
    if test.get(|n| n.children) == 0 {
        return Ok(false);
    }
    let e = test.js(cx, J::Error)?;
    Ok(!cx.to_boolean(e) || tree::failure_type(cx, e)?.as_deref() == Some(why::SUBTESTS))
}

/// The lines of the end of a child's report: the parent has its own.
fn is_own_count(text: &str) -> bool {
    const NAMES: [&str; 8] = [
        "tests",
        "suites",
        "pass",
        "fail",
        "cancelled",
        "skipped",
        "todo",
        "duration_ms",
    ];
    let mut words = text.split(' ');
    matches!((words.next(), words.next(), words.next()), (Some(name), Some(_), None) if NAMES.contains(&name))
}

/// `#handleReportItem(item)`: one event of the child goes into the stream of this run.
fn handle<'s>(cx: &mut Cx<'s>, test: Test, kind: V<'s>, data: V<'s>) -> JsResult<()> {
    let root = test.root();
    let name = test.name(cx)?;
    if name.as_string().is_some_and(|s| cx.string_len(s) > 0) {
        let file = events::file_text(cx, test)?;
        cx.put(data, "entryFile", file)?;
    }
    let is_top = nesting(cx, data)? == Some(0.0);
    let what = show(cx, kind)?;
    if is_top && what == "test:plan" && is_told(cx, test)? {
        return Ok(());
    }
    if is_top && what == "test:diagnostic" {
        let message = calls::read(cx, data, "message")?;
        if is_own_count(&show(cx, message)?) {
            return Ok(());
        }
    }
    let details = calls::read(cx, data, "details")?;
    let mut error = none();
    if !details.is_undefined_or_null() {
        error = calls::read(cx, details, "error")?;
        if cx.to_boolean(error) {
            error = wire::error(cx, error)?;
            cx.put(details, "error", error)?;
        }
    }
    if what == "test:pass" || what == "test:fail" {
        if is_top {
            let n = root.harness(|h| h.counts.top_level) + 1;
            cx.put(data, "testNumber", Local::number(f64::from(n)))?;
        }
        let skipped = !calls::read(cx, data, "skip")?.is_undefined();
        let todo = !calls::read(cx, data, "todo")?.is_undefined();
        let kind = match details.is_undefined_or_null() {
            true => none(),
            false => calls::read(cx, details, "type")?,
        };
        let is_suite = is_text(cx, kind, "suite")?;
        let cancelled = match tree::failure_type(cx, error)? {
            Some(why) => [why::CANCELLED, why::ABORTED, why::TIMEOUT].contains(&why.as_str()),
            None => false,
        };
        let passed = what == "test:pass";
        root.harness(|h| {
            events::add_one(h, is_top, is_suite, [passed, todo, skipped, cancelled]);
        });
    }
    events::emit(cx, root, kind, data)
}

/// The report of a file: what is left of its tests. True: that is all.
pub(super) fn end_of_file(cx: &mut Cx<'_>, test: Test) -> JsResult<bool> {
    take_parts(cx, test, true)?;
    with(|s| s.inputs.borrow_mut().remove(&test.0).is_some());
    drain(cx, test)?;
    is_told(cx, test)
}

// ---- ep9 run --test ---------------------------------------------------------------------------------------

/// Turn 0 of `ep9 run --test`: the arguments of the program are patterns.
pub(crate) fn main<'s>(cx: &mut Cx<'s>, k: Local<'s, ep9_vm::JsObject>) -> JsResult<()> {
    crate::node::get(cx, k, "node:test")?;
    // (a pattern that is no regular expression stops here, also if only the files would use it)
    let [names, skips] = harness::flag_patterns(cx)?;
    let own = config::command_line(cx)?;
    let o = config::options();
    let yes = Local::boolean(true);
    let many = match own.no_isolation {
        true => Local::int32(1),
        false => own.concurrency.map_or(yes, Local::number),
    };
    let options = object(
        cx,
        &[
            ("concurrency", many),
            (
                "timeout",
                Local::number(own.timeout.unwrap_or(f64::INFINITY)),
            ),
            ("only", Local::boolean(own.only)),
            ("forceExit", Local::boolean(own.force_exit)),
            ("coverage", Local::boolean(own.coverage)),
        ],
    )?;
    if own.randomize {
        calls::add(cx, options, "randomize", yes)?;
    }
    if o.random_seed.is_some() {
        calls::add(
            cx,
            options,
            "randomSeed",
            Local::number(f64::from(own.seed)),
        )?;
    }
    for (name, text) in [
        (
            "isolation",
            Some(if own.no_isolation { "none" } else { "process" }),
        ),
        ("globalSetupPath", own.global_setup.as_deref()),
        ("rerunFailuresFilePath", own.rerun.as_deref()),
    ] {
        if let Some(text) = text {
            let text = calls::text(cx, text)?;
            calls::add(cx, options, name, text)?;
        }
    }
    if let Some((index, total)) = own.shard {
        let shard = object(
            cx,
            &[
                ("index", Local::number(index)),
                ("total", Local::number(total)),
            ],
        )?;
        calls::add(cx, options, "shard", shard.into())?;
    }
    if let Some(tags) = &own.tag_filters {
        let tags = calls::texts(cx, &mut tags.iter().map(String::as_str))?;
        calls::add(cx, options, "testTagFilters", tags.into())?;
    }
    if own.no_isolation {
        for (name, v) in [("testNamePatterns", names), ("testSkipPatterns", skips)] {
            calls::add(cx, options, name, v)?;
        }
    }
    let process = item(cx, Item::Process)?;
    let argv = calls::read(cx, process, "argv")?;
    let globs = invoke(cx, argv, "slice", &[Local::int32(1)])?;
    calls::add(cx, options, "globPatterns", globs)?;
    let setup = func(cx, set_up_from_flags, none());
    calls::add(cx, options, "setup", setup)?;
    if config::env_text(cx, "NODE_DEBUG")?.is_some() {
        let name = calls::text(cx, "test_runner")?;
        let log = super::call_of(cx, "node:util", "debuglog", &[name])?;
        let text = calls::text(cx, "test runner configuration:")?;
        calls::call(cx, log, none(), &[text, options.into()])?;
    }
    let root = start(cx, options.into())?;
    events::watch_summary(cx, root)
}

/// The reporters of the command line (`globalOptions.setup`).
fn set_up_from_flags<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    match with(|s| s.global_root.get()) {
        Some(root) => harness::set_up_reporters(cx, root),
        None => Ok(none()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_counts_of_a_child_are_not_shown() {
        assert!(is_own_count("tests 3") && is_own_count("duration_ms 1.5"));
        assert!(!is_own_count("tests") && !is_own_count("tests 3 4") && !is_own_count("note 3"));
    }
}

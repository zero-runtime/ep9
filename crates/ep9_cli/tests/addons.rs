//! Native addons in `ep9 run` (Node-API; `crates/ep9_napi`), and the commands of `ep9` that never load one.
//!
//! The addons are Rust files of `tests/addon`, built here with the `rustc` of the test. The suites of node
//! run in `tools/napi-gate`.
#![cfg(feature = "napi")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

/// The folder of the addon `tests/addon/<name>.rs`, built once for the program: `<name>.node`.
fn build(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("addons");
    std::fs::create_dir_all(&dir).expect("a folder for the addons");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/addon/{name}.rs"));
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let mut c = Command::new(rustc);
    c.args(["--edition=2024", "--crate-type=cdylib", "-Copt-level=1"])
        .arg(source)
        .arg("-o")
        .arg(dir.join(format!("{name}.node")));
    let out = c.output().expect("rustc runs");
    assert!(out.status.success(), "{}", text(&out.stderr));
    dir
}

fn basic_dir() -> &'static PathBuf {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| build("basic"))
}

fn version_dir() -> &'static PathBuf {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| build("version"))
}

/// Runs `code` as `<name>` beside the addon `basic`.
fn run(flags: &[&str], name: &str, code: &str) -> Output {
    let dir = basic_dir();
    let file = dir.join(name);
    std::fs::write(&file, code).expect("the program");
    Command::new(env!("CARGO_BIN_EXE_ep9"))
        .arg("run")
        .args(flags)
        .arg(&file)
        .output()
        .expect("ep9 runs")
}

#[track_caller]
fn prints(flags: &[&str], name: &str, code: &str, want: &str) {
    let out = run(flags, name, code);
    let got = (text(&out.stdout), text(&out.stderr), out.status.code());
    assert_eq!(got, (want.to_string(), String::new(), Some(0)));
}

const ADD: &str = "\
const { add, noop } = require('./basic.node');
console.log(add(1, 2), add(0.5, -1), noop(), add.name, typeof add);
try {
  add('1');
} catch (e) {
  console.log(e.name, e.code, e.message);
}
let sum = 0;
for (let i = 0; i < 1000; i++) sum = add(sum, i);
console.log(sum, require('./basic.node').add === add, process.versions.napi);
";
const ADDED: &str = "3 -0.5 undefined add function
TypeError ERR_ADD two numbers, please
499500 true 10
";

#[test]
fn an_addon_adds_two_numbers() {
    prints(&[], "add.cjs", ADD, ADDED);
    #[cfg(feature = "jit")]
    prints(&["--tier=baseline"], "add_t1.cjs", ADD, ADDED);
    prints(&["--gc-stress=50"], "add_gc.cjs", ADD, ADDED);
}

const TRIES: &str = "\
for (const load of [() => require('./basic.node'), () => process.dlopen({ exports: {} }, require.resolve('./basic.node'))]) {
  try {
    load();
    console.log('loaded');
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
}
";

#[test]
fn no_addons_loads_none() {
    prints(&[], "tries.cjs", TRIES, "loaded\nloaded\n");
    let refused =
        "Error ERR_DLOPEN_DISABLED Cannot load native addon because loading addons is disabled.\n";
    let twice = refused.repeat(2);
    prints(&["--no-addons"], "tries_no.cjs", TRIES, &twice);
    prints(&["--no_addons"], "tries_no_under.cjs", TRIES, &twice);
}

/// The error of a file that is no library names it (the text of Windows has `%1` in this place).
#[test]
fn a_file_that_is_no_library_is_named() {
    let code = "\
require('node:fs').writeFileSync('./not_a_library.node', 'no library');
try {
  require('./not_a_library.node');
} catch (e) {
  console.log(e.code, e.message.includes('not_a_library.node'), e.message.includes('%1'));
}
"
    .replace(
        "'./not_a_library.node'",
        "require('node:path').join(__dirname, 'not_a_library.node')",
    );
    prints(
        &[],
        "not_a_library.cjs",
        &code,
        "ERR_DLOPEN_FAILED true false\n",
    );
}

/// `--no-addons` and `--no_addons` in the `execArgv` of a worker are for that worker alone.
#[test]
fn a_worker_with_no_addons_loads_none() {
    let code = "\
const { Worker, isMainThread } = require('node:worker_threads');
if (isMainThread) {
  require('./basic.node');
  new Worker(__filename, { execArgv: ['--no-addons'] }).on('exit', () =>
    new Worker(__filename, { execArgv: ['--no_addons'] }).on('exit', () =>
      new Worker(__filename)));
} else {
  try {
    require('./basic.node');
    console.log('loaded');
  } catch (e) {
    console.log(e.code);
  }
}
";
    prints(
        &[],
        "worker_no.cjs",
        code,
        "ERR_DLOPEN_DISABLED\nERR_DLOPEN_DISABLED\nloaded\n",
    );
    let never = "ERR_DLOPEN_DISABLED\n".repeat(3);
    let code = code.replace("  require('./basic.node');\n  new", "  new");
    prints(&["--no-addons"], "worker_never.cjs", &code, &never);
    prints(&["--no_addons"], "worker_never_under.cjs", &code, &never);
}

#[test]
fn module_register_hooks_imports_an_addon() {
    let pass_through = "\
import { registerHooks, createRequire } from 'node:module';
registerHooks({
  load(url, context, next) {
    return next(url, context);
  },
});
const first = await import('./basic.node');
const second = await import('./basic.node?again');
const required = createRequire(import.meta.url)('./basic.node');
console.log(
  first.default.add(1, 2),
  Object.keys(first).join(),
  first['module.exports'] === first.default,
  second.default === first.default,
  required === first.default,
);
";
    let out = run(&[], "hook_addon.mjs", pass_through);
    assert_eq!(
        text(&out.stdout),
        "3 default,module.exports true true true\n",
        "stderr={}",
        text(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
    let warning = "ExperimentalWarning: Importing addons is an experimental feature and might change at any time";
    assert_eq!(text(&out.stderr).matches(warning).count(), 1);

    let denied = "\
import { registerHooks } from 'node:module';
registerHooks({
  load(url, context, next) {
    return next(url, context);
  },
});
try {
  await import('./basic.node');
  console.log('loaded');
} catch (e) {
  console.log(e.code);
}
";
    let out = run(&["--no-addons"], "hook_addon_denied.mjs", denied);
    assert_eq!(text(&out.stdout), "ERR_DLOPEN_DISABLED\n");
    assert_eq!(out.status.code(), Some(0));

    let short_circuit = "\
import { registerHooks } from 'node:module';
import { pathToFileURL } from 'node:url';
import path from 'node:path';
const target = pathToFileURL(path.join(import.meta.dirname, 'basic.node')).href;
registerHooks({
  resolve(specifier, context, next) {
    if (specifier === 'virtual:basic') {
      return { url: target, format: 'addon', shortCircuit: true };
    }
    return next(specifier, context);
  },
  load(url, context, next) {
    if (url === target) {
      return { format: 'addon', source: null, shortCircuit: true };
    }
    return next(url, context);
  },
});
try {
  const m = await import('virtual:basic');
  console.log('sum', m.default.add(4, 5));
} catch (e) {
  console.log(e.code);
}
";
    let out = run(&[], "hook_addon_sc.mjs", short_circuit);
    assert_eq!(text(&out.stdout), "sum 9\n", "stderr={}", text(&out.stderr));
    assert_eq!(out.status.code(), Some(0));
    let out = run(&["--no-addons"], "hook_addon_sc_denied.mjs", short_circuit);
    assert_eq!(text(&out.stdout), "ERR_DLOPEN_DISABLED\n");
    assert_eq!(out.status.code(), Some(0));

    let bad_source = "\
import { registerHooks } from 'node:module';
import { pathToFileURL } from 'node:url';
import path from 'node:path';
const target = pathToFileURL(path.join(import.meta.dirname, 'basic.node')).href;
const cases = [
  ['omitted', () => ({ format: 'addon', shortCircuit: true })],
  ['string', () => ({ format: 'addon', source: 'abc', shortCircuit: true })],
  ['u8', () => ({ format: 'addon', source: new Uint8Array(1), shortCircuit: true })],
  ['buf', () => ({ format: 'addon', source: Buffer.from('x'), shortCircuit: true })],
];
let current;
registerHooks({
  resolve(specifier, context, next) {
    if (specifier.startsWith('virtual:bad-')) {
      return { url: target + '?' + specifier.slice(12), format: 'addon', shortCircuit: true };
    }
    return next(specifier, context);
  },
  load(url, context, next) {
    if (url.startsWith(target + '?')) {
      return current();
    }
    return next(url, context);
  },
});
for (const [label, make] of cases) {
  current = make;
  try {
    await import('virtual:bad-' + label);
    console.log(label, 'loaded');
  } catch (e) {
    console.log(label, e.name, e.code, e.message.includes('Expected null'));
  }
}
";
    let out = run(&[], "hook_addon_bad_source.mjs", bad_source);
    assert_eq!(
        text(&out.stdout),
        "omitted TypeError ERR_INVALID_RETURN_PROPERTY_VALUE true\n\
string TypeError ERR_INVALID_RETURN_PROPERTY_VALUE true\n\
u8 TypeError ERR_INVALID_RETURN_PROPERTY_VALUE true\n\
buf TypeError ERR_INVALID_RETURN_PROPERTY_VALUE true\n",
        "stderr={}",
        text(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));

    // Resolve-only hook (no custom load hook): matches Node 24.22.1 where `{ url, format: 'addon', shortCircuit: true }`
    // loads the addon via defaultLoadSync (`source: null`), whereas omitting `format` reads the `.node` bytes as a
    // Buffer and fails `ERR_INVALID_RETURN_PROPERTY_VALUE` ("Expected null ... got an instance of Buffer").
    let resolve_only = "\
import { registerHooks } from 'node:module';
import { pathToFileURL } from 'node:url';
import path from 'node:path';
const target = pathToFileURL(path.join(import.meta.dirname, 'basic.node')).href;
registerHooks({
  resolve(specifier, context, next) {
    if (specifier === 'virtual:resolve-with-format') {
      return { url: target, format: 'addon', shortCircuit: true };
    }
    if (specifier === 'virtual:resolve-no-format') {
      return { url: target + '?nf', shortCircuit: true };
    }
    return next(specifier, context);
  },
});
const m = await import('virtual:resolve-with-format');
console.log('with-format', m.default.add(3, 4));
try {
  await import('virtual:resolve-no-format');
  console.log('no-format loaded');
} catch (e) {
  console.log('no-format', e.name, e.code, e.message.includes('Expected null') && e.message.includes('Buffer'));
}
";
    let out = run(&[], "hook_addon_resolve_only.mjs", resolve_only);
    assert_eq!(
        text(&out.stdout),
        "with-format 7\nno-format TypeError ERR_INVALID_RETURN_PROPERTY_VALUE true\n",
        "stderr={}",
        text(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
}

#[cfg(unix)]
#[test]
fn symlink_entry_follows_target_format() {
    use std::os::unix::fs::symlink;
    let base = basic_dir();
    let dir = base.join("symlink_entry");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("symlink dir");

    // Direction 1: .node symlink pointing to .cjs script must execute JS, not compile empty source.
    let real_cjs = dir.join("real.cjs");
    std::fs::write(&real_cjs, "console.log('from-cjs');\n").expect("real.cjs");
    let link_node = dir.join("link.node");
    symlink(&real_cjs, &link_node).expect("link.node -> real.cjs");
    let out = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(["run"])
        .arg(&link_node)
        .output()
        .expect("ep9 runs");
    assert_eq!(
        (text(&out.stdout), text(&out.stderr), out.status.code()),
        ("from-cjs\n".to_string(), String::new(), Some(0))
    );

    // Direction 2: .cjs symlink pointing to .node binary must go to dlopen, not UTF-8 source read.
    let real_node = base.join("basic.node");
    let link_cjs = dir.join("link.cjs");
    symlink(&real_node, &link_cjs).expect("link.cjs -> basic.node");
    let out = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(["run"])
        .arg(&link_cjs)
        .output()
        .expect("ep9 runs");
    assert_eq!(
        (text(&out.stdout), text(&out.stderr), out.status.code()),
        (String::new(), String::new(), Some(0))
    );
    let out = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(["run", "--no-addons"])
        .arg(&link_cjs)
        .output()
        .expect("ep9 runs");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("Cannot load native addon because loading addons is disabled."),
        "stderr={}",
        text(&out.stderr)
    );
}

#[test]
fn a_module_imports_an_addon() {
    let code = "\
import addon, * as all from './basic.node';
import { createRequire } from 'node:module';
const second = await import('./basic.node?again');
const required = createRequire(import.meta.url)('./basic.node');
console.log(addon.add(1, 2), Object.keys(all).join(), all['module.exports'] === addon, second.default === addon, required === addon);
";
    let out = run(&[], "import.mjs", code);
    assert_eq!(
        text(&out.stdout),
        "3 default,module.exports true true true\n"
    );
    let warning = "ExperimentalWarning: Importing addons is an experimental feature and might change at any time";
    assert_eq!(text(&out.stderr).matches(warning).count(), 1);
}

/// A panic (or an exception of C++) that leaves the addon goes through no frame of ep9: the process ends there.
#[test]
fn a_panic_of_an_addon_ends_the_process() {
    let code = "\
const { unwind } = require('./basic.node');
process.on('exit', () => console.log('exit'));
try { unwind(); } catch { console.log('caught'); } finally { console.log('finally'); }
console.log('goes on');
";
    let out = run(&[], "unwind.cjs", code);
    assert_eq!(text(&out.stdout), "");
    assert!(!out.status.success());
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        assert_eq!(out.status.signal(), Some(6), "{}", text(&out.stderr));
    }
}

/// The same for the function that gives the version of the addon, which runs before its entry point.
#[test]
fn a_panic_of_the_version_ends_the_process() {
    let _ = version_dir();
    let code = "\
process.on('exit', () => console.log('exit'));
try { require('./version.node'); } catch { console.log('caught'); } finally { console.log('finally'); }
";
    let out = run(&[], "version.cjs", code);
    assert_eq!(text(&out.stdout), "");
    assert!(!out.status.success());
    let stderr = text(&out.stderr);
    // (a release build has no code that looks at a panic on its way: the panic finds nobody and ends the process)
    let end = match cfg!(debug_assertions) {
        true => "Assertion failed: an exception left a function of an addon",
        false => "of the version",
    };
    assert!(stderr.contains(end), "{stderr}");
}

/// Bytes and text go both ways, and stay whole under a GC at each allocation.
#[test]
fn text_and_buffers_go_both_ways() {
    let code = "\
const { text, copy } = require('./basic.node');
const s = ('a' + String.fromCodePoint(0x1f600, 0xe9)).repeat(100);
console.log(text(s) === s, text(''), copy(Buffer.from('bytes')).toString(), Buffer.isBuffer(copy(Buffer.alloc(3))));
";
    let want = "true  bytes true\n";
    prints(&[], "roundtrip.cjs", code, want);
    prints(&["--gc-stress=50"], "roundtrip_gc.cjs", code, want);
}

const CONTEXTS: &str = "\
const a = require('./contexts.node');
const { AsyncLocalStorage, createHook, executionAsyncId, triggerAsyncId, executionAsyncResource } = require('node:async_hooks');
const A = new AsyncLocalStorage(), ids = new Map([[0, '0'], [1, 'main']]), out = [];
const no = (id) => ids.get(id) ?? '?';
const say = (...x) => out.push(x.join(' '));
const now = (what) => say(what, A.getStore(), no(executionAsyncId()), no(triggerAsyncId()), Object.keys(executionAsyncResource()).join());
createHook({
  init(id, type, trigger, o) { if (['ADDON', 'WORK', 'THREAD'].includes(type)) { ids.set(id, type); say('init', type, no(trigger), Object.keys(o).join()); } },
  before(id) { if (ids.has(id)) say('before', no(id)); },
  after(id) { if (ids.has(id)) say('after', no(id)); },
  destroy(id) { if (ids.has(id)) say('destroy', no(id)); },
}).enable();
const own = { mine: 1 };
const c = A.run('maker', () => a.init(own));
A.run('caller', () => {
  now('here');
  say(a.make(c, { of: 'this' }, function () { now('make'); queueMicrotask(() => now('job of make')); return this.of; }));
  now('here again');
  say(a.scope(c, () => { now('scope'); return 5; }));
  try { a.make(c, {}, () => { throw new Error('x'); }); } catch (e) { say(e.message); }
  try { a.scope(c, () => { throw new Error('y'); }); } catch (e) { say(e.message); }
  now('last');
  a.destroy(c);
  a.work(() => { now('work'); process.nextTick(() => now('tick of work')); });
  setTimeout(() => { let n = 0; a.thread(() => { now('thread'); if (++n === 2) A.exit(() => setTimeout(() => {}, 20)); }); }, 20);
});
process.on('exit', () => console.log(out.map((s) => s.trim()).join('\\n')));
";

/// The hooks and the ids of `node:async_hooks` for an async context, a callback scope, async work and a thread-safe
/// function are node's. The store of an `AsyncLocalStorage` is the one of the maker in all of them; node 24.22.1 keeps
/// it for `napi_make_callback` alone, and gives undefined in the lines `scope`, `work` and `thread`.
#[test]
fn a_callback_of_an_addon_has_its_async_context() {
    build("contexts");
    let want = "\
init ADDON main mine
here caller main 0
before ADDON
make maker ADDON main mine
after ADDON
this
here again caller main 0
before ADDON
scope maker ADDON main mine
after ADDON
5
before ADDON
x
before ADDON
after ADDON
y
last caller main 0
init WORK main
job of make maker ? ADDON callback
before WORK
work caller WORK main
after WORK
tick of work caller ? WORK callback,args
destroy ADDON
destroy WORK
init THREAD ?
before THREAD
thread caller THREAD ?
after THREAD
before THREAD
thread caller THREAD ?
after THREAD
destroy THREAD
";
    prints(&[], "contexts.cjs", CONTEXTS, want);
    #[cfg(feature = "jit")]
    prints(
        &["--force-tier=baseline"],
        "contexts_t1.cjs",
        CONTEXTS,
        want,
    );
    prints(&["--gc-stress=20"], "contexts_gc.cjs", CONTEXTS, want);
}

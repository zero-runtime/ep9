//! T1.3 (a)-(e): modules (lane L5 design 12.1). Each test writes its files to a temp dir and runs
//! an entry file there through `ep9_rt::run`, with the virtual clock and the output captured.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ep9_rt::{ClockKind, Entry, RuntimeOptions, Stdio};

/// A new empty directory for one test (removed on drop).
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("ep9-rt-mod-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("a test directory");
        Dir(plain(std::fs::canonicalize(&d).expect("canonical")))
    }

    fn file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().expect("a parent")).expect("dirs");
        std::fs::write(&p, bytes).expect("a test file");
        p
    }
}

/// `p` with no Windows verbatim prefix: `std::fs::canonicalize` gives `\\?\C:\..` there, and
/// a user passes `C:\..` (the form that node and the module names of ep9 show). Other paths
/// stay as they are.
fn plain(p: PathBuf) -> PathBuf {
    match p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if cfg!(windows) && rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => p,
    }
}

/// node's `file:` URL of a test file on a local drive (`url.pathToFileURL`: `\` is `/`, a byte
/// other than a letter, a digit or one of `-._/!$&'()*+,;=@:` is `%XX`).
fn url_of(p: &Path) -> String {
    let s = p.to_str().expect("a UTF-8 test path").replace('\\', "/");
    let mut url = String::from(if s.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._/!$&'()*+,;=@:".contains(&b) {
            url.push(char::from(b));
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    url
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_entry(entry: Entry) -> (u8, String) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let status = ep9_rt::run(RuntimeOptions {
        entry,
        stdio: Stdio::Capture(Arc::clone(&buf)),
        clock: ClockKind::Test,
        ..RuntimeOptions::default()
    });
    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    (status, out)
}

fn run_file(path: &Path) -> (u8, String) {
    run_entry(Entry::File(path.to_path_buf()))
}

/// The output lines, sorted (for jobs whose order the test does not pin).
fn sorted(out: &str) -> Vec<String> {
    let mut v: Vec<String> = out.lines().map(str::to_string).collect();
    v.sort();
    v
}

#[test]
fn a_a_three_module_graph_with_a_cycle_runs() {
    let d = Dir::new("graph");
    let main = d.file(
        "main.mjs",
        b"import { a, useB } from './lib/a.mjs';\n\
          import { c } from './c.mjs';\n\
          print('main', a, useB(), c);\n",
    );
    d.file(
        "lib/a.mjs",
        b"import { getB } from './b.mjs';\n\
          print('eval a');\n\
          export const a = 'A';\n\
          export function useB() { return getB(); }\n",
    );
    d.file(
        "lib/b.mjs",
        b"import { a } from './a.mjs';\n\
          print('eval b');\n\
          export function getB() { return 'B' + a; }\n",
    );
    d.file("c.mjs", b"print('eval c');\nexport const c = 'C';\n");
    let (status, out) = run_file(&main);
    assert_eq!(
        (status, out.as_str()),
        (0, "eval b\neval a\neval c\nmain A BA C\n")
    );
    // The same graph through `Entry::Module` and a `.js` name.
    let js = d.file("main.js", &std::fs::read(&main).expect("main.mjs"));
    let (status, out) = run_entry(Entry::Module(js));
    assert_eq!(
        (status, out.as_str()),
        (0, "eval b\neval a\neval c\nmain A BA C\n")
    );
}

#[test]
fn a_a_module_that_throws_ends_the_run_with_status_1() {
    let d = Dir::new("throw");
    let main = d.file("main.mjs", b"import './bad.mjs';\nprint('never');\n");
    d.file(
        "bad.mjs",
        b"Promise.resolve().then(() => print('job of bad'));\n\
          setTimeout(() => print('timer of bad'), 1);\n\
          throw new Error('bad module');\n",
    );
    let (status, out) = run_file(&main);
    assert_eq!(status, 1, "{out}");
    assert!(out.starts_with("job of bad\n"), "{out}");
    assert!(out.contains("Uncaught Error: bad module"), "{out}");
    assert!(
        !out.contains("never") && !out.contains("timer of bad"),
        "{out}"
    );
    // A file that is not there.
    let main = d.file("missing.mjs", b"import './nope.mjs';\n");
    let (status, out) = run_file(&main);
    assert_eq!(status, 1, "{out}");
    assert!(out.contains("Cannot find module '"), "{out}");
    assert!(out.contains("[ERR_MODULE_NOT_FOUND]"), "{out}");
}

/// The 3 tests of crates/ep9_cli/src/run.rs (`a_job_of_a_script_imports_json_and_text`,
/// `a_script_error_wins_and_its_jobs_still_run`, `a_leading_bom_of_a_json_or_text_module_is_dropped`),
/// with `print` for `out`.
#[test]
fn b_json_and_text_imports_from_a_script_and_its_jobs() {
    let d = Dir::new("json-text");
    d.file("d.json", br#"{"x": 1}"#);
    d.file("t.txt", b"hi");
    let main = d.file(
        "main.js",
        b"Promise.resolve()\n\
          .then(() => import('./d.json', { with: { type: 'json' } }))\n\
          .then(m => print('then', m.default.x), e => print('then', e));\n\
          (async () => {\n\
              await 0;\n\
              const t = await import('./t.txt', { with: { type: 'text' } });\n\
              print('await', t.default);\n\
          })().catch(e => print('await', e));\n",
    );
    let (status, out) = run_file(&main);
    assert_eq!(
        (status, sorted(&out)),
        (0, vec!["await hi".to_string(), "then 1".to_string()])
    );
}

/// A `--script` entry that throws (the ep9 CLI form) still runs the jobs it queued; a CommonJS
/// entry that throws (node's form, RT call R5) runs none.
#[test]
fn b_a_script_error_wins_and_its_jobs_still_run() {
    let d = Dir::new("script-error");
    d.file("d.json", br#"{"x": 2}"#);
    let main = d.file(
        "main.js",
        b"Promise.resolve()\n\
          .then(() => import('./d.json', { with: { type: 'json' } }))\n\
          .then(m => print('job', m.default.x), e => print('job', e));\n\
          throw new RangeError('script');\n",
    );
    let (status, out) = run_entry(Entry::Script(main.clone()));
    assert_eq!(status, 1, "{out}");
    assert!(out.starts_with("job 2\n"), "{out}");
    assert!(out.contains("Uncaught RangeError: script"), "{out}");
    let (status, out) = run_file(&main);
    assert_eq!(status, 1, "{out}");
    assert!(!out.contains("job"), "{out}");
    assert!(out.contains("Uncaught RangeError: script"), "{out}");
}

#[test]
fn b_a_leading_bom_of_a_json_or_text_module_is_dropped() {
    let d = Dir::new("bom");
    d.file("bom.json", b"\xef\xbb\xbf{\"b\": 2}");
    d.file("bom.txt", b"\xef\xbb\xbfab\xef\xbb\xbfc");
    let main = d.file(
        "main.js",
        b"import('./bom.json', { with: { type: 'json' } })\n\
          .then(m => print(JSON.stringify(m.default)), e => print(e));\n\
          import('./bom.txt', { with: { type: 'text' } })\n\
          .then(m => print(m.default.length, m.default.charCodeAt(2)), e => print(e));\n",
    );
    let (status, out) = run_file(&main);
    assert_eq!(
        (status, sorted(&out)),
        (0, vec!["4 65279".to_string(), "{\"b\":2}".to_string()])
    );
}

#[test]
fn c_import_works_in_a_timer_callback() {
    let d = Dir::new("timer-import");
    d.file("a.mjs", b"export const x = 42;\n");
    let main = d.file(
        "main.js",
        b"setTimeout(() => {\n\
            import('./a.mjs').then((m) => print('got', m.x), (e) => print('error', e));\n\
          }, 1);\n\
          setImmediate(() => import('./a.mjs').then((m) => print('immediate got', m.x)));\n",
    );
    let (status, out) = run_file(&main);
    assert_eq!((status, out.as_str()), (0, "immediate got 42\ngot 42\n"));
}

#[test]
fn d_a_top_level_await_that_a_timer_settles() {
    let d = Dir::new("tla");
    d.file(
        "dep.mjs",
        b"print('dep before');\n\
          export const v = await new Promise((r) => setTimeout(() => r('dep value'), 3));\n\
          print('dep after');\n",
    );
    let main = d.file(
        "main.mjs",
        b"import { v } from './dep.mjs';\n\
          print('main', v);\n\
          await new Promise((r) => setTimeout(r, 5));\n\
          print('main after');\n",
    );
    let (status, out) = run_file(&main);
    assert_eq!(
        (status, out.as_str()),
        (0, "dep before\ndep after\nmain dep value\nmain after\n")
    );
    // An await that nothing settles: node's warning and exit code 13 when the loop ends (RT
    // call R5); the `exit` event sees 13.
    let never = d.file(
        "never.mjs",
        b"process.on('exit', (c) => print('exit', c, process.exitCode));\n\
          print('waits');\nawait new Promise(() => {});\n",
    );
    let (status, out) = run_file(&never);
    assert_eq!(status, 13, "{out}");
    assert!(out.starts_with("waits\n"), "{out}");
    // node names the module by its URL: `file:///C:/..` on Windows.
    let warning = format!(
        "\nWarning: Detected unsettled top-level await at {}\n",
        url_of(&never)
    );
    assert!(
        out.contains(&warning) && out.ends_with("exit 13 13\n"),
        "{out}"
    );
}

#[test]
fn e_json_and_text_imports_in_a_timer_and_in_a_job_of_a_later_turn() {
    let d = Dir::new("json-text-turns");
    d.file("d.json", br#"{"x": 7}"#);
    d.file("t.txt", b"text");
    let main = d.file(
        "main.mjs",
        b"setTimeout(() => {\n\
            import('./d.json', { with: { type: 'json' } }).then((m) => print('timer json', m.default.x), (e) => print('timer json', e));\n\
            import('./t.txt', { with: { type: 'text' } }).then((m) => print('timer text', m.default), (e) => print('timer text', e));\n\
          }, 1);\n\
          setTimeout(() => {\n\
            Promise.resolve().then(() => import('./d.json', { with: { type: 'json' } }))\n\
              .then((m) => print('job json', m.default.x), (e) => print('job json', e));\n\
            Promise.resolve().then(() => import('./t.txt', { with: { type: 'text' } }))\n\
              .then((m) => print('job text', m.default), (e) => print('job text', e));\n\
          }, 2);\n",
    );
    let (status, out) = run_file(&main);
    assert_eq!(
        (status, sorted(&out)),
        (
            0,
            vec![
                "job json 7".to_string(),
                "job text text".to_string(),
                "timer json 7".to_string(),
                "timer text text".to_string(),
            ]
        )
    );
}

#[test]
fn eval_module_code_imports_from_the_cwd() {
    let d = Dir::new("eval-module");
    d.file("m.mjs", b"export default 'from m';\n");
    let buf = Arc::new(Mutex::new(Vec::new()));
    let status = ep9_rt::run(RuntimeOptions {
        entry: Entry::Eval {
            code: "import m from './m.mjs'; print(m);".into(),
            kind: ep9_rt::EntryKind::Module,
        },
        cwd: Some(d.0.clone()),
        stdio: Stdio::Capture(Arc::clone(&buf)),
        clock: ClockKind::Test,
        ..RuntimeOptions::default()
    });
    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    assert_eq!((status, out.as_str()), (0, "from m\n"));
}

/// Codex r1 F6: a relative `cwd` applies once. The script `main.js` in `<cwd>/` imports its
/// sibling `./dep.mjs`. Before the fix the loader joined the cwd 3 times (`<cwd>/<cwd>/<cwd>/`):
/// the import failed, or loaded a file there. cargo runs the tests in the package root; the
/// files are made through the same relative path, so the test does not depend on that.
#[test]
fn a_relative_cwd_applies_once() {
    let root = PathBuf::from(format!("target/ep9-rt-relative-cwd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let cwd = root.join("app");
    let write = |rel: &Path, text: &str| {
        std::fs::create_dir_all(rel.parent().expect("a parent")).expect("dirs");
        std::fs::write(rel, text).expect("a test file");
    };
    write(
        &cwd.join("main.js"),
        "import('./dep.mjs').then((m) => print(m.default), (e) => print(String(e)));\n",
    );
    write(&cwd.join("dep.mjs"), "export default 'dep';\n");
    let run = || {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let status = ep9_rt::run(RuntimeOptions {
            entry: Entry::File("main.js".into()),
            cwd: Some(cwd.clone()),
            stdio: Stdio::Capture(Arc::clone(&buf)),
            clock: ClockKind::Test,
            ..RuntimeOptions::default()
        });
        let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
        (status, out)
    };
    let plain = run();
    // A decoy where the cwd joined 3 times points: the right file still loads.
    write(
        &cwd.join("app").join("app").join("dep.mjs"),
        "export default 'decoy';\n",
    );
    let with_decoy = run();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(plain, (0, "dep\n".to_string()));
    assert_eq!(with_decoy, (0, "dep\n".to_string()));
}

/// A relative `node:fs` path is relative to `process.cwd()` (`RuntimeOptions::cwd`), as
/// `path.resolve` is, not to the host's current directory; an error shows the path as given
/// (Codex rt-s3 F3: the file went to the host's current directory).
#[test]
fn fs_relative_paths_use_the_runtime_cwd() {
    let d = Dir::new("fs-cwd");
    let name = format!("ep9-rt-fs-cwd-{}.txt", std::process::id());
    let code = format!(
        r#"const fs = require('fs');
const n = '{name}';
fs.writeFileSync(n, 'a');
fs.appendFileSync(n, 'b');
print(fs.existsSync(n), fs.readFileSync(n, 'utf8'), fs.statSync(n).isFile());
const first = fs.mkdirSync('sub/deeper', {{ recursive: true }});
print(first.endsWith('sub'), fs.readdirSync('sub').join());
print(fs.readdirSync('.').includes(n));
try {{
  fs.readFileSync('missing.txt');
}} catch (e) {{
  print(e.code, e.path, e.message);
}}
fs.rmSync('sub', {{ recursive: true }});
print(fs.existsSync('sub'));
"#
    );
    let main = d.file("main.cjs", code.as_bytes());
    let host = std::env::current_dir().unwrap().join(&name);
    let _ = std::fs::remove_file(&host);
    let buf = Arc::new(Mutex::new(Vec::new()));
    let status = ep9_rt::run(RuntimeOptions {
        entry: Entry::File(main),
        cwd: Some(d.0.clone()),
        stdio: Stdio::Capture(Arc::clone(&buf)),
        clock: ClockKind::Test,
        ..RuntimeOptions::default()
    });
    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    let in_host = host.exists();
    let _ = std::fs::remove_file(&host);
    assert!(
        !in_host,
        "a file was written to the host's current directory"
    );
    assert_eq!(
        std::fs::read_to_string(d.0.join(&name)).ok().as_deref(),
        Some("ab")
    );
    // (node gives the system the full path on Windows, and its errors show it)
    let missing = if cfg!(windows) {
        d.0.join("missing.txt").display().to_string()
    } else {
        "missing.txt".to_string()
    };
    let want = format!(
        "true ab true\ntrue deeper\ntrue\nENOENT {missing} ENOENT: no such file or directory, open '{missing}'\nfalse\n"
    );
    assert_eq!((status, out), (0, want));
}

/// The functions of `node:fs` that open a file of their own (`fs/more.rs`) take a relative path from
/// `process.cwd()` too.
#[test]
fn fs_the_other_functions_use_the_runtime_cwd() {
    let d = Dir::new("fs-cwd-more");
    let main = d.file(
        "main.cjs",
        br#"const fs = require('fs'), P = fs.promises, path = require('path');
fs.mkdirSync('a/b', { recursive: true });
fs.writeFileSync('a/b/f', 'text');
fs.copyFileSync('a/b/f', 'c');
fs.renameSync('c', 'e');
fs.cpSync('a', 'a2', { recursive: true });
(async () => {
  await P.cp('a', 'a3', { recursive: true });
  await P.appendFile('e', '+');
  const h = await P.open('e');
  print(await h.readFile('utf8'));
  await h.close();
  const t = await P.mkdtemp('t-');
  print(path.isAbsolute(t), fs.existsSync(t));
  await P.rmdir(t);
  const dir = fs.opendirSync('a2/b');
  print(dir.path, dir.readSync().name);
  dir.closeSync();
  print(await P.realpath('a3/b/f') === path.join(fs.realpathSync('.'), 'a3', 'b', 'f'));
  fs.createReadStream('a3/b/f').pipe(fs.createWriteStream('out')).on('close', () => {
    print(fs.readdirSync('.').join(), fs.readFileSync('out', 'utf8'));
  });
})();
"#,
    );
    let buf = Arc::new(Mutex::new(Vec::new()));
    let status = ep9_rt::run(RuntimeOptions {
        entry: Entry::File(main),
        cwd: Some(d.0.clone()),
        stdio: Stdio::Capture(Arc::clone(&buf)),
        ..RuntimeOptions::default()
    });
    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    let want = "text+\nfalse true\na2/b f\ntrue\na,a2,a3,e,main.cjs,out text\n";
    assert_eq!((status, out.as_str()), (0, want));
}

/// A function of `node:fs` that is not built is there, and a call throws (or rejects) with its name.
#[test]
fn fs_a_function_that_is_not_built_names_itself() {
    let d = Dir::new("fs-not-built");
    let main = d.file(
        "main.mjs",
        br#"import fs, { watch, glob, Utf8Stream } from 'node:fs';
const t = (f) => { try { f(); print('no error'); } catch (e) { print(e.message); } };
t(() => watch('.'));
t(() => glob('*', () => {}));
t(() => fs.globSync('*'));
t(() => fs.openAsBlob('x'));
t(() => new Utf8Stream());
for (const k of ['glob', 'watch']) t(() => fs.promises[k]('.'));
const h = await fs.promises.open(import.meta.filename);
t(() => h.readableWebStream());
await h.close();
t(() => fs.createReadStream('x', { windowsHandle: true, fd: 1 }));
"#,
    );
    let (status, out) = run_file(&main);
    let names: Vec<&str> = out.lines().collect();
    assert_eq!(status, 0, "{out}");
    let want = [
        "watch",
        "glob",
        "globSync",
        "openAsBlob",
        "Utf8Stream",
        "promises.glob",
        "promises.watch",
        "FileHandle.readableWebStream",
    ];
    for (line, name) in names.iter().zip(want) {
        assert!(
            line.contains(name) && line.contains("ep9_rt has no"),
            "{name}: {out}"
        );
    }
    assert_eq!(names.len(), want.len() + 1, "{out}");
}

/// Copies of files that are no usual ones, as node 24.22.1 gives them on Linux: a file of /proc has the
/// size 0, a device as the target stays, and `cp` puts a device over no file.
#[cfg(target_os = "linux")]
#[test]
fn fs_copies_of_devices_and_of_proc() {
    let d = Dir::new("fs-devices");
    let main = d.file(
        "main.cjs",
        br#"const fs = require('fs');
const t = (f) => { try { print(f()); } catch (e) { print(e.message); } };
fs.writeFileSync('a', 'text'); fs.writeFileSync('n', 'old');
t(() => { fs.copyFileSync('/proc/self/mounts', 'p'); return fs.statSync('p').size; });
t(() => { fs.copyFileSync('/dev/null', 'z'); return fs.statSync('z').isFile(); });
t(() => fs.copyFileSync('a', '/dev/full'));
t(() => fs.statSync('/dev/full').isCharacterDevice());
t(() => fs.cpSync('/dev/null', 'n'));
t(() => { fs.copyFileSync('a', 'c', fs.constants.COPYFILE_FICLONE); return fs.readFileSync('c', 'utf8'); });
"#,
    );
    let buf = Arc::new(Mutex::new(Vec::new()));
    let status = ep9_rt::run(RuntimeOptions {
        entry: Entry::File(main),
        cwd: Some(d.0.clone()),
        stdio: Stdio::Capture(Arc::clone(&buf)),
        ..RuntimeOptions::default()
    });
    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    let want = "0\ntrue\nEINVAL: invalid argument, copyfile 'a' -> '/dev/full'\ntrue\n\
                EINVAL, Invalid argument 'n'\ntext\n";
    assert_eq!((status, out.as_str()), (0, want));
}

/// A write in `hex`, `base64` and `utf16le` writes the decoded bytes (the encodings of
/// `node:buffer`); an unknown encoding throws `ERR_INVALID_ARG_VALUE` before the open: no file.
#[test]
fn fs_a_write_takes_the_encodings_of_buffer() {
    let d = Dir::new("fs-enc");
    let main = d.file(
        "main.cjs",
        br#"const fs = require('fs');
for (const enc of ['nope', 'hex', 'base64', 'utf16le']) {
  try {
    fs.writeFileSync('out.bin', 'ff', enc);
    print(enc, fs.readFileSync('out.bin', 'hex'));
  } catch (e) {
    print(enc, e.code, e.name, fs.existsSync('out.bin'));
  }
}
"#,
    );
    let buf = Arc::new(Mutex::new(Vec::new()));
    let status = ep9_rt::run(RuntimeOptions {
        entry: Entry::File(main),
        cwd: Some(d.0.clone()),
        stdio: Stdio::Capture(Arc::clone(&buf)),
        clock: ClockKind::Test,
        ..RuntimeOptions::default()
    });
    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    assert_eq!(
        (status, out.as_str()),
        (
            0,
            "nope ERR_INVALID_ARG_VALUE TypeError false\nhex ff\nbase64 7d\nutf16le 66006600\n"
        )
    );
}

// ---- stage 2: the CommonJS loader (T2.x; lane L5 design 7.3) -------------------------------

/// A `.js` entry with no package.json is CommonJS (rule R4): its module is `require.main` with
/// the id `"."`, and a module it requires sees the same `require.main`.
#[test]
fn t2_a_commonjs_entry_is_require_main() {
    let d = Dir::new("cjs-main");
    let main = d.file(
        "main.js",
        b"const b = require('./b.js');\n\
          print(require.main === module, module.id, b.mainId, b.isMain, module.loaded);\n",
    );
    d.file(
        "b.js",
        b"exports.mainId = require.main.id;\nexports.isMain = require.main === module;\n",
    );
    let (status, out) = run_file(&main);
    assert_eq!((status, out.as_str()), (0, "true . . false false\n"));
}

/// Rule G-5: `require` inside `import()` inside `require` (each runs JS while the one before
/// it waits): the loader holds no borrow across them. A `.cjs` file under `import` is the
/// facade (its default export is module.exports).
#[test]
fn t2_require_inside_import_inside_require() {
    let d = Dir::new("cjs-nested");
    let main = d.file(
        "main.js",
        b"print('main', require('./a.js').p instanceof Promise);\n",
    );
    d.file(
        "a.js",
        b"exports.p = import('./m.mjs').then((m) => print('m', m.c, m.d));\n",
    );
    d.file(
        "m.mjs",
        b"import c from './c.cjs';\nexport { c };\nexport const d = c === (await import('./c.cjs')).default;\n",
    );
    d.file("c.cjs", b"module.exports = 'c ' + require('./d.js');\n");
    d.file("d.js", b"module.exports = 'd';\n");
    let (status, out) = run_file(&main);
    assert_eq!((status, out.as_str()), (0, "main true\nm c d true\n"));
}

/// `require` of an ES module runs it; of a built-in module with a stage 3
/// body its exports, of one with no body yet `ERR_UNKNOWN_BUILTIN_MODULE`; `require.cache` is
/// the cache, so a deleted entry loads again (an ES module in it counts too).
#[test]
fn t2_require_esm_builtins_and_the_cache() {
    let d = Dir::new("cjs-esm");
    let main = d.file(
        "main.js",
        b"const code = (f) => { try { f(); return 'ok'; } catch (e) { return e.code || e.message; } };\n\
          print('esm', code(() => require('./m.mjs')));\n\
          print('builtin', code(() => require('fs')), code(() => require('node:dgram')));\n\
          globalThis.n = 0;\n\
          require('./c.js'); require('./c.js');\n\
          print('once', n);\n\
          delete require.cache[require.resolve('./c.js')];\n\
          require('./c.js');\n\
          print('again', n, Object.keys(require.cache).length);\n",
    );
    d.file("m.mjs", b"export default 1;\n");
    d.file("c.js", b"n += 1;\n");
    let (status, out) = run_file(&main);
    assert_eq!(
        (status, out.as_str()),
        (
            0,
            "esm ok\nbuiltin ok ERR_UNKNOWN_BUILTIN_MODULE\nonce 1\nagain 2 3\n"
        )
    );
}

/// node's `-e` form (`EntryKind::Auto`): the CommonJS names on the global object, `require`
/// from the cwd.
#[test]
fn t2_eval_code_has_the_commonjs_names() {
    let d = Dir::new("cjs-eval");
    d.file("x.js", b"exports.v = 'x';\n");
    let buf = Arc::new(Mutex::new(Vec::new()));
    let status = ep9_rt::run(RuntimeOptions {
        entry: Entry::Eval {
            code: "print(typeof require, module.id, __filename, __dirname, require('./x.js').v,\n\
                   exports === module.exports, require.main, module.filename.endsWith('[eval]'));"
                .into(),
            kind: ep9_rt::EntryKind::Auto,
        },
        cwd: Some(d.0.clone()),
        stdio: Stdio::Capture(Arc::clone(&buf)),
        clock: ClockKind::Test,
        ..RuntimeOptions::default()
    });
    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    assert_eq!(
        (status, out.as_str()),
        (0, "function [eval] [eval] . x true undefined true\n")
    );
}

/// A compile error of a CommonJS entry names the column in the source (the wrapper head is
/// not counted), as a `--script` entry of the same file does.
#[test]
fn t2_a_compile_error_of_a_commonjs_entry_has_the_source_column() {
    let d = Dir::new("cjs-syntax");
    let main = d.file("main.js", b"let x = ;\n");
    let (status, cjs) = run_file(&main);
    assert_eq!(status, 1, "{cjs}");
    let (status, script) = run_entry(Entry::Script(main.clone()));
    assert_eq!(status, 1, "{script}");
    assert_eq!(cjs, script);
    assert!(
        cjs.contains("main.js:1:") && cjs.contains("SyntaxError"),
        "{cjs}"
    );
}

/// Rule G-9 for the stage 2 slots of `K`: a bad `K.cjs`, a bad cache entry or a bad `K.json`
/// is a `TypeError` with status 1, never a panic (status 70); a bad `K.req` or `K.names` is one of
/// the facade's call.
#[test]
fn t2_bad_commonjs_slots_of_the_keep_table_are_type_errors() {
    let d = Dir::new("cjs-keep");
    d.file("c.js", b"module.exports = 1;\n");
    d.file("j.json", b"{}\n");
    d.file("i.cjs", b"module.exports = 2;\n");
    for (i, (code, want)) in [
        ("K.cjs = 1; require('./c.js');", "K.cjs is not an object"),
        (
            "K.cjs[require.resolve('./c.js')] = 5; require('./c.js');",
            "is not a module object",
        ),
        (
            "K.json = 1; require('./j.json');",
            "K.json is not a function",
        ),
        (
            "K.req = null; import('node:os').catch((e) => { throw e; });",
            "TypeError",
        ),
        (
            "K.names = null; import('./i.cjs').catch((e) => { throw e; });",
            "TypeError",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let main = d.file(
            &format!("main{i}.js"),
            format!("const K = globalThis[Symbol.for('ep9.rt')];\n{code}\n").as_bytes(),
        );
        let (status, out) = run_file(&main);
        assert_eq!(status, 1, "{code}: {out}");
        assert!(
            out.contains("TypeError") && out.contains(want),
            "{code}: {out}"
        );
    }
}

/// An entry module that exports a function named `then` (Codex r1 F3): the boot script imports
/// the entry wrapper, so the entry's namespace is never a thenable and `then` is not called
/// (node 26.14.0's form; M). Plain node 24.22.1 calls it (M: a local run of the 2 programs
/// that were e2e twins until stage 3), so this is an ep9 test, not a node twin: RT call R5
/// makes plain node 24.22.1 the e2e reference, and ep9 keeps the form of the newer node here.
#[test]
fn a_then_export_of_the_entry_is_not_called() {
    let d = Dir::new("then-export");
    let main = d.file(
        "main.mjs",
        b"print('body');\nexport function then(resolve, reject) { print('then called'); }\n",
    );
    assert_eq!(run_file(&main), (0, "body\n".to_string()));
    let throws = d.file(
        "throws.mjs",
        b"print('body');\nexport function then() { throw new Error('then called'); }\n",
    );
    assert_eq!(run_file(&throws), (0, "body\n".to_string()));
}

/// Stage 3: the built-in modules under `require` and `import()`; an id with no body yet and an
/// unknown `node:` id are errors with node's code.
#[test]
fn t3_built_in_modules_under_require_and_import() {
    let d = Dir::new("builtins");
    let main = d.file(
        "main.js",
        b"const p = require('path');\n\
          print(p === require('node:path'), require('path/posix') === p.posix, require.resolve('fs'),\n\
                require.resolve('node:fs'));\n\
          try { require('node:dgram'); } catch (e) { print('dgram', e.code); }\n\
          try { require('node:nope'); } catch (e) { print('nope', e.code); }\n\
          import('node:dgram').catch((e) => print('import dgram', e.message.includes('node:dgram')));\n\
          import('node:os').then((m) => print('import os', m.EOL === m.default.EOL));\n",
    );
    let (status, out) = run_file(&main);
    assert_eq!(status, 0, "{out}");
    let mut lines = out.lines();
    assert_eq!(lines.next(), Some("true true fs node:fs"), "{out}");
    assert_eq!(
        lines.next(),
        Some("dgram ERR_UNKNOWN_BUILTIN_MODULE"),
        "{out}"
    );
    assert_eq!(
        lines.next(),
        Some("nope ERR_UNKNOWN_BUILTIN_MODULE"),
        "{out}"
    );
    let mut rest: Vec<&str> = lines.collect();
    rest.sort_unstable();
    assert_eq!(rest, ["import dgram true", "import os true"], "{out}");
}

/// The network modules but `node:net` and the lookups of `node:dns` have names only (`node/net_names.rs`): a program that imports them starts,
/// plain data are real, and a call throws an error that names the function. (No e2e twin: in node
/// the functions work.)
#[test]
fn t3_the_network_modules_have_names_and_no_bodies() {
    let d = Dir::new("net-names");
    let main = d.file(
        "main.mjs",
        b"import * as http from 'node:http'; import { createServer, STATUS_CODES } from 'http';\n\
          import https from 'node:https'; import http2 from 'node:http2'; import net from 'node:net';\n\
          import tls from 'node:tls'; import dns, { promises, NODATA } from 'node:dns'; import zlib from 'node:zlib';\n\
          const t = (f) => { try { print(f()); } catch (e) { print(e.code, e.message); } };\n\
          print(typeof createServer, STATUS_CODES[404], http.METHODS.length, NODATA, zlib.constants.Z_BEST_SPEED, zlib.codes[-3]);\n\
          print(net.isIP('::1'), net.isIP('1.2.3.4'), net.isIP('1.2.3.256'), promises === dns.promises);\n\
          t(() => createServer()); t(() => new http.Agent()); t(() => new (class A extends http.IncomingMessage {})());\n\
          t(() => https.globalAgent); t(() => http2.constants); t(() => tls.rootCertificates);\n\
          t(() => dns.resolve4('x')); t(() => promises.getServers()); t(() => new dns.Resolver()); t(() => zlib.gzipSync('x'));\n\
          print(...[http, https, http2, net, tls, dns, zlib].map((m) => typeof { ...(m.default ?? m) }));\n",
    );
    let (status, out) = run_file(&main);
    assert_eq!(
        (status, out.as_str()),
        (
            0,
            "function Not Found 35 ENODATA 1 Z_DATA_ERROR\n6 4 0 true\n\
             ERR_METHOD_NOT_IMPLEMENTED ep9 has no http.createServer() yet\n\
             ERR_METHOD_NOT_IMPLEMENTED ep9 has no class http.Agent yet\n\
             ERR_METHOD_NOT_IMPLEMENTED ep9 has no class http.IncomingMessage yet\n\
             ERR_METHOD_NOT_IMPLEMENTED ep9 has no https.globalAgent yet\n\
             ERR_METHOD_NOT_IMPLEMENTED ep9 has no http2.constants yet\n\
             ERR_METHOD_NOT_IMPLEMENTED ep9 has no tls.rootCertificates yet\n\
             ERR_METHOD_NOT_IMPLEMENTED ep9_rt does not have dns.resolve4 yet\n\
             ERR_METHOD_NOT_IMPLEMENTED ep9_rt does not have dns.getServers yet\n\
             ERR_METHOD_NOT_IMPLEMENTED ep9_rt does not have dns.Resolver yet\n\
             ERR_METHOD_NOT_IMPLEMENTED ep9 has no zlib.gzipSync() yet\n\
             object object object object object object object\n"
        )
    );
}

/// `url.parse()` warns once, and not for a call from a `node_modules` folder (node's
/// `isInsideNodeModules`: the nearest frame that has a file). The lines are those of node.
#[test]
fn t3_url_parse_in_node_modules_gives_no_warning() {
    let d = Dir::new("url-parse-warning");
    d.file(
        "node_modules/dep/index.js",
        b"const url = require('url');\n\
          exports.parse = (s) => url.parse(s).host;\n\
          exports.back = (f) => f();\n",
    );
    let main = d.file(
        "main.js",
        b"const dep = require('dep'); const url = require('url');\n\
          process.on('warning', (w) => print('warning', w.code));\n\
          const step = (f) => new Promise((done) => { print(f()); setImmediate(done); });\n\
          const code = (url) => new Function('url', 'return () => url.parse(\"http://a/b\").path')(url);\n\
          (async () => {\n\
            await step(() => dep.parse('http://dep/b'));\n\
            await step(() => ['http://map/b'].map(dep.parse));\n\
            await step(() => dep.back(code(url)));\n\
            await step(() => dep.back(() => url.parse('http://main/b').host));\n\
            await step(() => url.parse('http://again/b').host);\n\
          })();\n",
    );
    let (status, out) = run_file(&main);
    // (the text of the warning on stderr is in lines that start with a parenthesis)
    let lines: Vec<&str> = out.lines().filter(|l| !l.starts_with('(')).collect();
    assert_eq!(
        (status, lines.join("\n").as_str()),
        (0, "dep\nmap\n/b\nmain\nwarning DEP0169\nagain"),
        "{out}"
    );
}

/// Stage 3, rule R4: a `.js` file with no type that has ES module syntax is an ES module under
/// `require` and `import()`, and both give the one module.
#[test]
fn t3_a_detected_es_module_under_require_and_import() {
    let d = Dir::new("detect-require");
    d.file("package.json", b"{}\n");
    d.file("esm.js", b"export const a = 1;\n");
    d.file("plain.js", b"module.exports = 'plain';\n");
    let main = d.file(
        "main.js",
        b"const esm = require('./esm.js');\n\
          print(esm.a, require('./plain.js'));\n\
          import('./esm.js').then((m) => print('a', m.a, m === esm));\n",
    );
    let (status, out) = run_file(&main);
    assert_eq!((status, out.as_str()), (0, "1 plain\na 1 true\n"));
}

/// Rule G-9 for the stage 3 slots of `K`: a bad `K.mods`, `K.ticks` under `process.nextTick` or
/// `K.hooks` is a `TypeError`, never a panic (status 70).
#[test]
fn t3_bad_stage_3_slots_of_the_keep_table_are_type_errors() {
    let d = Dir::new("keep-3");
    for (i, (code, want, status_want)) in [
        ("K.mods = 1; require('path');", "K.mods is not an object", 1),
        (
            "K.ticks = 5; process.nextTick(() => {});",
            "K.ticks is not an array",
            1,
        ),
        (
            "process.title; K.hooks = 5; setTimeout(() => { throw new Error('x'); }, 1);",
            "K.hooks is not an object",
            7,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let main = d.file(
            &format!("main{i}.js"),
            format!("const K = globalThis[Symbol.for('ep9.rt')];\n{code}\n").as_bytes(),
        );
        let (status, out) = run_file(&main);
        assert_eq!(status, status_want, "{code}: {out}");
        assert!(
            out.contains("TypeError") && out.contains(want),
            "{code}: {out}"
        );
    }
}

// ---- import.meta (RT S5, HH-2: the import.meta hook, `src/module/meta.rs`) -------------------

/// Runs `opts` with a time guard (the form of `tests/turn.rs`): the runtime runs on a 64 MiB
/// thread; if it gives no status in 30 s, the test terminates it, wakes its loop and fails at
/// once (no join: a run that does not stop must not hang the test). A panic of the runtime
/// thread is passed on as it is.
fn run_guarded(opts: RuntimeOptions, buf: &Arc<Mutex<Vec<u8>>>) -> (u8, String) {
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::Duration;
    const GUARD: Duration = Duration::from_secs(30);
    let (htx, hrx) = mpsc::channel();
    let (stx, srx) = mpsc::channel();
    let t = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut rt = ep9_rt::Runtime::new(opts).expect("a runtime");
            htx.send((rt.isolate().terminate_handle(), rt.waker()))
                .expect("the test waits");
            let _ = stx.send(rt.run_main());
        })
        .expect("a thread");
    // A closed channel: the thread ended (a panic) before it sent; pass its panic on.
    let pass_on = |t: std::thread::JoinHandle<()>| -> ! {
        match t.join() {
            Err(panic) => std::panic::resume_unwind(panic),
            Ok(()) => panic!("the runtime thread ended with no result"),
        }
    };
    let (term, waker) = match hrx.recv_timeout(GUARD) {
        Ok(h) => h,
        Err(RecvTimeoutError::Timeout) => panic!("time guard: Runtime::new took more than 30 s"),
        Err(RecvTimeoutError::Disconnected) => pass_on(t),
    };
    let status = match srx.recv_timeout(GUARD) {
        Ok(status) => status,
        Err(RecvTimeoutError::Timeout) => {
            term.terminate();
            waker.wake();
            panic!("time guard: the run took more than 30 s");
        }
        Err(RecvTimeoutError::Disconnected) => pass_on(t),
    };
    t.join().expect("no panic");
    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    (status, out)
}

/// [`run_guarded`] of the entry file `path`.
fn run_file_guarded(path: &Path) -> (u8, String) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let opts = RuntimeOptions {
        entry: Entry::File(path.to_path_buf()),
        stdio: Stdio::Capture(Arc::clone(&buf)),
        clock: ClockKind::Test,
        ..RuntimeOptions::default()
    };
    run_guarded(opts, &buf)
}

/// A load with hooks that fails once, in a graph with a cycle: each module of the cycle goes through the
/// hooks again at the next import, and no module comes from the disk without them. A module of the failed
/// graph that is complete with all that it imports does not. (Not against node 24.22.1: the second import of
/// a cycle whose load failed is an internal TypeError there.)
#[test]
fn a_cycle_that_failed_to_load_runs_its_hooks_again() {
    let d = Dir::new("hooked-cycle");
    d.file(
        "one.mjs",
        b"import './whole.mjs'; import { y } from './two.mjs'; import './late.mjs';\n\
          export const x = 'disk'; export const getY = () => y;\n",
    );
    d.file(
        "two.mjs",
        b"import { x } from './three.mjs'; export const y = 'disk'; export const getX = () => x;\n",
    );
    d.file("three.mjs", b"export { x } from './one.mjs';\n");
    d.file("whole.mjs", b"import './part.mjs';\n");
    d.file("part.mjs", b"");
    d.file("late.mjs", b"");
    let main = d.file(
        "main.mjs",
        b"import { registerHooks } from 'node:module';\n\
          const loads = []; let fails = true;\n\
          registerHooks({ load(url, context, next) {\n\
            const name = url.split('/').pop(); loads.push(name);\n\
            if (name === 'late.mjs' && fails) throw new Error('once');\n\
            const result = next(url, context);\n\
            return { ...result, source: String(result.source).replace(\"'disk'\", \"'hooked'\") };\n\
          } });\n\
          await import('./one.mjs').catch((e) => print(e.message));\n\
          print(loads.splice(0).join()); fails = false;\n\
          const two = await import('./two.mjs');\n\
          print(two.getX(), two.y, (await import('./one.mjs')).getY());\n\
          print(loads.join());\n",
    );
    let want = "once\none.mjs,whole.mjs,part.mjs,two.mjs,three.mjs,late.mjs\nhooked hooked hooked\n\
                two.mjs,three.mjs,one.mjs,late.mjs\n";
    assert_eq!(run_file(&main), (0, want.to_string()));
}

/// Many files under one import, and one import of each: the loader finds an edge and the VM a module by name.
#[test]
fn a_module_with_many_imports_loads_each_once() {
    let d = Dir::new("many-imports");
    let mut all = String::new();
    for i in 0..300 {
        d.file(
            &format!("m{i}.mjs"),
            format!(
                "import './m{}.mjs'; globalThis.n = (globalThis.n ?? 0) + 1;",
                i * 7 % 300
            )
            .as_bytes(),
        );
        all.push_str(&format!("import './m{i}.mjs';\n"));
    }
    all.push_str("for (let i = 0; i < 300; i++) await import(`./m${i}.mjs`);\nprint(n);\n");
    let main = d.file("main.mjs", all.as_bytes());
    assert_eq!(run_file(&main), (0, "300\n".to_string()));
}

/// node's `import.meta` of a file module (node 24.22.1, `test-esm-import-meta.mjs`): the keys
/// `dirname`, `filename`, `main`, `resolve`, `url` in that order, each a writable, enumerable,
/// configurable data property, on an object with a null prototype; `url` is the file's URL,
/// `filename` its path, `dirname` its directory; the entry is `main`.
#[test]
fn import_meta_has_the_node_keys_and_values() {
    let d = Dir::new("meta-keys");
    let main = d.file(
        "main.mjs",
        b"const m = import.meta;\n\
          print(JSON.stringify(Reflect.ownKeys(m)), Object.getPrototypeOf(m) === null);\n\
          const ds = Object.getOwnPropertyDescriptors(m);\n\
          for (const k of Reflect.ownKeys(ds)) {\n\
            print(k, ds[k].writable, ds[k].enumerable, ds[k].configurable, 'get' in ds[k]);\n\
          }\n\
          print(m.url);\nprint(m.filename);\nprint(m.dirname);\n\
          print(m.main, typeof m.resolve, m.resolve.name, m.resolve.length, m === import.meta);\n",
    );
    let (status, out) = run_file_guarded(&main);
    let want = format!(
        "[\"dirname\",\"filename\",\"main\",\"resolve\",\"url\"] true\n\
         dirname true true true false\nfilename true true true false\n\
         main true true true false\nresolve true true true false\nurl true true true false\n\
         {}\n{}\n{}\ntrue function resolve 1 true\n",
        url_of(&main),
        main.display(),
        d.0.display()
    );
    assert_eq!((status, out.as_str()), (0, want.as_str()));
}

/// `main` is true only in the entry module: false in a static import and in an `import()`.
#[test]
fn import_meta_main_is_false_in_imported_modules() {
    let d = Dir::new("meta-main");
    let main = d.file(
        "main.mjs",
        b"import { main as depMain } from './dep.mjs';\n\
          const lazy = await import('./lib/lazy.mjs');\n\
          print(import.meta.main, depMain, lazy.main, lazy.dirname === import.meta.dirname);\n",
    );
    d.file("dep.mjs", b"export const main = import.meta.main;\n");
    d.file(
        "lib/lazy.mjs",
        b"export const main = import.meta.main;\nexport const dirname = import.meta.dirname;\n",
    );
    let (status, out) = run_file_guarded(&main);
    assert_eq!((status, out.as_str()), (0, "true false false false\n"));
}

/// `import.meta.resolve(specifier)` (node 24.22.1, `test-esm-import-meta-resolve.mjs`): the
/// URL that `import` would load; a missing file or a directory named by a relative specifier
/// is the URL of the specifier against `import.meta.url`; a built-in id is its `node:` name; a
/// URL of another scheme is its href; a missing package throws `ERR_MODULE_NOT_FOUND`. A
/// resolve before an `import` of the same file does not change the import.
#[test]
fn import_meta_resolve_gives_node_urls() {
    let d = Dir::new("meta-resolve");
    let main = d.file(
        "main.mjs",
        b"const r = import.meta.resolve;\n\
          const u = (s) => new URL(s, import.meta.url).href;\n\
          print(r('./dep.mjs'));\n\
          print(r('./dep.mjs') === u('./dep.mjs'), r('./notfound.mjs') === u('./notfound.mjs'),\n\
            r('./sub/') === u('./sub/'), r('./sub') === u('./sub'));\n\
          print(r('fs'), r('node:fs'), r('fs/promises'), r('http://some-absolute/url'));\n\
          try { r('does-not-exist'); print('no throw'); }\n\
          catch (e) { print(e instanceof Error, e.code); }\n\
          try { r(1); } catch (e) { print('1', e.code); }\n\
          print(r.name, r.length);\n\
          const dep = await import('./dep.mjs');\n\
          print(dep.x, dep.url === r('./dep.mjs'));\n",
    );
    let dep = d.file(
        "dep.mjs",
        b"export const x = 'dep';\nexport const url = import.meta.url;\n",
    );
    d.file("sub/x.mjs", b"export {};\n");
    let (status, out) = run_file_guarded(&main);
    assert_eq!(status, 0, "{out}");
    let want = format!(
        "{}\ntrue true true true\nnode:fs node:fs node:fs/promises http://some-absolute/url\n\
         true ERR_MODULE_NOT_FOUND\n1 ERR_MODULE_NOT_FOUND\nresolve 1\ndep true\n",
        url_of(&dep)
    );
    assert_eq!(out, want);
}

/// `import.meta.resolve` on the inputs of the review of RT S5 (node 24.22.1, `resolve.js`
/// `defaultResolve`, `moduleResolve`, `finalizeResolution`; `errors.js` for the classes):
/// - a `.wasm` file and a `.node` addon (a relative path or a package export) have their URL,
///   as node's resolve has no format step; `import` of the `.wasm` file still throws;
/// - the query and the fragment of a relative specifier go on the URL of a file that exists;
/// - `ERR_PACKAGE_IMPORT_NOT_DEFINED` and `ERR_INVALID_MODULE_SPECIFIER` (an encoded `/` or
///   `\`) are a `TypeError`; off Windows so is `ERR_INVALID_FILE_URL_HOST` (a `//host` path or
///   a `file:` URL with a host; on Windows that is a UNC path, not read here);
/// - a `node:` specifier comes back as written;
/// - a bare package takes the `import` condition (`Kind::Import`), not `require`;
/// - ToString of the specifier: a Symbol is a `TypeError`, a throw of `toString` passes
///   through, and a `toString` that calls `resolve` again works (no loader borrow is held while
///   JS runs: rule G-5).
#[test]
fn import_meta_resolve_follows_node_on_edge_inputs() {
    let d = Dir::new("meta-resolve-edge");
    let main = d.file(
        "main.mjs",
        b"const r = import.meta.resolve;\n\
          const u = (s) => new URL(s, import.meta.url).href;\n\
          const t = (s) => { try { return r(s); } catch (e) { return `${e.constructor.name} ${e.code}`; } };\n\
          print(t('./w.wasm') === u('./w.wasm'), t('./n.node') === u('./n.node'),\n\
            t('p3/x.wasm') === u('./node_modules/p3/x.wasm'));\n\
          try { await import('./w.wasm'); print('no throw'); } catch { print('import throws'); }\n\
          print(t('./dep.mjs?x=1#h') === u('./dep.mjs') + '?x=1#h',\n\
            t('./dep.mjs#h') === u('./dep.mjs') + '#h', t('./dep.mjs?') === u('./dep.mjs'));\n\
          print(t('#foo'), t('#a') === u('./dep.mjs'));\n\
          print(t('./a%2fb.mjs'), t('./a%5Cb.mjs'), t('file:///x%2F.mjs'));\n\
          print(process.platform === 'win32' || t('//host/x'),\n\
            process.platform === 'win32' || t('file://host/x'));\n\
          print(t('NODE:fs'), t('node:fs'), t('pkg') === u('./node_modules/pkg/esm.mjs'));\n\
          print(t(Symbol('s')), t({ toString() { throw new RangeError('ts'); } }));\n\
          print(t({ toString() { return r('./x.mjs').slice(-5); } }));\n",
    );
    d.file("dep.mjs", b"export {};\n");
    d.file("w.wasm", b"not read\n");
    d.file("n.node", b"not read\n");
    d.file(
        "package.json",
        b"{ \"imports\": { \"#a\": \"./dep.mjs\" } }\n",
    );
    d.file(
        "node_modules/p3/package.json",
        b"{ \"name\": \"p3\", \"exports\": { \"./x.wasm\": \"./x.wasm\" } }\n",
    );
    d.file("node_modules/p3/x.wasm", b"not read\n");
    d.file(
        "node_modules/pkg/package.json",
        b"{ \"name\": \"pkg\",\n  \"exports\": { \".\": { \"import\": \"./esm.mjs\", \"require\": \"./cjs.cjs\" } } }\n",
    );
    d.file("node_modules/pkg/esm.mjs", b"export {};\n");
    d.file("node_modules/pkg/cjs.cjs", b"module.exports = {};\n");
    let (status, out) = run_file_guarded(&main);
    assert_eq!(status, 0, "{out}");
    let host = if cfg!(windows) {
        "true true"
    } else {
        "TypeError ERR_INVALID_FILE_URL_HOST TypeError ERR_INVALID_FILE_URL_HOST"
    };
    let bad = "TypeError ERR_INVALID_MODULE_SPECIFIER";
    let want = format!(
        "true true true\nimport throws\ntrue true true\n\
         TypeError ERR_PACKAGE_IMPORT_NOT_DEFINED true\n{bad} {bad} {bad}\n{host}\n\
         NODE:fs node:fs true\nTypeError undefined RangeError undefined\n\
         Error ERR_MODULE_NOT_FOUND\n"
    );
    assert_eq!(out, want);
}

/// `-e` code that runs as an ES module is `[eval1]` in the cwd (node's `getEvalModuleUrl`):
/// its `url` is the cwd's URL plus `/[eval1]`, its `filename` that file in the cwd, its
/// `dirname` the cwd, and it is `main`.
#[test]
fn import_meta_of_eval_module_code() {
    let d = Dir::new("meta-eval");
    let buf = Arc::new(Mutex::new(Vec::new()));
    let opts = RuntimeOptions {
        entry: Entry::Eval {
            code: "print(import.meta.url);\nprint(import.meta.filename);\n\
                   print(import.meta.dirname);\nprint(import.meta.main);"
                .into(),
            kind: ep9_rt::EntryKind::Module,
        },
        cwd: Some(d.0.clone()),
        stdio: Stdio::Capture(Arc::clone(&buf)),
        clock: ClockKind::Test,
        ..RuntimeOptions::default()
    };
    let (status, out) = run_guarded(opts, &buf);
    let want = format!(
        "{}/[eval1]\n{}\n{}\ntrue\n",
        url_of(&d.0),
        d.0.join("[eval1]").display(),
        d.0.display()
    );
    assert_eq!((status, out.as_str()), (0, want.as_str()));
}

// ---- the hooks of the loader and node:vm -----------------------------------------------------

/// The start of the programs below: `show(e, realm)` prints an error with its realm (that of the function
/// `realm`, or another one), and with a word if its stack has a text of the engine in it.
const SHOW: &[u8] = b"const vm = require('node:vm');\n\
    const path = require('node:path');\n\
    const url = require('node:url').pathToFileURL(__dirname).href;\n\
    const here = (s) => String(s).replaceAll(url, '<url>').replaceAll(__dirname, '<dir>').replaceAll('\\\\', '/');\n\
    const show = (name, e, realm) => {\n\
      const F = realm.constructor, made = e.constructor.constructor;\n\
      const first = here(e.stack).split('\\n    at ')[0].split('\\n').pop();\n\
      const engine = /ep9|crates|[.]rs\\b|[.]names|Symbol[.]for/.test(here(e.stack)) ? 'ENGINE ' + e.stack : 'clean';\n\
      print(name, made === F ? 'own' : 'OTHER', made('return typeof process')(), engine, first);\n\
    };\n";

/// A folder with modules that fail, and the output of `program` in it.
fn failing_modules(name: &str, program: &str) -> String {
    let d = Dir::new(name);
    for (file, text) in [
        ("tla.mjs", "await 1; export default 1;"),
        ("syntax.mjs", "export const a = ;"),
        ("syntax.cjs", "let x = ;"),
        ("noname.mjs", "import { b } from './ok.mjs';"),
        ("ok.mjs", "export const a = 1;"),
        ("throws.cjs", "null.x;"),
        ("cycle.mjs", "import './cycle.cjs';"),
        ("cycle.cjs", "require('./cycle.mjs');"),
    ] {
        d.file(file, text.as_bytes());
    }
    let main = d.file("main.js", &[SHOW, program.as_bytes()].concat());
    let (status, out) = run_file(&main);
    assert_eq!(status, 0, "{out}");
    out
}

/// HH-9: an error of `import()` in a `node:vm` context is one of that context. (node gives one of the
/// main context, with its `Function`.)
#[test]
fn hh9_an_error_of_the_loader_is_of_the_realm_that_asks() {
    let out = failing_modules(
        "hh9-vm",
        "const files = ['none.mjs', 'syntax.mjs', 'noname.mjs', 'ok.mjs?', 'throws.cjs', 'none'];\n\
         const context = vm.createContext({ files });\n\
         const importModuleDynamically = vm.constants.USE_MAIN_CONTEXT_DEFAULT_LOADER;\n\
         const filename = path.join(__dirname, 'code.js');\n\
         const code = `(async () => { const all = [];\n\
           for (const f of files) try { await import(f.includes('.') ? './' + f : f); all.push([f]); }\n\
           catch (e) { all.push([f, e]); }\n\
           try { await import('./ok.mjs', { with: { type: 'json' } }); } catch (e) { all.push(['type', e]); }\n\
           return all; })()`;\n\
         (async () => {\n\
           const own = vm.runInContext('(function () {})', context);\n\
           for (const [f, e] of await vm.runInContext(code, context, { importModuleDynamically, filename }))\n\
             if (e) show(f, e, own); else print(f, 'loads');\n\
         })();",
    );
    assert_eq!(
        out,
        "none.mjs own undefined clean Error [ERR_MODULE_NOT_FOUND]: Cannot find module '<dir>/none.mjs' \
         imported from <dir>/code.js\n\
         syntax.mjs own undefined clean SyntaxError: Unexpected token ';'\n\
         noname.mjs own undefined clean SyntaxError: The requested module './ok.mjs' does not provide an \
         export named 'b'\n\
         ok.mjs? loads\n\
         throws.cjs own undefined clean TypeError: import() of a CommonJS or built-in module from a \
         node:vm context is not supported yet\n\
         none own undefined clean Error [ERR_MODULE_NOT_FOUND]: Cannot find package 'none' imported from \
         <dir>/code.js\n\
         type own undefined clean TypeError [ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE]: Module \
         \"<url>/ok.mjs\" is not of type \"json\"\n"
    );
}

/// While a hook of `registerHooks` is registered, `import()` from a `node:vm` context is an error of that
/// context that says so: no hook runs, and nothing stays for a later import in the main context. With no hook,
/// before the first one and after the last one, a context imports as in a program that has none. (node runs
/// the hooks: its contexts share the modules of the main one.)
#[test]
fn import_in_a_context_is_refused_while_a_hook_is_registered() {
    let d = Dir::new("hooked-context");
    d.file(
        "early.mjs",
        b"export const v = 'disk'; export const more = () => import('./late.mjs');",
    );
    d.file(
        "late.mjs",
        b"import { t } from './dep.mjs'; export const v = 'disk ' + t;",
    );
    d.file("dep.mjs", b"export const t = 'disk';");
    d.file("data.json", b"{ \"v\": \"disk\" }");
    let main = d.file(
        "main.js",
        b"const vm = require('node:vm');\n\
          const path = require('node:path');\n\
          const { registerHooks } = require('node:module');\n\
          const context = vm.createContext({});\n\
          const options = { filename: path.join(__dirname, 'code.js'),\n\
            importModuleDynamically: vm.constants.USE_MAIN_CONTEXT_DEFAULT_LOADER };\n\
          const own = vm.runInContext('TypeError', context);\n\
          const attempt = async (what, f) => {\n\
            try { print(what, (await f()).v); } catch (e) { print(what, e instanceof own, e.message); }\n\
          };\n\
          const inContext = (what, code) => attempt(what, () => vm.runInContext(code, context, options));\n\
          (async () => {\n\
            await inContext('no hook', \"import('./early.mjs').then((ns) => { globalThis.more = ns.more; return ns; })\");\n\
            const asked = [];\n\
            const load = (url, context, next) => {\n\
              asked.push(url.split('/').pop());\n\
              const result = next(url, context);\n\
              return { ...result, source: String(result.source).replaceAll('disk', 'hooked') };\n\
            };\n\
            const hooks = [registerHooks({ load }), registerHooks({ resolve: (s, c, next) => next(s, c) })];\n\
            for (const hook of hooks) {\n\
              await inContext('import', \"import('./late.mjs')\");\n\
              await inContext('json', \"import('./data.json', { with: { type: 'json' } })\");\n\
              await inContext('a module of it', 'more()');\n\
              await inContext('loaded', \"import('./early.mjs')\");\n\
              print('asked', asked.length);\n\
              hook.deregister();\n\
            }\n\
            await inContext('no hook again', \"import('./early.mjs')\");\n\
            const again = registerHooks({ load });\n\
            await attempt('main', () => vm.runInThisContext(\"import('./late.mjs')\", options));\n\
            print('asked', asked.join());\n\
            again.deregister();\n\
          })();\n",
    );
    let (status, out) = run_file(&main);
    let refused = "true import() from a node:vm context is not supported yet while a hook of \
                   module.registerHooks() is registered";
    let four =
        ["import", "json", "a module of it", "loaded"].map(|what| format!("{what} {refused}\n"));
    let four = four.concat() + "asked 0\n";
    let want = format!(
        "no hook disk\n{four}{four}no hook again disk\nmain hooked hooked\nasked late.mjs,dep.mjs\n"
    );
    assert_eq!((status, out), (0, want));
}

/// HH-4: `require` of an ES module that a `node:vm` context calls gives errors of the realm of that
/// `require`, as in node, and of no third one.
#[test]
fn hh4_an_error_of_require_is_of_the_realm_of_require() {
    let out = failing_modules(
        "hh4-vm",
        "const get = vm.runInNewContext('(f) => { try { require(f); } catch (e) { return e; } }', { require });\n\
         for (const f of ['tla.mjs', 'syntax.mjs', 'noname.mjs', 'cycle.mjs']) show(f, get('./' + f), require);",
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{out}");
    for (line, file) in lines
        .iter()
        .zip(["tla.mjs", "syntax.mjs", "noname.mjs", "cycle.mjs"])
    {
        let head = format!("{file} own object clean ");
        assert!(line.starts_with(&head), "{out}");
    }
}

/// HH-5: the same for a CommonJS file, whose code runs in a wrapper that no error shows.
#[test]
fn hh5_an_error_of_a_commonjs_file_shows_no_wrapper() {
    let out = failing_modules(
        "hh5-vm",
        "const get = vm.runInNewContext('(f) => { try { require(f); } catch (e) { return e; } }', { require });\n\
         for (const f of ['syntax.cjs', 'throws.cjs']) {\n\
           const e = get('./' + f);\n\
           show(f, e, require);\n\
           print(/function|exports|__dirname/.test(e.stack), here(e.stack).includes('<dir>/' + f + ':1'));\n\
         }",
    );
    assert_eq!(
        out,
        "syntax.cjs own object clean SyntaxError: Unexpected token ';'\nfalse true\n\
         throws.cjs own object clean TypeError: Cannot read properties of null (reading 'x')\n\
         false true\n"
    );
}

/// The forms of a path on Windows, with the answers of node 24.22.1: a drive is a scheme under `import`,
/// a backslash at the start is no path there, and `require` takes each form.
#[cfg(windows)]
#[test]
fn windows_paths_are_urls_under_import() {
    let d = Dir::new("win-forms");
    d.file("w d/x y.mjs", b"export default 'loads';");
    d.file("w.cjs", b"module.exports = 'loads';");
    let main = d.file(
        "main.mjs",
        b"import { createRequire } from 'node:module';\n\
          import * as path from 'node:path';\n\
          const dir = import.meta.dirname, slashes = dir.replaceAll('\\\\', '/');\n\
          const require = createRequire(import.meta.url);\n\
          const show = (s) => s.replaceAll(dir, '<dir>').replaceAll(slashes, '<dir>').replaceAll(dir[0] + ':', '<c>:')\n\
            .replaceAll(dir[0].toLowerCase() + ':', '<c>:').replaceAll(dir.slice(2), '<rest>').replaceAll(slashes.slice(2), '<rest>');\n\
          for (const s of [dir + '\\\\w.cjs', slashes + '/w.cjs', slashes + '/w d/x y.mjs', dir[0].toLowerCase() + dir.slice(1) + '\\\\w.cjs',\n\
            '.\\\\w.cjs', dir.slice(2) + '\\\\w.cjs', '\\\\\\\\localhost\\\\none\\\\w.cjs', '//localhost/none/w.cjs', './w d\\\\x y.mjs',\n\
            slashes.slice(2) + '/w.cjs', 'file:///' + slashes + '/w%20d/x%20y.mjs',\n\
            'file:///' + slashes.replace(':', '%3A') + '/w.cjs']) {\n\
            try { print(show(s), (await import(s)).default); } catch (e) { print(show(s), e.name, e.code, show(e.message)); }\n\
          }\n\
          for (const s of [dir + '\\\\w.cjs', slashes + '/w.cjs', slashes + '/w d/x y.mjs', '.\\\\w.cjs']) {\n\
            const v = require(s); print(show(s), v.default ?? v);\n\
          }\n\
          try { require('./none.js'); } catch (e) { print(show(e.message)); }\n",
    );
    let (status, out) = run_file(&main);
    assert_eq!(status, 0, "{out}");
    let drive = main.display().to_string()[..1].to_string();
    let out = out.replace(&format!("{drive}%3A"), "<drive>%3A");
    let scheme = "Error ERR_UNSUPPORTED_ESM_URL_SCHEME Only URLs with a scheme in: file, data, and node are \
                  supported by the default ESM loader. On Windows, absolute paths must be valid file:// URLs. \
                  Received protocol '<c>:'";
    let name = |s: &str| {
        format!(
            "{s} TypeError ERR_INVALID_MODULE_SPECIFIER Invalid module \"{s}\" is not a valid package name \
             imported from <dir>\\main.mjs"
        )
    };
    let want = [
        format!("<dir>\\w.cjs {scheme}"),
        format!("<dir>/w.cjs {scheme}"),
        format!("<dir>/w d/x y.mjs {scheme}"),
        format!("<c>:<rest>\\w.cjs {scheme}"),
        name(".\\w.cjs"),
        name("<rest>\\w.cjs"),
        name("\\\\localhost\\none\\w.cjs"),
        "//localhost/none/w.cjs TypeError ERR_INVALID_FILE_URL_PATH File URL path must be absolute"
            .into(),
        "./w d\\x y.mjs loads".into(),
        "<rest>/w.cjs loads".into(),
        "file:///<dir>/w%20d/x%20y.mjs loads".into(),
        "file:///<drive>%3A<rest>/w.cjs loads".into(),
        "<dir>\\w.cjs loads".into(),
        "<dir>/w.cjs loads".into(),
        "<dir>/w d/x y.mjs loads".into(),
        ".\\w.cjs loads".into(),
        "Cannot find module './none.js'\nRequire stack:\n- <dir>\\main.mjs".into(),
    ];
    assert_eq!(out, want.join("\n") + "\n");
}

/// `node:worker_threads` with a broken record in the keep table (rule G-9: user code can write it):
/// each use throws or does its work, and none panics; the loop goes on.
#[test]
fn a_broken_record_of_the_message_ports_is_an_error_not_a_crash() {
    let code = r"
const K = globalThis[Symbol.for('ep9.rt')];
const wt = require('worker_threads');
wt.markAsUncloneable({});
const io = K.mods['ep9:worker_io'];
const turn = () => new Promise((r) => setImmediate(() => setImmediate(() => setImmediate(r))));
const bad = [undefined, null, 5, 'x', {}, [], new Map(), new WeakSet(), () => {}, () => { throw 1; }];
let threw = 0, uncaught = 0, ran = 0;
process.on('uncaughtException', () => { uncaught++; });
const use = async (set) => {
  const { port1, port2 } = new MessageChannel(), other = new MessageChannel(), buffer = new ArrayBuffer(8);
  const b = new BroadcastChannel('x');
  port2.on('message', () => {});
  other.port1.close();
  port1.postMessage(1);
  port1.postMessage({ p: other.port2, buffer }, [other.port2, buffer]);
  const back = set();
  for (const f of [
    () => new MessageChannel(), () => new BroadcastChannel('x'), () => port1.postMessage({}), () => b.postMessage(1),
    () => { const a = new ArrayBuffer(1); port1.postMessage(a, [a]); }, () => port1.start(), () => port1.ref(), () => port1.unref(), () => port1.hasRef(),
    () => wt.receiveMessageOnPort(port1), () => wt.receiveMessageOnPort(port2), () => structuredClone({ port1 }, { transfer: [port1] }), () => structuredClone({}),
    () => wt.isMarkedAsUntransferable({}), () => wt.markAsUntransferable({}), () => port1.close(),
  ]) { ran++; try { f(); } catch { threw++; } }
  await turn();
  back();
  for (const p of [port1, port2, b]) p.close();
  await turn();
};
(async () => {
  await use(() => () => {});
  print(threw, uncaught);
  for (const name of Object.keys(io)) for (const v of bad) await use(() => { const old = io[name]; io[name] = v; return () => { io[name] = old; }; });
  for (const name of ['ep9:worker_io', 'ep9:transfer_marks', 'ep9:message_event']) for (const v of bad.slice(1)) {
    await use(() => { const old = K.mods[name]; K.mods[name] = v; return () => { K.mods[name] = old; }; });
  }
  print('done', ran, threw > 100, uncaught > 10);
  process.exit(0);
})();
";
    let (status, out) = run_entry(Entry::Eval {
        code: code.to_string(),
        kind: ep9_rt::EntryKind::Auto,
    });
    assert_eq!((status, out.as_str()), (0, "0 0\ndone 1568 true true\n"));
}

/// The ports in messages that nobody reads leave the table of the runtime.
#[test]
fn unread_messages_leave_nothing_behind() {
    let code = r"
const { ports } = globalThis[Symbol.for('ep9.rt')].mods[(new MessageChannel().port1.close(), 'ep9:worker_io')];
const size = () => Object.getOwnPropertyDescriptor(Map.prototype, 'size').get.call(ports);
const channels = Array.from({ length: 200 }, () => new MessageChannel());
for (const { port1 } of channels) {
  const moved = new MessageChannel(), buffer = new ArrayBuffer(64);
  port1.postMessage({ buffer, port: moved.port1 }, [buffer, moved.port1]);
  moved.port2.on('close', () => { closed++; });
  moved.port2.ref();
}
let closed = 0;
print(size());
for (const { port2 } of channels) port2.close();
process.on('beforeExit', () => print(size(), closed));
";
    let (status, out) = run_entry(Entry::Eval {
        code: code.to_string(),
        kind: ep9_rt::EntryKind::Auto,
    });
    assert_eq!((status, out.as_str()), (0, "802\n0 200\n"));
}

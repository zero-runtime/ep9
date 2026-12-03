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
        Dir(std::fs::canonicalize(&d).expect("canonical"))
    }

    fn file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().expect("a parent")).expect("dirs");
        std::fs::write(&p, bytes).expect("a test file");
        p
    }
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
    let (status, out) = run_file(&main);
    assert_eq!(status, 1, "{out}");
    assert!(out.starts_with("job 2\n"), "{out}");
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
    // An await that nothing settles: status 1 when the loop ends.
    let never = d.file(
        "never.mjs",
        b"print('waits');\nawait new Promise(() => {});\n",
    );
    let (status, out) = run_file(&never);
    assert_eq!(status, 1, "{out}");
    assert!(out.starts_with("waits\n"), "{out}");
    assert!(
        out.contains("Uncaught Error: the top-level await of module ")
            && out.contains("never settled"),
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

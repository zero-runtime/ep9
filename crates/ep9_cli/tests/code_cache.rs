//! The code cache of `ep9` (`src/code_cache.rs`), run as a program: the cache halves of the ep9_cli rows
//! of `expectations/a1-invalidation.txt` (`inv_`; the unit halves are in `a1.rs`), who switches it on,
//! node's functions, a folder of another user, damage, and several processes.
//!
//! Each run stores texts of any size (`EP9_CODE_CACHE_MIN=0`) and its counts are read (`--load-stats`).
//!
//! The state of the tree: a binary that was not built from a clean checkout has no cache (row E4). Then
//! each test here checks that, and ends. `EP9_A1_NEED_CACHE=1` makes it a failure: a CI job, which has a
//! clean tree, sets it, so that these tests cannot pass by doing nothing.

#[path = "../../ep9_unit/tests/a1/mod.rs"]
mod a1;
#[path = "../../ep9_unit/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

const LIFE: Duration = Duration::from_secs(120);

// ---- a run ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
struct Out {
    /// `None`: killed.
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Out {
    fn is_stat(l: &&str) -> bool {
        l.starts_with("load-stats: ")
    }

    /// The last value of the stats key `key`, if there is one.
    fn find(&self, key: &str) -> Option<&str> {
        let prefix = format!("load-stats: {key} ");
        let mut values = self.stderr.lines().filter_map(|l| l.strip_prefix(&prefix));
        values.next_back()
    }

    fn stat(&self, key: &str) -> u64 {
        let value = self
            .find(key)
            .unwrap_or_else(|| panic!("no {key}: {self:?}"));
        value.parse().expect("a number")
    }

    /// What the program itself says: the exit status, stdout, and stderr with no stats line.
    fn program(&self) -> (Option<i32>, &str, String) {
        let lines = self.stderr.lines().filter(|l| !Self::is_stat(l));
        let lines: Vec<&str> = lines.collect();
        (self.code, &self.stdout, lines.join("\n"))
    }

    fn ok(self, want: &str) -> Out {
        assert_eq!(self.program(), (Some(0), want, String::new()), "{self:?}");
        self
    }

    /// Asserts the counts: file compiles, hits, misses, stores and drops.
    fn counts(self, compiles: u64, hit: u64, miss: u64, store: u64, drop: u64) -> Out {
        let keys = [
            "compiles",
            "cache-hit",
            "cache-miss",
            "cache-store",
            "cache-drop",
        ];
        let got = keys.map(|key| self.stat(key));
        assert_eq!(
            got,
            [compiles, hit, miss, store, drop],
            "{keys:?}: {self:?}"
        );
        self
    }

    /// Asserts a run that compiled `n` files and stored them.
    fn cold(self, n: u64) -> Out {
        self.counts(n, 0, n, n, 0)
    }

    /// Asserts a run that compiled no file, and wrote nothing.
    fn warm(self, n: u64) -> Out {
        self.counts(0, n, 0, 0, 0)
    }
}

fn command(cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ep9"));
    c.args(args).current_dir(cwd).env("PORT", "0");
    for name in [
        "EP9_RT_TRACE",
        "EP9_RT_FAULT",
        "NODE_DEBUG",
        "RUST_BACKTRACE",
        "EP9_CODE_CACHE",
        "NODE_COMPILE_CACHE",
        "NODE_DISABLE_COMPILE_CACHE",
    ] {
        c.env_remove(name);
    }
    c.env("EP9_CODE_CACHE_MIN", "0")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

/// Runs `c`; kills it after [`LIFE`].
fn run(mut c: Command) -> Out {
    fn read(from: Option<impl std::io::Read + Send + 'static>) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = from.expect("piped").read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        })
    }
    let mut child = c.spawn().expect("the binary starts");
    let (stdout, stderr) = (read(child.stdout.take()), read(child.stderr.take()));
    let start = Instant::now();
    let code = loop {
        match child.try_wait().expect("wait") {
            Some(status) => break status.code(),
            None if start.elapsed() < LIFE => std::thread::sleep(Duration::from_millis(3)),
            None => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    Out {
        code,
        stdout: stdout.join().expect("stdout"),
        stderr: stderr.join().expect("stderr"),
    }
}

/// A new folder with programs; the code cache is in `cache` of it.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        // (macOS: the temp folder is behind a link, and ep9 names a file by its real path.)
        let dir = a1::fresh_dir(&format!("cc-{name}"));
        Dir(ep9_rt::load::real_path(&dir).expect("a real path"))
    }

    fn path(&self, name: &str) -> PathBuf {
        let mut p = self.0.clone();
        p.extend(name.split('/'));
        p
    }

    fn text(&self, name: &str) -> String {
        self.path(name).display().to_string()
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        let p = self.path(name);
        std::fs::create_dir_all(p.parent().expect("a folder")).expect("a test folder");
        std::fs::write(p, bytes).expect("a test file");
    }

    /// A run with the cache on.
    fn run(&self, args: &[&str]) -> Out {
        self.run_env(args, &[])
    }

    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> Out {
        let cache = self.text("cache");
        let mut all = vec![("EP9_CODE_CACHE", cache.as_str())];
        all.extend(env);
        run(command(&self.0, &with_stats(args), &all))
    }

    /// The entries in the cache folder `cache`, sorted.
    fn entries(&self) -> Vec<PathBuf> {
        files(&self.path("cache"), "ep9cc")
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `args` with `--load-stats` behind a first `run`.
fn with_stats<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let at = usize::from(args.first() == Some(&"run"));
    let mut all = args.to_vec();
    all.insert(at, "--load-stats");
    all
}

/// The files below `dir` with the extension `extension` ("": all of them), sorted.
fn files(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(path);
            } else if extension.is_empty() || path.extension().is_some_and(|e| e == extension) {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// The word of the freshness line: `clean`, `dirty` or `unknown`.
fn tree() -> String {
    let out = run(command(Path::new("."), &["--version"], &[]));
    let line = out
        .stderr
        .lines()
        .find_map(|l| l.strip_prefix("ep9 build: commit "));
    let word = line.and_then(|l| l.split(' ').next_back());
    word.expect("the freshness line").to_string()
}

/// Whether this binary can have a cache (the module doc, "The state of the tree").
fn has_cache() -> bool {
    let tree = tree();
    if tree == "clean" {
        return true;
    }
    assert!(
        std::env::var_os("EP9_A1_NEED_CACHE").is_none(),
        "EP9_A1_NEED_CACHE is set, but the tree of this binary is {tree}"
    );
    let d = Dir::new("no-cache");
    d.write("a.js", "print(1);\n");
    let out = d.run(&["a.js"]).ok("1\n");
    assert_eq!(out.find("cache-off"), Some(tree.as_str()), "{out:?}");
    assert!(!d.path("cache").exists());
    eprintln!("not tested: the tree of this binary is {tree}");
    false
}

/// The forms of a program that `ep9` can run: the flags, the file and its text, with `N` for a number.
const FORMS: [(&[&str], &str, &str); 7] = [
    (&[], "a.js", "print(N);\n"),
    (&["--strict"], "s.js", "print(N);\n"),
    (&["--module"], "m.js", "print(N); export {};\n"),
    (&["run"], "c.cjs", "print(N); module.exports = 1;\n"),
    (&["run"], "e.mjs", "print(N); export {};\n"),
    (&["run", "--script"], "x.js", "print(N);\n"),
    (
        &["run"],
        "t.mts",
        "const n: number = N; print(n as number); export {};\n",
    ),
];

// ---- the rows of the invalidation list -----------------------------------------------------------

/// I1: one byte of the text, the same length: a new entry; the old text still has its own.
#[test]
fn inv_i1_source_byte() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("i1");
    for (i, (args, file, text)) in FORMS.iter().enumerate() {
        let mut args = args.to_vec();
        args.push(file);
        // (The digit makes the texts of the forms different too.)
        let text = |n: usize| text.replace('N', &format!("{}", 10 * (i + 1) + n));
        let line = |n: usize| format!("{}\n", 10 * (i + 1) + n);
        d.write(file, text(1));
        d.run(&args).ok(&line(1)).cold(1);
        d.run(&args).ok(&line(1)).warm(1);
        d.write(file, text(2));
        d.run(&args).ok(&line(2)).cold(1);
        d.write(file, text(1));
        d.run(&args).ok(&line(1)).warm(1);
        assert_eq!(d.entries().len(), 2 * (i + 1), "{file}");
    }
}

/// I2: the same text under another path: 1 entry, 2 hits, and each run reports its own file name.
#[test]
fn inv_i2_moved_file() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("i2");
    let text = "print('x');\nthrow new Error('here');\n";
    for (args, name) in [(&[][..], "js"), (&["run"], "cjs"), (&["run"], "mjs")] {
        let (a, b) = (format!("a.{name}"), format!("sub/b.{name}"));
        d.write(&a, text);
        d.write(&b, text);
        for (file, warm) in [(&a, false), (&b, true), (&a, true)] {
            let mut args = args.to_vec();
            args.push(file);
            let out = d.run(&args);
            assert_eq!((out.code, out.stdout.as_str()), (Some(1), "x\n"), "{out:?}");
            let place = format!("{}:2:", file.rsplit('/').next().expect("a name"));
            assert!(out.program().2.contains(&place), "{place}: {out:?}");
            if warm {
                out.warm(1);
            } else {
                out.cold(1);
            }
        }
    }
    assert_eq!(
        d.entries().len(),
        3,
        "a script, a CommonJS module and a module"
    );
}

/// I3: the same text with a newer (and an older) time of change.
#[test]
fn inv_i3_touch() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("i3");
    d.write("a.js", "print(3);\n");
    d.run(&["a.js"]).ok("3\n").cold(1);
    let file = std::fs::File::options().write(true).open(d.path("a.js"));
    let file = file.expect("open");
    let hour = Duration::from_secs(3600);
    for t in [SystemTime::now() + hour, SystemTime::now() - 1000 * hour] {
        file.set_modified(t).expect("set the time");
        d.run(&["a.js"]).ok("3\n").warm(1);
    }
}

/// I5: a file that is not UTF-8 does not run, and no entry is written.
#[test]
fn inv_i5_not_utf8() {
    let d = Dir::new("i5");
    d.write("a.js", b"print('\xff');\n");
    d.write("a.mjs", b"print('\xff');\n");
    for args in [&["a.js"][..], &["--module", "a.js"], &["run", "a.mjs"]] {
        let out = d.run(args);
        assert_eq!((out.code, out.stdout.as_str()), (Some(2), ""), "{out:?}");
        assert!(out.stderr.contains("not valid UTF-8"), "{out:?}");
    }
    assert!(!d.path("cache").exists());
}

/// I9 (KR-2): no text that is not the text of a file reaches the disk: eval, the Function family,
/// node:vm, `-e`, stdin, a data: URL, a virtual module of a hook.
#[test]
fn inv_i9_strings_stay_out() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("i9");
    // Each secret is in a string literal of a text, so an entry of the text has it.
    d.write(
        "a.js",
        "print(eval(\"'SECRET' + '-eval'\"), new Function(\"return 'SECRET' + '-function'\")());\n",
    );
    d.write(
        "a.mjs",
        "import vm from 'node:vm';\n\
         import { registerHooks } from 'node:module';\n\
         const S = 'SEC' + 'RET', q = JSON.stringify;\n\
         print(vm.runInThisContext(q(S + '-vm')));\n\
         print(vm.runInNewContext(q(S + '-context')));\n\
         print(new vm.Script(q(S + '-script')).runInThisContext());\n\
         print(vm.compileFunction('return ' + q(S + '-compiled'))());\n\
         print((await import('data:text/javascript,export default ' + q(S + '-data'))).default);\n\
         registerHooks({\n\
           resolve: (s, c, next) => s.startsWith('virtual:') ? { url: s, format: 'module', shortCircuit: true } : next(s, c),\n\
           load: (u, c, next) => u.startsWith('virtual:') ? { format: 'module', source: 'export default ' + q(S + '-hook'), shortCircuit: true } : next(u, c),\n\
         });\n\
         print((await import('virtual:a')).default);\n",
    );
    let eval = "SECRET-eval SECRET-function\n";
    d.run(&["a.js"]).ok(eval).cold(1);
    let words = ["vm", "context", "script", "compiled", "data", "hook"];
    let want: String = words.iter().map(|w| format!("SECRET-{w}\n")).collect();
    let out = d.run(&["run", "a.mjs"]).ok(&want);
    assert_eq!(
        (out.stat("cache-hit"), out.stat("cache-store")),
        (0, 1),
        "{out:?}"
    );
    // `-e`, with the text of a file that is in the cache too.
    let code = "print('SECRET' + '-e');\n";
    for args in [
        &["-e", code][..],
        &["--module", "-e", code],
        &["run", "-e", code],
        &["run", "--module", "-e", code],
        &["run", "--script", "-e", code],
    ] {
        let out = d.run(args).ok("SECRET-e\n");
        assert_eq!(
            (out.stat("cache-hit"), out.stat("cache-store")),
            (0, 0),
            "{out:?}"
        );
    }
    #[cfg(unix)]
    for from_file in [false, true] {
        d.write("in", "print('SECRET' + '-stdin');\n");
        let cache = d.text("cache");
        let mut c = command(
            &d.0,
            &["run", "--load-stats", "--script", "/dev/stdin"],
            &[("EP9_CODE_CACHE", &cache)],
        );
        if from_file {
            c.stdin(std::fs::File::open(d.path("in")).expect("open"));
        } else {
            let mut cat = Command::new("cat");
            let cat = cat.arg(d.path("in")).stdout(Stdio::piped()).spawn();
            c.stdin(cat.expect("cat").stdout.expect("piped"));
        }
        let out = run(c).ok("SECRET-stdin\n");
        assert_eq!(out.stat("cache-store"), 0, "{from_file}: {out:?}");
    }
    let entries = d.entries();
    assert_eq!(entries.len(), 2, "a.js and a.mjs");
    for entry in entries {
        let bytes = std::fs::read(entry).expect("read");
        assert!(!bytes.windows(7).any(|w| w == b"SECRET-"));
    }
}

/// E1: the entries of another engine build are in another folder: a miss.
#[test]
fn inv_e1_build_id() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("e1");
    d.write("a.js", "print(1);\n");
    d.run(&["a.js"]).ok("1\n").cold(1);
    let builds: Vec<_> = std::fs::read_dir(d.path("cache/cc1"))
        .expect("read")
        .collect();
    let build = builds.into_iter().flatten().find(|e| e.path().is_dir());
    let build = build.expect("the folder of the build").path();
    let other = build.with_file_name("0123456789abcdef0123456789abcdef");
    std::fs::rename(&build, &other).expect("rename");
    d.run(&["a.js"]).ok("1\n").cold(1);
    assert_eq!(d.entries().len(), 2);
}

/// E4 (KR-7): a binary of a checkout with changes has no cache, whoever asks for one: no read, no store,
/// and the reason in the stats. A binary of a clean checkout has one.
#[test]
fn inv_e4_dirty_build_off() {
    let tree = tree();
    let d = Dir::new("e4");
    d.write("a.js", "print(1);\n");
    d.write(
        "b.mjs",
        "import { enableCompileCache as on, getCompileCacheDir as dir } from 'node:module';\n\
         const { status, message } = on('./cache');\n\
         print(status, typeof message, typeof dir());\n",
    );
    let out = d.run(&["a.js"]).ok("1\n");
    let program = run(command(&d.0, &["run", "b.mjs"], &[]));
    if tree == "clean" {
        out.cold(1);
        program.ok("1 undefined string\n");
    } else {
        assert_eq!(out.find("cache-off"), Some(tree.as_str()), "{out:?}");
        assert_eq!(out.find("cache-hit"), None, "{out:?}");
        program.ok("3 string undefined\n");
        assert!(!d.path("cache").exists());
    }
}

/// E7: the hash seed is not in an entry.
#[test]
fn inv_e7_hash_seed() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("e7");
    d.write(
        "a.js",
        "var o = { b: 1, a: 2 };\no.c = 3;\nprint(Object.keys(o).join(), new Map([['k', 4]]).get('k'));\n",
    );
    d.run_env(&["a.js"], &[("EP9_HASH_SEED", "7")]).cold(1);
    for seed in ["1", "12345678901", "0"] {
        let out = d.run_env(&["a.js"], &[("EP9_HASH_SEED", seed)]);
        out.ok("b,a,c 4\n").warm(1);
    }
}

/// F1: the run flags are not in the key.
#[test]
fn inv_f1_runtime_flags() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("f1");
    d.write(
        "a.js",
        "function f(n) { return n < 2 ? n : f(n - 1) + f(n - 2); }\nprint(f(12), [1, 2].map(String));\n",
    );
    let want = "144 1,2\n";
    d.run(&["a.js"]).ok(want).cold(1);
    for args in [
        &["--gc-stress=3", "a.js"][..],
        &["--dispatch", "match", "a.js"],
        &["--feedback-threshold", "0", "a.js"],
        &["--stack-size", "16", "a.js"],
        &["--lazy-eval=force", "a.js"],
    ] {
        d.run(args).ok(want).warm(1);
    }
    d.run(&["run", "a.js"]).ok(want).cold(1);
    for args in [
        &["run", "--gc-stress=5", "a.js"][..],
        &["run", "--stack-size", "16", "a.js"],
    ] {
        d.run(args).ok(want).warm(1);
    }
}

/// F1: `--no-addons` takes the condition `node-addons` away, so a package can give another file. The entry of
/// the one never answers for the other, and the program itself has one entry for both.
#[test]
#[cfg(feature = "napi")]
fn inv_f1_no_addons() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("f1-addons");
    let package = r#"{"name":"p","exports":{"node-addons":"./native.js","default":"./plain.js"}}"#;
    d.write("node_modules/p/package.json", package);
    let long = "function unused(a, b) { return a.map((x) => x + b).filter(Boolean).join(); }\n";
    d.write(
        "node_modules/p/native.js",
        format!("{long}module.exports = 'native';\n"),
    );
    d.write(
        "node_modules/p/plain.js",
        format!("{long}module.exports = 'plain';\n"),
    );
    d.write("a.cjs", format!("{long}console.log(require('p'));\n"));
    d.run(&["run", "a.cjs"]).ok("native\n").cold(2);
    // (The program from the cache, the other file of the package compiled.)
    d.run(&["run", "--no-addons", "a.cjs"])
        .ok("plain\n")
        .counts(1, 1, 1, 1, 0);
    d.run(&["run", "a.cjs"]).ok("native\n").warm(2);
    d.run(&["run", "--no-addons", "a.cjs"])
        .ok("plain\n")
        .warm(2);
}

/// F2: each flag of the usage texts has a line here that says why an entry is right with it. A new flag
/// fails this test until its author knows the answer.
#[test]
fn inv_f2_flag_ledger() {
    /// In the key: the kind, or a bit of the flags.
    const KEY: &[&str] = &["--module", "--strict", "--script"];
    /// They change no unit of a file.
    const NEUTRAL: &[&str] = &[
        "--gc-stress",
        "--verify-heap",
        "--gc-stats",
        "--dispatch",
        "--feedback-threshold",
        "--print-bytecode",
        "--facts-out",
        "--stack-size",
        "--load-stats",
        "--port",
        "--tier",
        "--force-tier",
        "--tier-report",
        "--jitless",
        "--hybrid",
        // The front end of eval and Function texts, which are never stored.
        "--lazy-eval",
        "--eval-recognizer",
        // A file that is stored is compiled whole (`inv_f4_lazy_equal`).
        "--lazy-files",
        // A unit that was given by name comes before the cache.
        "--unit",
        "--unit-strict",
        "--unit-dir",
        // The debugger makes its tables from the text, not from the unit.
        "--inspect",
        "--inspect-brk",
        "--inspect-port",
        "--code-cache",
        "--no-code-cache",
        // It keeps the maps of the texts, for the lines of a stack.
        "--enable-source-maps",
        // It does nothing.
        "--expose-gc",
        // Which test files run, in which process, and what is told of them. Each file has its own text.
        "--test",
        "--test-only",
        "--test-name-pattern",
        "--test-skip-pattern",
        "--test-reporter",
        "--test-reporter-destination",
        "--test-concurrency",
        "--test-timeout",
        "--test-isolation",
        "--test-shard",
        "--test-force-exit",
        "--test-update-snapshots",
        "--test-global-setup",
        "--test-rerun-failures",
        "--test-randomize",
        "--test-random-seed",
        "--experimental-test-tag-filter",
        // The text of a mocked module has a name of its own (a URL with the number of the mock).
        "--experimental-test-module-mocks",
        // They load other files first, or lead to another file of a package.
        "--require",
        "--import",
        "--conditions",
        // They change what the program sees and prints.
        "--title",
        "--no-warnings",
    ];
    /// The flags of the native addons. The first can lead to another file, never to another unit of a file
    /// (`inv_f1_no_addons`); the second says what an exception of an addon does.
    const ADDONS: &[&str] = match cfg!(feature = "napi") {
        true => &["--no-addons", "--force-node-api-uncaught-exceptions-policy"],
        false => &[],
    };
    /// They run no file.
    const NO_FILE: &[&str] = &[
        "--eval",
        "--print",
        "--check",
        "--reprl",
        "--help",
        "--version",
    ];
    /// Flags of other programs.
    const OTHER: &[&str] = &["--bytecode", "--facts"];
    let mut seen = Vec::new();
    for args in [&["--help"][..], &["run", "--help"]] {
        let help = run(command(Path::new("."), args, &[])).stdout;
        for word in help.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
            let word = word.trim_end_matches('-');
            if word.starts_with("--") && word.len() > 2 && !OTHER.contains(&word) {
                let known = [KEY, NEUTRAL, ADDONS, NO_FILE]
                    .iter()
                    .any(|l| l.contains(&word));
                assert!(known, "{word}: is it in the key of the code cache?");
                seen.push(word.to_string());
            }
        }
    }
    for flag in [KEY, NEUTRAL, ADDONS, NO_FILE].concat() {
        assert!(seen.iter().any(|s| s == flag), "{flag} is no flag any more");
    }
}

/// F4: with `--lazy-files` the entry of a file is that of a run without it, byte by byte, and a run gets it
/// with the flag and without it. A file that is not stored still compiles its functions one by one.
#[test]
fn inv_f4_lazy_equal() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("f4");
    let body = "function f(a) { const g = () => a + N; return g(); }\n\
                function never() { return class { m() { return N; } }; }\nprint(f(1), String(never).length);\n";
    let folders = [d.text("whole"), d.text("lazy")];
    let mut n = 0;
    for (args, file, _) in FORMS.iter().filter(|(_, file, _)| *file != "t.mts") {
        n += 1;
        let text = body.replace('N', &(10 + n).to_string());
        d.write(
            file,
            if args.contains(&"--module") {
                text + "export {};\n"
            } else {
                text
            },
        );
        let mut args = args.to_vec();
        args.push(file);
        let mut lazy = args.clone();
        lazy.insert(usize::from(args[0] == "run"), "--lazy-files=force");
        let plain = run(command(&d.0, &args, &[]));
        assert_eq!(plain.code, Some(0), "{plain:?}");
        for (args, folder) in [(&args, &folders[0]), (&lazy, &folders[1])] {
            let out = d.run_env(args, &[("EP9_CODE_CACHE", folder)]).cold(1);
            assert_eq!(out.program(), plain.program(), "{args:?}");
        }
        for (args, folder) in [(&args, &folders[1]), (&lazy, &folders[0])] {
            let out = d.run_env(args, &[("EP9_CODE_CACHE", folder)]).warm(1);
            assert_eq!(out.program(), plain.program(), "{args:?}");
        }
        // Under the floor.
        let env = [
            ("EP9_CODE_CACHE", folders[1].as_str()),
            ("EP9_CODE_CACHE_MIN", "4096"),
        ];
        let out = d.run_env(&lazy, &env);
        assert_eq!(out.program(), plain.program());
        assert_eq!(
            (out.stat("cache-short"), out.stat("cache-store")),
            (1, 0),
            "{out:?}"
        );
    }
    let [whole, lazy] = folders.map(|f| files(Path::new(&f), "ep9cc"));
    assert_eq!((whole.len(), lazy.len()), (n, n));
    for (a, b) in whole.iter().zip(&lazy) {
        assert_eq!(a.file_name(), b.file_name());
        assert!(
            std::fs::read(a).expect("read") == std::fs::read(b).expect("read"),
            "{a:?}"
        );
    }
}

/// D2: an imported file changed: a hit for the file that imports it, a miss for the import.
#[test]
fn inv_d2_import_changed() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("d2");
    d.write("app.mjs", "import { b } from './b.mjs';\nprint(b);\n");
    d.write("b.mjs", "export const b = 1;\n");
    for args in [&["run", "app.mjs"][..], &["--module", "app.mjs"]] {
        d.write("b.mjs", "export const b = 1;\n");
        let out = d.run(args).ok("1\n");
        if args[0] == "run" {
            out.cold(2);
        } else {
            out.warm(2);
        }
        d.write("b.mjs", format!("export const b = '{}';\n", args.len()));
        let want = format!("{}\n", args.len());
        d.run(args).ok(&want).warm_or_cold(1, 1);
        d.run(args).ok(&want).warm(2);
    }
}

impl Out {
    /// Asserts `hit` files from the cache and `miss` compiled and stored ones.
    fn warm_or_cold(self, hit: u64, miss: u64) -> Out {
        if self.stat("cache-hit") == hit + miss {
            return self.warm(hit + miss);
        }
        self.counts(miss, hit, miss, miss, 0)
    }
}

/// D4: the current folder, the environment, the locale and the time zone are not in the key.
#[test]
fn inv_d4_environment() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("d4");
    d.write("a.js", "print(typeof new Date(0).toString());\n");
    d.write("other/x", "");
    let (file, cache) = (d.text("a.js"), d.text("cache"));
    d.run(&[&file]).ok("string\n").cold(1);
    for env in [
        ("LC_ALL", "tr_TR.UTF-8"),
        ("TZ", "Asia/Tokyo"),
        ("SOME_NEW_NAME", "1"),
    ] {
        for cwd in [d.0.clone(), d.path("other")] {
            let env = [("EP9_CODE_CACHE", cache.as_str()), env];
            let out = run(command(&cwd, &["--load-stats", &file], &env));
            out.ok("string\n").warm(1);
        }
    }
}

/// X7: no error of the folder is an error of the run: the same output and exit status, and no store.
#[test]
fn inv_x7_io_errors() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("x7");
    d.write("a.js", "print(1);\n");
    d.write("a.cjs", "print(1); require('./b.cjs');\n");
    d.write("b.cjs", "print(2);\n");
    // The folder is a file, or is below one.
    d.write("file", "x");
    for folder in ["file", "file/x"] {
        let folder = d.text(folder);
        let env = [("EP9_CODE_CACHE", folder.as_str())];
        for (args, want) in [(&["a.js"][..], "1\n"), (&["run", "a.cjs"], "1\n2\n")] {
            let out = run(command(&d.0, &with_stats(args), &env)).ok(want);
            // (Windows: a path below a file is one that is not there, so the first store finds out.)
            let failed = cfg!(windows) && out.find("cache-store-failed") == Some("1");
            assert!(failed || out.find("cache-off").is_some(), "{out:?}");
        }
    }
    assert_eq!(std::fs::read(d.path("file")).expect("read"), b"x");
    // A file stands where a folder of the store belongs.
    d.write("cache/cc1", "x");
    let out = d.run(&["run", "a.cjs"]).ok("1\n2\n");
    assert!(out.find("cache-off").is_some(), "{out:?}");
    std::fs::remove_file(d.path("cache/cc1")).expect("remove");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
        };
        // A folder that was filled, and is read-only now: hits, and no store.
        d.run(&["run", "a.cjs"]).ok("1\n2\n").cold(2);
        let mut dirs: Vec<PathBuf> = d.entries();
        let dirs_of = |p: &PathBuf| {
            p.ancestors()
                .skip(1)
                .take(3)
                .map(Path::to_path_buf)
                .collect()
        };
        dirs = dirs
            .iter()
            .flat_map(|p| -> Vec<PathBuf> { dirs_of(p) })
            .collect();
        dirs.push(d.path("cache"));
        for dir in &dirs {
            mode(dir, 0o500);
        }
        let can_write = std::fs::write(d.path("cache/probe"), "x").is_ok(); // (root)
        d.run(&["run", "a.cjs"]).ok("1\n2\n").warm(2);
        d.write("b.cjs", "print(3);\n");
        let out = d.run(&["run", "a.cjs"]).ok("1\n3\n");
        assert_eq!(out.stat("cache-hit"), 1, "{out:?}");
        if !can_write {
            assert_eq!(out.stat("cache-store"), 0, "{out:?}");
            assert_eq!(out.stat("cache-store-failed"), 1, "{out:?}");
        }
        // No right to read either.
        dirs.sort();
        dirs.dedup();
        for dir in dirs.iter().rev() {
            mode(dir, 0o000);
        }
        let out = d.run(&["run", "a.cjs"]).ok("1\n3\n");
        assert!(can_write || out.stat("compiles") == 2, "{out:?}");
        for dir in &dirs {
            mode(dir, 0o700);
        }
    }
}

// ---- who switches it on --------------------------------------------------------------------------

/// The first line of the list in `src/code_cache.rs` that says something wins, and with none of them no
/// folder is made.
#[test]
fn the_switches() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("switches");
    d.write("a.cjs", "print(1);\n");
    // The home of the user, for the default folder.
    let home = d.text("home");
    let home = [
        ("HOME", home.as_str()),
        ("XDG_CACHE_HOME", ""),
        ("LOCALAPPDATA", &home),
    ];
    let (one, two) = (d.text("one"), d.text("two"));
    let flag = format!("--code-cache={one}");
    let (ep9, node, off) = (
        "EP9_CODE_CACHE",
        "NODE_COMPILE_CACHE",
        "NODE_DISABLE_COMPILE_CACHE",
    );
    // The folder of the entries: "" for none.
    type Case<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)], &'a str);
    let cases: &[Case] = &[
        (&[], &[], ""),
        (&["--code-cache"], &[], "home"),
        (&["--code-cache", "--no-code-cache"], &[(ep9, &one)], ""),
        (&["--no-code-cache", "--code-cache=two"], &[], "two"),
        (&[&flag], &[(ep9, &two), (node, &two), (off, "1")], "one"),
        (&[&flag], &[(ep9, "off")], "one"),
        (&[], &[(ep9, "on")], "home"),
        (&[], &[(ep9, "1"), (node, &two)], "home"),
        (&[], &[(ep9, "off"), (node, &two)], ""),
        (&[], &[(ep9, "0"), (node, &two)], ""),
        (&[], &[(ep9, "OFF"), (node, &two)], ""),
        (&[], &[(ep9, "false")], ""),
        (&[], &[(ep9, "No")], ""),
        (&[], &[(ep9, "none")], ""),
        (&[], &[(ep9, "True")], "home"),
        (&[], &[(ep9, ""), (node, &two)], "two"),
        (&[], &[(ep9, "two"), (off, "1")], "two"),
        (&[], &[(node, "two")], "two"),
        (&[], &[(node, &two), (off, "1")], ""),
        (&[], &[(node, &two), (off, "")], ""),
        (&[], &[(node, "")], ""),
    ];
    for (flags, env, want) in cases {
        for form in ["run", "bare"] {
            for dir in ["home", "one", "two"] {
                let _ = std::fs::remove_dir_all(d.path(dir));
            }
            let mut args = flags.to_vec();
            if form == "run" {
                args.insert(0, "run");
            }
            args.push("a.cjs");
            let mut all = home.to_vec();
            all.extend(*env);
            let out = run(command(&d.0, &with_stats(&args), &all)).ok("1\n");
            // The env vars of node are for `ep9 run` only.
            let by_node = !flags.iter().any(|f| f.contains("code-cache"))
                && env.iter().all(|(k, v)| *k != ep9 || v.is_empty());
            let want = if form == "bare" && by_node { "" } else { want };
            // (No word is the name of a folder.)
            let made = std::fs::read_dir(&d.0).expect("the folder").count();
            let known = ["a.cjs", "home", "one", "two"].map(|name| d.path(name).exists());
            assert_eq!(
                made,
                known.into_iter().filter(|there| *there).count(),
                "{env:?}"
            );
            for dir in ["home", "one", "two"] {
                let entries = files(&d.path(dir), "ep9cc").len();
                let is = usize::from(dir == want);
                assert_eq!(entries, is, "{form} {flags:?} {env:?}: {dir}: {out:?}");
            }
            assert_eq!(
                out.find("cache-store").is_some(),
                !want.is_empty(),
                "{out:?}"
            );
        }
    }
    let out = run(command(&d.0, &["run", "--code-cache=", "a.cjs"], &[]));
    assert_eq!(out.code, Some(2), "{out:?}");
}

/// The floor of the store: a text under 1,024 bytes is not looked for and not stored.
#[test]
fn a_short_text_is_not_stored() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("floor");
    let text = |n: usize| {
        let head = "print(1);\n//";
        format!("{head}{}", "x".repeat(n - head.len()))
    };
    let cache = d.text("cache");
    for (n, stored) in [(1023, 0), (1024, 1)] {
        d.write("a.js", text(n));
        let mut c = command(
            &d.0,
            &["--load-stats", "a.js"],
            &[("EP9_CODE_CACHE", &cache)],
        );
        c.env_remove("EP9_CODE_CACHE_MIN");
        let out = run(c).ok("1\n");
        assert_eq!(out.stat("cache-store"), stored, "{n}: {out:?}");
        assert_eq!(out.stat("cache-short"), 1 - stored, "{n}: {out:?}");
    }
}

/// `node:module`: the results of node 24.22.1 (`EP9_NODE` = its binary checks the texts below against it).
#[test]
fn the_functions_of_node() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("node-api");
    // The folder of the entries has another name in each engine: only its place is printed.
    d.write(
        "a.cjs",
        "const m = require('node:module'), fs = require('node:fs'), path = require('node:path');\n\
         const say = globalThis.print ?? console.log;\n\
         const show = (r) => say(r.status, r.message, r.directory && path.relative(__dirname, r.directory).split(path.sep)[0]);\n\
         const bad = (f) => { try { f(); say('no error'); } catch (e) { say(e.name, e.code, e.message); } };\n\
         say(m.getCompileCacheDir(), m.flushCompileCache(), m.enableCompileCache.length, m.flushCompileCache.length);\n\
         bad(() => m.enableCompileCache(5));\n\
         bad(() => m.enableCompileCache(null));\n\
         bad(() => m.enableCompileCache({ directory: 5 }));\n\
         bad(() => m.flushCompileCache(1));\n\
         process.env.NODE_DISABLE_COMPILE_CACHE = '';\n\
         show(m.enableCompileCache('x'));\n\
         delete process.env.NODE_DISABLE_COMPILE_CACHE;\n\
         fs.writeFileSync('file', '');\n\
         show(m.enableCompileCache('file'));\n\
         show(m.enableCompileCache('file/x'));\n\
         say(m.getCompileCacheDir());\n\
         show(m.enableCompileCache({ directory: 'y/../x', portable: true }));\n\
         say(path.dirname(m.getCompileCacheDir()).startsWith(path.join(__dirname, 'x')), fs.existsSync(m.getCompileCacheDir()));\n\
         show(m.enableCompileCache('z'));\n\
         say(m.enableCompileCache().directory === m.getCompileCacheDir(), fs.existsSync('z'));\n\
         require('./b.cjs');\n\
         const count = () => fs.readdirSync(m.getCompileCacheDir(), { recursive: true }).length > 0;\n\
         m.flushCompileCache(true);\n\
         say(count(), m.flushCompileCache(false));\n\
         const names = (f) => Object.getOwnPropertyNames(f).sort().join();\n\
         say(names(m.enableCompileCache), names(m.flushCompileCache), names(m.getCompileCacheDir));\n\
         bad(() => new m.flushCompileCache());\n",
    );
    d.write(
        "b.cjs",
        format!(
            "module.exports = 1;\n{}",
            "function f(a) { return a + 1; }\n".repeat(200)
        ),
    );
    let not_a_directory = if cfg!(windows) {
        "MSG"
    } else {
        "not a directory"
    };
    let want = format!(
        "undefined undefined 1 0\n\
         TypeError ERR_INVALID_ARG_TYPE cacheDir should be a string\n\
         TypeError ERR_INVALID_ARG_TYPE cacheDir should be a string\n\
         TypeError ERR_INVALID_ARG_TYPE cacheDir should be a string\n\
         TypeError ERR_INVALID_ARG_TYPE keepDeserializedCache should be a boolean\n\
         3 Disabled by NODE_DISABLE_COMPILE_CACHE undefined\n\
         0 Cannot create cache directory: {not_a_directory} undefined\n\
         0 Cannot create cache directory: {not_a_directory} undefined\n\
         undefined\n\
         1 undefined x\n\
         true true\n\
         2 undefined x\n\
         true false\n\
         true undefined\n\
         length,name,prototype length,name length,name,prototype\n\
         TypeError undefined m.flushCompileCache is not a constructor\n"
    );
    let same = |out: Out| {
        let mut text = out.stdout.clone();
        if cfg!(windows) {
            // (The error of the system has another text there.)
            let lines = text.lines().map(|l| match l.split_once("directory: ") {
                Some((head, _)) => format!("{head}directory: MSG undefined\n"),
                None => format!("{l}\n"),
            });
            text = lines.collect();
        }
        assert_eq!((out.code, text), (Some(0), want.clone()), "{out:?}");
    };
    same(run(command(&d.0, &["run", "a.cjs"], &[])));
    let entries = files(&d.path("x"), "ep9cc");
    assert_eq!(
        entries.len(),
        1,
        "b.cjs: a.cjs was compiled before the call"
    );
    if let Some(node) = std::env::var_os("EP9_NODE") {
        std::fs::remove_dir_all(d.path("x")).expect("remove");
        let mut c = Command::new(node);
        c.arg("a.cjs").current_dir(&d.0);
        for name in ["NODE_COMPILE_CACHE", "NODE_DISABLE_COMPILE_CACHE"] {
            c.env_remove(name);
        }
        c.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        same(run(c));
    }
    // A flag that says no is stronger than the program, and the environment of node switches it on.
    let ask = "import { enableCompileCache as on, getCompileCacheDir as dir } from 'node:module';\n\
               print(typeof dir(), on('x').status);\n";
    d.write("ask.mjs", ask);
    for (args, env, want) in [
        (
            &["run", "--no-code-cache", "ask.mjs"][..],
            &[][..],
            "undefined 3\n",
        ),
        (
            &["run", "ask.mjs"],
            &[("EP9_CODE_CACHE", "off")],
            "undefined 3\n",
        ),
        (
            &["run", "ask.mjs"],
            &[("NODE_COMPILE_CACHE", "y")],
            "string 2\n",
        ),
        (&["run", "--code-cache=y", "ask.mjs"], &[], "string 2\n"),
        (
            &["run", "ask.mjs"],
            &[("NODE_DISABLE_COMPILE_CACHE", "1")],
            "undefined 3\n",
        ),
    ] {
        run(command(&d.0, args, env)).ok(want);
    }
}

// ---- files, formats and hooks --------------------------------------------------------------------

/// The second run of a program of many formats compiles nothing.
#[test]
fn each_format_has_its_entry() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("formats");
    d.write(
        "main.js",
        "import a from './a.cjs';\nimport { b } from './b.js';\nimport { c } from './c.mts';\n\
         import d from './d.cts';\nimport { e } from './e.ts';\nimport f from './f.ts';\nimport { b as b2 } from './b.js?x';\n\
         print(a, b, c, d.d, e, f.f, String(b2) === String(b), b2 === b);\n",
    );
    d.write("a.cjs", "module.exports = require('./a2.js') + 1;\n");
    d.write("a2.js", "module.exports = 1;\n");
    // node's syntax detection: an ES module.
    d.write("b.js", "export const b = {};\nb.toString = () => 'b';\n");
    d.write("c.mts", "enum C { X = 3 }\nexport const c: number = C.X;\n");
    d.write(
        "d.cts",
        "class D { constructor(public d: number) {} }\nmodule.exports = new D(4);\n",
    );
    d.write("e.ts", "type T = 5;\nexport const e: T = 5;\n");
    d.write(
        "f.ts",
        "const f: string = 'é😀';\nmodule.exports = { f } as { f: string };\n",
    );
    let want = "2 b 3 4 5 é😀 true false\n";
    let out = d.run(&["run", "main.js"]).ok(want);
    let stored = out.stat("cache-store");
    assert_eq!(stored, 8, "{out:?}");
    let out = d.run(&["run", "main.js"]).ok(want);
    assert_eq!(
        (out.stat("compiles"), out.stat("cache-miss")),
        (0, 0),
        "{out:?}"
    );
    assert_eq!(out.stat("cache-store"), 0, "{out:?}");
    // The flags of the tsconfig.json are in the key.
    d.write(
        "tsconfig.json",
        "{ \"compilerOptions\": { \"useDefineForClassFields\": false } }",
    );
    let out = d.run(&["run", "main.js"]).ok(want);
    assert_eq!(out.stat("cache-store"), 4, "the TypeScript files: {out:?}");
}

/// The text of a stack and of `toString` is right for a unit from the cache, also for TypeScript.
#[test]
fn a_unit_from_the_cache_has_its_text() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("text");
    d.write(
        "a.mts",
        "function f<T>(a: T): T { return a; }\nprint(String(f));\nconst g = (x: any) => x.y.z;\ntry { g({}); } catch (e: any) { print(e.stack.split('\\n').slice(0, 3).join('|')); }\n",
    );
    d.write("b.cjs", "print(String(function  f ( ) { }));\nprint(new Error('x').stack.split('\\n')[1].trim());\n");
    for file in ["a.mts", "b.cjs"] {
        let plain = run(command(&d.0, &["run", file], &[]));
        assert_eq!(plain.code, Some(0), "{plain:?}");
        for round in 0..2 {
            let out = d.run(&["run", file]);
            assert_eq!(out.program(), plain.program(), "round {round}");
            assert_eq!(out.stat("cache-hit"), round, "{out:?}");
        }
    }
}

/// A hook that changes the text of a file: the entry is that of the text that it gave, so a run without
/// the hook does not get it, and the other way round.
#[test]
fn the_text_of_a_hook_has_its_own_entry() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("hooks");
    d.write("b.mjs", "export default 'plain';\n");
    d.write("c.cjs", "module.exports = 'plain';\n");
    d.write(
        "app.mjs",
        "import b from './b.mjs';\nimport c from './c.cjs';\nprint(b, c);\n",
    );
    d.write(
        "hooked.mjs",
        "import { registerHooks } from 'node:module';\n\
         registerHooks({ load(url, context, next) {\n\
           const r = next(url, context);\n\
           return { ...r, source: String(r.source).replace('plain', 'hooked') };\n\
         } });\n\
         await import('./app.mjs');\n",
    );
    for _ in 0..2 {
        d.run(&["run", "app.mjs"]).ok("plain plain\n");
        d.run(&["run", "hooked.mjs"]).ok("hooked hooked\n");
    }
    let out = d.run(&["run", "app.mjs"]).ok("plain plain\n");
    assert_eq!(out.stat("compiles"), 0, "{out:?}");
    let out = d.run(&["run", "hooked.mjs"]).ok("hooked hooked\n");
    assert_eq!(out.stat("cache-store"), 0, "{out:?}");
}

/// A file that does not compile: the same error with the cache, each time; no entry.
#[test]
fn an_error_is_not_stored() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("errors");
    for (file, text) in [
        ("a.js", "let a = ;\n"),
        ("b.mjs", "export let b; let b;\n"),
        ("c.cjs", "return (;\n"),
        ("d.js", "import x from 'y'; foo bar\n"),
        ("e.mts", "let e: = 1;\n"),
    ] {
        d.write(file, text);
        let plain = run(command(&d.0, &["run", file], &[]));
        assert_eq!(plain.code, Some(1), "{plain:?}");
        for _ in 0..2 {
            assert_eq!(d.run(&["run", file]).program(), plain.program());
        }
    }
    assert!(d.entries().is_empty());
}

/// Every program of `tests/e2e` and of the runtime's `tests/e2e`: the same exit status and stdout with
/// no cache, with an empty one and with a full one.
#[test]
fn the_e2e_programs_run_the_same_from_the_cache() {
    if !has_cache() {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut programs = Vec::new();
    for (dir, args) in [("tests/e2e", &[][..]), ("../ep9_rt/tests/e2e", &["run"])] {
        for file in files(&root.join(dir), "") {
            let is = |e| file.extension().is_some_and(|x| x == e);
            // (Not the files that the programs of the runtime load.)
            let program = file.with_extension("out").exists() || args.is_empty();
            if program && (is("js") || is("mjs") || is("cjs")) {
                programs.push((args, file));
            }
        }
    }
    assert!(programs.len() >= 500, "{} programs", programs.len());
    let d = Dir::new("e2e");
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let hits = AtomicUsize::new(0);
    let work = || {
        while let Some((args, file)) = programs.get(next.fetch_add(1, Ordering::Relaxed)) {
            let cwd = file.parent().expect("a folder");
            let file = file.display().to_string();
            let mut args = args.to_vec();
            args.push(&file);
            let plain = run(command(cwd, &args, &[]));
            let cache = d.text("cache");
            let env = [("EP9_CODE_CACHE", cache.as_str())];
            for round in ["cold", "warm"] {
                let out = run(command(cwd, &with_stats(&args), &env));
                if (out.code, &out.stdout) != (plain.code, &plain.stdout) {
                    let text = format!("{file}: {round}\n--- plain\n{plain:?}\n--- cache\n{out:?}");
                    failures.lock().expect("lock").push(text);
                } else if round == "warm" && out.stat("cache-hit") > 0 {
                    hits.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    };
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(2, |n| n.get().min(8)) {
            s.spawn(work);
        }
    });
    let failures = failures.into_inner().expect("lock");
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    let hits = hits.into_inner();
    println!("{hits} of {} programs ran from the cache", programs.len());
    assert!(hits >= programs.len() * 9 / 10, "{hits} programs");
}

// ---- damage and bad authors ----------------------------------------------------------------------

/// A damaged entry, and the entry of another program under the name of this one, never run: the file is
/// compiled, and the entry is made again.
#[test]
fn a_changed_entry_does_not_run() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("damage");
    d.write("a.js", "print('this is program a');\n");
    d.write("b.js", "print('this is program b');\n");
    d.run(&["a.js"]).cold(1);
    let entry = d.entries().remove(0);
    d.run(&["b.js"]).cold(1);
    let other = d.entries().into_iter().find(|p| *p != entry);
    let other = std::fs::read(other.expect("the entry of b")).expect("read");
    let good = std::fs::read(&entry).expect("read");
    let flipped = |at: usize| {
        let mut bytes = good.clone();
        bytes[at] ^= 1;
        bytes
    };
    let changed = [
        ("key", other),
        ("length", good[..good.len() / 2].to_vec()),
        ("length", good[..10].to_vec()),
        ("length", Vec::new()),
        ("magic", flipped(0)),
        ("version", flipped(8)),
        ("decode", flipped(good.len() - 1)),
    ];
    let want = "this is program a\n";
    for (why, bytes) in changed {
        std::fs::write(&entry, bytes).expect("write");
        let out = d.run(&["a.js"]).ok(want).counts(1, 0, 1, 1, 1);
        assert_eq!(out.stat(&format!("cache-drop-{why}")), 1, "{out:?}");
        assert_eq!(std::fs::read(&entry).expect("read"), good, "made again");
        d.run(&["a.js"]).ok(want).warm(1);
    }
}

/// Unix: a folder that others can write, or a link in its place, is not used; the entry of a folder that
/// was right at the start, but which others can write, is not read.
#[cfg(unix)]
#[test]
fn a_folder_that_others_can_write_is_not_used() {
    use std::os::unix::fs::PermissionsExt as _;
    if !has_cache() {
        return;
    }
    let d = Dir::new("others");
    d.write("a.js", "print(1);\n");
    d.run(&["a.js"]).ok("1\n").cold(1);
    let entry = d.entries().remove(0);
    let build = entry.ancestors().nth(2).expect("a folder").to_path_buf();
    let mode = |p: &Path| std::fs::metadata(p).expect("metadata").permissions().mode() & 0o7777;
    let set = |p: &Path, mode| {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).expect("chmod");
    };
    let (root, store) = (d.path("cache"), d.path("cache/cc1"));
    for dir in [
        &root,
        &store,
        &build,
        &entry.parent().expect("a folder").to_path_buf(),
    ] {
        assert_eq!(mode(dir), 0o700, "{}", dir.display());
    }
    for file in [&entry, &store.join("log")] {
        assert_eq!(mode(file), 0o600, "{}", file.display());
    }
    for (dir, bad) in [
        (&root, 0o777),
        (&root, 0o770),
        (&store, 0o1777),
        (&build, 0o720),
    ] {
        set(dir, bad);
        let out = d.run(&["a.js"]).ok("1\n");
        let why = out.find("cache-off").expect("off");
        assert!(why.ends_with("other users can write into it"), "{out:?}");
        set(dir, 0o700);
    }
    // As /tmp: nobody can move the folder of another user there.
    set(&root, 0o1777);
    d.run(&["a.js"]).ok("1\n").warm(1);
    set(&root, 0o755);
    d.run(&["a.js"]).ok("1\n").warm(1);
    set(&entry, 0o666);
    let out = d.run(&["a.js"]).ok("1\n").counts(1, 0, 1, 1, 0);
    drop(out);
    assert_eq!(mode(&entry), 0o600, "a new file took its place");
    // A link in the place of the store.
    std::fs::rename(&store, d.path("moved")).expect("rename");
    std::os::unix::fs::symlink(d.path("moved"), &store).expect("symlink");
    let out = d.run(&["a.js"]).ok("1\n");
    let why = out.find("cache-off").expect("off");
    assert!(why.ends_with("not a directory"), "{out:?}");
    // node's function says why.
    d.write("b.mjs", "import { enableCompileCache as on } from 'node:module';\nprint(JSON.stringify(on('cache')));\n");
    let out = run(command(&d.0, &["run", "b.mjs"], &[]));
    assert!(
        out.stdout
            .starts_with("{\"status\":0,\"message\":\"Cannot use cache directory: "),
        "{out:?}"
    );
}

/// macOS can mount a volume with its owners ignored: it says of each file there that it belongs to the user who asks. So
/// no folder of the cache is on such a volume, and no link to it.
#[cfg(target_os = "macos")]
#[test]
fn a_volume_that_ignores_owners_has_no_cache() {
    /// `hdiutil`, with a time limit; whether it did its work.
    fn image(args: &[&str]) -> bool {
        let mut c = Command::new("hdiutil");
        c.args(args).stdin(Stdio::null());
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        run(c).code == Some(0)
    }
    struct Volume(String);
    impl Drop for Volume {
        fn drop(&mut self) {
            // (Another program of the system can look at a new volume.)
            for _ in 0..20 {
                if image(&["detach", "-quiet", &self.0]) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            image(&["detach", "-quiet", "-force", &self.0]);
        }
    }
    if !has_cache() {
        return;
    }
    let d = Dir::new("volume");
    d.write("a.js", "print(1);\n");
    let file = d.text("image.dmg");
    let mount = |at: &str, owners: &str| {
        std::fs::create_dir_all(d.path(at)).expect("a folder");
        let at = d.text(at);
        let args = ["attach", "-quiet", "-nobrowse", "-owners", owners];
        let args = [&args[..], &["-mountpoint", &at, &file]].concat();
        image(&args).then_some(Volume(at))
    };
    let run_in = |cache: &str| {
        let cache = d.text(cache);
        let env = [("EP9_CODE_CACHE", cache.as_str())];
        run(command(&d.0, &with_stats(&["a.js"]), &env)).ok("1\n")
    };
    let why = |cache: &str, from: &str| {
        let out = run_in(cache);
        let want = format!("{}: its volume ignores the owners of files", d.text(from));
        assert_eq!(out.find("cache-off"), Some(want.as_str()), "{out:?}");
    };
    let made = image(&[
        "create", "-quiet", "-size", "16m", "-fs", "HFS+", "-volname", "ep9", &file,
    ]);
    let Some(volume) = made.then(|| mount("v", "off")).flatten() else {
        eprintln!("not tested: this machine does not mount a disk image");
        return;
    };
    // The root is there, or a link to a right one.
    std::fs::create_dir(d.path("v/cache")).expect("a folder");
    why("v/cache", "v/cache");
    assert!(files(&d.path("v/cache"), "").is_empty());
    std::fs::create_dir(d.path("right")).expect("a folder");
    std::os::unix::fs::symlink(d.path("right"), d.path("v/link")).expect("a link");
    let out = run_in("v/link");
    let off = out.find("cache-off").expect("off");
    assert!(off.ends_with("a link, and its volume ignores the owners of files"));
    // node's function says it too.
    d.write("b.mjs", "import { enableCompileCache as on } from 'node:module';\nconst r = on('v/cache');\nprint(r.status, r.message);\n");
    let out = run(command(&d.0, &["run", "b.mjs"], &[]));
    let start = "0 Cannot use cache directory: ";
    assert!(out.stdout.starts_with(start), "{out:?}");
    drop(volume);
    // The folder in the root.
    let volume = mount("root/cc1", "off").expect("mounted a second time");
    why("root", "root/cc1");
    drop(volume);
    // The same volume with its owners.
    let volume = mount("v", "on").expect("mounted a third time");
    run_in("v/cache").cold(1);
    run_in("v/cache").warm(1);
    drop(volume);
}

// ---- several processes ---------------------------------------------------------------------------

/// Many processes with one empty folder at the same time: each output is right, no temp file is left,
/// and the next run finds every file.
#[test]
fn many_processes_fill_one_folder() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("processes");
    let mut main = String::new();
    for i in 0..40 {
        main += &format!("import {{ v as v{i} }} from './m{i}.mjs';\n");
        let text = format!("export const v = {i};\n{}", a1::program(i, 3000));
        d.write(&format!("m{i}.mjs"), text);
    }
    let sum: Vec<String> = (0..40).map(|i| format!("v{i}")).collect();
    d.write("main.mjs", format!("{main}print({});\n", sum.join(" + ")));
    for _ in 0..3 {
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let out = d.run(&["run", "main.mjs"]).ok("780\n");
                    assert_eq!(out.find("cache-store-failed"), None, "{out:?}");
                    assert_eq!(out.stat("cache-drop"), 0, "{out:?}");
                });
            }
        });
        assert_eq!(d.entries().len(), 41);
        assert!(files(&d.path("cache"), "tmp").is_empty());
        d.run(&["run", "main.mjs"]).ok("780\n").warm(41);
        std::fs::remove_dir_all(d.path("cache")).expect("remove");
    }
}

/// A program that a signal ends (a server) leaves its entries too, without a call.
#[test]
fn a_run_that_never_ends_stores_its_entries() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("server");
    d.write("a.mjs", "import './b.mjs';\nsetInterval(() => {}, 1000);\n");
    d.write("b.mjs", "export {};\n");
    let cache = d.text("cache");
    let env = [("EP9_CODE_CACHE", cache.as_str())];
    let mut child = command(&d.0, &["run", "a.mjs"], &env)
        .spawn()
        .expect("starts");
    let start = Instant::now();
    while (d.entries().len() < 2 || !d.path("cache/cc1/log").exists()) && start.elapsed() < LIFE {
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(d.entries().len(), 2);
}

/// The log of the folder gets the bytes of each entry of such a program, also of those that it loads late.
#[test]
fn a_run_that_never_ends_logs_its_entries() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("server-log");
    d.write(
        "a.cjs",
        "require('./b.cjs');\nsetTimeout(() => require('./c.cjs'), 200);\nsetInterval(() => {}, 1000);\n",
    );
    for name in ["b.cjs", "c.cjs"] {
        d.write(name, format!("// {name}\n{}", a1::program(5, 9000)));
    }
    let cache = d.text("cache");
    let env = [("EP9_CODE_CACHE", cache.as_str())];
    let mut child = command(&d.0, &["run", "a.cjs"], &env)
        .spawn()
        .expect("starts");
    let logged = || -> u64 {
        let log = std::fs::read(d.path("cache/cc1/log")).unwrap_or_default();
        let word = |r: &[u8; 16]| u64::from_le_bytes(r[8..].try_into().expect("8 bytes"));
        log.as_chunks().0.iter().map(word).sum()
    };
    let written = || -> u64 {
        let len = |p: &PathBuf| std::fs::metadata(p).map_or(0, |m| m.len());
        let sizes = d.entries().into_iter();
        sizes.map(|p| len(&p).next_multiple_of(4096)).sum()
    };
    let start = Instant::now();
    while (d.entries().len() < 3 || logged() != written()) && start.elapsed() < LIFE {
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!((d.entries().len(), logged()), (3, written()));
}

/// Unix: the folder of a program that runs for long is cleaned away, and somebody makes it again with a link to a file
/// that holds a right entry: of another program, under the key of this one. The program does not run it, and writes
/// nothing into the files behind the links.
#[cfg(unix)]
#[test]
fn a_folder_that_is_made_again_while_the_program_runs() {
    use std::os::unix::fs::symlink;
    if !has_cache() {
        return;
    }
    let d = Dir::new("made-again");
    d.write("b.cjs", "print('this is b');\n");
    d.write("a.cjs", "const fs = require('fs');\nprint('ready');\nconst t = setInterval(() => {\n  if (!fs.existsSync(__dirname + '/go')) return;\n  clearInterval(t);\n  require('./b.cjs');\n  setTimeout(() => {}, 1200);\n}, 5);\n");
    // (The entry of b.cjs itself: a run that reads it compiles no b.cjs.)
    let other = d.text("other");
    let env = [("EP9_CODE_CACHE", other.as_str())];
    run(command(&d.0, &["run", "b.cjs"], &env)).ok("this is b\n");
    let entry = files(&d.path("other"), "ep9cc").remove(0);
    let upload = d.path("upload.bin");
    std::fs::copy(&entry, &upload).expect("copy");
    d.write("notes.txt", "notes");

    let cache = d.text("cache");
    let env = [("EP9_CODE_CACHE", cache.as_str())];
    let child = command(&d.0, &with_stats(&["run", "a.cjs"]), &env);
    std::thread::scope(|s| {
        let out = s.spawn(move || run(child));
        let start = Instant::now();
        while !d.path("cache/cc1/log").exists() && start.elapsed() < LIFE {
            std::thread::sleep(Duration::from_millis(5));
        }
        // (The sweep of a new folder can still make a file in it.)
        while std::fs::remove_dir_all(d.path("cache")).is_err() {
            assert!(start.elapsed() < LIFE);
        }
        let inside = entry.strip_prefix(d.path("other")).expect("below it");
        let link = d.path("cache").join(inside);
        std::fs::create_dir_all(link.parent().expect("a folder")).expect("make");
        symlink(&upload, &link).expect("symlink");
        symlink(d.path("notes.txt"), d.path("cache/cc1/log")).expect("symlink");
        d.write("go", "");
        let out = out.join().expect("the run").ok("ready\nthis is b\n");
        assert_eq!(
            (out.stat("cache-hit"), out.stat("compiles")),
            (0, 2),
            "{out:?}"
        );
        // The folder is one of this user here, so the store took it: with files of its own in the place of the links.
        assert_eq!(out.stat("cache-store"), 2, "{out:?}");
        for name in [link, d.path("cache/cc1/log")] {
            assert!(std::fs::symlink_metadata(name).expect("there").is_file());
        }
    });
    assert_eq!(std::fs::read(d.path("notes.txt")).expect("read"), b"notes");
}

/// The sweep of the folder is on another thread, and a run waits a short time for it at its end: a sweep that has
/// not enough time does a part, and the next runs that store go on.
#[test]
fn short_runs_end_a_sweep() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("sweep");
    d.write("a.js", "print(1);\n");
    d.run(&["a.js"]).ok("1\n").cold(1);
    let build = d.entries().remove(0);
    let build = build.ancestors().nth(2).expect("a folder");
    let hours = SystemTime::now() - Duration::from_secs(3 * 3600);
    let write = |path: &Path| {
        std::fs::write(path, "x").expect("a file");
        let file = std::fs::File::options().write(true).open(path);
        file.expect("open").set_modified(hours).expect("its time");
    };
    for part in 0..64 {
        let part = build.join(format!("{part:02x}"));
        std::fs::create_dir_all(&part).expect("a folder");
        for i in 0..32 {
            write(&part.join(format!("{i}.ep9cc")));
        }
    }
    let old = build.join("00").join("old.1.2.tmp");
    write(&old);
    let log = d.path("cache/cc1/log");
    let (mut runs, mut slow) = (0, 0);
    while old.exists() {
        // The time of the last sweep is long ago.
        std::fs::write(&log, [0; 16]).expect("the log");
        runs += 1;
        d.write("b.js", format!("print({runs});\n"));
        let args: &[&str] = if runs % 2 == 0 {
            &["b.js"]
        } else {
            &["run", "b.js"]
        };
        d.run(args).ok(&format!("{runs}\n")).cold(1);
        assert!(!d.path("cache/cc1/lock").exists(), "run {runs}");
        // (A disk that stands still for 50 ms: the end of the process cut the sweep off.)
        let len = std::fs::metadata(&log).expect("the log").len();
        assert!(len == 16 || len == 32, "{len}");
        slow += u32::from(len == 32);
        assert!(runs < 300, "{slow} of {runs} runs were cut off");
    }
}

/// Fills the folder of `d` with old entries of 750 MiB; the limit is 512 MiB. Gives the log that says so.
fn over_its_limit(d: &Dir) -> Vec<u8> {
    let build = d.entries().remove(0);
    let build = build.ancestors().nth(2).expect("a folder");
    let hours = SystemTime::now() - Duration::from_secs(3 * 3600);
    // 750 MiB by their length: nobody writes them.
    for i in 0..1500 {
        let part = build.join(format!("{:02x}", i % 256));
        std::fs::create_dir_all(&part).expect("a folder");
        let file = std::fs::File::create(part.join(format!("{i}.ep9cc"))).expect("a file");
        file.set_len(512 << 10).expect("its length");
        // (Also the time of the last use: a fresh entry stays.)
        let times = std::fs::FileTimes::new().set_accessed(hours);
        file.set_times(times.set_modified(hours)).expect("its time");
    }
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let mut record = now.expect("a time").as_secs().to_le_bytes().to_vec();
    record.extend((750u64 << 20).to_le_bytes());
    record
}

/// The bytes of the entries of `d`.
fn size(d: &Dir) -> u64 {
    let len = |path: &PathBuf| std::fs::metadata(path).map_or(0, |md| md.len());
    d.entries().iter().map(len).sum()
}

/// A folder that is far over its limit comes under it in a few short runs: each one takes its part away, and none
/// leaves a lock that keeps the next one from it.
#[test]
fn a_folder_over_its_limit_comes_under_it() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("limit");
    d.write("a.js", "print(1);\n");
    d.run(&["a.js"]).ok("1\n").cold(1);
    d.write("cache/cc1/log", over_its_limit(&d));
    let mut runs = 0;
    while size(&d) > 512 << 20 {
        runs += 1;
        assert!(runs <= 40, "{} bytes after 40 runs", size(&d));
        d.write("b.js", format!("print('run', {runs});\n"));
        let out = d.run(&["b.js"]);
        out.ok(&format!("run {runs}\n")).cold(1);
        assert!(!d.path("cache/cc1/lock").exists(), "run {runs}");
    }
    println!("{runs} runs");
}

/// The end of a worker is not the end of the program: a sweep that comes later has no limit, and does all of its work
/// at once.
#[test]
fn a_worker_that_ends_does_not_end_the_cache() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("worker");
    d.write("w.cjs", "exports.w = 1;\n");
    d.write("b.cjs", "exports.b = 1;\n");
    d.write(
        "a.cjs",
        "const fs = require('node:fs');
const { Worker } = require('node:worker_threads');
const log = 'cache/cc1/log';
// (The first number of a record is its time, the second one the bytes.)
const bytes = (record) => new DataView(record.buffer, record.byteOffset).getUint32(8, true);
const swept = (full) => {
  const now = fs.readFileSync(log);
  return now.length >= 16 && bytes(now) < bytes(full);
};
// (Later than the time that the end of a program gives a sweep.)
new Worker('./w.cjs').on('exit', () => setTimeout(() => {
  if (!fs.existsSync('full')) return print('no log');
  const full = fs.readFileSync('full');
  fs.writeFileSync(log, full);
  require('./b.cjs');
  const start = Date.now();
  const timer = setInterval(() => {
    if (!swept(full) && Date.now() - start < 60000) return;
    clearInterval(timer);
    print(swept(full) ? 'swept' : 'no sweep');
  }, 50);
}, 300));\n",
    );
    d.run(&["run", "a.cjs"])
        .ok("no log\n")
        .counts(1, 0, 2, 2, 0);
    d.write("full", over_its_limit(&d));
    // The worker has a new file, so there is something to wait for at its end.
    d.write("w.cjs", "exports.w = 2;\n");
    // (The compiles are those of the main thread.)
    d.run(&["run", "a.cjs"]).ok("swept\n").counts(1, 1, 2, 2, 0);
    // To 3/4 of the limit. (One with a limit takes 8 files away.)
    assert!(size(&d) < 400 << 20, "{} bytes are left", size(&d));
    assert!(!d.path("cache/cc1/lock").exists());
}

/// A child process and the realms of one program share the entries; a file that is loaded twice in a run
/// is stored once.
#[test]
fn a_file_is_stored_once_in_a_run() {
    if !has_cache() {
        return;
    }
    let d = Dir::new("once");
    d.write("a.cjs", "let n = 0;\nfor (let i = 0; i < 4; i++) { delete require.cache[require.resolve('./b.cjs')]; n += require('./b.cjs'); }\nprint(n);\n");
    d.write("b.cjs", "module.exports = 1;\n");
    let out = d.run(&["run", "a.cjs"]).ok("4\n");
    assert_eq!(out.stat("cache-store"), 2, "{out:?}");
    let out = d.run(&["run", "a.cjs"]).ok("4\n");
    assert_eq!(
        (out.stat("compiles"), out.stat("cache-store")),
        (0, 0),
        "{out:?}"
    );
}

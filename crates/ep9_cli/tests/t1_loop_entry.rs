//! The entry at a loop header of T1 code (`ep9_tier` `tests/t1_loop_entry.rs`) in the programs of `ep9 run`: async
//! functions, modules, `eval`, stacks, workers. T1 prints what T0 prints. A build with no optimization runs the match
//! loop, whose loops stay in T0, so only a release build counts the entries.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Each program: the file name, the text, and the entries that the sampled tier has at least. (A resume starts in the
/// code, so an async function needs one for its first long loop only.)
const PROGRAMS: &[(&str, &str, u64)] = &[
    (
        "top.mjs",
        "let s = 0; for (let i = 0; i < 60000; i++) { s = (s + i * 3) | 0; } console.log(s);
         const w = await new Promise((r) => setTimeout(r, 1, 5));
         for (let i = 0; i < 60000; i++) { s = (s ^ i) + w | 0; } console.log(s);",
        1,
    ),
    (
        "async.mjs",
        "async function f(n) { let s = 0; for (let i = 0; i < n; i++) { s = (s + i) | 0; if (i % 25000 === 24999) s += await i; } return s; }
         async function* g(n) { for (let i = 0; i < n; i++) { if (i % 30000 === 29999) yield i; } }
         console.log(await f(90000), await f(5)); let out = ''; for await (const v of g(90000)) out += v + ','; console.log(out);",
        2,
    ),
    (
        "eval.cjs",
        "function f(n) { var a = 1; eval('var b = 2'); let s = 0; for (let i = 0; i < n; i++) { s = (s + a + b) | 0; } return s; }
         const g = new Function('n', 'let s = 0; for (let i = 0; i < n; i++) s = (s + i) | 0; return s;');
         function h(n, o) { let s = 0; with (o) { for (let i = 0; i < n; i++) { s = (s + p) | 0; } } return s; }
         console.log(f(45000), g(45000), h(45000, { p: 2 }));",
        1,
    ),
    (
        "stack.cjs",
        "function bad(i) {
           if (i === 44000) throw new Error('at ' + i);
           return i;
         }
         function f(n) {
           let s = 0;
           for (let i = 0; i < n; i++) {
             s = (s +
               bad(i)) | 0;
           }
           return s;
         }
         try { f(60000); } catch (e) { console.log(e.stack.split('\\n').slice(0, 3).join('|').replaceAll(__dirname, '')); }
         function g(n) { for (let i = 0; ; i++) { if (i === n) return new Error('here').stack; } }
         console.log(g(44000).split('\\n').slice(0, 2).join('|').replaceAll(__dirname, ''));",
        1,
    ),
    (
        "worker.mjs",
        "import { Worker, isMainThread, parentPort } from 'node:worker_threads';
         if (isMainThread) {
           const w = new Worker(new URL(import.meta.url));
           w.on('message', (m) => { console.log(m); w.terminate().then((c) => console.log('ended', c)); });
         } else {
           let s = 0; for (let i = 0; i < 60000; i++) s = (s + i) | 0;
           parentPort.postMessage(s);
           for (let i = 0; ; i++) s = (s ^ i) | 0;
         }",
        1,
    ),
];

/// The output of `ep9 run flags file`: stdout, stderr. Fails after 60 s.
fn run(flags: &[&str], file: &PathBuf) -> (String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .arg("run")
        .args(flags)
        .arg(file)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("ep9 runs");
    let until = Instant::now() + Duration::from_secs(60);
    while child.try_wait().expect("a state").is_none() {
        if Instant::now() > until {
            let _ = child.kill();
            panic!("{flags:?} {}: no end after 60 s", file.display());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let out = child.wait_with_output().expect("the output");
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert!(
        out.status.success(),
        "{flags:?} {}: {stderr}",
        file.display()
    );
    (stdout, stderr)
}

#[test]
fn programs_whose_loops_go_over_print_what_t0_prints() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("t1_loop_entry");
    std::fs::create_dir_all(&dir).expect("a folder");
    for &(name, src, least) in PROGRAMS {
        let file = dir.join(name);
        std::fs::write(&file, src).expect("a file");
        let (want, _) = run(&[], &file);
        assert!(!want.is_empty(), "{name} prints");
        for tier in ["--tier=baseline", "--force-tier=baseline"] {
            let (got, report) = run(&[tier, "--tier-report"], &file);
            assert_eq!(got, want, "{name} {tier}");
            let line = report.lines().find(|l| l.contains("t1 loops="));
            let n = line.and_then(|l| l.rsplit('=').next()?.parse::<u64>().ok());
            let n = n.unwrap_or_else(|| panic!("no count of the entries in {report}"));
            if !cfg!(debug_assertions) && tier == "--tier=baseline" {
                assert!(n >= least, "{name}: {n} entries");
            }
        }
    }
}

//! The A1 S0 probe (docs/plan/notes/a1-design.md section 7.1 and step S0): the time of each
//! load phase of a file, so the G13 levers are chosen from numbers, not guesses.
//!
//! ```text
//! cargo run --release -p ep9_unit --example a1_probe -- [--runs N] <file.js> [...]
//!
//! each file, as `ep9 <file>` compiles it (a sloppy script, default options):
//!   compile   ep9_frontend::compile: parse, semantic, BytecodeGen, verify       (path A)
//!   to_bytes  cache::stored_unit_bytes: the unit with no source, as an entry holds it
//!   key       the key of the text (SHA-256 of the text, then of the key text)
//!   content   ep9_bytecode::compute_content_hash over the unit bytes
//!   decode    ep9_bytecode::decode_unit: layout, content hash, structure
//!   verify    ep9_bytecode::verify of the decoded unit, the text attached
//!   file      std::fs::read of the entry file (the OS file cache is warm)
//!   read      cache::read_entry: steps 1-7 (peek, decode, the checks, verify)    (path B)
//! pass 1: no isolate yet, so SHA-256 runs the scalar body (as `ep9` compiles today)
//! pass 2: after one Isolate::new_with, which sets the SHA-256 body of this host (ep9_vm
//!         set_arm_init; lever L-a): the same phases again
//! each phase: N runs (default 10), the min and the median in ms, MB/s of its input at the min
//! ```
//!
//! The last line of a pass is compile / (key + file + read): the load part of R. It is not R:
//! both paths of the G13 read also pay the process start, the isolate and the first run (D).
//! Only an example: no test runs it, no binary links it.

use std::time::{Duration, Instant};

use ep9_bytecode::sha256::body_is_set;
use ep9_bytecode::{ABI_VERSION, CompiledUnit, compute_content_hash, decode_unit, verify};
use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_unit::cache::{Key, Kind, Request, encode_entry, read_entry, stored_unit_bytes};
use ep9_vm::{ExecOptions, Isolate, IsolateConfig};

/// The build id of the probe's entries (any value: the probe writes and reads them).
const BUILD: [u8; 16] = *b"ep9-a1-s0-probe\0";

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut runs = 10usize;
    if args.first().is_some_and(|a| a == "--runs") {
        runs = args
            .get(1)
            .and_then(|n| n.parse().ok())
            .filter(|&n| n > 0)
            .unwrap_or_else(|| usage());
        args.drain(..2);
    }
    if args.is_empty() {
        usage();
    }
    let files: Vec<(String, String)> = args
        .iter()
        .map(|p| {
            let text = std::fs::read_to_string(p).unwrap_or_else(|e| {
                eprintln!("a1_probe: {p}: {e}");
                std::process::exit(1)
            });
            (p.clone(), text)
        })
        .collect();
    println!(
        "a1_probe: {} file(s), {runs} runs per phase, {} build",
        files.len(),
        if cfg!(debug_assertions) {
            "debug (not for numbers)"
        } else {
            "release"
        }
    );
    for pass in 1..=2 {
        if pass == 2 {
            let iso = Isolate::new_with(IsolateConfig::default(), ExecOptions::jitless());
            if let Err(e) = iso {
                eprintln!("a1_probe: no isolate: {e:?}");
                std::process::exit(1);
            }
        }
        let body = if body_is_set() {
            "the host pick"
        } else {
            "scalar"
        };
        println!();
        println!("pass {pass}: SHA-256 body {body}");
        for (path, text) in &files {
            probe(path, text, runs);
        }
    }
}

fn usage() -> ! {
    eprintln!("usage: a1_probe [--runs N] <file.js> [...]");
    std::process::exit(2)
}

/// The min and the median of `runs` timed calls of `f`.
fn time<T>(runs: usize, mut f: impl FnMut() -> T) -> (Duration, Duration, T) {
    let mut times = Vec::with_capacity(runs);
    let mut last = None;
    for _ in 0..runs {
        let start = Instant::now();
        let out = f();
        times.push(start.elapsed());
        last = Some(out);
    }
    times.sort();
    (times[0], times[runs / 2], last.expect("runs > 0"))
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn row(name: &str, min: Duration, median: Duration, bytes: usize) {
    let mbs = bytes as f64 / 1e6 / min.as_secs_f64().max(1e-9);
    println!(
        "  {name:<9} {:>10.3} {:>10.3} {mbs:>10.1}",
        ms(min),
        ms(median)
    );
}

fn probe(path: &str, text: &str, runs: usize) {
    let opts = || SourceOpts::script(Strictness::Sloppy);
    let (c_min, c_med, unit) = time(runs, || {
        ep9_frontend::compile(text, opts(), CompileOptions::default())
    });
    let unit = match unit {
        Ok(u) => u,
        Err(e) => {
            println!("  {path}: compile error: {e:?}");
            return;
        }
    };
    let (b_min, b_med, bytes) = time(runs, || stored_unit_bytes(&unit, &BUILD));
    let req = Request::js(Kind::Script, false, text).expect("a script request");
    let (k_min, k_med, key) = time(runs, || Key::new(&BUILD, ABI_VERSION, &req));
    let (h_min, h_med, _) = time(runs, || compute_content_hash(&bytes));
    let (d_min, d_med, _) = time(runs, || decode_unit(&bytes).expect("the unit decodes"));
    let mut times = Vec::with_capacity(runs);
    for _ in 0..runs {
        let mut u: CompiledUnit = decode_unit(&bytes).expect("the unit decodes");
        u.source = Some(text.to_owned());
        let start = Instant::now();
        let v = verify(u);
        times.push(start.elapsed());
        assert!(v.is_ok(), "the unit verifies");
    }
    times.sort();
    let (v_min, v_med) = (times[0], times[runs / 2]);
    let entry = encode_entry(&key, &bytes);
    let file = std::env::temp_dir().join(format!("ep9-a1-probe-{}.ep9cc", std::process::id()));
    // A new file only: in a shared temp dir a planted name (a link) is an error, never written
    // through.
    std::fs::File::create_new(&file)
        .and_then(|mut f| std::io::Write::write_all(&mut f, &entry))
        .expect("a new entry file is written");
    let (f_min, f_med, read) = time(runs, || std::fs::read(&file).expect("the entry file"));
    let _ = std::fs::remove_file(&file);
    assert!(read == entry);
    let (r_min, r_med, hit) = time(runs, || read_entry(&entry, &key, &BUILD, text));
    let hit = hit.expect("the entry reads back");
    let mut same = (*hit).clone();
    same.header.engine_build_id = unit.header.engine_build_id;
    assert!(same == *unit, "the hit is the compiled unit");

    println!(
        "  {path}: text {} B, unit {} B (no source), {} functions",
        text.len(),
        bytes.len(),
        unit.functions.len()
    );
    println!(
        "  {:<9} {:>10} {:>10} {:>10}",
        "phase", "min ms", "median ms", "MB/s"
    );
    row("compile", c_min, c_med, text.len());
    row("to_bytes", b_min, b_med, bytes.len());
    row("key", k_min, k_med, text.len());
    row("content", h_min, h_med, bytes.len());
    row("decode", d_min, d_med, bytes.len());
    row("verify", v_min, v_med, bytes.len());
    row("file", f_min, f_med, entry.len());
    row("read", r_min, r_med, entry.len());
    let load = k_min + f_min + r_min;
    println!(
        "  compile / (key + file + read) = {:.2} (min times; the load part of R only)",
        c_min.as_secs_f64() / load.as_secs_f64().max(1e-9)
    );
}

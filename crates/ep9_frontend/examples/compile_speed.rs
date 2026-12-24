//! What one eager compile costs, and what bytes it gives (the constant cost of code that really
//! gets compiled: JetStream `octane-code-load` compiles its jQuery and Closure texts in full).
//!
//! ```text
//! usage: compile_speed time  <rounds> <text>...   us per compile and per phase (medians)
//!        compile_speed alloc <text>...            allocations and bytes per compile
//!        compile_speed loop  <rounds> <text>...   only the compiles (for an instruction count)
//!        compile_speed hash  <pack> <threads>     one line per text and goal: the SHA-256 of the
//!                                                 serialized unit, or of the error text
//!        compile_speed verify <pack> <threads>    one line per text: the SHA-256 of what the
//!                                                 verifier says to 60 broken copies of its unit
//! text:  a file, or @classes, @small (made here: a class-heavy text, 5,000 small functions)
//! pack:  records "<bytes> <name>\n<text>\n"
//! ```
//!
//! The phases are differences of public entries, so the library has no timer in it:
//!
//! | Phase | How |
//! |---|---|
//! | front | `check_early_errors`: pre-scan, parse, depth pass, semantic pass |
//! | scope | `analyze` - front |
//! | gen | `compile` - `analyze`: BytecodeGen, the unit tables, the verifier |
//! | verify | `verify_ref` of the unit (a part of gen) |
//! | sha | one SHA-256 of the text (a part of gen) |
//! | drop | the drop of the unit |
//! | eval | `compile_eval` as indirect eval code: the whole of one eager eval compile |

use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Write as _;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use ep9_bytecode::{EvalContext, VerifiedUnit, sha256, verify_ref};
use ep9_frontend::{CodegenError, CompileOptions, SourceOpts, Strictness};

/// The system allocator with a count of the allocations (`alloc`).
struct Counting;

static ON: AtomicBool = AtomicBool::new(false);
static CALLS: AtomicU64 = AtomicU64::new(0);
static GROWS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call goes to `System` with the arguments of the caller; the counts do not touch
// the memory.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if ON.load(Relaxed) {
            CALLS.fetch_add(1, Relaxed);
            BYTES.fetch_add(layout.size() as u64, Relaxed);
        }
        // SAFETY: the caller keeps the contract of `GlobalAlloc::alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        // SAFETY: the caller keeps the contract of `GlobalAlloc::dealloc`.
        unsafe { System.dealloc(p, layout) }
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if ON.load(Relaxed) {
            GROWS.fetch_add(1, Relaxed);
            BYTES.fetch_add(size.saturating_sub(layout.size()) as u64, Relaxed);
        }
        // SAFETY: the caller keeps the contract of `GlobalAlloc::realloc`.
        unsafe { System.realloc(p, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn script() -> SourceOpts {
    SourceOpts::script(Strictness::Sloppy)
}

/// One eager compile as indirect eval code.
fn eval(text: &str) -> Result<VerifiedUnit, CodegenError> {
    ep9_frontend::compile_eval(text, &EvalContext::default(), CompileOptions::default())
}

/// 400 classes with fields, private members, accessors, static members and a derived class.
fn classes() -> String {
    let mut s = String::new();
    for i in 0..400 {
        let _ = write!(
            s,
            "class Shape{i} {{\n  #id = {i};\n  static made{i} = 0;\n  name = 'shape{i}';\n  \
             constructor(x, y) {{ this.x = x; this.y = y; Shape{i}.made{i}++; }}\n  \
             get id() {{ return this.#id; }}\n  set id(v) {{ this.#id = v | 0; }}\n  \
             #scale(k) {{ this.x *= k; this.y *= k; return this; }}\n  \
             grow(k = 2) {{ for (let i = 0; i < k; i++) this.#scale(k); return this.#id; }}\n  \
             static of({{ x, y }}, ...rest) {{ return new Shape{i}(x, y, ...rest); }}\n}}\n\
             class Box{i} extends Shape{i} {{\n  constructor(x, y, w) {{ super(x, y); this.w = w; }}\n  \
             area() {{ return this.w * this.w; }}\n  \
             grow(k) {{ return super.grow(k) + this.area(); }}\n}}\n"
        );
    }
    s
}

/// 5,000 small functions with locals, calls, closures and property names of their own.
fn small() -> String {
    let mut s = String::new();
    for i in 0..5000 {
        let _ = match i % 4 {
            0 => writeln!(
                s,
                "function add{i}(a, b) {{ var c = a + b; return c * {i}; }}"
            ),
            1 => writeln!(
                s,
                "function get{i}(o) {{ return o && o.field{i} ? o.field{i}.value : null; }}"
            ),
            2 => writeln!(
                s,
                "function each{i}(list, f) {{ for (var i = 0; i < list.length; i++) f(list[i], i, add{}); }}",
                i - 2
            ),
            _ => writeln!(
                s,
                "function make{i}(n) {{ return function (m) {{ return n + m + get{}(m); }}; }}",
                i - 2
            ),
        };
    }
    s
}

fn text_of(arg: &str) -> (String, String) {
    match arg {
        "@classes" => ("classes".into(), classes()),
        "@small" => ("small".into(), small()),
        path => {
            let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
            let name = path.rsplit('/').next().unwrap_or(path);
            (name.into(), String::from_utf8_lossy(&bytes).into_owned())
        }
    }
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// The time of `f` in us, and its value.
fn us<R>(f: impl FnOnce() -> R) -> (f64, R) {
    let t = Instant::now();
    let r = f();
    (t.elapsed().as_nanos() as f64 / 1e3, r)
}

fn time(rounds: usize, args: &[String]) {
    println!(
        "{:<28} {:>8} {:>6} {:>9} | {:>9} {:>8} {:>8} {:>8} {:>7} {:>7} | {:>9}",
        "text",
        "bytes",
        "fns",
        "bytecode",
        "front",
        "scope",
        "gen",
        "verify",
        "sha",
        "drop",
        "eval us"
    );
    for arg in args {
        let (name, text) = text_of(arg);
        let options = CompileOptions::default();
        let unit = ep9_frontend::compile(&text, script(), options).expect("the text compiles");
        let code: usize = unit.functions.iter().map(|f| f.bytecode.len()).sum();
        let mut t: [Vec<f64>; 7] = Default::default();
        for _ in 0..rounds {
            let front = us(|| ep9_frontend::check_early_errors(&text, script())).0;
            let scope = us(|| ep9_frontend::analyze(&text, script())).0;
            let (whole, unit) = us(|| ep9_frontend::compile(&text, script(), options));
            let unit = unit.expect("the text compiles");
            t[0].push(front);
            t[1].push(scope - front);
            t[2].push(whole - scope);
            t[3].push(us(|| verify_ref(&unit)).0);
            t[4].push(us(|| std::hint::black_box(sha256::sha256(text.as_bytes()))).0);
            t[5].push(us(|| drop(unit)).0);
            let (e, unit) = us(|| eval(&text));
            unit.expect("the text compiles as eval code");
            t[6].push(e);
        }
        let m: Vec<f64> = t.iter_mut().map(|v| median(v)).collect();
        println!(
            "{name:<28} {:>8} {:>6} {code:>9} | {:>9.1} {:>8.1} {:>8.1} {:>8.1} {:>7.1} {:>7.1} | {:>9.1}",
            text.len(),
            unit.functions.len(),
            m[0],
            m[1],
            m[2],
            m[3],
            m[4],
            m[5],
            m[6]
        );
    }
}

/// The allocations of `f`: new, grown, bytes.
fn count(f: impl FnOnce()) -> [u64; 3] {
    let read = || [&CALLS, &GROWS, &BYTES].map(|c| c.load(Relaxed));
    let a = read();
    ON.store(true, Relaxed);
    f();
    ON.store(false, Relaxed);
    let b = read();
    [b[0] - a[0], b[1] - a[1], b[2] - a[2]]
}

fn alloc(args: &[String]) {
    println!("allocations per compile (new + grown, KiB asked for)");
    for arg in args {
        let (name, text) = text_of(arg);
        let unit = eval(&text).expect("the text compiles as eval code");
        let front = count(|| drop(ep9_frontend::check_early_errors(&text, script())));
        let scope = count(|| drop(ep9_frontend::analyze(&text, script())));
        let whole = count(|| {
            drop(ep9_frontend::compile(
                &text,
                script(),
                CompileOptions::default(),
            ))
        });
        let kept = count(|| drop(unit.clone()));
        let row = |what: &str, a: [u64; 3], b: [u64; 3]| {
            println!(
                "{name:<28} {what:<6} {:>8} + {:>6} {:>9}",
                a[0] - b[0],
                a[1] - b[1],
                (a[2] - b[2]) >> 10
            );
        };
        row("front", front, [0; 3]);
        row("scope", scope, front);
        row("gen", whole, scope);
        row("unit", kept, [0; 3]);
    }
}

/// `hash` and `verify`: the lines that `f` makes per record, in the order of the pack.
fn each_record(pack: &str, threads: usize, f: fn(&str, &str) -> String) {
    let bytes = std::fs::read(pack).unwrap_or_else(|e| panic!("{pack}: {e}"));
    let mut records = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let line = at
            + bytes[at..]
                .iter()
                .position(|&b| b == b'\n')
                .expect("a head");
        let head = std::str::from_utf8(&bytes[at..line]).expect("a UTF-8 head");
        let (len, name) = head.split_once(' ').expect("<bytes> <name>");
        let len: usize = len.parse().expect("a byte count");
        records.push((name, line + 1..line + 1 + len));
        at = line + 1 + len + 1;
    }
    let next = AtomicUsize::new(0);
    let mut lines: Vec<(usize, String)> = std::thread::scope(|s| {
        let work = || {
            let mut out = Vec::new();
            loop {
                let i = next.fetch_add(1, Relaxed);
                let Some((name, range)) = records.get(i) else {
                    return out;
                };
                let text = String::from_utf8_lossy(&bytes[range.clone()]);
                out.push((i, f(name, &text)));
            }
        };
        let handles: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
        let done = handles.into_iter();
        done.flat_map(|h| h.join().expect("a thread")).collect()
    });
    lines.sort_by_key(|&(i, _)| i);
    for (_, l) in &lines {
        print!("{l}");
    }
}

fn hash_one(name: &str, text: &str) -> String {
    let options = CompileOptions::default();
    let method = EvalContext {
        direct: true,
        in_function: true,
        in_method: true,
        new_target_ok: true,
        super_property_ok: true,
        ..EvalContext::default()
    };
    let strict = EvalContext {
        strict: true,
        ..method.clone()
    };
    let units = [
        ("script", ep9_frontend::compile(text, script(), options)),
        (
            "module",
            ep9_frontend::compile(text, SourceOpts::module(), options),
        ),
        ("eval", eval(text)),
        ("direct", ep9_frontend::compile_eval(text, &method, options)),
        ("strict", ep9_frontend::compile_eval(text, &strict, options)),
    ];
    let mut out = String::new();
    for (goal, unit) in units {
        let (state, digest) = match unit {
            Ok(u) => ("unit", sha256::sha256(&u.to_bytes())),
            Err(e) => ("error", sha256::sha256(format!("{e:?}").as_bytes())),
        };
        let _ = writeln!(out, "{state} {} {goal} {name}", sha256::to_hex(&digest));
    }
    out
}

/// Breaks the unit of `text` in one place, asks the verifier, and repairs it, 60 times.
fn verify_one(name: &str, text: &str) -> String {
    let Ok(unit) = ep9_frontend::compile(text, script(), CompileOptions::default()) else {
        return String::new();
    };
    let mut unit = unit.into_inner();
    unit.source = None;
    let mut seed = 0x9e37_79b9_7f4a_7c15 ^ text.len() as u64;
    let mut random = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n.max(1) as u64) as usize
    };
    let mut says = String::new();
    let mut errors = 0;
    for _ in 0..60 {
        let k = random(unit.functions.len());
        let old = unit.functions[k].clone();
        let f = &mut unit.functions[k];
        let code = f.bytecode.len();
        match random(12) {
            0..6 => f.bytecode[random(code)] = random(256) as u8,
            6 => {
                let (a, b) = (random(code), random(code));
                f.bytecode.swap(a, b);
            }
            7 => f.bytecode.truncate(random(code)),
            8 => f.register_count = random(f.register_count as usize + 1) as u32,
            9 => {
                let n = f.constants.len();
                f.constants.truncate(random(n));
            }
            10 => {
                let n = f.positions.len();
                if let Some(p) = f.positions.get_mut(random(n)) {
                    p.bytecode_offset = random(code + 2) as u32;
                }
            }
            _ => {
                let n = f.handlers.len();
                if let Some(h) = f.handlers.get_mut(random(n)) {
                    match random(3) {
                        0 => h.start = random(code + 2) as u32,
                        1 => h.end = random(code + 2) as u32,
                        _ => h.target = random(code + 2) as u32,
                    }
                } else {
                    let n = f.feedback_slots.len();
                    f.feedback_slots.truncate(random(n));
                }
            }
        }
        let r = verify_ref(&unit);
        errors += usize::from(r.is_err());
        let _ = write!(says, "{r:?};");
        unit.functions[k] = old;
    }
    let digest = sha256::to_hex(&sha256::sha256(says.as_bytes()));
    format!("unit {digest} {errors} {name}\n")
}

fn main() -> ExitCode {
    // As the VM does at its first isolate: the SHA-256 body of this CPU.
    if let Some(body) = ep9_platform::simd::sha256_slot_body() {
        let _ = sha256::set_body(body);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize| args.get(i).and_then(|a| a.parse::<usize>().ok());
    match (args.first().map(String::as_str), number(1), number(2)) {
        (Some("time"), Some(n), _) if n > 0 => time(n, &args[2..]),
        (Some("alloc"), ..) => alloc(&args[1..]),
        (Some("loop"), Some(n), _) => {
            for arg in &args[2..] {
                let (_, text) = text_of(arg);
                for _ in 0..n {
                    eval(&text).expect("the text compiles as eval code");
                }
            }
        }
        (Some("hash"), _, Some(threads)) => each_record(&args[1], threads.max(1), hash_one),
        (Some("verify"), _, Some(threads)) => each_record(&args[1], threads.max(1), verify_one),
        _ => {
            eprintln!(
                "usage: compile_speed time|alloc|loop|hash|verify ... (see the head of the file)"
            );
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

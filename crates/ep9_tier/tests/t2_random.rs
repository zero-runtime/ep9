//! Random programs in T0 against T2: the functions of `ep9_opt` `tests/common/programs.rs` in whole isolates, with
//! the forced tier in both forms of the code, and again with a fault in each code (`ways`). Each program logs
//! what it sees: the results, the errors, the objects after each call.
//!
//! ```text
//!  no variable         the same seeds on each machine: 40 of each kind, or 6 in debug
//!  EP9_OPT_COUNT=<n>   as many of each kind
//!  EP9_OPT_SEED=<n>    the first seed (1)
//!  EP9_OPT_SHOW=1      print the scripts, run nothing
//!  EP9_OPT_LOUD=1      name each run before it starts: an abort has no other text
//! ```
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

mod common {
    pub mod check {
        use ep9_facts::ElementsKind;

        /// An argument, as in the tests of `ep9_opt`: not each part of it is read here.
        #[allow(dead_code)]
        #[derive(Clone, Copy, Debug)]
        pub enum A {
            N(f64),
            S(&'static str),
            U,
            Null,
            B(bool),
            L(&'static [f64]),
            K(ElementsKind, &'static [A]),
            O(&'static [(&'static str, A)]),
            P(&'static [(&'static str, A)]),
            Q(&'static [(&'static str, A)]),
            Hole,
            Same(usize),
        }
    }
    #[allow(dead_code)]
    #[path = "../../../ep9_opt/tests/common/programs.rs"]
    pub mod programs;
    #[path = "../common/views.rs"]
    pub mod views;
}

use common::check::A;
use common::programs as p;
use ep9_tier::{
    OptTests, Permit, TierFlags, detail_lines, exec_options_for, opt_counts, set_opt_tests,
    set_permit,
};
use ep9_vm::{Dispatch, ExecOptions, Isolate, IsolateConfig, Preset};

const FORCED: TierFlags = TierFlags {
    force: true,
    opt: true,
    ..TierFlags::OFF
};

/// The world of the programs: what `ep9_opt` `tests/common/t0.rs` has in Rust. What a program defines wins.
const WORLD: &str = "
var out = [], gx = 3, gy = 4.5; let lx = 5;
const text = (v, d) => {
  if (typeof v === 'number') return Object.is(v, -0) ? '-0' : String(v);
  if (typeof v !== 'object' || v === null) return typeof v + ':' + String(v);
  if (d > 1) return '#';
  if (Array.isArray(v)) return '[' + v.length + ';' + Object.keys(v).map((k) => k + '=' + text(v[k], d + 1)) + ']';
  return '{' + Object.keys(v).map((k) => { const p = Object.getOwnPropertyDescriptor(v, k); return k + '=' + ('value' in p ? text(p.value, d + 1) : '@'); }) + '}';
};
const world = {
  id(v, w) { out.push(text(v, 1)); return w === undefined ? v : w; },
  boom(v) { throw v; },
  bump() { gx++; lx = gx; return gx; },
  spoil(o) { if (Array.isArray(o)) o[1] = 's'; else if (o) o.y = 'spoilt'; },
  grow(o) { if (Array.isArray(o)) for (let i = 0; i < 9; i++) o[o.length] = i; },
  poke() { Proto.k = gx; },
  extend() { Proto['e' + out.length] = 1; Far.none = 7; },
  shadow() { Proto.far = 'near'; },
  setter() { Object.defineProperty(Proto, 'w', { configurable: true, get() { return 6; }, set(v) { out.push('w' + text(v, 1)); } }); },
  drop(o) { if (o) delete o.x; },
  freeze(o) { Object.freeze(o); },
  reproto(o) { if (Object.isExtensible(o)) Object.setPrototypeOf(o, Far); },
  hide() { delete Proto.k; },
  redefine() { Object.defineProperty(Proto, 'v', { configurable: true, value: 11, writable: true }); },
  relink() { Proto.b = Far.c; },
  retune() { Math.floor = Math.ceil; },
  h0(p, q, r) { return r; }, h1(p, q) { return q; }, h2(p, q) { return q; }, in_h(p, q) { return q; },
  c0(q, r) { return q < r ? q : r; },
};
for (const k in world) if (typeof globalThis[k] !== 'function') globalThis[k] = world[k];
if (typeof m === 'function') globalThis.in_h = m();
const own = (k, or) => (typeof globalThis[k] === 'function' ? globalThis[k] : or);
var Top = { __proto__: null, top: 1 }, Far, Proto;
const floor = Math.floor, cos = Math.cos, unit = String.prototype.charCodeAt;
function build() {
  Math.floor = floor;
  Math.cos = cos;
  String.prototype.charCodeAt = unit;
  if (typeof prototype === 'object') { F.prototype = prototype; delete V.prototype.k; delete V.prototype.n; }
  Far = { __proto__: Top, far: 8, n: 2.5, a: own('far_a', function (q) { return q; }), c: own('far_c', function (q) { return q; }) };
  Proto = { __proto__: Far, k: 4, a: own('any_a', function (q, r) { return this.x + r; }), b: own('any_b', function (q) { return q; }) };
  Object.defineProperty(Proto, 'v', { configurable: true, get: own('get_v', function () { return this.x; }), set: own('set_v', function (q) { this.y = q; }) });
  Object.defineProperty(Proto, 'r', { configurable: true, get: own('get_r', function () { return 2; }) });
}
const make = (proto, fields) => { const o = Object.create(proto); for (const k in fields) o[k] = fields[k]; o.next = o; return o; };
const runs = (f, args) => {
  let r;
  try { r = text(f(...args), 0); } catch (e) { r = '!' + (e instanceof Error ? e.name + e.message : text(e, 0)); }
  out.push(r + ' ' + args.map((a) => text(a, 0)) + ' ' + text(gx, 1) + text(lx, 1));
  if (out.length > 4000) out = [out.length + ':' + out.slice(-50)];
};
";

/// The text of an argument in JS.
fn js(a: A) -> String {
    let fields = |proto: &str, list: &[(&str, A)]| {
        let list: Vec<String> = list
            .iter()
            .map(|&(k, v)| format!("{k}: {}", js(v)))
            .collect();
        format!("make({proto}, {{ {} }})", list.join(", "))
    };
    match a {
        A::N(d) => format!("{d:?}"),
        A::S(s) => format!("{s:?}"),
        A::U => "undefined".into(),
        A::Null => "null".into(),
        A::B(b) => b.to_string(),
        A::L(list) => format!("{list:?}"),
        A::K(_, list) => {
            let list: Vec<String> = list.iter().map(|&a| js(a)).collect();
            format!("[{}]", list.join(","))
        }
        A::O(list) => fields("null", list),
        A::P(list) => fields("Proto", list),
        A::Q(list) => fields("Far", list),
        A::Hole => String::new(),
        A::Same(_) => unreachable!("only a whole argument"),
    }
}

/// The script of one program: the training, the other arguments, and both again.
fn script(program: &str, train: &[&[A]], more: &[&[A]]) -> String {
    let args = |list: &[A]| {
        let list: Vec<String> = (list.iter())
            .map(|&a| match a {
                A::Same(i) => format!("a[{i}]"),
                a => js(a),
            })
            .collect();
        let push: String = list.iter().map(|a| format!("a.push({a}); ")).collect();
        format!("{{ const a = []; {push}runs(f, a); }} ")
    };
    let train: String = train.iter().map(|a| args(a)).collect();
    let more: String = more.iter().map(|a| args(a)).collect();
    format!(
        "{program}\n{WORLD}\nbuild(); const f = g();
        for (let i = 0; i < 5; i++) {{ build(); {train} }}
        for (let i = 0; i < 3; i++) {{ build(); {more} }}
        for (let i = 0; i < 4; i++) {{ build(); {train} {more} }}
        out.join('\\n');"
    )
}

fn run(flags: TierFlags, dispatch: Dispatch, src: &str, stress: u32) -> Result<String, String> {
    let exec = match flags.on() {
        false => ExecOptions::jit(),
        true => exec_options_for(Preset::JIT, flags, dispatch).expect("T2 in this build"),
    };
    let mut config = IsolateConfig {
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    config.heap.gc_stress = stress;
    config.heap.verify_after_gc = stress != 0;
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let out = iso.with_cx(|cx| {
        let v = cx.run_script(unit, "random.js")?;
        Ok(cx.display(v))
    });
    out.map_err(|e| e.message)
}

/// How each program runs in T2: both forms as they are, and one form with a fault: a bad Value in what is dead
/// and collections at each 37th allocation, a guard that fails, a leave.
fn ways(seed: u64) -> [(Dispatch, OptTests, u32); 5] {
    let none = OptTests::default();
    let (one, other) = match seed % 2 {
        0 => (Dispatch::Sibling, Dispatch::Match),
        _ => (Dispatch::Match, Dispatch::Sibling),
    };
    let poison = OptTests {
        poison: true,
        lose_add: seed.is_multiple_of(3),
        ..none
    };
    let fail = OptTests {
        fail_in_turn: true,
        ..none
    };
    let leave = OptTests {
        leave_in_turn: true,
        ..none
    };
    [
        (one, none, 0),
        (other, none, 0),
        (Dispatch::Sibling, poison, 37),
        (other, fail, 0),
        (one, leave, 0),
    ]
}

fn number(name: &str) -> Option<u64> {
    let text = std::env::var(name).ok()?;
    Some(text.parse().expect("a number"))
}

/// The seed of the program that runs, which prints it if the thread panics there.
struct Seed(u64);

impl Drop for Seed {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("in the program with the seed {}", self.0);
        }
    }
}

type Train = fn(u64) -> &'static [&'static [A]];

fn all(name: &str, source: fn(u64) -> String, train: Train, more: &'static [&'static [A]]) {
    each(name, move |seed| script(&source(seed), train(seed), more));
}

/// Runs the scripts of `make` for each seed.
fn each(name: &str, make: impl Fn(u64) -> String + Send + 'static) {
    let _ = set_permit(Permit::BUILD);
    let count = number("EP9_OPT_COUNT").unwrap_or(if cfg!(debug_assertions) { 6 } else { 40 });
    let first = number("EP9_OPT_SEED").unwrap_or(1);
    let show = std::env::var_os("EP9_OPT_SHOW").is_some();
    let loud = std::env::var_os("EP9_OPT_LOUD").is_some();
    let name = name.to_string();
    // With no optimization each instruction that T0 runs takes some of the native stack.
    let body = move || {
        for seed in first..first + count {
            let src = make(seed);
            if show {
                println!("{src}");
                continue;
            }
            let _seed = Seed(seed);
            let want = run(TierFlags::OFF, Dispatch::Sibling, &src, 0);
            for (dispatch, faults, stress) in ways(seed) {
                if loud {
                    eprintln!("{name}, seed {seed}, {dispatch:?}, {faults:?}, stress {stress}");
                }
                set_opt_tests(faults);
                let got = run(FORCED, dispatch, &src, stress);
                set_opt_tests(OptTests::default());
                if got != want {
                    let (want, got) = (want.unwrap_or_else(|e| e), got.unwrap_or_else(|e| e));
                    let at = want.lines().zip(got.lines()).position(|(a, b)| a != b);
                    let at = at.unwrap_or_else(|| want.lines().count().min(got.lines().count()));
                    panic!(
                        "{name}, seed {seed}, {dispatch:?}, {faults:?}, stress {stress}: line {at}\nT0 {:?}\nT2 {:?}\n{src}",
                        want.lines().nth(at),
                        got.lines().nth(at),
                    );
                }
            }
        }
        let lines: Vec<String> = (detail_lines().into_iter())
            .filter(|l| l.starts_with("t2"))
            .collect();
        eprintln!("{count} {name} from seed {first}: {lines:#?}");
        assert!(show || opt_counts().0 > 0 && opt_counts().1 > 0);
    };
    let thread = std::thread::Builder::new().stack_size(8 << 30);
    if let Err(p) = thread.spawn(body).expect("a thread").join() {
        std::panic::resume_unwind(p);
    }
}

#[test]
fn programs() {
    all("programs", p::source, |_| p::TRAIN, p::MORE);
}

#[test]
fn objects() {
    all("objects", p::objects, p::train_objects, p::MORE_OBJECTS);
}

#[test]
fn leaves() {
    all("leaves", p::leaves, p::train_objects, p::MORE_OBJECTS);
}

#[test]
fn news() {
    all("news", p::news, p::train_objects, p::MORE_OBJECTS);
}

#[test]
fn methods() {
    all("methods", p::methods, p::train_methods, p::MORE_METHODS);
}

#[test]
fn views() {
    each("views", common::views::script);
}

//! T2 code in an isolate (`ep9_tier` `t2.rs`): each program runs in T0, with the sampled tier and with the forced
//! one, in both forms of the code, and gives the same text. The counts say that T2 code ran and left.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

use std::sync::{Mutex, MutexGuard, Once, PoisonError};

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
const SAMPLED: TierFlags = TierFlags {
    t1: true,
    opt: true,
    ..TierFlags::OFF
};

/// The counts are of the process.
static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    let _ = set_permit(Permit::BUILD);
    let lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    // As in `t1_loop_entry.rs`: the first code of the process tests the unwinder.
    static FIRST: Once = Once::new();
    FIRST.call_once(|| {
        let src = "function f() { return 1; } f(); f(); f(); f();";
        let got = run(FORCED, Dispatch::Sibling, src, 0);
        assert_eq!(got.as_deref(), Ok("1"));
    });
    lock
}

/// `f` on a large native stack: with no optimization each instruction that T0 runs takes some of it.
fn on_a_large_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let thread = std::thread::Builder::new().stack_size(4 << 30);
    match thread.spawn(f).expect("a thread").join() {
        Ok(t) => t,
        Err(p) => std::panic::resume_unwind(p),
    }
}

/// The text of the completion value of the script `src`, or the message of the uncaught exception. `stress`: a
/// collection before every n-th allocation.
fn run(flags: TierFlags, dispatch: Dispatch, src: &str, stress: u32) -> Result<String, String> {
    let usual = IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD;
    run_with(flags, dispatch, src, stress, usual)
}

/// [`run`] in an isolate where a function gets its feedback vector at its `threshold`-th call, or at a poll.
fn run_with(
    flags: TierFlags,
    dispatch: Dispatch,
    src: &str,
    stress: u32,
    threshold: u32,
) -> Result<String, String> {
    let exec = match flags.on() {
        false => ExecOptions::jit(),
        true => exec_options_for(Preset::JIT, flags, dispatch).expect("T2 in this build"),
    };
    let mut config = IsolateConfig {
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        feedback_threshold: threshold,
        ..IsolateConfig::default()
    };
    config.heap.gc_stress = stress;
    config.heap.verify_after_gc = stress != 0;
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let out = iso.with_cx(|cx| {
        let v = cx.run_script(unit, "t2.js")?;
        Ok(cx.display(v))
    });
    out.map_err(|e| e.message)
}

/// The one hot function of the first connection: T0 to T1 to T2, a return, and a check that fails.
#[test]
fn a_loop_of_numbers_goes_up_and_comes_back() {
    let _lock = lock();
    let src = "function f(n) { let s = 0;
          for (let i = 0; i < n; i++) for (let j = 0; j < 8; j++) for (let k = 0; k < 8; k++) s = (s + i * j + k) | 0;
          return s; }
        let t = 0; for (let k = 0; k < 2000; k++) t = (t + f(8 + (k & 3))) | 0;
        const wide = f(3.5) + ',' + f('7') + ',' + f({ valueOf() { return 9; } });
        for (let k = 0; k < 2000; k++) t = (t + f(8 + (k & 3))) | 0;
        t + ',' + wide;";
    let want = on_a_large_stack(move || run(TierFlags::OFF, Dispatch::Match, src, 0));
    for flags in [FORCED, SAMPLED] {
        for dispatch in [Dispatch::Match, Dispatch::Sibling] {
            let before = opt_counts();
            let got = on_a_large_stack(move || run(flags, dispatch, src, 0));
            assert_eq!(got, want, "{flags:?}, {dispatch:?}");
            let after = opt_counts();
            assert!(
                after.0 > before.0 && after.1 > before.1,
                "{flags:?}, {dispatch:?}: {before:?} to {after:?}, {:#?}",
                detail_lines()
            );
        }
    }
}

/// Programs with one shape each of what T2 has typed code for. `run(n)` is hot; the text is its results.
const PROGRAMS: [(&str, &str); 28] = [
    (
        "numbers and arrays",
        "function run(n) { const a = [], b = [0.5]; let s = 0, d = 1.25;
           for (let i = 0; i < n; i++) { a[i] = i * 3 & 15; b[i] = d; d = d * 1.5 % 7; }
           for (let i = 0; i < n; i++) { s = s + a[i] | 0; d += b[i]; if (a[i] > 12) s ^= i; }
           return s + d; }",
    ),
    (
        "fields",
        "class V { constructor(x, y) { this.x = x; this.y = y; } get sum() { return this.x + this.y; }
           set both(v) { this.x = v; this.y = v; } scale(k) { this.x *= k; this.y *= k; return this; } }
         function run(n) { const v = new V(1, 2.5); let s = 0;
           for (let i = 0; i < n; i++) { v.scale(i & 1 ? 2 : 0.5); s += v.sum; if (i % 5 === 4) v.both = i; }
           return s; }",
    ),
    (
        "methods of 3 shapes",
        "class A { a(x) { return x + 1; } } class B { constructor() { this.k = 2; } a(x) { return x * this.k; } }
         class C extends B { a(x) { return x - this.k; } }
         const all = [new A, new B, new C];
         function run(n) { let s = 0; for (let i = 0; i < n; i++) s = all[i % 3].a(s) & 1023; return s; }",
    ),
    (
        "globals and closures",
        "var g = 1; let l = 2; const add = (() => { let count = 0; return (x) => { count += x; return count; }; })();
         function step(x) { g = g + x & 255; l = g ^ l; return g; }
         function run(n) { let s = 0; for (let i = 0; i < n; i++) s += step(i) + add(1); return s + ',' + g + ',' + l; }",
    ),
    (
        "Math",
        "function run(n) { let s = 0; for (let i = 1; i <= n; i++)
           s += Math.floor(i / 3) + Math.sqrt(i) + Math.max(i, 5) - Math.abs(-i) + Math.imul(i, i) % 3 + Math.min(i, s) * 0;
           return s; }",
    ),
    (
        "a throw in a loop",
        "function bad(x) { if (x % 7 === 6) throw new Error('at ' + x); return x; }
         function run(n) { let s = ''; let k = 0; for (let i = 0; i < n; i++) { try { k += bad(i); } catch (e) { s += e.message + ';'; } }
           return s + k; }",
    ),
    (
        "objects that grow",
        "function run(n) { let last = null, s = 0;
           for (let i = 0; i < n; i++) { const o = {}; o.a = i; o.b = last; o.c = i * 0.5; o.d = 'x'; if (i & 1) o.e = o; last = i % 4 ? o : null; s += o.c; }
           return s + (last ? Object.keys(last).join('') : ''); }",
    ),
    (
        "calls and constructs",
        "function P(x, y) { this.x = x; this.y = y; } class Q { v = 1; constructor(x) { this.x = x; } } class R extends Q { constructor(x, y) { super(x); this.y = y; } } class S extends Q { constructor(x) { super(x); try { super(x + 1); } catch (e) { this.w = x; } } }
         function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
         function many(a, b, c, d, e) { let s = 0; for (let i = 0; i < 2; i++) s += (a | 0) + (e === undefined ? 0.5 : e); return s + (d | 0); }
         function run(n) { let s = 0, k = 1.5;
           for (let i = 0; i < n; i++) { const p = new P(i, k), q = new Q(i), r = new R(i, p); s += new S(i).w + p.y + q.v + r.y.x + r.x; k = k * 1.25 % 9; s += many(i, s, k) + many(i, 1, 2, 3, k) + many(...[i, 2]); if (i & 1) s += fib(i & 7); }
           return s; }",
    ),
    (
        "calls that throw and calls of other things",
        "const bound = function (x) { return this.k + x; }.bind({ k: 3 }); const px = new Proxy(function (x) { return x + 1; }, {});
         function* gen(n) { for (let i = 0; i < n; i++) yield i; } function no(x) { if (x > 7) null.x; return x; } class K { constructor() { if (new.target !== K) throw 'k'; this.t = 1; } }
         function run(n) { let s = 0, k = 0.5; const o = { m(x) { return this.w + x; }, w: 2, get g() { return no(this.w); } };
           for (let i = 0; i < n; i++) { k += i; try { s += bound(i) + px(i) + o.m(i) + o.g + no(i) + new K().t; } catch (e) { s += k; } for (const j of gen(3)) s += j; s += Math.hypot(i, 3) + [3, 1, 2].sort((a, b) => a - b)[0]; }
           return s; }",
    ),
    (
        "accessors of strings",
        "Object.defineProperty(String.prototype, 'twice', { get() { return this + this; }, configurable: true }); Object.defineProperty(Number.prototype, 'half', { get() { return this / 2; }, configurable: true });
         function of(s) { return s.twice; } function mixed(x) { return x.twice ?? x.half; }
         function run(n) { let s = ''; for (let i = 0; i < n; i++) s = (s + of('a' + i) + mixed(i & 1 ? 'b' : i)).slice(-60); return s; }",
    ),
    (
        "strings and undefined",
        "function run(n) { let s = 0, t = 'abc', u; for (let i = 0; i < n; i++) { s += t.length; if (u === undefined) u = i; else if (typeof u === 'number' && i > 5) u = undefined;
             if (s > 40) { t = t + 'd'; s = 0; } if (t.length > 20) t = ''; } return s + t + String(u); }",
    ),
    // The bodies with frames: a step, a call and an exit in the middle of them.
    (
        "bodies that write what they closed over",
        "const make = (k) => { let sum = 0, last; return { add(x) { sum = sum + x * k; last = x; return sum; }, get(y) { return last === undefined ? y : sum + last; } }; };
         const one = make(2); let two = 0; function put(x, y) { two = x; if (y === undefined) two += 1; return two + (y ?? 0.5); }
         function run(n) { let s = 0; for (let i = 0; i < n; i++) { s += one.add(i & 3); s += put(i) + put(i, 2) + put(i, 3, 4); if (i % 6 === 5) s += one.get(1); s = s % 1000; } return s + ',' + two; }",
    ),
    (
        "bodies in bodies",
        "const log = []; function c(x, y) { if (x > 7) log.push(x); return x * y; } function b(x) { const v = c(x, 2) + c(x + 1, 0.5); return v + 'b'.length; }
         function a(x, y, z) { const t = b(x); y = y + t; return z === undefined ? y : b(z) + y; }
         function run(n) { let s = 0; for (let i = 0; i < n; i++) s = (s + a(i, s) + a(i, 1, i & 7)) % 512; const k = log.length; log.length = 0; return s + ',' + k; }",
    ),
    (
        "the frames of an error",
        "function deep(x) { if (x % 5 === 4) return new Error('d' + x).stack.split('\\n').slice(0, 5).map((l) => l.replace(/^.*@|^ *at /, '')).join('<'); return x; }
         function mid(x, y) {
           const v = deep(x);
           return y + v; }
         const o = { top(x) { return mid(x,
             this.k) + 1; }, k: 'k' };
         function run(n) { let s = ''; for (let i = 0; i < n; i++) s = (s + o.top(i)).slice(-300); return s; }",
    ),
    (
        "throws out of bodies",
        "let g = 0; const boom = (x) => { g = x; if (x % 6 === 5) throw new RangeError('b' + x); return x; };
         function inner(x, o) { o.n = x; const v = boom(x) + o.n; o.n = v; return v; } function outer(x, o) { return inner(x, o) + inner(x + 1, o) + 1; }
         function run(n) { let s = 0, k = 1; const o = { n: 0 }; for (let i = 0; i < n; i++) { k = i; try { k = i + 0.5; s += outer(i, o); k = 7; } catch (e) { s += k + o.n + g; if (!(e instanceof RangeError)) throw e; } } return s; }",
    ),
    (
        "bodies that make objects and call themselves",
        "function V(x, y) { this.x = x; this.y = y; } V.prototype.plus = function (o) { return new V(this.x + o.x, this.y + o.y); }; V.prototype.dot = function (o) { return this.x * o.x + this.y * o.y; };
         V.prototype.unit = function () { return this.plus(new V(1, 0.5)); }; function down(n) { return n < 1 ? [] : [n, ...down(n - 1)]; } function even(n) { return n === 0 ? true : odd(n - 1); } function odd(n) { return n === 0 ? false : even(n - 1); }
         function f(n) { return n < 2 ? n : f(n - 1) + f(n - 2); } function loose() { return typeof this + (this === globalThis); }
         function run(n) { let v = new V(1, 2), s = ''; for (let i = 0; i < n; i++) { v = v.unit(); s = v.dot(v) + ',' + down(i & 3).length + even(i & 15) + f(i & 7) + loose(); } return s; }",
    ),
    (
        "constructors that count before they store",
        "let made = 0; class Counted { constructor() { made++; this.id = made; } } class Two { constructor(o) { o.n = o.n + 1; this.a = o.n; this.b = o; } } function one(o) { const c = new Counted(); o.n = o.n + c.id; return c; }
         function run(n) { let s = 0; const o = { n: 0 }; for (let i = 0; i < n; i++) { const a = new Counted(), b = one(o), c = new Two(o); s = s + a.id + b.id + c.a + c.b.n; if (i % 9 === 8) o.n = 0.5; } return s + made; }",
    ),
    // Each of the functions stores into the object that is not there yet, and no store is on each way.
    (
        "constructors that give their object to one of 2 functions",
        "class First { init(o, a, b) { o.x = a; } } class Last { init(o, a, b) { o.x = b; } } class None { init() {} } const all = [new First(), new Last(), new None()];
         class One { constructor(h, a, b) { this.x = 0; h.init(this, a, b); this.y = this.x; } } function left(o, a, b) { o.x = a; } function right(o, a, b) { o.x = b; }
         class Two { constructor(f, a, b) { this.x = 1; f(this, a, b); this.y = b; } } class Base { constructor(a) { this.x = 1; this.y = 2; this.set(a); } set(a) { this.x = a; } } class Other extends Base { set(a) { this.y = a; } }
         function run(n) { let s = 0; for (let i = 0; i < n; i++) { const p = new One(all[i & 1], i, -i), q = new One(all[i % 3], i, 0.5), r = new Two(i % 3 ? left : right, i, 7), t = i & 1 ? new Base(i) : new Other(i);
             s = (s * 3 + p.x + p.y * 2 + q.x - q.y * 3 + r.x * 5 + r.y + t.x - t.y * 7) % 100003; } return s; }",
    ),
    // No phi, no call and no store needs the objects `p`, `q`, `t`, `u` and those in the chain: the exit makes them.
    (
        "objects that only an exit needs",
        "class V { x; y; constructor(x, y) { this.x = x; this.y = y; } sub(o) { return new V(this.x - o.x, this.y - o.y); } scale(k) { return new V(this.x * k, this.y * k); } dot(o) { return this.x * o.x + this.y * o.y; } }
         function Pair(a, b) { this.a = a; this.b = b; }
         function hit(from, to, r) { const d = from.sub(to), k = d.dot(from), c = d.dot(d) - r.r, t = k * k - c; if (t < 0) return d.x; return d.y + k; }
         function near(from, to, k) { const a = from.sub(to), b = a.scale(0.5), c = b.sub(from); return a.x * k.k + b.y * c.x - c.y; }
         function odd(a, b) { const p = new V(a, b), s = p.x * 2; return s + p.y; }
         function text(a, b, i) { const p = new Pair(a, b), q = new Pair(i, p.b); const s = q.a * 2 + 1; return p.a.length + s + q.b.length; }
         function run(n) { let s = 0; const all = [new V(1, 2), new V(0.5, 3), new V(-1, 1e9)], r = { r: 2 }, k = { k: 1 };
           for (let i = 0; i < n; i++) { const a = all[i % 3], b = all[(i + 1) % 3]; s = (s + hit(a, b, r) + near(a, b, k) + odd(i, 0.5) + text('abc', [i], i)) % 1000;
             if (i % 23 === 22) { r.r = '3'; k.k = { valueOf() { return 2; } }; s += hit(a, b, r) + near(a, b, k) + odd('7', 1) + odd(2, 'z').length + text('x', 'yz', '4').length; r.r = 2; k.k = 1.5; }
             if (i === 140) { all[0].y = '5'; all[1].x = undefined; } }
           return s; }",
    ),
    // Calls with a frame in place, calls with more than one function, steps of iterators, stores into contexts.
    (
        "calls that write the frame of their callee",
        "'use strict'; function long(a, b, c) { let s = a; for (let i = 0; i < 3; i++) s += i * (b ?? 2); if (c === undefined) s += 0.5; if (s > 90) { const f = () => s; s = f() - 90; } return s; }
         function deep(n) { return n > 0 ? 1 + deep(n - 1) : 0; } function endless(n) { return endless(n + 1) + 1; } function self(x) { return this === undefined ? x : 'bad'; }
         const o = { k: 3, m(a, b) { for (let i = 0; i < 2; i++) a += this.k; return a + (b === undefined ? 1 : b); } };
         function run(n) { let s = 0; for (let i = 0; i < n; i++) { s += long(s, i) + long(1) + long(1, 2, 3, 4) + o.m(i) + o.m(i, 1, 2) + deep(i) + self(1); s %= 100; if (i % 9 === 8) try { endless(0); } catch (e) { s += e instanceof RangeError ? 1 : 'bad'; } } return s; }",
    ),
    (
        "calls with more than one function",
        "class A { constructor(v) { this.v = v; } f(x) { return this.v + x; } g(x, y) { let s = 0; for (let i = 0; i < 2; i++) s += x; return s + (y ?? this.v); } } class B extends A { f(x) { if (x > 9) throw new Error('B' + x); return this.v * x; } }
         class C extends A { constructor(v) { super(v); this.w = 1; } f(x) { return helper(this, x) + this.w; } g(x) { for (const k of [1, 2]) x += k; return x; } } class D { constructor() { this.v = 1; } f(x) { return x; } g() { return new Error('D').stack.split('\\n').length > 0 ? 1 : 0; } }
         function helper(o, x) { return o.v - x; } const all = [new A(1), new B(2), new C(3), new D(), new A(4)];
         function run(n) { let s = 0, old = A.prototype.f; for (let i = 0; i < n; i++) { const o = all[i % 5]; try { s += o.f(i % 13) + o.g(i, i & 1 ? undefined : 2) + o.f(1); } catch (e) { s += e.message.length; }
             if (i === n - 4) A.prototype.f = function (x) { return x * 100; }; if (i === n - 2) A.prototype.f = Math.abs; } A.prototype.f = old; return s; }",
    ),
    (
        "iterators of arrays",
        "const ints = [1, 2, 3, 4], half = [0.5, 1.5], mix = ['a', { k: 1 }, 3], holes = [1, , 3], none = []; class L extends Array {} const l = L.from([5, 6]); const t = new Uint8Array([7, 8]);
         function sum(a) { let s = ''; for (const x of a) s += typeof x === 'object' ? x.k : x; return s; }
         function grow(a) { const b = a.slice(); let s = 0; for (const x of b) { s += x; if (b.length < 7) b.push(s); if (x === 3) b.length = 5; } return s + b.length; }
         function outer(n) { for (const x of ints) { if (x === n) return x; for (const y of ints) { if (y > x) break; if (y === n) continue; n += y & 1; } } return -n; }
         function pair(a) { const [x, y = 9, ...z] = a; let u, v; [u, v] = [y, x]; return x + ',' + u + v + z.length; }
         function twice(a) { const it = a[Symbol.iterator](); let s = 0; for (const x of it) { s += x; if (x > 1) break; } for (const x of it) s += x * 10; a.push(5); const r = it.next(); a.pop(); return s + ',' + r.done + r.value; }
         function run(n) { let s = ''; for (let i = 0; i < n; i++) { s = (s + sum(ints) + sum(half) + sum(none) + sum(mix) + grow(ints) + outer(i & 7) + pair(ints) + pair(half) + pair([i]) + twice([1, 2, 3])).slice(-200); if (i % 4 === 3) s += sum(holes) + sum(l) + sum(t) + sum('xy') + sum(new Set([1, 2]));
             if (i === n - 3) { const p = [][Symbol.iterator]().__proto__, next = p.next; let c = 0; p.next = function () { c++; return next.call(this); }; s += sum(ints) + pair(ints) + c; p.next = next; } } return s; }",
    ),
    (
        "ways out of finally blocks",
        "let log = 0; const all = [3, 1, 4, 1, 5];
         function one(n) { try { if (n === 1) return 'r' + n; if (n === 2) throw n; log++; } finally { log += 2; } return 'n' + n; }
         function loops(n) { let s = 0; out: for (let i = 0; i < 4; i++) { for (const x of all) { try { if (x === n) continue out; if (x + i === n) break; if (x * i === n) return s; s += x; } finally { s += 100; } } s += 1000; } return -s; }
         function over(n) { for (const x of all) { try { if (x > n) return x; } finally { if (x === 4) continue; if (x === 5) break; } log += x; } return 'end'; }
         function deep(n) { try { try { return n % 3 ? n : one(n % 5 === 2 ? 3 : n % 5); } finally { log++; if (n % 7 === 6) return 'over'; } } finally { log += 3; } }
         function run(n) { let s = ''; log = 0; for (let i = 0; i < n; i++) { let r; try { r = one(i % 4); } catch (e) { r = 'c' + e; } s = (s + r + loops(i % 9) + over(i % 6) + deep(i)).slice(-150); } return s + log; }",
    ),
    (
        "counters in contexts",
        "function maker(k) { let n = 0, last = null, d = 0.5; const o = { inc() { n++; return n; }, add(x) { d = d * 0.5 + x; return () => { n = n + k; last = { n, d }; return last; }; }, all() { return n + ',' + d + (last ? last.n : ''); }, set(x) { last = x; } }; return o; }
         const a = maker(2), b = maker(3); { let block = 1; var bump = (x) => { block = block + x | 0; { let inner = block; return () => { inner += 1; block = inner; return inner; }; } }; }
         function run(n) { let s = 0; for (let i = 0; i < n; i++) { const o = i & 1 ? a : b; s += o.inc() + o.add(i)().d + bump(i)() + a.inc(); if (i % 5 === 4) o.set({ n: 'x' + i }); s %= 1000; } return s + a.all() + b.all(); }",
    ),
    (
        "sorts and maps with callbacks",
        "function run(n) { let s = 0; const a = []; for (let i = 0; i < n; i++) { a.push((i * 7) % 11); const k = i; s += a.map((x) => x * 3 + k).filter((x) => x % 4 !== k % 4).reduce((p, x) => p + x, 0); a.sort((x, y) => { if (y === 10) s++; return x - y; }); a.forEach((x, j) => { s += x * j; }); s %= 10007; } return s + ',' + a; }",
    ),
    (
        "typed arrays",
        "const T = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array];
         function copy(a, b, k) { let s = 0; for (let i = 0; i < a.length; i++) { a[i] = b[i] * k + i; s += a[i]; } return s; }
         function count(a, c) { let x = 0; for (let i = 0; i < a.length; i++) { c[a[i] & 15]++; x ^= a[i]; } return x; }
         const all = T.map((C) => [new C(40), C.from({ length: 40 }, (_, i) => i * 7 - 20.5)]), counts = new Uint32Array(16);
         function run(n) { let s = 0; for (const [a, b] of all) { s += copy(a.subarray(0, n % 41), b, 1.5) + count(b, counts); } return s + ',' + counts.join(); }",
    ),
    (
        "arrays that grow and have holes",
        "function fill(a, n) { for (let i = 0; i < n; i++) a[i] = i * 3; return a; }
         function push(a, n, d) { for (let i = 0; i < n; i++) a[a.length] = i * d; return a; }
         function sum(a) { let s = 0; for (let i = 0; i < a.length; i++) { const v = a[i]; if (v !== undefined) s += v; } return s; }
         function run(n) { const a = fill(new Array(n), n), b = push([], n, 1), c = push([0.5], n, 0.25), d = push(['x'], 3, 1);
           const e = new Array(n + 2); for (let i = 0; i < n; i += 2) e[i] = i + 0.5; d[d.length] = a;
           return sum(a) + sum(b) + sum(c) + ',' + d.length + ',' + e.length + ',' + sum(e) + Object.keys(e).length; }",
    ),
    (
        "rows of numbers",
        "function product(a, b, c, n) { for (let i = 0; i < n; i++) { const r = a[i], t = c[i]; for (let j = 0; j < n; j++) { let s = 0; for (let k = 0; k < n; k++) s += r[k] * b[k][j]; t[j] = s; } } }
         function scale(a, k, n) { for (let i = 0; i < n; i++) a[i] = a[i] * k + 1; }
         function carry(a, b, x) { let c = 0; for (let i = 0; i < a.length; i++) { const l = a[i] & 255, h = a[i] >> 8; c = x * l + b[i] + c; b[i] = c & 255; c = (c >> 8) + x * h; } return c; }
         const make = (n, d) => Array.from({ length: n }, (_, i) => Array.from({ length: n }, (_, j) => i * d - j));
         function run(n) { n = n & 7; const a = make(n, 1.5), b = make(n, 2), c = make(n, 0); product(a, b, c, n); product(b, b, a, n);
           const d = [1, 2, 3, 4, 5, 6, 7, 8]; scale(d, 2, n); scale(d, 0.5, n); const e = [200, 300, 65535, 7], f = [1, 2, 3, 4];
           let s = carry(e, f, 77) + carry(f, e, 3); for (const r of c) s += r.reduce((x, y) => x + y, 0); return s + d.join() + e.join() + f.join(); }",
    ),
];

/// The script of a program: hot, then with other sizes, then hot again.
fn hot(program: &str) -> String {
    format!(
        "{program}
         const out = []; for (let i = 0; i < 12; i++) out.push(run(9)); for (let i = 0; i < 4; i++) out.push(run(i * 11));
         for (let i = 0; i < 6; i++) out.push(run(10)); out.push(run(150)); out.join('|');"
    )
}

/// Each program with the guard k of each code as one that always fails, for each k up to 47, and with a bad
/// Value in what is dead.
#[test]
fn each_check_can_fail() {
    let _lock = lock();
    let step = if cfg!(debug_assertions) { 5 } else { 1 };
    on_a_large_stack(move || {
        for (name, program) in PROGRAMS {
            let src = hot(program);
            let want = run(TierFlags::OFF, Dispatch::Match, &src, 0);
            assert!(want.is_ok(), "{name}: {want:?}");
            for k in (0u32..48).step_by(step) {
                let dispatch = [Dispatch::Sibling, Dispatch::Match][k as usize / step % 2];
                set_opt_tests(OptTests {
                    fail: Some(k),
                    poison: true,
                    ..OptTests::default()
                });
                let got = run(FORCED, dispatch, &src, 0);
                set_opt_tests(OptTests::default());
                assert_eq!(got, want, "{name}, guard {k}, {dispatch:?}");
            }
        }
    });
}

/// The same with a leave to T0 at an instruction, another one in each code.
#[test]
fn each_instruction_can_leave() {
    let _lock = lock();
    on_a_large_stack(|| {
        for (name, program) in PROGRAMS {
            let src = hot(program);
            let want = run(TierFlags::OFF, Dispatch::Match, &src, 0);
            for dispatch in [Dispatch::Sibling, Dispatch::Match] {
                set_opt_tests(OptTests {
                    leave_in_turn: true,
                    ..OptTests::default()
                });
                let got = run(FORCED, dispatch, &src, 0);
                set_opt_tests(OptTests::default());
                assert_eq!(got, want, "{name}, {dispatch:?}");
            }
        }
    });
}

/// The same with a collection at each allocation and at each 13th one. The verifier of the heap runs too.
#[test]
fn a_collection_can_come_at_each_allocation() {
    let _lock = lock();
    on_a_large_stack(|| {
        for (name, program) in PROGRAMS {
            let src = hot(program);
            let want = run(TierFlags::OFF, Dispatch::Match, &src, 0);
            for (dispatch, stress) in [
                (Dispatch::Sibling, 1),
                (Dispatch::Match, 1),
                (Dispatch::Sibling, 13),
            ] {
                let got = run(FORCED, dispatch, &src, stress);
                assert_eq!(got, want, "{name}, {dispatch:?}, stress {stress}");
            }
        }
    });
}

/// The 2 tests below: `src` in T2, with a collection before each n-th allocation and without one.
fn lives_over_a_collection(src: String) {
    let _lock = lock();
    on_a_large_stack(move || {
        let want = run(TierFlags::OFF, Dispatch::Match, &src, 0);
        assert!(want.is_ok(), "{want:?}");
        for dispatch in [Dispatch::Sibling, Dispatch::Match] {
            for stress in [1, 3, 7, 13, 0] {
                let got = run(FORCED, dispatch, &src, stress);
                assert_eq!(got, want, "{dispatch:?}, stress {stress}");
            }
        }
    });
}

/// `a` to `d` have no place but the registers of the frame of `body` when a new object there finds no room.
#[test]
fn a_new_object_in_a_body_keeps_the_values_of_the_body() {
    lives_over_a_collection(
        "function call(x) { let s = 0; for (let i = 0; i < 2; i++) s += x; return s; }
         function P(x) { this.x = x; this.y = 1; }
         function body(i) { const a = { z: i }, b = { z: i + 1 }, c = { z: i + 2 }, d = { z: i + 3 }; call(1);
           const p = new P(i), q = new P(a); return p.x + q.x.z + a.z + b.z + c.z + d.z; }
         function body2(i) { const a = { z: [i] }; call(1); const p = new P(i); call(2); const q = new P(p); return q.x.x + a.z[0]; }
         function run(n) { let s = 0; for (let i = 0; i < n; i++) s += body(i) + body2(i); return s; }
         const out = []; for (let k = 0; k < 20; k++) out.push(run(k + 40)); out.join();"
            .to_owned(),
    );
}

/// The slow way of the store in `s4` writes the header of its frame over the register that `b2` had `v` in. The
/// many numbers take the machine registers between the store and `v.z`.
#[test]
fn a_store_in_a_body_forgets_the_registers_below_its_header() {
    let names: Vec<String> = (0..20).map(|i| format!("p{i}")).collect();
    let mut all = String::new();
    for first in ["b1(o)", "b2(1, o)"] {
        for store in [
            "s2(1, 2, t, w)",
            "s4(1, 2, 3, 4, t, w)",
            "s6(1, 2, 3, 4, 5, 6, t, w)",
        ] {
            all += &format!(
                "all.push(function (n) {{ let s = 0; const {{ {} }} = P;
                   for (let i = 0; i < n; i++) {{
                     const o = {{ k: {{ z: i }} }}, w = {{ i }}, t = old[i & 1], v = {first}; s += {store};
                     s += {}; s += v.z; }}
                   return s; }});",
                names.join(", "),
                names.join(" + ")
            );
        }
    }
    lives_over_a_collection(format!(
        "const P = {{}}, old = [{{ f: null }}, {{ f: null }}], all = [], out = [];
         for (let i = 0; i < 20; i++) P['p' + i] = i;
         function call(x) {{ let s = 0; for (let i = 0; i < 2; i++) s += x; return s; }}
         function b1(o) {{ const v = o.k; call(1); return v; }}
         function b2(a, o) {{ const v = o.k; call(a); return v; }}
         function s2(a, b, o, w) {{ o.f = w; return a; }}
         function s4(a, b, c, d, o, w) {{ o.f = w; return a; }}
         function s6(a, b, c, d, e, f, o, w) {{ o.f = w; return a; }}
         {all} for (let k = 0; k < 12; k++) for (const f of all) out.push(f(k + 20)); out.join();"
    ));
}

/// A function whose checks fail again and again keeps no T2 code (rule P4 of `t2.rs`).
#[test]
fn a_function_with_many_exits_retires() {
    let _lock = lock();
    let src = hot(PROGRAMS[1].1);
    let retired = || {
        let line = detail_lines()
            .into_iter()
            .find(|l| l.starts_with("t2 exits"));
        let n = line.and_then(|l| l.split("retired=").nth(1).map(str::to_owned));
        n.map_or(0, |n| n.parse::<u64>().expect("a count"))
    };
    let before = retired();
    on_a_large_stack(move || {
        let want = run(TierFlags::OFF, Dispatch::Match, &src, 0);
        set_opt_tests(OptTests {
            fail: Some(0),
            ..OptTests::default()
        });
        let got = run(FORCED, Dispatch::Sibling, &src, 0);
        set_opt_tests(OptTests::default());
        assert_eq!(got, want);
    });
    assert!(retired() > before, "{:#?}", detail_lines());
}

/// A check of a constant that always fails (`-0` as an int32) stands above a call and below it. Nothing keeps its
/// value over the call, so the function has code.
#[test]
fn a_check_of_a_constant_is_not_kept_over_a_call() {
    let _lock = lock();
    let src = "var t = 0; const o = { w: 1 }; function world(n) { let s = 0; for (let i = 0; i < 2; i++) s += n; return s; }
        function f(n, a) { let s = 0; for (let i = 0; i < n; i++) { for (let j = 0; j < 4; j++) { world(++t); } o.w += (-0 % a); s += o.w; } return s; }
        const out = []; for (let i = 0; i < 9; i++) out.push(f(i + 3, 46341)); out.join() + t;";
    let refused = || {
        let line = detail_lines()
            .into_iter()
            .find(|l| l.starts_with("t2 compiled"));
        line.map_or(String::new(), |l| {
            let causes = l.split("causes=").nth(1).unwrap_or("").split(' ').next();
            causes.unwrap_or("").to_owned()
        })
    };
    let before = refused();
    on_a_large_stack(move || {
        let want = run(TierFlags::OFF, Dispatch::Match, src, 0);
        for dispatch in [Dispatch::Sibling, Dispatch::Match] {
            assert_eq!(run(FORCED, dispatch, src, 0), want, "{dispatch:?}");
        }
    });
    assert_eq!(refused(), before);
}

/// Two realms with the same script: a function of one realm gets its code at a sample in a call by the other one,
/// and calls a function of that other one. The bindings that the callee reads are those of its own realm.
#[test]
fn a_function_of_another_realm_reads_its_own_bindings() {
    let _lock = lock();
    let of = |start: u32| {
        format!(
            "let own = {start}; var wide = {start}; let g;
             function leaf(a) {{ return own + a | 0; }} function leaf2(a) {{ return wide + a | 0; }}
             function hot(x, e) {{ let s = x + 1; if (e) return s; return s + g(1); }}
             function call(f, x, e) {{ const r = f(x, e); return r + 0; }}
             ({{ leaf, leaf2, hot, call, set(f) {{ g = f; }} }});"
        )
    };
    let last =
        "const o = []; for (const k of ['leaf', 'leaf2']) for (const [f, c] of [[a, b], [b, a]]) {
          a.set(c[k]); b.set(c[k]);
          for (let i = 0; i < 5; i++) o.push(c.call(f.hot, i, false));
          for (let i = 0; i < 2; i++) o.push(c.call(f.hot, 0.5, false));
          o.push(c.call(f.hot, 1, true));
          for (let i = 0; i < 5; i++) o.push(c.call(f.hot, i, false)); }
        o.join();";
    let run = move |flags: TierFlags, dispatch: Dispatch| {
        let exec = match flags.on() {
            false => ExecOptions::jit(),
            true => exec_options_for(Preset::JIT, flags, dispatch).expect("T2 in this build"),
        };
        let config = IsolateConfig {
            dispatch,
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        };
        let mut iso = Isolate::new_with(config, exec).expect("an isolate");
        let unit = |src: &str| {
            let sloppy = ep9_frontend::Strictness::Sloppy;
            ep9_frontend::compile_script_with_completion(src, sloppy).expect("the script compiles")
        };
        let out = iso.with_cx(|cx| {
            for (name, start) in [("a", 1000), ("b", 7)] {
                let realm = cx.create_realm()?;
                let made = cx.with_realm(realm, |cx| cx.run_script(unit(&of(start)), name))?;
                let global = cx.global();
                cx.set(global, name, made, true)?;
            }
            let v = cx.run_script(unit(last), "realms.js")?;
            Ok(cx.display(v))
        });
        out.map_err(|e| e.message)
    };
    on_a_large_stack(move || {
        let want = run(TierFlags::OFF, Dispatch::Match);
        assert!(
            want.as_ref().is_ok_and(|w| w.starts_with("9,10,")),
            "{want:?}"
        );
        for dispatch in [Dispatch::Sibling, Dispatch::Match] {
            assert_eq!(run(FORCED, dispatch), want, "{dispatch:?}");
        }
    });
}

/// The code for a frame in an inner loop has the blocks of the outer loop twice. `o.m()` has its body in the text
/// in one copy and is a call in the other one.
#[test]
fn a_call_with_a_body_in_one_copy_of_a_loop() {
    let _lock = lock();
    let src = "class C { m(a) { if (a > 33) return this.z; return this.y; } } let g = 1073741823;
        function f(n, o, ar, a) { let d = 1.5;
          for (let i = 0; i < n; i++) {
            for (let j = 0; j < 3; j++) { for (let k = 0; k < 3; k++) { a *= a; } }
            try { ar[i - 1] = o.m(((255 >>> ar[ar.length - 1]) | Math.fround(g)), ((d % o.y) + (o.w | o.y)), o.m()); } catch (e) { d = i; }
          }
          return a + d; }
        const o = new C(), ar = [1, 2.5, 'a', null, 5, 6, 7, 8], out = [];
        for (let r = 0; r < 12; r++) out.push(f(r + 3, o, ar, r)); out.join() + ar.join();";
    on_a_large_stack(move || {
        let want = run(TierFlags::OFF, Dispatch::Match, src, 0);
        assert!(want.is_ok(), "{want:?}");
        for dispatch in [Dispatch::Sibling, Dispatch::Match] {
            assert_eq!(run(FORCED, dispatch, src, 0), want, "{dispatch:?}");
        }
    });
}

/// A call with more arguments than a site of form T takes goes by the table.
#[test]
fn a_call_with_many_arguments() {
    let _lock = lock();
    // A function for each count: the one with all of them is too large for T2.
    let of = |n: u32| {
        let list: Vec<String> = (0..n).map(|i| format!("x + {i}")).collect();
        format!(
            "{{ const g = function (x) {{ return f({}) + 1; }}; for (let i = 0; i < 9; i++) o.push(g(i)); }}",
            list.join(",")
        )
    };
    let src = format!(
        "function f(a, b) {{ 'use strict'; let s = a * b; for (let i = 0; i < 2; i++) s += arguments[arguments.length - 1 - i];
           return s * arguments.length | 0; }}
         const o = []; {} o.join();",
        [3, 254, 255, 256, 257].map(of).concat()
    );
    on_a_large_stack(move || {
        let want = run(TierFlags::OFF, Dispatch::Match, &src, 0);
        for dispatch in [Dispatch::Sibling, Dispatch::Match] {
            assert_eq!(run(FORCED, dispatch, &src, 0), want, "{dispatch:?}");
        }
    });
}

/// Rule L12 of `ep9_opt` `build/call.rs`: `leaf` has no feedback vector when the code of `run` is made, and the text of
/// its construct would read it.
#[test]
fn a_construct_in_a_body_of_a_function_with_no_feedback() {
    let _lock = lock();
    let src = "(function () {
        class K { constructor(a) { this.a = a; } }
        const same = (x) => x;
        function leaf(a) { const k = new K(same(a)); return 1; }
        function run(n) { let s = leaf(n); for (let i = 0; i < n; i++) s = (s + i) | 0; return s; }
        let t = 0; for (let k = 0; k < 9000; k++) t = (t + run(100)) | 0;
        return t; })()";
    let want = run(TierFlags::OFF, Dispatch::Match, src, 0);
    let before = opt_counts();
    // A body has a frame in form T only.
    let got = on_a_large_stack(move || run_with(SAMPLED, Dispatch::Sibling, src, 0, 1 << 30));
    assert_eq!(got, want);
    let after = opt_counts();
    assert!(after.0 > before.0, "{:#?}", detail_lines());
}

/// One call with a loop that runs long: the frame goes from T0 and from T1 text into T2 code at the header of
/// a loop, also of an inner one.
#[test]
fn a_frame_in_a_loop_goes_up() {
    let _lock = lock();
    let src = "function once(n) { let s = 0, o = { a: 1 };
          for (let i = 0; i < n; i++) { for (let j = 0; j < 40; j++) { if (j === 30 && i % 3 === 0) continue; s = (s + i * j + o.a) | 0; } o.a = i & 7; }
          return s; }
        once(30000);";
    let want = on_a_large_stack(move || run(TierFlags::OFF, Dispatch::Match, src, 0));
    let frames = || {
        let line = detail_lines()
            .into_iter()
            .find(|l| l.starts_with("t2 loops"));
        let n = line.and_then(|l| l.split("frames=").nth(1).map(str::to_owned));
        n.map_or(0, |n| n.parse::<u64>().expect("a count"))
    };
    for flags in [FORCED, SAMPLED] {
        let before = frames();
        let got = on_a_large_stack(move || run(flags, Dispatch::Sibling, src, 0));
        assert_eq!(got, want, "{flags:?}");
        assert!(frames() > before, "{flags:?}: {:#?}", detail_lines());
    }
}

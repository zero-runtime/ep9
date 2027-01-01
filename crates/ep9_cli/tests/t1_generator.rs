//! Generators, async functions and async generators in T1 code, with the builtins and their jobs. Each
//! program gives the text of T0 in forced and in sampled T1 code of both forms. The programs of
//! `tests/e2e/generators` and `tests/e2e/iter` also give their `.out` text, and they run again with
//! collections. The steps alone, and a frame that changes its tier at each instruction, are in
//! `ep9_tier` `tests/t1_generator.rs`.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

use std::cell::RefCell;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use ep9_tier::{Permit, TierFlags, exec_options_for, report, set_permit};
use ep9_vm::{Args, Cx, Dispatch, ExecOptions, Isolate, IsolateConfig, JsResult, Local, Preset};

const FORCE: TierFlags = TierFlags {
    t1: false,
    force: true,
    ..TierFlags::OFF
};
const SAMPLED: TierFlags = TierFlags {
    t1: true,
    force: false,
    ..TierFlags::OFF
};

const STACK: usize = if cfg!(debug_assertions) { 64 } else { 8 } << 20;

thread_local! {
    static LOG: RefCell<String> = const { RefCell::new(String::new()) };
}

fn print<'s>(cx: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let words: Vec<String> = (0..args.len()).map(|i| cx.display(args.get(i))).collect();
    LOG.with(|l| *l.borrow_mut() += &(words.join(" ") + "\n"));
    Ok(Local::undefined())
}

/// What `src` prints, with its jobs, and the error that ends it. `stress`: a collection before every
/// so many allocations (0: none).
fn run(dispatch: Dispatch, flags: Option<TierFlags>, stress: u32, src: &str) -> String {
    static PERMIT: OnceLock<()> = OnceLock::new();
    PERMIT.get_or_init(|| {
        let _ = set_permit(Permit::BUILD);
    });
    let exec = flags.map_or_else(ExecOptions::jit, |f| {
        exec_options_for(Preset::JIT, f, dispatch).expect("the options")
    });
    let mut config = IsolateConfig {
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    config.heap.gc_stress = stress;
    let unit = ep9_frontend::compile_script(src, ep9_frontend::Strictness::Sloppy)
        .unwrap_or_else(|e| panic!("the script compiles: {e:?}"));
    let src = src.to_owned();
    // The stack of the main thread of most systems (with no optimization each native frame is several
    // times as large), and a time guard.
    let (tx, rx) = std::sync::mpsc::channel();
    let thread = std::thread::Builder::new().stack_size(STACK);
    let thread = thread.spawn(move || {
        let mut iso = Isolate::new_with(config, exec).expect("an isolate");
        iso.register_host_function("print", 1, print);
        let end = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "t.js").map(|_| ()));
        let mut log = LOG.with(RefCell::take);
        if let Err(e) = end {
            log += &format!("uncaught {}\n", e.message);
        }
        let _ = tx.send(log);
    });
    let thread = thread.expect("a thread");
    match rx.recv_timeout(Duration::from_secs(300)) {
        Ok(log) => log,
        Err(e) => panic!(
            "{e}, {}: {}",
            thread.is_finished(),
            &src[..200.min(src.len())]
        ),
    }
}

/// Whether the T0 handlers of this build nest on the native stack: a debug build of `ep9_vm` with no
/// optimization (CI has some, `.github/ci-debug-fast.toml`). Form T needs handlers that do not.
fn nests() -> bool {
    static NESTS: OnceLock<bool> = OnceLock::new();
    cfg!(debug_assertions)
        && *NESTS.get_or_init(|| {
            let src = "function f(x) { return x + 1; }
                let s = 0; for (let i = 0; i < 1000000; i++) s = f(s); print(s);";
            let hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(|_| {}));
            let run = std::panic::catch_unwind(|| run(Dispatch::Sibling, None, 0, src));
            std::panic::set_hook(hook);
            run.ok().as_deref() != Some("1000000\n")
        })
}

/// `src` in each form, forced and sampled, against T0. Gives the text of T0.
fn assert_same(name: &str, src: &str, stress: u32) -> String {
    let want = run(Dispatch::DEFAULT, None, 0, src);
    let mut forms = vec![Dispatch::Match];
    if !nests() {
        forms.push(Dispatch::Sibling);
    }
    for dispatch in forms {
        let before = report().compiled;
        assert_eq!(
            run(dispatch, Some(FORCE), 0, src),
            want,
            "{name}: {dispatch:?}"
        );
        assert!(report().compiled > before, "{name}: no code");
        let sampled = run(dispatch, Some(SAMPLED), 0, src);
        assert_eq!(sampled, want, "{name}: {dispatch:?}, sampled");
        if stress > 0 {
            let got = run(dispatch, Some(FORCE), stress, src);
            assert_eq!(got, want, "{name}: {dispatch:?}, collections");
        }
    }
    want
}

#[test]
fn the_e2e_programs_give_their_text() {
    let e2e = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/e2e");
    let mut n = 0;
    for folder in ["generators", "iter"] {
        for file in std::fs::read_dir(e2e.join(folder)).expect("the folder") {
            let file = file.expect("an entry").path();
            if file.extension().is_none_or(|e| e != "js") {
                continue;
            }
            let src = std::fs::read_to_string(&file).expect("the program");
            let out = std::fs::read_to_string(file.with_extension("out")).expect("its text");
            let every = src
                .lines()
                .find_map(|l| l.strip_prefix("// stress-every: "))
                .map_or(7, |n| 4 * n.trim().parse::<u32>().expect("a number"));
            let got = assert_same(&file.display().to_string(), &src, every);
            // `ep9` prints the rejections and the uncaught error in its own form.
            if !src.contains("// exit:") {
                assert_eq!(got.replace("\r\n", "\n"), out.replace("\r\n", "\n"));
            }
            n += 1;
        }
    }
    assert!(n > 10, "{n} programs");
}

#[test]
fn async_generators_and_awaits() {
    let src = "
        const L = (...a) => print(a.map(x => typeof x === 'object' && x ? JSON.stringify(x) : String(x)).join(' '));
        async function* ag(n, o) {
            let s = 0; const seen = [];
            try { for (let i = 0; i < n; i++) { const v = yield { i, s, k: o.k }; await null; s += v ?? 1; seen.push(v); } return seen; }
            catch (e) { L('caught', e); yield 'c'; } finally { await 1; L('closed', s); }
        }
        async function drive(how, stop) {
            const it = ag(4, { k: how }); const rs = [];
            for (let k = 0; k < stop; k++) rs.push(await it.next(k));
            rs.push(await it[how](how)); rs.push(await it.next());
            const q = ag(3, { k: 1 }); rs.push(...await Promise.all([q.next(), q.next(5), q.return(6), q.next()]));
            return rs;
        }
        async function* over(x) { yield* x; yield* ag(2, { k: 'in' }); return 'end'; }
        async function f(a, ...b) {
            let t = 0;
            for await (const x of over([1, Promise.resolve(2), 3])) { t += typeof x === 'number' ? x : x.s; }
            for (const how of ['next', 'return', 'throw']) for (let stop = 0; stop < 6; stop++) L(how, stop, await drive(how, stop));
            const all = await Promise.all(b.map(async (v, i) => { let r = v; for (let k = 0; k < 5; k++) r += await i; return r; }));
            return [a, t, all];
        }
        f('a', 1, 2, 3).then(L);";
    let text = assert_same("async generators", src, 5);
    assert!(text.lines().count() > 18, "{text}");
}

/// Each resume is one more run of native code, so a chain of `yield*` ends at the native stack limit or
/// at the VM stack limit. The error comes out of the chain, and each generator of it works or is closed.
#[test]
fn a_deep_chain_ends_in_a_range_error() {
    let src = "
        function* leaf() { let i = 0; for (;;) yield i++; }
        function* wrap(it) { const mine = [it]; yield* mine[0]; }
        const depth = n => { let it = leaf(); for (let k = 0; k < n; k++) it = wrap(it); return it; };
        const ok = depth(8); let s = 0; for (let i = 0; i < 100; i++) s += ok.next().value; print(s);
        let n = 100, e; for (;;) { const it = depth(n); try { it.next(); it.next(); } catch (x) { e = x; break; } n *= 2; }
        print(e instanceof RangeError, e.message, n < 1e6); print(ok.next().value);
        let level = 0; function* self() { level++; yield* self(); }
        try { self().next(); } catch (x) { print(x instanceof RangeError, level > 8); }";
    let text = assert_same("a deep chain", src, 0);
    let want = "4950\ntrue Maximum call stack size exceeded true\n100\ntrue true\n";
    assert_eq!(text, want);
}

/// The collector finds what an old generator saves. The value that the first `next` of a round sends goes
/// into the log of the saved registers and not into the one of the generator, whose context is young at
/// the next `yield`.
#[test]
fn old_generators_keep_a_young_context() {
    let src = "
        let junk; const churn = n => { for (let k = 0; k < n; k++) junk = { k, a: [k] }; };
        function* g(id) {
            for (let i = 0; ; i++) { const o = { i, id }; yield i; const f = () => o.i + i; if (f() !== 2 * i || o.id !== id) throw 'lost'; }
        }
        const all = Array.from({ length: 100 }, (_, i) => g(i)); for (const x of all) x.next(); let bad = 0;
        for (let r = 0; r < 30; r++) {
            churn(40000);
            for (let k = 0; k < 2; k++) for (const x of all) { try { if (x.next({ r }).done) bad++; } catch (e) { bad++; } }
        }
        print(bad);";
    assert_eq!(assert_same("a young context", src, 0), "0\n");
}

/// The tier manager installs the code while generators wait at a suspend of T0. Some of them go on
/// after it, some are new.
#[test]
fn generators_that_wait_get_their_code() {
    let src = "
        function* g(id) { let s = id, o = { id }; for (let i = 0; ; i++) { const v = yield s + o.id; s = (s + (v | 0) + i) % 9973; } }
        const old = [1, 2, 3, 4].map(g); old.forEach(it => it.next());
        let t = 0; const hot = g(5); hot.next();
        for (let i = 0; i < 120000; i++) t = (t + hot.next(i).value) % 99991;
        const fresh = g(6); for (let i = 0; i < 50; i++) for (const it of [...old, fresh]) t = (t + it.next(i).value) % 99991;
        print(t); print(old.map(it => it.return(7).value).join(), old[0].next().done);";
    let before = report().compiled;
    assert_same("generators that wait", src, 0);
    assert!(report().compiled > before);
}

/// T1 code enters a generator function and an async function in each way that it enters a function: a call of
/// a site, `f.call`, `f.apply`, a bound function, a proxy, a callback of a builtin, a getter and a setter. The
/// first suspend is then the return of that call.
#[test]
fn each_call_of_t1_code_enters_a_generator() {
    let src = "
        'use strict'; const out = [];
        function* g(a, b) { const c = yield [a, b, typeof this]; try { yield c; } finally { out.push('f' + a); } return b; }
        async function f(a, b) { const c = await a; out.push([c, b, typeof this].join()); return b; }
        async function* ag(a, b) { const c = yield [a, b]; await c; yield c; }
        const own = (get, set) => Object.defineProperty({}, 'x', { get, set });
        const G = own(g, g), F = own(f, f), A = own(ag, ag), P = own(new Proxy(g, {}), g.bind(null, 8));
        class C { *m(a) { yield this.k; yield a; } get k() { return 'k'; } *[Symbol.iterator]() { yield* this.m(4); } }
        const c = new C();
        const ways = [
            (h, a) => h(a, 1), (h, a) => h.call(c, a, 2), (h, a) => h.apply(undefined, [a, 3]), (h, a) => h.apply(c, Array.of(a, 4)),
            (h, a) => h.bind(c, a)(5), (h, a) => h.bind(c)(a, 6), (h, a) => new Proxy(h, {})(a, 7), (h, a) => [a].map(h)[0],
            (h, a) => Reflect.apply(h, c, [a, 8]), (h, a) => h(...[a, 9]), (h, a) => ({ h }).h(a, 10), (h, a) => own(h).x,
            (h, a) => { own(undefined, h).x = a; return h(a); },
        ];
        const take = (it) => { const r = [it.next(), it.next('v')]; r.push(it.return('r'), it.next()); out.push(JSON.stringify(r)); };
        for (let i = 0; i < 30; i++) for (const w of ways) take(w(g, i));
        for (let i = 0; i < 30; i++) { take(G.x); G.x = i; take(P.x); P.x = i; F.x.then((v) => out.push(v)); F.x = i; A.x.next().then((v) => out.push(v.done)); A.x = i; out.push([...c].join()); }
        (async () => {
            for (let i = 0; i < 10; i++) for (const w of ways) { out.push(await w(f, i)); const it = w(ag, i); out.push(JSON.stringify([await it.next(), await it.next(i), await it.next()])); }
            let h = 0; for (const t of out) for (const ch of String(t)) h = (h * 31 + ch.charCodeAt(0)) | 0;
            print(out.length, h, out.slice(0, 13).join(' '));
        })();";
    let text = assert_same("each way of a call", src, 61);
    assert!(text.starts_with("1450 -480330285 "), "{text}");
}

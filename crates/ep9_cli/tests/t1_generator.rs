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
};
const SAMPLED: TierFlags = TierFlags {
    t1: true,
    force: false,
};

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
    // The stack of the main thread of most systems, and a time guard.
    let (tx, rx) = std::sync::mpsc::channel();
    let thread = std::thread::Builder::new().stack_size(8 << 20);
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

/// `src` in each form, forced and sampled, against T0. Gives the text of T0.
fn assert_same(name: &str, src: &str, stress: u32) -> String {
    let want = run(Dispatch::DEFAULT, None, 0, src);
    let mut forms = vec![Dispatch::Match];
    if cfg!(unix) {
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
        const ok = depth(50); let s = 0; for (let i = 0; i < 100; i++) s += ok.next().value; print(s);
        let n = 100, e; for (;;) { const it = depth(n); try { it.next(); it.next(); } catch (x) { e = x; break; } n *= 2; }
        print(e instanceof RangeError, e.message, n < 1e6); print(ok.next().value);
        let level = 0; function* self() { level++; yield* self(); }
        try { self().next(); } catch (x) { print(x instanceof RangeError, level > 100); }";
    let text = assert_same("a deep chain", src, 0);
    let want = "4950\ntrue Maximum call stack size exceeded true\n100\ntrue true\n";
    assert_eq!(text, want);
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

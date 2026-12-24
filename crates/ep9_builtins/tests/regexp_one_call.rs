//! `test`, `exec`, `match`, `search`, `replace` with a string and `split` in one step (the leaf forms
//! and `Cx::regexp_test_direct`, `.._exec_direct`, `.._replace_direct`) against the spec steps.
//!
//! ```text
//!                         warm            change            again
//! each case, 2 ways   r.test, r.exec,   user code that   the same calls: the results, lastIndex,
//!                     s.match, .. (hot)  the call must see  the static values, what user code logs
//!   fast paths on   ─┐
//!   GC stress       ─┼─ the same lines (and at least one call was done in one step)
//!   fast paths off  ─┘
//! ```
//!
//! The call keeps answers from one use to the next, so a case is of use only when the calls are hot
//! before the change. [`CHANGES`] are the changes; [`RANDOM`] makes patterns, flags and subjects from
//! a seed. `EP9_ONE_CALL_DUMP=<dir>` writes each program as a `.js` file, so node can run it.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{Args, Cx, Isolate, IsolateConfig, JsResult, Local, TerminateHandle};

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// `print(...args)`: ToString of each argument, joined by a space.
fn print<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = Vec::new();
    for v in args.iter() {
        parts.push(cx.to_rust_string(v)?);
    }
    OUT.with(|o| o.borrow_mut().push(parts.join(" ")));
    Ok(Local::undefined())
}

/// `createRealm()`: the global object of a new realm.
fn create_realm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.create_realm()?.into())
}

/// How a program ended (its lines, or the message of the exception), and the hits of the FASTDIFF
/// row `regexp-direct`.
type Ran = (Result<Vec<String>, String>, u64);

/// Runs `src` in a new isolate: with the fast paths `on`, with a collection before every
/// `stress`-th allocation (0 = none). `terminate_after`: another thread stops the isolate then.
fn run(src: &str, on: bool, stress: u32, terminate_after: Option<Duration>) -> Ran {
    let src = src.to_owned();
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let unit = ep9_frontend::compile(
                &src,
                SourceOpts::script(Strictness::Sloppy),
                CompileOptions::default(),
            )
            .expect("the case compiles");
            let mut iso = Isolate::new(IsolateConfig {
                heap: HeapConfig {
                    gc_stress: stress,
                    verify_after_gc: stress > 0,
                    ..HeapConfig::default()
                },
                builtins: Some(&ep9_builtins::TABLE),
                ..IsolateConfig::default()
            })
            .expect("an isolate");
            iso.register_host_function("print", 1, print);
            iso.register_host_function("createRealm", 0, create_realm);
            let handle: TerminateHandle = iso.terminate_handle();
            let stopper = terminate_after.map(|after| {
                std::thread::spawn(move || {
                    std::thread::sleep(after);
                    handle.terminate();
                })
            });
            let _ = ep9_vm::internals::take_fastdiff_hits();
            let r = iso.with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                let r = cx.run_script(unit, "case.js").map(|_| ());
                cx.set_human_fast_paths(true);
                r
            });
            if let Some(t) = stopper {
                t.join().expect("the stopper ends");
            }
            let hits = ep9_vm::internals::take_fastdiff_hits();
            let direct = hits.iter().find(|h| h.0 == "regexp-direct");
            let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
            iso.collect_garbage();
            iso.verify_heap().expect("a valid heap");
            (
                r.map(|()| out).map_err(|e| e.message),
                direct.map_or(0, |h| h.1),
            )
        })
        .expect("a thread")
        .join()
        .expect("no panic")
}

/// The runs of `src` give the same lines, and the fast one took the path. With `stress`, also one
/// with a collection before every 5th allocation. Returns the lines.
fn same_lines(name: &str, src: &str, stress: bool) -> Vec<String> {
    if let Some(dir) = std::env::var_os("EP9_ONE_CALL_DUMP") {
        let file = name.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
        std::fs::write(std::path::Path::new(&dir).join(file + ".js"), src).expect("a dump");
    }
    let (want, none) = run(src, false, 0, None);
    let want = want.unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(none, 0, "{name}: hits with the fast paths off");
    assert!(!want.is_empty(), "{name}: no line");
    let (got, hits) = run(src, true, 0, None);
    let got = got.unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(hits > 0, "{name}: the path did not run");
    assert_eq!(got.len(), want.len(), "{name}: the number of lines");
    for (got, want) in got.iter().zip(&want) {
        assert_eq!(got, want, "{name}");
    }
    if stress {
        assert_eq!(run(src, true, 5, None).0, Ok(got), "{name}: GC stress");
    }
    want
}

/// The calls and what they show. `hot` runs them until the path is taken.
const CALLS: &str = r##"
var RP = RegExp.prototype, log = [], builtin = { exec: RP.exec, match: RP[Symbol.match], test: RP.test, search: RP[Symbol.search], replace: RP[Symbol.replace], split: RP[Symbol.split] };
function show(x) { return x === null || typeof x !== 'object' ? String(x) : JSON.stringify(x) + '@' + x.index + Object.keys(x).join('') + (x.input === undefined) + JSON.stringify(x.groups) + (x.indices ? JSON.stringify(x.indices) : ''); }
function statics() { try { return [RegExp.input, RegExp.lastMatch, RegExp.lastParen, RegExp.leftContext, RegExp.rightContext, RegExp.$1, RegExp.$2].join('~'); } catch (e) { return e.name; } }
function call(f) { log = []; var x; try { x = show(f()); } catch (e) { x = e.name + ': ' + e.message; } return x + '|' + log.join() + '|' + statics(); }
function li(r) { try { var l = r.lastIndex; return typeof l + String(l); } catch (e) { return e.name; } }
function calls(name, r, s) {
  for (var i = 0; i < 3; i++) print(name, call(function () { return r.test(s); }), li(r), call(function () { return r.exec(s); }), li(r), call(function () { return s.match(r); }), li(r),
    call(function () { return s.search(r); }), li(r), call(function () { return s.replace(r, '--'); }), li(r), call(function () { return s.split(r); }), li(r), call(function () { return s.replace(r, ''); }), li(r));
}
function mk(f, p) { return new RegExp(p || '(a)(b)?', f || ''); }
function hot() { for (var f of ['', 'g', 'y']) { var r = mk(f), s = 'xabaab'; for (var i = 0; i < 5; i++) { call(function () { return r.test(s); }); call(function () { return r.exec(s); }); call(function () { return s.match(r); }); call(function () { return s.search(r); }); call(function () { return s.replace(r, '-'); }); call(function () { return s.split(r); }); } } }
function all(name, change) { for (var f of ['', 'g', 'y', 'gy', 'i', 'u']) { var r = mk(f), s = 'aab' + f; hot(); calls(name + '/' + f + ' before', r, s); change(r); calls(name + '/' + f, r, s); } calls(name + ' other', mk('g'), 'xab'); }
"##;

/// Name, then the change of one RegExp `r` (or of what all of them share) after the calls are hot. A
/// `flags` with a g that the RegExp does not have is no case: @@match then runs for ever.
const CHANGES: &[(&str, &str)] = &[
    ("nothing", ""),
    // The receiver.
    (
        "an own exec",
        "r.exec = function (s) { log.push('own ' + this.lastIndex); return builtin.exec.call(this, s); };",
    ),
    ("an own property", "r.x = 1;"),
    ("an own property, deleted", "r.x = 1; delete r.x;"),
    (
        "an own @@match",
        "r[Symbol.match] = function (s) { log.push('own match'); return null; };",
    ),
    (
        "own flags",
        "Object.defineProperty(r, 'flags', { get: function () { log.push('own flags'); return ''; } });",
    ),
    ("frozen", "Object.freeze(r);"),
    ("not extensible", "Object.preventExtensions(r);"),
    (
        "a read-only lastIndex",
        "Object.defineProperty(r, 'lastIndex', { value: 1, writable: false });",
    ),
    ("lastIndex 1", "r.lastIndex = 1;"),
    ("lastIndex at the end", "r.lastIndex = 3;"),
    ("lastIndex past the end", "r.lastIndex = 1000;"),
    ("lastIndex -1", "r.lastIndex = -1;"),
    ("lastIndex -0", "r.lastIndex = -0;"),
    ("lastIndex 1.5", "r.lastIndex = 1.5;"),
    ("lastIndex a string", "r.lastIndex = '1';"),
    ("lastIndex 2^32", "r.lastIndex = 4294967296;"),
    (
        "lastIndex an object",
        "r.lastIndex = { valueOf: function () { log.push('valueOf'); return 1; } };",
    ),
    (
        "dictionary mode",
        "for (var i = 0; i < 40; i++) r['p' + i] = i; for (i = 0; i < 40; i++) delete r['p' + i];",
    ),
    ("no prototype", "Object.setPrototypeOf(r, null);"),
    (
        "another prototype",
        "Object.setPrototypeOf(r, Object.create(RP));",
    ),
    ("compile", "r.compile('(b)|(a)', 'g');"),
    ("compile, no flags", "r.compile('a(?<n>b)');"),
    // The prototypes.
    (
        "another RegExp.prototype.exec",
        "RP.exec = function (s) { log.push('exec'); return builtin.exec.call(this, s); };",
    ),
    (
        "RegExp.prototype.exec stored again",
        "RP.exec = null; RP.exec = builtin.exec;",
    ),
    (
        "RegExp.prototype.exec that returns null",
        "RP.exec = function (s) { log.push('exec'); return null; };",
    ),
    ("RegExp.prototype.exec 5", "RP.exec = 5;"),
    (
        "RegExp.prototype.exec a getter",
        "Object.defineProperty(RP, 'exec', { get: function () { log.push('get exec'); return builtin.exec; } });",
    ),
    ("RegExp.prototype.exec deleted", "delete RP.exec;"),
    (
        "RegExp.prototype.exec deleted, then on Object.prototype",
        "delete RP.exec; Object.prototype.exec = function () { log.push('object exec'); return null; };",
    ),
    (
        "another @@match",
        "RP[Symbol.match] = function (s) { log.push('match'); return builtin.match.call(this, s); };",
    ),
    ("@@match undefined", "RP[Symbol.match] = undefined;"),
    (
        "@@match a getter",
        "Object.defineProperty(RP, Symbol.match, { get: function () { log.push('get match'); return builtin.match; } });",
    ),
    (
        "another flags getter",
        "Object.defineProperty(RP, 'flags', { get: function () { log.push('flags'); return ''; } });",
    ),
    (
        "another global getter",
        "Object.defineProperty(RP, 'global', { get: function () { log.push('global'); return false; } });",
    ),
    (
        "another unicode getter",
        "Object.defineProperty(RP, 'unicode', { get: function () { log.push('unicode'); return true; } });",
    ),
    (
        "another sticky getter",
        "Object.defineProperty(RP, 'sticky', { get: function () { log.push('sticky'); return true; } });",
    ),
    (
        "another @@search",
        "RP[Symbol.search] = function (s) { log.push('search'); return builtin.search.call(this, s); };",
    ),
    (
        "another @@replace",
        "RP[Symbol.replace] = function (s, w) { log.push('replace'); return builtin.replace.call(this, s, w); };",
    ),
    (
        "another @@split",
        "RP[Symbol.split] = function (s, n) { log.push('split'); return builtin.split.call(this, s, n); };",
    ),
    (
        "an own @@replace and @@split",
        "r[Symbol.replace] = function () { log.push('own replace'); return 1; }; r[Symbol.split] = null;",
    ),
    (
        "another constructor",
        "RP.constructor = function (r, f) { log.push('constructor ' + f); return new RegExp(r, f); };",
    ),
    ("no constructor", "RP.constructor = undefined;"),
    (
        "another species",
        "Object.defineProperty(RegExp, Symbol.species, { get: function () { log.push('species'); return RegExp; } });",
    ),
    (
        "no species",
        "Object.defineProperty(RegExp, Symbol.species, { value: null });",
    ),
    (
        "@@match stored again",
        "RP[Symbol.match] = null; RP[Symbol.match] = builtin.match;",
    ),
    ("a property more", "RP.more = 1;"),
    (
        "RegExp.prototype has another prototype",
        "Object.setPrototypeOf(RP, { more: 1 });",
    ),
    (
        "String.prototype.match",
        "String.prototype.match = function (r) { log.push('s.match'); return r.exec(this); };",
    ),
    // What the result and the static values need.
    (
        "setters on Array.prototype",
        "for (var k of ['0', '1', '2', 'index', 'input', 'groups']) Object.defineProperty(Array.prototype, k, { set: function () { log.push('set'); }, get: function () { return 'got'; }, configurable: true });",
    ),
    (
        "results that change",
        "for (var i = 0; i < 9; i++) { var m = builtin.exec.call(mk(), 'xab'); m.index = i % 3 ? {} : 1.5; m.input = m; m.groups = i; m[0] = 1; m.length = i % 4; m.push(i); m.more = 1; }",
    ),
    (
        "RegExp.input",
        "RegExp.input = 'set by hand'; log.push(RegExp.$_);",
    ),
    (
        "a match in between",
        "/(q)(r)/.exec('qr'); 'zzz'.replace(/(z)/g, function () { return ''; });",
    ),
    (
        "a match of a subclass",
        "class R extends RegExp {} calls('subclass', new R('(a)(b)?', 'g'), 'xab');",
    ),
    (
        "another realm",
        "var G = createRealm(), there = new G.RegExp('(a)(b)?', 'g'); calls('there', there, 'xab'); print(call(function () { return builtin.exec.call(there, 'ab'); }), call(function () { return G.RegExp.prototype.exec.call(r, 'ab'); }), li(r), G.RegExp.$2);",
    ),
];

/// Each change of [`CHANGES`], and the same calls on the other kinds of pattern and string.
#[test]
fn each_change_after_hot_calls_shows_as_in_the_spec_steps() {
    let mut lines = 0;
    // (each program has its own isolates and threads)
    for &(name, change) in CHANGES {
        let src = format!("{CALLS}all({name:?}, function (r) {{ {change} }});");
        lines += same_lines(name, &src, true).len();
    }
    assert!(lines > 36 * CHANGES.len(), "{lines}");
}

#[test]
fn patterns_and_strings_of_each_kind_give_the_same_after_hot_calls() {
    let src = format!(
        r##"{CALLS}
hot();
var w = '\u0100', big = 'ab'.repeat(40), rope = '';
for (var i = 0; i < 30; i++) rope += 'xab' + i;
var P = ['a', '', '(?:)', '^', '$', '(?=a)', '(a)|(b)|(c)', '(?<n>a)(?<m>q)?', '(((((a)))))(b)', '(a)?(b)?(c)?(d)?(e)?(f)?(g)?(h)?(i)?(j)?(k)?(l)?(m)?(n)?(o)?(p)?(q)?', '\\ud83d', '.', '[^x]+', 'a{{2,}}|zz', '(?<=a)b', 'nothing'];
var S = ['', 'a', 'xab', big, rope, rope + w, big.slice(3), w + 'a\ud83d\ude00', (big + w).slice(1, 60)];
for (var p of P) for (var f of ['', 'g', 'y', 'gy', 'd', 'gd', 'u', 'gv', 'im']) {{ var r = new RegExp(p, f); for (var s of S) {{ calls('/' + p + '/' + f + ' ' + s.length, r, s); r.lastIndex = 1; }} }}
// An argument or a receiver that is not a string or a RegExp.
var r = mk('g'); for (var x of [undefined, null, 12, true, {{ toString: function () {{ log.push('toString'); r.lastIndex = 1; return 'aab'; }} }}, new String('xab')])
  for (i = 0; i < 3; i++) print(call(function () {{ return r.exec(x); }}), li(r), call(function () {{ return r.test(x); }}), li(r), call(function () {{ return String.prototype.match.call(x, r); }}), li(r), call(function () {{ return 'xab'.replace(r, x); }}), li(r), call(function () {{ return String.prototype.replace.call(x, r, 'y'); }}), li(r), call(function () {{ return String.prototype.split.call(x, r); }}), li(r));
// Each form of a template, for a pattern with no, one, two (one of them out) and 11 groups, and with names.
for (var p of ['a', '(a)', '(a)(q)?', '(?<n>b)|(?<m>a)', '(?<n>q)|(?<n>a)|(?<n>b)', '(a)()()()()()()()()(b)?(b)?']) for (var f of ['', 'g', 'y', 'gy', 'gu']) {{ r = new RegExp(p, f);
  for (x of ['$', '$1', '<$&>', '$$', '\u0100', '\u0100$1', '', rope, rope + '$1', '$2$1$3', '$01-$10-$0$00', '$11|$12$011', '$`|$\'', '$<n>$', '$<m$<m>', '$<n>|$<no>|$<>|$<\xe9>|$<n', 7, -1.5, '$$$&$$1$', 'x$', '$x$ $\xe9', '$&'.repeat(127), '$&'.repeat(200)])
    for (i = 0; i < 3; i++) print(call(function () {{ return 'xabaab'.replace(r, x); }}), li(r), call(function () {{ return w.replace(r, x); }}), li(r), call(function () {{ return ('\xe4a' + w).replace(r, x); }}), li(r), statics()); }}
// `compile` in a callback of replace, and between the calls.
r = mk('g'); for (i = 0; i < 6; i++) print(call(function () {{ return 'xabaab'.replace(r, function (a, b) {{ log.push(a, li(r)); r.compile(i & 1 ? 'b' : '(a)', 'g'); return '[' + b + ']'; }}); }}), li(r), call(function () {{ return 'xabaab'.replace(r, '<$1>'); }}), li(r), call(function () {{ return 'xabaab'.split(r); }}), li(r));
for (x of [undefined, null, 1, 'a', {{}}, RP, [], function () {{}}]) for (i = 0; i < 3; i++) print(call(function () {{ return builtin.exec.call(x, 'a'); }}), call(function () {{ return builtin.test.call(x, 'a'); }}), call(function () {{ return 'xa1'.match(x); }}), call(function () {{ return 'xa1'.search(x); }}), call(function () {{ return 'xa1'.replace(x, 'b'); }}), call(function () {{ return 'xa1'.split(x); }}));
var kept = []; for (i = 0; i < 500; i++) kept.push(/(\d+)-(\w)/.exec('n' + i + '-' + 'abc'[i % 3]), ('k' + i).match(/k(\d*)/)); var bad = 0;
for (i = 0; i < 500; i++) if (kept[2 * i].join() !== i + '-' + 'abc'[i % 3] + ',' + i + ',' + 'abc'[i % 3] || kept[2 * i].input !== 'n' + i + '-' + 'abc'[i % 3] || kept[2 * i + 1][1] !== String(i)) bad++; print('bad', bad);"##
    );
    let lines = same_lines("kinds", &src, false);
    assert!(lines.len() > 3000, "{}", lines.len());
    assert_eq!(lines.last().map(String::as_str), Some("bad 0"));
}

/// Patterns, flags and subjects from a seed: each program makes `N` patterns and runs the calls.
const RANDOM: &str = r##"
hot();
var seed = SEED; function rnd(n) { seed = (Math.imul(seed, 1103515245) + 12345) >>> 0; return (seed >>> 8) % n; } function pick(a) { return a[rnd(a.length)]; }
function atom(d) { switch (rnd(d > 0 ? 12 : 7)) { case 0: case 1: case 2: return pick(['a', 'b', 'c', 'A', '1', ' ', 'ab', 'abc', '\u00e4', '\u0100', 'k', 's']); case 3: return '.'; case 4: return pick(['\\d', '\\w', '\\s', '\\W', '\\D', '\\b', '^', '$']); case 5: return pick(['[abc]', '[^a]', '[a-z]', '[\\d_]', '[^\\w]', '[A-Zb]', '[\u0100-\u0110a]']); case 6: return pick(['\\1', '(?=a)', '(?!b)', '(?<=a)', '(?<!b)', '']);
  case 7: case 8: return '(' + alt(d - 1) + ')'; case 9: return '(?:' + alt(d - 1) + ')'; default: return pick(['(?=', '(?!', '(?<=', '(?<!']) + alt(d - 1) + ')'; } }
function term(d) { var t = atom(d); if (/^[(]?[?]?[^=!<]*$/.test(t) && !/^(\\b|\^|\$)$/.test(t) && t !== '' && rnd(3) === 0) t = (t.length > 1 && !/^[\[(\\]/.test(t) ? '(?:' + t + ')' : t) + pick(['*', '+', '?', '{2}', '{1,3}', '{0,2}', '*?', '+?', '{2,}']); return t; }
function seq(d) { var s = ''; for (var i = rnd(4) + 1; i > 0; i--) s += term(d); return s; } function alt(d) { var s = seq(d); for (var i = rnd(3); i > 0; i--) s += '|' + seq(d); return s; }
function text() { var s = '', n = rnd(14); while (n-- > 0) s += pick(['a', 'b', 'c', 'A', 'B', '1', ' ', 'ab', 'abc', '\u00c4', 'K', '\n', 'S']); return rnd(5) === 0 ? s + pick(['\u0101', '\u017f', '\u212a', '\ud83d\ude00', '\ud83d']) : s; }
var made = 0; for (var n = 0; n < N; n++) { var p = alt(2), f = pick(['', '', 'g', 'y', 'i', 'gi', 'm', 's', 'u', 'iu', 'gy', 'd', 'v']), r; try { r = new RegExp(p, f); } catch (e) { print(e.name); continue; } made++; var line = [];
  for (var k = 0; k < 4; k++) { var s = text(), x = [r.test(s), li(r), show(r.exec(s)), li(r), show(s.match(r)), li(r), statics(), s.search(r), li(r), s.replace(r, '<>'), li(r), statics(), s.replace(r, "$2[$&$1]$'$`$3$$"), li(r), show(s.split(r)), li(r), statics()]; line.push(JSON.stringify(s) + x.join('^')); r.lastIndex = rnd(4); } print(p, f, line.join(' ')); }
print('made', made);
"##;

#[test]
fn generated_patterns_give_the_same() {
    let end = Instant::now() + Duration::from_secs(60);
    let mut made = 0;
    for seed in 1..=8 {
        let random = RANDOM.replace("SEED", &format!("{}", seed * 7919));
        let src = format!("{CALLS}var N = 250;{random}");
        let lines = same_lines(&format!("random {seed}"), &src, false);
        let last = lines.last().and_then(|l| l.strip_prefix("made "));
        made += last.and_then(|n| n.parse::<u32>().ok()).expect("a count");
        if Instant::now() > end {
            break;
        }
    }
    assert!(made > 150, "{made} patterns");
}

/// A hot call whose match takes too long stops when the isolate is stopped: the call in one step
/// gives up, and the steps after it throw.
#[test]
fn a_stop_ends_a_hot_call() {
    for f in [
        "r.test(s)",
        "r.exec(s)",
        "s.match(r)",
        "s.search(r)",
        "s.replace(r, '')",
        "s.split(r)",
    ] {
        let src = format!(
            "var r = /(?:a+)+b/, s = 'ab'; for (var i = 0; i < 9; i++) {f}; s = 'a'.repeat(200); {f}; print('not here');"
        );
        let start = Instant::now();
        let (r, hits) = run(&src, true, 0, Some(Duration::from_millis(100)));
        assert!(r.is_err(), "{f}: {r:?}");
        assert!(hits > 0, "{f}: the path did not run");
        assert!(start.elapsed() < Duration::from_secs(30), "{f}: too late");
    }
}

/// Long texts with many matches: the buffers grow, the matcher is asked again for each match, and
/// a text that is no multiple of anything ends in the middle of a turn.
#[test]
fn many_matches_give_the_same() {
    let src = format!(
        r##"{CALLS}
hot();
function sum(x) {{ var h = 0; x = typeof x === 'string' ? x : x === null ? 'null' : x.join('|') + x.length; for (var i = 0; i < x.length; i++) h = (h * 31 + x.charCodeAt(i)) | 0; return x.length + ':' + h; }}
for (var n of [63, 64, 65, 255, 256, 257, 1000, 5000]) for (var t of ['ab', 'a b,c', '\u0100a', '\ud83d\ude00b']) {{
  var s = t.repeat(n) + 'z';
  for (var p of ['a', '', '(?:)', '[ ,]', '(a)|(b)', '\\b', 'z$', '.', '(?=b)', '(b)?', 'ab']) for (var f of ['g', 'gu', 'gy', 'gi'])
    for (var i = 0, r = new RegExp(p, f); i < 2; i++) print(n, p, f, sum(s.match(r)), li(r), sum(s.replace(r, '')), li(r), sum(s.replace(r, '<->')), li(r), sum(s.replace(r, '$1[$&$$]')), li(r), sum(s.replace(r, '\u0101')), li(r), sum(s.split(r)), li(r), statics().length);
}}"##
    );
    let lines = same_lines("many", &src, false);
    assert_eq!(lines.len(), 8 * 4 * 11 * 4 * 2);
}

/// Texts around the bound of `match` and `split` (2^20 pieces), also with a group, which makes the
/// bound smaller. A replace has no such bound.
#[test]
fn long_texts_give_the_same() {
    let src = r##"
for (var i = 0; i < 9; i++) 'a,'.match(/,/g), 'a,'.split(/,/), 'a,'.split(/(,)/), 'a,'.replace(/,/g, '');
for (var n of [349000, 349526, 524287, 524288]) { var s = 'a,'.repeat(n), x = s.split(/(,)/);
  print(n, s.match(/,/g).length, s.split(/,/).length, x.length, x[2 * n - 1], x[2 * n], s.split(',').join(',') === s, s.split('a')[n], s.split(s).length, RegExp.leftContext.length);
  print(s.replace(/,/g, '').length, s.replace(/a/g, 'b') === 'b,'.repeat(n), s.replace(/a/g, '\u0100').length, s.replace(/(a)/g, '$1$1') === 'aa,'.repeat(n), s.replace(s, 'x'), s.replace(',' + s, 'x') === s); }
"##;
    assert_eq!(same_lines("long", src, false).len(), 8);
}

/// A search for a String in a long text stops when the isolate is stopped.
#[test]
fn a_stop_ends_a_string_search() {
    for f in ["s.replace(w, '')", "s.split(w)"] {
        let src = format!(
            "var s = 'a'.repeat(1 << 19), w = 'a'.repeat(1 << 18) + 'b'; {f}; print('not here');"
        );
        let start = Instant::now();
        let (r, _) = run(&src, true, 0, Some(Duration::from_millis(100)));
        assert!(r.is_err(), "{f}: {r:?}");
        assert!(start.elapsed() < Duration::from_secs(30), "{f}: too late");
    }
}

//! `test`, `exec`, `match`, `search`, `replace` with a string and `split` in one step (the leaf forms
//! and `Cx::regexp_test_direct`, `.._exec_direct`, `.._replace_direct`, `.._split_direct`,
//! `.._match_all_direct`, `.._next_direct`) against the spec steps.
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

/// `collect()`: a full collection.
fn collect<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.collect_garbage();
    Ok(Local::undefined())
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
            iso.register_host_function("collect", 0, collect);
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

/// The runs of `src` give the same lines, and the fast one took the path. With a `stress` above 0, also
/// one with a collection before every `stress`th allocation. Returns the lines.
fn same_lines(name: &str, src: &str, stress: u32) -> Vec<String> {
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
    if stress > 0 {
        assert_eq!(run(src, true, stress, None).0, Ok(got), "{name}: GC stress");
    }
    want
}

/// The calls and what they show. `hot` runs them until the path is taken.
const CALLS: &str = r##"
var RP = RegExp.prototype, log = [], builtin = { exec: RP.exec, match: RP[Symbol.match], test: RP.test, search: RP[Symbol.search], replace: RP[Symbol.replace], split: RP[Symbol.split], matchAll: RP[Symbol.matchAll] };
function every(s, r) { var o = [], n = 0; for (var m of s.matchAll(r)) { o.push(show(m)); if (++n > 9) break; } return o.join(';') + n; }
function show(x) { return x === null || typeof x !== 'object' ? String(x) : JSON.stringify(x) + '@' + x.index + Object.keys(x).join('') + (x.input === undefined) + JSON.stringify(x.groups) + (x.indices ? JSON.stringify(x.indices) : ''); }
function statics() { try { return [RegExp.input, RegExp.lastMatch, RegExp.lastParen, RegExp.leftContext, RegExp.rightContext, RegExp.$1, RegExp.$2].join('~'); } catch (e) { return e.name; } }
function call(f) { log = []; var x; try { x = show(f()); } catch (e) { x = e.name + ': ' + e.message; } return x + '|' + log.join() + '|' + statics(); }
function li(r) { try { var l = r.lastIndex; return typeof l + String(l); } catch (e) { return e.name; } }
function calls(name, r, s) {
  for (var i = 0; i < 3; i++) print(name, call(function () { return r.test(s); }), li(r), call(function () { return r.exec(s); }), li(r), call(function () { return s.match(r); }), li(r),
    call(function () { return s.search(r); }), li(r), call(function () { return s.replace(r, '--'); }), li(r), call(function () { return s.split(r); }), li(r), call(function () { return s.replace(r, ''); }), li(r), call(function () { return every(s, r); }), li(r));
}
function mk(f, p) { return new RegExp(p || '(a)(b)?', f || ''); }
function hot() { for (var f of ['', 'g', 'y']) { var r = mk(f), s = 'xabaab'; for (var i = 0; i < 5; i++) { call(function () { return r.test(s); }); call(function () { return r.exec(s); }); call(function () { return s.match(r); }); call(function () { return s.search(r); }); call(function () { return s.replace(r, '-'); }); call(function () { return s.split(r); }); call(function () { return every(s, r); }); } } }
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
        "another @@matchAll",
        "RP[Symbol.matchAll] = function (s) { log.push('matchAll'); return builtin.matchAll.call(this, s); };",
    ),
    (
        "an own @@matchAll",
        "r[Symbol.matchAll] = function (s) { log.push('own matchAll'); return [s]; };",
    ),
    ("no @@matchAll", "RP[Symbol.matchAll] = undefined;"),
    (
        "another next of the iterator",
        "var IP = Object.getPrototypeOf('a'.matchAll(/a/g)), next = IP.next; IP.next = function () { log.push('next'); return next.call(this); };",
    ),
    (
        "an own next of the iterators",
        "var sma = String.prototype.matchAll; String.prototype.matchAll = function (r) { var it = sma.call(this, r), n = 0; it.next = function () { log.push('own next'); return { value: null, done: ++n > 2 }; }; return it; };",
    ),
    (
        "another @@iterator",
        "Object.getPrototypeOf(Object.getPrototypeOf('a'.matchAll(/a/g)))[Symbol.iterator] = function () { log.push('iterator'); return [7][Symbol.iterator](); };",
    ),
    ("@@match false", "RP[Symbol.match] = false;"),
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
        // (Many programs with many calls.)
        lines += same_lines(name, &src, 19).len();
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
    let lines = same_lines("kinds", &src, 0);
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
        let lines = same_lines(&format!("random {seed}"), &src, 0);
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
    let lines = same_lines("many", &src, 0);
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
    assert_eq!(same_lines("long", src, 0).len(), 8);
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

/// Each form of a String as the subject: what [`FORMS`] makes is Latin-1 or UTF-16, a string of its
/// own, a slice, a slice of a slice, a rope that is flat after its first use, a rope that is not, and
/// a rope that is a copy of an atom (it was a property key).
const FORMS: &str = r##"
function forms(t) {
  var own = t.split('').join(''), long = ('-*-' + own + 'some more units').split('').join(''), rope = own.slice(0, own.length >> 1) + own.slice(own.length >> 1), used = own.slice(0, 1) + own.slice(1), key = own.slice(0, 2) + own.slice(2), o = {};
  used.charCodeAt(1); used.indexOf('zz'); o[key] = 1;
  return [own, long.slice(3, 3 + own.length), (long + '!').slice(1).slice(2).slice(0, own.length), used, rope, key, own + ''];
}
"##;

#[test]
fn each_form_of_a_string_gives_the_same() {
    let src = format!(
        r##"{CALLS}{FORMS}
hot();
var P = ['(ab)(-)?', '^x', '\\d+', 'b+', '(?:)', '[^]*', '(\\u0101|\\d)(.)', '.{{12}}', '.{{13}}', '(.{{14}})(..)', '$', 'nothing'];
for (var t of ['xab-12', 'xab-12 and more units than a short one has 34', 'x\u0101b-12', 'xab-12 and more \u0101\u0102 units than a short one has 34', '\xe4\xe5\xff-1', '\u0101', 'ab'])
  for (var p of P) for (var f of ['', 'g', 'y']) forms(t).forEach(function (s, i) {{ var r = new RegExp(p, f); calls(t.length + p + '/' + f + i, r, s); print(call(function () {{ return s.replace(r, '\u0103'); }}), call(function () {{ return s.replace(r, s); }})); }});"##
    );
    let lines = same_lines("forms", &src, 0);
    assert_eq!(lines.len(), 7 * 12 * 3 * 7 * 4);
}

/// The strings of the groups: no unit, each single Latin-1 unit (its string is made at the first use),
/// 2 to 14 units, a UTF-16 text whose piece is Latin-1 or not, and the whole text.
#[test]
fn each_length_of_a_group_gives_the_same() {
    let src = format!(
        r##"{CALLS}{FORMS}
hot();
for (var c = 0; c < 256; c++) {{ var u = String.fromCharCode(c), m = /(.|\s)=/.exec('ab' + u + '='); print(c, m[1] === u, m[1].length, m[0].charCodeAt(0), (u + '\u0101=').match(/(.|\s)\u0101/)[1] === u, 'x,y'.split(/(,)/)[1]); }}
for (var n = 0; n < 40; n++) for (var a of ['q', '\xff', '\u0101']) for (var b of ['', '\u0102']) {{
  var x = a.repeat(n), s = 'k:' + x + ';' + b, m = /k:([^;]*);(.*)/.exec(s), w = RegExp('^(' + x + ')$').exec(x);
  print(n, m[1] === x, m[2] === b, m[0].length, m.index, m.input === s, w[0] === x, w[1] === x, s.split(/[:;]/)[1] === x, s.match(/[^;]+/g)[0] === 'k:' + x, s.replace(/k:/, '') === x + ';' + b, s.replace(/;/, x) === 'k:' + x + x + b, JSON.stringify(m)); var o = {{}}; o[m[1]] = 1; print(Object.keys(o)[0] === x, m[1] + 'z' === x + 'z', m[1].length); }}
"##
    );
    let lines = same_lines("groups", &src, 5);
    assert_eq!(lines.len(), 256 + 40 * 3 * 2 * 2);
    for l in &lines[256..] {
        assert!(!l.contains("false"), "{l}");
    }
}

/// Patterns with few and with many groups (more than 100 take another way), some of which take no
/// part, in one match and as the pieces of a split.
#[test]
fn each_number_of_groups_gives_the_same() {
    let src = format!(
        r##"{CALLS}
hot();
for (var n of [1, 2, 15, 16, 17, 31, 32, 33, 98, 99, 100, 101, 130]) for (var one of ['(a)?', '(b)', '(\\d*)']) {{
  var p = ''; for (var i = 0; i < n; i++) p += i % 3 ? one : '(-)?';
  var r = new RegExp(p), y = new RegExp(p, 'y'), s = 'aab-bb-12b'.repeat(20);
  for (var t of [s, s + '\u0101', '']) calls(n + one + t.length, r, t), calls(n + one + t.length + 'y', y, t);
}}
for (n of [98, 99, 100, 101, 102, 300]) for (s of ['a,', '\u0101,', 'abcdefghijklmnop,', ',']) {{ var x = s.repeat(n), l = x.split(/,/), g = x.match(/[^,]+/g), k = x.split(','); print(n, l.length, l.join('|') === k.join('|'), l[n - 1], l[n], g && g.length, g && g.join() + ',' === x); }}
"##
    );
    let lines = same_lines("many groups", &src, 0);
    assert_eq!(lines.len(), 13 * 3 * 3 * 2 * 3 + 6 * 4);
}

/// Results that stay: none of their cells is written by a later one, and a collection finds each of
/// them whole. The rooms end at each place of a page.
#[test]
fn results_that_stay_are_whole() {
    let src = r##"
var N = NUMBER, kept = [], bad = 0, words = 'zero one two three four five six seven eight nine ten eleven twelve_and_more'.split(' ');
function text(i) { return words[i % 13] + '-' + i + '=' + words[(i * 7) % 13] + (i % 50 === 7 ? '\u0101' : '') + ';'; }
for (var i = 0; i < N; i++) { var s = text(i), m = /(\w+)-(\d+)=(\D+);(!)?/.exec(s); var r = /-/; r.n = i; if (i % 3 === 0) kept.push([i, s, m, s.split(/[-=]/), s.replace(/-\d+/, '+'), s.match(/\w+/g), r]); }
function eq(a, b) { if (a !== b) bad++; }
for (var k of kept) { var j = k[0], a = words[j % 13], b = words[(j * 7) % 13] + (j % 50 === 7 ? '\u0101' : ''), s = k[1], m = k[2];
  eq(s, text(j)); eq(m[0], s); eq(m[1], a); eq(m[2], String(j)); eq(m[3], b); eq(m[4], undefined); eq(m.length, 5); eq(m.index, 0); eq(m.input, s); eq(m.groups, undefined); eq(Object.keys(m).join(), '0,1,2,3,4,index,input,groups');
  eq(k[3].join('|'), a + '|' + j + '|' + b + ';'); eq(k[4], a + '+=' + b + ';'); eq(k[5][0], a); eq(k[5][1], String(j)); eq(k[6].n, j); eq(k[6].source, '-'); eq(k[6].lastIndex, 0); }
print('kept', kept.length, 'bad', bad);
"##;
    let many = src.replace("NUMBER", "60000");
    let lines = same_lines("results that stay", &many, 0);
    assert_eq!(lines, ["kept 20000 bad 0"]);
    let few = src.replace("NUMBER", "300");
    let lines = same_lines("a few results that stay", &few, 5);
    assert_eq!(lines, ["kept 100 bad 0"]);
}

/// One replacement around the bounds of its own way: the length of the result, a `$`, an empty
/// result, and a text or a replacement that is not Latin-1.
#[test]
fn one_replacement_gives_the_same() {
    let src = format!(
        r##"{CALLS}{FORMS}
hot();
function sum(x) {{ for (var h = 0, i = 0; i < x.length; i++) h = (h * 31 + x.charCodeAt(i)) | 0; return x.length + ':' + h; }}
for (var n of [0, 1, 2, 7, 8, 12, 13, 1000, 1019, 1020, 1021, 1022, 1023, 1024, 1025, 3000]) for (var a of ['', 'a', '\u0101'])
  for (var w of ['', 'x', '123', '$', '$&', '$$', '<$1>', '\xff', '\u0101', 'twelve units', 'thirteen unit', 'x'.repeat(33), 'x'.repeat(1024)]) {{
    var s = 'b'.repeat(n >> 1) + 'k1' + a + 'c'.repeat(n - (n >> 1));
    for (var r of [/k(\d)/, /k(\d)/y, /k(\d)/g, /k|b*k1a?c*/]) for (var i = 0; i < 2; i++) print(n, sum(s.replace(r, w)), r.lastIndex, sum(statics())); }}
for (var t of forms('kkk-1')) for (w of forms('new text')) print(t.replace(/k-/, w), t.replace(/k/g, w), t.replace(/-1/, w), t.replace(/q/, w) === t);
"##
    );
    let lines = same_lines("one replacement", &src, 0);
    assert_eq!(lines.len(), 16 * 3 * 13 * 4 * 2 + 7 * 7);
}

/// A split with a limit: each length around the number of the pieces, with pieces from groups, and
/// what is not a limit for the one step.
#[test]
fn a_split_with_a_limit_gives_the_same() {
    let src = format!(
        r##"{CALLS}{FORMS}
hot();
var P = [/,/, /(,)/, /(,)|(;)/g, /(?:)/, /()/, /,*/, /,/y, /(,)(?:)(b)?/, /$/, /q/, /[^]/u, /(?<n>,)/, /,/d];
for (var i = 0; i < 3; i++) P.forEach(function (r) {{ '1,2'.split(r, 2); }});
for (var t of ['a,b;c,,d', '\u0101,b;c,,\ud83d\ude00d', '', ',', 'x'.repeat(40) + ',' + 'y'.repeat(9)]) for (var r of P) for (var n of [1, 2, 3, 4, 5, 6, 7, 8, 9, 20, 0, -1, 2147483647, 4294967296, 1.5, NaN, '2', null, undefined, {{ valueOf: function () {{ print('valueOf'); return 2; }} }}]) {{
  r.lastIndex = 1; 'left'.match(/f(t)/); forms(t).slice(0, t ? 7 : 1).forEach(function (s) {{ var a = call(function () {{ return s.split(r, n); }}); print(String(r), String(n), a, r.lastIndex, JSON.stringify(statics())); }}); }}
var kept = 'a,b,c'.split(/,/); kept.push('more'); print('a,b,c'.split(/,/, 2).join(), 'a,b,c'.split(/,/, 3).join(), 'a,b,c'.split(/,/).join(), 'a,b,c'.split(/,/, 2).join());
"##
    );
    let lines = same_lines("split with a limit", &src, 0);
    assert!(lines.len() > 5 * 13 * 20, "{}", lines.len());
    assert_eq!(lines.last().unwrap(), "a,b a,b,c a,b,c a,b");
}

/// The steps of matchAll, with a change of the pattern object or of the prototype between two of them.
#[test]
fn each_step_of_match_all_gives_the_same() {
    let src = format!(
        r##"{CALLS}{FORMS}
hot();
function show(m) {{ return m && JSON.stringify([m, m.index, m.input === undefined, m.groups, m.indices]); }}
function all(s, r, f) {{ var it = s.matchAll(r), out = [], n = 0; for (;;) {{ if (f) f(n, it); var x = it.next(); out.push(show(x.value) + x.done); if (x.done || ++n > 9) break; }} var y = it.next(); return out.join() + show(y.value) + y.done + r.lastIndex + JSON.stringify(statics()); }}
var P = [/a/g, /(a)|(b)/g, /(?:)/g, /(?:)/gu, /b*/g, /a/gy, /(?<n>a)/g, /a/gd, /q/g, /\ud83d|$/gu];
for (var i = 0; i < 3; i++) for (var r of P) for (var t of ['abcab', '\u0101ab\ud83d\ude00', '', 'a']) for (var s of forms(t).slice(0, t.length > 1 ? 7 : 1)) {{ r.lastIndex = i; print(String(r), call(function () {{ return all(s, r); }})); }}
var R = RegExp.prototype, exec = R.exec, M = null;
function Own(p, f) {{ var r = new RegExp(p, f); r.constructor = {{}}; r.constructor[Symbol.species] = function (p, f) {{ return M = new RegExp(p, f); }}; return r; }}
var C = [
  function (n) {{ if (n === 1) M.lastIndex = 4; }}, function (n) {{ if (n === 1) M.lastIndex = {{ valueOf: function () {{ print('index'); return 2; }} }}; }},
  function (n) {{ if (n === 1) M.exec = function (s) {{ print('own exec', s); return exec.call(this, s); }}; }}, function (n) {{ if (n === 2) R.exec = function () {{ print('patched'); return null; }}; }},
  function (n) {{ if (n === 1) M.compile('b', 'g'); }}, function (n) {{ if (n === 1) M.compile('b', ''); }}, function (n) {{ if (n === 1) Object.freeze(M); }},
  function (n, it) {{ if (n === 1) M.exec = function () {{ return it.next(); }}; }}, function (n) {{ if (n === 1) M.exec = function () {{ throw new Error('thrown'); }}; }}, function (n) {{ if (n === 1) Object.setPrototypeOf(M, null); }}];
for (i = 0; i < 4; i++) C.forEach(function (f, k) {{ for (var s of ['aabab', '\u0101abab']) {{ print(k, call(function () {{ return all(s, Own('(a)|b', 'g'), f); }})); R.exec = exec; }} }});
print([...'a1b22'.matchAll(/\d/g)].map(show).join(), Array.from('xx'.matchAll(/x/g), function (m) {{ return m.index; }}).join());
"##
    );
    let lines = same_lines("steps of matchAll", &src, 0);
    assert!(lines.len() > 3 * 10 * 2 * 7, "{}", lines.len());
}

/// The RegExp objects die, and with them their shape: what the calls keep of a receiver is gone, and a
/// String, a Symbol or a BigInt is still no RegExp.
#[test]
fn calls_after_the_last_regexp_died_give_the_same() {
    let src = format!(
        r##"{CALLS}
function use() {{ for (var i = 0; i < 5; i++) {{ var r = new RegExp('a' + (i & 1), i > 2 ? 'g' : ''); call(function () {{ return [r.test('a1'), show('xa1'.match(r)), 'xa1'.search(r), 'xa1'.replace(r, 'y'), show(r.exec('a0')), 'xa1'.split(r).join(), 'xa1'.split(r, 1).join(), every('a1a1', new RegExp('a', 'g'))].join(); }}); }} }}
String.prototype.asTest = RP.test; String.prototype.asExec = RP.exec; Symbol.prototype.asExec = BigInt.prototype.asExec = RP.exec;
for (var k = 0; k < 20; k++) {{
  use(); [1, 2, 3].map(String).join(); collect(); collect();
  print(call(function () {{ return 'abcdef'.search('cd'); }}), call(function () {{ return 'abc'.match('b'); }}), call(function () {{ return 'abcabc'.replace('b', 'x'); }}), call(function () {{ return 'abcabc'.split('b', 2); }}), call(function () {{ return every('abcb', 'b'); }}));
  for (var s of ['', 'a', 'a1', 'eight un', 'more than eight units']) print(call(function () {{ return s.asTest('a'); }}), call(function () {{ return s.asExec('a'); }}));
  print(call(function () {{ return Symbol('a').asExec('a'); }}), call(function () {{ return 12n.asExec('a'); }}));
}}"##
    );
    let lines = same_lines("dead", &src, 5);
    assert_eq!(lines.len(), 20 * 7);
}

/// Matches whose result only the steps make, over and over: the matcher runs in the steps alone (a
/// debug build tests that the one step ends before it). Named groups of each number, a name twice,
/// long templates, the d flag, and a text around the bound of `match`.
#[test]
fn matches_for_the_steps_give_the_same() {
    let src = format!(
        r##"{CALLS}
hot();
for (var n of [1, 7, 8, 9, 10, 12]) for (var tail of ['', '|(?<g1>x)', '(?<z>q)?']) for (var f of ['', 'g', 'y', 'd']) {{
  var p = ''; for (var i = 1; i <= n; i++) p += '(?<g' + i + '>.)' + (i % 3 ? '' : '?');
  var r = new RegExp(p + tail, f); for (var s of ['abcdefghijklmnop', 'x', 'abcdefghijklmnop\u0101']) calls(n + tail + f + s.length, r, s);
}}
var long = 'x'.repeat(250), rope = long; for (i = 0; i < 9; i++) rope += i;
for (var r of [/b/, /(b)/g, /q/, /b/y, /q/g]) for (var w of ['$&' + long.slice(2), long + '$&12', long + '$&123', long + '$&1234', '$1\u0101', long + long, rope + '$1', long + '\u0101', long + '\u0101$`', '\u0101$'])
  for (var s of ['abcb', '\u0101bcb', 'a' + rope + 'b']) for (i = 0; i < 3; i++) print(String(r), w.length, s.length, call(function () {{ return s.replace(r, w); }}), li(r), call(function () {{ return s.replace(r, w + i); }}), li(r));
var half = 'ab'.repeat(1 << 18); for (n of [1048570, 1048575, 1048576, 1048577]) {{ s = (half + half).slice(0, n - 1) + 'z'; for (r of [/z/g, /q/g, /z$/gy]) for (i = 0; i < 2; i++) {{ var m = s.match(r); print(n, String(r), m && m.join(), li(r), RegExp.leftContext.length); }} }}
"##
    );
    let lines = same_lines("matches for the steps", &src, 0);
    assert_eq!(lines.len(), 6 * 3 * 4 * 3 * 3 + 5 * 10 * 3 * 3 + 4 * 3 * 2);
}

/// `matchAll` and its iterator: `lastIndex` of the pattern, empty matches, an iterator that is done,
/// that two loops hold, that a loop leaves early, one of another realm, and what is no iterator.
#[test]
fn match_all_gives_the_same() {
    let src = format!(
        r##"{CALLS}{FORMS}
hot();
var P = [/a/g, /(a)|(b)/g, /(?:)/g, /(?:)/gu, /(?:)/gv, /b*/g, /a/gy, /(?<n>a)(?<m>q)?/g, /a/gd, /q/g, /$/g, /\ud83d|$/gu, /a/, /a/y];
for (var i = 0; i < 4; i++) for (var r of P) for (var t of ['abcab', '\u0101ab\ud83d\ude00', '', 'a']) for (var s of forms(t).slice(0, t.length > 1 ? 7 : 1)) {{
  for (var at of [0, 1, 9, -1, 1.5, '1', 2147483647, 4294967296]) {{ r.lastIndex = at; print(String(r), i, call(function () {{ return every(s, r); }}), li(r)); }} r.lastIndex = 0;
  print(call(function () {{ return [...s.matchAll(r)].map(show).join(); }}), call(function () {{ return every(String(s), String(r.source)); }})); }}
function step(it) {{ return call(function () {{ var x = it.next(); return Object.keys(x).join() + show(x.value) + x.done; }}); }}
for (i = 0; i < 4; i++) {{
  var a = 'a1b22c333'.matchAll(/\d+/g), b = a[Symbol.iterator](); print(a === b, step(a), step(b)); for (var m of a) {{ print(show(m)); break; }} print(step(a), step(b), step(a), step(b));
  a = 'xxxx'.matchAll(/x/g); for (m of a) for (var k of a) print(m.index, k.index); print(step(a));
  var once = /x/[Symbol.matchAll]('xx'); print(step(once), step(once), step(once)); once = /q/[Symbol.matchAll]('xx'); print(step(once), step(once));
  var next = a.next; for (var v of [undefined, null, 1, 'a', {{}}, [][Symbol.iterator](), new Map().keys(), /a/g, Object.create(a), new Proxy(a, {{}})]) print(call(function () {{ return next.call(v); }}));
  a.own = 1; print(step(a)); a = Object.freeze('aa'.matchAll(/a/g)); print(step(a), step(a), step(a), step(a));
  for (v of [undefined, null, 5, true, 'a', {{}}, {{ toString: function () {{ log.push('s'); return 'a1a'; }} }}]) print(call(function () {{ return every({{ matchAll: function (r) {{ return String.prototype.matchAll.call(v, r); }} }}, /a|1|5|t/g); }}), call(function () {{ return every('a5true', v); }}));
}}
var G = createRealm(), GI = Object.getPrototypeOf(G.String.prototype.matchAll.call('a', new G.RegExp('a', 'g')));
for (i = 0; i < 4; i++) {{ a = 'aba'.matchAll(/a/g); var c = G.String.prototype.matchAll.call('aba', /a/g), d = String.prototype.matchAll.call('aba', new G.RegExp('a', 'g'));
  print(call(function () {{ var x = GI.next.call(a); return x instanceof Object + show(x.value) + (x.value instanceof Array); }}), call(function () {{ var x = next.call(c); return x instanceof Object + show(x.value) + (x.value instanceof Array); }}), Object.getPrototypeOf(c) === GI, Object.getPrototypeOf(d) === GI, step(c), step(d)); }}
var kept = [], bad = 0; for (i = 0; i < 400; i++) kept.push('k' + i + ',v' + i, 'k' + i + ',v' + i, ('k' + i + ',v' + i).matchAll(/(\w)(\d+)/g)); collect();
for (i = 0; i < 400; i++) {{ a = [...kept[3 * i + 2]]; if (a.length !== 2 || a[1][2] !== String(i) || a[0].input !== kept[3 * i]) bad++; }} print('bad', bad);
"##
    );
    let lines = same_lines("matchAll", &src, 0);
    assert!(lines.len() > 4 * 14 * 16 * 9, "{}", lines.len());
    assert_eq!(lines.last().map(String::as_str), Some("bad 0"));
}

/// The one step answers each call of a hot loop, also in the forms that make a RegExp from a String, and
/// one `next` of matchAll is one step.
#[test]
fn hot_calls_are_one_step_each() {
    let hits = |f: &str, n: u32| {
        let src = format!(
            "var r = /b(c)?/, g = /b/g, s = 'abcb', w = '\\u0101bcb', x; for (var i = 0; i < {n}; i++) {f}; print(x);"
        );
        run(&src, true, 0, None).1
    };
    for (f, each) in [
        ("x = r.exec(s)", 1),
        ("x = s.match('b')", 1),
        ("x = s.match('q')", 1),
        ("x = s.search('b')", 1),
        ("x = s.search('q')", 1),
        ("x = s.split(r, 1)", 1),
        ("x = w.replace(r, '$1')", 1),
        ("x = ('a' + i + 'b').replace(r, '-')", 1),
        // The copy of the pattern, 2 matches and the end.
        ("for (var m of s.matchAll(g)) x = m", 4),
    ] {
        let more = hits(f, 300) - hits(f, 100);
        assert_eq!(more, 200 * each, "{f}");
    }
}

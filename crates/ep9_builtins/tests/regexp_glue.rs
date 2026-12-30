//! RX-GLUE-FAST: the RegExp glue fast paths against node. The ep9_vm glue (regexp.rs, the
//! section "the glue caches") and the `Cx` methods `regexp_last_index`, `regexp_set_last_index`,
//! `regexp_exec_is_builtin`, `regexp_symbol_method` and `regexp_match_array` skip spec steps
//! under guards; the spec steps stay beside them. One JS case per guard edge, each with node
//! v26.13.1's lines for the same script (`print` = the arguments' ToString joined by spaces) and
//! the hits of the 4 FASTDIFF Switch rows of the glue in that run (ep9_vm feature
//! `fastdiff-hits`, on in this crate's tests):
//!
//! ```text
//! regexp-literal     a new RegExp object from the cached shape (lastIndex in-object) and flags text
//! regexp-last-index  a Get or Set of lastIndex on a RegExp object in its own field
//! regexp-method-get  Get(R, "exec") or Get(R, @@method) read on %RegExp.prototype% with no walk
//! regexp-result      a match result (no named group) from the cached shape, fields stored in place
//! ```
//!
//! Each case also runs under GC stress (a collection before every allocation, then the heap
//! verifier: the glue caches are emptied at each collection) and with the human fast paths off
//! (`Cx::set_human_fast_paths(false)`: the spec steps, 0 hits); the lines are the same.
//!
//! A second test runs the same way on host objects of class RegExp with no `lastIndex`
//! (`slotRegExp`; Codex review round 1 of RX-GLUE-FAST, finding 1).

use std::cell::RefCell;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::abi::ObjectClass;
use ep9_vm::{
    Args, BatchEnd, BuiltinId, Cx, IntrinsicId, Isolate, IsolateConfig, JsResult, Local,
    MatchBatch, RegExpIds, RegExpUse, TerminateHandle,
};

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static TERM: RefCell<Option<TerminateHandle>> = const { RefCell::new(None) };
}

/// `hostRegExp(pattern, flags, bits)`: a host-created `ObjectClass::RegExp` with initialized
/// VM slots (`SOURCE`, `FLAGS`, `RECORD`, `MATCHER=undefined`, `REALM=undefined`) and
/// `%RegExp.prototype%`, without a non-configurable `lastIndex`, so tests can install a
/// `lastIndex` setter that fires AFTER `Cx::regexp_exec` succeeds and BEFORE
/// `apply_record_template` runs.
fn host_regexp<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let pat = cx.to_string(args.get(0))?;
    let flg = cx.to_string(args.get(1))?;
    let bits = cx.to_int32(args.get(2))?;
    let proto = cx.intrinsic(IntrinsicId::RegExpPrototype).value();
    let o = cx.new_object_with_slots(proto, ObjectClass::RegExp, 5);
    cx.set_slot(o, ObjectClass::RegExp, 0, pat)?;
    cx.set_slot(o, ObjectClass::RegExp, 1, flg)?;
    cx.set_slot(o, ObjectClass::RegExp, 2, Local::int32(bits))?;
    Ok(o.into())
}

/// `stop()`: requests termination of the current isolate; the next interrupt poll stops it.
fn stop<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    TERM.with(|t| t.borrow().as_ref().expect("TERM set").terminate());
    Ok(Local::undefined())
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

/// `slotRegExp()`: a new object of class RegExp with `%RegExp.prototype%` and no internal
/// slots, made by the public `Cx::new_object_with_slots` (an embedder may do so). It has no
/// own property, so no own `lastIndex`; JS cannot make such an object (RegExpAlloc defines
/// `lastIndex` first, and it is not configurable).
fn slot_regexp<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let proto = cx.intrinsic(IntrinsicId::RegExpPrototype);
    let o = cx.new_object_with_slots(proto, ObjectClass::RegExp, 0);
    Ok(o.into())
}

/// `hostSourceRegExp(pattern, useProto, slots)`: a host-created `ObjectClass::RegExp` with
/// `slots` internal slots (at least 1) and slot 0 (`SOURCE`) set to `pattern`, with either
/// `%RegExp.prototype%` or `null` prototype (Codex round 1 finding 1).
fn host_source_regexp<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let pat = cx.to_string(args.get(0))?;
    let use_proto = cx.to_boolean(args.get(1));
    let slots = cx.to_uint32(args.get(2))? as usize;
    let proto = if use_proto {
        cx.intrinsic(IntrinsicId::RegExpPrototype).value()
    } else {
        Local::null()
    };
    let o = cx.new_object_with_slots(proto, ObjectClass::RegExp, slots);
    if slots > 0 {
        cx.set_slot(o, ObjectClass::RegExp, 0, pat)?;
    }
    Ok(o.into())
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

/// The ids that `uses` compares with: the same for each isolate.
static IDS: std::sync::OnceLock<RegExpIds> = std::sync::OnceLock::new();

/// `uses(rx)`: the letters of the uses for which `Cx::regexp_fast` lets a builtin skip the steps
/// on `rx`: Exec, Test, Match, matchAll, Replace, Search, sPlit; then the flag bits and `lastIndex`.
/// `uses(rx, global)`: the same, asked in the realm of `global` (from `createRealm`).
/// `uses(0, ...functions)` first: the 16 builtin functions of [`RegExpIds`], in its order.
fn uses<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if args.len() > 2 {
        if IDS.get().is_some() {
            return Ok(Local::undefined());
        }
        let id = |i: usize| -> BuiltinId {
            (0..BuiltinId::BLOCKS)
                .flat_map(|b| (0..BuiltinId::PER_BLOCK).map(move |i| (b as u8, i as u16)))
                .map(|(b, i)| BuiltinId::new(b, i))
                .find(|&id| cx.is_builtin(args.get(i), id))
                .unwrap_or_else(|| panic!("argument {i} is no builtin"))
        };
        let ids = RegExpIds {
            exec: id(1),
            flags: std::array::from_fn(|i| id(2 + i)),
            species: id(11),
            match_: id(12),
            match_all: id(13),
            replace: id(14),
            search: id(15),
            split: id(16),
        };
        IDS.set(ids).expect("set once");
        return Ok(Local::undefined());
    }
    let ids = IDS.get().expect("the ids are set");
    let rx = args.get(0);
    let ask = |cx: &mut Cx<'s>| {
        let mut out = String::new();
        let mut state = None;
        for (letter, u) in [
            ('E', RegExpUse::Exec),
            ('T', RegExpUse::Test),
            ('M', RegExpUse::Match),
            ('A', RegExpUse::MatchAll),
            ('R', RegExpUse::Replace),
            ('S', RegExpUse::Search),
            ('P', RegExpUse::Split),
        ] {
            if let Some(f) = cx.regexp_fast(rx, ids, u) {
                out.push(letter);
                state = Some((f.flags(), f.last_index()));
            }
        }
        if let Some((flags, last_index)) = state {
            out.push_str(&format!(" {flags} {last_index}"));
        }
        Ok(out)
    };
    let out = match args.get(1).as_object() {
        Some(global) => cx.with_realm(global, ask)?,
        None => ask(cx)?,
    };
    Ok(cx.new_string(&out)?.value())
}

/// `batch(rx, s)`: the spans of the matches of `rx` in `s` from `Cx::regexp_exec_batch`, as text.
fn batch<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rx = args.get(0).as_object().expect("a RegExp");
    let s = cx.to_string(args.get(1))?;
    let (mut b, mut at, mut out) = (MatchBatch::new(), 0, Vec::new());
    loop {
        let end = cx.regexp_exec_batch(rx, s, at, &mut b)?;
        out.extend((0..b.len()).map(|m| format!("{}-{}", b.whole(m).0, b.whole(m).1)));
        match end {
            BatchEnd::Done => break,
            BatchEnd::More(next) => at = next,
        }
    }
    Ok(cx.new_string(&out.join(" "))?.value())
}

/// The FASTDIFF Switch rows of the glue, in the order of a case's hit counts.
const ROWS: [&str; 4] = [
    "regexp-literal",
    "regexp-last-index",
    "regexp-method-get",
    "regexp-result",
];

/// Runs `src` on a fresh isolate (GC stress if `stress`; the human fast paths on if `on`; the
/// host functions `print` and `slotRegExp`) on its own thread: the printed lines, or the
/// uncaught exception as "Name: message", and the hits of [`ROWS`] in the run (the counters
/// are per thread). Then collects and verifies the heap.
fn run(src: &str, on: bool, stress: bool) -> (Result<Vec<String>, String>, [u64; 4]) {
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
                    gc_stress: u32::from(stress),
                    verify_after_gc: stress,
                    ..HeapConfig::default()
                },
                builtins: Some(&ep9_builtins::TABLE),
                ..IsolateConfig::default()
            })
            .expect("an isolate");
            iso.register_host_function("print", 1, print);
            iso.register_host_function("slotRegExp", 0, slot_regexp);
            iso.register_host_function("hostSourceRegExp", 3, host_source_regexp);
            iso.register_host_function("createRealm", 0, create_realm);
            iso.register_host_function("uses", 1, uses);
            iso.register_host_function("batch", 2, batch);
            OUT.with(|o| o.borrow_mut().clear());
            let _ = ep9_vm::internals::take_fastdiff_hits();
            let r = iso.with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                let r = cx.run_script(unit, "case.js").map(|_| ());
                cx.set_human_fast_paths(true);
                r
            });
            let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
            let all = ep9_vm::internals::take_fastdiff_hits();
            let hits = ROWS.map(|row| all.iter().find(|(n, _)| *n == row).map_or(0, |&(_, n)| n));
            iso.collect_garbage();
            iso.verify_heap().expect("a valid heap");
            (r.map(|_| out).map_err(|e| e.message), hits)
        })
        .expect("a thread")
        .join()
        .expect("no panic")
}

/// One case per guard edge of the glue (the module doc): a literal evaluated again, each flag
/// set, a subclass and another prototype, `compile`; lastIndex in global and sticky loops, the
/// values ToLength converts, `valueOf` (also one that makes lastIndex read-only before the
/// Set), a frozen RegExp, a read-only lastIndex, dictionary mode, @@search's restore, empty
/// matches in unicode mode, a replacer that sets lastIndex, a receiver that is not a RegExp,
/// matchAll; the builtin exec, an own exec, `RegExp.prototype.exec` stored, a getter, deleted,
/// on `Object.prototype`, an exec that returns a non-object, subclasses; @@match, @@replace,
/// @@split and @@search stored, a getter, own, null and not callable; IsRegExp and
/// SpeciesConstructor; the result's elements, keys and attributes, more than 3 groups, the d
/// flag, named groups (the spec steps), a result changed after it is made, accessors on
/// `Array.prototype`, many results across collections, UTF-16; the flags getters changed after
/// use; many patterns and flag sets; the legacy static values. Each with node v26.13.1's lines
/// and the hits of [`ROWS`]; then under GC stress (the same lines and hits) and with the fast
/// paths off (the same lines, 0 hits).
#[test]
fn the_regexp_glue_gives_the_lines_of_node_on_each_guard_edge() {
    #[rustfmt::skip]
    let cases: &[(&str, &str, &[&str], [u64; 4])] = &[
        (
            "a literal evaluated twice: two objects, one own lastIndex each",
            r#"function f() { return /ab+c/gi; } var a = f(), b = f();
var d = Object.getOwnPropertyDescriptor(a, 'lastIndex');
print(a === b, a.source, a.flags, Object.getOwnPropertyNames(a).join(), d.value, d.writable, d.enumerable, d.configurable);
a.lastIndex = 4; print(a.lastIndex, b.lastIndex, a.test('xabbc'), b.test('xABC'), a.lastIndex, b.lastIndex);"#,
            &["false ab+c gi lastIndex 0 true false false", "4 0 false true 0 4"],
            [2, 2, 2, 0],
        ),
        (
            "each flag set of a literal and of the constructor",
            r#"var t = [/a/, /a/d, /a/g, /a/i, /a/m, /a/s, /a/u, /a/v, /a/y, /a/dgimsuy, /a/gimsvy, new RegExp('a', 'ysmigd'), RegExp(/a/gi), new RegExp(/a/m, 'g')];
print(t.map(function (r) { return r.flags; }).join('|'));
print(t.map(function (r) { return r.global + '' + r.sticky + r.unicode + r.hasIndices; }).join('|'));"#,
            &["|d|g|i|m|s|u|v|y|dgimsuy|gimsvy|dgimsy|gi|g", "falsefalsefalsefalse|falsefalsefalsetrue|truefalsefalsefalse|falsefalsefalsefalse|falsefalsefalsefalse|falsefalsefalsefalse|falsefalsetruefalse|falsefalsefalsefalse|falsetruefalsefalse|truetruetruetrue|truetruefalsefalse|truetruefalsetrue|truefalsefalsefalse|truefalsefalsefalse"],
            [15, 0, 2, 0],
        ),
        (
            "a literal in a loop with two flag sets keeps each program",
            r#"var s = []; for (var i = 0; i < 6; i++) { var r = i % 2 ? /a(b)?/i : /a(b)?/; s.push(r.test('A'), (r.exec('xAB') || ['-'])[0]); } print(s.join());"#,
            &["false,-,true,AB,false,-,true,AB,false,-,true,AB"],
            [6, 0, 6, 3],
        ),
        (
            "a subclass instance and an object of another prototype",
            r#"class R extends RegExp {} var r = new R('a(b)', 'g'); var m = r.exec('xab');
print(Object.getPrototypeOf(r) === R.prototype, r.lastIndex, m.index, m[1], Object.getOwnPropertyNames(r).join());
function F() {} F.prototype = Object.create(RegExp.prototype); var o = Reflect.construct(RegExp, ['b', 'y'], F);
print(Object.getPrototypeOf(o) === F.prototype, o.flags, o.test('b'), o.lastIndex);"#,
            &["true 3 1 b lastIndex", "true y true 1"],
            [2, 4, 0, 1],
        ),
        (
            "compile on a literal",
            r#"var r = /a/g; r.lastIndex = 3; r.compile('b+', 'i'); print(r.source, r.flags, r.lastIndex, r.test('xBB'), r.lastIndex);"#,
            &["b+ i 0 true 0"],
            [1, 1, 1, 0],
        ),
        (
            "a global exec loop and a sticky exec",
            r#"var r = /a(\d)?/g, s = 'a1xa2aa3', out = [], m; while ((m = r.exec(s)) !== null) out.push(m[0] + '@' + m.index + ':' + r.lastIndex); print(out.join(), r.lastIndex);
var y = /b/y; y.lastIndex = 1; print(y.exec('abc').index, y.lastIndex, y.exec('abc'), y.lastIndex, y.test('b'), y.lastIndex);"#,
            &["a1@0:2,a2@3:5,a@5:6,a3@6:8 0", "1 2 null 0 true 1"],
            [2, 8, 1, 5],
        ),
        (
            "lastIndex values that ToLength converts",
            r#"var r = /a/g, out = [];
[1.5, -1, -0, NaN, '1', '0x1', 2 ** 53, Infinity, null, undefined, true].forEach(function (v) { r.lastIndex = v; out.push(r.test('aa') + ':' + r.lastIndex); });
print(out.join());"#,
            &["true:2,true:1,true:1,true:1,true:2,true:2,false:0,false:0,true:1,true:1,true:2"],
            [1, 22, 11, 0],
        ),
        (
            "a lastIndex with valueOf, also on a regexp that is not global",
            r#"var o = /a/; o.lastIndex = { valueOf: function () { print('valueOf 1'); return 5; } }; print(o.test('a'), typeof o.lastIndex);
var g = /a/g; g.lastIndex = { valueOf: function () { print('valueOf 2'); return 1; } }; print(g.test('aa'), g.lastIndex);"#,
            &["valueOf 1", "true object", "valueOf 2", "true 2"],
            [2, 3, 2, 0],
        ),
        (
            "valueOf makes lastIndex read-only before the Set",
            r#"var g = /a/g; g.lastIndex = { valueOf: function () { Object.defineProperty(g, 'lastIndex', { writable: false }); return 0; } };
try { g.exec('a'); print('no throw'); } catch (e) { print(e.name, typeof g.lastIndex); }"#,
            &["TypeError object"],
            [1, 1, 0, 0],
        ),
        (
            "a frozen regexp: global throws at the Set, non-global runs",
            r#"var f = Object.freeze(/a/g); try { f.exec('a'); } catch (e) { print(e.name); }
var n = Object.freeze(/(a)/); print(n.exec('xa').index, n.test('a'), 'xa'.search(n), 'xa'.replace(n, 'b'), Object.isFrozen(n));
var z = Object.freeze(/a/); z.lastIndex; try { print('xa'.match(z)[0]); } catch (e) { print(e.name); }"#,
            &["TypeError", "1 true 1 xb true", "a"],
            [3, 8, 0, 2],
        ),
        (
            "lastIndex defined read-only",
            r#"var g = /a/g; Object.defineProperty(g, 'lastIndex', { value: 0, writable: false }); try { 'aa'.match(g); } catch (e) { print(e.name); }
try { 'aa'.replace(g, 'b'); } catch (e) { print(e.name); } var n = /a/; Object.defineProperty(n, 'lastIndex', { writable: false }); print(n.test('a'), 'a'.match(n)[0]);"#,
            &["TypeError", "TypeError", "true a"],
            // (a read-only `lastIndex` leaves a fast shape: no own `exec`, so the method is read)
            [2, 2, 5, 1],
        ),
        (
            "a regexp in dictionary mode keeps its lastIndex",
            r#"var r = /a/g; for (var i = 0; i < 30; i++) r['p' + i] = i; for (var i = 0; i < 30; i += 2) delete r['p' + i];
r.lastIndex = 1; print(r.exec('aaa').index, r.lastIndex, r.test('aaa'), r.lastIndex, Object.getOwnPropertyNames(r).length);"#,
            &["1 2 true 3 16"],
            [1, 4, 0, 1],
        ),
        (
            "@@search restores lastIndex",
            r#"var r = /b/g; r.lastIndex = 5; print('abc'.search(r), r.lastIndex);
var t = /b/; t.lastIndex = -0; print(Object.is(t.lastIndex, -0), 'abc'.search(t), Object.is(t.lastIndex, -0));
var o = { valueOf: function () { print('not called'); return 1; } }; var u = /c/; u.lastIndex = o; print('abc'.search(u), u.lastIndex === o);
var f = Object.freeze(/b/); f.lastIndex; try { print('abc'.search(f)); } catch (e) { print(e.name); }"#,
            &["1 5", "true 1 true", "2 true", "1"],
            [4, 13, 5, 0],
        ),
        (
            "@@match and @@replace step past empty matches, in unicode mode too",
            r#"print('a\u{1F600}b'.match(/(?:)/gu).length, 'a\u{1F600}b'.match(/(?:)/g).length, 'abc'.replace(/x*/g, '-'), '\u{1F600}'.replace(/(?:)/gu, '|'));"#,
            &["4 5 -a-b-c- |😀|"],
            [4, 0, 4, 0],
        ),
        (
            "@@replace with a function that changes lastIndex",
            r#"var r = /a/g; print('aaaa'.replace(r, function (m, i) { r.lastIndex = 0; return i; }), r.lastIndex);"#,
            &["0123 0"],
            [1, 0, 1, 0],
        ),
        (
            "@@match on an object that is not a regexp: its lastIndex accessors run",
            r#"var o = { flags: 'g', n: 0, get lastIndex() { print('get', this.n); return this.n; }, set lastIndex(v) { print('set', v); this.n = v; },
  exec: function (s) { if (this.n >= 2) return null; this.n++; return [this.n === 1 ? '' : 'x']; } };
print(RegExp.prototype[Symbol.match].call(o, 'ab').join('|'));"#,
            &["set 0", "get 1", "set 2", ""],
            [0, 0, 0, 0],
        ),
        (
            "matchAll copies lastIndex to its matcher",
            r#"var r = /a/g; r.lastIndex = 2; print([...'aaaa'.matchAll(r)].map(function (m) { return m.index; }).join(), r.lastIndex);"#,
            &["2,3 2"],
            // (A step after the first two is one call, with the checks of `regexp-direct`.)
            [2, 4, 4, 2],
        ),
        (
            "the builtin exec: test, match, replace, search, split",
            r#"print(/a/.test('ba'), 'xab'.match(/a(b)/).join(), 'aXa'.replace(/a/g, 'b'), 'xa'.search(/a/), 'a,b,,c'.split(/,/).join('|'), 'aba'.match(/a/g).join());"#,
            &["true ab,b bXb 1 a|b||c a,a"],
            // Each operation takes `regexp-direct` or `regexp-batch` (`regexp/fast.rs`): no
            // splitter object, no lastIndex step, and @@match read by split only.
            [6, 0, 7, 1],
        ),
        (
            "an own exec on the regexp is called",
            r#"var r = /a/; r.exec = function (s) { print('own exec', s); return null; }; print(r.test('a'), 'a'.match(r), 'a'.replace(r, 'b'), 'a'.search(r));"#,
            &["own exec a", "own exec a", "own exec a", "own exec a", "false null a -1"],
            [1, 2, 0, 0],
        ),
        (
            "RegExp.prototype.exec replaced by a store, then put back",
            r#"var saved = RegExp.prototype.exec; RegExp.prototype.exec = function (s) { print('user exec', s); return saved.call(this, s); };
print(/a/.test('a'), 'ab'.match(/b/)[0], 'abab'.replace(/b/g, 'X'), 'xa'.search(/a/));
RegExp.prototype.exec = saved; print(/a/.test('a'), 'ab'.match(/b/)[0]);"#,
            &["user exec a", "user exec ab", "user exec abab", "user exec abab", "user exec abab", "user exec xa", "true b aXaX 1", "true b"],
            [6, 6, 5, 6],
        ),
        (
            "RegExp.prototype.exec as a getter",
            r#"var saved = RegExp.prototype.exec; Object.defineProperty(RegExp.prototype, 'exec', { get: function () { print('get exec'); return saved; }, configurable: true });
print(/a/.test('a'), 'b'.replace(/b/, 'c')); Object.defineProperty(RegExp.prototype, 'exec', { value: saved, writable: true, configurable: true }); print(/a/.test('a'));"#,
            &["get exec", "get exec", "true c", "true"],
            [3, 2, 2, 0],
        ),
        (
            "RegExp.prototype.exec deleted, then on Object.prototype",
            r#"var saved = RegExp.prototype.exec; delete RegExp.prototype.exec; print(/a/.test('a'), 'xa'.search(/a/), 'a'.replace(/a/, 'b'));
Object.prototype.exec = function () { print('Object.prototype.exec'); return null; }; print(/a/.test('a'));
delete Object.prototype.exec; RegExp.prototype.exec = saved; print(/a/.test('a'));"#,
            &["true 1 b", "Object.prototype.exec", "false", "true"],
            [5, 5, 3, 0],
        ),
        (
            "exec that returns a non-object",
            r#"var r = /a/; r.exec = function () { return 1; }; try { r.test('a'); } catch (e) { print(e.name); } r.exec = 5; print(r.test('a'));"#,
            &["TypeError", "true"],
            [1, 1, 0, 0],
        ),
        (
            "a subclass with and without its own exec",
            r#"class A extends RegExp { exec(s) { print('A.exec'); return super.exec(s); } } class B extends RegExp {}
print(new A('a').test('a'), 'xa'.match(new A('a')).index, new B('a', 'g').test('a'), 'aa'.replace(new B('a', 'g'), 'b'));"#,
            &["A.exec", "A.exec", "true 1 true bb"],
            [4, 11, 0, 2],
        ),
        (
            "Symbol.match and Symbol.replace replaced by stores, a getter, an own method",
            r#"var m = RegExp.prototype[Symbol.match]; RegExp.prototype[Symbol.match] = function (s) { print('user match', s); return m.call(this, s); };
print('ab'.match(/b/)[0]); RegExp.prototype[Symbol.match] = m; print('ab'.match(/b/)[0]);
var rp = RegExp.prototype[Symbol.replace]; Object.defineProperty(RegExp.prototype, Symbol.replace, { get: function () { print('get replace'); return rp; }, configurable: true });
print('ab'.replace(/b/, 'c')); Object.defineProperty(RegExp.prototype, Symbol.replace, { value: rp, writable: true, configurable: true });
var r = /b/; r[Symbol.split] = function (s, l) { return ['own split', s, l]; }; print('abc'.split(r, 2).join());
var se = RegExp.prototype[Symbol.search]; RegExp.prototype[Symbol.search] = null; try { 'abc'.search(/c/); } catch (e) { print(e.name, 'null'); }
RegExp.prototype[Symbol.search] = 5; try { 'abc'.search(/c/); } catch (e) { print(e.name, 5); } RegExp.prototype[Symbol.search] = se; print('abc'.search(/c/));"#,
            &["user match ab", "b", "b", "get replace", "ac", "own split,abc,2", "TypeError null", "TypeError 5", "2"],
            [8, 5, 16, 2],
        ),
        (
            "IsRegExp and SpeciesConstructor read the well-known symbols",
            r#"try { 'abc'.startsWith(/a/); } catch (e) { print(e.name); } var o = /a/; o[Symbol.match] = false; print('/a/'.startsWith(o));
class S extends RegExp { static get [Symbol.species]() { print('species'); return RegExp; } } print('a,b'.split(new S(',')).join('|'));"#,
            &["TypeError", "true", "species", "a|b"],
            [5, 0, 1, 0],
        ),
        (
            "an exec result: elements, keys, attributes, length",
            r#"var m = /(a)|(b)/.exec('xb'); var d = Object.getOwnPropertyDescriptor(m, 'index');
print(m.length, m[0], m[1], m[2], m.index, m.input, m.groups, Array.isArray(m), Object.getPrototypeOf(m) === Array.prototype);
print(Object.keys(m).join(), Object.getOwnPropertyNames(m).join(), d.writable, d.enumerable, d.configurable, JSON.stringify(m));"#,
            &["3 b undefined b 1 xb undefined true true", "0,1,2,index,input,groups 0,1,2,length,index,input,groups true true true [\"b\",null,\"b\"]"],
            [1, 0, 0, 1],
        ),
        (
            "a result with more than 3 groups and a long capture",
            r#"var long = 'q'.repeat(40); var m = new RegExp('(a)(b)(c)(d)(e)(' + long + ')?(z)?').exec('_abcde' + long);
print(m.length, m.slice(1, 6).join(''), m[6].length, m[7], m.index, Object.keys(m).length);"#,
            &["8 abcde 40 undefined 1 11"],
            [1, 0, 0, 1],
        ),
        (
            "the d flag: indices",
            r#"var m = /(x)(y)?/d.exec('axy'); var d = Object.getOwnPropertyDescriptor(m, 'indices');
print(JSON.stringify(m), JSON.stringify(m.indices), m.indices.groups, Object.keys(m).join(), d.writable, d.enumerable, d.configurable);
var g = /(z)?/dg.exec('a'); print(JSON.stringify(g.indices), g.indices.length);"#,
            &["[\"xy\",\"x\",\"y\"] [[1,3],[1,2],[2,3]] undefined 0,1,2,index,input,groups,indices true true true", "[[0,0],null] 2"],
            [2, 1, 0, 2],
        ),
        (
            "named groups, with and without the d flag",
            r#"var n = /(?<k>x)(y)?(?<j>z)?/.exec('axy'); print(JSON.stringify(n), JSON.stringify(n.groups), Object.getPrototypeOf(n.groups), Object.keys(n).join());
var q = /(?<k>x)/d.exec('ax'); print(JSON.stringify(q.indices), JSON.stringify(q.indices.groups), Object.keys(q).join());
print('2024-12'.replace(/(?<y>\d+)-(?<m>\d+)/, '$<m>/$<y>'), JSON.stringify('ab'.match(/(?<c>a)|(?<c>b)/).groups));"#,
            &["[\"xy\",\"x\",\"y\",null] {\"k\":\"x\"} null 0,1,2,3,index,input,groups", "[[1,2],[1,2]] {\"k\":[1,2]} 0,1,index,input,groups,indices", "12/2024 {\"c\":\"a\"}"],
            [4, 1, 3, 2],
        ),
        (
            "a result changed after it is made",
            r#"var m = /a(b)/.exec('ab'); m.index = 5; m.push('x'); m.foo = 1; delete m.input; m[0] = 'z';
print(JSON.stringify(m), m.index, m.foo, 'input' in m, m.length, Object.keys(m).join());
var k = /a(b)/.exec('ab'); Object.freeze(k); print(Object.isFrozen(k), k.index, k[1]);"#,
            &["[\"z\",\"b\",\"x\"] 5 1 false 3 0,1,2,index,groups,foo", "true 0 b"],
            [2, 0, 0, 2],
        ),
        (
            "setters and getters on Array.prototype do not run",
            r#"Object.defineProperty(Array.prototype, 'index', { set: function () { print('setter'); }, get: function () { return 'proto'; }, configurable: true });
Object.defineProperty(Array.prototype, '0', { set: function () { print('setter 0'); }, configurable: true });
var m = /(b)/.exec('abc'); print(m.index, m[0], m.length, Object.keys(m).join());
delete Array.prototype.index; delete Array.prototype[0]; print([].index, /c/.exec('abc').index);"#,
            &["1 b 2 0,1,index,input,groups", "undefined 2"],
            [2, 0, 0, 2],
        ),
        (
            "many results kept across collections",
            r#"var keep = []; for (var i = 0; i < 300; i++) keep.push(/(\d+)-(\w)/.exec('n' + i + '-' + 'abc'[i % 3]));
var bad = 0; for (var i = 0; i < 300; i++) { var m = keep[i]; if (m[1] !== String(i) || m[2] !== 'abc'[i % 3] || m.index !== 1 || m.input !== 'n' + i + '-' + 'abc'[i % 3]) bad++; }
print(keep.length, bad, keep[299].join());"#,
            &["300 0 299-c,299,c"],
            [300, 0, 0, 300],
        ),
        (
            "UTF-16 subjects and surrogate pairs",
            r#"var m = /(\u{1F600})(.)/u.exec('x\u{1F600}y\u{1F601}'); print(m.index, m[1].length, m[2], m.input.length);
var g = /\u{1F600}/gu; g.lastIndex = 2; print(g.exec('x\u{1F600}\u{1F600}').index, g.lastIndex);"#,
            &["1 2 y 6", "1 3"],
            [2, 1, 0, 2],
        ),
        (
            "the flags getters changed after use",
            r#"print('aXa'.replace(/a/g, 'b')); var gl = Object.getOwnPropertyDescriptor(RegExp.prototype, 'global').get;
Object.defineProperty(RegExp.prototype, 'global', { get: function () { print('global getter'); return gl.call(this); }, configurable: true });
print('aXa'.replace(/a/g, 'b'), 'aa'.match(/a/g).length);
Object.defineProperty(RegExp.prototype, 'flags', { get: function () { print('flags getter'); return ''; }, configurable: true }); print('aXa'.replace(/a/g, 'b'));"#,
            &["bXb", "global getter", "global getter", "bXb 2", "flags getter", "bXa"],
            [4, 16, 17, 0],
        ),
        (
            "many patterns, one text with several flag sets, SyntaxErrors",
            r#"var ok = 0; for (var r = 0; r < 2; r++) for (var i = 0; i < 300; i++) { var p = new RegExp('p' + i + '(x)?', i % 2 ? 'g' : ''); if (p.test('p' + i) && !p.test('p' + (i + 1) + 'q')) ok++; }
var s = 'a.c'; var A = new RegExp(s), B = new RegExp(s, 'i'), C = new RegExp(s, 'g');
print(ok, A.test('ABC'), B.test('ABC'), C.test('abc'), C.lastIndex);
for (var i = 0; i < 2; i++) { try { new RegExp('('); } catch (e) { print(e.name); } }"#,
            &["600 false true true 3", "SyntaxError", "SyntaxError"],
            // 603 objects, and the two that a SyntaxError drops: RegExpAlloc runs before the compile.
            [605, 601, 1203, 0],
        ),
        (
            "the legacy static values after the glue paths",
            r#"/(b)(c)/.exec('abcd'); print(RegExp.$1, RegExp.$2, RegExp.lastMatch, RegExp.leftContext, RegExp.rightContext, RegExp.input);
'xyz'.replace(/(y)/g, 'Y'); print(RegExp.$1, RegExp.lastParen); 'qrs'.match(/r/); print(RegExp.lastMatch, RegExp['$`']);"#,
            &["b c bc a d abcd", "y y", "r q"],
            [3, 0, 2, 2],
        ),
    ];
    let print_hits = std::env::var_os("EP9_RXG_PRINT_HITS").is_some();
    for &(name, src, want, hits) in cases {
        let want: Vec<String> = want.iter().map(|l| l.to_string()).collect();
        let (out, got) = run(src, true, false);
        if print_hits {
            println!("HITS {got:?} {name}");
            continue;
        }
        assert_eq!(out, Ok(want.clone()), "{name}");
        assert_eq!(got, hits, "{name}: hits of {ROWS:?}");
        let (out, got) = run(src, true, true);
        assert_eq!(out, Ok(want.clone()), "{name}: GC stress");
        assert_eq!(got, hits, "{name}: hits under GC stress");
        let (out, got) = run(src, false, false);
        assert_eq!(out, Ok(want), "{name}: fast paths off");
        assert_eq!(got, [0; 4], "{name}: hits with the fast paths off");
    }
}

/// Codex review round 1 of RX-GLUE-FAST, finding 1: a host object of class RegExp
/// (`slotRegExp`: `%RegExp.prototype%`, no internal slots) whose sole own property is `exec`,
/// `Symbol.match` or `Symbol.split`. The guard of `regexp-method-get` must see that this key is
/// not `lastIndex`, so the Get finds the own method and calls it, as the spec steps do (and as
/// b4224644 did). Without the key check the guard read the builtin on the prototype, and the
/// builtin read a missing internal slot (a panic; an abort in a release build). The lines are
/// those of the spec steps (the fast paths off; node has no such host object). No row hits: no
/// RegExp object is made, and no `lastIndex` is read or set.
#[test]
fn a_host_regexp_object_with_a_sole_own_method_runs_that_method() {
    let src = r#"var o = slotRegExp(), calls = 0;
o.exec = function () { calls++; return null; };
print(RegExp.prototype.test.call(o, "x"), calls);
var p = slotRegExp();
p[Symbol.match] = function () { return "own"; };
print("x".match(p));
var q = slotRegExp();
q[Symbol.split] = function () { return ["own"]; };
print("x".split(q));"#;
    let want: Vec<String> = ["false 1", "own", "own"].map(String::from).to_vec();
    for (on, stress, what) in [
        (true, false, "plain"),
        (true, true, "GC stress"),
        (false, false, "fast paths off"),
    ] {
        let (out, got) = run(src, on, stress);
        assert_eq!(out, Ok(want.clone()), "{what}");
        assert_eq!(got, [0; 4], "{what}: hits of {ROWS:?}");
    }
}

/// Regression tests for `RX-RESULT-INLINE` (in-object match array slots with & without `d`
/// flag, extra properties, deletions, freezing, named groups), `RX-SPLIT-DIRECT` (zero RegExp
/// allocs on unmodified `%RegExp%` splits, empty matches, unicode `u`/`v` surrogate pairs,
/// `lim == 0`, object `limit` side effects, custom `@@species`/`flags`/`@@match`/`exec`
/// fallbacks), and `RX-REPLACE-TEMPLATE` (pre-parsed `$` templates, Latin-1/UTF-16 widening,
/// `$&`/`$``/`$'`/`$1`..`$99`/`$01`/`$$`/`$<name>`/duplicate named groups/undefined captures).
/// Every output matches node; each case runs plain, under GC stress, and with fast paths off.
#[test]
fn rx_glue_fast_paths_match_node_on_inline_split_and_replace_edges() {
    let cases: &[(&str, &str, &[&str], Option<u64>)] = &[
        (
            "RX-RESULT-INLINE: in-object fields with and without d flag, mutations and groups",
            r#"var out = [];
for (var i = 0; i < 4; i++) {
  var m = /(a)(b)?/.exec("xab");
  if (i === 0) { m.extra = 99; out.push(m.index, m.input, m.groups, m.extra, Object.keys(m).join()); }
  if (i === 1) { delete m.input; out.push("input" in m, m.index, Object.keys(m).join()); }
  if (i === 2) { delete m[0]; out.push(0 in m, m[1], m.index); }
  if (i === 3) { Object.freeze(m); out.push(Object.isFrozen(m), m.index, m.input, m[1]); }
}
var md = /(a)(b)?/d.exec("xab");
md.extra = 7;
out.push(JSON.stringify(md.indices), md.extra, Object.keys(md).join());
var md2 = /(a)(b)?/d.exec("xab");
delete md2.indices;
out.push("indices" in md2, md2.index, Object.keys(md2).join());
var ng = /(?<k>a)(b)?/d.exec("xab");
out.push(ng.groups.k, JSON.stringify(ng.indices.groups), Object.keys(ng).join());
print(JSON.stringify(out));"#,
            &[
                r#"[1,"xab",null,99,"0,1,2,index,input,groups,extra",false,1,"0,1,2,index,groups",false,"a",1,true,1,"xab","a","[[1,3],[1,2],[2,3]]",7,"0,1,2,index,input,groups,indices,extra",false,1,"0,1,2,index,input,groups","a","{\"k\":[1,2]}","0,1,2,index,input,groups,indices"]"#,
            ],
            None,
        ),
        (
            "RX-SPLIT-DIRECT: zero extra RegExp allocations on direct split",
            r#"var re = /,/g;
re.lastIndex = 5;
var out = [];
for (var i = 0; i < 5; i++) out.push("a,b,,c".split(re).join("|"));
out.push(re.lastIndex, "".split(re).length, "a,b".split(re, 0).length, "a,b,c".split(re, 2).join("|"));
print(out.join(" "));"#,
            &["a|b||c a|b||c a|b||c a|b||c a|b||c 5 1 0 a|b"],
            // Only the 1 literal `var re = /,/g` is allocated across 8 split calls.
            Some(1),
        ),
        (
            "RX-SPLIT-DIRECT: empty matches, unicode u/v pairs, lim=0, sticky and custom fallbacks",
            r#"var out = [];
var rg = /,/g; rg.lastIndex = 5;
out.push("a,b,,c".split(rg).join("|"), rg.lastIndex);
out.push("a1b2c".split(/(\d)(z)?/).map(String).join("|"));
out.push("a\u{1F600}b".split(/(?:)/u).join("|"), "a\u{1F600}b".split(/(?:)/v).join("|"), "a\u{1F600}b".split(/(?:)/).length);
out.push("abc".split(/a*/).join("|"), "abc".split(/$/).join("|"), "abc".split(/^/).join("|"));
out.push(JSON.stringify("".split(/a/)), JSON.stringify("".split(/(?:)/)));
"q".replace(/(q)/, "$1");
out.push(JSON.stringify("".split(/(?:)/, 0)), RegExp.$1);
out.push(JSON.stringify("a,b,c".split(/,/, 0)), JSON.stringify("a,b,c".split(/,/, 2)), JSON.stringify("a,b,c".split(/,/, 2.9)), JSON.stringify("a,b,c".split(/,/, NaN)), JSON.stringify("a,b,c".split(/,/, -1)));
out.push("bab".split(/a/y).join("|"));
var r = /a/;
out.push("aba".split(r, { valueOf: function () { r.compile("b"); return 2; } }).join("|"));
var log = [];
var r2 = /a/;
Object.defineProperty(r2, "flags", { get: function () { log.push("flags"); return "i"; } });
out.push("bAb".split(r2).join("|"), log.join());
log = [];
var origMatch = RegExp.prototype[Symbol.match];
Object.defineProperty(RegExp.prototype, Symbol.match, { get: function () { log.push("match-get"); return origMatch; }, configurable: true });
out.push("a,b".split(/,/).join("|"), log.join());
Object.defineProperty(RegExp.prototype, Symbol.match, { value: origMatch, writable: true, configurable: true });
log = [];
var origExec = RegExp.prototype.exec;
RegExp.prototype.exec = function (s) { log.push("exec"); return origExec.call(this, s); };
out.push("a,b".split(/,/).join("|"), log.length);
RegExp.prototype.exec = origExec;
class Sub extends RegExp { static get [Symbol.species]() { return RegExp; } }
"a1b".split(new Sub("(\\d)"));
out.push(RegExp.$1);
print(JSON.stringify(out));"#,
            &[
                r#"["a|b||c",5,"a|1|undefined|b|2|undefined|c","a|😀|b","a|😀|b",4,"|b|c","abc","abc","[\"\"]","[]","[]","q","[]","[\"a\",\"b\"]","[\"a\",\"b\"]","[]","[\"a\",\"b\",\"c\"]","b|b","|b","b|b","flags","a|b","match-get","a|b",3,"1"]"#,
            ],
            None,
        ),
        (
            "RX-REPLACE-TEMPLATE: all $ forms, Latin-1/UTF-16, named/duplicate groups, ropes",
            r#"var out = [];
out.push("a1b2".replace(/(\d)/g, "<$1>"), "a1b2".replace(/(\d)/g, "[$&|$`|$'|$$|$x|$]"));
var r12 = /(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)/;
out.push("abcdefghijkl".replace(r12, "$1|$9|$10|$12|$01|$09|$00|$0|$13|$99|$123"));
out.push("xa".replace(/(a)/, "$01|$10|$00|$0|$2|$9$1|$102|$012|$<a$1>|$<unclosed"));
out.push("xa".replace(/a/, "$01|$0|$1|$<a$1>"));
out.push("xab".replace(/(a)(z)?(b)/, "[$1|$2|$3|$02]"));
out.push("2026-12".replace(/(?<y>\d+)-(?<m>\d+)/, "$<m>/$<y>|$<nope>|$<>|$<a$1>|$<unclosed"));
out.push("ab".replace(/(?<x>a)|(?<x>b)/g, "[$<x>]"));
out.push("ab".replace(/(?<x>a)?|(?<x>b)?/g, "[$<x>]"));
out.push("a".replace(/(?<\u03b1>a)/, "[$<\u03b1>]"), "a".replace(/(?<\u{1d49c}>a)/u, "[$<\u{1d49c}>]"));
out.push("\u03b1a\u03b2".replace(/(a)/g, "[$1]"), "xax".replace(/(a)/g, "\u03b1$1\u03b2"), "\u03b1a\u03b1".replace(/\u03b1/g, "b"));
out.push("hello".replace(/z/g, "$1"), "hello".replace(/l/g, ""));
var rope = "a".repeat(20) + "b" + "c".repeat(20);
var rtpl = "$1" + "-".repeat(20) + "$&";
out.push(rope.replace(/(b)/g, rtpl).length, rope.replace(/(b)/g, function (m, g1, pos) { return g1.toUpperCase() + pos; }).slice(18, 26));
print(JSON.stringify(out));"#,
            &[
                r#"["a<1>b<2>","a[1|a|b2|$|$x|$]b[2|a1b||$|$x|$]","a|i|j|l|a|i|$00|$0|a3|i9|l3","xa|a0|$00|$0|$2|$9a|a02|a2|$<aa>|$<unclosed","x$01|$0|$1|$<a$1>","x[a||b|]","12/2026||||$<unclosed","[a][b]","[a][]b[]","[a]","[a]","α[a]β","xαaβx","bab","hello","heo",62,"aaB20ccc"]"#,
            ],
            None,
        ),
    ];
    for &(name, src, want, expect_literals) in cases {
        let want: Vec<String> = want.iter().map(|l| l.to_string()).collect();
        let (out, got) = run(src, true, false);
        assert_eq!(out, Ok(want.clone()), "{name}");
        if let Some(n) = expect_literals {
            assert_eq!(got[0], n, "{name}: regexp-literal hits");
        }
        let (out, got) = run(src, true, true);
        assert_eq!(out, Ok(want.clone()), "{name}: GC stress");
        if let Some(n) = expect_literals {
            assert_eq!(got[0], n, "{name}: regexp-literal hits under GC stress");
        }
        let (out, got) = run(src, false, false);
        assert_eq!(out, Ok(want), "{name}: fast paths off");
        assert_eq!(got, [0; 4], "{name}: hits with fast paths off");
    }
}

/// Codex round 1 finding 1: a host-created `ObjectClass::RegExp` receiver with only slot 0
/// (`SOURCE`), 2 slots, or 5 uninitialized slots must fall back cleanly in `@@split` without
/// panicking/aborting (including when `limit === 0`).
#[test]
fn split_handles_host_created_regexp_receivers_without_panicking() {
    let src = r#"var a = hostSourceRegExp("a", false, 1);
a.flags = "";
print(RegExp.prototype[Symbol.split].call(a, "bab").join("|"), RegExp.prototype[Symbol.split].call(a, "bab", 0).length);
var b = hostSourceRegExp("a", true, 1);
Object.defineProperty(b, "flags", { value: "i" });
print(RegExp.prototype[Symbol.split].call(b, "bAb").join("|"), RegExp.prototype[Symbol.split].call(b, "bAb", 0).length);
var c = hostSourceRegExp("a", true, 5);
c.lastIndex = 0;
Object.defineProperty(c, "flags", { value: "" });
print(RegExp.prototype[Symbol.split].call(c, "bab").join("|"), RegExp.prototype[Symbol.split].call(c, "bab", 0).length);
var d = hostSourceRegExp("a", true, 2);
Object.defineProperty(d, "flags", { value: "" });
print(RegExp.prototype[Symbol.split].call(d, "bab").join("|"));"#;
    let want: Vec<String> = ["b|b 0", "b|b 0", "b|b 0", "b|b"]
        .map(String::from)
        .to_vec();
    for (on, stress, what) in [
        (true, false, "plain"),
        (true, true, "GC stress"),
        (false, false, "fast paths off"),
    ] {
        let (out, _) = run(src, on, stress);
        assert_eq!(out, Ok(want.clone()), "{what}");
    }
}

/// Codex round 1 finding 2: a large replacement template exceeding `MAX_PARSED_PARTS` (4096)
/// made of capture references that evaluate to empty text streams directly without unbounded
/// native `Vec<Part>` allocation, both in global and non-global replace.
#[test]
fn replace_streams_large_templates_beyond_parsed_part_cap() {
    let src = r#"var emptyCaps = "$1".repeat(20000);
print(
  "a".replace(/a|(b)/g, emptyCaps).length,
  "a".replace(/a|(b)/, emptyCaps).length,
  "aa".replace(/a|(b)/g, "x" + "$1".repeat(6000) + "$&"),
  "ab".replace(/(?<k>a)|(?<k>b)/g, "$<missing>".repeat(5000) + "[$<k>]")
);"#;
    let want: Vec<String> = ["0 0 xaxa [a][b]"].map(String::from).to_vec();
    for (on, stress, what) in [(true, false, "plain"), (false, false, "fast paths off")] {
        let (out, _) = run(src, on, stress);
        assert_eq!(out, Ok(want.clone()), "{what}");
    }
}

/// Codex round 2 finding 2: named-capture templates on patterns with many capturing groups
/// use a lazily built hash index (and per-match duplicate resolution cache) instead of
/// quadratic `O(groups * refs)` linear scans, keep unclosed `$<` linear, and invalidate the
/// index if `exec` or `lastIndex.valueOf` recompiles the RegExp between matches.
#[test]
fn replace_named_group_index_avoids_quadratic_scans_and_tracks_recompile() {
    let src = r#"var out = [];
var longName = "g" + "x".repeat(70);
var pat = "(?<first>a)" + "()".repeat(198) + "(?<last>b)(?:" + "(?<dup>x)|(?<dup>y))(?<" + longName + ">z)(?<\u03b1>w)";
var reG = new RegExp(pat, "g");
var re1 = new RegExp(pat);
var tpl = "$<missing>".repeat(5000) + "[$<first>|$<last>|$<dup>|$<" + longName + ">|$<\u03b1>]";
out.push("abxzwabyzw".replace(reG, tpl));
out.push("abxzw".replace(re1, tpl));
var dupHit = "(?<d>x)|".repeat(40) + "(?<d>y)";
out.push("y".replace(new RegExp(dupHit), "$<d>".repeat(5000)).length);
var dupMiss = "(?<d>x)|".repeat(40) + "(?<e>y)";
out.push("y".replace(new RegExp(dupMiss), "$<d>".repeat(5000) + "[$<e>]"));
out.push("a".replace(/(?<n>a)/, "$<".repeat(5000)).length);
var pads = "()".repeat(19);
var n = 0;
var rc = new RegExp(pads + "(?<p1>a)", "g");
Object.defineProperty(rc, "exec", {
  configurable: true,
  get: function () {
    n++;
    if (n === 2) rc.compile(pads + "(?<p2>a)", "g");
    return RegExp.prototype.exec;
  }
});
out.push("aa".replace(rc, "[$<p1>|$<p2>]"));
var calls = 0;
var rc2 = new RegExp(pads + "(?<q1>a|)");
Object.defineProperty(rc2, "flags", { configurable: true, value: "g" });
Object.defineProperty(rc2, "exec", {
  configurable: true,
  get: function () {
    delete rc2.exec;
    delete rc2.flags;
    rc2.lastIndex = {
      valueOf: function () {
        calls++;
        if (calls === 2) rc2.compile(pads + "(?<q2>a)", "g");
        return 0;
      }
    };
    return RegExp.prototype.exec;
  }
});
out.push("ba".replace(rc2, "[$<q1>|$<q2>]"));
var unusedLong = "u" + "y".repeat(4000);
var reOwn = new RegExp("(?<first>a)" + "()".repeat(198) + "(?<" + unusedLong + ">z)?", "g");
reOwn.unrelatedProp = 1;
out.push("a".repeat(200).replace(reOwn, "$<first>").length);
print(JSON.stringify(out));"#;
    let want: Vec<String> =
        [r#"["[a|b|x|z|w][a|b|y|z|w]","[a|b|x|z|w]",5000,"[y]",10000,"[a|][|a]","[|]b[|a]",200]"#]
            .map(String::from)
            .to_vec();
    for (on, stress, what) in [(true, false, "plain"), (false, false, "fast paths off")] {
        let (out, _) = run(src, on, stress);
        assert_eq!(out, Ok(want.clone()), "{what}");
    }
}

/// Codex round 2 finding 2 + round 3 findings 1 & 2:
/// - A large missing `$<name>` (Latin-1 or UTF-16) on a pattern with >16 captures rejects in
///   O(1) by `max_name_len` without widening or native buffer allocation.
/// - In-flight termination requested AFTER match 1 (via an `exec` getter returning builtin
///   `exec` on match 2, after `ensure_bound` is cached) stops template processing inside
///   `apply_record_template` for: (1) streaming `$<missing>` refs, (2) large literal
///   scan/copy (`8 MiB`), and (3) huge unclosed `$<` search for `>`, leaving the isolate
///   usable afterwards.
#[test]
fn replace_template_zero_alloc_large_missing_name_and_inflight_termination() {
    // Part 1: large missing Latin-1 and UTF-16 capture names (>16 captures).
    let src = r#"var re = new RegExp("(?<a>a)" + "()".repeat(20));
var big = "x".repeat(4 * 1024 * 1024);
var latin1 = "a".replace(re, "$<" + big + ">[$<a>]");
var utf16 = "a".replace(re, "\u03b1$<" + big + ">[$<a>]");
print(latin1, utf16);"#;
    let want = vec!["[a] α[a]".to_string()];
    for (on, what) in [(true, "plain"), (false, "fast paths off")] {
        let (out, _) = run(src, on, false);
        assert_eq!(out, Ok(want.clone()), "{what}");
    }

    // Part 2: deterministic in-flight termination armed AFTER Cx::regexp_exec succeeds (via a
    // host RegExp's `lastIndex` setter firing when `builtin_match` stores `m.end()`), proving
    // termination occurs exclusively inside template processing (never at matcher entry and
    // never on a subsequent loop iteration: `armed === true`, `calls === stop_at`, `stage === 'before'`).
    let cases = [
        (
            "streaming named refs",
            r#"var re = hostRegExp("(?<a>a)" + "()".repeat(20), "g", 2);
var tpl = "$<missing>".repeat(20000);"#,
            "aa",
            2,
        ),
        (
            "cached large literal copy",
            r#"var re = hostRegExp("(a)", "g", 2);
var tpl = "b".repeat(8 * 1024 * 1024) + "$1";"#,
            "aa",
            2,
        ),
        (
            "streaming large unclosed $< search for >",
            r#"var re = hostRegExp("(?<a>a)", "g", 2);
var tpl = "$<missing>".repeat(4200) + "$<" + "b".repeat(8 * 1024 * 1024);"#,
            "aa",
            2,
        ),
        (
            "non-global large literal scan and copy",
            r#"var re = hostRegExp("(a)", "y", 128);
Object.defineProperty(re, "flags", { value: "" });
var tpl = "b".repeat(8 * 1024 * 1024) + "$1";"#,
            "a",
            1,
        ),
        (
            "chunked long capture-name hash and compare",
            r#"var longName = "g" + "k".repeat(70000);
var re = hostRegExp("(?<" + longName + ">a)" + "()".repeat(20), "g", 2);
var tpl = ("$<" + longName + ">").repeat(200);"#,
            "aa",
            2,
        ),
    ];
    for (label, setup_vars, subject, stop_at) in cases {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let mut iso = Isolate::new(IsolateConfig {
                    heap: HeapConfig::default(),
                    builtins: Some(&ep9_builtins::TABLE),
                    ..IsolateConfig::default()
                })
                .expect("an isolate");
                TERM.with(|t| *t.borrow_mut() = Some(iso.terminate_handle()));
                iso.register_host_function("stop", 0, stop);
                iso.register_host_function("hostRegExp", 3, host_regexp);
                let compile = |src: &str| {
                    ep9_frontend::compile(
                        src,
                        SourceOpts::script(Strictness::Sloppy),
                        CompileOptions::default(),
                    )
                    .expect("compiles")
                };
                let setup_src = format!(
                    "{setup_vars}\n\
                     var calls = 0;\n\
                     var armed = false;\n\
                     var li = 0;\n\
                     Object.defineProperty(re, 'lastIndex', {{\n\
                       get: function () {{ return li; }},\n\
                       set: function (v) {{\n\
                         li = v;\n\
                         if (v === {stop_at}) {{ armed = true; stop(); }}\n\
                       }}\n\
                     }});\n\
                     Object.defineProperty(re, 'exec', {{\n\
                       get: function () {{\n\
                         calls++;\n\
                         return RegExp.prototype.exec;\n\
                       }}\n\
                     }});\n\
                     var stage = 'before';"
                );
                iso.with_cx(|cx| cx.run_script(compile(&setup_src), "setup.js").map(|_| ()))
                    .expect("setup runs");
                let call_src = format!("var r = '{subject}'.replace(re, tpl); stage = 'reached';");
                let r = iso.with_cx(|cx| cx.run_script(compile(&call_src), "call.js").map(|_| ()));
                let terminated = r.is_err_and(|e| e.terminated);
                let (before, armed, calls) = iso
                    .with_cx(|cx| {
                        let s = cx.global_binding("stage")?.map(|v| cx.display(v));
                        let a = cx.global_binding("armed")?.map(|v| cx.display(v));
                        let c = cx.global_binding("calls")?.map(|v| cx.display(v));
                        Ok((s, a, c))
                    })
                    .expect("reads globals");
                iso.with_cx(|cx| {
                    cx.run_script(compile(r#"stage = "again";"#), "again.js")
                        .map(|_| ())
                })
                .expect("isolate stays usable");
                let after = iso
                    .with_cx(|cx| {
                        let v = cx.global_binding("stage")?;
                        Ok(v.map(|v| cx.display(v)))
                    })
                    .expect("reads stage after");
                TERM.with(|t| *t.borrow_mut() = None);
                let _ = tx.send((terminated, before, armed, calls, after));
            })
            .expect("thread");
        let got = rx.recv_timeout(std::time::Duration::from_secs(60));
        assert_eq!(
            got,
            Ok((
                true,
                Some("before".to_string()),
                Some("true".to_string()),
                Some(stop_at.to_string()),
                Some("again".to_string()),
            )),
            "{label}"
        );
    }
}

/// An uncompiled RegExp literal that exceeds the backend's nesting limit (256 in both RX0 and
/// RX1) must still throw SyntaxError in `@@split` when `limit === 0` (step 10 constructs the
/// splitter before step 13 returns `[]`), matching fast-paths-off.
#[test]
fn split_limit_zero_compiles_uncompiled_regexp_literal() {
    let deep = format!("/{}{}/", "(".repeat(260), ")".repeat(260));
    let src = format!(
        "var r = {deep};\n\
         var err = 'none';\n\
         try {{ 'abc'.split(r, 0); }} catch (e) {{ err = e.name; }}\n\
         var compiled = new RegExp('a');\n\
         var zero = 'aba'.split(compiled, 0).length;\n\
         print(err, zero);"
    );
    let eval = |on: bool| -> Result<Vec<String>, String> {
        let src = src.clone();
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let unit = ep9_frontend::compile(
                    &src,
                    SourceOpts::script(Strictness::Sloppy),
                    CompileOptions::default(),
                )
                .expect("deep literal parses");
                let mut iso = Isolate::new(IsolateConfig {
                    heap: HeapConfig::default(),
                    builtins: Some(&ep9_builtins::TABLE),
                    ..IsolateConfig::default()
                })
                .expect("an isolate");
                iso.register_host_function("print", 1, print);
                OUT.with(|o| o.borrow_mut().clear());
                let r = iso.with_cx_checkpoint(|cx| {
                    cx.set_human_fast_paths(on);
                    let r = cx.run_script(unit, "deep.js").map(|_| ());
                    cx.set_human_fast_paths(true);
                    r
                });
                let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
                r.map(|_| out).map_err(|e| e.message)
            })
            .expect("thread")
            .join()
            .expect("no panic")
    };
    let fast = eval(true);
    let slow = eval(false);
    assert_eq!(fast, Ok(vec!["SyntaxError 0".to_string()]));
    assert_eq!(fast, slow);
}

/// RegExp objects of one pattern, flags and realm share one slots cell in the VM. Nothing of it
/// shows: `lastIndex` and own properties are per object, and `compile` changes one object only.
/// Node v26's lines; plain, under GC stress, and with the fast paths off (no sharing).
#[test]
fn objects_of_one_pattern_share_nothing_that_shows() {
    let src = r##"function f() { return /a(b)?/g; }
var a = f(), b = f(), c = f();
a.lastIndex = 1; b.x = 'own';
print(a.test('ab ab'), a.lastIndex, b.lastIndex, c.lastIndex, 'x' in a, b.x);
b.compile('q+', 'y');
print(a.source, a.flags, b.source, b.flags, c.source, c.flags, f().source, f().flags);
a.lastIndex = 0; print(b.exec("qqa")[0], b.lastIndex, a.exec('xxxab')[0], c.exec('ab')[1], f().exec('zab').index);
c.compile('q+', 'y'); c.compile('(z)'); print(b.source, c.source, a.source, c.exec('yz')[1]);
try { a.compile('('); } catch (e) { print(e.name); }
print(a.source, a.flags, f().test('ab'), RegExp.lastMatch);
class R extends RegExp {}
var p = 'm(n)', plain = new RegExp(p), sub = new R(p), plain2 = new RegExp(p);
plain.compile(p, 'g'); print(plain.flags, sub.flags, plain2.flags, new RegExp(p).flags, sub.exec('mn')[1]);
var o = Reflect.construct(RegExp, [p, 'i'], Object); print(Object.getPrototypeOf(o) === Object.prototype, RegExp.prototype.exec.call(o, 'MN')[1]);
var s = []; for (var i = 0; i < 40; i++) { var r = new RegExp('k' + i % 3 + '(.)', i % 2 ? 'g' : ''); s.push(r.exec('k0ak1bk2c')[1] + r.lastIndex); } print(s.join(''));
var u = []; for (var i = 0; i < 3; i++) { var l = /(?<n>\d)\k<n>/d; u.push(l.exec('a11').indices.groups.n, l.hasIndices, l.lastIndex); } print(u.join());
Object.freeze(a); var d = f(); d.lastIndex = 2; print(Object.isFrozen(a), Object.isFrozen(d), d.lastIndex, d.exec('abab').index);"##;
    let want = [
        "true 5 0 0 false own",
        "a(b)? g q+ y a(b)? g a(b)? g",
        "qq 2 ab b 1",
        "q+ (z) a(b)? z",
        "SyntaxError",
        "a(b)? g true ab",
        "g    n",
        "true N",
        "a0b6c0a3b0c9a0b6c0a3b0c9a0b6c0a3b0c9a0b6c0a3b0c9a0b6c0a3b0c9a0b6c0a3b0c9a0b6c0a3",
        "1,2,true,0,1,2,true,0,1,2,true,0",
        "true false 2 2",
    ];
    same_lines(src, &want);
}

/// The slots that are not the same for every object of a pattern: `[[LegacyFeaturesEnabled]]` (a
/// subclass) and `[[Realm]]`. The lines are those of the legacy RegExp features proposal: a match
/// of a subclass instance empties the static values, `compile` of one throws, and a match of an
/// object of another realm changes nothing.
#[test]
fn a_subclass_and_a_realm_keep_their_own_slots() {
    let src = r##"class R extends RegExp {}
var p = 'm(n)', a = new RegExp(p), sub = new R(p), b = new RegExp(p);
a.exec('mn'); print(RegExp.$1, RegExp.lastMatch);
sub.exec('_mn'); try { print(RegExp.$1); } catch (e) { print(e.name); }
b.exec('__mn'); print(RegExp.$1, RegExp.leftContext);
try { sub.compile('a'); } catch (e) { print(e.name, sub.source); }
a.compile('(o)'); print(a.source, b.source, sub.source);
var G = createRealm(), here = new RegExp(p), there = new G.RegExp(p), here2 = new RegExp(p);
print(there instanceof G.RegExp, there instanceof RegExp, here2 instanceof RegExp);
there.exec('1mn'); print(RegExp.leftContext, G.RegExp.leftContext);
RegExp.prototype.exec.call(there, '22mn'); print(RegExp.leftContext, G.RegExp.leftContext);
here2.exec('333mn'); print(RegExp.leftContext, G.RegExp.leftContext);
try { RegExp.prototype.compile.call(there, 'x'); } catch (e) { print(e.name, there.source); }"##;
    let want = [
        "n mn",
        "TypeError",
        "n __",
        "TypeError m(n)",
        "(o) m(n) m(n)",
        "true false true",
        "__ 1",
        "__ 1",
        "333 1",
        "TypeError m(n)",
    ];
    same_lines(src, &want);
}

/// [`run`] in the three modes gives the lines `want`.
fn same_lines(src: &'static str, want: &[&str]) {
    let want: Vec<String> = want.iter().map(|l| l.to_string()).collect();
    for (on, stress, what) in [
        (true, false, "plain"),
        (true, true, "GC stress"),
        (false, false, "fast paths off"),
    ] {
        assert_eq!(run(src, on, stress).0, Ok(want.clone()), "{what}");
    }
}

/// Which uses may skip the property steps (`Cx::regexp_fast`) after each change that user code
/// can make to a RegExp, to its prototype chain or to %RegExp%. Each case runs with a check before
/// the change (the VM then compares with what it kept) and without one, on a new isolate. A use
/// that the change reaches must be gone: with it a builtin would skip user code.
#[test]
fn a_change_ends_the_fast_uses_it_reaches() {
    const SETUP: &str = r##"var P = RegExp.prototype, y = Symbol;
function getter(o, k) { return Object.getOwnPropertyDescriptor(o, k).get; }
uses(0, P.exec, getter(P, 'flags'), getter(P, 'hasIndices'), getter(P, 'global'),
  getter(P, 'ignoreCase'), getter(P, 'multiline'), getter(P, 'dotAll'), getter(P, 'unicode'),
  getter(P, 'unicodeSets'), getter(P, 'sticky'), getter(RegExp, y.species),
  P[y.match], P[y.matchAll], P[y.replace], P[y.search], P[y.split]);
function f() { return null; }
function def(o, k, d) { d.configurable = true; Object.defineProperty(o, k, d); }
var r = /a/g, other = new RegExp('b', 'i');
"##;
    const ALL: &str = "ETMARSP 2 0";
    const OTHER: &str = "ETMARSP 4 0";
    // (the change, `uses(r)` after it, `uses(other)` after it). `~`: only the uses in front of it
    // are fixed; the others can be gone or not (a fuse that popped stays popped).
    let cases: &[(&str, &str, &str)] = &[
        ("", ALL, OTHER),
        // The receiver.
        ("r.exec = f;", "", OTHER),
        ("r.x = 1;", "", OTHER),
        ("r.x = 1; delete r.x;", "~", OTHER),
        ("r[y.match] = f;", "", OTHER),
        ("Object.freeze(r);", "", OTHER),
        ("Object.preventExtensions(r);", "~", OTHER),
        (
            "Object.defineProperty(r, 'lastIndex', { writable: false });",
            "",
            OTHER,
        ),
        ("r.lastIndex = 7;", "ETMARSP 2 7", OTHER),
        ("r.lastIndex = -1;", "", OTHER),
        ("r.lastIndex = 1.5;", "", OTHER),
        ("r.lastIndex = '1';", "", OTHER),
        ("r.lastIndex = { valueOf: f };", "", OTHER),
        ("r.lastIndex = 1.5; r.lastIndex = 3;", "ETMARSP 2 3", OTHER),
        ("Object.setPrototypeOf(r, { __proto__: P });", "", OTHER),
        ("Object.setPrototypeOf(r, null);", "", OTHER),
        ("class S extends RegExp {} r = new S('a');", "", OTHER),
        ("r = {};", "", OTHER),
        ("r = null;", "", OTHER),
        // A receiver that is a prototype: its shape is of this object only.
        ("var o = Object.create(r); o.x; uses(r);", "~", OTHER),
        (
            "var o = Object.create(r); o.x; uses(r); r.exec = f;",
            "",
            OTHER,
        ),
        (
            "var o = Object.create(r); o.x; uses(r); r[y.split] = f;",
            "",
            OTHER,
        ),
        (
            "var o = Object.create(r); o.x; uses(r); Object.freeze(r);",
            "",
            OTHER,
        ),
        // The values on the prototype: a store, then the first value again.
        ("P.exec = f;", "E 2 0", "E 4 0"),
        (
            "var e = P.exec; P.exec = f; uses(r); P.exec = e;",
            ALL,
            OTHER,
        ),
        ("P[y.match] = f;", "ET~", "ET~"),
        ("P.constructor = f;", "ETMRS 2 0", "ETMRS 4 0"),
        (
            "P.constructor = f; uses(r); P.constructor = RegExp;",
            ALL,
            OTHER,
        ),
        ("P.exec = P.test;", "E 2 0", "E 4 0"),
        // The properties of the prototype chain.
        ("delete P.exec;", "E 2 0", "E 4 0"),
        ("def(P, 'exec', { get: f });", "E 2 0", "E 4 0"),
        ("def(P, 'exec', { value: P.exec });", "ET~", "ET~"),
        (
            "def(P, 'exec', { get: f }); def(P, 'exec', { value: f });",
            "E 2 0",
            "E 4 0",
        ),
        ("def(P, 'global', { get: f });", "ET 2 0", "ET 4 0"),
        ("def(P, 'flags', { get: f });", "ET 2 0", "ET 4 0"),
        ("def(P, 'flags', { value: '' });", "ET 2 0", "ET 4 0"),
        ("delete P.sticky;", "ET 2 0", "ET 4 0"),
        ("P.more = 1;", "ET~", "ET~"),
        ("Object.prototype.more = 1;", "ET~", "ET~"),
        ("Object.setPrototypeOf(P, {});", "ET~", "ET~"),
        // %RegExp%.
        (
            "def(RegExp, y.species, { get: f });",
            "ETMRS 2 0",
            "ETMRS 4 0",
        ),
        (
            "def(RegExp, y.species, { value: RegExp });",
            "ETMRS 2 0",
            "ETMRS 4 0",
        ),
        ("delete RegExp[y.species];", "ETMRS 2 0", "ETMRS 4 0"),
        ("RegExp.more = 1;", ALL, OTHER),
        ("RegExp = f;", ALL, OTHER),
    ];
    for (n, &(change, want, want_other)) in cases.iter().enumerate() {
        for (before, order) in [("", "cold"), ("uses(r); uses(other); uses(r);\n", "warm")] {
            for (on, stress) in [(true, false), (true, true), (false, false)] {
                // The slow runs: a few cases.
                if (order == "cold" || n % 12 != 0) && (stress || !on) {
                    continue;
                }
                let src = format!("{SETUP}{before}{change}\nprint(uses(r)); print(uses(other));");
                let got = run(&src, on, stress).0.expect("no exception");
                let what = format!("{change} ({order}, stress {stress})");
                if !on {
                    assert_eq!(got, ["", ""], "{what}: the fast paths are off");
                    continue;
                }
                for (got, want) in got.iter().zip([want, want_other]) {
                    match want.strip_suffix('~') {
                        Some(front) => assert!(got.starts_with(front), "{what}: {got}"),
                        None => assert_eq!(got, want, "{what}"),
                    }
                }
            }
        }
    }
    // Each symbol method ends its own use only.
    for (name, letter) in [
        ("match", 'M'),
        ("matchAll", 'A'),
        ("replace", 'R'),
        ("search", 'S'),
        ("split", 'P'),
    ] {
        for before in ["", "uses(r);\n"] {
            let src = format!(
                "{SETUP}{before}var m = P[y.{name}]; P[y.{name}] = f; print(uses(r));
P[y.{name}] = m; print(uses(r)); P[y.{name}] = P.exec; print(uses(r));"
            );
            let less = ALL.replace(letter, "");
            let want = vec![less.clone(), ALL.to_owned(), less];
            assert_eq!(run(&src, true, false).0, Ok(want), "{name}");
        }
    }
    // Three realms by turns. The builtin table knows the functions of the first realm only, so in
    // the others no use that compares one is fast; a RegExp of another realm never is.
    let src = format!(
        "{SETUP}uses(r);
var G = createRealm(), g = new G.RegExp('a', 'g'), H = createRealm(), h = new H.RegExp('a', 'g');
def(G.RegExp.prototype, 'global', {{ get: f }});
print(uses(g), uses(h), uses(r)); print(uses(g, G)); print(uses(h, H)); print(uses(r));
print(uses(g, G)); print(uses(r, H)); print(uses(h, H)); def(P, 'global', {{ get: f }});
print(uses(r)); print(uses(h, H)); H.RegExp.prototype.exec = P.exec; print(uses(h, H));"
    );
    let want = [
        &format!("  {ALL}"),
        "E 2 0",
        "E 2 0",
        ALL,
        "E 2 0",
        "",
        "E 2 0",
        "ET 2 0",
        "E 2 0",
        "E 2 0",
    ];
    for stress in [false, true] {
        let got = run(&src, true, stress).0.expect("no exception");
        assert_eq!(got, want, "stress {stress}");
    }
}

/// The static values of %RegExp% (Annex B) after `Cx::regexp_exec_batch` are those of the last
/// match of the same loop with `exec`: for less, exactly and more than one batch of 64, for a
/// miss (they stay), for a subclass (they are gone), for ropes and for UTF-16.
#[test]
fn a_batch_leaves_the_static_values_of_its_last_match() {
    let src = r##"function statics() {
  try {
    return [RegExp.input, RegExp.lastMatch, RegExp.lastParen, RegExp.leftContext,
      RegExp.rightContext, RegExp.$1, RegExp.$2, RegExp.$9].join('|');
  } catch (e) { return e.name; }
}
function loop(re, s) {
  var m, out = [];
  re.lastIndex = 0;
  while ((m = re.exec(s))) {
    out.push(m.index + '-' + (m.index + m[0].length));
    if (m[0] === '') re.lastIndex += re.unicode && s.codePointAt(re.lastIndex) > 65535 ? 2 : 1;
  }
  return out.join(' ');
}
class Sub extends RegExp {}
var x = 'x', n = 0, bad = 0, u = '\u{1f600}';
for (var [re, s] of [
  [/a/g, 'a'.repeat(63)], [/a/g, 'a'.repeat(64)], [/a/g, 'a'.repeat(65)], [/a/g, 'ba'.repeat(200)],
  [/(a)(b)?/g, x + 'abaab' + x], [/(?<n>a)|(b)/g, 'zabz'], [/q/g, 'a'], [/a/g, ''],
  [/(?:)/g, 'abc'], [/(?:)/gu, 'a' + u + 'b'], [/(?:)/g, 'a' + u + 'b'], [/a*/gy, 'aab'],
  [/a/gy, 'aaba'], [/(a)(b)(c)(d)(e)(f)(g)(h)(i)/gi, 'abcdefghi ABCDEFGHI'], [/\u{1f600}/gu, u + u],
  [new Sub('a', 'g'), 'aa'], [new Sub('q', 'g'), 'aa'], [/^/gm, 'a\nb\n'], [/\b/g, 'some words'],
]) {
  /(q)/.exec('pqr'); var a = loop(re, s), b = statics();
  /(q)/.exec('pqr'); var c = batch(re, s), d = statics();
  n++;
  if (a !== c || b !== d) { bad++; print(re, a, c, b, d); }
}
print(n, bad); try { batch({}, 'a'); } catch (e) { print(e.name); }"##;
    same_lines(src, &["19 0", "TypeError"]);
}

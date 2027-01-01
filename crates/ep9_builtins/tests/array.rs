//! Array builtins (§23.1): `Array.isArray`, `Array.prototype.pop` and `indexOf` (week 4), and
//! the rest of §23.1 with `Object.fromEntries` and `Object.groupBy` (M2-P4 B-ARRAY). Every JS
//! check runs with and without GC stress (`common::run_both`); the expected lines are node
//! v24.22.1's output for the same script.

mod common;

use common::{on_big_stack, run, run_both};

fn lines(v: &[&str]) -> Result<Vec<String>, String> {
    Ok(v.iter().map(|s| s.to_string()).collect())
}

#[test]
fn the_functions_are_installed() {
    assert_eq!(
        run_both(
            "print(Array.isArray.name, Array.isArray.length, Array.prototype.pop.length, Array.prototype.indexOf.length);
             var d = Object.getOwnPropertyDescriptor(Array.prototype, 'pop');
             print(d.writable, d.enumerable, d.configurable);
             print(Object.getOwnPropertyNames(Array).join());"
        ),
        lines(&[
            "isArray 1 0 1",
            "true false true",
            "length,name,prototype,isArray,from,fromAsync,of"
        ])
    );
}

#[test]
fn is_array() {
    assert_eq!(
        run_both(
            "print(Array.isArray([]), Array.isArray([1, 2]), Array.isArray({length: 0}), Array.isArray(Object([])));
             print(Array.isArray(), Array.isArray(undefined), Array.isArray('a'), Array.isArray(new Array(3)));
             class A extends Array {} print(Array.isArray(new A()));"
        ),
        lines(&["true true false true", "false false false true", "true"])
    );
}

#[test]
fn pop_on_arrays() {
    assert_eq!(
        run_both(
            "var a = [1, 2, 3];
             print(a.pop(), a.length, a.join());
             print(a.pop(), a.pop(), a.length, a.pop(), a.length);
             var h = [1, , ]; print(h.length, h.pop(), h.length, h.pop(), h.length);
             var big = []; for (var i = 0; i < 100; i++) big.push(i);
             var s = 0; while (big.length) s += big.pop(); print(s);"
        ),
        lines(&["3 2 1,2", "2 1 0 undefined 0", "2 undefined 1 1 0", "4950"])
    );
}

#[test]
fn pop_is_generic() {
    assert_eq!(
        run_both(
            "var o = {length: 2, 0: 'a', 1: 'b'};
             print(Array.prototype.pop.call(o), o.length, 1 in o, o[0]);
             var e = {}; print(Array.prototype.pop.call(e), e.length);
             var w = {length: '3', 2: 'z'}; print(Array.prototype.pop.call(w), w.length);
             var n = {length: -1}; print(Array.prototype.pop.call(n), n.length);"
        ),
        lines(&["b 1 false a", "undefined 0", "z 2", "undefined 0"])
    );
    for src in [
        "Array.prototype.pop.call(undefined)",
        "Array.prototype.pop.call(null)",
        // A String wrapper's indices and `length` are not configurable or writable.
        "Array.prototype.pop.call('ab')",
    ] {
        let r = run_both(src);
        assert!(
            matches!(&r, Err(m) if m.starts_with("TypeError: ")),
            "{src}: {r:?}"
        );
    }
}

#[test]
fn index_of() {
    assert_eq!(
        run_both(
            "var a = [1, 2, 3, 2];
             print(a.indexOf(2), a.indexOf(4), a.indexOf('2'), a.indexOf(2, 2), a.indexOf(2, -1), a.indexOf(2, -2));
             print(a.indexOf(1, -100), a.indexOf(1, 100), a.indexOf(1, Infinity), a.indexOf(1, -Infinity), a.indexOf(2, 1.9));
             print([NaN].indexOf(NaN), [-0].indexOf(0), [0].indexOf(-0), [1, , 3].indexOf(undefined), [].indexOf(undefined));
             var o = {}; print([1, o].indexOf(o), [1, o].indexOf({}));
             print(Array.prototype.indexOf.call('abc', 'c'), Array.prototype.indexOf.call({length: 3, 2: 'x'}, 'x'));
             print(Array.prototype.indexOf.call({length: 2, 5: 'x'}, 'x'), a.indexOf(3, '2'));"
        ),
        lines(&[
            "1 -1 -1 3 3 3",
            "0 -1 -1 0 1",
            "-1 0 0 -1 -1",
            "1 -1",
            "2 2",
            "-1 2",
        ])
    );
    let r = run_both("Array.prototype.indexOf.call(null, 1)");
    assert!(
        matches!(&r, Err(m) if m.starts_with("TypeError: ")),
        "{r:?}"
    );
}

/// `fromIndex` is converted after `length` (§23.1.3.17 steps 2 and 4), and not when the
/// length is 0 (step 3).
#[test]
fn index_of_converts_in_spec_order() {
    assert_eq!(
        run_both(
            "var log = [];
             var from = {valueOf: function () { log.push('from'); return 0; }};
             var len = {valueOf: function () { log.push('length'); return 2; }};
             var al = {length: len, 0: 'a', 1: 'b'};
             print(Array.prototype.indexOf.call(al, 'b', from), log.join());
             log = [];
             print(Array.prototype.indexOf.call({length: 0}, 'b', from), log.length);"
        ),
        lines(&["1 length,from", "-1 0"])
    );
}

/// A long sparse range runs the plain spec loop over `has_index`/`get_index`, which take no
/// atom for a hole (M2-P1-INDEXOF-SCAN-REMOVED): indices on the prototype chain and a range
/// start past the end.
#[test]
fn index_of_over_a_long_sparse_range() {
    assert_eq!(
        run_both(
            "var a = new Array();
             a[100] = 1; a[99999] = ''; a[10] = {}; a[5555] = 5.5; a[123456] = 'str'; a[5] = 1E+309;
             print(a.indexOf(1), a.indexOf(''), a.indexOf('str'), a.indexOf(1E+309), a.indexOf(5.5));
             print(a.indexOf(true), a.indexOf(5), a.indexOf(undefined), a.indexOf(1, 101), a.indexOf('str', -1));
             print(a.indexOf('str', 123457), a.indexOf('str', 1e300), a.indexOf(5.5, -200000));
             var o = {length: 5000, 4000: 'x', 2: 'y', '0400': 'z', 4999.5: 'w'};
             print(Array.prototype.indexOf.call(o, 'x'), Array.prototype.indexOf.call(o, 'y'), Array.prototype.indexOf.call(o, 'z'), Array.prototype.indexOf.call(o, 'w'));
             function P() {} P.prototype[3000] = 'p';
             var q = new P(); q.length = 4000;
             print(Array.prototype.indexOf.call(q, 'p'), Array.prototype.indexOf.call(q, 'p', 3001));"
        ),
        lines(&[
            "100 99999 123456 5 5555",
            "-1 -1 -1 -1 123456",
            "-1 -1 5555",
            "4000 2 -1 -1",
            "3000 -1",
        ])
    );
}

/// The spec loop finds integer keys past the array-index range: a key of 2^32 - 1 or more is
/// not an array index, so it is an ordinary string key (§10.1.11.1), stored after `length` or
/// any other key, that `has_index`/`get_index` find by its digits. A non-canonical key
/// ("04294967297") names no index; an own key shadows the prototype's; a getter in range
/// runs. Lengths reach 2^53 - 1.
#[test]
fn index_of_finds_integer_keys_past_the_array_index_range() {
    assert_eq!(
        run_both(
            "var o = {length: 4294969000}; o[4294967295] = 'hit';
             print(Array.prototype.indexOf.call(o, 'hit', 4294967295), Array.prototype.indexOf.call(o, 'hit', -2000));
             var p = {a: 1, length: 4294969000};
             p[4294967300] = 'y'; p[4294967296] = 'x'; p.z = 2; p[4294967298] = 'x'; p['04294967297'] = 'n'; p['4294967297.0'] = 'n';
             print(Array.prototype.indexOf.call(p, 'x', 4294967290), Array.prototype.indexOf.call(p, 'y', 4294967290), Array.prototype.indexOf.call(p, 'x', 4294967297), Array.prototype.indexOf.call(p, 'n', 4294967290));
             function P() {} P.prototype.b = 1; P.prototype[4294967297] = 'q'; P.prototype[4294967299] = 'r';
             var c = new P(); c.length = 4294969000; c[4294967299] = 'own';
             print(Array.prototype.indexOf.call(c, 'q', 4294967290), Array.prototype.indexOf.call(c, 'r', 4294967290), Array.prototype.indexOf.call(c, 'own', 4294967290));
             var g = {length: 4294969000}; g.k = 1;
             Object.defineProperty(g, 4294967296, {get: function () { return 'got'; }});
             print(Array.prototype.indexOf.call(g, 'got', 4294967290));
             var big = {length: 9007199254740991}; big[9007199254740990] = 'end'; big[9007199254740000] = 'mid';
             print(Array.prototype.indexOf.call(big, 'end', 9007199254739000), Array.prototype.indexOf.call(big, 'mid', -5000));"
        ),
        lines(&[
            "4294967295 4294967295",
            "4294967296 4294967300 4294967298 -1",
            "4294967297 -1 4294967299",
            "4294967296",
            "9007199254740990 9007199254740000",
        ])
    );
}

/// Runs `call` on an isolate whose termination was requested before the script started, on
/// a thread with a 60 s wait (it only stops a hung test): the call must end terminated, and
/// the isolate must keep working. Nothing polls between the script's start and the loop of
/// `call`, so only a poll in that loop stops it.
fn assert_terminates(call: &'static str) {
    assert_terminates_after("", call, true);
}

/// [`assert_terminates`] after the script `setup` (it runs first, to its end; `""`: none),
/// with the human fast paths on or off (`fast`). Gives the hits of the FASTDIFF rows
/// `array-dense-search` and `array-dense-shift` in the run of `call` (the ep9_vm feature
/// `fastdiff-hits` is on in this crate's tests; the counters are per thread).
fn assert_terminates_after(setup: &'static str, call: &'static str, fast: bool) -> (u64, u64) {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            let mut iso = common::isolate(false);
            let unit = |src: &str| {
                ep9_frontend::compile(
                    src,
                    ep9_frontend::SourceOpts::script(ep9_frontend::Strictness::Sloppy),
                    ep9_frontend::CompileOptions::default(),
                )
                .expect("compiles")
            };
            if !setup.is_empty() {
                iso.with_cx_checkpoint(|cx| cx.run_script(unit(setup), "setup.js").map(|_| ()))
                    .expect("the setup runs");
            }
            iso.with_cx(|cx| {
                cx.set_human_fast_paths(fast);
                Ok(())
            })
            .expect("no throw");
            let _ = ep9_vm::internals::take_fastdiff_hits();
            iso.terminate_handle().terminate();
            let r = iso.with_cx_checkpoint(|cx| {
                cx.run_script(
                    unit(&format!(
                        "var stage = 'before'; var r = {call}; stage = 'reached ' + r;"
                    )),
                    "call.js",
                )
                .map(|_| ())
            });
            let hits = ep9_vm::internals::take_fastdiff_hits();
            let hit = |row: &str| hits.iter().find(|(n, _)| *n == row).map_or(0, |(_, n)| *n);
            let hits = (hit("array-dense-search"), hit("array-dense-shift"));
            let terminated = r.is_err_and(|e| e.terminated);
            let stage = common::global_text(&mut iso, "stage");
            // The isolate keeps working.
            iso.with_cx_checkpoint(|cx| {
                cx.run_script(unit("stage = 'again'"), "again.js")
                    .map(|_| ())
            })
            .expect("runs");
            let again = common::global_text(&mut iso, "stage");
            iso.with_cx(|cx| {
                cx.set_human_fast_paths(true);
                Ok(())
            })
            .expect("no throw");
            let _ = tx.send((terminated, stage, again, hits));
        })
        .expect("a thread");
    let got = rx.recv_timeout(std::time::Duration::from_secs(60));
    let Ok((terminated, stage, again, hits)) = got else {
        panic!("{call}: no answer in 60 s");
    };
    assert_eq!(
        (terminated, stage, again),
        (true, Some("before".to_string()), Some("again".to_string())),
        "{call} (fast paths {fast})"
    );
    hits
}

/// The step-10 loop of indexOf has no back edge and calls no JS on a hole, so it takes one
/// interrupt budget unit per index (`Cx::poll_interrupt`): termination stops a walk over
/// 2^53 - 1 holes, with or without a getter at index 0.
#[test]
fn termination_stops_index_of_over_a_long_hole_range() {
    for call in [
        "Array.prototype.indexOf.call({length: 2 ** 53 - 1}, 1)",
        "Array.prototype.indexOf.call({length: 2 ** 53 - 1, get 0() { return 0; }}, 1)",
    ] {
        assert_terminates(call);
    }
}

/// The M2-P4 loops over indices poll the same way (M2-P2-POLL): a walk over 2^53 - 1 holes or
/// missing elements with no JS call stops on termination.
#[test]
fn termination_stops_the_m2_p4_index_walks() {
    for call in [
        "Array.prototype.forEach.call({length: 2 ** 53 - 1}, function () {})",
        "Array.prototype.every.call({length: 2 ** 53 - 1}, function () { return false; })",
        "Array.prototype.lastIndexOf.call({length: 2 ** 53 - 1}, 1)",
        "Array.prototype.includes.call({length: 2 ** 53 - 1}, 1)",
        "Array.prototype.reverse.call({length: 2 ** 53 - 1})",
        "Array.prototype.sort.call({length: 2 ** 53 - 1})",
        "Array.prototype.copyWithin.call({length: 2 ** 53 - 1}, 1, 0)",
        "Array.prototype.reduce.call({length: 2 ** 53 - 1}, function () {}, 0)",
        "Array.prototype.find.call({length: 2 ** 53 - 1}, Math.max)",
        "Array.prototype.flat.call({length: 2 ** 53 - 1})",
    ] {
        assert_terminates(call);
    }
}

/// `join` and `toLocaleString` leave out the indices that surely have no element, and take one
/// interrupt budget unit for each of them too. With a proxy, a string that is not empty or a typed
/// array on the prototype chain, and with an index key among many names, they read each index.
#[test]
fn termination_stops_a_join_over_a_long_hole_range() {
    const SETUP: &str = "var J = Array.prototype.join, L = Array.prototype.toLocaleString;
         var H = 4294967295, few = { length: 50000 }, many = { length: H }, long = [], C = Array;
         function on(p) { return Object.setPrototypeOf({ length: H }, p); }
         for (var i = 0; i < 5000; i++) many['name' + i] = i;
         Object.defineProperty(many, 5, { get() { return ''; } });
         for (i = 0; i < 50000; i++) long[i] = 0; for (i = 0; i < 50000; i++) delete long[i];
         for (i = 0; i < 9; i++) C = class extends C {}
         var sub = new C(); sub.length = H;";
    for call in [
        "J.call(few)",
        "L.call(few)",
        "J.call(few, '')",
        "J.call({ length: H }, '')",
        "J.call(long)",
        "L.call(long)",
        "J.call(sub, '')",
        "J.call(on(new Proxy([], {})), '')",
        "J.call(on(new String('')), '')",
        "J.call(on(new String('a')), '')",
        "J.call(on(new Uint8Array(0)), '')",
        "L.call(on(new String('a')))",
        "J.call(many, '')",
        "L.call(many)",
    ] {
        for fast in [true, false] {
            assert_terminates_after(SETUP, call, fast);
        }
    }
}

/// A run of `n` elements with no text has at most log2(n / 64) + 1 searches for the next element, also
/// when no search leaves an index out (each element here is there, and undefined; the object is no
/// Array, whose undefined elements `join` reads in one go).
#[test]
fn a_run_with_no_text_has_few_searches() {
    for f in ["join", "toLocaleString"] {
        let src = format!(
            "var o = {{ length: 10000 }}; for (var i = 0; i < 10000; i++) o[i] = undefined;
             print(Array.prototype.{f}.call(o).length);"
        );
        let (out, hits) = run_counting(src.leak(), "join-holes");
        assert_eq!((out.unwrap(), hits), (vec!["9999".to_owned()], 8), "{f}");
    }
}

/// M2-P4 (B-ARRAY): names, lengths and attributes of the new methods, `get Array[@@species]`,
/// and the two Object statics of this module. (`Array.fromAsync`: M6-P1, `array_from_async.rs`.)
#[test]
fn the_m2_p4_functions_are_installed() {
    assert_eq!(
        run_both(
            r#"var names = ['at','concat','copyWithin','every','fill','filter','find','findIndex','findLast','findLastIndex','flat','flatMap','forEach','includes','lastIndexOf','map','reduce','reduceRight','reverse','shift','slice','some','sort','splice','toLocaleString','toReversed','toSorted','toSpliced','unshift','with','keys','entries'];
             var out = [];
             for (var i = 0; i < names.length; i++) { var f = Array.prototype[names[i]]; out.push(f.name + '/' + f.length); }
             print(out.join(' '));
             print(Array.from.length, Array.of.length, Object.fromEntries.length, Object.groupBy.length, Object.groupBy.name);
             var d = Object.getOwnPropertyDescriptor(Array, Symbol.species);
             print(typeof d.get, d.set, d.enumerable, d.configurable, d.get.name, Array[Symbol.species] === Array);
             var m = Object.getOwnPropertyDescriptor(Array.prototype, 'map'); print(m.writable, m.enumerable, m.configurable);
             print(Object.getOwnPropertyNames(Array).join());
             print(Array.prototype.keys === Array.prototype.entries, Array.prototype.values === Array.prototype[Symbol.iterator]);"#
        ),
        lines(&[
            "at/1 concat/1 copyWithin/2 every/1 fill/1 filter/1 find/1 findIndex/1 findLast/1 findLastIndex/1 flat/0 flatMap/1 forEach/1 includes/1 lastIndexOf/1 map/1 reduce/1 reduceRight/1 reverse/0 shift/0 slice/2 some/1 sort/1 splice/2 toLocaleString/0 toReversed/0 toSorted/1 toSpliced/2 unshift/1 with/2 keys/0 entries/0",
            "1 0 1 2 groupBy",
            "function undefined false true get [Symbol.species] true",
            "true false true",
            "length,name,prototype,isArray,from,fromAsync,of",
            "false true",
        ])
    );
}

/// `forEach`, `map`, `filter`, `some`, `every`, `reduce`, `reduceRight`, `find*`, `includes`
/// and `lastIndexOf` (§23.1.3): holes are skipped (HasProperty) except by `find*` and
/// `includes`, `length` is read once, array-likes work, and a callback that is not callable is
/// a TypeError.
#[test]
fn callback_methods_skip_holes_and_read_array_likes() {
    assert_eq!(
        run_both(
            r#"var a = [1, , 3, 4];
             var seen = []; a.forEach(function (v, i, o) { seen.push(i + ':' + v + ':' + (o === a) + ':' + this.t); }, {t: 'T'}); print(seen.join());
             print(a.map(function (v) { return v * 2; }).length, 1 in a.map(function (v) { return v; }), a.filter(function (v) { return v > 1; }).join());
             print(a.some(function (v) { return v === undefined; }), a.every(function (v) { return v > 0; }), [].every(function () { return false; }), [].some(function () { return true; }));
             print(a.reduce(function (x, y) { return x + y; }), a.reduce(function (x, y) { return x + ',' + y; }, 's'), a.reduceRight(function (x, y) { return x + ',' + y; }));
             print([, , 5].reduce(function (x, y) { return x + y; }), [, , 5].reduceRight(function (x, y, i) { return x + y + i; }, 10));
             var al = {length: 3, 0: 'x', 2: 'z'};
             print(Array.prototype.map.call(al, function (v) { return v + '!'; }).join('|'), Array.prototype.filter.call(al, function () { return true; }).length);
             print(Array.prototype.find.call(al, function (v) { return v === undefined; }), Array.prototype.findIndex.call(al, function (v) { return v === undefined; }), Array.prototype.findLast.call(al, function (v) { return v; }), Array.prototype.findLastIndex.call(al, function (v) { return v === 'q'; }));
             print([1, 2, 3].includes(3, -1), [1, 2, 3].includes(1, 1), [, ].includes(undefined), [, ].indexOf(undefined), [0].includes(-0), ['a'].includes('a', Infinity));
             print([1, 2, 1, 2].lastIndexOf(2), [1, 2, 1, 2].lastIndexOf(2, 2), [1, 2].lastIndexOf(1, -3), [1, 2].lastIndexOf(2, undefined), [1, 2].lastIndexOf(1, -Infinity));
             var calls = 0; [1, 2, 3].forEach(function (v, i, o) { calls++; if (i === 0) { o.push(4); o.length = 2; } }); print(calls);
             var errs = [];
             ['forEach', 'map', 'filter', 'some', 'every', 'reduce', 'reduceRight', 'find', 'findIndex', 'findLast', 'findLastIndex', 'flatMap'].forEach(function (m) {
               try { [1][m]({}); errs.push(m + ':none'); } catch (e) { errs.push(e.constructor === TypeError ? 'T' : e.name); }
             });
             print(errs.join(''));
             try { [].reduce(function () {}); } catch (e) { print(e.constructor === TypeError); }
             try { [, , ].reduceRight(function () {}); } catch (e) { print(e.constructor === TypeError); }"#
        ),
        lines(&[
            "0:1:true:T,2:3:true:T,3:4:true:T",
            "4 false 3,4",
            "false true true false",
            "8 s,1,3,4 4,3,1",
            "5 17",
            "x!||z! 2",
            "undefined 1 z -1",
            "true false true -1 true false",
            "3 1 -1 -1 -1",
            "2",
            "TTTTTTTTTTTT",
            "true",
            "true",
        ])
    );
}

/// ArraySpeciesCreate (§10.4.2.3): `constructor[@@species]` makes the result of `map`,
/// `filter`, `slice`, `splice`, `concat`, `flat` and `flatMap`; null and undefined give an
/// Array, a non-constructor a TypeError; a non-array receiver always gets an Array.
/// IsConcatSpreadable (§23.1.3.2.1).
#[test]
fn array_species_create_and_is_concat_spreadable() {
    assert_eq!(
        run_both(
            r#"var a = [1, 2, 3];
             a.constructor = {};
             a.constructor[Symbol.species] = function (n) { this.args = arguments.length + ':' + n; };
             var r = a.map(function (x) { return x; }); print(r.args, r[2], Array.isArray(r), r.length);
             print(a.filter(function () { return true; }).args, a.slice(1).args, a.slice(1).length, a.splice(0, 1).args, a.concat().args, a.flat().args, a.flatMap(function (x) { return x; }).args);
             var b = [1]; b.constructor = {}; b.constructor[Symbol.species] = null; print(Array.isArray(b.map(function (x) { return x; })));
             var c = [1]; c.constructor = undefined; print(Array.isArray(c.slice()));
             var d = [1]; d.constructor = {}; d.constructor[Symbol.species] = 1;
             try { d.map(function () {}); } catch (e) { print(e.constructor === TypeError); }
             var e = [1]; e.constructor = 0; try { e.slice(); print('no throw'); } catch (x) { print('threw'); }
             var f = {length: 1, 0: 'q', constructor: function () { throw new Error('not used'); }};
             print(Array.isArray(Array.prototype.map.call(f, function (x) { return x; })));
             var spread = {length: 2, 0: 'a', 1: 'b'}; spread[Symbol.isConcatSpreadable] = true;
             var noSpread = [7, 8]; noSpread[Symbol.isConcatSpreadable] = false;
             var cc = [1].concat(spread, noSpread, 'str', [[2]], [, 3]);
             print(cc.length, cc[1], cc[2], cc[3] === noSpread, cc[4], Array.isArray(cc[5]), 7 in cc, cc[8]);"#
        ),
        lines(&[
            "1:3 3 false undefined",
            "1:0 1:2 2 1:1 1:0 1:0 1:0",
            "true",
            "true",
            "true",
            "threw",
            "true",
            "8 a b true str true true undefined",
        ])
    );
}

/// `sort` and `toSorted` (§23.1.3.30, §23.1.3.34): a stable sort, undefined values then holes
/// at the end, code-unit order without a comparator, the array unchanged when the comparator
/// throws, and the comparator check before ToObject.
#[test]
fn sort_is_stable_and_puts_undefined_and_holes_last() {
    assert_eq!(
        run_both(
            r#"print([5, 1, 4, 10, 2].sort().join(), [5, 1, 4, 10, 2].sort(function (x, y) { return x - y; }).join());
             var h = [3, undefined, , 1, , 2]; h.sort(); print(h.length, h.join('|'), 4 in h, 5 in h, 3 in h);
             var st = []; for (var i = 0; i < 100; i++) st.push({k: i % 3, i: i});
             st.sort(function (x, y) { return x.k - y.k; });
             var stable = true; for (var i = 1; i < 100; i++) { if (st[i - 1].k === st[i].k && st[i - 1].i > st[i].i) stable = false; } print(stable, st[0].i, st[99].i);
             var big = []; for (var i = 0; i < 2000; i++) big.push((i * 7919) % 2000);
             var copy = big.toSorted(function (x, y) { return y - x; }); var ok = copy.length === 2000; for (var i = 0; i < 2000; i++) if (copy[i] !== 1999 - i) ok = false; print(ok, big[1]);
             var t = [3, 1, 2]; try { t.sort(function () { throw new Error('cmp'); }); } catch (e) { print(e.message, t.join()); }
             print(['b', 'a', 'B', '\uD800', '￿', 'aa', ''].sort().map(function (s) { return s.length ? s.charCodeAt(0) : -1; }).join());
             var objs = [{toString: function () { return 'b'; }}, {toString: function () { return 'a'; }}]; print(objs.sort()[0].toString());
             var al = {length: 4, 0: 'd', 1: 'b', 3: 'a'}; Array.prototype.sort.call(al); print(al[0], al[1], al[2], 3 in al, al.length);
             print([, 1, , 0].toSorted().length, [, 1].toSorted()[1], 1 in [, 1].toSorted());
             try { [].sort(null); } catch (e) { print(e.constructor === TypeError); }
             try { [].toSorted('x'); } catch (e) { print(e.constructor === TypeError); }
             var nan = [3, 1, 2].sort(function () { return NaN; }); print(nan.join());
             var calls = 0; [1, 2].sort(function (x, y) { calls++; return x - y; }); print(calls > 0);"#
        ),
        lines(&[
            "1,10,2,4,5 1,2,4,5,10",
            "6 1|2|3||| false false true",
            "true 0 98",
            "true 1919",
            "cmp 3,1,2",
            "-1,66,97,97,98,55296,65535",
            "a",
            "a b d false 4",
            "4 undefined true",
            "true",
            "true",
            "3,1,2",
            "true",
        ])
    );
}

/// `sort` and `toSorted` without a comparator: SortCompare (§23.1.3.30.2 steps 5-6) calls
/// ToString on both values at every comparison, so an object's `toString` runs twice per
/// comparison of [x, x, x], and a throw from the 4th call ends the sort with the array
/// unchanged. Primitives sort as before. The number of comparisons is
/// implementation-defined (§23.1.3.30.1 step 4): V8 makes 2 for 3 values (node prints 4
/// calls), ep9's merge sort makes 3 (6 calls), so the script counts the comparisons of the
/// same sort with a comparator and prints whether the calls are twice that.
#[test]
fn sort_converts_both_values_at_each_comparison() {
    assert_eq!(
        run_both(
            r#"function counting() { var o = {n: 0, toString: function () { o.n++; return 'a'; }}; return o; }
             var cmp = 0; [1, 1, 1].sort(function () { cmp++; return 0; });
             var x = counting(); [x, x, x].sort(); print('sort', x.n === 2 * cmp, x.n >= 4);
             var y = counting(); [y, y, y].toSorted(); print('toSorted', y.n === 2 * cmp, y.n >= 4);
             var z = counting(); [z, 'b', 1, z].sort(); print('mixed', z.n > 2);
             function fourth() { var o = {n: 0, toString: function () { o.n++; if (o.n === 4) throw new Error('fourth'); return 'a'; }}; return o; }
             var f = fourth(); var arr = [f, f, f]; try { arr.sort(); print('sort no throw'); } catch (e) { print('sort', e.message, f.n, arr[0] === f); }
             var g = fourth(); try { [g, g, g].toSorted(); print('toSorted no throw'); } catch (e) { print('toSorted', e.message, g.n); }
             print([3, 'b', 1, true, null, 'a'].sort().join());
             try { [Symbol(), 1].sort(); } catch (e) { print(e.constructor === TypeError); }"#
        ),
        lines(&[
            "sort true true",
            "toSorted true true",
            "mixed true",
            "sort fourth 4 true",
            "toSorted fourth 4",
            "1,3,a,b,,true",
            "true",
        ])
    );
}

/// The index arithmetic of `slice`, `splice`, `toSpliced`, `copyWithin`, `fill`, `reverse`,
/// `shift`, `unshift`, `at`, `toReversed` and `with`, on arrays with holes and on array-likes,
/// with the 2^53 - 1 length checks.
#[test]
fn slice_splice_copy_within_fill_reverse_shift_unshift_at_with() {
    assert_eq!(
        run_both(
            r#"var a = [1, 2, 3, 4, 5];
             print(a.slice(-2).join(), a.slice(1, -1).join(), a.slice(10).length, a.slice(-Infinity, Infinity).length, a.slice(2, 1).length);
             var s = [1, 2, 3, 4, 5]; print(s.splice(-2).join(), s.join(), s.splice(1, 0, 'a', 'b').length, s.join(), s.splice().length, s.splice(0, 1, 9).join(), s.join());
             var s2 = [1, 2, 3]; print(s2.splice(1, Infinity).join(), s2.join(), s2.splice(0, -1, 'x').length, s2.join());
             print([1, 2, 3].toSpliced(1).join(), [1, 2, 3].toSpliced().join(), [1, 2, 3].toSpliced(-1, 1, 'p', 'q').join(), [, 1].toSpliced(0, 0).hasOwnProperty(0));
             print([1, 2, 3, 4, 5].copyWithin(1, 0).join(), [1, 2, 3, 4, 5].copyWithin(0, 2, 4).join(), [1, , 3].copyWithin(0, 1).hasOwnProperty(0), [1, 2, 3, 4, 5].copyWithin(-2, -4, -3).join());
             print([1, 2, 3].fill(7).join(), [1, 2, 3].fill(7, -1).join(), [1, 2, 3].fill(7, 1, 2).join(), Array.prototype.fill.call({length: 2}, 'f')[1]);
             var r = [1, , 3, 4]; r.reverse(); print(r.join('|'), 2 in r, 1 in r);
             var al = {length: 3, 0: 'a', 2: 'c'}; Array.prototype.reverse.call(al); print(al[0], 1 in al, al[2]);
             var sh = [1, 2, 3]; print(sh.shift(), sh.join(), [].shift(), Array.prototype.shift.call({length: 0}));
             var o = {length: 2, 0: 'x', 1: 'y'}; print(Array.prototype.shift.call(o), o.length, o[0], 1 in o);
             var u = [3]; print(u.unshift(1, 2), u.join(), u.unshift(), Array.prototype.unshift.call({length: 1, 0: 'b'}, 'a'));
             print([1, 2, 3].at(0), [1, 2, 3].at(-4), [1, 2, 3].at(1.7), [1, 2, 3].toReversed().join(), [, 1].toReversed().hasOwnProperty(1));
             print([1, 2, 3].with(0, 'z').join(), [1, 2, 3].with(-3, 'y').join());
             try { [1].with(1, 0); } catch (e) { print(e.constructor === RangeError); }
             try { [1].with(-2, 0); } catch (e) { print(e.constructor === RangeError); }
             try { Array.prototype.unshift.call({length: Math.pow(2, 53) - 1}, 1); } catch (e) { print(e.constructor === TypeError); }
             try { Array.prototype.splice.call({length: Math.pow(2, 53) - 1}, 0, 0, 1); } catch (e) { print(e.constructor === TypeError); }
             print(Array.prototype.unshift.call({length: Math.pow(2, 53) - 1}));"#
        ),
        lines(&[
            "4,5 2,3,4 0 5 0",
            "4,5 1,2,3 0 1,a,b,2,3 0 1 9,a,b,2,3",
            "2,3 1 0 x,1",
            "1 1,2,3 1,2,p,q true",
            "1,1,2,3,4 3,4,3,4,5 false 1,2,3,2,5",
            "7,7,7 1,2,7 1,7,3 f",
            "4|3||1 false true",
            "c false a",
            "1 2,3 undefined undefined",
            "x 1 y false",
            "3 1,2,3 3 2",
            "1 undefined 2 3,2,1 true",
            "z,2,3 y,2,3",
            "true",
            "true",
            "true",
            "true",
            "9007199254740991",
        ])
    );
}

/// `flat` and `flatMap` (FlattenIntoArray, §23.1.3.13.1): depth conversion, holes, array-likes
/// (only Arrays are flattened), a mapper with `thisArg`, and 100 nested levels.
#[test]
fn flat_and_flat_map() {
    assert_eq!(
        run_both(
            r#"var n = [1, [2, [3, [4, [5]]]]];
             print(n.flat().length, n.flat(2).length, n.flat(Infinity).join(), n.flat(0).length, n.flat(-1).length, n.flat('1').length);
             print([1, , 3, [4, , 6]].flat().join('|'), [1, , 3, [4, , 6]].flat().length);
             print([1, 2].flatMap(function (x, i, o) { return [x, i, o.length]; }).join(), [1, 2].flatMap(function (x) { return [[x]]; })[0].length, [1].flatMap(function () { return this.v; }, {v: 'tv'}).join());
             var al = {length: 2, 0: [1], 1: 2}; print(Array.prototype.flat.call(al).join());
             var notArr = {length: 1, 0: 'x'}; print([notArr].flat()[0] === notArr);
             var deep = []; var cur = deep; for (var i = 0; i < 100; i++) { var nx = []; cur.push(nx); cur = nx; } cur.push('end'); print(deep.flat(Infinity).join());"#
        ),
        lines(&[
            "3 4 1,2,3,4,5 2 2 3",
            "1|3|4|6 4",
            "1,0,2,2,1,2 1 tv",
            "1,2",
            "true",
            "end",
        ])
    );
}

/// `Array.from` (§23.1.2.1) over an iterable (closed when the mapper throws) and an array-like,
/// with a constructor `this`; `Array.of` (§23.1.2.3).
#[test]
fn array_from_and_array_of() {
    assert_eq!(
        run_both(
            r#"print(Array.from('a😀b').length, Array.from([1, 2], function (v, i) { return v + i + this.d; }, {d: 10}).join(), Array.from({length: 2, 0: 'p'}).join('|'), Array.from({length: 0}).length);
             var it = {}; it[Symbol.iterator] = function () { var i = 0; return {next: function () { i++; return {done: i > 3, value: i}; }, return: function () { print('closed'); return {}; }}; };
             print(Array.from(it).join(), Array.from(it, function (v) { return v * v; }).join());
             try { Array.from(it, function (v) { if (v === 2) throw new Error('map'); return v; }); } catch (e) { print(e.message); }
             function C() { this.made = arguments.length + ':' + arguments[0]; }
             var c1 = Array.from.call(C, [1, 2]); print(c1.made, c1.length, c1[1], c1 instanceof C);
             var c2 = Array.from.call(C, {length: 2, 0: 'a'}); print(c2.made, c2.length, c2[0]);
             var c3 = Array.from.call({}, [1]); print(Array.isArray(c3));
             print(Array.of().length, Array.of(3).length, Array.of(3)[0], Array.of.call(C, 'x', 'y').made, Array.of.call(C, 'x').length, Array.isArray(Array.of.call(undefined, 1)));
             try { Array.from([], 'no'); } catch (e) { print(e.constructor === TypeError); }
             try { Array.from(null); } catch (e) { print(e.constructor === TypeError); }
             var bad = {}; bad[Symbol.iterator] = 1; try { Array.from(bad); } catch (e) { print(e.constructor === TypeError); }
             var nulled = {length: 1, 0: 'n'}; nulled[Symbol.iterator] = null; print(Array.from(nulled).join());"#
        ),
        lines(&[
            "3 11,13 p| 0",
            "1,2,3 1,4,9",
            "closed",
            "map",
            "0:undefined 2 2 true",
            "1:2 2 a",
            "true",
            "0 1 3 1:2 1 true",
            "true",
            "true",
            "true",
            "n",
        ])
    );
}

/// `keys` and `entries` (VM builtins 0.28 and 0.29): array iterators of kind key and key+value
/// (§23.1.5.1). A key step reads no element; the length is read at every step; for-of and
/// spread take the generic protocol.
#[test]
fn keys_and_entries_iterators() {
    assert_eq!(
        run_both(
            r#"var a = ['x', 'y'];
             var k = a.keys(), e = a.entries();
             print(k.next === [][Symbol.iterator]().next, k[Symbol.iterator]() === k, Object.prototype.toString.call(e));
             var r = k.next(); print(r.value, r.done, k.next().value, k.next().done, k.next().value);
             r = e.next(); print(Array.isArray(r.value), r.value.length, r.value[0], r.value[1], e.next().value.join(), e.next().done);
             var out = []; for (var p of a.entries()) out.push(p[0] + '=' + p[1]); print(out.join());
             var ks = []; for (var i of [, , 'c'].keys()) ks.push(i); print(ks.join());
             print([...'ab'].join(), [...['m', 'n'].keys()].join(), [...['m', 'n'].entries()].join('|'));
             var al = {length: 2, 0: 'g'}; print([...Array.prototype.entries.call(al)].join('|'), [...Array.prototype.keys.call(al)].join());
             var grow = [1]; var gi = grow.keys(); gi.next(); grow.push(2); print(gi.next().value, gi.next().done, (grow.push(3), gi.next().done));
             var getterHit = 0; var g = {length: 1, get 0() { getterHit++; return 'v'; }};
             var gk = Array.prototype.keys.call(g); gk.next(); print(getterHit); Array.prototype.entries.call(g).next(); print(getterHit);
             try { Array.prototype.keys.call(null); } catch (x) { print(x.constructor === TypeError); }
             var str = Array.prototype.entries.call('hi'); print(str.next().value.join());"#
        ),
        lines(&[
            "true true [object Array Iterator]",
            "0 false 1 true undefined",
            "true 2 0 x 1,y true",
            "0=x,1=y",
            "0,1,2",
            "a,b 0,1 0,m|1,n",
            "0,g|1, 0,1",
            "1 true true",
            "0",
            "1",
            "true",
            "0,h",
        ])
    );
}

/// `Array.prototype.push` on any object (§23.1.3.23): ToObject, LengthOfArrayLike, `[[Set]]`
/// for each item and for `length`, and the TypeError past 2^53 - 1.
#[test]
fn push_is_generic() {
    assert_eq!(
        run_both(
            r#"var o = {length: 1, 0: 'a'}; print(Array.prototype.push.call(o, 'b', 'c'), o.length, o[2]);
             var e = {}; print(Array.prototype.push.call(e), e.length);
             var w = {length: '2'}; print(Array.prototype.push.call(w, 'x'), w[2], typeof w.length);
             var log = []; var g = {get length() { log.push('get'); return 3; }, set length(v) { log.push('set ' + v); }};
             print(Array.prototype.push.call(g, 1), log.join());
             try { Array.prototype.push.call({length: Math.pow(2, 53) - 1}, 1); } catch (x) { print(x.constructor === TypeError); }
             print(Array.prototype.push.call({length: Math.pow(2, 53) - 1}));
             try { Array.prototype.push.call('ab', 'c'); } catch (x) { print(x.constructor === TypeError); }
             var n = Array.prototype.push.call(5, 1); print(n);
             try { Array.prototype.push.call(undefined); } catch (x) { print(x.constructor === TypeError); }"#
        ),
        lines(&[
            "3 3 c",
            "0 0",
            "3 x number",
            "4 get,set 4",
            "true",
            "9007199254740991",
            "true",
            "1",
            "true",
        ])
    );
}

/// `Array.prototype.push` on an Array whose `length` is read-only (a DICTIONARY array since
/// M5-P2 ELEM2) or would pass 2^32 - 1 (§23.1.3.23 steps 5-6, §10.4.2.1): the `[[Set]]` of the
/// new index or of `length` fails with a TypeError, and a key past the last index is an
/// ordinary property before `length` throws a RangeError. node v24.22.0 (third_party/shells)
/// prints the same.
#[test]
fn push_on_a_read_only_length_and_at_the_index_limit() {
    assert_eq!(
        run_both(
            r#"var a = [1]; Object.defineProperty(a, 'length', {writable: false});
             try { a.push(2); print('no throw'); } catch (x) { print(x.constructor.name, a.length, a[1]); }
             var d = [1, 2]; Object.defineProperty(d, 'length', {writable: false});
             try { d.push(); print('no throw'); } catch (x) { print(x.constructor.name, d.length); }
             var f = Object.freeze([]); try { f.push(1); } catch (x) { print(x.constructor.name, f.length); }
             var b = []; b.length = 4294967295;
             try { b.push(1); print('no throw'); } catch (x) { print(x.constructor.name, b[4294967295], b.length); }
             var c = []; c.length = 4294967294; print(c.push(7), c[4294967294], c.length);"#
        ),
        lines(&[
            "TypeError 1 undefined",
            "TypeError 2",
            "TypeError 0",
            "RangeError 1 4294967295",
            "4294967295 7 4294967295",
        ])
    );
}

/// `Object.fromEntries` (§20.1.2.7) and `Object.groupBy` (§20.1.2.12; defined by this module on
/// %Object%): groups in first-appearance order on a null-prototype object, and the iterator
/// closed when the callback throws.
#[test]
fn object_from_entries_and_group_by() {
    assert_eq!(
        run_both(
            r#"var o = Object.fromEntries([['a', 1], ['b', 2], ['a', 3]]); print(Object.keys(o).join(), o.a, o.b);
             var it = {}; var closed = 0; it[Symbol.iterator] = function () { return {next: function () { return {done: false, value: 7}; }, return: function () { closed++; return {}; }}; };
             try { Object.fromEntries(it); } catch (e) { print(e.constructor === TypeError, closed); }
             try { Object.fromEntries(null); } catch (e) { print(e.constructor === TypeError); }
             var g = Object.groupBy([1, 2, 3, 4, 5, 6], function (v, i) { return v % 3 === 0 ? 'three' : i < 2 ? 'low' : 'rest'; });
             print(Object.keys(g).join(), g.low.join(), g.rest.join(), g.three.join(), g.toString, Array.isArray(g.low));
             var n = Object.groupBy('abca', function (c) { return c; }); print(Object.keys(n).join(), n.a.length);
             var num = Object.groupBy([1, 2, 3], function (v) { return v > 1 ? 2 : 1; }); print(Object.keys(num).join(), num[2].join());
             try { Object.groupBy([1], null); } catch (e) { print(e.constructor === TypeError); }
             try { Object.groupBy(null, function () {}); } catch (e) { print(e.constructor === TypeError); }
             var c2 = 0; var it2 = {}; it2[Symbol.iterator] = function () { return {next: function () { return {done: false, value: 1}; }, return: function () { c2++; return {}; }}; };
             try { Object.groupBy(it2, function () { throw new Error('cb'); }); } catch (e) { print(e.message, c2); }"#
        ),
        lines(&[
            "a,b 3 2",
            "true 1",
            "true",
            "low,three,rest 1,2 4,5 3,6 undefined true",
            "a,b,c 2",
            "1,2 2,3",
            "true",
            "true",
            "cb 1",
        ])
    );
}

/// `toLocaleString` (§23.1.3.32): Invoke(element, "toLocaleString") for each element that is
/// not undefined or null, joined with "," (as V8).
#[test]
fn to_locale_string_invokes_each_element() {
    assert_eq!(
        run_both(
            r#"var x = {toLocaleString: function () { return 'X' + (this === x); }};
             print([x, null, undefined, x].toLocaleString(), [].toLocaleString() === '', [{toLocaleString: function () { return 5; }}].toLocaleString());
             try { [{toLocaleString: 1}].toLocaleString(); } catch (e) { print(e.constructor === TypeError); }
             print(Array.prototype.toLocaleString.call({length: 2, 0: x}));"#
        ),
        lines(&["Xtrue,,,Xtrue true 5", "true", "Xtrue,",])
    );
}

// ---- ARRAY-DENSE-FAST: the guards of the dense-Array fast paths ------------------------------

/// Runs `src` and gives its lines and the hits of the FASTDIFF row `row` in that run (the
/// ep9_vm feature `fastdiff-hits` is on in this crate's tests; the counters are per thread).
/// The run with GC stress must print the same lines.
fn run_counting(src: &'static str, row: &str) -> (Result<Vec<String>, String>, u64) {
    let _ = ep9_vm::internals::take_fastdiff_hits();
    let out = common::run(src, false);
    let hits = ep9_vm::internals::take_fastdiff_hits()
        .into_iter()
        .find(|(n, _)| *n == row)
        .map_or(0, |(_, n)| n);
    assert_eq!(common::run(src, true), out, "GC stress: {src}");
    (out, hits)
}

/// `shift` takes the dense fast path (`Cx::dense_shift`, FASTDIFF row `array-dense-shift`) for
/// an extensible Array that is not a prototype, with a dense store and a writable `length` (also a
/// holey kind with no hole or with one, `length` 0, and a realm whose no-elements fuse popped, as in
/// JetStream), and declines for each other case: not extensible, sealed, frozen, a read-only `length`, an
/// accessor element, a prototype, a proxy, an array-like, and a hole with an element on
/// `Array.prototype`. The lines are node v26.13.1's for the same script.
#[test]
fn shift_takes_the_dense_fast_path_only_when_each_guard_holds() {
    let cases: &[(&str, &'static str, &[&str], u64)] = &[
        (
            "packed",
            "var a = [1, 2, 3]; print(a.shift(), a.join(), a.length);",
            &["1 2,3 2"],
            1,
        ),
        (
            "a holey kind with no hole",
            "var h = new Array(3); h[0] = 'x'; h[1] = 'y'; h[2] = 'z'; print(h.shift(), h.join(), h.length);",
            &["x y,z 2"],
            1,
        ),
        (
            "a Proxy prototype pops the fuse",
            "var J = {__proto__: new Proxy({}, {get: function () { throw new Error('no'); }})}; var a = [1, 2]; print(a.shift(), a.join(), a.length);",
            &["1 2 1"],
            1,
        ),
        (
            "length 0",
            "var e = []; print(e.shift(), e.length);",
            &["undefined 0"],
            1,
        ),
        (
            "a hole",
            "var a = [1, , 3]; print(a.shift(), a.length, 0 in a, a[1]);",
            &["1 2 false 3"],
            1,
        ),
        (
            "a hole in a DOUBLE store",
            "var d = [1.5, 2.5, 3.5]; delete d[1]; print(d.shift(), 0 in d, d[1], d.length);",
            &["1.5 false 3.5 2"],
            1,
        ),
        (
            "not extensible",
            "var a = Object.preventExtensions([1, 2, 3]); print(a.shift(), a.join(), a.length);",
            &["1 2,3 2"],
            0,
        ),
        (
            "sealed",
            "var a = Object.seal([1, 2]); try { a.shift(); } catch (e) { print(e.name, a.join(), a.length); }",
            &["TypeError 2,2 2"],
            0,
        ),
        (
            "frozen",
            "var a = Object.freeze([1, 2]); try { a.shift(); } catch (e) { print(e.name, a.join(), a.length); }",
            &["TypeError 1,2 2"],
            0,
        ),
        (
            "a read-only length",
            "var a = [1, 2, 3]; Object.defineProperty(a, 'length', {writable: false}); try { a.shift(); } catch (e) { print(e.name, a.join(), a.length); }",
            &["TypeError 2,3, 3"],
            0,
        ),
        (
            "an accessor element",
            "var a = [1, 2, 3]; Object.defineProperty(a, 1, {get: function () { print('get'); return 'g'; }, set: function (v) { print('set', v); }, configurable: true}); print(a.shift(), a.length, a[0]);",
            &["get", "set 3", "1 2 g"],
            0,
        ),
        (
            "a prototype",
            "var a = [1, 2, 3]; var c = Object.create(a); print(a.shift(), a.join(), c[0], c.length);",
            &["1 2,3 2 2"],
            0,
        ),
        (
            "a proxy of an Array",
            "var p = new Proxy([1, 2], {}); print(Array.prototype.shift.call(p), p.length, p[0]);",
            &["1 1 2"],
            0,
        ),
        (
            "an array-like",
            "var o = {length: 2, 0: 'a', 1: 'b'}; print(Array.prototype.shift.call(o), o.length, o[0], 1 in o);",
            &["a 1 b false"],
            0,
        ),
        (
            "a hole and an element on Array.prototype",
            "Array.prototype[1] = 'P'; var a = [0, , 2]; print(a.shift(), a.join(), a.length, a.hasOwnProperty(0)); delete Array.prototype[1];",
            &["0 P,2 2 true"],
            0,
        ),
    ];
    for &(name, src, want, hits) in cases {
        let (out, got) = run_counting(src, "array-dense-shift");
        assert_eq!(out, lines(want), "{name}");
        assert_eq!(got, hits, "{name}: fast path hits");
    }
}

/// The loops of `indexOf`, `lastIndexOf` and `includes` take the dense fast path
/// (`Cx::dense_index_of`, `dense_last_index_of`, `dense_includes`; FASTDIFF row
/// `array-dense-search`) on an Array with a dense store, also a frozen one, and stop at a hole
/// (also in a DOUBLE store, so `includes(NaN)` does not match it) or an index past `length`,
/// where the spec steps run (an element on `Array.prototype`, a proxy `has` trap on the chain,
/// a `fromIndex` that cuts the Array); they decline for an accessor element (DICTIONARY), a
/// proxy and an array-like. IsStrictlyEqual and SameValueZero (NaN, -0, strings, objects,
/// symbols, BigInts). The lines are node v26.13.1's.
#[test]
fn index_of_last_index_of_and_includes_take_the_dense_fast_path_up_to_a_hole() {
    let cases: &[(&str, &'static str, &[&str], bool)] = &[
        (
            "mixed Values",
            "var a = [1, 2, 3, 2, 'x', -0, NaN, null, undefined, true]; print(a.indexOf(2), a.lastIndexOf(2), a.includes(2), a.indexOf(4), a.includes(4), a.indexOf(0), a.lastIndexOf(0), a.includes(-0), a.indexOf(NaN), a.includes(NaN), a.lastIndexOf(NaN), a.indexOf(undefined), a.includes(null), a.indexOf(true), a.indexOf('x'));",
            &["1 3 true -1 false 5 5 true -1 true -1 8 true 9 4"],
            true,
        ),
        (
            "doubles and fromIndex",
            "var d = [0.5, 1, 1.5, NaN, -0]; print(d.indexOf(1), d.indexOf(1.5), d.includes(NaN), d.indexOf(NaN), d.lastIndexOf(0), d.indexOf('1'), d.indexOf(1, 2), d.lastIndexOf(1, -4));",
            &["1 2 true -1 4 -1 -1 1"],
            true,
        ),
        (
            "strings, objects, symbols, BigInts",
            "var s = ['x', 'ab' + 'cd', 'abcd']; var o = {}; var objs = [{}, o, Symbol.iterator, 5n]; print(s.indexOf('abc' + 'd'), s.lastIndexOf('a' + 'bcd'), objs.indexOf(o), objs.includes({}), objs.indexOf(Symbol.iterator), objs.includes(5n), objs.indexOf(5));",
            &["1 2 1 false 2 true -1"],
            true,
        ),
        (
            "frozen",
            "var f = Object.freeze([1, 2, 3]); print(f.indexOf(3), f.includes(2), f.lastIndexOf(1));",
            &["2 true 0"],
            true,
        ),
        (
            "a hole",
            "var a = [1, , 3]; print(a.indexOf(3), a.indexOf(undefined), a.includes(undefined), a.lastIndexOf(1), a.lastIndexOf(undefined));",
            &["2 -1 true 0 -1"],
            true,
        ),
        (
            "a hole in a DOUBLE store",
            "var h = [1.5, , 2.5]; print(h.includes(NaN), h.includes(undefined), h.indexOf(2.5), h.lastIndexOf(1.5), h.indexOf(undefined));",
            &["false true 2 0 -1"],
            true,
        ),
        (
            "a hole and an element on Array.prototype",
            "Array.prototype[1] = 'P'; var a = [0, , 2]; print(a.indexOf('P'), a.includes('P'), a.lastIndexOf('P'), a.indexOf(undefined)); delete Array.prototype[1];",
            &["1 true 1 -1"],
            true,
        ),
        (
            "a fromIndex that cuts the Array",
            "var a = [1, 2, 3, 4]; Array.prototype[3] = 4; print(a.indexOf(4, {valueOf: function () { a.length = 2; return 0; }}), a.length); delete Array.prototype[3];",
            &["3 2"],
            true,
        ),
        (
            "a fromIndex that cuts the Array, lastIndexOf",
            "var a = [1, 2, 3, 4]; print(a.lastIndexOf(1, {valueOf: function () { a.length = 1; return 3; }}), a.includes(undefined, {valueOf: function () { a.length = 4; return 0; }}));",
            &["0 false"],
            true,
        ),
        (
            "a proxy has trap on the chain",
            "var log = []; var saved = Object.getPrototypeOf(Array.prototype); Object.setPrototypeOf(Array.prototype, new Proxy(saved, {has: function (t, k) { log.push('has ' + String(k)); return Reflect.has(t, k); }})); var q = [1, , 3]; var r = [q.indexOf(3), q.lastIndexOf(1), q.includes(undefined), q.indexOf(7)]; Object.setPrototypeOf(Array.prototype, saved); print(r.join(), log.join());",
            &["2,0,true,-1 has 1,has 1,has 1"],
            true,
        ),
        (
            "an accessor element",
            "var a = [1, 2, 3]; Object.defineProperty(a, 1, {get: function () { print('get'); return 2; }, configurable: true}); print(a.indexOf(2), a.includes(3), a.lastIndexOf(1));",
            &["get", "get", "get", "1 true 0"],
            false,
        ),
        (
            "a proxy of an Array",
            "var p = new Proxy([1, 2, 3], {}); print(Array.prototype.indexOf.call(p, 3), Array.prototype.includes.call(p, 2), Array.prototype.lastIndexOf.call(p, 1));",
            &["2 true 0"],
            false,
        ),
        (
            "array-likes",
            "var o = {length: 3, 0: 'a', 2: 'c'}; print(Array.prototype.indexOf.call(o, 'c'), Array.prototype.includes.call(o, undefined), Array.prototype.lastIndexOf.call(o, 'a'), Array.prototype.includes.call('abc', 'b'));",
            &["2 true 0 true"],
            false,
        ),
    ];
    for &(name, src, want, fast) in cases {
        let (out, hits) = run_counting(src, "array-dense-search");
        assert_eq!(out, lines(want), "{name}");
        assert_eq!(hits > 0, fast, "{name}: fast path hits {hits}");
    }
}

/// The dense fast paths take the interrupt budget units of the spec loops, one per index (DL
/// M2-P2-POLL), and poll in the loop: a termination requested before the call stops a search
/// or a `splice` in the middle of a packed Array of 30,000 elements (INT32, DOUBLE, strings), more than one
/// budget (10,000 units plus a jitter below 128), as the spec loop stops it. The script has no
/// loop, and a call of a host function takes no unit, so only a poll in the call stops it.
/// The FASTDIFF hits show that the fast path ran (`splice` polls before its move, so it has none);
/// with the human fast paths off the spec loop
/// stops it (the control). Codex review of ARRAY-DENSE-FAST: the fast paths took no unit, so
/// the call ended and printed its result.
///
/// A `shift` that moves the start of the store has no loop and no unit (ARRAY-SHIFT): the loop around many
/// of them stops at its back edge.
#[test]
fn termination_stops_the_dense_fast_paths() {
    const SETUP: &str = "var a = [], d = [], s = [];
         for (var i = 0; i < 30000; i++) { a.push(i); d.push(i + 0.5); s.push('e' + i); }";
    for (call, want) in [
        ("a.indexOf(-1)", (1, 0)),
        ("a.includes(-1)", (1, 0)),
        ("a.lastIndexOf(-1)", (1, 0)),
        ("d.indexOf(0.25)", (1, 0)),
        ("s.includes('x')", (1, 0)),
        ("a.splice(14000, 1)", (0, 0)),
        ("s.splice(16000, 1)", (0, 0)),
    ] {
        assert_eq!(
            assert_terminates_after(SETUP, call, true),
            want,
            "{call}: hits"
        );
        assert_eq!(
            assert_terminates_after(SETUP, call, false),
            (0, 0),
            "{call}: hits off"
        );
    }
    let all = "(function () { while (a.length > 5) a.shift(); return a.length; })()";
    let (_, shifts) = assert_terminates_after(SETUP, all, true);
    assert!((1..29_000).contains(&shifts), "{shifts}");
    assert_terminates_after(SETUP, "a.shift()", false);
}

/// A recursion through a spread call ends with the RangeError of a full stack (CALL-SPREAD: the
/// frame push of a bytecode callee, and of a host callee that calls back).
#[test]
fn a_spread_recursion_ends_with_a_range_error() {
    let started = std::time::Instant::now();
    let src = "var n = 0; function f(...r) { n++; return f(...r); }\n\
               function g(...r) { n++; return [1].map(() => g(...r)); }\n\
               for (const h of [f, g, (...r) => Reflect.apply(...[f, null, r])]) {\n\
                 n = 0; try { h(1, 2, 3); } catch (e) { print(e.name, n > 50); }\n\
               }\n\
               print(Math.max(...[1, 2]), f.length);";
    assert_eq!(
        on_big_stack(move || run(src, false)),
        lines(&[
            "RangeError true",
            "RangeError true",
            "RangeError true",
            "2 0"
        ])
    );
    assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
}

/// `unshift`, and a `splice` that puts in more than it takes out, on a long sparse Array: the runs of holes cost no
/// step each (BUILTIN-3 fault 2). With one step for each index these scripts do not end.
#[test]
fn unshift_leaves_out_long_runs_of_holes() {
    let show = "function show(a) { return a.length + ' ' + Object.keys(a).map((k) => k + '=' + String(a[k])).join(); }";
    let script = |body: &str| format!("{show}\n{body}");
    let far = script(
        "for (var n of [1, 2, 70]) { var a = [0]; a[5] = 5; a[1000] = 'k'; a[1001] = 'l'; a[70000] = 'm'; a[2 ** 31] = 'far';
             a.length = 2 ** 32 - 200; print(a.unshift(...Array(n).fill('n')), show(a)); }
         var a = [1, 2, 3]; a[2 ** 31 + 9] = 'e'; print(show(a.splice(1, 1, 'x', 'y', 'z')), show(a));
         var a = [1, 2, 3]; a[2 ** 31 + 9] = 'e'; print(show(a.splice(2 ** 31, 0, 'x', 'y')), show(a));
         var a = []; a[2 ** 32 - 2] = 'last'; try { a.unshift(1); } catch (e) { print(e.name, a.length, show(a).slice(0, 60), a[4294967295]); }",
    );
    let n70: Vec<String> = (0..70).map(|i| format!("{i}=n")).collect();
    assert_eq!(
        run(Box::leak(far.into_boxed_str()), false),
        lines(&[
            "4294967097 4294967097 0=n,1=0,6=5,1001=k,1002=l,70001=m,2147483649=far",
            "4294967098 4294967098 0=n,1=n,2=0,7=5,1002=k,1003=l,70002=m,2147483650=far",
            &format!(
                "4294967166 4294967166 {},70=0,75=5,1070=k,1071=l,70070=m,2147483718=far",
                n70.join(",")
            ),
            "1 0=2 2147483660 0=1,1=x,2=y,3=z,4=3,2147483659=e",
            "0  2147483660 0=1,1=2,2=3,2147483648=x,2147483649=y,2147483659=e",
            "RangeError 4294967295 4294967295 0=1,4294967295=last last",
        ])
    );
    // The elements of a prototype count, and an element that cannot go away is an error at its place.
    let near = script(
        "var a = [1]; a[400] = 'x'; a.length = 900; Array.prototype[300] = 'P'; a.unshift('n'); delete Array.prototype[300]; print(show(a));
         var a = [1]; Object.defineProperty(a, 500, { value: 'fixed', configurable: false, writable: true }); a.length = 900;
         try { a.unshift('n'); print('no'); } catch (e) { print(e.name, show(a)); }
         var a = []; Object.defineProperty(a, 500, { get() { return 'got' + a.length; }, set(v) { log.push(v); }, configurable: true }); a[700] = 7; a.length = 900; var log = []; a.unshift('n'); print(show(a), log.join());
         var o = { length: 1000, 3: 'c', 800: 'd' }; Array.prototype.unshift.call(o, 'n'); print(JSON.stringify(o));
         var seen = []; var p = new Proxy([1], { has(t, k) { seen.push(k); return k in t; } }); p.length = 200; p.unshift(0); print(seen.length, seen[0], seen[199]);",
    );
    assert_eq!(
        run_both(Box::leak(near.into_boxed_str())),
        lines(&[
            "901 0=n,1=1,301=P,401=x",
            "TypeError 900 0=1,501=fixed",
            "901 0=n,501=got900,701=7 ",
            r#"{"0":"n","4":"c","801":"d","length":1001}"#,
            "200 199 0",
        ])
    );
    // Array.prototype itself before any Array enters prototype mode: its own elements must not be skipped.
    assert_eq!(
        run_both(
            "Array.prototype[0] = 'keep'; Array.prototype.length = 200; Array.prototype.unshift('x');
             print(Array.prototype.length, Array.prototype[0], Array.prototype[1]);"
        ),
        lines(&["201 x keep"])
    );
    assert_eq!(
        run_both(
            "Object.defineProperty(Array.prototype, 50, { value: 'fixed', configurable: false });
             Array.prototype.length = 200;
             try { Array.prototype.unshift('x'); print('no'); } catch (e) { print(e.name); }"
        ),
        lines(&["TypeError"])
    );
}

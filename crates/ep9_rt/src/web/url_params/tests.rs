//! Unit tests of the host functions of URLSearchParams: the parser and its decoder on bytes, and,
//! for each function that can leave the work to the steps in JS (`undefined`, or `false` for
//! `n.plainParams`), one row per guard. The results of the class next to node are in
//! `tests/e2e/web/usp_*.js` and `url_*.js`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::sync::{Arc, Mutex};

use super::{Piece, decode, end_of_pair, next_pair};
use crate::options::{RuntimeOptions, Stdio};
use crate::runtime::Runtime;

#[test]
fn the_form_decoder() {
    let rows: [(&str, &[u8]); 12] = [
        ("", b""),
        ("a+b", b"a b"),
        ("%41%2b%2B+", b"A++ "),
        ("%", b"%"),
        ("%4", b"%4"),
        ("%zz", b"%zz"),
        ("%4z", b"%4z"),
        ("%%41", b"%A"),
        ("%4%41", b"%4A"),
        ("%+1", b"% 1"),
        ("%ff%00", b"\xff\0"),
        ("%E2%82%AC", "\u{20ac}".as_bytes()),
    ];
    let mut out = b"old".to_vec();
    for (input, want) in rows {
        assert_eq!(decode(input.as_bytes(), &mut out), want, "{input}");
    }
}

#[test]
fn the_form_decoder_next_to_a_plain_one() {
    // The steps of the URL Standard for one byte after the other.
    let plain = |s: &[u8]| {
        let (mut out, mut i) = (Vec::new(), 0);
        while i < s.len() {
            let escape = s
                .get(i + 1..i + 3)
                .filter(|two| s[i] == b'%' && two.iter().all(u8::is_ascii_hexdigit))
                .map(|two| u8::from_str_radix(std::str::from_utf8(two).unwrap(), 16).unwrap());
            out.push(escape.unwrap_or(if s[i] == b'+' { b' ' } else { s[i] }));
            i += if escape.is_some() { 3 } else { 1 };
        }
        out
    };
    let mut out = Vec::new();
    let mut seed = 1u32;
    for kinds in [
        &b"ab+"[..],
        b"+",
        b"%",
        b"%4a+",
        b"abcdefgh%2",
        b"%F\xe9\0+a",
    ] {
        for len in 0..80 {
            let text = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    kinds[(seed >> 16) as usize % kinds.len()]
                })
                .collect::<Vec<u8>>();
            // `out` has the bytes of the text before.
            assert_eq!(
                decode(&text, &mut out),
                plain(&text),
                "{}",
                text.escape_ascii()
            );
        }
    }
}

#[test]
fn the_pairs_of_a_text() {
    let piece = |from, to, encoded| Piece { from, to, encoded };
    type Row<'a> = (&'a [u8], usize, (Piece, Piece, usize));
    let rows: [Row<'_>; 9] = [
        (b"a=1&b=2", 0, (piece(0, 1, false), piece(2, 3, false), 3)),
        (b"a=1&b=2", 4, (piece(4, 5, false), piece(6, 7, false), 7)),
        (b"ab", 0, (piece(0, 2, false), piece(2, 2, false), 2)),
        (b"ab&c", 0, (piece(0, 2, false), piece(2, 2, false), 2)),
        (b"=", 0, (piece(0, 0, false), piece(1, 1, false), 1)),
        (b"a=b=c", 0, (piece(0, 1, false), piece(2, 5, false), 5)),
        (b"a+=%&", 0, (piece(0, 2, true), piece(3, 4, true), 4)),
        (b"+&", 0, (piece(0, 1, true), piece(1, 1, false), 1)),
        (b"&", 0, (piece(0, 0, false), piece(0, 0, false), 0)),
    ];
    for (text, from, want) in rows {
        assert_eq!(next_pair(text, from), want, "{}", text.escape_ascii());
        let wide = text.iter().map(|&b| u16::from(b)).collect::<Vec<u16>>();
        assert_eq!(next_pair(&wide, from), want, "{}", text.escape_ascii());
    }
}

#[test]
fn the_end_of_a_long_pair() {
    // Each place of the first '&' next to the blocks of 16 units, with a second one after it.
    for len in 0..70usize {
        for at in 0..=len {
            let mut text = vec![b'%'; len];
            text.iter_mut().skip(at).step_by(5).for_each(|c| *c = b'&');
            // A unit with the low byte of '&' is no '&'.
            let wide = |c: &u8| match c {
                b'%' => 0x2600 | u16::from(b'&'),
                c => u16::from(*c),
            };
            let wide = text.iter().map(wide).collect::<Vec<u16>>();
            for from in 0..=len {
                let rest = text[from..].iter().position(|&c| c == b'&');
                let want = rest.map_or(len, |i| from + i);
                assert_eq!(end_of_pair(&text, from), want, "{len} {at} {from}");
                assert_eq!(end_of_pair(&wide, from), want, "{len} {at} {from}, wide");
            }
        }
    }
    // In an encoded value '=' and '+' are units as others.
    let text = [b"a=b+".as_slice(), &[b'='; 40], b"&c=%"].concat();
    let piece = |from, to, encoded| Piece { from, to, encoded };
    assert_eq!(
        next_pair(&text, 0),
        (piece(0, 1, false), piece(2, 44, true), 44)
    );
    assert_eq!(
        next_pair(&text, 45),
        (piece(45, 46, false), piece(47, 48, true), 48)
    );
}

/// Runs the body `js` of a function `(n)` in a new runtime, with `n` the host object of
/// `lib/url.js`, and gives the string that it returns.
fn run(js: &str) -> String {
    let opts = RuntimeOptions {
        stdio: Stdio::Capture(Arc::new(Mutex::new(Vec::<u8>::new()))),
        ..RuntimeOptions::default()
    };
    let mut rt = Runtime::new(opts).expect("a runtime");
    rt.isolate()
        .with_cx(|cx| {
            let k = crate::keep::of_global(cx)?;
            let n = crate::web::url::host_object(cx, k)?;
            let src = format!("globalThis.__usp_test = (function (n) {{ 'use strict'; {js} }});");
            cx.evaluate_script(&src, "usp-test")?;
            let g = cx.global();
            let f = cx.get(g, "__usp_test")?;
            let r = cx.call(f, ep9_vm::Local::undefined(), &[n.into()])?;
            cx.to_rust_string(r)
        })
        .unwrap_or_else(|e| panic!("uncaught: {}", e.message))
}

/// Checks rows of "label | expression | the text of the value".
fn check(before: &str, rows: &[(&str, &str)]) {
    let list = rows
        .iter()
        .map(|(expr, _)| format!("() => ({expr})"))
        .collect::<Vec<String>>()
        .join(", ");
    let got = run(&format!(
        "{before}; let out = ''; for (const __row of [{list}]) {{ let r; \
         try {{ r = __row(); r = r === undefined ? 'undefined' : JSON.stringify(r); }} \
         catch (e) {{ r = `${{e.name}}: ${{e.message}}`; }} out += `${{r}}\\n`; }} return out;"
    ));
    let got = got.lines().collect::<Vec<&str>>();
    assert_eq!(got.len(), rows.len());
    for ((expr, want), got) in rows.iter().zip(got) {
        assert_eq!(got, *want, "{expr}");
    }
}

#[test]
fn parse_params_decodes_the_bytes_of_the_text() {
    // The URL Standard (application/x-www-form-urlencoded parsing, steps 3.4 and 3.5). In node
    // v24.22.1 the rows with a raw character that is not ASCII and a broken %XX run lose that
    // character: "\u20ac%ff" gives 2 U+FFFD there.
    check(
        "",
        &[
            (
                r"n.parseParams('a=\u20ac%ff')",
                "[\"a\",\"\u{20ac}\u{fffd}\"]",
            ),
            (
                r"n.parseParams('\u00e9%ff=\u{1f600}%C3')",
                "[\"\u{e9}\u{fffd}\",\"\u{1f600}\u{fffd}\"]",
            ),
            (
                r"n.parseParams('a=\u4e2d%zz%41&\u00ff%zz%41&\u0100%zz%41')",
                "[\"a\",\"\u{4e2d}%zzA\",\"\u{ff}%zzA\",\"\",\"\u{100}%zzA\",\"\"]",
            ),
            (
                r"n.parseParams('\u20ac+%41%zz=\u00e9')",
                "[\"\u{20ac} A%zz\",\"\u{e9}\"]",
            ),
            (
                r"n.parseParams('a=%E2%82&b=%E2%82%AC')",
                "[\"a\",\"\u{fffd}\",\"b\",\"\u{20ac}\"]",
            ),
            (r"n.parseParams('a=%F0%9F%41')", "[\"a\",\"\u{fffd}A\"]"),
            (
                r"n.parseParams('\ud800+=\udc00')",
                "[\"\u{fffd} \",\"\u{fffd}\"]",
            ),
            (
                r"n.parseParams('\ufeffa=%EF%BB%BFb')",
                "[\"\u{feff}a\",\"\u{feff}b\"]",
            ),
            ("n.parseParams('??a')", "[\"?a\",\"\"]"),
            ("n.parseParams('')", "[]"),
            ("n.parseParams('?')", "[]"),
            // With a range there is no '?' to skip, and the end cuts the text.
            (
                "n.parseParams('http://h/?a=1&b=2#c=3', 10, 17)",
                "[\"a\",\"1\",\"b\",\"2\"]",
            ),
            ("n.parseParams('http://h/??a', 10)", "[\"?a\",\"\"]"),
            ("n.parseParams('http://h/?', 10)", "[]"),
            (
                "n.parseParams(1)",
                "TypeError: ep9_rt: n.parseParams needs a string",
            ),
        ],
    );
}

#[test]
fn serialize_params_and_its_ways_out() {
    check(
        "const hole = ['a', 'b', 'c', 'd']; delete hole[2]; const s = 'x'.repeat(40);",
        &[
            ("n.serializeParams([])", "\"\""),
            ("n.serializeParams(['a', 'b'])", "\"a=b\""),
            (
                r"n.serializeParams(['\u20ac', '\u{1f600}', '\u00e9', 'a b~*-._!'])",
                "\"%E2%82%AC=%F0%9F%98%80&%C3%A9=a+b%7E*-._%21\"",
            ),
            ("n.serializeParams([s, s, s, s, s, s]).length", "245"),
            // A string that is a rope.
            ("n.serializeParams([s + '&' + s, '']).length", "84"),
            ("n.serializeParams({ length: 0 })", "undefined"),
            ("n.serializeParams(['a'])", "undefined"),
            ("n.serializeParams(hole)", "undefined"),
            ("n.serializeParams(['a', 1])", "undefined"),
            (r"n.serializeParams(['a', '\ud800'])", "undefined"),
        ],
    );
}

#[test]
fn no_index_accessor_changes_the_text_or_the_order() {
    // The URL Standard has no Array in these steps. node v24.22.1 gives "G&b=2&c=3" for the text (its
    // serializer writes the pairs to a new Array), and "G" as names and values in the sort of 50
    // pairs (its 2 buffers).
    check(
        "const at = (o, k, f) => { let sets = 0; \
         Object.defineProperty(o, k, { get() { return 'G'; }, set() { sets++; }, configurable: true }); \
         try { return `${f()} ${sets}`; } finally { delete o[k]; Array.prototype.length = 0; } };\
         const p = new URLSearchParams('a=1&b=2&c=3');\
         const u = new URL('http://h/?a=1&b=2'); const v = u.searchParams; v.append('c', '3');\
         const many = new URLSearchParams();\
         for (let i = 0; i < 50; i++) many.append('k' + (i * 7) % 10, i);\
         const want = new URLSearchParams(many); want.sort();",
        &[
            (
                "at(Array.prototype, 0, () => p.toString())",
                "\"a=1&b=2&c=3 0\"",
            ),
            (
                "at(Object.prototype, 1, () => p.toString())",
                "\"a=1&b=2&c=3 0\"",
            ),
            (
                "at(Array.prototype, 0, () => u.href)",
                "\"http://h/?a=1&b=2&c=3 0\"",
            ),
            (
                "at(Array.prototype, 5, () => many.sort()) + (`${many}` === `${want}`)",
                "\"undefined 0true\"",
            ),
        ],
    );
}

#[test]
fn list_of_a_record_and_its_ways_out() {
    check(
        "const I = Object.getPrototypeOf([].values());\
         const f = (o, p = new URLSearchParams()) => n.listOf(o, p, URLSearchParams.prototype, [].values, I, I.next);\
         class Sub extends URLSearchParams {}\
         const patched = (o, k, d) => { const old = Object.getOwnPropertyDescriptor(o, k); \
         Object.defineProperty(o, k, { configurable: true, ...d }); try { return f({ a: 1 }); } \
         finally { if (old) Object.defineProperty(o, k, old); else delete o[k]; } };\
         const many = (k) => { const o = {}; for (let i = 0; i < k; i++) o['k' + i] = i; return o; };\
         const proto = (P, g) => { Object.defineProperty(P, 1, { value: 0, configurable: true }); \
         try { return g(); } finally { delete P[1]; if (Array.isArray(P)) P.length = 0; } };",
        &[
            ("f({})", "[]"),
            (
                "f({ a: 'b', c: 1, d: true, e: null, f: undefined, g: 1.5, h: 2n })",
                "[\"a\",\"b\",\"c\",\"1\",\"d\",\"true\",\"e\",\"null\",\"f\",\"undefined\",\"g\",\"1.5\",\"h\",\"2\"]",
            ),
            (r"f({ '\u20ac': '\ud800' })", "[\"\u{20ac}\",\"\u{fffd}\"]"),
            ("f(many(9)).length", "18"),
            ("f(many(64)).length", "128"),
            ("f({ __proto__: null, a: 1 })", "[\"a\",\"1\"]"),
            (
                "f(Object.assign(Object.create(null), { a: 1 }))",
                "[\"a\",\"1\"]",
            ),
            ("f(new (class { a = 1; #b = 2 })())", "undefined"),
            ("f(new URLSearchParams())", "null"),
            ("f(Object.create(URLSearchParams.prototype))", "null"),
            ("f(new Sub())", "undefined"),
            ("f({ a: 1 }, new Sub())", "undefined"),
            // No trap of a prototype that is a proxy runs.
            (
                "f({ a: 1 }, Object.setPrototypeOf(new URLSearchParams(), \
                 new Proxy({}, new Proxy({}, { get() { throw 1; } }))))",
                "undefined",
            ),
            (
                "f({ a: 1 }, Object.assign(new URLSearchParams(), { a: 1 }))",
                "undefined",
            ),
            (
                "patched(URLSearchParams.prototype, Symbol.iterator, { get() { return 1; } })",
                "undefined",
            ),
            (
                "patched(Object.prototype, Symbol.iterator, { value: undefined })",
                "undefined",
            ),
            ("f(many(65))", "undefined"),
            ("f(1)", "undefined"),
            ("f({ get a() { throw 1; } })", "undefined"),
            ("f({ [Symbol('s')]: 1 })", "undefined"),
            ("f({ 0: 'a' })", "undefined"),
            ("f({ a: { toString() { throw 1; } } })", "undefined"),
            ("f({ a: Symbol('s') })", "undefined"),
            (r"f({ '\ud800': 1 })", "undefined"),
            (
                "f(Object.defineProperty({ a: 1 }, 'b', { value: 2 }))",
                "undefined",
            ),
            ("f(new Proxy({ a: 1 }, {}))", "undefined"),
            ("f(() => {})", "undefined"),
            ("proto(Array.prototype, () => f({ a: 1 }))", "undefined"),
            ("proto(Object.prototype, () => f({ a: 1 }))", "undefined"),
            ("proto(Object.prototype, () => f({}))", "[]"),
        ],
    );
}

#[test]
fn list_of_a_sequence_and_its_ways_out() {
    check(
        "const P = Array.prototype, I = Object.getPrototypeOf([].values()), V = P[Symbol.iterator], N = I.next;\
         const f = (a) => n.listOf(a, new URLSearchParams(), URLSearchParams.prototype, V, I, N);\
         const own = [['a', 'b']]; Object.defineProperty(own, Symbol.iterator, { value: V });\
         const sub = new (class extends Array {})(); sub.push(['a', 'b']);\
         const hole = [['a', 'b'], ['c', 'd'], 1]; delete hole[0];\
         const patched = (o, k, d, g) => { const old = Object.getOwnPropertyDescriptor(o, k); \
         Object.defineProperty(o, k, d); try { return g(); } finally { Object.defineProperty(o, k, old); } };\
         const set1 = (g) => { Object.defineProperty(P, 1, { set() {}, configurable: true }); \
         try { return g(); } finally { delete P[1]; P.length = 0; } };",
        &[
            ("f([])", "[]"),
            ("f([['a', 'b'], ['c', 1]])", "[\"a\",\"b\",\"c\",\"1\"]"),
            (r"f([['\ud800', null]])", "[\"\u{fffd}\",\"null\"]"),
            (
                "f(Object.entries({ a: 1, b: 2 }))",
                "[\"a\",\"1\",\"b\",\"2\"]",
            ),
            (
                "f(Array.from({ length: 50 }, (_, i) => [`${i}`, 'v'])).length",
                "100",
            ),
            ("f(new Set([['a', 'b']]))", "undefined"),
            (
                "n.listOf([['a', 'b']], new URLSearchParams(), URLSearchParams.prototype, N, I, N)",
                "undefined",
            ),
            ("f(own)", "undefined"),
            ("f(sub)", "undefined"),
            ("f(hole)", "undefined"),
            ("f([['a']])", "undefined"),
            ("f([['a', 'b', 'c']])", "undefined"),
            ("f([['a', , ]])", "undefined"),
            ("f(['ab'])", "undefined"),
            ("f([null])", "undefined"),
            ("f([['a', {}]])", "undefined"),
            ("f([[Symbol('s'), 'a']])", "undefined"),
            ("f([new Proxy(['a', 'b'], {})])", "undefined"),
            ("f([new Set(['a', 'b'])])", "undefined"),
            (
                "patched(I, 'next', { value() { return N.call(this); } }, () => f([['a', 'b']]))",
                "undefined",
            ),
            (
                "patched(I, 'next', { get() { return N; } }, () => f([['a', 'b']]))",
                "undefined",
            ),
            (
                "patched(P, Symbol.iterator, { get() { return V; } }, () => f([['a', 'b']]))",
                "undefined",
            ),
            ("set1(() => f([['a', 'b']]))", "undefined"),
            ("f([['a', 'b']])", "[\"a\",\"b\"]"),
        ],
    );
}

#[test]
fn copy_list_and_its_ways_out() {
    check(
        "const P = Array.prototype, S = Object.getOwnPropertyDescriptor(Array, Symbol.species).get;\
         const f = (a) => n.copyList(a, Array, S); const l = ['a', 'b', 'c', 'd'];\
         const many = (k) => Array.from({ length: k }, (_, i) => `${i}`);\
         const hole = ['a', 'b']; delete hole[0];\
         const own = ['a', 'b']; own.constructor = Array;\
         const sub = class extends Array {}.of('a', 'b');\
         const patched = (o, k, d) => { const old = Object.getOwnPropertyDescriptor(o, k); \
         Object.defineProperty(o, k, d); try { return f(['a', 'b']); } finally { Object.defineProperty(o, k, old); } };",
        &[
            ("f([])", "[]"),
            ("f(l)", "[\"a\",\"b\",\"c\",\"d\"]"),
            ("f(l) === l", "false"),
            ("f(many(64)).join() === many(64).join()", "true"),
            ("f(many(65))", "undefined"),
            ("f({ length: 0 })", "undefined"),
            ("f(hole)", "undefined"),
            ("f(own)", "undefined"),
            ("f(sub)", "undefined"),
            (
                "patched(P, 'constructor', { value: function () {} })",
                "undefined",
            ),
            (
                "patched(P, 'constructor', { get() { return Array; } })",
                "undefined",
            ),
            (
                "patched(Array, Symbol.species, { get() { return Array; } })",
                "undefined",
            ),
            ("f(['a', 'b'])", "[\"a\",\"b\"]"),
        ],
    );
}

#[test]
fn plain_params_and_its_guards() {
    check(
        "const P = URLSearchParams.prototype, O = Object.prototype;\
         const S = Object.getOwnPropertyDescriptor(P, 'size'), T = P.toString;\
         const hole = ['a', 'b']; delete hole[1];\
         const f = (p, l = ['a', 'b']) => n.plainParams(p, l, P, S.get, T);\
         const own = new URLSearchParams(); own.toString = T;\
         const other = Object.setPrototypeOf(new URLSearchParams(), Object.create(P));\
         const patched = (o, k, d) => { const old = Object.getOwnPropertyDescriptor(o, k); \
         Object.defineProperty(o, k, d); try { return f(new URLSearchParams()); } \
         finally { if (old) Object.defineProperty(o, k, old); else delete o[k]; } };\
         const above = (o) => { Object.setPrototypeOf(P, o); try { return f(new URLSearchParams()); } \
         finally { Object.setPrototypeOf(P, O); } };",
        &[
            ("f(new URLSearchParams())", "true"),
            ("f(new URLSearchParams(), [])", "true"),
            ("f(new URLSearchParams(), hole)", "false"),
            ("f(new URLSearchParams(), ['a'])", "false"),
            ("f(new URLSearchParams(), ['a', undefined])", "false"),
            ("f(new URLSearchParams(), ['a', 'b', {}, 'c'])", "false"),
            ("f(new URLSearchParams(), {})", "false"),
            ("f(own)", "false"),
            ("f(other)", "false"),
            ("f(new (class extends URLSearchParams {})())", "false"),
            ("f(new Proxy(new URLSearchParams(), {}))", "false"),
            ("patched(P, 'size', { get() { return 1; } })", "false"),
            (
                "patched(P, 'toString', { value() { return ''; } })",
                "false",
            ),
            ("patched(P, 'toString', { get() { return T; } })", "false"),
            (
                "patched(P, Symbol.toPrimitive, { value: undefined, configurable: true })",
                "false",
            ),
            (
                "patched(O, Symbol.toPrimitive, { value: undefined, configurable: true })",
                "false",
            ),
            ("above(Object.create(O))", "false"),
            ("f(new URLSearchParams())", "true"),
        ],
    );
}

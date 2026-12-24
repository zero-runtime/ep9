//! What the VM keeps of a pattern operation for the next time (`ep9_vm` `regexp/results.rs`): the
//! matches of a global replace with a function, the pieces of a split, the slots cell of
//! `new RegExp(text)` and of a literal; and the replace of more than 64 matches with a function
//! (`regexp/fast.rs` `replace_calls`).
//!
//! Each case runs an operation again and again on the same text, so the first two runs take the
//! matcher and the later ones the kept result, with a change of the object, its prototype, the
//! flags, the realm or the result in between. The lines are those of node v24.22.1 for the same
//! script. Each case runs
//!
//! ```text
//! with the fast paths on
//! with them off            the spec steps: nothing is kept
//! with a collection before every 61st allocation, and with one before each (997th for the
//!                          cases with long texts): entries come and go between any two steps
//! ```
//!
//! A text of a split or a replace has 16 pieces or more where a kept result shall answer (fewer are
//! never kept). `the_short_ways_answer` counts that the short ways run at all. When an entry comes and
//! goes is tested in `ep9_vm` `src/tests/regexp_results.rs`.

mod common;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, CompileFailure, CompilerHooks, Cx, Isolate, IsolateConfig, JsResult, Local, ObjectClass,
};
use std::cell::RefCell;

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

/// `sourceCell(re)`: a name of the cell of the pattern string of `re` (`[[OriginalSource]]`). A
/// `new RegExp` that took the slots of an earlier object has the cell of that one, not its own.
fn source_cell<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let re = args.get(0).as_object().expect("a RegExp");
    let source = cx.slot(re, ObjectClass::RegExp, 0)?;
    Ok(cx.new_string(&format!("{source:?}"))?.value())
}

/// The compiler of a direct or indirect eval (a literal of another realm).
static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: |source, ctx| {
        ep9_frontend::compile_eval(source, ctx, CompileOptions::default())
            .map_err(|e| CompileFailure::Internal(format!("{e:?}")))
    },
    compile_function: |_, _, _| Err(CompileFailure::Internal("not in these tests".into())),
    compile_script: |_| Err(CompileFailure::Internal("not in these tests".into())),
};

/// The hit counts of FASTDIFF rows.
type Hits = Vec<(&'static str, u64)>;

/// The lines of `src` in a new isolate, with the fast paths `on` and a collection before every
/// `stress`-th allocation (0: none), and the hits of the fast paths.
fn run(src: &str, on: bool, stress: u32) -> Result<(Vec<String>, Hits), String> {
    let src = [PRELUDE, src].concat();
    common::on_big_stack(move || {
        let options = SourceOpts::script(Strictness::Sloppy);
        let unit = ep9_frontend::compile(&src, options, CompileOptions::default());
        let unit = unit.expect("the case compiles");
        let mut iso = Isolate::new(IsolateConfig {
            heap: HeapConfig {
                gc_stress: stress,
                verify_after_gc: stress > 0,
                ..HeapConfig::default()
            },
            builtins: Some(&ep9_builtins::TABLE),
            compiler: Some(&HOOKS),
            ..IsolateConfig::default()
        })
        .expect("an isolate");
        iso.register_host_function("print", 1, print);
        iso.register_host_function("createRealm", 0, create_realm);
        iso.register_host_function("sourceCell", 1, source_cell);
        OUT.with(|o| o.borrow_mut().clear());
        let _ = ep9_vm::internals::take_fastdiff_hits();
        let r = iso.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(on);
            let r = cx.run_script(unit, "case.js").map(|_| ());
            cx.set_human_fast_paths(true);
            r
        });
        let hits = ep9_vm::internals::take_fastdiff_hits();
        iso.collect_garbage();
        iso.verify_heap().expect("a valid heap");
        let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
        r.map(|_| (out, hits)).map_err(|e| e.message)
    })
}

/// Runs the case `src` in each mode against the lines `want`.
fn check(src: &str, want: &[&str], short: bool) {
    let stressed: &[_] = if short {
        &[(true, 61), (true, 1)]
    } else {
        &[(true, 997)]
    };
    for &(on, stress) in [(true, 0), (false, 0)].iter().chain(stressed) {
        let got = run(src, on, stress);
        let got = got.unwrap_or_else(|e| panic!("fast paths {on}, stress {stress}: {e}"));
        assert_eq!(got.0, want, "fast paths {on}, stress {stress}");
    }
}

const PRELUDE: &str = r#"
const atom = s => Object.keys({ [s]: 1 })[0];
const legacy = () => [RegExp.lastMatch, RegExp.lastParen, RegExp.leftContext.length, RegExp.rightContext.length, RegExp.$1, RegExp.$2].join('|');
const again = (n, f) => { for (let k = 0; k < n; k++) f(k); };
const tried = f => { try { return f(); } catch (e) { return e.name + ': ' + e.message; } };
const sum = t => { let h = 0; for (let i = 0; i < t.length; i++) h = (h * 31 + t.charCodeAt(i)) | 0; return t.length + '#' + h; };
const words = n => Array.from({ length: n }, (_, j) => 'w' + j.toString(36)).join(' ');
"#;

#[test]
#[rustfmt::skip]
fn sizes() {
    check(
        r#"for (const n of [1, 2, 63, 64, 65, 129]) {
  for (const s of [atom(words(n)), words(n)]) {
    const re = /\b(\w)(\d)?\w*\b/g, out = [];
    again(4, k => {
      let calls = 0, at = 0, seen = '';
      const r = s.replace(re, (...a) => { calls++; at += a[3]; seen = sum(seen + a.map(String).join()); return a[1] + calls + (a[2] === undefined); });
      out.push([sum(r), calls, at, seen, re.lastIndex, legacy()].join());
    });
    print(n, out.every(x => x === out[0]), out[0]);
  }
}"#,
        &[
            "1 true 7#-261219639,1,0,11#897620505,0,w0|0|0|0|w|0",
            "1 true 7#-261219639,1,0,11#897620505,0,w0|0|0|0|w|0",
            "2 true 15#-306720495,2,3,26#-689522370,0,w1|1|3|0|w|1",
            "2 true 15#-306720495,2,3,26#-689522370,0,w1|1|3|0|w|1",
            "63 true 531#362340828,63,6210,241#700426832,0,w1q|1|212|0|w|1",
            "63 true 531#362340828,63,6210,241#700426832,0,w1q|1|212|0|w|1",
            "64 true 540#-1975334254,64,6426,246#-745184293,0,w1r|1|216|0|w|1",
            "64 true 540#-1975334254,64,6426,246#-745184293,0,w1r|1|216|0|w|1",
            "65 true 549#-2144786629,65,6646,249#963795348,0,w1s|1|220|0|w|1",
            "65 true 549#-2144786629,65,6646,249#963795348,0,w1s|1|220|0|w|1",
            "129 true 1155#664571151,129,29046,505#1685310168,0,w3k|3|476|0|w|3",
            "129 true 1155#664571151,129,29046,505#1685310168,0,w3k|3|476|0|w|3",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn no_match() {
    check(
        r#"const s = atom('nothing to see here at all');
again(4, k => { const re = /z+/g; re.lastIndex = 5; let n = 0; 'abc'.match(/b/); print(s.replace(re, () => (n++, 'x')) === s, n, re.lastIndex, legacy()); });"#,
        &[
            "true 0 0 b||1|1||",
            "true 0 0 b||1|1||",
            "true 0 0 b||1|1||",
            "true 0 0 b||1|1||",
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn callback_sets_last_index() {
    check(
        r#"for (const n of [3, 100]) {
  const s = atom(words(n)), re = /\w+/g;
  again(4, k => { let i = 0; const r = s.replace(re, m => { re.lastIndex = 7; return i++ % 2 ? m : '-'; }); print(sum(r), i, re.lastIndex); re.lastIndex = 3; });
}"#,
        &[
            "6#1321457722 3 7",
            "6#1321457722 3 7",
            "6#1321457722 3 7",
            "6#1321457722 3 7",
            "281#1759920621 100 7",
            "281#1759920621 100 7",
            "281#1759920621 100 7",
            "281#1759920621 100 7",
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn callback_compiles() {
    check(
        r#"for (const n of [3, 100]) {
  const s = atom(words(n)), re = /\w+/g;
  again(5, k => {
    let i = 0; const r = s.replace(re, m => { if (i++ === 1 && k % 2) re.compile('w(\\d)', 'g'); return '<' + m + '>'; });
    print(sum(r), i, re.source, re.flags, re.lastIndex, legacy());
    if (k === 3) re.compile('\\w+', 'g');
  });
}"#,
        &[
            r#"14#1849123048 3 \w+ g 0 w2||6|0||"#,
            r#"14#1849123048 3 w(\d) g 0 w2||6|0||"#,
            r#"14#1849123048 3 w(\d) g 0 w2|2|6|0|2|"#,
            r#"14#1849123048 3 w(\d) g 0 w2|2|6|0|2|"#,
            r#"14#1849123048 3 \w+ g 0 w2||6|0||"#,
            r#"563#-1459829594 100 \w+ g 0 w2r||360|0||"#,
            r#"563#-1459829594 100 w(\d) g 0 w2r||360|0||"#,
            r#"511#-180149464 74 w(\d) g 0 w2|2|360|1|2|"#,
            r#"511#-180149464 74 w(\d) g 0 w2|2|360|1|2|"#,
            r#"563#-1459829594 100 \w+ g 0 w2r||360|0||"#,
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn compile_other_flags() {
    check(
        r#"const s = atom('aAbBaAbB ccaA'.repeat(8)), re = /a/g, f = (m, at) => at;
again(3, () => print(sum(s.replace(re, f))));
re.compile('a', 'gi'); again(3, () => print(sum(s.replace(re, f))));
re.compile('a', 'i'); again(3, () => print(sum(s.replace(re, f))));
re.compile('a', 'gy'); again(3, () => print(sum(s.replace(re, f))));
re.compile('a', 'g'); again(3, () => print(sum(s.replace(re, f))));
again(3, () => print(sum(s.replace(/a/g, f)), sum(s.replace(/a/gi, f)), sum(s.replace(/a/gu, f)), sum(s.replace(/a/gs, f))));"#,
        &[
            "127#-1174655358",
            "127#-1174655358",
            "127#-1174655358",
            "150#-1459871517",
            "150#-1459871517",
            "150#-1459871517",
            "104#1029406033",
            "104#1029406033",
            "104#1029406033",
            "104#1029406033",
            "104#1029406033",
            "104#1029406033",
            "127#-1174655358",
            "127#-1174655358",
            "127#-1174655358",
            "127#-1174655358 150#-1459871517 127#-1174655358 127#-1174655358",
            "127#-1174655358 150#-1459871517 127#-1174655358 127#-1174655358",
            "127#-1174655358 150#-1459871517 127#-1174655358 127#-1174655358",
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn callback_changes_the_prototype() {
    check(
        r#"const s = atom(words(80)), re = /\w+/g, exec = RegExp.prototype.exec;
again(3, () => print(sum(s.replace(re, m => m + '!'))));
let i = 0, own = 0;
print(sum(s.replace(re, m => { if (i++ === 2) RegExp.prototype.exec = function (t) { own++; return exec.call(this, t); }; return m; })), i, own);
print(sum(s.replace(re, m => m + '?')), own);
RegExp.prototype.exec = exec;
again(3, () => print(sum(s.replace(re, m => m + '!')), own));
re.exec = function (t) { own++; return exec.call(this, t); };
print(sum(s.replace(re, m => m + '!')), own);
delete re.exec;
print(sum(s.replace(re, m => m + '!')), own);"#,
        &[
            "363#750767454",
            "363#750767454",
            "363#750767454",
            "283#-415199654 80 0",
            "363#-436735978 81",
            "363#750767454 81",
            "363#750767454 81",
            "363#750767454 81",
            "363#750767454 162",
            "363#750767454 162",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn statics_in_the_callback() {
    check(
        r#"for (const n of [3, 100]) {
  const s = atom(words(n)), re = /(w)(\w)\w*/g;
  again(4, k => {
    let first = '', last = '', i = 0;
    s.replace(re, m => { if (!i++) first = legacy(); if (k % 2 && i === 2) /(\d)$/.exec('q' + k); last = legacy(); return ''; });
    print(k, first, last, legacy(), RegExp.input === s);
  });
}"#,
        &[
            "0 w2|2|6|0|w|2 w2|2|6|0|w|2 w2|2|6|0|w|2 true",
            "1 w2|2|6|0|w|2 1|1|1|0|1| 1|1|1|0|1| false",
            "2 w2|2|6|0|w|2 w2|2|6|0|w|2 w2|2|6|0|w|2 true",
            "3 w2|2|6|0|w|2 3|3|1|0|3| 3|3|1|0|3| false",
            "0 w2r|2|360|0|w|2 w2r|2|360|0|w|2 w2r|2|360|0|w|2 true",
            "1 w2r|2|360|0|w|2 1|1|1|0|1| 1|1|1|0|1| false",
            "2 w2r|2|360|0|w|2 w2r|2|360|0|w|2 w2r|2|360|0|w|2 true",
            "3 w2r|2|360|0|w|2 3|3|1|0|3| 3|3|1|0|3| false",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn nested() {
    check(
        r#"const s = atom(words(70)), re = /\w+/g;
let depth = 0;
const f = (m, at) => { if (at === 6 && depth < 2) { depth++; const r = s.replace(re, f); depth--; return '[' + sum(r) + ']'; } return m[0]; };
again(4, () => print(sum(s.replace(re, f)), re.lastIndex, legacy()));"#,
        &[
            "154#356908826 0 w1x||240|0||",
            "154#356908826 0 w1x||240|0||",
            "154#356908826 0 w1x||240|0||",
            "154#356908826 0 w1x||240|0||",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn empty_matches() {
    check(
        r#"for (const s of [atom('ab\u{1F600}cd'), atom('x'), '', atom('\u{1F600}'.repeat(40)), atom('y'.repeat(70))])
  for (const re of [/(?:)/g, /(?:)/gu, /y*/g, /\u{1F600}|/gu, /$/g, /^/gm])
    { const out = []; again(4, () => out.push(sum(s.replace(re, (m, at) => '<' + m.length + at + '>')) + ',' + re.lastIndex)); print(out.every(x => x === out[0]), out[0]); }"#,
        &[
            "true 34#334294244,0",
            "true 30#-1207258589,0",
            "true 34#334294244,0",
            "true 28#-429827454,0",
            "true 10#1719240545,0",
            "true 10#1753118631,0",
            "true 9#-1779366441,0",
            "true 9#-1779366441,0",
            "true 9#-1779366441,0",
            "true 9#-1779366441,0",
            "true 5#112657689,0",
            "true 5#56889398,0",
            "true 4#1835138,0",
            "true 4#1835138,0",
            "true 4#1835138,0",
            "true 4#1835138,0",
            "true 4#1835138,0",
            "true 4#1835138,0",
            "true 475#-673161504,0",
            "true 280#-207404342,0",
            "true 475#-673161504,0",
            "true 200#-235679158,0",
            "true 85#640530650,0",
            "true 84#2042391290,0",
            "true 415#-1531481652,0",
            "true 415#-1531481652,0",
            "true 10#-293699186,0",
            "true 415#-1531481652,0",
            "true 75#-310817999,0",
            "true 74#-235618206,0",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn two_byte_text() {
    check(
        r#"const s = atom(Array.from({ length: 90 }, (_, j) => String.fromCharCode(0x3b1 + j % 20) + (j % 3 ? 'a' : '\xe9')).join('-'));
again(4, () => print(sum(s.replace(/[^-]+/g, m => m.toUpperCase())), sum(s.replace(/-/g, () => '\u20ac')), sum(s.replace(/-/g, () => '')), sum(s.replace(/[\u0080-\uffff]/g, () => 'z'))));
again(4, () => print(s.split('-').length, sum(s.split('-').join()), s.split('a').length, sum(s.split('').join())));"#,
        &[
            "269#1109726300 269#2098422303 180#990077579 269#145102445",
            "269#1109726300 269#2098422303 180#990077579 269#145102445",
            "269#1109726300 269#2098422303 180#990077579 269#145102445",
            "269#1109726300 269#2098422303 180#990077579 269#145102445",
            "90 269#1811521951 61 537#-1338965954",
            "90 269#1811521951 61 537#-1338965954",
            "90 269#1811521951 61 537#-1338965954",
            "90 269#1811521951 61 537#-1338965954",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn sticky() {
    check(
        r#"const s = atom('aaabaa'.repeat(30));
again(4, () => { const re = /a/gy; re.lastIndex = 2; print(sum(s.replace(re, (m, at) => at)), re.lastIndex); });
again(4, () => { const re = /a/y; re.lastIndex = 2; print(sum(s.replace(re, (m, at) => at)), re.lastIndex); });"#,
        &[
            "180#787835278 0",
            "180#787835278 0",
            "180#787835278 0",
            "180#787835278 0",
            "180#1364957677 3",
            "180#1364957677 3",
            "180#1364957677 3",
            "180#1364957677 3",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn names() {
    check(
        r#"const s = atom('k1=v1;k2=v2;k3=v3;'.repeat(30));
again(4, () => { let n = 0; print(sum(s.replace(/(?<k>\w+)=(?<v>\w+)/g, (...a) => { n += a.length; return a[5].v + a[5].k; })), n); });
again(4, () => print(s.split(/(?<sep>;)/).length));"#,
        &[
            "450#75271936 540",
            "450#75271936 540",
            "450#75271936 540",
            "450#75271936 540",
            "181",
            "181",
            "181",
            "181",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn groups() {
    check(
        r#"const s = atom('ab1 cd ef2 g '.repeat(30));
again(4, () => { let u = 0, last; const r = s.replace(/(\w)(?:(\w)(\d)?)?( )/g, (...a) => { last = a; for (const x of a) u += x === undefined; return a[2] + a[3]; }); print(sum(r), u, last.length, last.slice(0, 6).map(String).join('/')); });
const wide = new RegExp('(\\w)' + '(x)?'.repeat(14) + ' ', 'g');
again(4, () => { let u = 0; print(sum(s.replace(wide, (...a) => { u += a.length; return a[1] + a[15]; })), u); });"#,
        &[
            "510#-861634176 90 7 g /g/undefined/undefined/ /388",
            "510#-861634176 90 7 g /g/undefined/undefined/ /388",
            "510#-861634176 90 7 g /g/undefined/undefined/ /388",
            "510#-861634176 90 7 g /g/undefined/undefined/ /388",
            "1350#1198016672 2160",
            "1350#1198016672 2160",
            "1350#1198016672 2160",
            "1350#1198016672 2160",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn the_callback_throws() {
    check(
        r#"for (const n of [5, 100]) {
  const s = atom(words(n)), re = /(\w)\w*/g;
  again(4, k => { let i = 0; re.lastIndex = 4; print(tried(() => s.replace(re, m => { if (i++ === n - 2) throw new Error('at ' + m); return m; })), i, re.lastIndex, legacy()); });
}"#,
        &[
            "Error: at w3 4 0 w4|w|12|0|w|",
            "Error: at w3 4 0 w4|w|12|0|w|",
            "Error: at w3 4 0 w4|w|12|0|w|",
            "Error: at w3 4 0 w4|w|12|0|w|",
            "Error: at w2q 99 0 w2r|w|360|0|w|",
            "Error: at w2q 99 0 w2r|w|360|0|w|",
            "Error: at w2q 99 0 w2r|w|360|0|w|",
            "Error: at w2q 99 0 w2r|w|360|0|w|",
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn the_callback_gives_other_values() {
    check(
        r#"for (const n of [6, 100]) {
  const s = atom(words(n)), log = [], values = [1.5, undefined, null, { toString() { log.push('s'); return 'S'; } }, true, 7n];
  again(4, () => { let i = 0; print(sum(s.replace(/\w+/g, () => values[i++ % 6])), log.length); });
  again(4, () => { let i = 0; print(tried(() => s.replace(/\w+/g, () => (i++ === 3 ? Symbol('q') : ''))).split(':')[0], i); });
  again(4, () => { let i = 0; print(tried(() => s.replace(/\w+/g, () => ({ toString() { if (i++ === 3) throw new RangeError('no'); return 'k'; } }))), i); });
}"#,
        &[
            "27#1055498195 1",
            "27#1055498195 2",
            "27#1055498195 3",
            "27#1055498195 4",
            "TypeError 4",
            "TypeError 4",
            "TypeError 4",
            "TypeError 4",
            "RangeError: no 4",
            "RangeError: no 4",
            "RangeError: no 4",
            "RangeError: no 4",
            "468#-649418494 17",
            "468#-649418494 34",
            "468#-649418494 51",
            "468#-649418494 68",
            "TypeError 4",
            "TypeError 4",
            "TypeError 4",
            "TypeError 4",
            "RangeError: no 4",
            "RangeError: no 4",
            "RangeError: no 4",
            "RangeError: no 4",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn native_and_bound_functions() {
    check(
        r#"const s = atom(words(100)), o = { p: '%' };
again(4, () => print(sum(s.replace(/\w+/g, String)), sum(s.replace(/\w+/g, Array)), sum(s.replace(/\w+/g, function () { return this === globalThis; })), sum(s.replace(/\w+/g, function (m) { return this.p + m; }.bind(o)))));"#,
        &[
            "363#1194087066 37125#108251072 499#1177772448 463#-242323740",
            "363#1194087066 37125#108251072 499#1177772448 463#-242323740",
            "363#1194087066 37125#108251072 499#1177772448 463#-242323740",
            "363#1194087066 37125#108251072 499#1177772448 463#-242323740",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn string_replacers_are_not_mixed() {
    check(
        r#"const s = atom(words(100)), re = /\w+/g;
again(4, () => print(sum(s.replace(re, '$&$&')), sum(s.replace(re, m => m + m)), s.match(re).length, sum(s.replaceAll(re, m => m[1])), sum(re[Symbol.replace](s, () => '')), sum([...s.matchAll(re)].join())));"#,
        &[
            "627#-733755388 627#-733755388 100 199#782994664 99#439335968 363#-1598328794",
            "627#-733755388 627#-733755388 100 199#782994664 99#439335968 363#-1598328794",
            "627#-733755388 627#-733755388 100 199#782994664 99#439335968 363#-1598328794",
            "627#-733755388 627#-733755388 100 199#782994664 99#439335968 363#-1598328794",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn split_arrays_are_new() {
    check(
        r#"const s = atom('one,two,three,four,five,'.repeat(4) + 'six');
again(5, k => { const a = s.split(','); print(sum(a.join()), a.length); a[0] = k; a.push(1); a.length = 2; a.x = 1; Object.freeze(a); });
again(5, k => { const a = s.split(/,/); print(sum(a.join()), a.length); a.reverse(); a[9] = k; delete a[1]; });
again(5, k => { const a = s.split(''); print(a.length, a[4]); a.fill(0); });
const a = s.split(','), b = s.split(','); print(a === b, a.constructor === Array, Object.getPrototypeOf(a) === Array.prototype, Object.keys(a).join(), JSON.stringify(Object.getOwnPropertyDescriptor(a, 1)), JSON.stringify(Object.getOwnPropertyDescriptor(a, 'length')));"#,
        &[
            "99#2063018818 21",
            "99#2063018818 21",
            "99#2063018818 21",
            "99#2063018818 21",
            "99#2063018818 21",
            "99#2063018818 21",
            "99#2063018818 21",
            "99#2063018818 21",
            "99#2063018818 21",
            "99#2063018818 21",
            "99 t",
            "99 t",
            "99 t",
            "99 t",
            "99 t",
            r#"false true true 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20 {"value":"two","writable":true,"enumerable":true,"configurable":true} {"value":21,"writable":true,"enumerable":false,"configurable":false}"#,
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn split_arguments() {
    check(
        r#"const s = atom('a-b--c-'), e = '';
again(4, () => {
  for (const sep of ['-', '--', '', 'q', 'a-b--c-', undefined, null, 'a', /-/, /(-)(x)?/, /(?:)/, /q/, /-*/])
    print([undefined, 0, 1, 3, -1, 2 ** 32 + 2, NaN].map(l => JSON.stringify(s.split(sep, l))).join(' '), JSON.stringify(e.split(sep)));
  print(JSON.stringify(new String(s).split('-')), JSON.stringify(s.split(new String('-'))), JSON.stringify(s.split({ toString() { return 'b'; } })), JSON.stringify(s.split({ [Symbol.split](x, l) { return [x.length, l]; } })), JSON.stringify(String.prototype.split.call(12321, 2)));
});"#,
        &[
            r#"["a","b","","c",""] [] ["a"] ["a","b",""] ["a","b","","c",""] ["a","b"] [] [""]"#,
            r#"["a-b","c-"] [] ["a-b"] ["a-b","c-"] ["a-b","c-"] ["a-b","c-"] [] [""]"#,
            r#"["a","-","b","-","-","c","-"] [] ["a"] ["a","-","b"] ["a","-","b","-","-","c","-"] ["a","-"] [] []"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["",""] [] [""] ["",""] ["",""] ["",""] [] [""]"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["","-b--c-"] [] [""] ["","-b--c-"] ["","-b--c-"] ["","-b--c-"] [] [""]"#,
            r#"["a","b","","c",""] [] ["a"] ["a","b",""] ["a","b","","c",""] ["a","b"] [] [""]"#,
            r#"["a","-",null,"b","-",null,"","-",null,"c","-",null,""] [] ["a"] ["a","-",null] ["a","-",null,"b","-",null,"","-",null,"c","-",null,""] ["a","-"] [] [""]"#,
            r#"["a","-","b","-","-","c","-"] [] ["a"] ["a","-","b"] ["a","-","b","-","-","c","-"] ["a","-"] [] []"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["a","b","c",""] [] ["a"] ["a","b","c"] ["a","b","c",""] ["a","b"] [] []"#,
            r#"["a","b","","c",""] ["a","b","","c",""] ["a-","--c-"] [7,null] ["1","3","1"]"#,
            r#"["a","b","","c",""] [] ["a"] ["a","b",""] ["a","b","","c",""] ["a","b"] [] [""]"#,
            r#"["a-b","c-"] [] ["a-b"] ["a-b","c-"] ["a-b","c-"] ["a-b","c-"] [] [""]"#,
            r#"["a","-","b","-","-","c","-"] [] ["a"] ["a","-","b"] ["a","-","b","-","-","c","-"] ["a","-"] [] []"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["",""] [] [""] ["",""] ["",""] ["",""] [] [""]"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["","-b--c-"] [] [""] ["","-b--c-"] ["","-b--c-"] ["","-b--c-"] [] [""]"#,
            r#"["a","b","","c",""] [] ["a"] ["a","b",""] ["a","b","","c",""] ["a","b"] [] [""]"#,
            r#"["a","-",null,"b","-",null,"","-",null,"c","-",null,""] [] ["a"] ["a","-",null] ["a","-",null,"b","-",null,"","-",null,"c","-",null,""] ["a","-"] [] [""]"#,
            r#"["a","-","b","-","-","c","-"] [] ["a"] ["a","-","b"] ["a","-","b","-","-","c","-"] ["a","-"] [] []"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["a","b","c",""] [] ["a"] ["a","b","c"] ["a","b","c",""] ["a","b"] [] []"#,
            r#"["a","b","","c",""] ["a","b","","c",""] ["a-","--c-"] [7,null] ["1","3","1"]"#,
            r#"["a","b","","c",""] [] ["a"] ["a","b",""] ["a","b","","c",""] ["a","b"] [] [""]"#,
            r#"["a-b","c-"] [] ["a-b"] ["a-b","c-"] ["a-b","c-"] ["a-b","c-"] [] [""]"#,
            r#"["a","-","b","-","-","c","-"] [] ["a"] ["a","-","b"] ["a","-","b","-","-","c","-"] ["a","-"] [] []"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["",""] [] [""] ["",""] ["",""] ["",""] [] [""]"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["","-b--c-"] [] [""] ["","-b--c-"] ["","-b--c-"] ["","-b--c-"] [] [""]"#,
            r#"["a","b","","c",""] [] ["a"] ["a","b",""] ["a","b","","c",""] ["a","b"] [] [""]"#,
            r#"["a","-",null,"b","-",null,"","-",null,"c","-",null,""] [] ["a"] ["a","-",null] ["a","-",null,"b","-",null,"","-",null,"c","-",null,""] ["a","-"] [] [""]"#,
            r#"["a","-","b","-","-","c","-"] [] ["a"] ["a","-","b"] ["a","-","b","-","-","c","-"] ["a","-"] [] []"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["a","b","c",""] [] ["a"] ["a","b","c"] ["a","b","c",""] ["a","b"] [] []"#,
            r#"["a","b","","c",""] ["a","b","","c",""] ["a-","--c-"] [7,null] ["1","3","1"]"#,
            r#"["a","b","","c",""] [] ["a"] ["a","b",""] ["a","b","","c",""] ["a","b"] [] [""]"#,
            r#"["a-b","c-"] [] ["a-b"] ["a-b","c-"] ["a-b","c-"] ["a-b","c-"] [] [""]"#,
            r#"["a","-","b","-","-","c","-"] [] ["a"] ["a","-","b"] ["a","-","b","-","-","c","-"] ["a","-"] [] []"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["",""] [] [""] ["",""] ["",""] ["",""] [] [""]"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["","-b--c-"] [] [""] ["","-b--c-"] ["","-b--c-"] ["","-b--c-"] [] [""]"#,
            r#"["a","b","","c",""] [] ["a"] ["a","b",""] ["a","b","","c",""] ["a","b"] [] [""]"#,
            r#"["a","-",null,"b","-",null,"","-",null,"c","-",null,""] [] ["a"] ["a","-",null] ["a","-",null,"b","-",null,"","-",null,"c","-",null,""] ["a","-"] [] [""]"#,
            r#"["a","-","b","-","-","c","-"] [] ["a"] ["a","-","b"] ["a","-","b","-","-","c","-"] ["a","-"] [] []"#,
            r#"["a-b--c-"] [] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] ["a-b--c-"] [] [""]"#,
            r#"["a","b","c",""] [] ["a"] ["a","b","c"] ["a","b","c",""] ["a","b"] [] []"#,
            r#"["a","b","","c",""] ["a","b","","c",""] ["a-","--c-"] [7,null] ["1","3","1"]"#,
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn split_limits_of_a_kept_text() {
    check(
        r#"const s = atom('a-b--c-'.repeat(6));
again(4, () => { for (const sep of ['-', '', /-/, /(-)(x)?/]) print([undefined, 0, 1, 3, -1, 2 ** 32 + 2, NaN].map(l => { const a = s.split(sep, l); return a.length + '#' + sum(JSON.stringify(a)); }).join(' ')); });"#,
        &[
            "25#94#72806178 0#2#2914 1#5#85147669 3#12#1306937007 25#94#72806178 2#9#-939944225 0#2#2914",
            "42#169#1197445560 0#2#2914 1#5#85147669 3#13#2067346484 42#169#1197445560 2#9#-939995158 0#2#2914",
            "25#94#72806178 0#2#2914 1#5#85147669 3#12#1306937007 25#94#72806178 2#9#-939944225 0#2#2914",
            "73#310#1141511266 0#2#2914 1#5#85147669 3#14#-265943139 73#310#1141511266 2#9#-939995158 0#2#2914",
            "25#94#72806178 0#2#2914 1#5#85147669 3#12#1306937007 25#94#72806178 2#9#-939944225 0#2#2914",
            "42#169#1197445560 0#2#2914 1#5#85147669 3#13#2067346484 42#169#1197445560 2#9#-939995158 0#2#2914",
            "25#94#72806178 0#2#2914 1#5#85147669 3#12#1306937007 25#94#72806178 2#9#-939944225 0#2#2914",
            "73#310#1141511266 0#2#2914 1#5#85147669 3#14#-265943139 73#310#1141511266 2#9#-939995158 0#2#2914",
            "25#94#72806178 0#2#2914 1#5#85147669 3#12#1306937007 25#94#72806178 2#9#-939944225 0#2#2914",
            "42#169#1197445560 0#2#2914 1#5#85147669 3#13#2067346484 42#169#1197445560 2#9#-939995158 0#2#2914",
            "25#94#72806178 0#2#2914 1#5#85147669 3#12#1306937007 25#94#72806178 2#9#-939944225 0#2#2914",
            "73#310#1141511266 0#2#2914 1#5#85147669 3#14#-265943139 73#310#1141511266 2#9#-939995158 0#2#2914",
            "25#94#72806178 0#2#2914 1#5#85147669 3#12#1306937007 25#94#72806178 2#9#-939944225 0#2#2914",
            "42#169#1197445560 0#2#2914 1#5#85147669 3#13#2067346484 42#169#1197445560 2#9#-939995158 0#2#2914",
            "25#94#72806178 0#2#2914 1#5#85147669 3#12#1306937007 25#94#72806178 2#9#-939944225 0#2#2914",
            "73#310#1141511266 0#2#2914 1#5#85147669 3#14#-265943139 73#310#1141511266 2#9#-939995158 0#2#2914",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn split_number_of_pieces() {
    check(
        r#"for (const n of [1, 63, 64, 65, 100, 101, 129, 300])
  for (const s of [atom(words(n)), words(n)]) {
    const out = [];
    again(4, () => { const a = s.split(' '), b = s.split(/ /), d = s.split(/( )/), e = s.split(''); out.push([a.length, sum(a.join('+')), b.length, sum(b.join('+')), d.length, sum(d.join('+')), e.length, sum(e.join('+'))].join()); a.push(9); d.push(9); e.push(9); });
    print(n, out.every(x => x === out[0]), out[0]);
  }"#,
        &[
            "1 true 1,2#3737,1,2#3737,1,2#3737,2,3#115740",
            "1 true 1,2#3737,1,2#3737,1,2#3737,2,3#115740",
            "63 true 63,215#1108831004,63,215#1108831004,125,339#636829822,215,429#-1535611916",
            "63 true 63,215#1108831004,63,215#1108831004,125,339#636829822,215,429#-1535611916",
            "64 true 64,219#1141493289,64,219#1141493289,127,345#-40956448,219,437#-139279678",
            "64 true 64,219#1141493289,64,219#1141493289,127,345#-40956448,219,437#-139279678",
            "65 true 65,223#1892278967,65,223#1892278967,129,351#-1677866557,223,445#-1119327343",
            "65 true 65,223#1892278967,65,223#1892278967,129,351#-1677866557,223,445#-1119327343",
            "100 true 100,363#-2081455355,100,363#-2081455355,199,561#223473776,363,725#884079866",
            "100 true 100,363#-2081455355,100,363#-2081455355,199,561#223473776,363,725#884079866",
            "101 true 101,367#718391730,101,367#718391730,201,567#1410367602,367,733#2070278538",
            "101 true 101,367#718391730,101,367#718391730,201,567#1410367602,367,733#2070278538",
            "129 true 129,479#-1677638203,129,479#-1677638203,257,735#-1786861551,479,957#-893814213",
            "129 true 129,479#-1677638203,129,479#-1677638203,257,735#-1786861551,479,957#-893814213",
            "300 true 300,1163#161196241,300,1163#161196241,599,1761#-1044694364,1163,2325#966254950",
            "300 true 300,1163#161196241,300,1163#161196241,599,1761#-1044694364,1163,2325#966254950",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn split_pieces_as_keys() {
    check(
        r#"const s = atom('alpha beta gamma delta alpha a_word_of_more_than_twelve_units 1 2 01 '.repeat(2).trim()), count = {};
again(4, () => { for (const w of s.split(' ')) count[w] = (count[w] || 0) + 1; for (const w of s.split(/ /)) count[w]++; });
print(JSON.stringify(count));"#,
        &[
            r#"{"1":16,"2":16,"alpha":32,"beta":16,"gamma":16,"delta":16,"a_word_of_more_than_twelve_units":16,"01":16}"#,
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn split_statics() {
    check(
        r#"for (const n of [1, 4]) { const s = atom('1a22b333c'.repeat(n)), t = atom('no digits here, not one'.repeat(n));
again(5, () => { 'zz'.match(/z/); const re = /(\d)\d*/; re.lastIndex = 3; s.split(re); print(legacy(), re.lastIndex, RegExp.input.length); 'yy'.match(/y/); t.split(re); print(legacy(), re.lastIndex, RegExp.input.length); s.split(re, 1); print(legacy()); ''.split(/(?:)/); print(legacy()); }); }"#,
        &[
            "333|3|5|1|3| 3 9",
            "y||0|1|| 3 2",
            "1|1|0|8|1|",
            "||0|0||",
            "333|3|5|1|3| 3 9",
            "y||0|1|| 3 2",
            "1|1|0|8|1|",
            "||0|0||",
            "333|3|5|1|3| 3 9",
            "y||0|1|| 3 2",
            "1|1|0|8|1|",
            "||0|0||",
            "333|3|5|1|3| 3 9",
            "y||0|1|| 3 2",
            "1|1|0|8|1|",
            "||0|0||",
            "333|3|5|1|3| 3 9",
            "y||0|1|| 3 2",
            "1|1|0|8|1|",
            "||0|0||",
            "333|3|32|1|3| 3 36",
            "y||0|1|| 3 2",
            "1|1|0|35|1|",
            "||0|0||",
            "333|3|32|1|3| 3 36",
            "y||0|1|| 3 2",
            "1|1|0|35|1|",
            "||0|0||",
            "333|3|32|1|3| 3 36",
            "y||0|1|| 3 2",
            "1|1|0|35|1|",
            "||0|0||",
            "333|3|32|1|3| 3 36",
            "y||0|1|| 3 2",
            "1|1|0|35|1|",
            "||0|0||",
            "333|3|32|1|3| 3 36",
            "y||0|1|| 3 2",
            "1|1|0|35|1|",
            "||0|0||",
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn split_changed_steps() {
    check(
        r#"const s = atom('a1b2c3'.repeat(8)), re = /\d/, log = [];
again(3, () => print(sum(s.split(re).join())));
re.constructor = { [Symbol.species]: function (r, f) { log.push(f); return new RegExp('b', f); } };
again(3, () => print(sum(s.split(re).join()), log.join()));
delete re.constructor; again(3, () => print(sum(s.split(re).join())));
const exec = RegExp.prototype.exec;
RegExp.prototype.exec = function (x) { log.push('e'); return exec.call(this, x); };
print(sum(s.split(re).join()), log.length); RegExp.prototype.exec = exec;
again(3, () => print(sum(s.split(re).join()), log.length));
RegExp.prototype[Symbol.split] = function () { return ['own']; };
again(3, () => print(s.split(re).join(), sum(s.split('b').join())));"#,
        &[
            "48#-389920016",
            "48#-389920016",
            "48#-389920016",
            "48#484582192 y",
            "48#484582192 y,y",
            "48#484582192 y,y,y",
            "48#-389920016",
            "48#-389920016",
            "48#-389920016",
            "48#-389920016 51",
            "48#-389920016 51",
            "48#-389920016 51",
            "48#-389920016 51",
            "own 48#484582192",
            "own 48#484582192",
            "own 48#484582192",
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn split_with_a_changed_array_prototype() {
    check(
        r#"const s = atom('a,b,c,'.repeat(6));
again(3, () => s.split(','));
Object.defineProperty(Array.prototype, 1, { set() { print('setter'); }, get() { return 'got'; }, configurable: true });
again(3, () => { const a = s.split(','); print(sum(a.join()), a.hasOwnProperty(1), sum(s.split(/,/).join()), s.split('').length, 'x,y,z'.concat(',').split(',').join()); });
delete Array.prototype[1];
Object.setPrototypeOf(Array.prototype, { extra: 1 });
again(3, () => print(s.split(',').extra, s.split(',').length));"#,
        &[
            "36#-1818308812 true 36#-1818308812 36 x,y,z,",
            "36#-1818308812 true 36#-1818308812 36 x,y,z,",
            "36#-1818308812 true 36#-1818308812 36 x,y,z,",
            "1 19",
            "1 19",
            "1 19",
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn constructor_texts() {
    check(
        r#"const texts = ['a+b', 'aXc', 'aYc', 'a[bc]*d', 'a[bd]*d', '', '/', 'a/b', '\\d+', '(?:)', '\n', '\u03b1+', '[', 'x'.repeat(300)];
for (const p of texts) {
  const out = [];
  again(4, k => out.push(tried(() => { const half = p.length >> 1, r = new RegExp(k % 2 ? p : p.slice(0, half) + p.slice(half)); return [r.source, r.flags, r.lastIndex, r.test('aXc a+b abbd \u03b1 12'), r.lastIndex].join(' '); })));
  print(out.every(x => x === out[0]), sum(out[0]), out[0].slice(0, 60));
}"#,
        &[
            "true 13#-1623994426 a+b  0 true 0",
            "true 13#-1907190726 aXc  0 true 0",
            "true 14#678552664 aYc  0 false 0",
            "true 17#-2059790358 a[bc]*d  0 true 0",
            "true 17#1729618313 a[bd]*d  0 true 0",
            "true 14#-1997449452 (?:)  0 true 0",
            r#"true 13#-824444080 \/  0 false 0"#,
            r#"true 15#-1576042411 a\/b  0 false 0"#,
            r#"true 13#-1341122063 \d+  0 true 0"#,
            "true 14#-1997449452 (?:)  0 true 0",
            r#"true 13#-1282167375 \n  0 false 0"#,
            "true 12#1582865960 α+  0 true 0",
            "true 74#-439036688 SyntaxError: Invalid regular expression: /[/: Unterminated c",
            "true 311#-237797757 xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn constructor_flags() {
    check(
        r#"again(4, () => {
  print(['', 'g', 'i', 'gi', 'ig', 'y', 'u', 'v', 'd', 's', 'm', undefined].map(f => new RegExp('a.', f).flags).join());
  print(tried(() => new RegExp('a.', 'gg')), tried(() => new RegExp('a.', 'q')), tried(() => new RegExp('a.', null)), tried(() => new RegExp('(', 'g')));
  print(RegExp('a.', 'g').flags, RegExp('a.').source, new RegExp(/a./g).flags, new RegExp(/a./g, 'i').flags, new RegExp(undefined).source, new RegExp(null).source, new RegExp(12).source, new RegExp({ toString() { return 'a.'; } }, { toString() { return 'm'; } }).flags);
});"#,
        &[
            ",g,i,gi,gi,y,u,v,d,s,m,",
            "SyntaxError: Invalid flags supplied to RegExp constructor 'gg' SyntaxError: Invalid flags supplied to RegExp constructor 'q' SyntaxError: Invalid flags supplied to RegExp constructor 'null' SyntaxError: Invalid regular expression: /(/g: Unterminated group",
            "g a. g i (?:) null 12 m",
            ",g,i,gi,gi,y,u,v,d,s,m,",
            "SyntaxError: Invalid flags supplied to RegExp constructor 'gg' SyntaxError: Invalid flags supplied to RegExp constructor 'q' SyntaxError: Invalid flags supplied to RegExp constructor 'null' SyntaxError: Invalid regular expression: /(/g: Unterminated group",
            "g a. g i (?:) null 12 m",
            ",g,i,gi,gi,y,u,v,d,s,m,",
            "SyntaxError: Invalid flags supplied to RegExp constructor 'gg' SyntaxError: Invalid flags supplied to RegExp constructor 'q' SyntaxError: Invalid flags supplied to RegExp constructor 'null' SyntaxError: Invalid regular expression: /(/g: Unterminated group",
            "g a. g i (?:) null 12 m",
            ",g,i,gi,gi,y,u,v,d,s,m,",
            "SyntaxError: Invalid flags supplied to RegExp constructor 'gg' SyntaxError: Invalid flags supplied to RegExp constructor 'q' SyntaxError: Invalid flags supplied to RegExp constructor 'null' SyntaxError: Invalid regular expression: /(/g: Unterminated group",
            "g a. g i (?:) null 12 m",
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn constructor_all_flags() {
    check(
        r#"const all = []; for (let m = 0; m < 128; m++) all.push(atom([...'dgimsuy'].filter((_, i) => m >> i & 1).join('')));
again(4, () => print(all.filter(f => new RegExp('a.', f).flags !== f).length, new Set(all.map(f => new RegExp('a.', f).flags)).size));"#,
        &[
            "0 128",
            "0 128",
            "0 128",
            "0 128",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn constructor_ropes() {
    check(
        r#"const part = k => '(a' + k + '|b)', make = {
  left(n) { let s = ''; for (let k = 0; k < n; k++) s += part(k); return s; },
  right(n) { let s = ''; for (let k = 0; k < n; k++) s = part(k) + s; return s; },
  both(n) { let s = ''; for (let k = 0; k < n; k++) s = k % 2 ? s + part(k) : part(k) + s; return s; },
  tree(n) { return n < 2 ? part(n) : make.tree(n >> 1) + make.tree(n - (n >> 1)); },
};
for (const n of [3, 15, 16, 17, 18, 60]) for (const f in make) {
  const out = []; again(5, () => { const r = new RegExp(make[f](n)); out.push(sum(r.source) + r.test('b'.repeat(n))); });
  print(n, f, out.every(x => x === out[0]), out[0]);
}
const tail = '(' + 'x'.repeat(40) + ')';
again(5, () => print(['ab', 'cd', '\u03b1\u03b2', 'ab'].map(h => new RegExp(h + tail).source.slice(0, 3)).join()));"#,
        &[
            "3 left true 18#2064563969true",
            "3 right true 18#1043436033true",
            "3 both true 18#1239979329true",
            "3 tree true 18#1554000001true",
            "15 left true 95#-364676322true",
            "15 right true 95#-52292076true",
            "15 both true 95#-2109096078true",
            "15 tree true 90#1271397381true",
            "16 left true 102#-577031576true",
            "16 right true 102#1815187982true",
            "16 both true 102#950216596true",
            "16 tree true 96#252381360true",
            "17 left true 109#-930150339true",
            "17 right true 109#98846195true",
            "17 both true 109#-766125191true",
            "17 tree true 102#882813211true",
            "18 left true 116#-18064089true",
            "18 right true 116#-1841797009true",
            "18 both true 116#2066263659true",
            "18 tree true 108#-1590358714true",
            "60 left true 410#1596855314true",
            "60 right true 410#-416732380true",
            "60 both true 410#-184555340true",
            "60 tree true 360#1155610260true",
            "ab(,cd(,αβ(,ab(",
            "ab(,cd(,αβ(,ab(",
            "ab(,cd(,αβ(,ab(",
            "ab(,cd(,αβ(,ab(",
            "ab(,cd(,αβ(,ab(",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn constructor_objects_are_apart() {
    check(
        r#"const p = 'a(b)', made = [];
again(5, k => { const r = new RegExp(p, 'g'); made.push(r); r.exec('ab ab'); if (k === 1) r.compile('zz', 'i'); if (k === 2) { r.x = 1; Object.freeze(r); } });
print(made.map(r => [r.source, r.flags, r.lastIndex, Object.keys(r).join(), Object.isFrozen(r)].join(':')).join(' '), new Set(made).size);
const l = []; again(4, k => { const r = /a(b)/g; r.exec('ab ab'); if (k === 1) r.compile('q'); l.push(r); });
print(l.map(r => r.source + r.flags + r.lastIndex).join(), new Set(l).size, l.every(r => Object.getPrototypeOf(r) === RegExp.prototype), JSON.stringify(Object.getOwnPropertyDescriptor(l[3], 'lastIndex')));"#,
        &[
            "a(b):g:2::false zz:i:0::false a(b):g:2:x:true a(b):g:2::false a(b):g:2::false 5",
            r#"a(b)g2,q0,a(b)g2,a(b)g2 4 true {"value":2,"writable":true,"enumerable":false,"configurable":false}"#,
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn constructor_other_targets() {
    check(
        r#"class Sub extends RegExp { get tag() { return 'sub'; } }
function Other() {} Other.prototype = { q: 1 };
again(4, () => {
  const a = new RegExp('t(.)', 'g'), b = new Sub('t(.)', 'g'), d = Reflect.construct(RegExp, ['t(.)', 'g'], Other);
  print(a.tag, b.tag, d.q, a instanceof Sub, b instanceof Sub, d instanceof RegExp, Object.getPrototypeOf(a) === RegExp.prototype, sum('tatb'.replace(b, m => m + '.')));
});
RegExp.prototype.constructor = 5; again(3, () => print(new RegExp('t(.)', 'g').source, RegExp(/x/) instanceof RegExp));"#,
        &[
            "undefined sub 1 false true false true 6#-882919297",
            "undefined sub 1 false true false true 6#-882919297",
            "undefined sub 1 false true false true 6#-882919297",
            "undefined sub 1 false true false true 6#-882919297",
            "t(.) true",
            "t(.) true",
            "t(.) true",
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn realms() {
    check(
        r#"const g = createRealm(), G = g.RegExp, A = g.Array, s = atom('q1,q2,q3,'.repeat(8)), split = g.String.prototype.split, replace = g.String.prototype.replace;
const lit = g.eval('(function () { return /q(.)/g; })'), here = () => /q(.)/g;
again(5, () => {
  const a = s.split(','), b = split.call(s, ',');
  print(a instanceof Array, a instanceof A, b instanceof Array, b instanceof A, sum(b.join()));
  const x = new RegExp('q(.)', 'g'), y = new G('q(.)', 'g');
  print(x instanceof RegExp, x instanceof G, y instanceof RegExp, y instanceof G);
  print(here() instanceof RegExp, here() instanceof G, lit() instanceof RegExp, lit() instanceof G);
  print(sum(s.replace(x, (m, d) => d)), sum(replace.call(s, y, (m, d) => d + d)), sum(s.replace(y, (m, d) => d)), sum(replace.call(s, x, (m, d) => d + '!')));
});"#,
        &[
            "true false false true 72#1886134656",
            "true false false true",
            "true false false true",
            "48#-377893008 72#-898161152 48#-377893008 72#291447424",
            "true false false true 72#1886134656",
            "true false false true",
            "true false false true",
            "48#-377893008 72#-898161152 48#-377893008 72#291447424",
            "true false false true 72#1886134656",
            "true false false true",
            "true false false true",
            "48#-377893008 72#-898161152 48#-377893008 72#291447424",
            "true false false true 72#1886134656",
            "true false false true",
            "true false false true",
            "48#-377893008 72#-898161152 48#-377893008 72#291447424",
            "true false false true 72#1886134656",
            "true false false true",
            "true false false true",
            "48#-377893008 72#-898161152 48#-377893008 72#291447424",
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn a_literal_of_another_realm() {
    check(
        r#"const g = createRealm(), here = () => /q(.)/g;
const there = g.eval('(function (k) { const z = () => /zz/; z(); z(); z(); const r = /q(.)/g; r.exec("q" + k); return [RegExp.$1, r instanceof RegExp].join(); })');
again(4, k => { here().exec('q' + (k + 5)); print(RegExp.$1, there(k), RegExp.$1, here() instanceof RegExp); });"#,
        &[
            "5 0,true 5 true",
            "6 1,true 6 true",
            "7 2,true 7 true",
            "8 3,true 8 true",
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn literals_of_two_realms_in_turn() {
    // Each object has the prototype of the realm of its function, starts with `lastIndex` 0 and no
    // property more, and a match writes the static values of that realm only.
    check(
        r#"const code = "(function (s) { const r = /(a)(b)?/; return [r, r.exec(s), /q/.test(s), /q/g.exec(s), s.replace(/b/, '')]; })";
const g = createRealm(), here = (0, eval)(code), there = g.eval(code), now = new Map();
let bad = 0, n = 0; const eq = (a, b) => { n++; if (a !== b) { bad++; print('got', a, 'want', b); } };
for (const x of [globalThis, g]) { x.RegExp('z').exec('z'); now.set(x, 'z'); }
for (let i = 0; i < 40; i++) for (const f of i % 5 ? [here, there] : [there, there, here]) {
  const x = f === here ? globalThis : g, s = i % 2 ? 'xab' : 'xa', [r, m, t, e, c] = f(s);
  eq(Object.getPrototypeOf(r), x.RegExp.prototype); eq(Object.getPrototypeOf(m), x.Array.prototype); eq(r.lastIndex, 0); eq(Object.keys(r).length, 0);
  eq(m.length, 3); eq(m[0], s.slice(1)); eq(m[1], 'a'); eq(m[2], i % 2 ? 'b' : undefined); eq(m.index, 1); eq(m.input, s); eq(t, false); eq(e, null); eq(c, 'xa');
  now.set(x, i % 2 ? 'b' : 'a'); for (const y of [globalThis, g]) eq(y.RegExp.lastMatch, now.get(y)); r.lastIndex = i; r.more = 1; }
print(n, bad);"#,
        &["1320 0"],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn one_text_two_operations() {
    check(
        r#"const s = atom('a,b,,c'.repeat(10)), sep = ',';
again(4, () => print(s.split(sep).length, s.split(/,/).length, sum(s.replace(/,/g, () => ';')), sep.split(sep).length, s.split(s).length, sep.split(s).length, sum(s.replace(/,/g, () => ''))));"#,
        &[
            "31 31 60#-716330930 2 2 1 30#1853497280",
            "31 31 60#-716330930 2 2 1 30#1853497280",
            "31 31 60#-716330930 2 2 1 30#1853497280",
            "31 31 60#-716330930 2 2 1 30#1853497280",
        ],
        true,
    );
}

#[test]
#[rustfmt::skip]
fn many_texts() {
    check(
        r#"let h = 0;
again(2, k => { for (let i = 0; i < 100; i++) { const s = atom('t' + i + ',' + words(20 + i % 7).replaceAll(' ', ',')); again(4, () => { h += s.split(',').length; h = (h * 3 + s.replace(/\w/g, m => m + m).length + s.split(/,/)[2].length) | 0; h += new RegExp('p' + i + '(x)').source.length; }); } print(k, h); });"#,
        &[
            "0 -1600681168",
            "1 1788727904",
        ],
        false,
    );
}

#[test]
#[rustfmt::skip]
fn the_result_is_too_long() {
    check(
        r#"let big = '0123456789abcdef'; for (let i = 0; i < 24; i++) big += big;
for (const n of [3, 70]) { const s = atom(words(n)); again(3, () => { let i = 0; print(tried(() => s.replace(/\w+/g, () => (i++ < 3 ? big : ''))), i <= n); }); }"#,
        &[
            "RangeError: Invalid string length true",
            "RangeError: Invalid string length true",
            "RangeError: Invalid string length true",
            "RangeError: Invalid string length true",
            "RangeError: Invalid string length true",
            "RangeError: Invalid string length true",
        ],
        true,
    );
}

/// The lines of the other cases are the same if the short ways never answer. So: how often the matcher
/// ran, and how often a step made new pieces.
#[test]
fn the_short_ways_answer() {
    // (the program, hits of `regexp-batch`, hits of `string-pieces`)
    for (src, batches, pieces) in [
        // A new text with 200 matches: 4 batches of 64, and no spec step after the first one.
        (r"words(200).replace(/\w+/g, m => m);", 4, 0),
        // The same constant 5 times: the third time and later nothing is searched.
        (
            r"const s = atom(words(200)); again(5, () => s.replace(/\w+/g, m => m));",
            4 + 4 + 3,
            0,
        ),
        // One splice for the result of each replace of at most 64 matches.
        (
            r"const s = atom(words(20)); again(5, () => s.replace(/\w+/g, m => m));",
            5,
            5,
        ),
        // The pieces are made two times. (`words` splits nothing.)
        (
            "const s = atom(words(20)); again(5, () => s.split(' '));",
            0,
            2,
        ),
        (
            "const s = atom(words(20)); again(5, () => s.split(/ /));",
            0,
            2,
        ),
        // Fewer than 16 pieces are made each time.
        (
            "const s = atom(words(12)); again(5, () => s.split(' '));",
            0,
            5,
        ),
    ] {
        let (_, hits) = run(src, true, 0).expect("no error");
        let of = |row| hits.iter().find(|h| h.0 == row).expect("the row").1;
        let got = (of("regexp-batch"), of("string-pieces"));
        assert_eq!(got, (batches, pieces), "{src}");
        let (_, hits) = run(src, false, 0).expect("no error");
        assert!(hits.iter().all(|h| h.1 == 0), "fast paths off: {src}");
    }
    // `new RegExp` of a new string each time: the first one compiles, the second one is noted, and the
    // later ones take its slots. With the fast paths off each one has its own.
    let src = "const made = [], cells = [];
again(5, k => { made.push(new RegExp('a longer pattern (' + 'x'.repeat(9) + ')', 'g')); cells.push(sourceCell(made[k])); });
print(cells.map(c => cells.indexOf(c)).join());";
    for (on, want) in [(true, "0,1,1,1,1"), (false, "0,1,2,3,4")] {
        assert_eq!(run(src, on, 0).expect("no error").0, [want]);
    }
}

/// A result over the length limit ends the replace at that match, not after the last call (in node
/// all functions run first; the spec leaves the limit open).
#[test]
fn a_result_that_gets_too_long_ends_the_calls() {
    check(
        r#"let big = '0123456789abcdef'; for (let i = 0; i < 24; i++) big += big;
const s = atom(words(70)); again(3, () => { let i = 0; print(tried(() => s.replace(/\w+/g, () => (i++ < 3 ? big : ''))), i); });"#,
        &["RangeError: Invalid string length 2"; 3],
        true,
    );
}

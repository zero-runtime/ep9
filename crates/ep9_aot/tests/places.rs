//! Verifies that the static built-in global, prototype, iterator, and namespace place tables in
//! `ep9_aot` match the live `ep9_vm` + `ep9_builtins` realm (rule B4 of `builtins.rs`).
//!
//! If a VM change moves a property on `globalThis`, a built-in prototype, or a static built-in
//! namespace/constructor, this test fails immediately rather than silently slowing AOT units.

mod common;

use ep9_bytecode::{Constant, Instructions, Opcode, OperandKind, VerifiedUnit};
use ep9_facts::{Access, BindingSet, FactSnapshot, FieldPlace, SlotFacts};
use ep9_vm::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig};

fn run_and_export(unit: &VerifiedUnit) -> FactSnapshot {
    let config = IsolateConfig {
        dispatch: Dispatch::Match,
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    let exec = ExecOptions::build_default().feedback(Feedback::FULL);
    let mut iso = Isolate::new_with(config, exec).expect("isolate");
    let hash = unit.content_hash();
    iso.with_cx(|cx| cx.run_script(unit.clone(), "places.js").map(|_| ()))
        .expect("run");
    ep9_vm::abi::export_facts(&iso, &hash).expect("facts")
}

/// Checks that every global/named load in `fname` has identical `bindings` + `place` (for globals)
/// or identical `proto`, `kind`, `capacity`, and `access` (for properties) between `link` and `run`.
fn assert_fn_parity(
    unit: &VerifiedUnit,
    link: &FactSnapshot,
    run: &FactSnapshot,
    fname: &str,
    expected_min: usize,
) {
    let fid = unit
        .functions
        .iter()
        .position(|f| {
            f.name
                .is_some_and(|n| String::from_utf16_lossy(&unit.string(n).to_utf16()) == fname)
        })
        .unwrap_or_else(|| panic!("no function {fname}")) as u32;
    let func = &unit.functions[fid as usize];
    let mut checked = 0usize;
    for insn in Instructions::new(&func.bytecode).map(|i| i.unwrap()) {
        let mut name = String::new();
        let mut slot = None;
        for i in 0..insn.operand_count() {
            match insn.operand_kind(i) {
                OperandKind::Const => {
                    if let Constant::String(s) = &func.constants[insn.unsigned(i) as usize] {
                        name = String::from_utf16_lossy(&unit.string(*s).to_utf16());
                    }
                }
                OperandKind::Slot if slot.is_none() => slot = Some(insn.unsigned(i)),
                _ => {}
            }
        }
        let Some(slot) = slot else { continue };
        match insn.opcode {
            Opcode::LdaGlobal => {
                let Some(SlotFacts::LoadGlobal(r)) = run.get(fid, slot) else {
                    continue;
                };
                if r.bindings.is_empty() || r.place == FieldPlace::Unknown {
                    continue;
                }
                let Some(SlotFacts::LoadGlobal(l)) = link.get(fid, slot) else {
                    panic!("{fname}: missing LoadGlobal for `{name}` (run: {r:?})");
                };
                assert_eq!(
                    (l.bindings, l.place),
                    (r.bindings, r.place),
                    "{fname}: global `{name}` mismatch"
                );
                checked += 1;
            }
            Opcode::GetNamedProperty | Opcode::GetNamedPropertyStar => {
                let Some(SlotFacts::LoadNamed(r)) = run.get(fid, slot) else {
                    continue;
                };
                if r.cases.is_empty() {
                    continue;
                }
                let Some(SlotFacts::LoadNamed(l)) = link.get(fid, slot) else {
                    panic!("{fname}: missing LoadNamed for `.{name}` (run: {r:?})");
                };
                for rc in &r.cases {
                    let matched = l.cases.iter().any(|lc| {
                        lc.receiver.proto == rc.receiver.proto
                            && lc.receiver.kind == rc.receiver.kind
                            && lc.receiver.capacity == rc.receiver.capacity
                            && lc.access == rc.access
                    });
                    assert!(
                        matched,
                        "{fname}.{name}: link cases do not cover run case\n  run:  {rc:?}\n  link: {:?}",
                        l.cases
                    );
                }
                checked += 1;
            }
            _ => {}
        }
    }
    assert!(
        checked >= expected_min,
        "{fname}: checked only {checked} sites, expected at least {expected_min}"
    );
}

#[test]
fn builtin_global_and_prototype_places_match_live_vm() {
    let js = r#"
function globals() {
  return [
    globalThis, NaN, Infinity, Object, Array, Error, TypeError, RangeError,
    ReferenceError, SyntaxError, EvalError, URIError, Function, eval,
    Number, parseFloat, parseInt, Boolean, String, Symbol, Math,
    decodeURI, decodeURIComponent, encodeURI, encodeURIComponent, isFinite, isNaN,
    AggregateError, Promise, Reflect, Date, Map, Set, WeakMap, WeakSet, JSON, Proxy,
    RegExp, WeakRef, FinalizationRegistry, BigInt, Temporal, Iterator,
    SuppressedError, DisposableStack, AsyncDisposableStack, Intl,
    ArrayBuffer, SharedArrayBuffer, DataView,
    Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array,
    Int32Array, Uint32Array, BigInt64Array, BigUint64Array,
    Float16Array, Float32Array, Float64Array, Atomics
  ];
}
function strProps(s) {
  return [
    s.length, s.charCodeAt, s.codePointAt, s.indexOf, s.lastIndexOf, s.search, s.localeCompare,
    s.startsWith, s.endsWith, s.includes, s.charAt, s.at, s.slice, s.substring, s.substr,
    s.trim, s.trimStart, s.trimEnd, s.toLowerCase, s.toUpperCase, s.padStart, s.padEnd,
    s.repeat, s.concat, s.normalize, s.toString, s.valueOf, s.replace, s.replaceAll, s.match, s.split
  ];
}
function arrProps(a) {
  return [
    a.length, a.push, a.unshift, a.pop, a.shift, a.at, a.find, a.findLast, a.findIndex,
    a.findLastIndex, a.forEach, a.some, a.every, a.map, a.flatMap, a.filter, a.slice, a.concat,
    a.toReversed, a.toSorted, a.splice, a.reverse, a.sort, a.fill, a.copyWithin,
    a.reduce, a.reduceRight, a.indexOf, a.lastIndexOf, a.includes, a.join, a.toString,
    a.keys, a.values, a.entries
  ];
}
function mapProps(m) {
  return [m.get, m.set, m.has, m.delete, m.clear, m.forEach, m.keys, m.values, m.entries, m.size];
}
function setProps(s) {
  return [s.add, s.has, s.delete, s.clear, s.forEach, s.keys, s.values, s.entries, s.size];
}
function taProps(t) {
  return [t.length, t.fill, t.sort, t.reverse, t.subarray, t.slice, t.set, t.forEach, t.reduce, t.indexOf, t.includes, t.join];
}
function taProtos(i8, u8, u8c, i16, u16, i32, u32, f16, f32, f64) {
  return [i8.length, u8.length, u8c.length, i16.length, u16.length, i32.length, u32.length, f16.length, f32.length, f64.length];
}
function iterProps(a, s, m, st) {
  let out = 0;
  for (const x of a) {
    out += x;
    if (x > 0) break;
  }
  for (const c of s) out += c.length;
  for (const [k, v] of m) out += k.length + v;
  for (const v of st) out += v;
  const ai = a.values(), mi = m.entries(), sti = st.values();
  return [out, ai.next, mi.next, sti.next, ai.return];
}
function nsProps() {
  return [
    Math.abs, Math.floor, Math.imul, Math.sqrt, Math.PI,
    JSON.parse, JSON.stringify,
    BigInt.asIntN, BigInt.asUintN,
    Object.keys, Object.getOwnPropertyNames, Object.values, Object.freeze, Object.assign,
    Array.isArray, Array.from, Array.of,
    String.fromCharCode, String.fromCodePoint, String.raw,
    Number.isInteger, Number.isSafeInteger, Number.isFinite, Number.isNaN,
    Number.parseInt, Number.parseFloat, Number.MAX_SAFE_INTEGER, Number.MIN_SAFE_INTEGER,
    Number.MAX_VALUE, Number.EPSILON,
    Date.now, Promise.resolve, Promise.all, Reflect.has
  ];
}
function otherProps(p, r, o) {
  return [p.then, p.catch, p.finally, r.test, r.exec, r.toString, o.toString, o.hasOwnProperty];
}
for (let i = 0; i < 20; i++) {
  globals();
  strProps("abc");
  arrProps([1, 2]);
  mapProps(new Map());
  setProps(new Set());
  taProps(new Float64Array(4));
  taProtos(
    new Int8Array(1), new Uint8Array(1), new Uint8ClampedArray(1),
    new Int16Array(1), new Uint16Array(1), new Int32Array(1), new Uint32Array(1),
    new Float16Array(1), new Float32Array(1), new Float64Array(1)
  );
  iterProps([1, 2], "ab", new Map([["a", 1]]), new Set([1]));
  nsProps();
  otherProps(Promise.resolve(1), /a/, { a: 1 });
}
"#;
    let linked = common::script(js);
    let unit = &linked.units[0];
    let link = &linked.facts.snapshots[0];
    let run = run_and_export(unit);

    assert_fn_parity(unit, link, &run, "globals", 62);
    assert_fn_parity(unit, link, &run, "strProps", 31);
    assert_fn_parity(unit, link, &run, "arrProps", 35);
    assert_fn_parity(unit, link, &run, "mapProps", 10);
    assert_fn_parity(unit, link, &run, "setProps", 9);
    assert_fn_parity(unit, link, &run, "taProps", 12);
    assert_fn_parity(unit, link, &run, "taProtos", 10);
    assert_fn_parity(unit, link, &run, "iterProps", 7);
    assert_fn_parity(unit, link, &run, "nsProps", 34);
    assert_fn_parity(unit, link, &run, "otherProps", 8);
}

#[test]
fn script_lexical_global_places_match_live_vm() {
    let js = r#"
const a = 1;
let b = 2;
const c = 3;
let d = 4;
const e = 5;
const f = 6;
let g = 7;
const h = 8;
const i = 9;
let j = 10;
function read() { return a + b + c + d + e + f + g + h + i + j; }
let total = 0;
for (let k = 0; k < 20; k++) {
  total += read();
}
if (total !== 1100) throw new Error("bad " + total);
"#;
    let linked = common::script(js);
    let unit = &linked.units[0];
    let link = &linked.facts.snapshots[0];
    let run = run_and_export(unit);
    assert_fn_parity(unit, link, &run, "read", 10);
    // Verify lexical slots cross `Root::Lexical`'s in-object capacity (8) boundary cleanly.
    let fid = unit
        .functions
        .iter()
        .position(|f| {
            f.name
                .is_some_and(|n| unit.string(n).to_utf16() == [114, 101, 97, 100])
        })
        .unwrap() as u32;
    let places: Vec<_> = link
        .records()
        .filter(|(k, _)| k.function == fid)
        .filter_map(|(_, f)| match f {
            SlotFacts::LoadGlobal(g) if g.bindings == BindingSet::LEXICAL => Some(g.place),
            _ => None,
        })
        .collect();
    assert_eq!(
        places,
        vec![
            FieldPlace::Inside(3),
            FieldPlace::Inside(4),
            FieldPlace::Inside(5),
            FieldPlace::Inside(6),
            FieldPlace::Inside(7),
            FieldPlace::Inside(8),
            FieldPlace::Inside(9),
            FieldPlace::Inside(10),
            FieldPlace::Outside(2),
            FieldPlace::Outside(3),
        ]
    );
}

#[test]
fn replaced_builtin_global_or_prototype_is_not_hinted() {
    let js = r#"
globalThis.Math = { sqrt(x) { return x + 1; } };
String.prototype.trim = function () { return "x"; };
function f(x, s) { return Math.sqrt(x) + s.trim().length; }
f(3, " hi ");
"#;
    let linked = common::module(js);
    let link = &linked.facts.snapshots[0];
    // `Math` was written on `globalThis`, so `LoadGlobal` must not emit a fixed DATA place.
    let math_globals: Vec<_> = link
        .records()
        .filter_map(|(_, f)| match f {
            SlotFacts::LoadGlobal(g) => Some((g.bindings, g.place)),
            _ => None,
        })
        .collect();
    for (b, p) in &math_globals {
        // Only `globalThis` and `String` may have DATA places; mutated `Math` must not.
        if *p == FieldPlace::Outside(20) {
            panic!("mutated Math should not have a static DATA place: {b:?} {p:?}");
        }
    }
    // `s.trim` was replaced on `String.prototype`, so no ProtoField for `trim` (field 29) may be emitted.
    for (_, fact) in link.records() {
        if let SlotFacts::LoadNamed(p) = fact {
            for c in &p.cases {
                if matches!(c.access, Access::ProtoField { field: 29, .. }) {
                    panic!("replaced String.prototype.trim emitted static ProtoField: {c:?}");
                }
            }
        }
    }
}

#[test]
fn replaced_or_deleted_builtin_prototypes_do_not_fall_through_or_emit_stale_places() {
    let js = r#"
String.prototype.toString = function () { return "s"; };
Array.prototype.toString = function () { return "a"; };
Map.prototype.toString = function () { return "m"; };
delete Map.prototype.size;
delete Set.prototype.size;
delete Math.sqrt;
delete globalThis.Date;
function f(s, a, m, st) {
  return [s.toString, a.toString, m.toString, m.size + 1, st.size + 1, Math.PI, Date];
}
f("hi", [1], new Map(), new Set());
"#;
    let linked = common::module(js);
    let unit = &linked.units[0];
    let link = &linked.facts.snapshots[0];
    let fid = unit
        .functions
        .iter()
        .position(|f| {
            f.name
                .is_some_and(|n| String::from_utf16_lossy(&unit.string(n).to_utf16()) == "f")
        })
        .expect("f") as u32;
    for (k, fact) in link.records() {
        if k.function != fid {
            continue;
        }
        match fact {
            SlotFacts::LoadNamed(p) => {
                assert!(
                    p.cases.is_empty(),
                    "mutated/deleted built-in property emitted static cases in f: {:?}",
                    p.cases
                );
            }
            SlotFacts::BinaryOp(h) => {
                panic!(
                    "arithmetic after deleted Map/Set.prototype.size emitted BinaryOp hint: {h:?}"
                );
            }
            SlotFacts::LoadGlobal(g) => {
                assert_eq!(
                    (g.bindings, g.place),
                    (BindingSet::EMPTY, FieldPlace::Unknown),
                    "deleted globalThis core property must suppress static global places: {g:?}"
                );
            }
            _ => {}
        }
    }
}

#[test]
fn derived_class_extending_plain_function_prototype_depth_matches_live_vm() {
    let js = r#"
function Base() { this.a = 1; }
class Sub extends Base { constructor() { super(); this.b = 2; } }
function read(x) { return x.toString; }
for (let i = 0; i < 20; i++) read(new Sub());
"#;
    let linked = common::script(js);
    let unit = &linked.units[0];
    let link = &linked.facts.snapshots[0];
    let run = run_and_export(unit);
    assert_fn_parity(unit, link, &run, "read", 1);
}

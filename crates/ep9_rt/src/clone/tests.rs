//! Unit tests of the clone module, each on a fresh runtime:
//!
//! - `node_goldens`: the writer's bytes equal node's (`goldens.txt`, written by `goldens.cjs`
//!   with node 24) for each tag; node's bytes read back and written again give the same bytes.
//! - `reader_refuses_bad_input`, `reader_never_panics`: bad bytes give an error, never a panic.
//! - `reader_bigint_sign`: a BigInt with the sign bit and no digit byte is an error (V8: there
//!   is no -0n); with digit bytes that are all 0 it is 0n (node's results).
//! - `deep_graphs_give_range_error`: a graph 1e5 deep (both sides) gives node's RangeError, not
//!   a native stack fault. (Not an e2e program: under `--gc-stress` a collection runs before
//!   every allocation, and 1e5 levels make 1e5 collections and more.)
//! - `dom_exception_host_form`: ep9's bytes for a DOMException (the index, then its data after
//!   the value) and back.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::sync::{Arc, Mutex};

use ep9_vm::{Cx, JsObject, JsResult, Local};

use super::{BAD_DATA, BAD_VERSION, Wire, Writer, read};
use crate::options::{RuntimeOptions, Stdio};
use crate::runtime::Runtime;

/// Runs `f` with a cx and K of a new runtime (this thread's only one).
fn with_rt<T>(f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<T>) -> T {
    let opts = RuntimeOptions {
        stdio: Stdio::Capture(Arc::new(Mutex::new(Vec::new()))),
        ..RuntimeOptions::default()
    };
    let mut rt = Runtime::new(opts).expect("a runtime");
    rt.isolate()
        .with_cx(|cx| {
            let k = crate::keep::of_global(cx)?;
            f(cx, k)
        })
        .unwrap_or_else(|e| panic!("uncaught: {}", e.message))
}

/// The value of the expression `src` (a script's completion value is not given back).
fn eval<'s>(cx: &mut Cx<'s>, src: &str) -> JsResult<Local<'s>> {
    cx.evaluate_script(&format!("globalThis.__clone_test = ({src});"), "clone-test")?;
    let g = cx.global();
    cx.get(g, "__clone_test")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).expect("hex"))
        .collect::<Vec<u8>>()
}

/// The bytes of `v` (header, value and the data of its DOMExceptions) and the blocks of its
/// SharedArrayBuffers.
fn write<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    v: Local<'s>,
) -> JsResult<(Vec<u8>, Vec<ep9_vm::SharedBlockRef>)> {
    let mut w = Writer::new(k);
    w.header();
    w.value(cx, v)?;
    w.host_data(cx)?;
    let wire = w.finish();
    Ok((wire.bytes, wire.sabs))
}

/// Reads bytes that name no block.
fn read_bytes<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, bytes: Vec<u8>) -> JsResult<Local<'s>> {
    let wire = Wire {
        bytes,
        ..Wire::default()
    };
    read(cx, k, &wire, None, None)
}

/// `Ok` or the thrown value's `name: message`.
fn outcome<'s>(cx: &mut Cx<'s>, r: JsResult<Local<'s>>) -> JsResult<Result<Local<'s>, String>> {
    match r {
        Ok(v) => Ok(Ok(v)),
        Err(t) => {
            let e = cx.catch_exception(t)?;
            let Some(o) = e.as_object() else {
                return Ok(Err("a thrown primitive".to_string()));
            };
            let name = cx.get(o, "name")?;
            let name = cx.to_rust_string(name)?;
            let message = cx.get(o, "message")?;
            let message = cx.to_rust_string(message)?;
            Ok(Err(format!("{name}: {message}")))
        }
    }
}

#[test]
fn node_goldens() {
    let mismatches = with_rt(|cx, k| {
        let mut bad: Vec<String> = Vec::new();
        let mut count = 0;
        for line in include_str!("goldens.txt").lines() {
            let (expr, want) = line.split_once('\t').expect("expr<TAB>hex");
            count += 1;
            let v = eval(cx, expr)?;
            let (bytes, sabs) = match write(cx, k, v) {
                Ok(w) => w,
                Err(t) => {
                    let e = outcome(cx, Err(t))?;
                    bad.push(format!("{expr}: the write threw {e:?}"));
                    continue;
                }
            };
            if hex(&bytes) != want {
                bad.push(format!("{expr}:\n  node {want}\n  ep9  {}", hex(&bytes)));
                continue;
            }
            // node's bytes, read and written again. Not for the 3 arrays that V8 writes sparse
            // for their element kind (frozen, an accessor element, a non-writable element): read
            // back, they are plain arrays with no hole, which both V8 and ep9 write dense.
            if expr.starts_with("Object.freeze")
                || expr.contains("get() { return 5; }")
                || expr.contains("writable: false")
            {
                continue;
            }
            let wire = Wire {
                bytes: unhex(want),
                sabs,
                ..Wire::default()
            };
            let r = read(cx, k, &wire, None, None);
            match outcome(cx, r)? {
                Ok(back) => {
                    let (again, _) = write(cx, k, back)?;
                    if hex(&again) != want {
                        bad.push(format!(
                            "{expr}: read back and written again: {}",
                            hex(&again)
                        ));
                    }
                }
                Err(e) => bad.push(format!("{expr}: the read of node's bytes threw {e}")),
            }
        }
        assert!(count >= 90, "goldens.txt has {count} lines");
        Ok(bad)
    });
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[test]
fn reader_refuses_bad_input() {
    let bad_data = format!("Error: {BAD_DATA}");
    let bad_version = format!("Error: {BAD_VERSION}");
    let cases: &[(&str, &str)] = &[
        // The header.
        ("", &bad_version),
        ("ff", &bad_version),
        ("ff10", &bad_version),
        ("ff0c49", &bad_version),
        ("4902", &bad_version),
        // Cut short.
        ("ff0f", &bad_data),
        ("ff0f49", &bad_data),
        ("ff0f4e0000", &bad_data),
        ("ff0f2205616263", &bad_data),
        ("ff0f4400", &bad_data),
        ("ff0f5a1001", &bad_data),
        ("ff0f42050000", &bad_data),
        ("ff0f6f2201614902", &bad_data),
        ("ff0f3b4902", &bad_data),
        ("ff0f726d220161", &bad_data),
        // Unknown tags.
        ("ff0f23", &bad_data),
        ("ff0f01", &bad_data),
        ("ff0f727a2e", &bad_data),
        ("ff0f5c02", &bad_data),
        // Counts and lengths that do not match.
        ("ff0f6f22016149027b02", &bad_data),
        ("ff0f41054902", &bad_data),
        ("ff0f41024902490424000003", &bad_data),
        ("ff0f61034900490240010203", &bad_data),
        ("ff0f3b490249043a04", &bad_data),
        ("ff0f2749022c02", &bad_data),
        ("ff0f630300616200", &bad_data),
        ("ff0f7e040200000000", &bad_data),
        // Bad keys, ids and indexes.
        ("ff0f6f220161490222016149047b02", &bad_data),
        ("ff0f6f5f49027b01", &bad_data),
        ("ff0f5e00", &bad_data),
        ("ff0f7400", &bad_data),
        ("ff0f7500", &bad_data),
        // Views: past the buffer, flags off the buffer, an unknown kind, a bad alignment, a
        // resizable buffer without the flag.
        ("ff0f420200005642000300", &bad_data),
        ("ff0f420200005642000201", &bad_data),
        ("ff0f42020000567a000200", &bad_data),
        ("ff0f4204000000005677010200", &bad_data),
        ("ff0f7e020400005642000200", &bad_data),
        // RegExp flag bits that V8 refuses (l, and past v).
        ("ff0f5222016140", &bad_data),
        ("ff0f522201618004", &bad_data),
        // A DOMException: an index that is not the next one (also one met twice), no data
        // after the value, a name that is not a string.
        ("ff0f5c0101", &bad_data),
        ("ff0f41025c01005c0100240002", &bad_data),
        ("ff0f5c0100", &bad_data),
        ("ff0f5c0100490222016d5f", &bad_data),
        // A BigInt (and a BigInt wrapper) with the sign bit and no digit byte (node: an error).
        ("ff0f5a01", &bad_data),
        ("ff0f7a01", &bad_data),
    ];
    let wrong = with_rt(|cx, k| {
        let mut wrong: Vec<String> = Vec::new();
        for &(input, want) in cases {
            let r = read_bytes(cx, k, unhex(input));
            match outcome(cx, r)? {
                Ok(_) => wrong.push(format!("{input}: no error")),
                Err(e) if e != want => wrong.push(format!("{input}: {e}")),
                Err(_) => {}
            }
        }
        // A source that does not compile: its SyntaxError.
        let r = read_bytes(cx, k, unhex("ff0f5222012800"));
        match outcome(cx, r)? {
            Err(e) if e.starts_with("SyntaxError") => {}
            other => wrong.push(format!("ff0f5222012800: {other:?}")),
        }
        Ok(wrong)
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn reader_bigint_sign() {
    // node v24.22.1 and v26.14.0 (v8.Deserializer): each input and its value.
    let cases: &[(&str, &str)] = &[
        ("ff0f5a00", "bigint 0"),
        ("ff0f5a0300", "bigint 0"),
        ("ff0f5a110000000000000000", "bigint 0"),
        ("ff0f5a100100000000000000", "bigint 1"),
        ("ff0f5a110100000000000000", "bigint -1"),
        ("ff0f7a00", "object 0"),
        ("ff0f5a01", "Error: Unable to deserialize cloned data."),
        ("ff0f7a01", "Error: Unable to deserialize cloned data."),
    ];
    let wrong = with_rt(|cx, k| {
        let mut wrong: Vec<String> = Vec::new();
        let f = eval(cx, "(v) => `${typeof v} ${v}`")?;
        for &(input, want) in cases {
            let r = read_bytes(cx, k, unhex(input));
            let got = match outcome(cx, r)? {
                Ok(v) => {
                    let s = cx.call(f, Local::undefined(), &[v])?;
                    cx.to_rust_string(s)?
                }
                Err(e) => e,
            };
            if got != want {
                wrong.push(format!("{input}: {got}, node: {want}"));
            }
        }
        Ok(wrong)
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn reader_never_panics() {
    with_rt(|cx, k| {
        // Every prefix of every golden.
        for line in include_str!("goldens.txt").lines() {
            let (_, want) = line.split_once('\t').expect("expr<TAB>hex");
            let bytes = unhex(want);
            for n in 0..bytes.len() {
                let r = read_bytes(cx, k, bytes[..n].to_vec());
                let _ = outcome(cx, r)?;
            }
        }
        // Random bytes after a header (a fixed LCG: the same inputs on each run).
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..3000 {
            let mut bytes: Vec<u8> = vec![0xFF, 0x0F];
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let len = (seed >> 58) as usize;
            for _ in 0..len {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                // Mostly tag bytes and small numbers, so the reader goes deep.
                let b = (seed >> 56) as u8;
                bytes.push(if b & 1 == 0 {
                    b"_0TFINZ\"c^oaAD;'BVrR?-$@{:,~"[(b >> 1) as usize % 28]
                } else {
                    b >> 4
                });
            }
            let r = read_bytes(cx, k, bytes.clone());
            let _ = outcome(cx, r)?;
        }
        Ok(())
    });
}

#[test]
fn deep_graphs_give_range_error() {
    let (write_obj, write_arr, read_obj, read_arr) = with_rt(|cx, k| {
        let mut results: Vec<String> = Vec::new();
        for src in [
            "(() => { let o = {}; const r = o; for (let i = 0; i < 1e5; i++) { o.n = {}; o = o.n; } return r; })()",
            "(() => { let a = []; const r = a; for (let i = 0; i < 1e5; i++) { const n = []; a.push(n); a = n; } return r; })()",
        ] {
            let v = eval(cx, src)?;
            let r = super::clone_value(cx, k, v, None);
            let e = match outcome(cx, r)? {
                Ok(_) => "no error".to_string(),
                Err(e) => e,
            };
            results.push(e);
        }
        // 1e5 nested objects (`o` and a key that is an object again) and arrays.
        for unit in ["6f", "4101"] {
            let input = format!("ff0f{}", unit.repeat(100_000));
            let r = read_bytes(cx, k, unhex(&input));
            let e = match outcome(cx, r)? {
                Ok(_) => "no error".to_string(),
                Err(e) => e,
            };
            results.push(e);
        }
        Ok((
            results[0].clone(),
            results[1].clone(),
            results[2].clone(),
            results[3].clone(),
        ))
    });
    let want = "RangeError: Maximum call stack size exceeded";
    assert_eq!(write_obj, want);
    assert_eq!(write_arr, want);
    assert_eq!(read_obj, want);
    assert_eq!(read_arr, want);
}

#[test]
fn dom_exception_host_form() {
    let (bytes, back) = with_rt(|cx, k| {
        let v = eval(
            cx,
            "(() => { const d = new DOMException('m', 'AbortError'); d.stack = 'S'; return d; })()",
        )?;
        let (bytes, _) = write(cx, k, v)?;
        let c = read_bytes(cx, k, bytes.clone())?;
        let f = eval(
            cx,
            "(c) => [c instanceof DOMException, c.name, c.message, c.code, c.stack].join()",
        )?;
        let s = cx.call(f, Local::undefined(), &[c])?;
        Ok((hex(&bytes), cx.to_rust_string(s)?))
    });
    // `\`, kind 1, index 0; after the value: "AbortError", "m", "S".
    assert_eq!(
        bytes,
        "ff0f5c0100 220a41626f72744572726f72 22016d 220153".replace(' ', "")
    );
    assert_eq!(back, "true,AbortError,m,20,S");
}

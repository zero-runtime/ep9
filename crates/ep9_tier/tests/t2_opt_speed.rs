//! End-to-end differential regression tests for Wave 1 + Wave 2 `ep9_opt` optimizations:
//! overlapping Float64Array views, NaN canonicalization in f64x2 SIMD (TypedArray and PackedDouble),
//! Uint8Array u8x16 XOR/sum reductions (checked i32 overflow + safe-int53 f64 + -0.0 + fractional),
//! safe-int53 induction sums (negative indices, -0.0, >2^52 boundary, fractional),
//! cyclic modulo / DivMagic / ModMagic / PackedInt32 promotion (u=1, u=2^31-1, i32 overflow transition),
//! strip-mined early-exit join phis, distinct-NewObject RefEqual folding, and bounded self-recursion.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

use std::sync::{Mutex, MutexGuard, Once, PoisonError};

use ep9_tier::{Permit, TierFlags, exec_options_for, opt_counts, set_permit};
use ep9_vm::{Dispatch, ExecOptions, Isolate, IsolateConfig, Preset};

const FORCED: TierFlags = TierFlags {
    force: true,
    opt: true,
    ..TierFlags::OFF
};
const SAMPLED: TierFlags = TierFlags {
    t1: true,
    opt: true,
    ..TierFlags::OFF
};

static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    let _ = set_permit(Permit::BUILD);
    let guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    static FIRST: Once = Once::new();
    FIRST.call_once(|| {
        assert_eq!(
            run(FORCED, "function f(){return 1;} f();f();f();f();").as_deref(),
            Ok("1")
        );
    });
    guard
}

fn on_large_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let thread = std::thread::Builder::new().stack_size(4 << 30);
    match thread.spawn(f).expect("a thread").join() {
        Ok(t) => t,
        Err(p) => std::panic::resume_unwind(p),
    }
}

fn run(flags: TierFlags, src: &str) -> Result<String, String> {
    let dispatch = Dispatch::Sibling;
    let exec = match flags.on() {
        false => ExecOptions::jitless(),
        true => exec_options_for(Preset::JIT, flags, dispatch).expect("T2 in this build"),
    };
    let config = IsolateConfig {
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    let mut iso = Isolate::new_with(config, exec).expect("isolate");
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .unwrap_or_else(|e| panic!("compile failed: {e:?}"));
    iso.with_cx(|cx| {
        let v = cx.run_script(unit, "opt_speed.js")?;
        Ok(cx.display(v))
    })
    .map_err(|e| format!("{e:?}"))
}

fn check(name: &str, src: &str) {
    let _g = lock();
    let src_owned = src.to_string();
    let name_owned = name.to_string();
    on_large_stack(move || {
        let t0 = run(TierFlags::OFF, &src_owned).unwrap_or_else(|e| panic!("{name_owned} T0: {e}"));
        let before = opt_counts().0;
        let t2s = run(SAMPLED, &src_owned).unwrap_or_else(|e| panic!("{name_owned} T2s: {e}"));
        let after = opt_counts().0;
        let t2f = run(FORCED, &src_owned).unwrap_or_else(|e| panic!("{name_owned} T2f: {e}"));
        assert_eq!(t2s, t0, "{name_owned}: sampled T2 differed from T0");
        assert_eq!(t2f, t0, "{name_owned}: forced T2 differed from T0");
        assert!(after > before, "{name_owned}: no T2 code compiled");
    });
}

#[test]
fn simd_f64_overlap_and_nan_canonicalization() {
    check(
        "simd_f64_overlap_and_nan",
        r#"
        function saxpy(a, b, k) {
          const n = a.length;
          for (let i = 0; i < n; i++) a[i] = a[i] * k + b[i];
        }
        function saxpyRev(a, b, k) {
          const n = a.length;
          for (let i = 0; i < n; i++) a[i] = a[i] + k * b[i];
        }
        function saxpyArr(a, b, k) {
          const n = a.length;
          for (let i = 0; i < n; i++) a[i] = a[i] * k + b[i];
        }
        // Warm up on non-overlapping buffers.
        const wa = new Float64Array(64), wb = new Float64Array(64);
        const aa = [], ab = [];
        for (let i = 0; i < 64; i++) { wa[i] = i + 0.5; wb[i] = i * 0.25; aa.push(i + 0.5); ab.push(i * 0.25); }
        for (let r = 0; r < 600; r++) {
          saxpy(wa, wb, 0.99);
          saxpyRev(wa, wb, 0.01);
          saxpyArr(aa, ab, 0.99);
        }
        // Overlapping Float64Array views at byte offsets 0, 8, 16, 24, 32 (both directions).
        const out = [];
        for (const off of [0, 1, 2, 3, 4]) {
          const buf1 = new ArrayBuffer(8 * 40);
          const v1 = new Float64Array(buf1, 0, 32);
          const v2 = new Float64Array(buf1, off * 8, 32);
          for (let i = 0; i < 40; i++) new Float64Array(buf1)[i] = i + 1.25;
          saxpy(v1, v2, 1.5);
          saxpyRev(v2, v1, 0.5);
          let s = 0;
          const all = new Float64Array(buf1);
          for (let i = 0; i < all.length; i++) s += all[i];
          out.push(s.toFixed(4));
        }
        // NaN in every lane (0, 1, 2, 3, and tail lane 17) on both Float64Array and PackedDouble.
        const na = new Float64Array(19), nb = new Float64Array(19);
        const pa = [], pb = [];
        for (let i = 0; i < 19; i++) { na[i] = i + 0.5; nb[i] = 1.5; pa.push(i + 0.5); pb.push(1.5); }
        na[0] = NaN; nb[5] = NaN; na[10] = Infinity; nb[10] = -Infinity; na[18] = NaN;
        pa[1] = NaN; pb[6] = NaN; pa[11] = Infinity; pb[11] = -Infinity; pa[18] = NaN;
        saxpy(na, nb, 1.0);
        saxpyArr(pa, pb, 1.0);
        const dv = new DataView(na.buffer);
        const nanBits = [0, 5, 10, 18].map(i => dv.getUint32(i * 8 + 4, true).toString(16) + ":" + dv.getUint32(i * 8, true).toString(16));
        const pNans = [1, 6, 11, 18].map(i => Number.isNaN(pa[i]) ? "N" : String(pa[i]));
        out.concat(nanBits, pNans).join(",");
        "#,
    );
}

#[test]
fn simd_u8_edges_and_i32_overflow() {
    check(
        "simd_u8_edges",
        r#"
        function sumBytes(d) { let s = 0; for (let i = 0; i < d.length; i++) s += d[i]; return s; }
        function xorBytes(d) { let x = 0; for (let i = 0; i < d.length; i++) x ^= d[i]; return x; }
        function sumBytesFrom(d, init) { let s = init; for (let i = 0; i < d.length; i++) s += d[i]; return s; }
        const small = new Uint8Array(64);
        for (let i = 0; i < 64; i++) small[i] = (i * 37 + 11) & 255;
        for (let r = 0; r < 600; r++) {
          sumBytes(small);
          xorBytes(small);
          sumBytesFrom(small, 0.5);
        }
        const out = [];
        for (const len of [0, 1, 15, 16, 17, 31, 32, 33, 4095, 4096, 4097]) {
          const b = new Uint8Array(len);
          for (let i = 0; i < len; i++) b[i] = (i * 13 + 7) & 255;
          out.push(sumBytes(b) + ":" + xorBytes(b));
        }
        // Trigger checked i32 overflow mid-chunk (`2147483000 + sum` > 2^31 - 1) and -0.0 / 2^53 edges.
        const full = new Uint8Array(128);
        full.fill(255);
        out.push(String(sumBytesFrom(full, 2147483000)));
        out.push(Object.is(sumBytesFrom(new Uint8Array(32), -0), -0) ? "-0" : "+0");
        out.push(String(sumBytesFrom(full, 9007199254740990)));
        out.push(String(sumBytesFrom(full, 0.25)));
        out.join("|");
        "#,
    );
}

#[test]
fn safe_int53_iv_sum_edges() {
    check(
        "safe_int53_iv_sum",
        r#"
        function sumRange(start, end, init) {
          let s = init;
          for (let i = start; i < end; i++) s += i;
          return s;
        }
        function subRange(start, end, init) {
          let s = init;
          for (let i = start; i < end; i++) s -= i;
          return s;
        }
        for (let r = 0; r < 600; r++) {
          sumRange(0, 64, 0.5);
          subRange(0, 64, 0.5);
        }
        const cases = [
          sumRange(0, 0, -0),
          sumRange(0, 1, -0),
          sumRange(0, 5, -0),
          sumRange(-10, 10, 0),
          sumRange(-100, 103, 0),
          sumRange(0, 4097, 0),
          sumRange(0, 5000, 4503599627370496), // 2^52
          sumRange(0, 5000, 9007199254740990), // near 2^53
          sumRange(0, 100, 0.25),
          subRange(-17, 29, 0),
          subRange(0, 4099, 0),
          subRange(0, 1, -0),
        ];
        cases.map(v => Object.is(v, -0) ? "-0" : String(v)).join(",");
        "#,
    );
}

#[test]
fn cyclic_mod_and_packed_int32_overflow() {
    check(
        "cyclic_mod_edges",
        r#"
        function modLoop(a, u, n) {
          for (let j = 0; j < n; j++) a[0] = a[0] + (j % u);
          return a[0];
        }
        function pow2Mod(n) {
          let s = 0;
          for (let i = 0; i < n; i++) s += (i % 1) + (i % 2) + (i % 4) + (i % 8) + (i % 16);
          return s;
        }
        const warm = [0];
        for (let r = 0; r < 400; r++) {
          warm[0] = 0;
          modLoop(warm, 7, 100);
          pow2Mod(100);
        }
        const out = [];
        for (const u of [1, 2, 3, 7, 40, 65537, 2147483647]) {
          const a = [0];
          out.push(String(modLoop(a, u, 5000)));
        }
        // Trigger PackedInt32 -> PackedDouble overflow transition mid-chunk.
        const big = [2147480000];
        out.push(String(modLoop(big, 40, 5000)));
        out.push(String(pow2Mod(5000)));
        out.join(",");
        "#,
    );
}

#[test]
fn strip_mine_early_exit_join_and_ref_equal() {
    check(
        "early_exit_and_ref_equal",
        r#"
        function escapeSteps(limit, cut) {
          let n = 0;
          let acc = 0.0;
          while (n < limit) {
            acc += 0.5;
            if (acc > cut) break;
            n++;
          }
          return n;
        }
        class Box {
          constructor(v) { this.v = v; }
        }
        function checkRefs(n) {
          let s = 0;
          for (let i = 0; i < n; i++) {
            const a = new Box(i);
            const b = new Box(i);
            if (a === b) s += 1000;
            if (a === a) s += 1;
          }
          return s;
        }
        for (let r = 0; r < 500; r++) {
          escapeSteps(200, 50.25);
          checkRefs(50);
        }
        [
          escapeSteps(5000, 10000),
          escapeSteps(5000, 2048.25),
          escapeSteps(5000, 0.1),
          escapeSteps(0, 10),
          checkRefs(5000),
        ].join(",");
        "#,
    );
}

#[test]
fn simd_f64_binary_scale_overlap_detached_and_unaligned_u8() {
    check(
        "simd_overlap_detached_u8",
        r#"
        function addBin(dst, a, b) {
          const n = dst.length;
          for (let i = 0; i < n; i++) dst[i] = a[i] + b[i];
        }
        function subScale(dst, src, k) {
          const n = dst.length;
          for (let i = 0; i < n; i++) dst[i] = k - src[i];
        }
        function selfMulAdd(a, k) {
          const n = a.length;
          for (let i = 0; i < n; i++) a[i] = a[i] * k + a[i];
        }
        function sumU8(d) { let s = 0; for (let i = 0; i < d.length; i++) s += d[i]; return s; }
        function xorU8(d) { let x = 0; for (let i = 0; i < d.length; i++) x ^= d[i]; return x; }
        function sumI8(d) { let s = 0; for (let i = 0; i < d.length; i++) s += d[i]; return s; }
        function sumU8C(d) { let s = 0; for (let i = 0; i < d.length; i++) s += d[i]; return s; }

        const wa = new Float64Array(64), wb = new Float64Array(64), wc = new Float64Array(64);
        const wu8 = new Uint8Array(64), wi8 = new Int8Array(64), wuc = new Uint8ClampedArray(64);
        for (let i = 0; i < 64; i++) {
          wa[i] = i + 0.5; wb[i] = i * 0.25; wc[i] = 1.0;
          wu8[i] = i; wi8[i] = i - 32; wuc[i] = i * 3;
        }
        for (let r = 0; r < 600; r++) {
          addBin(wc, wa, wb);
          subScale(wc, wa, 10.5);
          selfMulAdd(wc, 0.5);
          sumU8(wu8); xorU8(wu8); sumI8(wi8); sumU8C(wuc);
        }
        const out = [];
        // Binary & Scale overlapping same-buffer views with non-zero byteOffsets (0, 8, 16, 24, 32).
        for (const off of [0, 1, 2, 3, 4]) {
          const buf = new ArrayBuffer(8 * 48);
          const full = new Float64Array(buf);
          for (let i = 0; i < full.length; i++) full[i] = i + 0.5;
          const v0 = new Float64Array(buf, 8, 32);
          const v1 = new Float64Array(buf, (1 + off) * 8, 32);
          const v2 = new Float64Array(buf, (1 + off * 2) * 8, 32);
          addBin(v1, v0, v2);
          addBin(v0, v2, v1);
          subScale(v1, v0, 100.0);
          subScale(v0, v1, -5.5);
          let s = 0;
          for (let i = 0; i < full.length; i++) s += full[i];
          out.push(s.toFixed(4));
        }
        // dst == src with NaN in each of the 4 SIMD lanes: must NOT double-update earlier lanes on fallback!
        for (let bad = 0; bad < 4; bad++) {
          const arr = new Float64Array([1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
          arr[bad] = NaN;
          arr[4 + bad] = Infinity;
          selfMulAdd(arr, 2.0);
          out.push(Array.from(arr, v => Number.isNaN(v) ? "NaN" : String(v)).join("/"));
        }
        // Unaligned byteOffset Uint8Array, negative Int8Array, Uint8ClampedArray.
        const raw = new ArrayBuffer(128);
        const bytes = new Uint8Array(raw);
        for (let i = 0; i < 128; i++) bytes[i] = (i * 53 + 19) & 255;
        for (const bo of [1, 3, 7, 15]) {
          const sub = new Uint8Array(raw, bo, 73);
          out.push(sumU8(sub) + ":" + xorU8(sub));
        }
        const negI8 = new Int8Array(40);
        for (let i = 0; i < 40; i++) negI8[i] = -128 + i * 5;
        const clamped = new Uint8ClampedArray(40);
        for (let i = 0; i < 40; i++) clamped[i] = i * 7;
        out.push(String(sumI8(negI8)), String(sumU8C(clamped)));

        // Detached ArrayBuffer (via transfer) passed to hot Float64Array & Uint8Array loops.
        const db1 = new ArrayBuffer(64);
        const df = new Float64Array(db1);
        df.fill(3.5);
        db1.transfer();
        addBin(df, df, df);
        out.push("df:" + df.length);

        const db2 = new ArrayBuffer(64);
        const du = new Uint8Array(db2);
        du.fill(7);
        db2.transfer();
        out.push("du:" + sumU8(du) + ":" + xorU8(du));
        out.join("|");
        "#,
    );
}

#[test]
fn mod_div_edges_dictionary_array_and_zero_trip_hoist() {
    check(
        "mod_div_dict_zero_trip",
        r#"
        function modWithDiv(a, d, n) {
          let s = 0;
          for (let i = 0; i < n; i++) s += (a[i] % d);
          return s;
        }
        function divEdge(x, y) { return x / y; }
        function modEdge(x, y) { return x % y; }
        // Hoist CheckArray(EMPTY) -> must NOT emit ArrayLength on Dictionary array with length >= 2^31!
        function dictArrayMod(a, k, n, ret) {
          let s = 0;
          for (let i = 0; i < n; i++) {
            if (ret) return k % 4;
            s += a[k];
          }
          return s;
        }
        // 0-trip and early-break loops with hoisted bounds/slices.
        function zeroTripSlice(v, base, limit) {
          let s = 0;
          for (let i = 0; i < limit; i++) s += v[base + i];
          return s;
        }
        function earlyBreakView(v, limit, cut) {
          let s = 0;
          for (let i = 0; i < limit; i++) {
            if (i >= cut) break;
            s += v[i];
          }
          return s;
        }
        const dense = [];
        for (let i = 0; i < 64; i++) dense.push(i + 1);
        const fv = new Float64Array(64);
        for (let i = 0; i < 64; i++) fv[i] = i + 0.5;
        for (let r = 0; r < 1200; r++) {
          modWithDiv(dense, 3, 64);
          divEdge(10, 2);
          modEdge(10, 3);
          dictArrayMod(dense, 1, 64, false);
          dictArrayMod(dense, 1, 64, true);
          zeroTripSlice(fv, 4, 48);
          earlyBreakView(fv, 48, 48);
        }
        const out = [];
        // INT32_MIN / -1, INT32_MIN % -1 (-0), -4 % 4 (-0), negative divisor, 0 divisor.
        const m1 = modEdge(-2147483648, -1);
        const m2 = modEdge(-4, 4);
        const m3 = modEdge(-7, 4);
        const m4 = modEdge(7, -4);
        const m5 = modEdge(-7, -4);
        out.push(
          String(divEdge(-2147483648, -1)),
          Object.is(m1, -0) ? "-0" : String(m1),
          Object.is(m2, -0) ? "-0" : String(m2),
          String(m3), String(m4), String(m5),
          String(modEdge(5, 0)),
          String(modWithDiv([0, 1, 2, 3, 4, 5, 6, 7], -3, 8)),
          String(modWithDiv([-5, -4, -3, -2, -1, 0, 1, 2], 4, 8)),
        );
        // Dictionary array with boxed-double length 0xFFFFFFFF and negative index k.
        const sparse = [];
        sparse.length = 0xFFFFFFFF;
        out.push(String(dictArrayMod(sparse, -1000000001, 10, true)));
        // 0-trip and early-break loops.
        out.push(
          String(zeroTripSlice(fv, -100, 0)),
          String(zeroTripSlice(fv, -100, -5)),
          String(zeroTripSlice(new Float64Array(0), 0, 0)),
          String(earlyBreakView(fv, 1000, 5)),
          String(dictArrayMod([], 0, 0, false)),
        );
        out.join(",");
        "#,
    );
}

#[test]
fn packed_double_promote_store_before_load_and_outer_int32_load() {
    check(
        "promote_and_outer_load",
        r#"
        // 1. Outer LoadElement(arr, idx, cell) with inner overwrite `a[idx] = x + (j % u)`.
        // Must NOT be miscompiled into `a[idx] += (j % u)` by `int32_elem_mod_sum`!
        function outerLoadOverwrite(a, idx, u, m, n) {
          for (let k = 0; k < m; k++) {
            const x = a[idx];
            for (let j = 0; j < n; j++) {
              a[idx] = x + (j % u);
            }
          }
          return a[idx];
        }
        // 2. Promoted PackedDouble `a[0] = a[0] + 1.5` (exercises `StorePackedDouble` + V8).
        function promoteDouble(a, n) {
          for (let i = 0; i < n; i++) a[0] = a[0] + 1.5;
          return a[0];
        }
        // 3. PackedDouble store BEFORE load in the same block (must NOT promote!).
        function storeBeforeLoad(a, n) {
          let prev = 1.5;
          let s = 0.0;
          for (let i = 0; i < n; i++) {
            a[0] = prev;
            const v = a[0];
            prev = v + 1.0;
            s += v;
          }
          return s + a[0];
        }
        // 4. Strip-mined loop header compare & constant used after exit_normal.
        function headerCmpExit(n) {
          let i = 0, ok = true;
          while (ok = (i < n)) { i = (i + 1) | 0; }
          return String(ok) + ":" + i;
        }
        function headerConstExit(n) {
          let i = 0, x = 0;
          while ((x = 42, i < n)) { i = (i + 1) | 0; }
          return x + i;
        }
        const a1 = [0], a2 = [0.5], a3 = [100.5];
        for (let r = 0; r < 600; r++) {
          a1[0] = 0; outerLoadOverwrite(a1, 0, 10, 2, 20);
          a2[0] = 0.5; promoteDouble(a2, 100);
          a3[0] = 100.5; storeBeforeLoad(a3, 20);
          headerCmpExit(50);
          headerConstExit(50);
        }
        const b1 = [0];
        const r1 = outerLoadOverwrite(b1, 0, 10, 1, 5);
        const b2 = [0.5];
        const r2 = promoteDouble(b2, 5000);
        const b2n = [NaN];
        const r2n = promoteDouble(b2n, 10);
        const b2z = [-0.0];
        const r2z = promoteDouble(b2z, 0);
        const b3 = [100.5];
        const r3 = storeBeforeLoad(b3, 10);
        [
          r1,
          r2,
          Number.isNaN(r2n) ? "NaN" : r2n,
          Object.is(r2z, -0) ? "-0" : r2z,
          r3,
          headerCmpExit(5000),
          headerCmpExit(0),
          headerConstExit(5000),
          headerConstExit(0),
        ].join(",");
        "#,
    );
}

#[test]
fn rewrite_slices_r8_and_gvn_unboxed_forward() {
    check(
        "slices_r8_and_gvn_forward",
        r#"
        // 1. `idx = base + i` used BOTH by `v[idx]` (ViewSlice) AND by `idx + 1`, `idx % 7`, `idx >>> 0`.
        function sliceWithExtraIdxUses(v, base, limit) {
          let s = 0;
          for (let i = 0; i < limit; i++) {
            const idx = base + i;
            s += v[idx] + (idx + 1) + (idx % 7) + (idx >>> 0);
          }
          return s;
        }
        // 2. Conditional typed-array view access sharing hoisted CheckSlice.
        function conditionalSlice(v, base, limit, flag) {
          let s = 0;
          for (let i = 0; i < limit; i++) {
            s += v[base + i];
            if (flag) {
              const o = v;
              s += o[base + i];
            }
          }
          return s;
        }
        // 3. Unboxed field store -> load -> CheckInt32/CheckNumber across CallAny & Step.
        function helper(x) { return x + 1; }
        class Pair {
          constructor(x, y) { this.x = x; this.y = y; }
        }
        function forwardAcrossCall(n) {
          let s = 0;
          for (let i = 0; i < n; i++) {
            const p = new Pair(i, i + 0.5);
            const a = p.x;
            const b = p.y;
            const c = helper(a);
            s += a + b + c + p.x;
          }
          return s;
        }
        const v = new Float64Array(128);
        for (let i = 0; i < 128; i++) v[i] = i * 0.5;
        for (let r = 0; r < 1200; r++) {
          sliceWithExtraIdxUses(v, 4, 64);
          conditionalSlice(v, 4, 64, (r & 1) === 0);
          forwardAcrossCall(32);
        }
        [
          sliceWithExtraIdxUses(v, 10, 64),
          conditionalSlice(v, 10, 64, true),
          conditionalSlice(v, 10, 64, false),
          forwardAcrossCall(50),
        ].join(",");
        "#,
    );
}

#[test]
fn self_recursion_context_rebind_arity_deopt_and_stack() {
    check(
        "self_recursion_soundness",
        r#"
        // 1. Recursive function with CreateFunctionContext (captured local) reading outer `let`.
        function testCapturedFnCtx() {
          let outer = 7;
          function rec(n) {
            let local = n * 100;
            const keep = () => local;
            if (n <= 0) return outer;
            return rec(n - 1) + (n === 1 ? keep() : 0);
          }
          for (let r = 0; r < 600; r++) rec(4);
          return rec(6);
        }
        // 2. Recursive function inside `try / catch` (PushContext CatchContext) reading outer `let`.
        function testCatchCtx() {
          let outer = 13;
          function rec(n) {
            try {
              throw n;
            } catch (e) {
              if (e <= 0) return outer;
              return rec(e - 1) + e;
            }
          }
          for (let r = 0; r < 600; r++) rec(4);
          return rec(6);
        }
        // 3. Two closures sharing the same FunctionInfo.
        function makeRec(base) {
          return function f(n, other) {
            if (n <= 0) return base;
            if (other) return other(n - 1, null) + 1;
            return f(n - 1, null) + 1;
          };
        }
        const f1 = makeRec(10);
        const f2 = makeRec(999);
        for (let r = 0; r < 600; r++) { f1(5, null); f2(5, null); }
        const twoClosures = f1(4, f2) + ":" + f2(4, f1);

        // 4. Reassigned recursive binding.
        let mut = function rec(n) {
          if (n <= 0) return 0;
          return 1 + mut(n - 1);
        };
        for (let r = 0; r < 600; r++) mut(6);
        const orig = mut;
        mut = function alt(n) { return 1000 + n; };
        const rebound = orig(5);

        // 5. Framed self-inlined fib: arity mismatch, `new`, deopt inside inline depth, stack trace, overflow.
        function smallRec(n, bonus) {
          if (n <= 1) return bonus === undefined ? n : n + bonus;
          return smallRec(n - 1, bonus) + smallRec(n - 2, bonus);
        }
        for (let r = 0; r < 600; r++) smallRec(7, 0);
        const arityMissing = smallRec(6);
        const arityExtra = smallRec(6, 1, 999);
        const deoptInside = smallRec(6, "x");
        const asNew = typeof new smallRec(1, 0);

        // Stack trace depth inside framed self-inlining.
        function stackRec(n) {
          if (n <= 0) {
            const st = new Error("boom").stack || "";
            return st.split("stackRec").length - 1;
          }
          return stackRec(n - 1);
        }
        for (let r = 0; r < 600; r++) stackRec(4);
        const stackCount = stackRec(5);

        // Deep recursion hits RangeError cleanly.
        function infRec(n) {
          if (n <= 0) return 0;
          return infRec(n - 1) + 1;
        }
        for (let r = 0; r < 600; r++) infRec(5);
        let overflowed = "no";
        try { infRec(1000000); } catch (e) { overflowed = e.name; }

        [
          testCapturedFnCtx(),
          testCatchCtx(),
          twoClosures,
          rebound,
          arityMissing,
          arityExtra,
          deoptInside,
          asNew,
          stackCount,
          overflowed,
        ].join("|");
        "#,
    );
}

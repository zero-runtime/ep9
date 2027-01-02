// Copyright (c) 2009 Thomas Robinson <280north.com>
// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/assert.js, lib/internal/assert/{assertion_error,myers_diff,utils}.js,
// lib/internal/errors/error_source.js and lib/internal/util/comparisons.js (v24.22.1).

//! `node:assert`, `node:assert/strict`, and deep comparisons (`K.mods["ep9:comparisons"]`), all in
//! Rust (`HostTable` classes, zero-frame `HostForm` short paths, and F2 `crate::flow` for async
//! `rejects` / `doesNotReject`).
//!
//! ```text
//!  require("node:assert") / require("node:assert/strict")
//!    make ─► Data (record Array, closure data of every function)
//!      AssertionError   class extends Error (error.rs + diff.rs)
//!      Assert           function_class + enumerable Assert.prototype methods (checks.rs, async_checks.rs)
//!      assert (ok)      constructible HostFn with ShortOk + 22 own enumerable exports
//!      assert.strict    constructible HostFn with ShortOk + strict aliases
//!  require("node:util").isDeepStrictEqual ─► K.mods["ep9:comparisons"] (compare.rs)
//!  failed assert.ok(expr) ─► StackFrame::source (or disk fallback) + UTF-16 scanner (source.rs)
//! ```
//!
//! `call_tracker.rs` is the deprecated `CallTracker`. Not here: `KeyObject` / `CryptoKey` comparisons (no
//! `KeyObject`/`CryptoKey` brand in ep9 yet).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod async_checks;
mod call_tracker;
mod checks;
mod compare;
mod diff;
mod error;
mod source;

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsArray, JsKey, JsObject, JsResult, Local};

use self::compare::Cmp;
pub(super) use self::compare::primordial_method;
pub(crate) use self::compare::{is_deep_strict_equal_direct, make_comparisons};
use super::{get, util};
use crate::keep;

/// The id of the strict form, made alongside `node:assert`.
const STRICT: &str = "node:assert/strict";

/// Slots of the per-realm `assert` record (`Data`), passed as closure data to every host function.
#[derive(Clone, Copy)]
#[repr(u64)]
pub(super) enum Item {
    Keep = 0,
    Cmp,
    AssertionError,
    AssertCtor,
    AssertProto,
    ComparisonProto,
    OkFn,
    StrictFn,
    FailFn,
    EqualFn,
    NotEqualFn,
    DeepEqualFn,
    NotDeepEqualFn,
    DeepStrictEqualFn,
    NotDeepStrictEqualFn,
    StrictEqualFn,
    NotStrictEqualFn,
    PartialDeepStrictEqualFn,
    MatchFn,
    DoesNotMatchFn,
    ThrowsFn,
    RejectsFn,
    DoesNotThrowFn,
    DoesNotRejectFn,
    IfErrorFn,
    KOptions,
    HasColors,
    Warned,
    Expressions,
    InspectOpts,
    RegExpExec,
    ErrorCtor,
    ErrorProto,
    AssertOptsModel,
    AssertStrictModel,
    AssertProtoEpoch,
    KeyAssertionError,
    KeyEqual,
    KeyDeepEqual,
    KeyNotEqual,
    KeyNotDeepEqual,
    KeyStrictEqual,
    KeyDeepStrictEqual,
    KeyNotStrictEqual,
    KeyNotDeepStrictEqual,
    KeyPrototype,
    /// The class, the function of the program for it, its private name and whether it warned.
    CallTrackerClass,
    CallTracker,
    CallTrackerId,
    CallTrackerWarned,
    Count,
}

/// Handle to the per-realm `assert` record (`JsArray`).
#[derive(Clone, Copy)]
pub(super) struct Data<'s>(Local<'s, JsArray>);

/// Slow fallback when `set_dense_item` returns false (e.g. engine human fast paths disabled).
#[cold]
#[inline(never)]
fn set_record_slow<'s>(cx: &mut Cx<'s>, rec: Local<'s, JsArray>, i: u64, v: Local<'s>) {
    let set = cx.set_index(rec, i, v, true);
    debug_assert!(set.is_ok(), "assert record has no place {i}");
}

/// Writes slot `i` of a private host record (`JsArray`). Kept out-of-line so cold init/cache
/// callers do not inline `set_dense_item` + fallback at dozens of sites.
#[inline(never)]
pub(super) fn set_record<'s>(cx: &mut Cx<'s>, rec: Local<'s, JsArray>, i: u64, v: Local<'s>) {
    if !cx.set_dense_item(rec, i, v) {
        set_record_slow(cx, rec, i, v);
    }
}

impl<'s> Data<'s> {
    pub(super) fn from_local(v: Local<'s>) -> Option<Data<'s>> {
        v.as_array().map(Data)
    }

    pub(super) fn of(cx: &Cx<'s>, args: &Args<'s>) -> Option<Data<'s>> {
        Self::from_local(cx.closure_data(args.callee()))
    }

    #[inline(always)]
    pub(super) fn get(self, cx: &Cx<'s>, item: Item) -> Local<'s> {
        cx.dense_element(self.0, item as u64)
            .unwrap_or(Local::undefined())
    }

    #[inline]
    pub(super) fn set(self, cx: &mut Cx<'s>, item: Item, v: impl Into<Local<'s>>) {
        set_record(cx, self.0, item as u64, v.into());
    }

    pub(super) fn keep(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        match self.get(cx, Item::Keep).as_object() {
            Some(k) => Ok(k),
            None => Err(cx.throw_type_error("ep9_rt: missing assert keep object")),
        }
    }

    pub(super) fn k_options(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsKey>> {
        match cx.as_key(self.get(cx, Item::KOptions)) {
            Some(k) => Ok(k),
            None => Err(cx.throw_type_error("ep9_rt: missing assert options symbol")),
        }
    }

    /// Lazily loads and caches the shared `Cmp` record from `K.mods["ep9:comparisons"]`.
    fn cmp(self, cx: &mut Cx<'s>) -> JsResult<Cmp<'s>> {
        if let Some(cmp) = Cmp::from_local(self.get(cx, Item::Cmp)) {
            return Ok(cmp);
        }
        let k = self.keep(cx)?;
        let comparisons = get(cx, k, util::COMPARISONS)?;
        let fn_val = cx.get_v(comparisons, "isDeepStrictEqual")?;
        let cmp_local = cx.closure_data(fn_val);
        if let Some(cmp) = Cmp::from_local(cmp_local) {
            self.set(cx, Item::Cmp, cmp.as_local());
            return Ok(cmp);
        }
        let cmp = compare::make_data(cx)?;
        self.set(cx, Item::Cmp, cmp.as_local());
        Ok(cmp)
    }

    /// Lazily creates the inspect options object used by `AssertionError`'s `inspectValue`.
    #[cold]
    #[inline(never)]
    pub(super) fn inspect_options(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        if let Some(o) = self.get(cx, Item::InspectOpts).as_object() {
            return Ok(o);
        }
        let o = cx.new_object_with_proto(Local::null());
        let props: [(&str, Local<'s>); 8] = [
            ("compact", Local::boolean(false)),
            ("customInspect", Local::boolean(false)),
            ("depth", Local::int32(1000)),
            ("maxArrayLength", Local::number(f64::INFINITY)),
            ("showHidden", Local::boolean(false)),
            ("showProxy", Local::boolean(false)),
            ("sorted", Local::boolean(true)),
            ("getters", Local::boolean(true)),
        ];
        for (name, val) in props {
            cx.create_data_property_or_throw(o, name, val)?;
        }
        self.set(cx, Item::InspectOpts, o);
        Ok(o)
    }

    /// `isError(e)`: `isNativeError(e) || FunctionPrototypeSymbolHasInstance(Error, e)`.
    pub(super) fn is_error(self, cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
        compare::is_error_with_proto(cx, self.get(cx, Item::ErrorProto).as_object(), v)
    }

    /// Lazily builds and caches the `new Assert()` default options & strict instance templates
    /// (zero extra work at `require('assert')` time).
    #[cold]
    #[inline(never)]
    pub(super) fn assert_templates(
        self,
        cx: &mut Cx<'s>,
    ) -> JsResult<Option<(Local<'s, JsObject>, Local<'s, JsObject>)>> {
        if let (Some(opts), Some(inst)) = (
            self.get(cx, Item::AssertOptsModel).as_object(),
            self.get(cx, Item::AssertStrictModel).as_object(),
        ) {
            return Ok(Some((opts, inst)));
        }
        let Some(assert_proto) = self.get(cx, Item::AssertProto).as_object() else {
            return Ok(None);
        };
        let opts = cx.new_object_with_proto(Local::null());
        cx.create_data_property_or_throw(opts, "strict", Local::boolean(true))?;
        cx.create_data_property_or_throw(opts, "skipPrototype", Local::boolean(false))?;

        let key_items: [(Item, &str); 10] = [
            (Item::KeyAssertionError, "AssertionError"),
            (Item::KeyEqual, "equal"),
            (Item::KeyDeepEqual, "deepEqual"),
            (Item::KeyNotEqual, "notEqual"),
            (Item::KeyNotDeepEqual, "notDeepEqual"),
            (Item::KeyStrictEqual, "strictEqual"),
            (Item::KeyDeepStrictEqual, "deepStrictEqual"),
            (Item::KeyNotStrictEqual, "notStrictEqual"),
            (Item::KeyNotDeepStrictEqual, "notDeepStrictEqual"),
            (Item::KeyPrototype, "prototype"),
        ];
        for (slot, name) in key_items {
            let k = cx.key(name);
            self.set(cx, slot, k);
        }
        let (Some(k_ae), Some(k_eq), Some(k_deq), Some(k_neq), Some(k_ndeq)) = (
            cx.as_key(self.get(cx, Item::KeyAssertionError)),
            cx.as_key(self.get(cx, Item::KeyEqual)),
            cx.as_key(self.get(cx, Item::KeyDeepEqual)),
            cx.as_key(self.get(cx, Item::KeyNotEqual)),
            cx.as_key(self.get(cx, Item::KeyNotDeepEqual)),
        ) else {
            return Ok(None);
        };
        let fields = [
            (k_ae, self.get(cx, Item::AssertionError)),
            (k_eq, self.get(cx, Item::StrictEqualFn)),
            (k_deq, self.get(cx, Item::DeepStrictEqualFn)),
            (k_neq, self.get(cx, Item::NotStrictEqualFn)),
            (k_ndeq, self.get(cx, Item::NotDeepStrictEqualFn)),
        ];
        let inst = cx.new_template(assert_proto, &fields);
        self.set(cx, Item::AssertOptsModel, opts);
        self.set(cx, Item::AssertStrictModel, inst);
        self.set(cx, Item::AssertProtoEpoch, Local::int32(-1));
        Ok(Some((opts, inst)))
    }
}

/// Helper table producing the constructible `ok` and `strict` export functions with `ShortOk`.
fn entry_fns_table(t: &mut HostTable) {
    t.file("node:assert");
    t.method("ok", 0, checks::ok_fn)
        .enumerable()
        .constructs()
        .short::<checks::ShortOk>(1);
    t.method("strict", 0, checks::strict_fn)
        .enumerable()
        .constructs()
        .short::<checks::ShortOk>(1);
}

/// Host table for `Assert` (`function_class` + enumerable prototype methods in Node's exact order).
#[cold]
#[inline(never)]
fn assert_class_table(t: &mut HostTable) {
    t.file("node:assert");
    t.function_class("Assert", 1, checks::assert_ctor);
    t.method("fail", 5, checks::fail_fn)
        .enumerable()
        .constructs();
    t.method("ok", 0, checks::proto_ok_fn)
        .enumerable()
        .constructs()
        .short::<checks::ShortOk>(1);
    t.method("equal", 3, checks::equal_fn)
        .enumerable()
        .constructs()
        .short::<checks::ShortEqual>(2);
    t.method("notEqual", 3, checks::not_equal_fn)
        .enumerable()
        .constructs();
    t.method("deepEqual", 3, checks::deep_equal_fn)
        .enumerable()
        .constructs();
    t.method("notDeepEqual", 3, checks::not_deep_equal_fn)
        .enumerable()
        .constructs();
    t.method("deepStrictEqual", 3, checks::deep_strict_equal_fn)
        .enumerable()
        .constructs();
    t.method("notDeepStrictEqual", 3, checks::not_deep_strict_equal_fn)
        .enumerable()
        .constructs();
    t.method("strictEqual", 3, checks::strict_equal_fn)
        .enumerable()
        .constructs()
        .short::<checks::ShortStrictEqual>(2);
    t.method("notStrictEqual", 3, checks::not_strict_equal_fn)
        .enumerable()
        .constructs()
        .short::<checks::ShortNotStrictEqual>(2);
    t.method(
        "partialDeepStrictEqual",
        3,
        checks::partial_deep_strict_equal_fn,
    )
    .enumerable()
    .constructs();
    t.method("throws", 1, checks::throws_fn)
        .enumerable()
        .constructs();
    t.method("rejects", 1, async_checks::rejects_fn)
        .enumerable();
    t.method("doesNotThrow", 1, checks::does_not_throw_fn)
        .enumerable()
        .constructs();
    t.method("doesNotReject", 1, async_checks::does_not_reject_fn)
        .enumerable();
    t.method("ifError", 1, checks::if_error_fn)
        .enumerable()
        .constructs()
        .short::<checks::ShortIfError>(1);
    t.method("match", 3, checks::match_fn)
        .enumerable()
        .constructs();
    t.method("doesNotMatch", 3, checks::does_not_match_fn)
        .enumerable()
        .constructs();
}

const ASSERT_EXPORTS: [(&str, Item); 22] = [
    ("AssertionError", Item::AssertionError),
    ("CallTracker", Item::CallTracker),
    ("ok", Item::OkFn),
    ("fail", Item::FailFn),
    ("equal", Item::EqualFn),
    ("notEqual", Item::NotEqualFn),
    ("deepEqual", Item::DeepEqualFn),
    ("notDeepEqual", Item::NotDeepEqualFn),
    ("deepStrictEqual", Item::DeepStrictEqualFn),
    ("notDeepStrictEqual", Item::NotDeepStrictEqualFn),
    ("strictEqual", Item::StrictEqualFn),
    ("notStrictEqual", Item::NotStrictEqualFn),
    ("partialDeepStrictEqual", Item::PartialDeepStrictEqualFn),
    ("match", Item::MatchFn),
    ("doesNotMatch", Item::DoesNotMatchFn),
    ("throws", Item::ThrowsFn),
    ("rejects", Item::RejectsFn),
    ("doesNotThrow", Item::DoesNotThrowFn),
    ("doesNotReject", Item::DoesNotRejectFn),
    ("ifError", Item::IfErrorFn),
    ("strict", Item::StrictFn),
    ("Assert", Item::AssertCtor),
];

const STRICT_EXPORTS: [(&str, Item); 22] = [
    ("AssertionError", Item::AssertionError),
    ("CallTracker", Item::CallTracker),
    ("ok", Item::OkFn),
    ("fail", Item::FailFn),
    ("equal", Item::StrictEqualFn),
    ("notEqual", Item::NotStrictEqualFn),
    ("deepEqual", Item::DeepStrictEqualFn),
    ("notDeepEqual", Item::NotDeepStrictEqualFn),
    ("deepStrictEqual", Item::DeepStrictEqualFn),
    ("notDeepStrictEqual", Item::NotDeepStrictEqualFn),
    ("strictEqual", Item::StrictEqualFn),
    ("notStrictEqual", Item::NotStrictEqualFn),
    ("partialDeepStrictEqual", Item::PartialDeepStrictEqualFn),
    ("match", Item::MatchFn),
    ("doesNotMatch", Item::DoesNotMatchFn),
    ("throws", Item::ThrowsFn),
    ("rejects", Item::RejectsFn),
    ("doesNotThrow", Item::DoesNotThrowFn),
    ("doesNotReject", Item::DoesNotRejectFn),
    ("ifError", Item::IfErrorFn),
    ("Assert", Item::AssertCtor),
    ("strict", Item::StrictFn),
];

/// Own enumerable exports of `node:assert` in Node's exact key order.
fn assert_exports_table(t: &mut HostTable) {
    for &(name, item) in &ASSERT_EXPORTS {
        t.item(name, item as u32).enumerable();
    }
}

/// Own enumerable exports of `node:assert/strict` in Node's exact key order.
fn strict_exports_table(t: &mut HostTable) {
    for &(name, item) in &STRICT_EXPORTS {
        t.item(name, item as u32).enumerable();
    }
}

/// Builds both `node:assert` and `node:assert/strict` in `K.mods`, returning the one requested.
#[cold]
#[inline(never)]
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, name: &str) -> JsResult<Local<'s>> {
    let rec = cx.new_record(&[Local::undefined(); Item::Count as usize]);
    let data = Data(rec);
    data.set(cx, Item::Keep, k);
    data.set(cx, Item::Warned, Local::boolean(false));

    let opt_desc = cx.new_string("options")?;
    let k_options = cx.new_symbol(opt_desc)?;
    data.set(cx, Item::KOptions, k_options);

    let error_ctor = cx.intrinsic(IntrinsicId::Error);
    let error_proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
    data.set(cx, Item::ErrorCtor, error_ctor);
    data.set(cx, Item::ErrorProto, error_proto);

    let regexp_exec = primordial_method(cx, IntrinsicId::RegExpPrototype, "exec", 1)?;
    data.set(cx, Item::RegExpExec, regexp_exec);

    // Initialize colors once (without eagerly loading `node:process` when unneeded).
    error::refresh_colors(cx, data)?;

    let error_fn = error_ctor.value().downcast();
    let assertion_error = cx.new_host_class(error::table, data.0, error_fn)?;
    data.set(cx, Item::AssertionError, assertion_error);

    call_tracker::make(cx, data)?;

    let comparison = cx.new_host_class(checks::comparison_table, data.0, None)?;
    let comparison_proto = cx.get(comparison, "prototype")?;
    data.set(cx, Item::ComparisonProto, comparison_proto);

    let assert_ctor = cx.new_host_class(assert_class_table, data.0, None)?;
    let assert_proto = cx.get(assert_ctor, "prototype")?;
    data.set(cx, Item::AssertCtor, assert_ctor);
    data.set(cx, Item::AssertProto, assert_proto);

    if let Some(proto_obj) = assert_proto.as_object() {
        let copy_items: [(Item, &str); 17] = [
            (Item::FailFn, "fail"),
            (Item::EqualFn, "equal"),
            (Item::NotEqualFn, "notEqual"),
            (Item::DeepEqualFn, "deepEqual"),
            (Item::NotDeepEqualFn, "notDeepEqual"),
            (Item::DeepStrictEqualFn, "deepStrictEqual"),
            (Item::NotDeepStrictEqualFn, "notDeepStrictEqual"),
            (Item::StrictEqualFn, "strictEqual"),
            (Item::NotStrictEqualFn, "notStrictEqual"),
            (Item::PartialDeepStrictEqualFn, "partialDeepStrictEqual"),
            (Item::MatchFn, "match"),
            (Item::DoesNotMatchFn, "doesNotMatch"),
            (Item::ThrowsFn, "throws"),
            (Item::RejectsFn, "rejects"),
            (Item::DoesNotThrowFn, "doesNotThrow"),
            (Item::DoesNotRejectFn, "doesNotReject"),
            (Item::IfErrorFn, "ifError"),
        ];
        for (slot, prop) in copy_items {
            let f = cx.get(proto_obj, prop)?;
            data.set(cx, slot, f);
        }
    }

    let holder = cx.new_object();
    cx.define_host_members(holder, entry_fns_table, data.0)?;
    let ok_val = cx.get(holder, "ok")?;
    let strict_val = cx.get(holder, "strict")?;
    data.set(cx, Item::OkFn, ok_val);
    data.set(cx, Item::StrictFn, strict_val);

    let (Some(ok_obj), Some(strict_obj)) = (ok_val.as_object(), strict_val.as_object()) else {
        return Err(cx.throw_type_error("ep9_rt: assert entry is not an object"));
    };
    // Materialize `prototype` before adding the 22 exports so own-key order matches Node.
    let _ = cx.get(ok_obj, "prototype")?;
    let _ = cx.get(strict_obj, "prototype")?;
    cx.define_host_members(ok_obj, assert_exports_table, data.0)?;
    cx.define_host_members(strict_obj, strict_exports_table, data.0)?;

    keep::mods_set(cx, k, "node:assert", ok_val)?;
    keep::mods_set(cx, k, STRICT, strict_val)?;
    Ok(if name == STRICT { strict_val } else { ok_val })
}

/// `innerOk(fn, args.length, ...args)`: the check of `t.assert.ok`, with `of` = a function of this module and `start`
/// = the function that the stack of an error begins below.
pub(super) fn ok_for<'s>(
    cx: &mut Cx<'s>,
    of: Local<'s>,
    start: Local<'s>,
    args: &Args<'s>,
) -> JsResult<Local<'s>> {
    match Data::from_local(cx.closure_data(of)) {
        Some(data) => checks::inner_ok(cx, data, start, args),
        None => Err(cx.throw_type_error("ep9_rt: missing assert state")),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use std::sync::{Arc, Mutex};

    use crate::options::{Entry, EntryKind, RuntimeOptions, Stdio};
    use crate::runtime::Runtime;

    fn run_eval(code: &str, fast_paths: bool) -> (u8, String) {
        let out: Arc<Mutex<Vec<u8>>> = Arc::default();
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_owned(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&out)),
            ..RuntimeOptions::default()
        };
        let status = std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(move || {
                let mut rt = Runtime::new(opts).expect("runtime");
                if !fast_paths {
                    let _ = rt.isolate().with_cx(|cx| {
                        // Preload `node:events` before disabling fast paths: `node:util` triggers
                        // `node:process` -> `node:events`, whose own `Data::put` asserts fast paths.
                        // `node:assert`, `node:assert/strict`, `node:util`, and `ep9:comparisons`
                        // remain completely cold.
                        let k = crate::keep::of_global(cx)?;
                        let _ = crate::node::get(cx, k, "node:events")?;
                        cx.set_human_fast_paths(false);
                        Ok(())
                    });
                }
                rt.run_main()
            })
            .expect("spawn")
            .join()
            .expect("join");
        let text = String::from_utf8(out.lock().expect("lock").clone()).expect("utf8");
        (status, text)
    }

    /// Cold imports of `node:assert`, `node:assert/strict`, and `node:util` plus deep comparison
    /// of distinct equivalent objects must work when engine human fast paths are disabled.
    #[test]
    fn cold_imports_and_compare_work_without_fast_paths() {
        let (status, text) = run_eval(
            "\
const assert = require('node:assert');\n\
const strict = require('node:assert/strict');\n\
const util = require('node:util');\n\
assert.deepStrictEqual({ a: 1, b: [2, 3] }, { a: 1, b: [2, 3] });\n\
strict.equal(1, 1);\n\
let errCode = '';\n\
try { assert.strictEqual(1, 2, 'custom'); } catch (e) { errCode = e.code; }\n\
let argCode = '';\n\
try { assert.throws(1); } catch (e) { argCode = e.code; }\n\
print(util.isDeepStrictEqual({ x: 1 }, { x: 1 }), util.isDeepStrictEqual({ x: 1 }, { x: 2 }), errCode, argCode);\n",
            false,
        );
        assert_eq!(status, 0, "{text}");
        assert_eq!(text, "true false ERR_ASSERTION ERR_INVALID_ARG_TYPE\n");
    }

    /// Setting a collection/buffer prototype method or getter to `undefined` before the first
    /// `require('node:assert')` must disable the fast path instead of matching `undefined == undefined`.
    #[test]
    fn undefined_proto_methods_before_load_disable_fast_path() {
        let cases = [
            (
                "const orig = Set.prototype.has;\n\
                 Set.prototype.has = undefined;\n\
                 let res = '';\n\
                 try {\n\
                   const assert = require('node:assert');\n\
                   try { assert.deepStrictEqual(new Set([1]), new Set([1])); res = 'NO_THROW'; }\n\
                   catch (e) { res = e.name; }\n\
                 } finally { Set.prototype.has = orig; }\n\
                 print(res);\n",
                "TypeError\n",
            ),
            (
                "const orig = Object.getOwnPropertyDescriptor(Set.prototype, 'size');\n\
                 Object.defineProperty(Set.prototype, 'size', { get: undefined, configurable: true });\n\
                 let res = 'PASS';\n\
                 try {\n\
                   const assert = require('node:assert');\n\
                   assert.deepStrictEqual(new Set([1, 2]), new Set([1]));\n\
                 } catch (e) { res = e.name; } finally { Object.defineProperty(Set.prototype, 'size', orig); }\n\
                 print(res);\n",
                "PASS\n",
            ),
            (
                "const orig = Map.prototype.get;\n\
                 Map.prototype.get = undefined;\n\
                 let res = '';\n\
                 try {\n\
                   const assert = require('node:assert');\n\
                   try { assert.deepStrictEqual(new Map([[1, 2]]), new Map([[1, 2]])); res = 'NO_THROW'; }\n\
                   catch (e) { res = e.name; }\n\
                 } finally { Map.prototype.get = orig; }\n\
                 print(res);\n",
                "TypeError\n",
            ),
            (
                "const orig = Object.getOwnPropertyDescriptor(DataView.prototype, 'byteLength');\n\
                 Object.defineProperty(DataView.prototype, 'byteLength', { get: undefined, configurable: true });\n\
                 let res = 'PASS';\n\
                 try {\n\
                   const assert = require('node:assert');\n\
                   assert.deepStrictEqual(new DataView(new ArrayBuffer(1)), new DataView(new ArrayBuffer(1)));\n\
                 } catch (e) { res = e.name; } finally { Object.defineProperty(DataView.prototype, 'byteLength', orig); }\n\
                 print(res);\n",
                "PASS\n",
            ),
        ];
        for (code, want) in cases {
            let (status, text) = run_eval(code, true);
            assert_eq!(status, 0, "{text}");
            assert_eq!(text, want);
        }
    }
}

//! The keep table `K` (lane L5 design 6.4; H40 Decision row 4): the JS values that live across
//! turns are in one JS object, and Rust holds only `u32` ids (rule G-2). `Global<T>` replaces it
//! at HH-1.
//!
//! ```text
//!  globalThis[Symbol.for("ep9.rt")] = K     not writable, not enumerable, not configurable
//!  %AsyncFromSyncIteratorPrototype%[@@unscopables] = K   the same; the first read of `of_global`:
//!                                           no name is hashed. No JS code gets this object
//!  %AsyncFromSyncIteratorPrototype%[@@search] = the private record ([`Own`]), an Array. It is no part
//!                                           of `K`: no JS code gets it
//!    K.timers                               the record of the timers and immediates, an Array: its
//!                                           table holds each one that waits (`node/timers.rs`). No
//!                                           number key: with one, each read of a name of K (K.ticks in
//!                                           each turn) looks for exotic keys first, 4% of a tick
//!    K.console                              `consoleState` of `node/process/console.rs`, which `console` asks
//!                                           before a write (set when `process` is made)
//!    K.cb     id ─► [callback, ...args]     steps of file operations
//!    K.ticks  [[fn, ...args], ...]          the nextTick list (process.nextTick is stage 3)
//!    K.main   the promise of a module entry
//!    K.cjs    file name ─► module object    the require cache (node's `require.cache`; stage 2)
//!    K.mainModule                           the module object of a CommonJS entry (`require.main`)
//!    K.mainExports                          the exports of a CommonJS entry that has no module object
//!                                           yet (`cjs::run_alone`)
//!    K.loader  a list                       what all module objects share (`module/class.rs`; made
//!                                           with the first one)
//!    K.serveMain  a host function           the default-export rule (serve.rs); only with
//!                                           `RuntimeOptions::port`
//!    K.json   JSON.parse at the bootstrap   the JSON loader of `require` (user code may change
//!                                           the global JSON later)
//!    K.req    a host function               the CommonJS loader of the `import` facade (cjs.rs)
//!    K.names  a host function               the same, with the values of the names of the file
//!    K.mods   name ─► module exports        the built-in modules made so far (stage 3; made at
//!                                           first use: `node/mod.rs`)
//!    K.hooks  { fatal, exit, beforeExit }   the process event hooks of `node/process.rs`
//!                                           (stage 3; set when `process` is made)
//! ```
//!
//! User code can reach `K` (debt KEEP-SYM) and write every slot of it, so each read here is a
//! read of untrusted data (rule G-9; H40 rule 9): a wrong type or a missing entry throws a
//! `TypeError`, never a panic (the lints below hold that). Only this file reads `K`.
//!
//! A value that Rust code needs to go on, and that a program must not be able to take away, is an item of
//! the private record ([`own`]), and not an entry of `K` or an export in `K.mods`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::Cell;

use ep9_vm::{
    Args, Cx, IntoKey, IntrinsicId, JsArray, JsFunction, JsKey, JsObject, JsResult, Local,
    PromiseState, PropertyDescriptor, WellKnownSymbol,
};

use crate::node::async_hooks::scope::{self, KeptScope};
use crate::node::shared;

/// The `Symbol.for` key of `K`.
const KEY: &str = "ep9.rt";

/// The most items of one `[fn, ...args]` entry (a longer one is a `RangeError`, so a forged
/// length cannot make Rust read 2^32 items).
const MAX_ENTRY: u64 = 1 << 16;

/// The most entries of one nextTick batch. A longer `K.ticks` is a `TypeError` (rule G-9): user
/// code can set `K.ticks.length = 2 ** 32 - 1` at low cost (a sparse array), and a copy of that
/// many entries into the scratch list would end the process with no JS error. A holey list is
/// not enough to stop it: a Proxy in the prototype chain can give an entry for each hole.
/// Stage 3 (`process.nextTick`) checks this bound against real programs.
const MAX_TICKS: u64 = 1 << 20;

/// The second place of `K`: an object that each realm has and that no JS code gets
/// (ECMA-262 27.1.6.2). Its key is a symbol and not a number: the object is a prototype, and one
/// prototype with a number key makes each array access of the isolate slower.
const HIDDEN: IntrinsicId = IntrinsicId::AsyncFromSyncIteratorPrototype;
const HIDDEN_KEY: WellKnownSymbol = WellKnownSymbol::UNSCOPABLES;

/// The key of the private record at that object.
const OWN_KEY: WellKnownSymbol = WellKnownSymbol::SEARCH;

/// An item of the private record: undefined until its module has put it there.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Own {
    /// The brand check of a URLSearchParams (`web/fetch/mod.rs` puts it there at the bootstrap).
    IsParams,
    /// The private names that mark a URL, a URLSearchParams and a URLPattern (`web/url.rs` puts them there
    /// at the bootstrap).
    UrlBrands,
    /// The function `fileURLToPath` of `node:url`, from the first load of that module on (`web/url.rs`).
    FileUrlToPath,
    /// The record behind the functions of the fetch classes (`web/fetch/class.rs`).
    Fetch,
    /// The record of `Ep9.serve` (`serve/ep9.rs`).
    Serve,
    /// Original `Array.prototype.join` captured at realm bootstrap (`node/module`).
    ArrayJoin,
    /// The main realm's global object, copied into `vm` contexts so cross-realm checks can inspect main-realm tables.
    MainGlobal,
}

const OWN: usize = Own::MainGlobal as usize + 1;

/// Makes `K` and defines it on the global object (bootstrap; no user code ran yet).
pub(crate) fn install<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    // (No prototype: a program can put each name of `K` on `Object.prototype`, and some come late.)
    let k = cx.new_object_with_proto(Local::null());
    let cb = cx.new_object_with_proto(Local::null());
    cx.create_data_property_or_throw(k, "cb", cb)?;
    let ticks = cx.new_array();
    cx.create_data_property_or_throw(k, "ticks", ticks)?;
    let cjs = cx.new_object_with_proto(Local::null());
    cx.create_data_property_or_throw(k, "cjs", cjs)?;
    let mods = cx.new_object_with_proto(Local::null());
    cx.create_data_property_or_throw(k, "mods", mods)?;
    let g = cx.global();
    let json = cx.get(g, "JSON")?;
    let parse = match json.as_object() {
        Some(j) => cx.get(j, "parse")?,
        None => Local::undefined(),
    };
    cx.create_data_property_or_throw(k, "json", parse)?;
    let key = cx.new_string(KEY)?;
    let sym = cx.symbol_for(key)?;
    let g = cx.global();
    let fixed = PropertyDescriptor::data(k.into(), false, false, false);
    cx.define_property_or_throw(g, sym, fixed)?;
    hide(cx, k)?;
    set_own(cx, Own::MainGlobal, g)?;
    Ok(k)
}

/// Puts `K` and a new private record at the hidden places of the current realm. A `node:vm` context has `K`
/// there only: the loader finds it, and no JS code does.
pub(crate) fn hide<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let arr_proto = cx.intrinsic(IntrinsicId::ArrayPrototype);
    let arr_join = cx.get(arr_proto, "join")?;
    let mut items = [Local::undefined(); OWN];
    if let Some(slot) = items.get_mut(Own::ArrayJoin as usize) {
        *slot = arr_join;
    }
    let own = cx.new_record(&items);
    for (key, v) in [(HIDDEN_KEY, k.into()), (OWN_KEY, own.into())] {
        let fixed = PropertyDescriptor::data(v, false, false, false);
        let hidden = cx.intrinsic(HIDDEN);
        let sym = cx.well_known_symbol(key);
        cx.define_property_or_throw(hidden, sym, fixed)?;
    }
    Ok(())
}

/// The main realm's global object (falls back to the current global in tests before `install`).
pub(crate) fn main_global<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    match own(cx, Own::MainGlobal)?.as_object() {
        Some(g) => Ok(g),
        None => Ok(cx.global()),
    }
}

/// True if `o` is the main realm's global object.
pub(crate) fn is_main_global<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    Ok(own(cx, Own::MainGlobal)?.is_same_bits(&o))
}

/// Runs `f` in the main realm (no switch when already in the main realm).
pub(crate) fn in_main_realm<'s, R>(
    cx: &mut Cx<'s>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<R>,
) -> JsResult<R> {
    let Some(main) = own(cx, Own::MainGlobal)?.as_object() else {
        return f(cx);
    };
    if cx.global().is_same_bits(&main) {
        f(cx)
    } else {
        cx.with_realm(main, f)
    }
}

/// Like `cx.runs_host(f, h)`, also matching host functions created in the main realm when called
/// from a `vm` context realm (such as `moveMessagePortToContext`).
pub(crate) fn runs_host_main<'s>(
    cx: &mut Cx<'s>,
    f: impl Into<Local<'s>>,
    h: ep9_vm::HostFn,
) -> JsResult<bool> {
    let f = f.into();
    if cx.runs_host(f, h) {
        return Ok(true);
    }
    let Some(main) = own(cx, Own::MainGlobal)?.as_object() else {
        return Ok(false);
    };
    if cx.global().is_same_bits(&main) {
        return Ok(false);
    }
    cx.with_realm(main, |cx| Ok(cx.runs_host(f, h)))
}

/// The private record of the current realm. No code of a program runs, and none can change what is there.
fn own_record<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsArray>> {
    let hidden = cx.intrinsic(HIDDEN);
    let sym = cx.well_known_symbol(OWN_KEY);
    // (the own property: a program can put this symbol on `Object.prototype`)
    let own = cx.get_own_property(hidden, sym)?.and_then(|d| d.value);
    match own.and_then(|own| own.as_array()) {
        Some(record) => Ok(record),
        None => type_error(cx, "the realm has no private record"),
    }
}

/// The item `item` of the private record.
pub(crate) fn own<'s>(cx: &mut Cx<'s>, item: Own) -> JsResult<Local<'s>> {
    let record = own_record(cx)?;
    let v = cx.dense_element(record, item as u64);
    Ok(v.unwrap_or(Local::undefined()))
}

/// Puts `v` into the item `item` of the private record.
pub(crate) fn set_own<'s>(cx: &mut Cx<'s>, item: Own, v: impl Into<Local<'s>>) -> JsResult<()> {
    let (record, v) = (own_record(cx)?, v.into());
    cx.create_data_property_index_or_throw(record, item as u64, v)
}

/// Is the current realm a `node:vm` context? Its global object has no `K`.
pub(crate) fn in_context(cx: &mut Cx<'_>) -> JsResult<bool> {
    let key = cx.new_string(KEY)?;
    let (sym, g) = (cx.symbol_for(key)?, cx.global());
    Ok(!cx.has_own_property(g, sym)?)
}

fn type_error<T>(cx: &mut Cx<'_>, what: &str) -> JsResult<T> {
    Err(cx.throw_type_error(&format!("ep9_rt keep table: {what}")))
}

/// `K` of the current realm (the loop: one read per turn): from its hidden place, else from the
/// global object.
pub(crate) fn of_global<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let hidden = cx.intrinsic(HIDDEN);
    let sym = cx.well_known_symbol(HIDDEN_KEY);
    if let Some(k) = cx.get(hidden, sym)?.as_object() {
        return Ok(k);
    }
    let key = cx.new_string(KEY)?;
    let sym = cx.symbol_for(key)?;
    let g = cx.global();
    match cx.get(g, sym)?.as_object() {
        Some(k) => Ok(k),
        None => type_error(cx, "globalThis[Symbol.for(\"ep9.rt\")] is not an object"),
    }
}

/// `K` from the closure data of the host function that runs (the timer globals).
pub(crate) fn of_callee<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsObject>> {
    match cx.closure_data(args.callee()).as_object() {
        Some(k) => Ok(k),
        None => type_error(cx, "the host function has no keep table"),
    }
}

/// `K.cb`, an object.
fn cb_table<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    match cx.get(k, "cb")?.as_object() {
        Some(cb) => Ok(cb),
        None => type_error(cx, "K.cb is not an object"),
    }
}

/// `K.ticks`, an array.
fn ticks<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s, JsArray>> {
    match cx.get(k, "ticks")?.as_array() {
        Some(t) => Ok(t),
        None => type_error(cx, "K.ticks is not an array"),
    }
}

/// The `length` of the array `a`.
fn length<'s>(cx: &mut Cx<'s>, a: Local<'s, JsArray>) -> JsResult<u64> {
    match cx.get(a, "length")?.as_number() {
        Some(n) if n >= 0.0 && n.is_finite() => Ok(n as u64),
        _ => type_error(cx, "an array length is not a number"),
    }
}

/// `K.cb[id] = entry` (a new step of a file operation), with the async context of now. `kind`: node's name of the
/// resource.
pub(crate) fn store<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: u32,
    kind: &str,
    entry: Local<'s, JsArray>,
) -> JsResult<()> {
    let entry = scope::wrap(cx, kind, entry)?;
    let cb = cb_table(cx, k)?;
    cx.set_index(cb, u64::from(id), entry, true)?;
    Ok(())
}

/// Calls `K.cb[id]`. With `release` (an operation that ends) the entry is deleted before the call.
pub(crate) fn call<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: u32,
    release: bool,
) -> JsResult<()> {
    let cb = cb_table(cx, k)?;
    let entry = cx.get_index(cb, u64::from(id))?;
    if release {
        cx.delete_index(cb, u64::from(id), false)?;
    }
    call_entry(cx, entry, "a K.cb entry")
}

/// Calls `K.cb[id]`, the entry `[step]` or `[step, id]` of a call of `node:fs`, as `step(id, true)`. The entry
/// stays (`node/fs/work.rs`, `last_calls`).
pub(crate) fn call_early<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, id: u32) -> JsResult<()> {
    let cb = cb_table(cx, k)?;
    let entry = cx.get_index(cb, u64::from(id))?;
    if let Some((kept, entry)) = scope::unwrap(cx, entry) {
        let rt = shared(cx)?;
        return scope::run_kept(cx, &rt, &kept, |cx| call_early_step(cx, entry));
    }
    call_early_step(cx, entry)
}

fn call_early_step<'s>(cx: &mut Cx<'s>, entry: Local<'s>) -> JsResult<()> {
    let Some(entry) = entry.as_array() else {
        return Ok(());
    };
    let step = cx.get_index(entry, 0)?;
    let kept = if length(cx, entry)? > 1 {
        cx.get_index(entry, 1)?
    } else {
        Local::undefined()
    };
    cx.call(step, Local::undefined(), &[kept, Local::boolean(true)])?;
    Ok(())
}

/// Calls the entry `[fn, ...args]` with `this` undefined, in the async context that it was made in
/// (`node/async_hooks/scope.rs`: the entry is in a record then, whose first item is no function). Its items go to a
/// scratch list first (reading them can run JS: a getter), then to the arguments of the call (no JS between).
#[inline]
fn call_entry<'s>(cx: &mut Cx<'s>, entry: Local<'s>, what: &str) -> JsResult<()> {
    match scope::unwrap(cx, entry) {
        None => call_plain(cx, entry, what),
        Some(kept) => call_kept(cx, entry, kept, what),
    }
}

/// [`call_entry`] of a record of `scope::wrap`.
#[inline(never)]
fn call_kept<'s>(
    cx: &mut Cx<'s>,
    entry: Local<'s>,
    (kept, own): (KeptScope<'s>, Local<'s>),
    what: &str,
) -> JsResult<()> {
    let rt = shared(cx)?;
    scope::run_kept(cx, &rt, &kept, |cx| {
        let called = call_plain(cx, own, what);
        scope::over(cx, entry);
        called
    })
}

fn call_plain<'s>(cx: &mut Cx<'s>, entry: Local<'s>, what: &str) -> JsResult<()> {
    let Some(arr) = entry.as_array() else {
        return type_error(cx, &format!("{what} is not an array [fn, ...args]"));
    };
    let n = length(cx, arr)?;
    if n == 0 {
        return type_error(cx, &format!("{what} is an empty array"));
    }
    if n > MAX_ENTRY {
        return Err(cx.throw_range_error(&format!(
            "ep9_rt keep table: {what} has more than {MAX_ENTRY} items"
        )));
    }
    let items = cx.scratch_list();
    for i in 0..n {
        let v = cx.get_index(arr, i)?;
        items.push(v);
    }
    let f = items.get(0);
    if !f.is_callable() {
        return type_error(cx, &format!("{what}[0] is not a function"));
    }
    let mut args = cx.args_builder();
    for i in 1..items.len() {
        args.push(cx, items.get(i))?;
    }
    cx.call_built(f, Local::undefined(), args)?;
    Ok(())
}

/// Runs one batch of the nextTick list: takes its entries, empties `K.ticks` in place (a
/// frozen list throws the `TypeError` of the length write), then calls each in order. False if
/// the list was empty. A tick that a tick pushes runs in the next batch, before any promise job.
/// A list longer than `MAX_TICKS` is a `TypeError` before any entry is read. If a tick throws,
/// the entries of the batch behind it go back to the front of the list (node keeps them queued:
/// an `uncaughtException` listener can let them run), then the throw goes on. `maybe`
/// (`Shared::ticks_maybe`) is false after an empty list.
pub(crate) fn run_ticks<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    maybe: &Cell<bool>,
) -> JsResult<bool> {
    let list = ticks(cx, k)?;
    let n = length(cx, list)?;
    if n == 0 {
        maybe.set(false);
        return Ok(false);
    }
    if n > MAX_TICKS {
        return type_error(cx, &format!("K.ticks has more than {MAX_TICKS} entries"));
    }
    let batch = cx.scratch_list();
    for i in 0..n {
        let v = cx.get_index(list, i)?;
        batch.push(v);
    }
    cx.set(list, "length", Local::int32(0), true)?;
    for i in 0..batch.len() {
        if let Err(t) = call_entry(cx, batch.get(i), "a K.ticks entry") {
            let at = cx.thrown_at();
            let e = cx.catch_exception(t)?;
            requeue(cx, k, &batch, i + 1)?;
            return Err(cx.throw_again(e, at));
        }
        if !cx.async_context().is_undefined() {
            // (`enterWith` in a tick that was made in no context)
            cx.swap_async_context(Local::undefined());
        }
    }
    Ok(true)
}

/// Puts the entries `from..` of `batch` back at the front of `K.ticks` (before the ticks that
/// the batch pushed).
fn requeue<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    batch: &ep9_vm::ScratchList<'s>,
    from: usize,
) -> JsResult<()> {
    let r = batch.len().saturating_sub(from) as u64;
    if r == 0 {
        return Ok(());
    }
    let list = ticks(cx, k)?;
    let m = length(cx, list)?;
    if m + r > MAX_TICKS {
        return type_error(cx, &format!("K.ticks has more than {MAX_TICKS} entries"));
    }
    for i in (0..m).rev() {
        let v = cx.get_index(list, i)?;
        cx.set_index(list, i + r, v, true)?;
    }
    for (at, i) in (0u64..).zip(from..batch.len()) {
        cx.set_index(list, at, batch.get(i), true)?;
    }
    Ok(())
}

/// True if the nextTick list has an entry.
pub(crate) fn ticks_pending<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<bool> {
    let list = ticks(cx, k)?;
    Ok(length(cx, list)? > 0)
}

/// `K.main = promise` (the module entry).
pub(crate) fn set_main<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    promise: Local<'s>,
) -> JsResult<()> {
    cx.set(k, "main", promise, true)?;
    Ok(())
}

/// True if `K.main` is a promise that is still pending (a top-level await that never settled).
/// False if there is no `K.main` (a script entry).
pub(crate) fn main_pending<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<bool> {
    let p = cx.get(k, "main")?;
    if p.is_undefined() {
        return Ok(false);
    }
    // A value that is not a promise is a TypeError of `promise_state`.
    Ok(cx.promise_state(p)? == PromiseState::Pending)
}

/// True if `p` is `K.main`.
pub(crate) fn is_main<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, p: Local<'s>) -> JsResult<bool> {
    Ok(cx.get(k, "main")?.is_same_bits(&p))
}

/// `K.cjs`, the require cache: an object.
fn cjs_table<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    match cx.get(k, "cjs")?.as_object() {
        Some(t) => Ok(t),
        None => type_error(cx, "K.cjs is not an object"),
    }
}

/// `K.cjs` as `require.cache` shows it.
pub(crate) fn cjs_cache<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    Ok(cjs_table(cx, k)?.into())
}

/// `K.cjs[name]`: the module object of the file `name`, or `None` (not loaded, or deleted from
/// `require.cache`). Any other value is a `TypeError`.
pub(crate) fn cjs_get<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    name: impl IntoKey<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let t = cjs_table(cx, k)?;
    let name = name.into_key(cx);
    let v = cx.get(t, name)?;
    if v.is_undefined() {
        return Ok(None);
    }
    match v.as_object() {
        Some(m) => Ok(Some(m)),
        None => {
            let name = cx.to_rust_string(name.value())?;
            type_error(
                cx,
                &format!("require.cache[{name:?}] is not a module object"),
            )
        }
    }
}

/// `K.cjs[name] = module`.
pub(crate) fn cjs_set<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    name: impl IntoKey<'s>,
    module: Local<'s, JsObject>,
) -> JsResult<()> {
    let t = cjs_table(cx, k)?;
    cx.set(t, name, module, true)?;
    Ok(())
}

/// `delete K.cjs[name]` (a module that threw: node loads it again on the next `require`).
pub(crate) fn cjs_delete<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, name: &str) -> JsResult<()> {
    let t = cjs_table(cx, k)?;
    cx.delete(t, name)?;
    Ok(())
}

/// `K.loader`, a list (`module/class.rs`), or `None` before the first module object.
pub(crate) fn loader<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let v = cx.get(k, "loader")?;
    match v.as_array() {
        Some(list) => Ok(Some(list)),
        None if v.is_undefined() => Ok(None),
        None => type_error(cx, "K.loader is not an array"),
    }
}

/// `K.loader = list`.
pub(crate) fn set_loader<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    list: Local<'s, JsArray>,
) -> JsResult<()> {
    cx.create_data_property_or_throw(k, "loader", list)
}

/// `K.mainModule`: the module object of a CommonJS entry, or undefined.
pub(crate) fn main_module<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    cx.get(k, "mainModule")
}

/// `K.mainModule = module` (turn 0 of a CommonJS entry).
pub(crate) fn set_main_module<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    module: Local<'s, JsObject>,
) -> JsResult<()> {
    cx.set(k, "mainModule", module, true)?;
    Ok(())
}

/// `K.mainExports`: the exports of an entry of `cjs::run_alone`.
pub(crate) fn main_exports<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    Ok(cx.get(k, "mainExports")?.as_object())
}

/// `K.mainExports = exports`.
pub(crate) fn set_main_exports<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    exports: Local<'s, JsObject>,
) -> JsResult<()> {
    cx.create_data_property_or_throw(k, "mainExports", exports)
}

/// `K.mainModule = v`: the main module as `node/module/` sets it (undefined for an ES module).
pub(crate) fn put_main_module<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    v: Local<'s>,
) -> JsResult<()> {
    cx.set(k, "mainModule", v, true)?;
    Ok(())
}

/// `K.serveMain = f` (the bootstrap of a runtime with the default-export rule).
pub(crate) fn set_serve_main<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    f: Local<'s, JsFunction>,
) -> JsResult<()> {
    cx.create_data_property_or_throw(k, "serveMain", f)?;
    Ok(())
}

/// `K.timers = r`: the record of the timers and immediates (the bootstrap).
pub(crate) fn set_timers<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    r: Local<'s, JsArray>,
) -> JsResult<()> {
    cx.create_data_property_or_throw(k, "timers", r)
}

/// `K.timers`: any value (`node/timers.rs` checks it).
pub(crate) fn timers<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    cx.get(k, "timers")
}

/// `K.console = f`: `consoleState` of `node/process/console.rs` (`process` is made). A name and no number, as
/// `K.timers`.
pub(crate) fn set_console_fn<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    f: Local<'s>,
) -> JsResult<()> {
    cx.create_data_property_or_throw(k, "console", f)
}

/// `K.console`, a function.
pub(crate) fn console_fn<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let f = cx.get(k, "console")?;
    if !f.is_callable() {
        return type_error(cx, "K.console is not a function");
    }
    Ok(f)
}

/// `K.json`, a function (`JSON.parse` of the bootstrap).
pub(crate) fn json_parse<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let f = cx.get(k, "json")?;
    if !f.is_callable() {
        return type_error(cx, "K.json is not a function");
    }
    Ok(f)
}

/// Appends `entry` (`[fn, ...args]`) to the nextTick list (`process.nextTick`), and sets `maybe`
/// (`Shared::ticks_maybe`). The only writer of the list outside [`run_ticks`].
pub(crate) fn push_tick<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    entry: Local<'s, JsArray>,
    maybe: &Cell<bool>,
) -> JsResult<()> {
    let entry = scope::wrap(cx, "TickObject", entry)?;
    maybe.set(true);
    let list = ticks(cx, k)?;
    let n = length(cx, list)?;
    if n >= MAX_TICKS {
        return type_error(cx, &format!("K.ticks has {MAX_TICKS} entries already"));
    }
    cx.set_index(list, n, entry, true)?;
    Ok(())
}

/// `K.mods`, the built-in modules made so far: an object.
fn mods_table<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    match cx.get(k, "mods")?.as_object() {
        Some(t) => Ok(t),
        None => type_error(cx, "K.mods is not an object"),
    }
}

/// `K.mods[name]`: the exports of the built-in module `name`, or `None` if it is not made yet.
/// Any value but undefined is the exports (a built-in module can export a function).
pub(crate) fn mods_get<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    name: &str,
) -> JsResult<Option<Local<'s>>> {
    let t = mods_table(cx, k)?;
    let v = cx.get(t, name)?;
    Ok((!v.is_undefined()).then_some(v))
}

/// [`mods_get`] with `mods`, the key of `K.mods`.
pub(crate) fn mods_get_by<'s>(
    cx: &mut Cx<'s>,
    (k, mods): (Local<'s, JsObject>, Local<'s, JsKey>),
    name: &str,
) -> JsResult<Local<'s>> {
    match cx.get(k, mods)?.as_object() {
        Some(t) => cx.get(t, name),
        None => type_error(cx, "K.mods is not an object"),
    }
}

/// `K.mods[name] = exports`.
pub(crate) fn mods_set<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    name: &str,
    exports: Local<'s>,
) -> JsResult<()> {
    let t = mods_table(cx, k)?;
    cx.set(t, name, exports, true)?;
    Ok(())
}

/// `K.hooks = hooks` (the process event hooks; `node/process.rs`).
pub(crate) fn set_hooks<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    hooks: Local<'s, JsObject>,
) -> JsResult<()> {
    cx.set(k, "hooks", hooks, true)?;
    Ok(())
}

/// `K.hooks[name]`: a function, or `None` while `process` is not made (no listener can exist
/// then). A value that is not a function is a `TypeError`.
pub(crate) fn hook<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    name: &str,
) -> JsResult<Option<Local<'s>>> {
    let hooks = cx.get(k, "hooks")?;
    if hooks.is_undefined() {
        return Ok(None);
    }
    let Some(h) = hooks.as_object() else {
        return type_error(cx, "K.hooks is not an object");
    };
    let f = cx.get(h, name)?;
    if !f.is_callable() {
        return type_error(cx, &format!("K.hooks.{name} is not a function"));
    }
    Ok(Some(f))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::panic, clippy::expect_used)]

    use ep9_vm::{IntrinsicId, JsResult, PropertyDescriptor};

    use super::{HIDDEN, HIDDEN_KEY, KEY, OWN, OWN_KEY, Own, hide, of_global, own, set_own};
    use crate::options::RuntimeOptions;
    use crate::runtime::Runtime;

    /// `K` is at its 2 places, and no write moves it. A realm with no `K` at the hidden place takes
    /// the one of its global object, and gives a TypeError with none there.
    #[test]
    fn the_places_of_k() {
        let mut rt = Runtime::new(RuntimeOptions::default()).expect("a runtime");
        let checks = |cx: &mut ep9_vm::Cx<'_>| -> JsResult<()> {
            let k = of_global(cx)?;
            let key = cx.new_string(KEY)?;
            let name = cx.symbol_for(key)?;
            let global = cx.global();
            assert!(cx.get(global, name)?.is_same_bits(&k));
            let hidden = cx.intrinsic(HIDDEN);
            let place = cx.well_known_symbol(HIDDEN_KEY);
            assert!(cx.get(hidden, place)?.is_same_bits(&k));
            let other = cx.new_object();
            assert!(!cx.set(hidden, place, other, false)?);
            assert!(!cx.delete(hidden, place)?);
            assert!(of_global(cx)?.is_same_bits(&k));

            // The private record: not in K, and no write moves it. Each realm that has K has one.
            assert!(own(cx, Own::Serve)?.is_undefined());
            set_own(cx, Own::Serve, other)?;
            assert!(own(cx, Own::Serve)?.is_same_bits(&other));
            assert!(own(cx, Own::Fetch)?.is_undefined());
            let place = cx.well_known_symbol(OWN_KEY);
            assert!(!cx.has_property(k, place)? && !cx.has_property(global, place)?);
            assert!(!cx.set(hidden, place, other, false)?);
            assert!(!cx.delete(hidden, place)?);
            assert!(own(cx, Own::Serve)?.is_same_bits(&other));
            let context = cx.create_realm()?;
            cx.with_realm(context, |cx| {
                // What a program puts on a prototype is no record.
                let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
                let forged = cx.new_record(&[other.into(); OWN]);
                assert!(cx.set(proto, place, forged, true)?);
                assert!(own(cx, Own::Serve).is_err_and(|t| cx.catch_exception(t).is_ok()));
                hide(cx, k)?;
                assert!(own(cx, Own::Serve)?.is_undefined());
                Ok(())
            })?;

            let realm = cx.create_realm()?;
            let none = cx.with_realm(realm, |cx| match of_global(cx) {
                Ok(_) => Ok(String::new()),
                Err(t) => {
                    let e = cx.catch_exception(t)?;
                    cx.to_rust_string(e)
                }
            })?;
            assert!(
                none.starts_with("TypeError: ep9_rt keep table: globalThis["),
                "{none}"
            );
            let at_global = PropertyDescriptor::data(other.into(), false, false, false);
            cx.define_property_or_throw(realm, name, at_global)?;
            let k = cx.with_realm(realm, |cx| of_global(cx))?;
            assert!(k.is_same_bits(&other));
            Ok(())
        };
        if let Err(e) = rt.isolate().with_cx(checks) {
            panic!("{}", e.message);
        }
    }
}

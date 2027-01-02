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
// Ported for ep9 from Node.js lib/timers.js and lib/internal/timers.js (v24.22.1).

//! The timer functions of node (the globals and `node:timers`) and the classes `Timeout` and
//! `Immediate`: node's `lib/timers.js` and `lib/internal/timers.js` in Rust.
//!
//! ```text
//!  setTimeout(f, ms, ...args) ─► a place p of the table T; the loop gets the timer SLOT | p
//!                               ─► a Timeout with node's fields and the private field #place = p; T[p] = it
//!  the loop: Task::Timer(SLOT | p) ─► run_timer: T[p]._onTimeout(...T[p]._timerArgs), this = the Timeout
//!                               ─► _repeat ? the loop gets it again : _destroyed = true, p is free
//!  R (the closure data of each function here, and K.timers) = [TimersList, a first Timeout, a first
//!      Immediate, T, K]; the 3 objects are made at the first timer of the program
//! ```
//!
//! - The objects are made here and not by a class in JS, because each timer makes one: a Timeout is one
//!   allocation with 14 values (`Cx::new_object_from` with the first Timeout), and a method is a host
//!   function.
//! - A program reads and writes the fields as in node (`_onTimeout`, `_repeat`, `_idleTimeout`), so each
//!   step reads them at the time when node reads them: [`Obj::get`] and [`Obj::set`] take the field at
//!   its place while the object has the form of the first one, else the property.
//! - What the loop knows of an object is only in `#place`: -1 while the object holds no place. A place is
//!   held from the start of a timer to the end of its last callback. No JS code gets the name, and as a
//!   program can put another object in the place of a first one, a place that was not given out is none.
//! - A Proxy of a timer, or an object that inherits from one, works as the timer (`Obj::owner`): in node
//!   all is in properties, which such an object passes on.
//! - The number of a timer (`+timeout`) is its async id (`async_hooks/scope.rs`) and is not the place.
//!   `clearTimeout(number)` finds only a timer whose number was read, as in node.
//!
//! Not as in node: a Timeout shows one TimersList for all lists (`_idlePrev`, `_idleNext`), an Immediate
//! does not show the next one, a setter for a field on
//! a prototype does not run when an object is made, the ticks and jobs of a timer that threw run before the
//! next timer, and a `refresh()` of the next due timer in a tick or a job counts (node took it already).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use ep9_vm::{
    Args, Cx, HostFn, JsArray, JsKey, JsObject, JsResult, Local, PropertyDescriptor, Throw,
    WellKnownSymbol,
};

use super::async_hooks::run_destroyed;
use super::async_hooks::scope::{self, KeptScope};
use super::{arg_type_error, get, inspect, shared};
use crate::keep;
use crate::loop_::SLOT;
use crate::state::Shared;

/// The largest delay (node `TIMEOUT_MAX`).
const TIMEOUT_MAX: f64 = 2_147_483_647.0;

/// The fields of a Timeout, in node's order; then `#place`.
mod tf {
    pub(super) const IDLE_TIMEOUT: usize = 0;
    pub(super) const IDLE_PREV: usize = 1;
    pub(super) const IDLE_NEXT: usize = 2;
    pub(super) const IDLE_START: usize = 3;
    pub(super) const ON_TIMEOUT: usize = 4;
    pub(super) const TIMER_ARGS: usize = 5;
    pub(super) const REPEAT: usize = 6;
    pub(super) const DESTROYED: usize = 7;
    pub(super) const REFED: usize = 8;
    pub(super) const HAS_PRIMITIVE: usize = 9;
    pub(super) const ASYNC_ID: usize = 10;
    pub(super) const TRIGGER_ID: usize = 11;
    pub(super) const FRAME: usize = 12;
}

/// The fields of an Immediate, in node's order; then `#place`.
mod im {
    pub(super) const ON_IMMEDIATE: usize = 2;
    pub(super) const ARGV: usize = 3;
    pub(super) const DESTROYED: usize = 4;
    pub(super) const REFED: usize = 5;
    pub(super) const ASYNC_ID: usize = 6;
    pub(super) const TRIGGER_ID: usize = 7;
    pub(super) const FRAME: usize = 8;
}

/// The parts of the record `R`; the keep table is the last one.
const PARTS: usize = 5;

/// More places than this go when the last one is free.
const KEEP: u32 = 1024;

/// What the timers of a runtime know outside JS (`Shared::timers`).
pub(crate) struct State {
    /// The free places of the table.
    free: RefCell<Vec<u32>>,
    /// The places given out so far.
    places: Cell<u32>,
    /// Per-place tag for F1 `node:timers/promises` entries (`0` = normal JS timer/immediate,
    /// `1` = promise resolving to `undefined`, `2` = `[promise, val(, place)]` entry).
    promise_kind: RefCell<Vec<u8>>,
    /// The timers whose number was read (node's `knownTimersById`): the number that was read, the place
    /// of the timer (`None`: it did not run at that time) and its number now, as `refresh()` can give
    /// it another one (0: `clearTimeout` got the number of a timer that did not run).
    known: RefCell<HashMap<u64, (Option<u32>, u64)>>,
    warned_negative: Cell<bool>,
    warned_nan: Cell<bool>,
}

/// Tag values in [`State::promise_kind`].
const PROMISE_NONE: u8 = 0;
const PROMISE_UNDEF: u8 = 1;
const PROMISE_ENTRY: u8 = 2;

impl Default for State {
    fn default() -> State {
        State {
            free: RefCell::default(),
            places: Cell::new(0),
            promise_kind: RefCell::default(),
            known: RefCell::default(),
            warned_negative: Cell::new(false),
            warned_nan: Cell::new(false),
        }
    }
}

impl State {
    fn take_place(&self) -> u32 {
        self.free.borrow_mut().pop().unwrap_or_else(|| {
            let place = self.places.get();
            self.places.set(place + 1);
            place
        })
    }

    /// The place was given out. All others are of a program that changed the record (H40 rule 9).
    fn given(&self, place: u32) -> bool {
        place < self.places.get()
    }

    fn set_promise_kind(&self, place: u32, kind: u8) {
        let idx = place as usize;
        let mut kinds = self.promise_kind.borrow_mut();
        if idx >= kinds.len() {
            kinds.resize(idx + 1, PROMISE_NONE);
        }
        if let Some(slot) = kinds.get_mut(idx) {
            *slot = kind;
        }
    }

    fn take_promise_kind(&self, place: u32) -> u8 {
        let mut kinds = self.promise_kind.borrow_mut();
        match kinds.get_mut(place as usize) {
            Some(slot) => std::mem::replace(slot, PROMISE_NONE),
            None => PROMISE_NONE,
        }
    }

    /// The place is free. True if all are free now and they were many: the lists with a place for each
    /// can go.
    fn free_place(&self, place: u32) -> bool {
        if let Some(slot) = self.promise_kind.borrow_mut().get_mut(place as usize) {
            *slot = PROMISE_NONE;
        }
        let mut free = self.free.borrow_mut();
        free.push(place);
        let all = self.places.get() > KEEP && free.len() as u64 == u64::from(self.places.get());
        if all {
            *free = Vec::new();
            self.places.set(0);
            self.promise_kind.borrow_mut().clear();
        }
        all
    }
}

/// The place is free: nothing in the loop waits with its id any more, a timer or an immediate (a program
/// can use an object of one class as one of the other). True: see [`State::free_place`].
fn release(rt: &Shared, place: u32) -> bool {
    rt.lp.clear_place(SLOT | place);
    let all = rt.timers.free_place(place);
    if all {
        rt.lp.drop_places();
    }
    all
}

/// The record `R`, read.
#[derive(Clone, Copy)]
struct Rec<'s> {
    list: Local<'s>,
    timeout: Local<'s, JsObject>,
    immediate: Local<'s, JsObject>,
    table: Local<'s, JsArray>,
}

fn broken<T>(cx: &mut Cx<'_>, what: &str) -> JsResult<T> {
    Err(cx.throw_type_error(&format!("ep9_rt keep table: {what}")))
}

impl<'s> Rec<'s> {
    /// The parts of `r`. The first call of a program makes the classes.
    fn read(cx: &mut Cx<'s>, r: Local<'s>) -> JsResult<Rec<'s>> {
        let Some(a) = r.as_array() else {
            return broken(cx, "the record of the timers is not an array");
        };
        let mut parts = [Local::undefined(); PARTS];
        Self::parts(cx, a, &mut parts)?;
        if parts[0].is_undefined() {
            make_classes(cx, a)?;
            Self::parts(cx, a, &mut parts)?;
        }
        let [list, timeout, immediate, table, _] = parts;
        if let (Some(timeout), Some(immediate), Some(table)) =
            (timeout.as_object(), immediate.as_object(), table.as_array())
        {
            return Ok(Rec {
                list,
                timeout,
                immediate,
                table,
            });
        }
        broken(cx, "the record of the timers has a wrong part")
    }

    #[inline]
    fn parts(
        cx: &mut Cx<'s>,
        a: Local<'s, JsArray>,
        parts: &mut [Local<'s>; PARTS],
    ) -> JsResult<()> {
        if cx.dense_items(a, 0, parts) != PARTS {
            for (i, part) in (0..).zip(parts) {
                *part = cx.get_index(a, i)?;
            }
        }
        Ok(())
    }

    /// The record of the host function that runs.
    #[inline]
    fn of_callee(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Rec<'s>> {
        let r = cx.closure_data(args.callee());
        Rec::read(cx, r)
    }

    fn as_timeout(&self, o: Local<'s, JsObject>) -> Obj<'s> {
        Obj {
            o,
            like: self.timeout,
            place_at: TIMEOUT.len(),
        }
    }

    fn as_immediate(&self, o: Local<'s, JsObject>) -> Obj<'s> {
        Obj {
            o,
            like: self.immediate,
            place_at: IMMEDIATE.len(),
        }
    }

    /// `T[place] = v`, as an own element (no setter of `Array.prototype` runs).
    fn set_held(&self, cx: &mut Cx<'s>, place: u32, v: Local<'s>) -> JsResult<()> {
        let place = u64::from(place);
        if cx.set_dense_item(self.table, place, v) {
            return Ok(());
        }
        cx.create_data_property_index_or_throw(self.table, place, v)
    }

    /// `T[place] = o`.
    fn hold(&self, cx: &mut Cx<'s>, place: u32, o: Local<'s, JsObject>) -> JsResult<()> {
        self.set_held(cx, place, o.into())
    }

    /// `T[place]`.
    fn held(&self, cx: &mut Cx<'s>, place: u32) -> JsResult<Option<Local<'s, JsObject>>> {
        let mut o = [Local::undefined()];
        if cx.dense_items(self.table, u64::from(place), &mut o) == 1 {
            return Ok(o[0].as_object());
        }
        Ok(cx.get_index(self.table, u64::from(place))?.as_object())
    }

    /// Ends the hold of `t` on its place, if it has one: it does not run any more.
    fn drop_place(&self, cx: &mut Cx<'s>, rt: &Shared, t: &Obj<'s>) -> JsResult<()> {
        let Some(place) = t.place(cx, rt) else {
            return Ok(());
        };
        t.set_place(cx, -1);
        self.free(cx, rt, place)
    }

    /// `t` is over, as a step of its timer threw: in node it is in no list then. The throw goes on.
    #[cold]
    fn over(&self, cx: &mut Cx<'s>, rt: &Shared, t: &Obj<'s>, throw: Throw) -> JsResult<()> {
        let at = cx.thrown_at();
        let e = cx.catch_exception(throw)?;
        self.drop_place(cx, rt, t)?;
        Err(cx.throw_again(e, at))
    }

    fn free(&self, cx: &mut Cx<'s>, rt: &Shared, place: u32) -> JsResult<()> {
        if release(rt, place) {
            cx.set(self.table, "length", Local::int32(0), true)?;
            return Ok(());
        }
        self.set_held(cx, place, Local::undefined())
    }
}

/// An object of one of the 2 classes (or another object that a program gives for one).
struct Obj<'s> {
    o: Local<'s, JsObject>,
    /// The first object of the class: the places of the fields and their keys.
    like: Local<'s, JsObject>,
    /// The index of the field `#place`.
    place_at: usize,
}

impl<'s> Obj<'s> {
    fn key(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<Local<'s, JsKey>> {
        match cx.field_key(self.like, i) {
            Some(k) => Ok(k),
            None => broken(cx, "the first object of a timer class was changed"),
        }
    }

    /// `o[field i]`.
    #[inline]
    fn get(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<Local<'s>> {
        if let Some(v) = cx.field_of(self.o, self.like, i) {
            return Ok(v);
        }
        let k = self.key(cx, i)?;
        cx.get(self.o, k)
    }

    /// The fields `at`, in this order.
    #[inline(always)]
    fn all<const N: usize>(&self, cx: &mut Cx<'s>, at: [usize; N]) -> JsResult<[Local<'s>; N]> {
        if let Some(all) = cx.fields_of(self.o, self.like, at) {
            return Ok(all);
        }
        let mut all = [Local::undefined(); N];
        for (v, i) in all.iter_mut().zip(at) {
            *v = self.get(cx, i)?;
        }
        Ok(all)
    }

    /// `o[field i]`, ToBoolean.
    #[inline]
    fn is(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<bool> {
        let v = self.get(cx, i)?;
        Ok(cx.to_boolean(v))
    }

    /// `o[field i] = v` (strict code).
    #[inline]
    fn set(&self, cx: &mut Cx<'s>, i: usize, v: impl Into<Local<'s>>) -> JsResult<()> {
        let v = v.into();
        if !cx.set_field_of(self.o, self.like, i, v) {
            let k = self.key(cx, i)?;
            cx.set(self.o, k, v, true)?;
        }
        Ok(())
    }

    /// [`Obj::set`] of each of `at`, in this order.
    #[inline]
    fn set_all<const N: usize>(
        &self,
        cx: &mut Cx<'s>,
        at: [(usize, Local<'s>); N],
    ) -> JsResult<()> {
        if !cx.set_fields_of(self.o, self.like, at) {
            for (i, v) in at {
                self.set(cx, i, v)?;
            }
        }
        Ok(())
    }

    /// The object with the field `#place` for `o`, and the field: `o`, or what is behind it.
    #[inline]
    fn owner(&self, cx: &mut Cx<'s>) -> Option<(Local<'s, JsObject>, Local<'s>)> {
        if let Some(place) = cx.field_of(self.o, self.like, self.place_at) {
            return Some((self.o, place));
        }
        let name = cx.field_key(self.like, self.place_at)?;
        match cx.private_get(self.o, name) {
            Some(place) => Some((self.o, place)),
            None => self.behind(cx, name),
        }
    }

    /// [`Obj::owner`] behind Proxies (a program can keep its timers in an object that wraps what it
    /// holds), then up the prototypes. No JS code runs, and the way ends: the target of a Proxy is older
    /// than the Proxy, and a Proxy among the prototypes is the end.
    #[cold]
    fn behind(
        &self,
        cx: &mut Cx<'s>,
        name: Local<'s, JsKey>,
    ) -> Option<(Local<'s, JsObject>, Local<'s>)> {
        let mut o = self.o;
        while let Some((target, _)) = cx.proxy_parts(o) {
            o = target.as_object()?;
        }
        loop {
            if let Some(place) = cx.private_get(o, name) {
                return Some((o, place));
            }
            o = cx.get_prototype_of(o).ok()?.as_object()?;
            if cx.is_proxy(o) {
                return None;
            }
        }
    }

    /// The place that `o` holds.
    #[inline]
    fn place(&self, cx: &mut Cx<'s>, rt: &Shared) -> Option<u32> {
        let (_, place) = self.owner(cx)?;
        let place = u32::try_from(place.as_int32()?).ok()?;
        rt.timers.given(place).then_some(place)
    }

    /// `o.#place = place`; false if `o` is no timer.
    #[inline]
    fn set_place(&self, cx: &mut Cx<'s>, place: i32) -> bool {
        let place = Local::int32(place);
        if cx.set_field_of(self.o, self.like, self.place_at, place) {
            return true;
        }
        match (cx.field_key(self.like, self.place_at), self.owner(cx)) {
            (Some(name), Some((o, _))) => cx.private_set(o, name, place),
            _ => false,
        }
    }

    /// The id that the loop has for `o`.
    fn id(&self, cx: &mut Cx<'s>, rt: &Shared) -> Option<u32> {
        self.place(cx, rt).map(|p| SLOT | p)
    }
}

// ---- the classes --------------------------------------------------------------------------------

/// The names of the fields of a Timeout and an Immediate; one with no `_` is the description of a
/// symbol.
const TIMEOUT: [&str; 13] = [
    "_idleTimeout",
    "_idlePrev",
    "_idleNext",
    "_idleStart",
    "_onTimeout",
    "_timerArgs",
    "_repeat",
    "_destroyed",
    "refed",
    "kHasPrimitive",
    "asyncId",
    "triggerId",
    "kAsyncContextFrame",
];
const IMMEDIATE: [&str; 9] = [
    "_idleNext",
    "_idlePrev",
    "_onImmediate",
    "_argv",
    "_destroyed",
    "refed",
    "asyncId",
    "triggerId",
    "kAsyncContextFrame",
];

/// The first object of a class: node's fields (the symbols of `symbols`), then `#place`, all
/// undefined.
fn first<'s>(
    cx: &mut Cx<'s>,
    proto: Local<'s, JsObject>,
    names: &[&str],
    symbols: &[(&str, Local<'s, JsKey>)],
    place: Local<'s, JsKey>,
) -> Local<'s, JsObject> {
    let mut fields = [(place, Local::undefined()); TIMEOUT.len() + 1];
    for (field, name) in fields.iter_mut().zip(names) {
        field.0 = match symbols.iter().find(|(n, _)| n == name) {
            Some((_, symbol)) => *symbol,
            None => cx.key(name),
        };
    }
    cx.new_template(proto, fields.get(..=names.len()).unwrap_or(&fields))
}

/// Fills the record `r`: the class TimersList with the one object that each Timeout shows, and a first
/// Timeout and Immediate.
#[cold]
fn make_classes<'s>(cx: &mut Cx<'s>, r: Local<'s, JsArray>) -> JsResult<()> {
    let place = cx.new_private_name("#place");
    let mut symbols = [("", place); 5];
    let names = [
        "refed",
        "kHasPrimitive",
        "asyncId",
        "triggerId",
        "kAsyncContextFrame",
    ];
    for (symbol, name) in symbols.iter_mut().zip(names) {
        let text = cx.new_string(name)?;
        let key = cx.new_symbol(text)?;
        *symbol = (name, key.into());
    }
    let method = |cx: &mut Cx<'s>,
                  proto: Local<'s, JsObject>,
                  key: Local<'s, JsKey>,
                  name: &str,
                  length: u32,
                  f: HostFn,
                  enumerable: bool| {
        let f = cx.new_builtin_closure(f, name, length, r);
        let d = PropertyDescriptor::data(f.into(), true, enumerable, true);
        cx.define_property_or_throw(proto, key, d)
    };
    let mut protos = [(); 3].map(|()| cx.new_object());
    let classes: [(&str, u32, HostFn); 3] = [
        ("TimersList", 2, new_timers_list),
        ("Timeout", 5, new_timeout_class),
        ("Immediate", 2, new_immediate_class),
    ];
    for (proto, (name, length, f)) in protos.iter_mut().zip(classes) {
        let class = cx.new_builtin_constructor(f, name, length, r, *proto);
        let d = PropertyDescriptor::data(class.into(), true, false, true);
        cx.define_property_or_throw(*proto, "constructor", d)?;
    }
    let [list_proto, timeout_proto, immediate_proto] = protos;
    let dispose = cx.well_known_symbol(WellKnownSymbol::DISPOSE).into();
    let to_primitive = cx.well_known_symbol(WellKnownSymbol::TO_PRIMITIVE).into();
    let custom = inspect::custom_key(cx)?;
    // (`close` and the 2 symbols are assigned in lib/timers.js: enumerable, with no name)
    let methods: [(Local<'s, JsObject>, &str, u32, HostFn); 7] = [
        (timeout_proto, "refresh", 0, refresh),
        (timeout_proto, "unref", 0, unref),
        (timeout_proto, "ref", 0, reference),
        (timeout_proto, "hasRef", 0, has_ref),
        (immediate_proto, "ref", 0, immediate_ref),
        (immediate_proto, "unref", 0, immediate_unref),
        (immediate_proto, "hasRef", 0, immediate_has_ref),
    ];
    for (proto, name, length, f) in methods {
        let key = cx.key(name);
        method(cx, proto, key, name, length, f, false)?;
    }
    let close_key = cx.key("close");
    method(cx, timeout_proto, close_key, "", 0, close, true)?;
    let shown = "[nodejs.util.inspect.custom]";
    method(
        cx,
        timeout_proto,
        custom,
        shown,
        2,
        inspect_one_level,
        false,
    )?;
    method(cx, list_proto, custom, shown, 2, inspect_one_level, false)?;
    method(cx, timeout_proto, dispose, "", 0, clear_this, true)?;
    method(
        cx,
        timeout_proto,
        to_primitive,
        "",
        0,
        number_of_timer,
        true,
    )?;
    method(
        cx,
        immediate_proto,
        dispose,
        "",
        0,
        clear_this_immediate,
        true,
    )?;

    let list = cx.new_object_with_proto(list_proto);
    for name in ["_idleNext", "_idlePrev"] {
        cx.create_data_property_or_throw(list, name, list)?;
    }
    let timeout = first(cx, timeout_proto, &TIMEOUT, &symbols, place);
    let immediate = first(cx, immediate_proto, &IMMEDIATE, &symbols, place);
    let parts: [(u64, Local<'s>); 3] =
        [(1, timeout.into()), (2, immediate.into()), (0, list.into())];
    for (i, part) in parts {
        cx.set_index(r, i, part, true)?;
    }
    Ok(())
}

/// Makes the record `R` (its classes come at the first timer) and puts it in the keep table.
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s, JsArray>> {
    let none = Local::undefined();
    // (empty: the store of a table that is made here stays behind when the table grows, and a word of
    // the start that is left on the native stack would keep it with its timers)
    let table = cx.new_record(&[]);
    let r = cx.new_record(&[none, none, none, table.into(), k.into()]);
    keep::set_timers(cx, k, r)?;
    Ok(r)
}

/// `K` from the record.
fn k_of_record<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsObject>> {
    let r = cx.closure_data(args.callee());
    let k = match r.as_array() {
        Some(r) => cx.get_index(r, PARTS as u64 - 1)?.as_object(),
        None => None,
    };
    match k {
        Some(k) => Ok(k),
        None => broken(cx, "the record of the timers has no keep table"),
    }
}

// ---- Timeout ------------------------------------------------------------------------------------

/// node's `ERR_INVALID_ARG_TYPE` text for a callback that is not a function.
pub(crate) fn not_a_function<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> Throw {
    arg_type_error(cx, "callback", "function", v)
}

/// A delay in whole ms for the loop, at least 1. A program can write any number into `_idleTimeout` and
/// `_repeat`: one above the largest delay (also `Infinity`) waits that long, and does not run at once.
fn whole_ms(ms: f64) -> u64 {
    match ms >= 1.0 {
        true => ms.min(TIMEOUT_MAX) as u64,
        false => 1,
    }
}

/// The delay of a new timer: `after *= 1`, then 1 for a number that is not from 1 to `TIMEOUT_MAX`
/// (with node's warnings).
#[inline]
fn delay<'s>(cx: &mut Cx<'s>, args: &Args<'s>, after: Local<'s>) -> JsResult<f64> {
    if after.is_undefined() {
        return Ok(1.0);
    }
    let n = match after.as_number() {
        Some(n) => n,
        None if cx.type_of(after) == "bigint" => {
            let text = "Cannot mix BigInt and other types, use explicit conversions";
            return Err(cx.throw_type_error(text));
        }
        None => cx.to_number(after)?,
    };
    if (1.0..=TIMEOUT_MAX).contains(&n) {
        return Ok(n);
    }
    warn(cx, args, n)?;
    Ok(1.0)
}

/// node's warnings for the delay `n`: one for each delay that is too large, one in all for a negative
/// number and for NaN, none from 0 to 1.
#[cold]
fn warn<'s>(cx: &mut Cx<'s>, args: &Args<'s>, n: f64) -> JsResult<()> {
    let k = k_of_record(cx, args)?;
    warn_with_k(cx, k, n)
}

#[cold]
fn warn_with_k<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, n: f64) -> JsResult<()> {
    let rt = shared(cx)?;
    let (what, name) = if n > TIMEOUT_MAX {
        (
            "does not fit into a 32-bit signed integer",
            "TimeoutOverflowWarning",
        )
    } else if n < 0.0 && !rt.timers.warned_negative.replace(true) {
        ("is a negative number", "TimeoutNegativeWarning")
    } else if n.is_nan() && !rt.timers.warned_nan.replace(true) {
        ("is not a number", "TimeoutNaNWarning")
    } else {
        return Ok(());
    };
    let process = get(cx, k, "node:process")?;
    let emit = cx.get_v(process, "emitWarning")?;
    let shown = cx.to_rust_string(Local::number(n))?;
    let text = cx.new_string(&format!("{shown} {what}.\nTimeout duration was set to 1."))?;
    let name = cx.new_string(name)?;
    cx.call(emit, process, &[text.into(), name.into()])?;
    Ok(())
}

/// Delay conversion for `node:timers/promises` (after `validateNumber` already checked `after`).
fn delay_from_k<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, after: Local<'s>) -> JsResult<f64> {
    if after.is_undefined() {
        return Ok(1.0);
    }
    let n = after.as_number().unwrap_or(f64::NAN);
    if (1.0..=TIMEOUT_MAX).contains(&n) {
        return Ok(n);
    }
    warn_with_k(cx, k, n)?;
    Ok(1.0)
}

/// Reads the timer-slot table `R[3]` directly without triggering `make_classes`.
#[inline]
fn table_of_k<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s, JsArray>> {
    let r = keep::timers(cx, k)?;
    let Some(a) = r.as_array() else {
        return broken(cx, "the record of the timers is not an array");
    };
    let v = match cx.dense_element(a, 3) {
        Some(v) => v,
        None => cx.get_index(a, 3)?,
    };
    match v.as_array() {
        Some(table) => Ok(table),
        None => broken(cx, "the table of the timers is not an array"),
    }
}

#[inline]
fn table_set_held<'s>(
    cx: &mut Cx<'s>,
    table: Local<'s, JsArray>,
    place: u32,
    v: Local<'s>,
) -> JsResult<()> {
    let place = u64::from(place);
    if cx.set_dense_item(table, place, v) {
        return Ok(());
    }
    cx.create_data_property_index_or_throw(table, place, v)
}

#[inline]
fn table_held<'s>(
    cx: &mut Cx<'s>,
    table: Local<'s, JsArray>,
    place: u32,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let mut o = [Local::undefined()];
    if cx.dense_items(table, u64::from(place), &mut o) == 1 {
        return Ok(o[0].as_object());
    }
    Ok(cx.get_index(table, u64::from(place))?.as_object())
}

#[inline]
fn free_table_place<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    table: Local<'s, JsArray>,
    place: u32,
) -> JsResult<()> {
    if release(rt, place) {
        cx.set(table, "length", Local::int32(0), true)?;
        return Ok(());
    }
    table_set_held(cx, table, place, Local::undefined())
}

#[inline]
fn entry_get<'s>(cx: &mut Cx<'s>, entry: Local<'s, JsArray>, i: u64) -> JsResult<Local<'s>> {
    match cx.dense_element(entry, i) {
        Some(v) => Ok(v),
        None => cx.get_index(entry, i),
    }
}

#[inline]
fn entry_set<'s>(cx: &mut Cx<'s>, entry: Local<'s, JsArray>, i: u64, v: Local<'s>) -> JsResult<()> {
    if cx.set_dense_item(entry, i, v) {
        return Ok(());
    }
    cx.create_data_property_index_or_throw(entry, i, v)
}

/// Schedules an F1 promise-backed immediate for `node:timers/promises` without allocating a JS
/// `Immediate` object. Returns the cancellation entry `[promise, val, place]` when `track_cancel`
/// is true.
pub(super) fn schedule_promise_immediate<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    promise: Local<'s, JsObject>,
    val: Local<'s>,
    refed: bool,
    track_cancel: bool,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let table = table_of_k(cx, k)?;
    let rt = shared(cx)?;
    let place = rt.timers.take_place();
    let (kind, held, entry_out): (u8, Local<'s>, Option<Local<'s, JsArray>>) = if track_cancel {
        let entry = cx.new_record(&[promise.into(), val, Local::int32(place as i32)]);
        (PROMISE_ENTRY, entry.into(), Some(entry))
    } else if val.is_undefined() {
        (PROMISE_UNDEF, promise.into(), None)
    } else {
        let entry = cx.new_record(&[promise.into(), val]);
        (PROMISE_ENTRY, entry.into(), None)
    };
    if let Err(t) = table_set_held(cx, table, place, held) {
        release(&rt, place);
        return Err(t);
    }
    rt.timers.set_promise_kind(place, kind);
    let id = SLOT | place;
    rt.lp.add_immediate(id);
    if !refed {
        rt.lp.set_immediate_ref(id, false);
    }
    Ok(entry_out)
}

/// Schedules an F1 promise-backed timeout for `node:timers/promises` without allocating a JS
/// `Timeout` object. Returns the cancellation entry `[promise, val, place]` when `track_cancel`
/// is true.
pub(super) fn schedule_promise_timeout<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    promise: Local<'s, JsObject>,
    val: Local<'s>,
    after: Local<'s>,
    refed: bool,
    track_cancel: bool,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let ms = delay_from_k(cx, k, after)?;
    let table = table_of_k(cx, k)?;
    let rt = shared(cx)?;
    let place = rt.timers.take_place();
    let (kind, held, entry_out): (u8, Local<'s>, Option<Local<'s, JsArray>>) = if track_cancel {
        let entry = cx.new_record(&[promise.into(), val, Local::int32(place as i32)]);
        (PROMISE_ENTRY, entry.into(), Some(entry))
    } else if val.is_undefined() {
        (PROMISE_UNDEF, promise.into(), None)
    } else {
        let entry = cx.new_record(&[promise.into(), val]);
        (PROMISE_ENTRY, entry.into(), None)
    };
    if let Err(t) = table_set_held(cx, table, place, held) {
        release(&rt, place);
        return Err(t);
    }
    rt.timers.set_promise_kind(place, kind);
    let id = SLOT | place;
    rt.lp.add_timer(id, whole_ms(ms), false);
    if !refed {
        rt.lp.set_timer_ref(id, false);
    }
    Ok(entry_out)
}

/// Cancels an F1 promise-backed timer/immediate if it has not yet fired or been cancelled.
pub(super) fn cancel_promise_entry<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    entry: Local<'s, JsArray>,
) -> JsResult<bool> {
    let raw = entry_get(cx, entry, 2)?;
    let Some(place) = raw.as_int32().and_then(|p| u32::try_from(p).ok()) else {
        return Ok(false);
    };
    entry_set(cx, entry, 2, Local::int32(-1))?;
    let table = table_of_k(cx, k)?;
    let rt = shared(cx)?;
    if !rt.timers.given(place) {
        return Ok(false);
    }
    rt.timers.take_promise_kind(place);
    free_table_place(cx, &rt, table, place)?;
    Ok(true)
}

/// Settles an F1 promise-backed timer or immediate when its loop turn runs.
#[inline]
fn run_promise_place<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    k: Local<'s, JsObject>,
    place: u32,
    kind: u8,
) -> JsResult<()> {
    let table = table_of_k(cx, k)?;
    let held = table_held(cx, table, place)?;
    free_table_place(cx, rt, table, place)?;
    let Some(o) = held else {
        return broken(cx, "no promise for a timer");
    };
    if kind == PROMISE_UNDEF {
        cx.fulfill_promise(o, Local::undefined());
        return Ok(());
    }
    let Some(entry) = o.as_array() else {
        return broken(cx, "the promise entry of a timer is not an array");
    };
    let promise = entry_get(cx, entry, 0)?;
    let val = entry_get(cx, entry, 1)?;
    if cx.array_length(entry).unwrap_or(0) >= 3 {
        entry_set(cx, entry, 2, Local::int32(-1))?;
    }
    let Some(promise_obj) = promise.as_object() else {
        return broken(cx, "the promise entry of a timer has no promise");
    };
    if val.is_undefined() {
        cx.fulfill_promise(promise_obj, Local::undefined());
        return Ok(());
    }
    cx.resolve_pending(promise_obj, val)
}

/// The arguments from `from` on as an Array, undefined if there are none.
#[inline]
fn rest<'s>(cx: &mut Cx<'s>, args: &Args<'s>, from: usize) -> JsResult<Local<'s>> {
    if args.len() <= from {
        return Ok(Local::undefined());
    }
    let tail = args.rest(from);
    let mut few = [Local::undefined(); 4];
    if let Some(few) = few.get_mut(..tail.len()) {
        for (slot, v) in few.iter_mut().zip(tail.iter()) {
            *slot = v;
        }
        return Ok(cx.create_array_from_list(few)?.into());
    }
    let a = cx.new_array();
    for (at, v) in (0..).zip(tail.iter()) {
        cx.create_data_property_index_or_throw(a, at, v)?;
    }
    Ok(a.into())
}

/// `new Timeout(callback, after, args, isRepeat, isRefed)`, with the fields that a list gives it.
struct New<'s> {
    callback: Local<'s>,
    after: f64,
    args: Local<'s>,
    repeat: bool,
    refed: Local<'s>,
    list: Local<'s>,
    start: Local<'s>,
    place: i32,
}

fn new_timeout<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    rec: &Rec<'s>,
    n: &New<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let after = Local::number(n.after);
    let ids = rt.hooks.next();
    let values = [
        after,
        n.list,
        n.list,
        n.start,
        n.callback,
        n.args,
        if n.repeat { after } else { Local::null() },
        Local::boolean(false),
        n.refed,
        Local::boolean(false),
        Local::number(ids.id),
        Local::number(ids.trigger),
        cx.async_context(),
        Local::int32(n.place),
    ];
    let Some(o) = cx.new_object_from(rec.timeout, &values) else {
        return broken(cx, "the first Timeout was changed");
    };
    scope::made(cx, rt, ids, "Timeout", o.into())?;
    Ok(o)
}

/// `setTimeout` and `setInterval`.
#[inline]
fn start<'s>(cx: &mut Cx<'s>, args: &Args<'s>, repeat: bool) -> JsResult<Local<'s>> {
    let callback = args.get(0);
    if !callback.is_callable() {
        return Err(not_a_function(cx, callback));
    }
    let after = delay(cx, args, args.get(1))?;
    let list = rest(cx, args, 2)?;
    let rec = Rec::of_callee(cx, args)?;
    let rt = shared(cx)?;
    let place = rt.timers.take_place();
    rt.lp.add_timer(SLOT | place, whole_ms(after), repeat);
    let new = New {
        callback,
        after,
        args: list,
        repeat,
        refed: Local::boolean(true),
        list: rec.list,
        start: Local::number(rt.lp.now() as f64),
        place: place as i32,
    };
    let made = match new_timeout(cx, &rt, &rec, &new) {
        Ok(o) => rec.hold(cx, place, o).map(|()| o.into()),
        Err(t) => Err(t),
    };
    if made.is_err() {
        release(&rt, place);
    }
    made
}

/// `setTimeout(callback, after, ...args)`.
pub(crate) fn set_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    start(cx, &args, false)
}

/// `setInterval(callback, repeat, ...args)`.
pub(crate) fn set_interval<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    start(cx, &args, true)
}

/// `new timeout.constructor(callback, after, args, isRepeat, isRefed)`: a timer that waits for
/// `refresh()`.
fn new_timeout_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = class_record(cx, &args, "Timeout")?;
    let after = delay(cx, &args, args.get(1))?;
    let rt = shared(cx)?;
    let new = New {
        callback: args.get(0),
        after,
        args: args.get(2),
        repeat: cx.to_boolean(args.get(3)),
        refed: args.get(4),
        list: Local::undefined(),
        start: Local::null(),
        place: -1,
    };
    let o = new_timeout(cx, &rt, &rec, &new)?;
    let t = rec.as_timeout(o);
    t.set(cx, tf::IDLE_PREV, o)?;
    t.set(cx, tf::IDLE_NEXT, o)?;
    of_class(cx, o, args.callee().into(), new_target)
}

/// The record for a constructor; a TypeError for a call with no `new`.
fn class_record<'s>(cx: &mut Cx<'s>, args: &Args<'s>, name: &str) -> JsResult<Rec<'s>> {
    if !args.is_construct_call() {
        let text = format!("Class constructor {name} cannot be invoked without 'new'");
        return Err(cx.throw_type_error(&text));
    }
    Rec::of_callee(cx, args)
}

/// The new object `o` of the class `class` for `new_target` (a subclass has another prototype).
fn of_class<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    class: Local<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if !new_target.is_same_bits(&class)
        && let Some(proto) = cx.get_v(new_target, "prototype")?.as_object()
    {
        cx.set_prototype_of(o, proto)?;
    }
    Ok(o.into())
}

/// Nobody can reach a use for it: the lists are the loop's.
fn new_timers_list<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(cx.throw_type_error("Illegal constructor"))
}

/// node's `insert(t, ms, start)`: the loop gets `t`. If `t` held no place, the one that it gets.
fn insert<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    rec: &Rec<'s>,
    t: &Obj<'s>,
    ms: f64,
    start: Option<u64>,
) -> JsResult<Option<u32>> {
    let (repeat, refed) = (t.is(cx, tf::REPEAT)?, t.is(cx, tf::REFED)?);
    let from = start.unwrap_or_else(|| rt.lp.update_now());
    let shown = Local::number(from as f64);
    if !cx.set_field_of(t.o, t.like, tf::IDLE_START, shown) {
        // (another form: a program can have made accessors of these, so each step of node is here, and
        // the loop gets `t` after them)
        t.set(cx, tf::IDLE_START, shown)?;
        t.get(cx, tf::IDLE_NEXT)?;
        t.get(cx, tf::IDLE_PREV)?;
    }
    let linked = match t.set(cx, tf::IDLE_NEXT, rec.list) {
        Ok(()) => t.set(cx, tf::IDLE_PREV, rec.list),
        no => no,
    };
    if let Err(e) = linked {
        rec.over(cx, rt, t, e)?;
    }
    let old = t.place(cx, rt);
    let place = old.unwrap_or_else(|| rt.timers.take_place());
    if old.is_none() && !t.set_place(cx, place as i32) {
        release(rt, place);
        return Err(cx.throw_type_error("this is not a Timeout"));
    }
    // (always: the callback gets the object that was started last, the timer or a Proxy of it)
    if let Err(e) = rec.hold(cx, place, t.o) {
        rec.over(cx, rt, t, e)?;
    }
    let id = SLOT | place;
    rt.lp.add_timer_at(id, from, whole_ms(ms), repeat);
    // (node: a clear in its own callback takes an interval out of the count of those that keep the
    // process alive, and running again does not put it back)
    if !refed || (old.is_none() && start.is_some()) {
        rt.lp.set_timer_ref(id, false);
    }
    Ok(old.is_none().then_some(place))
}

/// node's `delete knownTimersById[id]`, for a timer that ends.
fn forget_number<'s>(cx: &mut Cx<'s>, rt: &Shared, t: &Obj<'s>) -> JsResult<()> {
    if t.is(cx, tf::HAS_PRIMITIVE)?
        && let Some(n) = t.get(cx, tf::ASYNC_ID)?.as_number()
    {
        rt.timers.known.borrow_mut().remove(&(n as u64));
    }
    Ok(())
}

/// node's `cleanTimer`.
fn clean<'s>(cx: &mut Cx<'s>, t: &Obj<'s>) -> JsResult<()> {
    let none = Local::undefined();
    t.set_all(cx, [(tf::ON_TIMEOUT, none), (tf::TIMER_ARGS, none)])
}

/// `clearTimeout(o)` for an object: nothing if its `_onTimeout` is falsy.
fn clear<'s>(cx: &mut Cx<'s>, rec: &Rec<'s>, o: Local<'s, JsObject>) -> JsResult<()> {
    let t = rec.as_timeout(o);
    if t.is(cx, tf::ON_TIMEOUT)? {
        unenroll(cx, rec, &t)?;
    }
    Ok(())
}

/// `t._onTimeout = null; unenroll(t)` of node: the timer `t` ends.
fn unenroll<'s>(cx: &mut Cx<'s>, rec: &Rec<'s>, t: &Obj<'s>) -> JsResult<()> {
    t.set(cx, tf::ON_TIMEOUT, Local::null())?;
    if t.is(cx, tf::DESTROYED)? {
        return clean(cx, t);
    }
    let in_list = !t.get(cx, tf::IDLE_NEXT)?.is_null() || !t.get(cx, tf::IDLE_PREV)?.is_null();
    t.set(cx, tf::DESTROYED, Local::boolean(true))?;
    let rt = shared(cx)?;
    forget_number(cx, &rt, t)?;
    let id = t.get(cx, tf::ASYNC_ID)?.as_number().unwrap_or(0.0);
    scope::gone(cx, &rt, id);
    rec.drop_place(cx, &rt, t)?;
    if in_list {
        t.set(cx, tf::IDLE_NEXT, Local::null())?;
        t.set(cx, tf::IDLE_PREV, Local::null())?;
        clean(cx, t)?;
    }
    // If refresh() is called later, the timer does not start again.
    t.set(cx, tf::IDLE_TIMEOUT, Local::int32(-1))
}

/// The timer that a number or a text names: one whose number was read.
fn by_number<'s>(
    cx: &mut Cx<'s>,
    rec: &Rec<'s>,
    v: Local<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let rt = shared(cx)?;
    if rt.timers.known.borrow().is_empty() {
        return Ok(None);
    }
    let n = match (v.as_number(), v.as_string()) {
        (Some(n), _) => n,
        (_, Some(s)) => {
            // (the key of node's object: only the usual form of the number)
            let s = cx.to_rust_string(s)?;
            match s.parse::<u64>() {
                Ok(n) if n.to_string() == s => n as f64,
                _ => return Ok(None),
            }
        }
        _ => return Ok(None),
    };
    let whole = n as u64;
    let known = rt.timers.known.borrow().get(&whole).copied();
    let Some((place, number)) = known.filter(|_| whole as f64 == n) else {
        return Ok(None);
    };
    let Some(place) = place else {
        // (its timer ended before the number was read: node clears it too, so `refresh` finds a 0 here)
        rt.timers.known.borrow_mut().insert(whole, (None, 0));
        return Ok(None);
    };
    // (the place can have another timer by now)
    let Some(o) = rec.held(cx, place)? else {
        return Ok(None);
    };
    let now = rec.as_timeout(o).get(cx, tf::ASYNC_ID)?.as_number();
    Ok((now == Some(number as f64)).then_some(o))
}

/// `clearTimeout(timer)` and `clearInterval(timer)`: an object, or the number of a timer (also as a
/// text). Any other value is no timer: nothing happens.
pub(crate) fn clear_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = args.get(0);
    if v.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    let rec = Rec::of_callee(cx, &args)?;
    if let Some(o) = v.as_object() {
        clear(cx, &rec, o)?;
    } else if let Some(o) = by_number(cx, &rec, v)? {
        // (node: with no look at `_onTimeout`)
        unenroll(cx, &rec, &rec.as_timeout(o))?;
    }
    Ok(Local::undefined())
}

/// The receiver of a method.
fn receiver<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    match this.as_object() {
        Some(o) => Ok(o),
        None => Err(cx.throw_type_error("this is not a timer")),
    }
}

/// `timeout.close()`.
fn close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    clear_this(cx, this, args, _nt)?;
    Ok(this)
}

/// `timeout[Symbol.dispose]()`.
fn clear_this<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = Rec::of_callee(cx, &args)?;
    let o = receiver(cx, this)?;
    clear(cx, &rec, o)?;
    Ok(Local::undefined())
}

/// `timeout.refresh()`: starts the timer again from now, also after it ran.
fn refresh<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = Rec::of_callee(cx, &args)?;
    let t = rec.as_timeout(receiver(cx, this)?);
    if t.is(cx, tf::HAS_PRIMITIVE)?
        && let Some(n) = t.get(cx, tf::ASYNC_ID)?.as_number()
        && shared(cx)?.timers.known.borrow().get(&(n as u64)) == Some(&(None, 0))
    {
        // `clearTimeout(number)` came after the end of the timer: it waits again, but calls nothing.
        clean(cx, &t)?;
    }
    let ms = t.get(cx, tf::IDLE_TIMEOUT)?;
    if ms.is_undefined() {
        return Ok(this);
    }
    let ms = cx.to_number(ms)?;
    if ms < 0.0 {
        return Ok(this);
    }
    let rt = shared(cx)?;
    let place = insert(cx, &rt, &rec, &t, ms, None)?;
    let read = t.get(cx, tf::ASYNC_ID)?;
    let mut number = read;
    if t.is(cx, tf::DESTROYED)? || !cx.to_boolean(read) {
        t.set(cx, tf::DESTROYED, Local::boolean(false))?;
        let ids = rt.hooks.next();
        number = Local::number(ids.id);
        t.set(cx, tf::ASYNC_ID, number)?;
        t.set(cx, tf::TRIGGER_ID, Local::number(ids.trigger))?;
        t.set(cx, tf::FRAME, cx.async_context())?;
        scope::made(cx, &rt, ids, "Timeout", t.o.into())?;
    }
    // A number that was read while the timer did not run names it still.
    if place.is_some()
        && t.is(cx, tf::HAS_PRIMITIVE)?
        && let (Some(read), Some(now)) = (read.as_number(), number.as_number())
        && let Some(known) = rt.timers.known.borrow_mut().get_mut(&(read as u64))
    {
        *known = (place, now as u64);
    }
    Ok(this)
}

/// Sets whether the timer `this` keeps the loop alive.
fn set_ref<'s>(cx: &mut Cx<'s>, rec: &Rec<'s>, this: Local<'s>, refed: bool) -> JsResult<()> {
    let t = rec.as_timeout(receiver(cx, this)?);
    if t.is(cx, tf::REFED)? != refed {
        t.set(cx, tf::REFED, Local::boolean(refed))?;
        let rt = shared(cx)?;
        if let Some(id) = t.id(cx, &rt)
            && !t.is(cx, tf::DESTROYED)?
        {
            rt.lp.set_timer_ref(id, refed);
        }
    }
    Ok(())
}

/// `timeout.ref()` or `timeout.unref()` for runtime helpers (e.g. `lib/timers_interval.ts`),
/// whatever a program did to the prototype.
pub(super) fn set_ref_from<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    timeout: Local<'s>,
    refed: bool,
) -> JsResult<()> {
    let r = keep::timers(cx, k)?;
    let rec = Rec::read(cx, r)?;
    set_ref(cx, &rec, timeout, refed)
}

/// `timeout.unref()`.
fn unref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = Rec::of_callee(cx, &args)?;
    set_ref(cx, &rec, this, false)?;
    Ok(this)
}

/// `timeout.ref()`.
fn reference<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = Rec::of_callee(cx, &args)?;
    set_ref(cx, &rec, this, true)?;
    Ok(this)
}

/// `timeout.hasRef()`.
fn has_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = Rec::of_callee(cx, &args)?;
    rec.as_timeout(receiver(cx, this)?).get(cx, tf::REFED)
}

/// `timeout[Symbol.toPrimitive]()`: the number of the timer; from now on `clearTimeout` takes it.
fn number_of_timer<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = Rec::of_callee(cx, &args)?;
    let t = rec.as_timeout(receiver(cx, this)?);
    let number = t.get(cx, tf::ASYNC_ID)?;
    if !t.is(cx, tf::HAS_PRIMITIVE)? {
        t.set(cx, tf::HAS_PRIMITIVE, Local::boolean(true))?;
        if let Some(n) = number.as_number() {
            let (rt, n) = (shared(cx)?, n as u64);
            let place = t.place(cx, &rt);
            rt.timers.known.borrow_mut().insert(n, (place, n));
        }
    }
    Ok(number)
}

/// `[util.inspect.custom](_, options)`: one level, with no custom inspection.
fn inspect_one_level<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let undefined = Local::undefined();
    let mut o = inspect::Options::from_call(cx, args.len(), args.get(1), undefined, undefined)?;
    o.one_level();
    let text = inspect::inspect_with(cx, this, &o)?;
    Ok(cx.new_string(&text)?.into())
}

/// Calls `f` with the receiver `this` and the items of `args` (undefined: none).
fn call_with<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    this: Local<'s, JsObject>,
    args: Local<'s>,
    what: &str,
) -> JsResult<()> {
    if !f.is_callable() {
        return Err(cx.throw_type_error(&format!("{what} is not a function")));
    }
    if args.is_undefined() {
        cx.call(f, this, &[])?;
        return Ok(());
    }
    // (reading a list that a program put there can run code)
    let list = cx.create_list_from_array_like(args)?;
    cx.call_built(f, this, list)?;
    Ok(())
}

/// Runs `after`, also if the call before it threw (`finally`): then its throw goes on.
fn finally<'s>(
    cx: &mut Cx<'s>,
    called: JsResult<()>,
    after: impl FnOnce(&mut Cx<'s>) -> JsResult<()>,
) -> JsResult<()> {
    let Err(t) = called else {
        return after(cx);
    };
    let at = cx.thrown_at();
    let e = cx.catch_exception(t)?;
    after(cx)?;
    Err(cx.throw_again(e, at))
}

/// The timer `id` is due (the first part of its turn: the ticks and jobs run after it): node's
/// `listOnTimeout` for one timer.
pub(crate) fn run_timer<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, id: u32) -> JsResult<()> {
    let rt = shared(cx)?;
    let place = id & !SLOT;
    let kind = rt.timers.take_promise_kind(place);
    if kind != PROMISE_NONE {
        return run_promise_place(cx, &rt, k, place, kind);
    }
    let r = keep::timers(cx, k)?;
    let rec = Rec::read(cx, r)?;
    let Some(o) = rec.held(cx, place)? else {
        release(&rt, place);
        return broken(cx, "no object for a timer");
    };
    let t = rec.as_timeout(o);
    match run_steps(cx, &rt, &rec, &t) {
        Err(e) if !rt.lp.timer_waits(id) => rec.over(cx, &rt, &t, e),
        ran => ran,
    }
}

/// The steps of [`run_timer`] for the timer `t`.
fn run_steps<'s>(cx: &mut Cx<'s>, rt: &Shared, rec: &Rec<'s>, t: &Obj<'s>) -> JsResult<()> {
    let start = rt.lp.now();
    t.set(cx, tf::IDLE_NEXT, Local::null())?;
    t.set(cx, tf::IDLE_PREV, Local::null())?;
    let f = t.get(cx, tf::ON_TIMEOUT)?;
    if !cx.to_boolean(f) {
        // A program set `_onTimeout` to null: the old way to stop a timer.
        rec.drop_place(cx, rt, t)?;
        if !t.is(cx, tf::DESTROYED)? {
            t.set(cx, tf::DESTROYED, Local::boolean(true))?;
            clean(cx, t)?;
            forget_number(cx, rt, t)?;
            let id = t.get(cx, tf::ASYNC_ID)?.as_number().unwrap_or(0.0);
            scope::gone(cx, rt, id);
        }
        return Ok(());
    }
    let args = t.get(cx, tf::TIMER_ARGS)?;
    let kept = t.all(cx, [tf::FRAME, tf::ASYNC_ID, tf::TRIGGER_ID])?;
    let [frame, id, trigger] = kept;
    let kept = KeptScope::new(frame, id, trigger, t.o.into());
    let id = kept.ids.id;
    scope::run_kept(cx, rt, &kept, |cx| {
        let called = call_with(cx, f, t.o, args, "timer._onTimeout");
        finally(cx, called, |cx| after_timer(cx, rt, rec, t, start, id))
    })
}

/// The callback of `t` ended: an interval waits again, `repeat` ms after `start`; a timer that the
/// callback did not refresh is over.
fn after_timer<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    rec: &Rec<'s>,
    t: &Obj<'s>,
    start: u64,
    id: f64,
) -> JsResult<()> {
    let repeat = t.get(cx, tf::REPEAT)?;
    if cx.to_boolean(repeat) && t.get(cx, tf::IDLE_TIMEOUT)?.as_number() != Some(-1.0) {
        t.set(cx, tf::IDLE_TIMEOUT, repeat)?;
        let ms = cx.to_number(repeat)?;
        insert(cx, rt, rec, t, ms, Some(start))?;
        return Ok(());
    }
    if let Some(id) = t.id(cx, rt) {
        if rt.lp.timer_waits(id) {
            return Ok(());
        }
        // (an interval whose callback set `_repeat` to null is in the loop still)
        rec.drop_place(cx, rt, t)?;
    }
    if t.is(cx, tf::DESTROYED)? {
        return clean(cx, t);
    }
    t.set(cx, tf::DESTROYED, Local::boolean(true))?;
    scope::gone(cx, rt, id);
    forget_number(cx, rt, t)
}

// ---- Immediate ----------------------------------------------------------------------------------

/// `new Immediate(callback, args)`: it waits for the CHECK phase. `kind`: the name that an `init` hook gets.
fn new_immediate<'s>(
    cx: &mut Cx<'s>,
    rec: &Rec<'s>,
    kind: &str,
    callback: Local<'s>,
    args: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let rt = shared(cx)?;
    let place = rt.timers.take_place();
    let ids = rt.hooks.next();
    let values = [
        Local::null(),
        Local::null(),
        callback,
        args,
        Local::boolean(false),
        Local::boolean(true),
        Local::number(ids.id),
        Local::number(ids.trigger),
        cx.async_context(),
        Local::int32(place as i32),
    ];
    let made = match cx.new_object_from(rec.immediate, &values) {
        Some(o) => scope::made(cx, &rt, ids, kind, o.into())
            .and_then(|()| rec.hold(cx, place, o))
            .map(|()| o),
        None => broken(cx, "the first Immediate was changed"),
    };
    match made {
        Ok(_) => rt.lp.add_immediate(SLOT | place),
        Err(_) => _ = release(&rt, place),
    }
    made
}

/// `setImmediate(callback, ...args)`.
pub(crate) fn set_immediate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let callback = args.get(0);
    if !callback.is_callable() {
        return Err(not_a_function(cx, callback));
    }
    let list = rest(cx, &args, 1)?;
    let rec = Rec::of_callee(cx, &args)?;
    Ok(new_immediate(cx, &rec, "Immediate", callback, list)?.into())
}

/// The answer of a request that ep9 has at once and node later: `callback(...answer)` in the CHECK phase. A hook hears
/// of a request with node's name `kind`, not of an immediate.
pub(crate) fn answer_later<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    kind: &str,
    callback: Local<'s>,
    answer: &[Local<'s>],
) -> JsResult<()> {
    let record = keep::timers(cx, k)?;
    let rec = Rec::read(cx, record)?;
    let list = cx.create_array_from_list(answer)?;
    new_immediate(cx, &rec, kind, callback, list.into())?;
    Ok(())
}

/// `new immediate.constructor(callback, args)`.
fn new_immediate_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = class_record(cx, &args, "Immediate")?;
    let o = new_immediate(cx, &rec, "Immediate", args.get(0), args.get(1))?;
    of_class(cx, o, args.callee().into(), new_target)
}

/// node's `cleanImmediate`.
fn clean_immediate<'s>(cx: &mut Cx<'s>, i: &Obj<'s>) -> JsResult<()> {
    let none = Local::undefined();
    i.set_all(cx, [(im::ON_IMMEDIATE, none), (im::ARGV, none)])
}

/// `clearImmediate(o)` for an object.
fn stop_immediate<'s>(cx: &mut Cx<'s>, rec: &Rec<'s>, o: Local<'s, JsObject>) -> JsResult<()> {
    let i = rec.as_immediate(o);
    if !i.is(cx, im::ON_IMMEDIATE)? || i.is(cx, im::DESTROYED)? {
        return Ok(());
    }
    let over = [
        (im::DESTROYED, Local::boolean(true)),
        (im::REFED, Local::null()),
    ];
    i.set_all(cx, over)?;
    let rt = shared(cx)?;
    let id = i.get(cx, im::ASYNC_ID)?.as_number().unwrap_or(0.0);
    scope::gone(cx, &rt, id);
    rec.drop_place(cx, &rt, &i)?;
    clean_immediate(cx, &i)
}

/// `clearImmediate(immediate)`: any other value than an object is no immediate.
pub(crate) fn clear_immediate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(o) = args.get(0).as_object() {
        let rec = Rec::of_callee(cx, &args)?;
        stop_immediate(cx, &rec, o)?;
    }
    Ok(Local::undefined())
}

/// `immediate[Symbol.dispose]()`.
fn clear_this_immediate<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = Rec::of_callee(cx, &args)?;
    let o = receiver(cx, this)?;
    stop_immediate(cx, &rec, o)?;
    Ok(Local::undefined())
}

/// `ref` and `unref` of an Immediate: only from false to true and back (it is null once it ran).
fn set_immediate_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    refed: bool,
) -> JsResult<Local<'s>> {
    let rec = Rec::of_callee(cx, args)?;
    let i = rec.as_immediate(receiver(cx, this)?);
    if i.get(cx, im::REFED)?.as_bool() == Some(!refed) {
        i.set(cx, im::REFED, Local::boolean(refed))?;
        let rt = shared(cx)?;
        if let Some(id) = i.id(cx, &rt) {
            rt.lp.set_immediate_ref(id, refed);
        }
    }
    Ok(this)
}

/// `immediate.ref()`.
fn immediate_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_immediate_ref(cx, this, &args, true)
}

/// `immediate.unref()`.
fn immediate_unref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_immediate_ref(cx, this, &args, false)
}

/// `immediate.hasRef()`.
fn immediate_has_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = Rec::of_callee(cx, &args)?;
    let i = rec.as_immediate(receiver(cx, this)?);
    Ok(Local::boolean(i.is(cx, im::REFED)?))
}

/// The immediate `id` runs (the first part of its turn): node's `processImmediate` for one of them.
///
/// Never in line: in the frame of the loop its context would stay for the conservative scan until the next
/// immediate runs.
#[inline(never)]
pub(crate) fn run_immediate<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, id: u32) -> JsResult<()> {
    let rt = shared(cx)?;
    let place = id & !SLOT;
    let kind = rt.timers.take_promise_kind(place);
    if kind != PROMISE_NONE {
        return run_promise_place(cx, &rt, k, place, kind);
    }
    let r = keep::timers(cx, k)?;
    let rec = Rec::read(cx, r)?;
    let Some(o) = rec.held(cx, place)? else {
        release(&rt, place);
        return broken(cx, "no object for an immediate");
    };
    let i = rec.as_immediate(o);
    rec.drop_place(cx, &rt, &i)?;
    let over = [
        (im::DESTROYED, Local::boolean(true)),
        (im::REFED, Local::null()),
    ];
    i.set_all(cx, over)?;
    let fields = [
        im::ARGV,
        im::ON_IMMEDIATE,
        im::FRAME,
        im::ASYNC_ID,
        im::TRIGGER_ID,
    ];
    let [args, f, frame, id, trigger] = i.all(cx, fields)?;
    // (node: `if (!argv)`)
    let args = if cx.to_boolean(args) {
        args
    } else {
        Local::undefined()
    };
    let kept = KeptScope::new(frame, id, trigger, o.into());
    let id = kept.ids.id;
    // (node's own immediates come before those of the program)
    run_destroyed(cx, &rt)?;
    scope::run_kept(cx, &rt, &kept, |cx| {
        let called = call_with(cx, f, o, args, "immediate._onImmediate");
        scope::gone(cx, &rt, id);
        finally(cx, called, |cx| clean_immediate(cx, &i))
    })
}

#[cfg(test)]
mod tests {
    use super::{KEEP, State};

    /// The lists with an entry for each place go when all places are free, not while one is in use: they
    /// would be filled again up to a high place for each new timer.
    #[test]
    fn all_places_are_free_after_the_last_one() {
        let s = State::default();
        let many = KEEP + 5;
        let places: Vec<u32> = (0..many).map(|_| s.take_place()).collect();
        assert_eq!(places, (0..many).collect::<Vec<u32>>());
        assert!(places.iter().skip(1).all(|&p| !s.free_place(p)));
        // (one lives: its burst is over, and each new one takes a high place)
        for _ in 0..3 {
            let p = s.take_place();
            assert!(p > 0 && s.given(p) && !s.free_place(p));
        }
        assert!(s.given(0) && s.given(many - 1) && !s.given(many) && !s.given(u32::MAX));
        assert!(s.free_place(0));
        assert!(!s.given(0) && s.take_place() == 0);
        assert!(!s.free_place(0), "a short list stays");
    }
}

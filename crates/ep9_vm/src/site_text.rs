//! TypeErrors that name the expression in the source text, as V8's do: `x.y is not a function`,
//! `x is not iterable`, `Cannot destructure property 'a' of 'x' as it is undefined.`.
//!
//! ```text
//! throw site ──> the bytecode frame on top? its (unit, function, offset)
//!                  kept answer, else the hook of the front end (`Isolate::set_site_text_hook`)
//!                    Some(SiteText) ──> the message with the text
//!            ──> no frame, no hook, no answer: the message shows the value (`value_text`)
//! ```
//!
//! Only a throw costs anything. The hook may have to parse the text of one function, so its answers
//! are kept ([`Kept`]): a loop that catches the same error again and again parses once.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use ep9_bytecode::{FunctionId, SiteText, SiteTextHook};
use ep9_value::Throw;

use crate::abi::{Local, ObjectClass};
use crate::builtins::{BuiltinId, existing_function};
use crate::conv::{self, as_number};
use crate::error::{FrameRef, Part, bounded_message, error_header, throw_error};
use crate::frame::{FALSE, NULL, TRUE, UNDEFINED};
use crate::interp::Cx;
use crate::isolate::constructor_name;
use crate::kinds::{
    is_bigint, is_callable, is_error, is_function, is_object, is_string, is_symbol, is_view,
};
use crate::natives::{VM_BLOCK, vm};
use crate::numconv::number_to_string;
use crate::runtime::{Atom, ErrorKind, Root};
use crate::{object, property, string, symbol, wrapper};

/// A place in the code: the unit, the function and the bytecode offset. (The index of a unit is never
/// given to another one.)
pub(crate) type Place = (u32, u32, u32);

/// The most answers of one of the two tables, and the most bytes of their texts.
const KEPT: usize = 1024;
const KEPT_BYTES: usize = 1 << 17;

/// The answers of the hook for the last places: at least the last [`KEPT`] ones, or those whose
/// texts have [`KEPT_BYTES`]. A full table becomes the old one, and the old one goes away.
#[derive(Default)]
struct Kept {
    new: HashMap<Place, Option<Rc<SiteText>>>,
    old: HashMap<Place, Option<Rc<SiteText>>>,
    /// Of the texts in `new`.
    bytes: usize,
}

impl Kept {
    fn get(&mut self, place: Place) -> Option<Option<Rc<SiteText>>> {
        if let Some(known) = self.new.get(&place) {
            return Some(known.clone());
        }
        let known = self.old.remove(&place)?;
        self.put(place, known.clone());
        Some(known)
    }

    fn put(&mut self, place: Place, text: Option<Rc<SiteText>>) {
        if self.new.len() >= KEPT || self.bytes >= KEPT_BYTES {
            self.old = std::mem::take(&mut self.new);
            self.bytes = 0;
        }
        self.bytes += text.as_deref().map_or(0, SiteText::text_len);
        self.new.insert(place, text);
    }
}

/// The hook of an isolate and the answers that it gave.
#[derive(Default)]
pub(crate) struct SiteTexts {
    hook: Cell<Option<SiteTextHook>>,
    kept: RefCell<Kept>,
}

impl SiteTexts {
    /// Sets the hook and drops the answers of the one before.
    pub(crate) fn set_hook(&self, hook: Option<SiteTextHook>) {
        self.hook.set(hook);
        *self.kept.borrow_mut() = Kept::default();
    }
}

/// The words for the instruction that the topmost bytecode frame runs. `None`: a host function is
/// on top (its message shows the value), or there is no answer.
fn here(cx: &Cx) -> Option<Rc<SiteText>> {
    let rt = cx.rt();
    let hook = rt.site_texts.hook.get()?;
    let frame = FrameRef(rt.stack().fp());
    if frame.is_null() || !frame.info().is_bytecode() {
        return None;
    }
    let (info, offset) = (frame.info(), frame.saved_offset());
    let unit = info.loaded_unit()?;
    let place = (unit.index, info.function_id, offset);
    let known = rt.site_texts.kept.borrow_mut().get(place);
    known.unwrap_or_else(|| {
        let text = hook(&unit.unit, FunctionId(info.function_id), offset).map(Rc::new);
        rt.site_texts.kept.borrow_mut().put(place, text.clone());
        text
    })
}

/// A value as V8 shows it in a message with no text for it: its type, and the value of a string, a
/// number, a boolean or null.
pub(crate) fn value_text(v: u64) -> String {
    if is_string(v) {
        return format!("string \"{}\"", string::to_rust_string(v));
    }
    if let Some(d) = as_number(v) {
        return format!("number {}", number_to_string(d));
    }
    match v {
        UNDEFINED => "undefined".into(),
        NULL => "object null".into(),
        TRUE => "boolean true".into(),
        FALSE => "boolean false".into(),
        _ if is_symbol(v) => "symbol".into(),
        _ if is_bigint(v) => "bigint".into(),
        _ if is_callable(v) => "function".into(),
        _ => "object".into(),
    }
}

/// The end of the message of an iteration that shows the value.
const NO_ITERATOR: &str = "is not iterable (cannot read property Symbol(Symbol.iterator))";

fn nullish(v: u64) -> &'static str {
    if v == NULL { "null" } else { "undefined" }
}

fn type_error(cx: &mut Cx, message: &str) -> Throw {
    throw_error(cx, ErrorKind::TypeError, message)
}

/// The TypeError of a call or a construct of `v`; `what`: "function" or "constructor".
fn no_target(cx: &mut Cx, v: u64, what: &str) -> Throw {
    let shown = match here(cx).as_deref() {
        Some(SiteText::Operand(text)) => text.clone(),
        Some(SiteText::PrivateAccessor { name, set }) => {
            let which = if *set { "setter" } else { "getter" };
            return type_error(cx, &format!("'{name}' was defined without a {which}"));
        }
        // `const [a] = f()`, and there is no `f`.
        Some(SiteText::CallResult(_)) => return not_iterable(cx, v),
        Some(_) => conv::describe(v),
        None => value_text(v),
    };
    type_error(cx, &format!("{shown} is not a {what}"))
}

/// A call instruction with a callee `v` that has no `[[Call]]`. GC point.
#[cold]
#[inline(never)]
pub(crate) fn not_a_function(cx: &mut Cx, v: u64) -> Throw {
    no_target(cx, v, "function")
}

/// A call of the class `name`. GC point.
#[cold]
#[inline(never)]
pub(crate) fn class_needs_new(cx: &mut Cx, name: &str) -> Throw {
    let what = if name.is_empty() { "s" } else { " " };
    let message = format!("Class constructor{what}{name} cannot be invoked without 'new'");
    type_error(cx, &message)
}

/// A construct instruction with a callee `v` that has no `[[Construct]]`. GC point.
#[cold]
#[inline(never)]
pub(crate) fn not_a_constructor(cx: &mut Cx, v: u64) -> Throw {
    no_target(cx, v, "constructor")
}

/// GetIterator of a value `v` with no callable `@@iterator`. GC point.
#[cold]
#[inline(never)]
pub(crate) fn not_iterable(cx: &mut Cx, v: u64) -> Throw {
    let message = match here(cx).as_deref() {
        Some(SiteText::Operand(text)) => format!("{text} is not iterable"),
        Some(SiteText::CallResult(callee)) => {
            format!("{callee} is not a function or its return value is not iterable")
        }
        Some(SiteText::SpreadArgument(text)) if v == UNDEFINED || v == NULL => {
            let v = nullish(v);
            format!("{text} is not iterable (cannot read property {v})")
        }
        Some(SiteText::SpreadArgument(_)) => {
            "Spread syntax requires ...iterable[Symbol.iterator] to be a function".into()
        }
        Some(SiteText::Nested(text)) if v == UNDEFINED || v == NULL => {
            let v = nullish(v);
            format!(
                "Cannot destructure property 'Symbol(Symbol.iterator)' of '{text}' as it is {v}."
            )
        }
        Some(SiteText::Callee(text) | SiteText::Nested(text)) => format!("{text} {NO_ITERATOR}"),
        _ => return value_not_iterable(cx, v),
    };
    type_error(cx, &message)
}

/// [`not_iterable`] of a value that a builtin iterates: no text of the source names it. GC point.
#[cold]
#[inline(never)]
pub(crate) fn value_not_iterable(cx: &mut Cx, v: u64) -> Throw {
    type_error(cx, &format!("{} {NO_ITERATOR}", value_text(v)))
}

/// `ToObject` of `v`, undefined or null: RequireObjectCoercible of an object pattern, or the object
/// of a `with` statement. GC point.
#[cold]
#[inline(never)]
pub(crate) fn not_coercible(cx: &mut Cx, v: u64) -> Throw {
    let of = |of: &Option<String>| of.clone().unwrap_or_else(|| value_text(v));
    let is = nullish(v);
    let message = match here(cx).as_deref() {
        Some(SiteText::Property { name, of: o }) => {
            format!(
                "Cannot destructure property '{name}' of '{}' as it is {is}.",
                of(o)
            )
        }
        Some(SiteText::Pattern { of: o }) => {
            format!("Cannot destructure '{}' as it is {is}.", of(o))
        }
        Some(SiteText::Read(name)) => {
            format!("Cannot read properties of {is} (reading '{name}')")
        }
        _ => "Cannot convert undefined or null to object".into(),
    };
    type_error(cx, &message)
}

/// The `in` operator with the right operand `o`, which is no object. GC point.
#[cold]
#[inline(never)]
pub(crate) fn no_object_for_in(cx: &mut Cx, key: u64, o: u64) -> Throw {
    // (a string goes in as a part: a text over the length limit is never copied)
    let texts = [key, o].map(|v| (!is_string(v)).then(|| shown(cx, v)));
    let part = |i: usize, v: u64| texts[i].as_deref().map_or(Part::Key(v), Part::Text);
    let message = bounded_message(&[
        Part::Text("Cannot use 'in' operator to search for '"),
        part(0, key),
        Part::Text("' in "),
        part(1, o),
    ]);
    type_error(cx, &message)
}

/// A read (`write`: a write) of the property `key` of `base`, undefined or null. GC point.
#[cold]
#[inline(never)]
pub(crate) fn no_object_for_access(cx: &mut Cx, base: u64, key: u64, write: bool) -> Throw {
    if !write && key == symbol::well_known(cx.rt(), symbol::WellKnownSymbol::Iterator) {
        return value_not_iterable(cx, base);
    }
    let (verb, doing) = if write {
        ("Cannot set properties of ", "setting")
    } else {
        ("Cannot read properties of ", "reading")
    };
    // V8 leaves out a key that is an object with a `toString` of its own.
    let text = is_object(key).then(|| shown(cx, key));
    let message = match &text {
        Some(t) if t.starts_with("[object ") => format!("{verb}{}", nullish(base)),
        // (the length of a string key is checked before its text is read: a rope near the length
        // limit is never copied)
        _ => bounded_message(&[
            Part::Text(verb),
            Part::Text(nullish(base)),
            Part::Text(" ("),
            Part::Text(doing),
            Part::Text(" '"),
            text.as_deref().map_or(Part::Key(key), Part::Text),
            Part::Text("')"),
        ]),
    };
    type_error(cx, &message)
}

/// `super()` in the constructor of the topmost frame, whose class has the parent `parent`, which is
/// no constructor. GC point.
#[cold]
#[inline(never)]
pub(crate) fn not_super_constructor(cx: &mut Cx, parent: u64) -> Throw {
    let parent = match is_function(parent) {
        true => object::function_info(parent).name.to_string(),
        false => shown(cx, parent),
    };
    let parent = if parent.is_empty() { "null" } else { &parent };
    let class: &str = &FrameRef(cx.rt().stack().fp()).info().name;
    let class = if class.is_empty() {
        "anonymous class"
    } else {
        class
    };
    let message = format!("Super constructor {parent} of {class} is not a constructor");
    type_error(cx, &message)
}

// ---- the text of a value in a message -------------------------------------------------------

/// A value as V8 shows it in a message that is about the value and not about a place in the source
/// (`Object::NoSideEffectsToString`): a string as it is, `#<Foo>` for an object of the constructor
/// `Foo`, the source of a function, `Name: message` of an error. Runs no JS: it reads data
/// properties only. GC point (`property::get_data_from`).
pub(crate) fn shown(cx: &mut Cx, v: u64) -> String {
    if is_string(v) {
        return string::to_rust_string(v);
    }
    if is_bigint(v) {
        return crate::bigint::decimal(v);
    }
    if !is_object(v) {
        return conv::describe(v);
    }
    let mut o = v;
    while crate::proxy::is_proxy(o) {
        let target = crate::proxy::target(o);
        if !is_object(target) {
            return "[object Object]".into(); // a revoked proxy
        }
        o = target;
    }
    if is_callable(o) {
        return function_text(cx, o);
    }
    if is_error(o) {
        return error_header(cx, o);
    }
    let rt = cx.rt();
    let to_string = property::get_data_from(cx, o, rt.atom(Atom::ToStringKey));
    let intrinsic = BuiltinId::new(VM_BLOCK, vm::OBJECT_TO_STRING);
    if to_string.is_some()
        && to_string == existing_function(rt, intrinsic)
        && property::get_data_from(cx, o, rt.atom(Atom::Constructor)).is_some_and(is_callable)
        && let Some(name) = constructor_name(cx, o)
        && !name.is_empty()
    {
        return format!("#<{name}>");
    }
    let key = symbol::well_known(rt, symbol::WellKnownSymbol::ToStringTag);
    let tag = property::get_data_from(cx, o, key).filter(|&t| is_string(t));
    let class = object::slot_class(o).and_then(ObjectClass::from_id);
    let tag = match (tag, class, wrapper::wrapper_value(o)) {
        (Some(tag), ..) => string::to_rust_string(tag),
        _ if is_view(o) => VIEW_NAMES[usize::from(crate::typed_array::element_type(o))].into(),
        _ if object::is_array(o) => "Array".into(),
        (_, Some(class), _) => class.name().into(),
        (.., Some(w)) if is_string(w) => "String".into(),
        (.., Some(w)) if as_number(w).is_some() => "Number".into(),
        (.., Some(TRUE | FALSE)) => "Boolean".into(),
        _ => "Object".into(),
    };
    format!("[object {tag}]")
}

/// The names of the TypedArray classes in the order of the element types (spec Table 71).
pub(crate) const VIEW_NAMES: [&str; 12] = [
    "Int8Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "Int16Array",
    "Uint16Array",
    "Int32Array",
    "Uint32Array",
    "BigInt64Array",
    "BigUint64Array",
    "Float16Array",
    "Float32Array",
    "Float64Array",
];

/// The source text of the callable object `f`, or V8's text of a function without one.
fn function_text(cx: &Cx, f: u64) -> String {
    if !is_function(f) {
        return "function () { [native code] }".into();
    }
    let info = object::function_info(f);
    match info.source_text() {
        Some(text) => text.to_owned(),
        None => (cx.rt().host_tables.text(info))
            .unwrap_or_else(|| format!("function {}() {{ [native code] }}", &*info.name)),
    }
}

/// The TypeError of a builtin of `class` ("Map") whose receiver is `this`: `Method
/// Map.prototype.get called on incompatible receiver #<Object>`. The name of the method is that of
/// the host function on top. GC point.
#[cold]
#[inline(never)]
pub(crate) fn incompatible_receiver(cx: &mut Cx, class: &str, this: u64) -> Throw {
    let (get, name) = running_method(cx);
    let shown = shown(cx, this);
    type_error(
        cx,
        &format!("Method {get}{class}.prototype.{name} called on incompatible receiver {shown}"),
    )
}

/// ToObject (§7.1.18) of undefined or null in a builtin. For a method of Array.prototype the value is
/// its receiver, and V8 names the method. GC point.
#[cold]
#[inline(never)]
pub(crate) fn no_object_for_receiver(cx: &mut Cx) -> Throw {
    match array_method(cx) {
        Some(name) => type_error(
            cx,
            &format!("Array.prototype.{name} called on null or undefined"),
        ),
        None => type_error(cx, "Cannot convert undefined or null to object"),
    }
}

/// The name of the host function whose frame is on top, if it is the value of the property of that
/// name of %Array.prototype%.
fn array_method(cx: &mut Cx) -> Option<&'static str> {
    let rt = cx.rt();
    let frame = FrameRef(rt.stack().fp());
    if frame.is_null() || frame.info().is_bytecode() {
        return None;
    }
    let name: &'static str = &frame.info().name;
    let key = crate::atoms::intern_str(rt, name);
    let value = property::get_data_from(cx, rt.root(Root::ArrayPrototype), key);
    // (V8 has this text for these methods only)
    let named = [
        "concat",
        "every",
        "filter",
        "find",
        "findIndex",
        "findLast",
        "findLastIndex",
        "forEach",
        "indexOf",
        "map",
        "reduce",
        "reduceRight",
        "some",
    ];
    (value == Some(frame.callee()) && named.contains(&name)).then_some(name)
}

/// The TypeError of `Number.prototype.toString.call({})` and the like. GC point.
#[cold]
#[inline(never)]
pub(crate) fn needs_primitive(cx: &mut Cx, class: &str) -> Throw {
    let (_, name) = running_method(cx);
    type_error(
        cx,
        &format!("{class}.prototype.{name} requires that 'this' be a {class}"),
    )
}

/// "get " or "", and the name of the host function whose frame is on top.
fn running_method(cx: &Cx) -> (&'static str, String) {
    let frame = FrameRef(cx.rt().stack().fp());
    if frame.is_null() || frame.info().is_bytecode() {
        return ("", "method".into());
    }
    let name: &str = &frame.info().name;
    match name.strip_prefix("get ") {
        Some(name) => ("get ", name.into()),
        None if name.is_empty() => ("", "method".into()),
        None => ("", name.into()),
    }
}

impl<'s> crate::abi::Cx<'s> {
    /// `v` as V8 shows it in a message about a value: `#<Foo>` for an object of the constructor
    /// `Foo`, a string as it is, the source of a function. Runs no JS.
    pub fn shown(&mut self, v: impl Into<Local<'s>>) -> String {
        shown(self.inner(), v.into().bits())
    }

    /// The TypeError that V8 gives a callback argument `v` that is not callable: `number 3 is not a
    /// function`.
    pub fn throw_not_callable(&mut self, v: impl Into<Local<'s>>) -> Throw {
        let message = format!("{} is not a function", value_text(v.into().bits()));
        self.throw_type_error(&message)
    }

    /// The TypeError of GetIterator of `v`, undefined or null or not iterable, as V8 gives it for the
    /// argument of a builtin.
    pub fn throw_not_iterable(&mut self, v: impl Into<Local<'s>>) -> Throw {
        value_not_iterable(self.inner(), v.into().bits())
    }

    /// The TypeError of a method of `class` with the wrong receiver `this`: `Method
    /// Map.prototype.get called on incompatible receiver #<Object>`.
    pub fn throw_incompatible_receiver(
        &mut self,
        class: &str,
        this: impl Into<Local<'s>>,
    ) -> Throw {
        incompatible_receiver(self.inner(), class, this.into().bits())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(i: u32) -> Option<Rc<SiteText>> {
        Some(Rc::new(SiteText::Operand(format!("f{i}"))))
    }

    #[test]
    fn the_last_answers_stay() {
        let mut kept = Kept::default();
        let most = KEPT as u32;
        for i in 0..5 * most {
            assert_eq!(kept.get((0, 0, i)), None);
            kept.put((0, 0, i), text(i));
            // One that is used all the time stays.
            assert_eq!(kept.get((0, 0, 0)), Some(text(0)), "after {i}");
            assert!(kept.new.len() <= KEPT && kept.old.len() <= KEPT);
        }
        for i in 4 * most + 1..5 * most {
            assert_eq!(kept.get((0, 0, i)), Some(text(i)));
        }
        assert_eq!(kept.get((0, 0, 1)), None);
        // No answer is an answer too.
        kept.put((1, 0, 0), None);
        assert_eq!(kept.get((1, 0, 0)), Some(None));
    }

    #[test]
    fn long_texts_go_away_early() {
        let mut kept = Kept::default();
        for i in 0..100 {
            let long = SiteText::Operand("x".repeat(KEPT_BYTES / 2));
            kept.put((0, 0, i), Some(Rc::new(long)));
            assert!(kept.new.len() + kept.old.len() <= 4);
        }
    }
}

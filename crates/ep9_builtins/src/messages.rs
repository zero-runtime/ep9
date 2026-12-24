//! Texts of TypeErrors that several builtins throw, as V8 has them: test frameworks and programs
//! read them. The texts that show a value come from `Cx::shown`, `Cx::throw_not_callable`,
//! `Cx::throw_not_iterable` and `Cx::throw_incompatible_receiver`.

use ep9_vm::{Cx, Local, Throw};

/// `reduce` of an empty array.
pub(crate) const EMPTY_REDUCE: &str = "Reduce of empty array with no initial value";

/// An argument `f` that has to be callable, of the builtins whose message shows the value as it is
/// (the TypedArray methods, `groupBy`); the others: `Cx::throw_not_callable`.
pub(crate) fn not_callable<'s>(cx: &mut Cx<'s>, f: Local<'s>) -> Throw {
    let message = format!("{} is not a function", cx.shown(f));
    cx.throw_type_error(&message)
}

/// The `comparefn` of `sort` and `toSorted`.
pub(crate) fn bad_comparator<'s>(cx: &mut Cx<'s>, f: Local<'s>) -> Throw {
    let shown = cx.shown(f);
    cx.throw_type_error(&format!(
        "The comparison function must be either a function or undefined: {shown}"
    ))
}

/// AddEntriesFromIterable (§24.1.1.2) step 2.c for the value `entry`, which is no Object.
pub(crate) fn not_an_entry<'s>(cx: &mut Cx<'s>, entry: Local<'s>) -> Throw {
    let message = format!("Iterator value {} is not an entry object", cx.shown(entry));
    cx.throw_type_error(&message)
}

/// `Function.prototype.apply` and `Reflect.apply` of `f`, which is not callable.
pub(crate) fn not_applicable<'s>(cx: &mut Cx<'s>, f: Local<'s>) -> Throw {
    let ty = cx.type_of(f);
    let article = if ty == "object" { "an" } else { "a" };
    let shown = cx.shown(f);
    cx.throw_type_error(&format!(
        "Function.prototype.apply was called on {shown}, which is {article} {ty} and not a function"
    ))
}

/// The `add` or `set` (`name`) that a collection constructor reads from the new collection, if it
/// is not callable.
pub(crate) fn bad_adder<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s>,
    name: &str,
    adder: Local<'s>,
) -> Throw {
    let (adder, target) = (cx.shown(adder), cx.shown(target));
    cx.throw_type_error(&format!(
        "'{adder}' returned for property '{name}' of object '{target}' is not a function"
    ))
}

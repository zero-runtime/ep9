//! Unit tests of the lazy globals as data properties: the shape of the global object, and the
//! own keys, values and attributes of the global after each way through [`settle`].
//! The shape probe is `Cx::json_members`: `Ok(true)` for an object in a fast shape, `Ok(false)`
//! for one in dictionary mode. It reads the enumerable keys, so each test calls it last.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::sync::{Arc, Mutex};

use ep9_vm::{Args, Cx, JsObject, JsResult, Local, PropertyDescriptor};

use super::{MAX_TAIL, settle};
use crate::options::{RuntimeOptions, Stdio};
use crate::runtime::Runtime;

/// The globals that become data properties at their first read.
const LAZY: [&str; 10] = [
    "Headers",
    "Request",
    "Response",
    "EventTarget",
    "Event",
    "CustomEvent",
    "MessageEvent",
    "console",
    "structuredClone",
    "DOMException",
];

/// Runs `f` with a cx and the global of a new runtime, on a thread with a large stack (the
/// getters compile the embedded JS files).
fn with_global<T: Send + 'static>(
    f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<T> + Send + 'static,
) -> T {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let opts = RuntimeOptions {
                stdio: Stdio::Capture(Arc::new(Mutex::new(Vec::new()))),
                ..RuntimeOptions::default()
            };
            let mut rt = Runtime::new(opts).expect("a runtime");
            rt.isolate()
                .with_cx(|cx| {
                    let g = cx.global();
                    f(cx, g)
                })
                .map_err(|e| e.message)
                .expect("no throw")
        })
        .expect("a thread")
        .join()
        .expect("the thread ends")
}

/// True when the global is in a fast shape.
fn is_fast<'s>(cx: &mut Cx<'s>, g: Local<'s, JsObject>) -> JsResult<bool> {
    cx.json_members(g, |_, _, _| Ok(()))
}

/// The own keys of `g` in order (a symbol is `@`).
fn own_keys<'s>(cx: &mut Cx<'s>, g: Local<'s, JsObject>) -> JsResult<Vec<String>> {
    let keys = cx.own_property_keys(g)?;
    let n = cx.get(keys, "length")?.as_number().unwrap() as u64;
    let mut out: Vec<String> = Vec::new();
    for i in 0..n {
        let key = cx.get_index(keys, i)?;
        out.push(match key.as_string() {
            Some(s) => cx.to_rust_string(s)?,
            None => "@".to_string(),
        });
    }
    Ok(out)
}

/// The form of the own property `key`: `data` or `accessor`, and its attributes (`w`, `e`,
/// `c`); `none` for no property.
fn form<'s>(cx: &mut Cx<'s>, g: Local<'s, JsObject>, key: &str) -> JsResult<String> {
    let Some(d) = cx.get_own_property(g, key)? else {
        return Ok("none".to_string());
    };
    let kind = if d.is_accessor() { "accessor" } else { "data" };
    let mark = |on: Option<bool>, c: &'static str| if on == Some(true) { c } else { "-" };
    Ok(format!(
        "{kind} {}{}{}",
        mark(d.writable, "w"),
        mark(d.enumerable, "e"),
        mark(d.configurable, "c")
    ))
}

/// The form of the lazy global `name` after its first read or write: node's data property.
fn node_form(name: &str) -> &'static str {
    if name == "structuredClone" {
        "data wec"
    } else {
        "data w-c"
    }
}

/// The own property `key` of `g` has the same fields as `want`.
fn same_property<'s>(
    cx: &mut Cx<'s>,
    g: Local<'s, JsObject>,
    key: &str,
    want: &PropertyDescriptor<'s>,
) -> JsResult<bool> {
    let Some(d) = cx.get_own_property(g, key)? else {
        return Ok(false);
    };
    let same = |a: Option<Local<'s>>, b: Option<Local<'s>>| match (a, b) {
        (Some(a), Some(b)) => a.is_same_bits(&b),
        (None, None) => true,
        _ => false,
    };
    Ok(same(d.value, want.value)
        && same(d.get, want.get)
        && same(d.set, want.set)
        && d.writable == want.writable
        && d.enumerable == want.enumerable
        && d.configurable == want.configurable)
}

/// A getter of a user key.
fn host_seven<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(7.0))
}

/// A user property: 1, writable, enumerable, configurable.
fn one<'s>() -> PropertyDescriptor<'s> {
    PropertyDescriptor::data(Local::number(1.0), true, true, true)
}

/// The getter of the lazy global `name`.
fn getter_of<'s>(cx: &mut Cx<'s>, g: Local<'s, JsObject>, name: &str) -> JsResult<Local<'s>> {
    Ok(cx.get_own_property(g, name)?.and_then(|d| d.get).unwrap())
}

/// Why `settle` exists, and that the probe sees the difference: the plain define of a data
/// property over the accessor gives a dictionary.
#[test]
fn a_plain_define_gives_a_dictionary() {
    let (before, after) = with_global(|cx, g| {
        let before = is_fast(cx, g)?;
        cx.define_property_or_throw(
            g,
            "Response",
            PropertyDescriptor::data(Local::number(1.0), true, false, true),
        )?;
        Ok((before, is_fast(cx, g)?))
    });
    assert!(before, "the global starts in a fast shape");
    assert!(!after, "the engine changed: is `settle` still needed?");
}

/// The first read of each lazy global, in order and in reverse order.
#[test]
fn first_reads_keep_the_global_fast() {
    for reverse in [false, true] {
        let mut names = LAZY;
        if reverse {
            names.reverse();
        }
        with_global(move |cx, g| {
            let keys = own_keys(cx, g)?;
            for name in names {
                assert_eq!(form(cx, g, name)?.split(' ').next(), Some("accessor"));
                let v = cx.get(g, name)?;
                assert!(v.as_object().is_some(), "{name}");
                assert_eq!(form(cx, g, name)?, node_form(name), "{name}");
                let again = cx.get(g, name)?;
                assert!(v.is_same_bits(&again), "{name}");
                assert_eq!(own_keys(cx, g)?, keys, "{name}");
            }
            assert!(is_fast(cx, g)?, "reverse {reverse}");
            Ok(())
        });
    }
}

/// The first write of each lazy global, and of `process` (an accessor until a write).
#[test]
fn first_writes_keep_the_global_fast() {
    with_global(|cx, g| {
        let keys = own_keys(cx, g)?;
        for (i, name) in LAZY.into_iter().chain(["process"]).enumerate() {
            let v = Local::number(i as f64);
            assert!(cx.set(g, name, v, true)?, "{name}");
            assert_eq!(form(cx, g, name)?, node_form(name), "{name}");
            assert_eq!(cx.get(g, name)?.as_number(), Some(i as f64), "{name}");
        }
        assert_eq!(own_keys(cx, g)?, keys);
        assert!(is_fast(cx, g)?);
        Ok(())
    });
}

/// What user code put on the global before the first read is the same after it: values,
/// accessors, attributes and the key order.
#[test]
fn user_keys_stay() {
    with_global(|cx, g| {
        let seven = cx.new_builtin_closure(host_seven, "seven", 0, Local::undefined());
        let object = cx.new_object();
        let text = cx.new_string("text")?;
        let accessor = |get, set, enumerable| PropertyDescriptor {
            value: None,
            get: Some(get),
            set: Some(set),
            writable: None,
            enumerable: Some(enumerable),
            configurable: Some(true),
        };
        let user: [(&str, PropertyDescriptor<'_>); 6] = [
            (
                "u0",
                PropertyDescriptor::data(object.into(), true, true, true),
            ),
            ("u1", accessor(seven.into(), Local::undefined(), true)),
            (
                "u2",
                PropertyDescriptor::data(text.into(), false, false, true),
            ),
            ("u3", accessor(Local::undefined(), seven.into(), false)),
            (
                "u4",
                PropertyDescriptor::data(Local::number(0.5), true, false, true),
            ),
            (
                "u5",
                PropertyDescriptor::data(Local::undefined(), false, true, true),
            ),
        ];
        for (key, desc) in &user {
            cx.define_property_or_throw(g, *key, *desc)?;
        }
        let keys = own_keys(cx, g)?;
        for name in LAZY {
            cx.get(g, name)?;
        }
        for (key, desc) in &user {
            assert!(same_property(cx, g, key, desc)?, "{key}");
        }
        assert_eq!(own_keys(cx, g)?, keys);
        assert!(is_fast(cx, g)?);
        Ok(())
    });
}

/// Each case that gets the plain define: the results are the same, only the shape is not.
#[test]
fn the_plain_define_gives_the_same_properties() {
    // A key behind the lazy global that is not configurable (`var` of a classic script).
    with_global(|cx, g| {
        let fixed = PropertyDescriptor::data(Local::number(2.0), true, true, false);
        cx.define_property_or_throw(g, "a", one())?;
        cx.define_property_or_throw(g, "fixed", fixed)?;
        cx.define_property_or_throw(g, "b", one())?;
        let keys = own_keys(cx, g)?;
        cx.get(g, "Response")?;
        assert_eq!(form(cx, g, "Response")?, "data w-c");
        assert!(same_property(cx, g, "fixed", &fixed)?);
        assert!(same_property(cx, g, "a", &one())?);
        assert!(same_property(cx, g, "b", &one())?);
        assert_eq!(own_keys(cx, g)?, keys);
        Ok(())
    });
    // A global that is not extensible: a delete could not be taken back.
    with_global(|cx, g| {
        assert!(cx.prevent_extensions(g)?);
        let keys = own_keys(cx, g)?;
        cx.get(g, "Request")?;
        cx.set(g, "Event", Local::number(3.0), true)?;
        assert_eq!(form(cx, g, "Request")?, "data w-c");
        assert_eq!(cx.get(g, "Event")?.as_number(), Some(3.0));
        assert_eq!(own_keys(cx, g)?, keys);
        assert!(!cx.is_extensible(g)?);
        Ok(())
    });
    // More keys behind it than the limit, and a symbol key behind it.
    with_global(|cx, g| {
        let symbol = cx.new_symbol(Local::undefined())?;
        cx.define_property_or_throw(g, symbol, one())?;
        cx.define_property_or_throw(g, "a", one())?;
        let keys = own_keys(cx, g)?;
        cx.get(g, "Headers")?;
        assert_eq!(form(cx, g, "Headers")?, "data w-c");
        assert_eq!(own_keys(cx, g)?, keys);
        assert!(cx.has_own_property(g, symbol)?);
        for i in 0..=MAX_TAIL {
            cx.define_property_or_throw(g, format!("k{i}").as_str(), one())?;
        }
        let keys = own_keys(cx, g)?;
        cx.get(g, "DOMException")?;
        assert_eq!(form(cx, g, "DOMException")?, "data w-c");
        assert_eq!(own_keys(cx, g)?, keys);
        Ok(())
    });
}

/// A getter that user code saved: called after a delete of the global it adds the property (as
/// the last one), and called twice it defines the same property again.
#[test]
fn a_saved_getter() {
    with_global(|cx, g| {
        let event = getter_of(cx, g, "Event")?;
        assert!(cx.delete(g, "Event")?);
        assert_eq!(form(cx, g, "Event")?, "none");
        let class = cx.call(event, Local::undefined(), &[])?;
        assert_eq!(form(cx, g, "Event")?, "data w-c");
        assert!(cx.get(g, "Event")?.is_same_bits(&class));

        let response = getter_of(cx, g, "Response")?;
        let keys = own_keys(cx, g)?;
        let a = cx.call(response, Local::undefined(), &[])?;
        let b = cx.call(response, Local::undefined(), &[])?;
        assert!(a.is_same_bits(&b));
        assert!(cx.get(g, "Response")?.is_same_bits(&a));
        assert_eq!(form(cx, g, "Response")?, "data w-c");
        assert_eq!(own_keys(cx, g)?, keys);
        Ok(())
    });
}

/// `settle` of a name that is not a lazy global is DefinePropertyOrThrow: a new property, a
/// changed one, and the error for a property that is not configurable.
#[test]
fn other_names_get_the_plain_define() {
    with_global(|cx, g| {
        let data = |v: f64, c: bool| PropertyDescriptor::data(Local::number(v), false, false, c);
        settle(cx, "fresh", data(1.0, true))?;
        assert!(same_property(cx, g, "fresh", &data(1.0, true))?);
        settle(cx, "fresh", data(2.0, false))?;
        assert!(same_property(cx, g, "fresh", &data(2.0, false))?);
        let thrown = settle(cx, "fresh", data(3.0, true)).expect_err("a TypeError");
        let e = cx.catch_exception(thrown)?;
        let text = cx.to_rust_string(e)?;
        assert_eq!(text, "TypeError: Cannot redefine property: fresh");
        assert!(same_property(cx, g, "fresh", &data(2.0, false))?);
        Ok(())
    });
}

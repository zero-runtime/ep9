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

use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ep9_vm::{Args, Cx, JsObject, JsResult, Local, PropertyDescriptor};

use super::settle;
use crate::options::{RuntimeOptions, Stdio};
use crate::runtime::Runtime;

/// The globals that become data properties at their first read.
const LAZY: [&str; 11] = [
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
    "Ep9",
];

/// The time guard of [`with_global`]: much more than a run takes.
const LIMIT: Duration = Duration::from_secs(300);

/// Runs `f` with a cx and the global of a new runtime, on a thread with a large stack (the
/// getters compile the embedded JS files). A run that does not end in [`LIMIT`] (a loop of
/// [`settle`]) fails the test; its thread ends with the test process.
fn with_global<T: Send + 'static>(
    f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<T> + Send + 'static,
) -> T {
    let (alive, ended) = channel::<()>();
    let run = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            // Dropped when the thread ends, also by a panic: `ended` is disconnected then.
            let _alive = alive;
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
        .expect("a thread");
    assert_eq!(
        ended.recv_timeout(LIMIT),
        Err(RecvTimeoutError::Disconnected),
        "time guard: the run did not end in {LIMIT:?}"
    );
    run.join().expect("the thread ends")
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

/// The own string keys of `g` with their descriptors, on a new object with no prototype.
fn copy_of<'s>(cx: &mut Cx<'s>, g: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    let copy = cx.new_object_with_proto(Local::null());
    for key in own_keys(cx, g)? {
        if let Some(own) = cx.get_own_property(g, key.as_str())? {
            cx.define_property_or_throw(copy, key.as_str(), own)?;
        }
    }
    Ok(copy)
}

/// Each own string key of `g` has the fields that it has on `before` ([`copy_of`]). Only
/// `name`, the lazy global that was read, is different: node's data property now.
fn assert_only_changed<'s>(
    cx: &mut Cx<'s>,
    g: Local<'s, JsObject>,
    before: Local<'s, JsObject>,
    name: &str,
) -> JsResult<()> {
    let keys = own_keys(cx, before)?;
    assert!(keys.iter().any(|key| key == name), "{name}");
    for key in &keys {
        let want = cx.get_own_property(before, key.as_str())?.unwrap();
        let same = same_property(cx, g, key, &want)?;
        assert_eq!(same, key != name, "{key}");
    }
    assert_eq!(form(cx, g, name)?, node_form(name));
    Ok(())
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
/// property over the accessor gives a dictionary when many keys are behind it. With few the engine
/// keeps the object fast, for one new shape per key.
#[test]
fn a_plain_define_with_many_keys_behind_gives_a_dictionary() {
    for (more, fast) in [(0, true), (100, false)] {
        let (before, after) = with_global(move |cx, g| {
            for i in 0..more {
                cx.define_property_or_throw(g, format!("k{i}").as_str(), one())?;
            }
            let before = is_fast(cx, g)?;
            cx.define_property_or_throw(
                g,
                "Response",
                PropertyDescriptor::data(Local::number(1.0), true, false, true),
            )?;
            Ok((before, is_fast(cx, g)?))
        });
        assert!(before, "the global starts in a fast shape");
        assert_eq!(after, fast, "is `settle` still needed? ({more} more keys)");
    }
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

/// Each case that gets the plain define: the properties are right. With few keys behind the global
/// stays fast; one that is not extensible is a dictionary already.
#[test]
fn the_plain_define_gives_the_same_properties() {
    // A key behind the lazy global that is not configurable (`var` of a classic script).
    with_global(|cx, g| {
        let fixed = PropertyDescriptor::data(Local::number(2.0), true, true, false);
        cx.define_property_or_throw(g, "a", one())?;
        cx.define_property_or_throw(g, "fixed", fixed)?;
        cx.define_property_or_throw(g, "b", one())?;
        let keys = own_keys(cx, g)?;
        let before = copy_of(cx, g)?;
        cx.get(g, "Response")?;
        assert_only_changed(cx, g, before, "Response")?;
        assert_eq!(own_keys(cx, g)?, keys);
        assert!(is_fast(cx, g)?);
        Ok(())
    });
    // A global that is not extensible: a delete could not be taken back.
    with_global(|cx, g| {
        assert!(cx.prevent_extensions(g)?);
        let keys = own_keys(cx, g)?;
        let before = copy_of(cx, g)?;
        cx.get(g, "Request")?;
        assert_only_changed(cx, g, before, "Request")?;
        cx.set(g, "Event", Local::number(3.0), true)?;
        assert_eq!(form(cx, g, "Event")?, "data w-c");
        assert_eq!(cx.get(g, "Event")?.as_number(), Some(3.0));
        assert_eq!(own_keys(cx, g)?, keys);
        assert!(!cx.is_extensible(g)?);
        assert!(!is_fast(cx, g)?);
        Ok(())
    });
}

/// A symbol key behind the lazy global is not a case of the plain define: `settle` leaves the
/// symbol in its place and takes the string keys off and adds them again. The keys before the symbol
/// are not the last property when they go, and after a few such deletes the global is a dictionary.
#[test]
fn a_symbol_key_behind_keeps_the_properties() {
    with_global(|cx, g| {
        let symbol = cx.new_symbol(Local::undefined())?;
        let two = PropertyDescriptor::data(Local::number(2.0), false, true, true);
        cx.define_property_or_throw(g, symbol, two)?;
        cx.define_property_or_throw(g, "a", one())?;
        let keys = own_keys(cx, g)?;
        let before = copy_of(cx, g)?;
        cx.get(g, "Headers")?;
        assert_only_changed(cx, g, before, "Headers")?;
        assert_eq!(own_keys(cx, g)?, keys);
        let d = cx.get_own_property(g, symbol)?.unwrap();
        assert_eq!(d.value.and_then(|v| v.as_number()), Some(2.0));
        assert_eq!(
            (d.writable, d.enumerable, d.configurable),
            (Some(false), Some(true), Some(true))
        );
        assert!(!is_fast(cx, g)?);
        Ok(())
    });
}

/// How many string keys are behind `name` in `keys` ([`own_keys`]).
fn strings_behind(keys: &[String], name: &str) -> usize {
    let mut rest = keys.iter().skip_while(|key| *key != name);
    assert!(rest.next().is_some(), "{name}");
    rest.filter(|key| *key != "@").count()
}

/// The limit of the keys behind a lazy global, at its 2 sides: with 256 the global stays fast,
/// with 257 it gets the plain define. The properties are the same on both sides. The number is
/// written here, not read from `MAX_TAIL`: README.md names it too.
#[test]
fn up_to_256_keys_behind_keep_the_global_fast() {
    for (behind, fast) in [(256, true), (257, false)] {
        with_global(move |cx, g| {
            for i in strings_behind(&own_keys(cx, g)?, "Headers")..behind {
                cx.define_property_or_throw(g, format!("k{i}").as_str(), one())?;
            }
            let keys = own_keys(cx, g)?;
            assert_eq!(strings_behind(&keys, "Headers"), behind);
            let before = copy_of(cx, g)?;
            cx.get(g, "Headers")?;
            assert_only_changed(cx, g, before, "Headers")?;
            assert_eq!(own_keys(cx, g)?, keys);
            assert_eq!(is_fast(cx, g)?, fast, "{behind} keys");
            Ok(())
        });
    }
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

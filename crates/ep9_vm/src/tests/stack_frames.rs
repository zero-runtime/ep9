//! The frames of an error as data (`stack_frames.rs`, `abi/stack.rs`): the accessor and its getter, the
//! cell, its states and its notes. What the texts look like is tested against node by the runtime's
//! programs (`crates/ep9_rt/tests/e2e/stack`).

use super::err_stack_lines::{ASCII, make_ascii};
use super::{config, isolate, on_big_stack, take_output};
use crate::{
    Args, Cx, Dispatch, HostFn, IntrinsicId, Isolate, JsFunction, JsResult, Local, StackHooks,
};

/// The getter: `<count>` and the lines of the frames; the value that a write left.
fn get<'s>(cx: &mut Cx<'s>, this: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let Some(holder) = cx.stack_holder(this) else {
        return Ok(Local::undefined());
    };
    if let Some(v) = cx.stack_value(holder) {
        return Ok(v);
    }
    let (frames, count) = cx.stack_frames(holder);
    let names: Vec<_> = (0..count)
        .map(|i| {
            let f = cx.stack_frame(frames, i).expect("a frame");
            f.function_name().unwrap_or_default()
        })
        .collect();
    assert!(cx.stack_frame(frames, count).is_none());
    let text = format!("{count} {names:?}{}", cx.stack_lines(holder));
    Ok(cx.new_string(&text)?.into())
}

fn set<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    if let Some(holder) = cx.stack_holder(this) {
        cx.set_stack_value(holder, args.get(0));
    }
    Ok(Local::undefined())
}

fn prepare<'s>(_: &mut Cx<'s>, _: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

fn host_function<'s>(cx: &Cx<'s>, f: HostFn) -> Local<'s, JsFunction> {
    Local::from_bits(crate::realm::new_host_function(
        cx.rt(),
        f,
        "stack",
        0,
        false,
    ))
}

/// An isolate with the stack API on.
fn with_api(d: Dispatch, stress: bool) -> Isolate {
    let mut iso = isolate(config(d, stress));
    iso.with_cx(|cx| {
        let hooks = StackHooks {
            prepare,
            file: |name, _| (name != "quiet.js").then(|| format!("/{name}")),
            place: |_, _, _, _| Some(None),
            is_hidden: |_, _| false,
        };
        let get = host_function(cx, get);
        let set = host_function(cx, set);
        cx.set_stack_accessor(get, set, hooks);
        // (the host defines it)
        let error = cx.intrinsic(IntrinsicId::Error);
        cx.set(error, "stackTraceLimit", Local::int32(10), true)
    })
    .unwrap();
    iso
}

#[test]
fn a_getter_reads_the_frames_and_a_report_needs_none() {
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let (output, e) = on_big_stack(move || {
                let mut iso = with_api(d, stress);
                take_output();
                let r = iso.with_cx_checkpoint(|cx| {
                    cx.run_script(make_ascii(ASCII), "ascii.js")
                        .map(|v| cx.display(v))
                });
                (take_output(), r.unwrap_err())
            });
            let text = |line| {
                format!("2 [\"f\", \"\"]\n    at f (/ascii.js:2:22)\n    at /ascii.js:{line}:7")
            };
            assert_eq!(output, [text(3), text(4)], "{}", d.name());
            let stack = "Error: boom\n    at f (/ascii.js:2:22)\n    at /ascii.js:5:1";
            assert_eq!(e.stack.as_deref(), Some(stack));
            let place = e.location.expect("the place of the error");
            assert_eq!(
                (place.file.as_str(), place.line, place.column),
                ("ascii.js", 2, 22)
            );
        }
    }
}

#[test]
fn a_holder_has_frames_then_a_value() {
    for stress in [false, true] {
        let mut iso = with_api(Dispatch::DEFAULT, stress);
        iso.with_cx(|cx| {
            let undefined: Local<'_> = Local::undefined();
            let plain = cx.new_object();
            assert!(cx.stack_holder(plain.into()).is_none());
            assert!(cx.stack_holder(undefined).is_none());
            cx.capture_stack_trace(plain, undefined)?;
            let error = cx.new_error_object(cx.intrinsic(IntrinsicId::ErrorPrototype), None);
            for o in [plain, error] {
                // An object that inherits from the holder finds it.
                let child = cx.new_object_with_proto(o);
                for v in [o, child] {
                    let holder = cx.stack_holder(v.into()).expect("a holder");
                    assert_eq!(holder.bits(), o.bits());
                }
                assert!(cx.stack_value(o).is_none());
                assert_eq!(cx.stack_frames(o).1, 0, "no code runs");
                cx.set_stack_value(o, Local::int32(5));
                cx.collect_garbage();
                assert_eq!(cx.stack_value(o).and_then(|v| v.as_number()), Some(5.0));
                assert_eq!(cx.stack_frames(o).1, 0);
                assert_eq!(cx.stack_text(o), None, "a value that is no string");
                cx.drop_stack_frames(o);
                assert_eq!(cx.stack_value(o).and_then(|v| v.as_number()), Some(5.0));
                // A new capture on the same object has frames again.
                cx.capture_stack_trace(o, undefined)?;
                assert!(cx.stack_value(o).is_none());
            }
            // A note stays with an error, also after a write, and is nothing on another object.
            let note: Local<'_> = cx.new_string("a note")?.into();
            for o in [plain, error] {
                cx.set_error_note(o, note);
                cx.set_stack_value(o, undefined);
                cx.collect_garbage();
            }
            assert!(cx.error_note(plain.into()).is_undefined());
            let kept = cx.error_note(error.into());
            assert_eq!(cx.display(kept), "a note");
            assert!(cx.error_note(Local::int32(5)).is_undefined());
            Ok(())
        })
        .unwrap();
        iso.verify_heap().unwrap();
    }
}

/// An object that refuses the property gives a TypeError and keeps no frames.
#[test]
fn a_capture_can_fail() {
    let mut iso = with_api(Dispatch::DEFAULT, false);
    let e = iso.with_cx(|cx| {
        let o = cx.new_object();
        assert!(cx.prevent_extensions(o)?);
        assert!(cx.stack_frame(o, 0).is_none(), "not one of stack_frames");
        cx.capture_stack_trace(o, Local::undefined())
    });
    let text = "TypeError: Cannot define property stack, object is not extensible";
    assert_eq!(e.unwrap_err().message, text);
}

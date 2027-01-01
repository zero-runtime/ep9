//! What an addon can do to a runtime, with functions of this crate in the place of a library.

use core::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use ep9_vm::{Cx, Isolate, IsolateConfig, JsObject, JsResult, JsString, Local};

use crate::env::{AddonState, Env, current, current_env, id_ptr, without_cx};
use crate::fp;
use crate::seam::{Host, Resource};
use crate::threads::{self, NewThreadFn};
use crate::types::{Data, EnvPtr, Status, VERSION, Value};

struct NoLoop;

impl Host for NoLoop {
    fn ask_drain(&self) {}
    fn open_handle(&self) -> Option<(u32, Box<dyn Fn() + Send + Sync>)> {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        Some((NEXT.fetch_add(1, Ordering::Relaxed), Box::new(|| {})))
    }
    fn close_handle(&self, _: u32) {}
    fn set_handle_ref(&self, _: u32, _: bool) {}
    fn hold(&self) {}
    fn release(&self) {}
    fn warn(&self, _: &mut Cx<'_>, _: &str, _: &str) -> JsResult<()> {
        Ok(())
    }
    fn old_errors_are_uncaught(&self) -> bool {
        false
    }
    fn uncaught<'s>(&self, _: &mut Cx<'s>, _: Local<'s>) -> JsResult<()> {
        Ok(())
    }
    fn new_buffer<'s>(
        &self,
        _: &mut Cx<'s>,
        b: Local<'s, JsObject>,
        _: usize,
        _: usize,
    ) -> JsResult<Local<'s>> {
        Ok(b.into())
    }
    fn new_resource<'s>(
        &self,
        _: &mut Cx<'s>,
        _: Local<'s, JsString>,
        _: Option<Local<'s, JsObject>>,
        _: bool,
    ) -> JsResult<Option<Resource>> {
        Ok(None)
    }
    fn enter<'s>(&self, _: &mut Cx<'s>, _: Option<Resource>) -> JsResult<Option<Local<'s>>> {
        Ok(None)
    }
    fn leave<'s>(&self, _: &mut Cx<'s>, _: Local<'s>, _: bool) -> JsResult<()> {
        Ok(())
    }
    fn resource_ended(&self, _: &mut Cx<'_>, _: Resource) {}
}

fn state<'a>(cx: &mut Cx<'_>) -> (&'a AddonState, &'static Env) {
    let st = AddonState::of_runtime(cx, Rc::new(NoLoop)).unwrap_or_else(|_| panic!("a state"));
    let env = st.add_env(VERSION, c"file:///addon.node".into());
    (st, env)
}

/// A runtime that went away without [`crate::end`] (`process.exit()` in a program that uses ep9 as a library):
/// the next one on the thread gets a state of its own, also when its handle stack is at the same address.
#[test]
fn a_new_runtime_never_finds_the_state_of_an_older_one() {
    let mut same = 0;
    let mut old = Vec::new();
    for round in 0..8 {
        let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
        iso.with_cx(|cx| {
            // (other roots first, so that a number of the older runtime names something else here)
            for i in 0..round {
                let v = Local::int32(i);
                cx.new_global(v);
            }
            let (st, env) = state(cx);
            same += usize::from(old.iter().any(|(base, _)| *base == st.base));
            for (_, e) in &old {
                assert!(
                    current_env(*e).is_none(),
                    "round {round}: an env of a runtime that is gone"
                );
            }
            assert!(
                env.private(cx, st.names.wrap).is_ok(),
                "round {round}: the private names"
            );
            old.push((st.base, env.as_ptr()));
            Ok(())
        })
        .unwrap();
        crate::gone();
    }
    eprintln!("{same} of 8 at an address of before");
}

#[test]
fn null_is_no_env_also_behind_a_finalizer() {
    let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    iso.with_cx(|cx| {
        let (st, env) = state(cx);
        let none = core::ptr::null_mut();
        assert!(current_env(none).is_none());
        st.as_basic(|| assert!(current_env(none).is_none(), "in a finalizer"));
        assert!(current_env(none).is_none(), "behind it");
        st.with_cx(cx, || assert!(current(none).is_none()));
        assert!(current_env(env.as_ptr()).is_some());
        Ok(())
    })
    .unwrap();
}

/// The threads of an addon that outlive the runtime get an answer, and the record ends with the last one.
#[test]
fn a_thread_safe_function_ends_with_its_runtime() {
    let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    let null = core::ptr::null_mut();
    let id = iso
        .with_cx(|cx| {
            let (_, env) = state(cx);
            let new = NewThreadFn {
                resource: None,
                func: None,
                room: 1,
                threads: 2,
                finalizer: None,
                finalize_data: null,
                context: null,
                call: None,
            };
            Ok(threads::new_function(cx, env, new).unwrap_or(0))
        })
        .unwrap();
    assert_eq!(threads::push(id_ptr(id), null, true), Ok(()));
    // It waits for room until the runtime goes.
    let waits = std::thread::spawn(move || threads::push(id_ptr(id), core::ptr::null_mut(), true));
    std::thread::sleep(std::time::Duration::from_millis(20));
    crate::gone();
    assert_eq!(waits.join().unwrap(), Err(Status::CLOSING));
    assert_eq!(threads::push(id_ptr(id), null, true), Err(Status::CLOSING));
    assert_eq!(
        threads::push(id_ptr(id), null, true),
        Err(Status::INVALID_ARG)
    );
}

/// A thread that calls without a pause does not keep the runtime alive, and it hears of the end.
#[test]
fn a_runtime_ends_while_a_thread_calls() {
    let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    let null = core::ptr::null_mut();
    iso.with_cx(|cx| {
        let (_, env) = state(cx);
        let new = NewThreadFn {
            resource: None,
            func: None,
            // (with room for all of them the queue would grow for as long as the end takes)
            room: 64,
            threads: 1,
            finalizer: None,
            finalize_data: null,
            context: null,
            call: Some(ignore),
        };
        let id = threads::new_function(cx, env, new).unwrap_or(0);
        let calls = std::thread::spawn(move || {
            let mut n = 0_u64;
            while threads::push(id_ptr(id), core::ptr::null_mut(), true).is_ok() {
                n += 1;
            }
            n
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        crate::end(cx);
        assert!(calls.join().unwrap() >= 64);
        Ok(())
    })
    .unwrap();
}

unsafe extern "C-unwind" fn ignore(_: EnvPtr, _: Value, _: Data, _: Data) {}

/// What the pool has of a runtime comes to its end before the runtime goes, also what no thread has begun.
#[test]
fn a_runtime_that_goes_waits_for_its_work() {
    static ENDED: AtomicU32 = AtomicU32::new(0);
    unsafe extern "C-unwind" fn execute(_: EnvPtr, _: Data) {
        std::thread::sleep(std::time::Duration::from_millis(20));
        ENDED.fetch_add(1, Ordering::Relaxed);
    }
    let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    iso.with_cx(|cx| {
        let (_, env) = state(cx);
        for _ in 0..9 {
            let work = threads::new_work(env, execute, None, core::ptr::null_mut(), None);
            let queued = threads::queue_work(env, id_ptr(work.unwrap_or(0)));
            assert!(queued.is_ok());
        }
        Ok(())
    })
    .unwrap();
    crate::gone();
    assert_eq!(ENDED.load(Ordering::Relaxed), 9);
}

/// `*word_count` is what the addon says about its memory. No slice gets a length that no memory has.
#[test]
#[cfg(not(miri))]
fn the_words_of_a_bigint_go_to_a_place_of_any_named_length() {
    unsafe extern "C" {
        fn napi_get_value_bigint_words(
            env: *mut c_void,
            value: *mut c_void,
            sign: *mut i32,
            count: *mut usize,
            words: *mut u64,
        ) -> i32;
    }
    let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    iso.with_cx(|cx| {
        let (st, env) = state(cx);
        let big = cx.bigint_from_words(true, &[1, 2])?;
        let Ok(big) = env.handle(cx, big) else {
            panic!("a handle");
        };
        let (mut sign, mut count) = (0_i32, usize::MAX);
        // (the longest BigInt; the system gives a page at its first use)
        let mut words = vec![0_u64; 1 << 24];
        let status = st.with_cx(cx, || {
            // SAFETY: the function of `abi/numbers.rs`, with places for its 3 results.
            unsafe {
                napi_get_value_bigint_words(
                    env.as_ptr().cast(),
                    big.cast(),
                    &raw mut sign,
                    &raw mut count,
                    words.as_mut_ptr(),
                )
            }
        });
        assert_eq!((status, sign, count), (0, 1, 2));
        assert_eq!(words[..3], [1, 2, 0]);
        Ok(())
    })
    .unwrap();
}

/// The last user of shared bytes can be a runtime with no addon: its JS goes on in the state of H36.
#[test]
#[cfg(not(miri))]
fn a_finalizer_on_a_thread_with_no_addon_leaves_the_clean_state() {
    // Flush to zero (x86-64: MXCSR with FTZ and DAZ; aarch64: FPCR.FZ).
    let theirs: fp::FpState = if cfg!(target_arch = "x86_64") {
        0x9fc0
    } else {
        1 << 24
    };
    without_cx(|| fp::leave(theirs));
    assert!(!fp::restore());
}

#[test]
fn fn_table_tokens_tags_and_gc_reuse() {
    let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    iso.with_cx(|cx| {
        let (st, env) = state(cx);
        unsafe extern "C-unwind" fn dummy(_: EnvPtr, _: Value) -> Value {
            core::ptr::null_mut()
        }
        // Cycle a slot through insert/remove rounds verifying unique monotonic weak keys,
        // vacant-slot rejection, and stale weak-key immunity.
        let mut prev_id = None;
        let mut fast_tok = Local::undefined();
        for round in 0..4200usize {
            let (id, tok) = st
                .functions
                .insert(
                    env,
                    dummy,
                    core::ptr::without_provenance_mut(round),
                    crate::call::ClassBrand::None,
                )
                .unwrap();
            assert!(
                tok.as_int32().is_some(),
                "round {round}: compact int32 token"
            );
            fast_tok = tok;
            if let Some(old_id) = prev_id {
                assert_ne!(id, old_id);
                // A stale weak death from an earlier allocation must never evict the current slot.
                assert!(st.functions.remove(old_id).is_none());
            }
            let got = st.functions.get_by_token(tok).unwrap();
            assert_eq!(got.data.addr(), round);
            let _ = st.functions.remove(id);
            assert!(st.functions.get_by_token(tok).is_none());
            prev_id = Some(id);
        }

        // Slow-token table (`state_id > 4095`, `state_tag == 0`): rejects every `int32` token and
        // mints unique non-`int32` `f64` tokens that never collide across tables.
        let slow_a = crate::call::FnTable::new_slow_for_test();
        let slow_b = crate::call::FnTable::new_slow_for_test();
        let (id_a, tok_a) = slow_a
            .insert(
                env,
                dummy,
                core::ptr::without_provenance_mut(0xaa),
                crate::call::ClassBrand::None,
            )
            .unwrap();
        let (id_b, tok_b) = slow_b
            .insert(
                env,
                dummy,
                core::ptr::without_provenance_mut(0xbb),
                crate::call::ClassBrand::None,
            )
            .unwrap();
        assert!(tok_a.as_int32().is_none());
        assert!(tok_b.as_int32().is_none());
        assert!(slow_a.get_by_token(fast_tok).is_none());
        assert!(slow_b.get_by_token(tok_a).is_none());
        assert!(slow_a.get_by_token(tok_b).is_none());
        assert_eq!(slow_a.get_by_token(tok_a).unwrap().data.addr(), 0xaa);
        assert_eq!(slow_b.get_by_token(tok_b).unwrap().data.addr(), 0xbb);
        assert!(slow_b.remove(id_a).is_none());
        let _ = slow_a.remove(id_a);
        assert!(slow_a.get_by_token(tok_a).is_none());
        let _ = slow_b.remove(id_b);
        Ok(())
    })
    .unwrap();
    crate::gone();
}

#[test]
#[cfg(not(miri))]
fn adversarial_handles_scopes_reentrancy_and_teardown() {
    use crate::abi::buffers::{
        napi_get_arraybuffer_info, napi_get_buffer_info, napi_get_dataview_info,
    };
    use crate::abi::functions::{napi_call_function, napi_get_cb_info};
    use crate::abi::life::{
        napi_close_escapable_handle_scope, napi_close_handle_scope, napi_escape_handle,
        napi_open_escapable_handle_scope, napi_open_handle_scope,
    };
    use crate::abi::numbers::{napi_create_int32, napi_get_value_int32, napi_get_value_uint32};
    use crate::abi::strings::{napi_create_string_utf8, napi_get_value_string_utf8};
    use crate::types::{Id, In, Out};
    use core::ptr;

    unsafe extern "C-unwind" fn grow_handles_cb(env: EnvPtr, info: Value) -> Value {
        // Check invalid env / invalid cbinfo rejection first.
        let mut argc: usize = 0;
        let mut tmp_i: i32 = 0;
        // SAFETY: exercising C API error checks with null / bogus pointers.
        unsafe {
            assert_eq!(
                napi_get_cb_info(
                    ptr::null_mut(),
                    info,
                    Out::from_raw(&raw mut argc),
                    Out::from_raw(ptr::null_mut()),
                    Out::from_raw(ptr::null_mut()),
                    Out::from_raw(ptr::null_mut())
                ),
                Status::INVALID_ARG
            );
            assert_eq!(
                napi_get_cb_info(
                    ptr::without_provenance_mut(1),
                    info,
                    Out::from_raw(&raw mut argc),
                    Out::from_raw(ptr::null_mut()),
                    Out::from_raw(ptr::null_mut()),
                    Out::from_raw(ptr::null_mut())
                ),
                Status::INVALID_ARG
            );
            assert_eq!(
                napi_get_cb_info(
                    env,
                    ptr::null_mut(),
                    Out::from_raw(&raw mut argc),
                    Out::from_raw(ptr::null_mut()),
                    Out::from_raw(ptr::null_mut()),
                    Out::from_raw(ptr::null_mut())
                ),
                Status::INVALID_ARG
            );
            assert_eq!(
                napi_get_value_int32(env, ptr::null_mut(), Out::from_raw(&raw mut tmp_i)),
                Status::INVALID_ARG
            );
            assert_eq!(
                napi_get_value_int32(
                    env,
                    ptr::without_provenance_mut(3),
                    Out::from_raw(&raw mut tmp_i)
                ),
                Status::INVALID_ARG
            );
        }

        // Open an escapable scope, create > 1,200 handles (forcing growth), escape one, close scope.
        let mut esc: Id = ptr::null_mut();
        // SAFETY: valid C API calls on live `env`.
        unsafe {
            assert_eq!(
                napi_open_escapable_handle_scope(env, Out::from_raw(&raw mut esc)),
                Status::OK
            );
            let mut inner: Id = ptr::null_mut();
            assert_eq!(
                napi_open_handle_scope(env, Out::from_raw(&raw mut inner)),
                Status::OK
            );
            let mut last_inner: Value = ptr::null_mut();
            for i in 0..1200 {
                assert_eq!(
                    napi_create_int32(env, i, Out::from_raw(&raw mut last_inner)),
                    Status::OK
                );
            }
            let mut got_i = 0i32;
            assert_eq!(
                napi_get_value_int32(env, last_inner, Out::from_raw(&raw mut got_i)),
                Status::OK
            );
            assert_eq!(got_i, 1199);
            assert_eq!(napi_close_handle_scope(env, inner), Status::OK);
            // Cut handle must now be rejected.
            assert_eq!(
                napi_get_value_int32(env, last_inner, Out::from_raw(&raw mut got_i)),
                Status::INVALID_ARG
            );

            // Create and escape a 1 KB ASCII + non-ASCII string roundtrip.
            let text = format!("{}é{}", "a".repeat(512), "b".repeat(512));
            let mut s: Value = ptr::null_mut();
            assert_eq!(
                napi_create_string_utf8(
                    env,
                    In::from_ptr(text.as_ptr()),
                    text.len(),
                    Out::from_raw(&raw mut s),
                ),
                Status::OK
            );
            let mut utf8_n = 0usize;
            assert_eq!(
                napi_get_value_string_utf8(
                    env,
                    s,
                    Out::from_raw(ptr::null_mut()),
                    0,
                    Out::from_raw(&raw mut utf8_n),
                ),
                Status::OK
            );
            assert_eq!(utf8_n, text.len());
            let mut escaped: Value = ptr::null_mut();
            assert_eq!(
                napi_escape_handle(env, esc, s, Out::from_raw(&raw mut escaped)),
                Status::OK
            );
            assert_eq!(napi_close_escapable_handle_scope(env, esc), Status::OK);
            escaped
        }
    }

    unsafe extern "C-unwind" fn reentrant_cb(env: EnvPtr, info: Value) -> Value {
        let mut argc = 2usize;
        let mut argv = [ptr::null_mut(); 2];
        let mut this_arg = ptr::null_mut();
        // SAFETY: valid C API calls on live `env`.
        unsafe {
            assert_eq!(
                napi_get_cb_info(
                    env,
                    info,
                    Out::from_raw(&raw mut argc),
                    Out::from_raw(argv.as_mut_ptr()),
                    Out::from_raw(&raw mut this_arg),
                    Out::from_raw(ptr::null_mut()),
                ),
                Status::OK
            );
            assert_eq!(argc, 2);
            let mut depth = 0i32;
            assert_eq!(
                napi_get_value_int32(env, argv[1], Out::from_raw(&raw mut depth)),
                Status::OK
            );
            if depth <= 0 {
                let mut out = ptr::null_mut();
                assert_eq!(
                    napi_create_int32(env, 100, Out::from_raw(&raw mut out)),
                    Status::OK
                );
                return out;
            }
            let mut next = ptr::null_mut();
            assert_eq!(
                napi_create_int32(env, depth - 1, Out::from_raw(&raw mut next)),
                Status::OK
            );
            let call_args = [argv[0], next];
            let mut res = ptr::null_mut();
            assert_eq!(
                napi_call_function(
                    env,
                    this_arg,
                    argv[0],
                    2,
                    In::from_ptr(call_args.as_ptr()),
                    Out::from_raw(&raw mut res),
                ),
                Status::OK
            );
            let mut v = 0i32;
            assert_eq!(
                napi_get_value_int32(env, res, Out::from_raw(&raw mut v)),
                Status::OK
            );
            let mut out = ptr::null_mut();
            assert_eq!(
                napi_create_int32(env, v + 1, Out::from_raw(&raw mut out)),
                Status::OK
            );
            out
        }
    }

    let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    let old_fn = iso
        .with_cx(|cx| {
            let (st, env) = state(cx);
            let f1 = crate::call::new_function(
                cx,
                env,
                grow_handles_cb,
                ptr::null_mut(),
                crate::call::ClassBrand::None,
            )
            .ok()
            .unwrap();
            let r1 = cx.call(f1, Local::undefined(), &[])?;
            assert_eq!(cx.to_rust_string(r1)?.len(), 1026);

            // Re-entrant nested calls (depth 8).
            let f2 = crate::call::new_function(
                cx,
                env,
                reentrant_cb,
                ptr::null_mut(),
                crate::call::ClassBrand::None,
            )
            .ok()
            .unwrap();
            let r2 = cx.call(f2, Local::undefined(), &[f2.into(), Local::int32(8)])?;
            assert_eq!(r2.as_int32(), Some(108));

            // Buffer vs ArrayBuffer vs DataView vs plain object checks.
            let ab = cx.allocate_array_buffer(Local::null(), 16, None)?;
            let ta = cx.new_typed_array(Local::null(), 1, ab, 2, Some(8))?;
            let dv = cx.new_data_view(Local::null(), ab, 4, Some(6))?;
            let plain = cx.new_object();
            let top = st.handle_top(cx);
            let (h_ab, h_ta, h_dv, h_plain) = (
                st.handle(cx, ab).ok().unwrap(),
                st.handle(cx, ta).ok().unwrap(),
                st.handle(cx, dv).ok().unwrap(),
                st.handle(cx, plain).ok().unwrap(),
            );
            let (h_neg, h_flt) = (
                st.handle(cx, Local::int32(-5)).ok().unwrap(),
                st.handle(cx, Local::number(4294967295.0)).ok().unwrap(),
            );
            st.with_cx(cx, || {
                // SAFETY: valid C API calls on live `env` with stack out-pointers.
                unsafe {
                    let mut ptr_out: Data = ptr::null_mut();
                    let mut len_out: usize = 0;
                    // Buffer info accepts TypedArray and DataView, rejects ArrayBuffer and plain object.
                    assert_eq!(
                        napi_get_buffer_info(
                            env.as_ptr(),
                            h_ta,
                            Out::from_raw(&raw mut ptr_out),
                            Out::from_raw(&raw mut len_out)
                        ),
                        Status::OK
                    );
                    assert_eq!(len_out, 8);
                    assert_eq!(
                        napi_get_buffer_info(
                            env.as_ptr(),
                            h_dv,
                            Out::from_raw(&raw mut ptr_out),
                            Out::from_raw(&raw mut len_out)
                        ),
                        Status::OK
                    );
                    assert_eq!(len_out, 6);
                    assert_eq!(
                        napi_get_buffer_info(
                            env.as_ptr(),
                            h_ab,
                            Out::from_raw(&raw mut ptr_out),
                            Out::from_raw(&raw mut len_out)
                        ),
                        Status::INVALID_ARG
                    );
                    assert_eq!(
                        napi_get_buffer_info(
                            env.as_ptr(),
                            h_plain,
                            Out::from_raw(&raw mut ptr_out),
                            Out::from_raw(&raw mut len_out)
                        ),
                        Status::INVALID_ARG
                    );
                    // ArrayBuffer info accepts ArrayBuffer, rejects TypedArray/DataView.
                    assert_eq!(
                        napi_get_arraybuffer_info(
                            env.as_ptr(),
                            h_ab,
                            Out::from_raw(&raw mut ptr_out),
                            Out::from_raw(&raw mut len_out)
                        ),
                        Status::OK
                    );
                    assert_eq!(len_out, 16);
                    assert_eq!(
                        napi_get_arraybuffer_info(
                            env.as_ptr(),
                            h_ta,
                            Out::from_raw(&raw mut ptr_out),
                            Out::from_raw(&raw mut len_out)
                        ),
                        Status::INVALID_ARG
                    );
                    // DataView info accepts DataView, rejects TypedArray/ArrayBuffer.
                    assert_eq!(
                        napi_get_dataview_info(
                            env.as_ptr(),
                            h_dv,
                            Out::from_raw(&raw mut len_out),
                            Out::from_raw(&raw mut ptr_out),
                            Out::from_raw(ptr::null_mut()),
                            Out::from_raw(ptr::null_mut())
                        ),
                        Status::OK
                    );
                    assert_eq!(len_out, 6);
                    assert_eq!(
                        napi_get_dataview_info(
                            env.as_ptr(),
                            h_ta,
                            Out::from_raw(&raw mut len_out),
                            Out::from_raw(&raw mut ptr_out),
                            Out::from_raw(ptr::null_mut()),
                            Out::from_raw(ptr::null_mut())
                        ),
                        Status::INVALID_ARG
                    );
                    // int32 / uint32 fast + slow paths.
                    let mut u = 0u32;
                    assert_eq!(
                        napi_get_value_uint32(env.as_ptr(), h_neg, Out::from_raw(&raw mut u)),
                        Status::OK
                    );
                    assert_eq!(u, (-5i32).cast_unsigned());
                    assert_eq!(
                        napi_get_value_uint32(env.as_ptr(), h_flt, Out::from_raw(&raw mut u)),
                        Status::OK
                    );
                    assert_eq!(u, u32::MAX);
                    let mut i = 0i32;
                    assert_eq!(
                        napi_get_value_int32(env.as_ptr(), h_flt, Out::from_raw(&raw mut i)),
                        Status::OK
                    );
                    assert_eq!(i, -1);
                }
            });
            st.handle_cut(cx, top);
            Ok(cx.new_global(f1))
        })
        .unwrap();

    // After `AddonState::forget()`, calling the old JS function must throw TypeError (no UAF),
    // even if a new AddonState is later created on the same isolate.
    crate::gone();
    iso.with_cx(|cx| {
        let f = cx.global_value(old_fn).unwrap();
        let err = cx.call(f, Local::undefined(), &[]).unwrap_err();
        let _ = cx.catch_exception(err)?;
        // Create a fresh AddonState on the same isolate and verify old function token still fails.
        let _ = state(cx);
        let err2 = cx.call(f, Local::undefined(), &[]).unwrap_err();
        let _ = cx.catch_exception(err2)?;
        Ok(())
    })
    .unwrap();
    crate::gone();
}

#[test]
#[cfg(not(miri))]
fn concurrent_worker_isolates_have_isolated_handle_blocks() {
    use crate::abi::functions::napi_get_cb_info;
    use crate::abi::numbers::{napi_create_int32, napi_get_value_int32};
    use crate::types::Out;
    use core::ptr;

    unsafe extern "C-unwind" fn add_one(env: EnvPtr, info: Value) -> Value {
        let mut argc = 1usize;
        let mut arg = ptr::null_mut();
        let mut out = ptr::null_mut();
        // SAFETY: valid C API calls on live `env`.
        unsafe {
            assert_eq!(
                napi_get_cb_info(
                    env,
                    info,
                    Out::from_raw(&raw mut argc),
                    Out::from_raw(&raw mut arg),
                    Out::from_raw(ptr::null_mut()),
                    Out::from_raw(ptr::null_mut()),
                ),
                Status::OK
            );
            let mut n = 0i32;
            assert_eq!(
                napi_get_value_int32(env, arg, Out::from_raw(&raw mut n)),
                Status::OK
            );
            assert_eq!(
                napi_create_int32(env, n + 1, Out::from_raw(&raw mut out)),
                Status::OK
            );
        }
        out
    }

    let threads: Vec<_> = (0..4)
        .map(|tid| {
            std::thread::Builder::new()
                .stack_size(16 << 20)
                .spawn(move || {
                    let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
                    iso.with_cx(|cx| {
                        let (_, env) = state(cx);
                        let f = crate::call::new_function(
                            cx,
                            env,
                            add_one,
                            ptr::null_mut(),
                            crate::call::ClassBrand::None,
                        )
                        .ok()
                        .unwrap();
                        for i in 0..500 {
                            let r =
                                cx.call(f, Local::undefined(), &[Local::int32(tid * 1000 + i)])?;
                            assert_eq!(r.as_int32(), Some(tid * 1000 + i + 1));
                        }
                        Ok(())
                    })
                    .unwrap();
                    crate::gone();
                })
                .unwrap()
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
}

#[test]
#[cfg(not(miri))]
fn get_cb_info_all_room_and_argc_combinations_and_construct() {
    use crate::abi::functions::{napi_get_cb_info, napi_get_new_target};
    use crate::abi::numbers::{napi_create_int32, napi_get_value_int32};
    use crate::types::Out;
    use core::ptr;

    unsafe extern "C-unwind" fn check_cb(env: EnvPtr, info: Value) -> Value {
        // SAFETY: valid C API calls on live `env` and `info`.
        unsafe {
            // Query exact argc with argv == NULL.
            let mut actual_argc = 99usize;
            assert_eq!(
                napi_get_cb_info(
                    env,
                    info,
                    Out::from_raw(&raw mut actual_argc),
                    Out::from_raw(ptr::null_mut()),
                    Out::from_raw(ptr::null_mut()),
                    Out::from_raw(ptr::null_mut()),
                ),
                Status::OK
            );
            // argv != NULL with argc == NULL must return INVALID_ARG.
            let mut dummy = [ptr::null_mut(); 1];
            assert_eq!(
                napi_get_cb_info(
                    env,
                    info,
                    Out::from_raw(ptr::null_mut()),
                    Out::from_raw(dummy.as_mut_ptr()),
                    Out::from_raw(ptr::null_mut()),
                    Out::from_raw(ptr::null_mut()),
                ),
                Status::INVALID_ARG
            );
            // Test every `room` in 0..=6 (both fast unrolled <=4 and slow >4 paths).
            for room in 0..=6usize {
                let sentinel = ptr::without_provenance_mut(0xdead);
                let mut argv = [sentinel; 7];
                let mut argc = room;
                let mut this_arg = ptr::null_mut();
                let mut data = ptr::null_mut();
                assert_eq!(
                    napi_get_cb_info(
                        env,
                        info,
                        Out::from_raw(&raw mut argc),
                        Out::from_raw(argv.as_mut_ptr()),
                        Out::from_raw(&raw mut this_arg),
                        Out::from_raw(&raw mut data),
                    ),
                    Status::OK
                );
                assert_eq!(argc, actual_argc);
                assert_eq!(data.addr(), 0x1234);
                assert!(!this_arg.is_null());
                // Check untouched guard slot beyond `room`.
                assert_eq!(argv[room], sentinel);
                let copy = room.min(actual_argc);
                for (i, &slot) in argv.iter().enumerate().take(copy) {
                    let mut n = -1i32;
                    assert_eq!(
                        napi_get_value_int32(env, slot, Out::from_raw(&raw mut n)),
                        Status::OK
                    );
                    assert_eq!(n, (i as i32) * 10 + 7);
                }
                for &slot in argv.iter().take(room).skip(copy) {
                    // Remaining slots must be filled with `undefined` (not int32, not sentinel).
                    assert_ne!(slot, sentinel);
                    let mut n = 0i32;
                    assert_eq!(
                        napi_get_value_int32(env, slot, Out::from_raw(&raw mut n)),
                        Status::NUMBER_EXPECTED
                    );
                }
            }
            let mut nt = ptr::null_mut();
            assert_eq!(
                napi_get_new_target(env, info, Out::from_raw(&raw mut nt)),
                Status::OK
            );
            let mut out = ptr::null_mut();
            let flag = if nt.is_null() {
                actual_argc as i32
            } else {
                1000 + actual_argc as i32
            };
            assert_eq!(
                napi_create_int32(env, flag, Out::from_raw(&raw mut out)),
                Status::OK
            );
            out
        }
    }

    let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    iso.with_cx(|cx| {
        let (_, env) = state(cx);
        let f = crate::call::new_function(
            cx,
            env,
            check_cb,
            ptr::without_provenance_mut(0x1234),
            crate::call::ClassBrand::None,
        )
        .ok()
        .unwrap();
        for argc in 0..=6usize {
            let mut arg_buf = [Local::undefined(); 6];
            for (i, slot) in arg_buf.iter_mut().enumerate().take(argc) {
                *slot = Local::int32((i as i32) * 10 + 7);
            }
            let args = &arg_buf[..argc];
            let r = cx.call(f, Local::undefined(), args)?;
            assert_eq!(r.as_int32(), Some(argc as i32));
            // Construct call returns `this` (object) when callback returns a primitive, while
            // verifying `new_target` was non-null inside `trampoline_construct`.
            let o = cx.construct(f, args, f)?;
            assert!(o.is_object());
        }
        Ok(())
    })
    .unwrap();
    crate::gone();
}

#[test]
#[cfg(not(miri))]
fn reused_slot_after_teardown_never_invokes_replacement_callback() {
    use core::ptr;
    use std::sync::atomic::{AtomicU32, Ordering};

    static REPLACEMENT_CALLS: AtomicU32 = AtomicU32::new(0);
    REPLACEMENT_CALLS.store(0, Ordering::SeqCst);

    unsafe extern "C-unwind" fn old_cb(_: EnvPtr, _: Value) -> Value {
        ptr::null_mut()
    }
    unsafe extern "C-unwind" fn replacement_cb(_: EnvPtr, _: Value) -> Value {
        REPLACEMENT_CALLS.fetch_add(1, Ordering::SeqCst);
        ptr::null_mut()
    }

    let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    let (stale_fn, stale_id) = iso
        .with_cx(|cx| {
            let (st1, env1) = state(cx);
            // Allocate slot 0, remove it to trigger slot reuse, then create a live JS function
            // occupying the reused slot 0 in State 1.
            let (id0, _) = st1
                .functions
                .insert(env1, old_cb, ptr::null_mut(), crate::call::ClassBrand::None)
                .unwrap();
            let _ = st1.functions.remove(id0);
            let f_reused = crate::call::new_function(
                cx,
                env1,
                old_cb,
                ptr::null_mut(),
                crate::call::ClassBrand::None,
            )
            .ok()
            .unwrap();
            Ok((cx.new_global(f_reused), id0))
        })
        .unwrap();

    // Forget State 1 while `stale_fn` (occupying reused slot 0) is still alive in the isolate.
    crate::gone();

    // Create State 2 on the same isolate and populate slot 0 with a replacement callback.
    iso.with_cx(|cx| {
        let (st2, env2) = state(cx);
        let f_new = crate::call::new_function(
            cx,
            env2,
            replacement_cb,
            ptr::without_provenance_mut(0x9999),
            crate::call::ClassBrand::None,
        )
        .ok()
        .unwrap();

        // Calling the stale JS function from State 1 must throw TypeError and NEVER invoke
        // State 2's replacement callback at slot 0.
        let stale = cx.global_value(stale_fn).unwrap();
        let err = cx.call(stale, Local::undefined(), &[]).unwrap_err();
        let _ = cx.catch_exception(err)?;
        assert_eq!(REPLACEMENT_CALLS.load(Ordering::SeqCst), 0);

        // Stale weak cleanup from State 1 must not remove State 2's live function at slot 0.
        assert!(st2.functions.remove(stale_id).is_none());
        let _ = cx.call(f_new, Local::undefined(), &[])?;
        assert_eq!(REPLACEMENT_CALLS.load(Ordering::SeqCst), 1);
        Ok(())
    })
    .unwrap();
    crate::gone();
}

#[test]
#[cfg(not(miri))]
fn cross_isolate_dlopen_constructor_cannot_mix_handle_blocks() {
    use crate::abi::numbers::napi_create_int32;
    use crate::abi::objects::napi_get_global;
    use crate::types::Out;
    use core::ptr;

    let mut iso1 = Isolate::new(IsolateConfig::default()).unwrap();
    let mut iso2 = Isolate::new(IsolateConfig::default()).unwrap();

    let (env1_ptr, top1_before) = iso1
        .with_cx(|cx1| {
            let (st1, env1) = state(cx1);
            assert!(AddonState::current_for(cx1).is_some());
            let mut out = ptr::null_mut();
            let s = st1.with_cx(cx1, || {
                // SAFETY: live `env1` paired with its own isolate `cx1`.
                unsafe { napi_get_global(env1.as_ptr(), Out::from_raw(&raw mut out)) }
            });
            assert_eq!(s, Status::OK);
            assert!(!out.is_null());
            let top = st1.handle_top(cx1);
            Ok((env1.as_ptr(), top))
        })
        .unwrap();

    // While Isolate 1 still owns thread-local `CURRENT`, Isolate 2 runs the `load_in` constructor
    // guard: `current_for(cx2)` must reject the mismatched state and `without_cx` must prevent any
    // constructor using `env1_ptr` from pairing Isolate 2's `Cx` with Isolate 1's handle block.
    iso2.with_cx(|cx2| {
        assert!(AddonState::current_for(cx2).is_none());
        crate::env::without_cx(|| {
            let mut global_out = ptr::null_mut();
            let mut num_out = ptr::null_mut();
            // SAFETY: testing mismatched-isolate rejection with saved `env1_ptr`.
            unsafe {
                assert_eq!(
                    napi_get_global(env1_ptr, Out::from_raw(&raw mut global_out)),
                    Status::INVALID_ARG
                );
                assert_eq!(
                    napi_create_int32(env1_ptr, 42, Out::from_raw(&raw mut num_out)),
                    Status::INVALID_ARG
                );
            }
            assert!(global_out.is_null());
            assert!(num_out.is_null());
        });
        Ok(())
    })
    .unwrap();

    // Isolate 1's handle stack must be completely untouched.
    iso1.with_cx(|cx1| {
        let st1 = AddonState::current_for(cx1).unwrap();
        assert_eq!(st1.handle_top(cx1), top1_before);
        Ok(())
    })
    .unwrap();
    crate::gone();
}

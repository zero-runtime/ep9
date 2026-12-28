//! What an addon can do to a runtime, with functions of this crate in the place of a library.

use core::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use ep9_vm::{Cx, Isolate, IsolateConfig, JsObject, JsResult, Local};

use crate::env::{AddonState, Env, current, current_env, id_ptr, without_cx};
use crate::fp;
use crate::seam::Host;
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
            let work = threads::new_work(env, execute, None, core::ptr::null_mut());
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

//! A native addon for `tests/addons.rs`: the 4 ways of Node-API to call back later, for `node:async_hooks`. The shape is
//! the one of `basic.rs`.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};

type Env = *mut c_void;
type Value = *mut c_void;
type Info = *mut c_void;
type Callback = unsafe extern "C-unwind" fn(Env, Info) -> Value;

#[cfg(unix)]
unsafe fn find(name: &CStr) -> *mut c_void {
    unsafe extern "C" {
        fn dlopen(file: *const c_char, flags: i32) -> *mut c_void;
        fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    unsafe { dlsym(dlopen(null(), 1), name.as_ptr()) }
}

#[cfg(windows)]
unsafe fn find(name: &CStr) -> *mut c_void {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(library: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    unsafe { GetProcAddress(GetModuleHandleW(null()), name.as_ptr()) }
}

macro_rules! napi {
    ($(fn $name:ident($($a:ident: $t:ty),*);)*) => {$(
        #[allow(clippy::too_many_arguments)]
        unsafe fn $name($($a: $t),*) -> i32 {
            const NAME: &CStr = match CStr::from_bytes_with_nul(concat!(stringify!($name), "\0").as_bytes()) {
                Ok(n) => n,
                Err(_) => panic!(),
            };
            static FOUND: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
            let mut f = FOUND.load(Ordering::Relaxed);
            if f.is_null() {
                f = unsafe { find(NAME) };
                assert!(!f.is_null(), "{NAME:?} is not in the program");
                FOUND.store(f, Ordering::Relaxed);
            }
            unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($t),*) -> i32>(f)($($a),*) }
        }
    )*};
}

type Call = unsafe extern "C" fn(Env, *mut c_void, *mut c_void);
type Complete = unsafe extern "C" fn(Env, i32, *mut c_void);
type CallJs = unsafe extern "C" fn(Env, Value, *mut c_void, *mut c_void);

napi! {
    fn napi_create_function(env: Env, name: *const u8, length: usize, f: Callback, data: *mut c_void, out: *mut Value);
    fn napi_set_named_property(env: Env, o: Value, name: *const c_char, v: Value);
    fn napi_get_cb_info(env: Env, info: Info, argc: *mut usize, argv: *mut Value, this: *mut Value, data: *mut *mut c_void);
    fn napi_create_string_utf8(env: Env, text: *const u8, length: usize, out: *mut Value);
    fn napi_create_double(env: Env, v: f64, out: *mut Value);
    fn napi_get_value_double(env: Env, v: Value, out: *mut f64);
    fn napi_get_undefined(env: Env, out: *mut Value);
    fn napi_call_function(env: Env, this: Value, f: Value, argc: usize, argv: *const Value, out: *mut Value);
    fn napi_create_reference(env: Env, v: Value, count: u32, out: *mut *mut c_void);
    fn napi_get_reference_value(env: Env, r: *mut c_void, out: *mut Value);
    fn napi_delete_reference(env: Env, r: *mut c_void);
    fn napi_async_init(env: Env, resource: Value, name: Value, out: *mut *mut c_void);
    fn napi_async_destroy(env: Env, context: *mut c_void);
    fn napi_make_callback(env: Env, context: *mut c_void, this: Value, f: Value, argc: usize, argv: *const Value, out: *mut Value);
    fn napi_open_callback_scope(env: Env, resource: Value, context: *mut c_void, out: *mut *mut c_void);
    fn napi_close_callback_scope(env: Env, scope: *mut c_void);
    fn napi_create_async_work(env: Env, resource: Value, name: Value, execute: unsafe extern "C" fn(Env, *mut c_void), complete: Complete, data: *mut c_void, out: *mut *mut c_void);
    fn napi_queue_async_work(env: Env, work: *mut c_void);
    fn napi_delete_async_work(env: Env, work: *mut c_void);
    fn napi_create_threadsafe_function(env: Env, f: Value, resource: Value, name: Value, room: usize, threads: usize, data: *mut c_void, end: Option<Call>, context: *mut c_void, call: Option<CallJs>, out: *mut *mut c_void);
    fn napi_call_threadsafe_function(f: *mut c_void, data: *mut c_void, wait: i32);
    fn napi_release_threadsafe_function(f: *mut c_void, mode: i32);
}

unsafe fn args<const N: usize>(env: Env, info: Info) -> [Value; N] {
    let (mut argc, mut argv) = (N, [null_mut(); N]);
    unsafe { napi_get_cb_info(env, info, &mut argc, argv.as_mut_ptr(), null_mut(), null_mut()) };
    argv
}

unsafe fn text(env: Env, s: &str) -> Value {
    let mut out = null_mut();
    unsafe { napi_create_string_utf8(env, s.as_ptr(), s.len(), &mut out) };
    out
}

/// The number of a context, as a JS value and back.
unsafe fn give(env: Env, id: *mut c_void) -> Value {
    let mut out = null_mut();
    unsafe { napi_create_double(env, Box::into_raw(Box::new(id)) as usize as f64, &mut out) };
    out
}

unsafe fn take(env: Env, v: Value) -> *mut c_void {
    let mut n = 0.0;
    unsafe {
        napi_get_value_double(env, v, &mut n);
        *(n as usize as *const *mut c_void)
    }
}

/// `init(resource)`
unsafe extern "C-unwind" fn init(env: Env, info: Info) -> Value {
    unsafe {
        let [resource] = args(env, info);
        let mut id = null_mut();
        napi_async_init(env, resource, text(env, "ADDON"), &mut id);
        give(env, id)
    }
}

/// `destroy(context)`
unsafe extern "C-unwind" fn destroy(env: Env, info: Info) -> Value {
    unsafe {
        let [id] = args(env, info);
        napi_async_destroy(env, take(env, id));
        null_mut()
    }
}

/// `make(context, this, f)`: the result of `f`
unsafe extern "C-unwind" fn make(env: Env, info: Info) -> Value {
    unsafe {
        let [id, this, f] = args(env, info);
        let mut out = null_mut();
        napi_make_callback(env, take(env, id), this, f, 0, null(), &mut out);
        out
    }
}

/// `scope(context, f)`: `f()` in a callback scope
unsafe extern "C-unwind" fn scope(env: Env, info: Info) -> Value {
    unsafe {
        let [id, f] = args(env, info);
        let (mut scope, mut undefined, mut out) = (null_mut(), null_mut(), null_mut());
        napi_get_undefined(env, &mut undefined);
        napi_open_callback_scope(env, null_mut(), take(env, id), &mut scope);
        napi_call_function(env, undefined, f, 0, null(), &mut out);
        napi_close_callback_scope(env, scope);
        out
    }
}

struct Work {
    work: *mut c_void,
    f: *mut c_void,
}

unsafe extern "C" fn nothing(_: Env, _: *mut c_void) {}

unsafe extern "C" fn complete(env: Env, _: i32, data: *mut c_void) {
    unsafe {
        let w = Box::from_raw(data.cast::<Work>());
        let (mut f, mut undefined, mut out) = (null_mut(), null_mut(), null_mut());
        napi_get_undefined(env, &mut undefined);
        napi_get_reference_value(env, w.f, &mut f);
        napi_call_function(env, undefined, f, 0, null(), &mut out);
        napi_delete_reference(env, w.f);
        napi_delete_async_work(env, w.work);
    }
}

/// `work(f)`: `f()` at the end of an async work
unsafe extern "C-unwind" fn work(env: Env, info: Info) -> Value {
    unsafe {
        let [f] = args(env, info);
        let w = Box::into_raw(Box::new(Work {
            work: null_mut(),
            f: null_mut(),
        }));
        napi_create_reference(env, f, 1, &mut (*w).f);
        let name = text(env, "WORK");
        napi_create_async_work(env, null_mut(), name, nothing, complete, w.cast(), &mut (*w).work);
        napi_queue_async_work(env, (*w).work);
        null_mut()
    }
}

/// `thread(f)`: `f()` 2 times from another thread
unsafe extern "C-unwind" fn thread(env: Env, info: Info) -> Value {
    unsafe {
        let [f] = args(env, info);
        let mut id = null_mut();
        let name = text(env, "THREAD");
        napi_create_threadsafe_function(env, f, null_mut(), name, 0, 1, null_mut(), None, null_mut(), None, &mut id);
        let id = id as usize;
        std::thread::spawn(move || {
            let id = id as *mut c_void;
            napi_call_threadsafe_function(id, null_mut(), 1);
            napi_call_threadsafe_function(id, null_mut(), 1);
            napi_release_threadsafe_function(id, 0);
        });
        null_mut()
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_register_module_v1(env: Env, exports: Value) -> Value {
    let list: [(&CStr, Callback); 6] = [
        (c"init", init),
        (c"destroy", destroy),
        (c"make", make),
        (c"scope", scope),
        (c"work", work),
        (c"thread", thread),
    ];
    for (name, f) in list {
        unsafe {
            let mut v = null_mut();
            let length = name.count_bytes();
            napi_create_function(env, name.as_ptr().cast(), length, f, null_mut(), &mut v);
            napi_set_named_property(env, exports, name.as_ptr(), v);
        }
    }
    exports
}

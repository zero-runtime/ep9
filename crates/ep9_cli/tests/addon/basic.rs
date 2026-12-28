//! A native addon for `tests/addons.rs`, which builds it with `rustc`. It finds the functions of Node-API in
//! the program that loads it, as napi-rs does, so node can load it too.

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

napi! {
    fn napi_create_function(env: Env, name: *const u8, length: usize, f: Callback, data: *mut c_void, out: *mut Value);
    fn napi_set_named_property(env: Env, o: Value, name: *const c_char, v: Value);
    fn napi_get_cb_info(env: Env, info: Info, argc: *mut usize, argv: *mut Value, this: *mut Value, data: *mut *mut c_void);
    fn napi_get_value_double(env: Env, v: Value, out: *mut f64);
    fn napi_create_double(env: Env, v: f64, out: *mut Value);
    fn napi_throw_type_error(env: Env, code: *const c_char, text: *const c_char);
    fn napi_create_string_utf8(env: Env, text: *const u8, length: usize, out: *mut Value);
    fn napi_get_value_string_utf8(env: Env, v: Value, buffer: *mut u8, size: usize, length: *mut usize);
    fn napi_create_buffer_copy(env: Env, length: usize, from: *const u8, data: *mut *mut u8, out: *mut Value);
    fn napi_get_buffer_info(env: Env, v: Value, data: *mut *mut u8, length: *mut usize);
}

unsafe extern "C-unwind" fn add(env: Env, info: Info) -> Value {
    unsafe {
        let (mut argc, mut argv) = (2, [null_mut(); 2]);
        napi_get_cb_info(env, info, &mut argc, argv.as_mut_ptr(), null_mut(), null_mut());
        let (mut a, mut b) = (0.0, 0.0);
        if napi_get_value_double(env, argv[0], &mut a) != 0
            || napi_get_value_double(env, argv[1], &mut b) != 0
        {
            napi_throw_type_error(env, c"ERR_ADD".as_ptr(), c"two numbers, please".as_ptr());
            return null_mut();
        }
        let mut sum = null_mut();
        napi_create_double(env, a + b, &mut sum);
        sum
    }
}

unsafe extern "C-unwind" fn noop(_: Env, _: Info) -> Value {
    null_mut()
}

/// The text back: at most 1 KiB of it.
unsafe extern "C-unwind" fn text(env: Env, info: Info) -> Value {
    unsafe {
        let (mut argc, mut v, mut bytes, mut length) = (1, null_mut(), [0u8; 1100], 0);
        napi_get_cb_info(env, info, &mut argc, &mut v, null_mut(), null_mut());
        napi_get_value_string_utf8(env, v, bytes.as_mut_ptr(), bytes.len(), &mut length);
        let mut out = null_mut();
        napi_create_string_utf8(env, bytes.as_ptr(), length, &mut out);
        out
    }
}

/// A new Buffer with the bytes of the given one.
unsafe extern "C-unwind" fn copy(env: Env, info: Info) -> Value {
    unsafe {
        let (mut argc, mut v, mut from, mut length) = (1, null_mut(), null_mut(), 0);
        napi_get_cb_info(env, info, &mut argc, &mut v, null_mut(), null_mut());
        napi_get_buffer_info(env, v, &mut from, &mut length);
        let (mut to, mut out) = (null_mut(), null_mut());
        napi_create_buffer_copy(env, length, from, &mut to, &mut out);
        out
    }
}

/// A panic that leaves the addon.
unsafe extern "C-unwind" fn unwind(_: Env, _: Info) -> Value {
    panic!("of the addon")
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_register_module_v1(env: Env, exports: Value) -> Value {
    let list: [(&CStr, Callback); 5] = [
        (c"add", add),
        (c"noop", noop),
        (c"text", text),
        (c"copy", copy),
        (c"unwind", unwind),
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

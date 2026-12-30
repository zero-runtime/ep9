//! A native addon for `tests/addons_library.rs`, which builds it with `rustc`. Its entry point is a function of the
//! program that loads it: the file `AT` has the address.

use std::ffi::c_void;

type Entry = unsafe extern "C-unwind" fn(*mut c_void, *mut c_void) -> *mut c_void;

#[unsafe(no_mangle)]
unsafe extern "C-unwind" fn napi_register_module_v1(
    env: *mut c_void,
    exports: *mut c_void,
) -> *mut c_void {
    let at = std::fs::read_to_string(env!("AT")).expect("the file with the address");
    let at: usize = at.trim().parse().expect("an address");
    unsafe { std::mem::transmute::<usize, Entry>(at)(env, exports) }
}

//! A native addon for `tests/addons.rs`, which builds it with `rustc`: the function that gives its version panics.

use std::ffi::c_void;

#[unsafe(no_mangle)]
extern "C-unwind" fn node_api_module_get_api_version_v1() -> i32 {
    panic!("of the version")
}

#[unsafe(no_mangle)]
extern "C-unwind" fn napi_register_module_v1(_: *mut c_void, exports: *mut c_void) -> *mut c_void {
    exports
}

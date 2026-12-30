//! The runtime: versions, the module record.

use crate::call::{basic, js};
use crate::types::{EnvPtr, Module, NodeVersion, Out, Status, VERSION, Value};

/// The version of node whose behaviour ep9 has (`process.version`).
struct Shared(NodeVersion);

// SAFETY: a constant; its pointer leads to a C string constant.
unsafe impl Sync for Shared {}

static NODE_VERSION: Shared = Shared(NodeVersion {
    major: 24,
    minor: 22,
    patch: 1,
    release: c"node".as_ptr(),
});

/// Old addons call it from a constructor of the library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_module_register(module: *const Module) {
    crate::loader::register(module);
}

/// No function of Node-API: an addon for the C++ interface of V8 (nan) calls it from a constructor of the library. A
/// program that lacks it ends there (Linux: "symbol lookup error"); with it the load is an error that JS can catch.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_module_register(_module: *const core::ffi::c_void) {
    crate::loader::register_old();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_version(env: EnvPtr, result: Out<u32>) -> Status {
    basic(env, |_| {
        result.need()?.set(VERSION.unsigned_abs());
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_node_version(
    env: EnvPtr,
    version: Out<*const NodeVersion>,
) -> Status {
    basic(env, |_| {
        version.need()?.set(&raw const NODE_VERSION.0);
        Ok(())
    })
}

/// `process.on('uncaughtException')`, or the end of the program.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_fatal_exception(env: EnvPtr, err: Value) -> Status {
    js(env, |cx, env| {
        let e = env.value(cx, err)?;
        env.st().host.uncaught(cx, e)?;
        Ok(())
    })
}

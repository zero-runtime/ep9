//! Libraries: open, find the entry point (node: `DLOpen`, `node_module_register`).
//!
//! ```text
//!  open(file) ──► the system runs the constructors of the library. An old addon calls
//!                 napi_module_register there: PENDING of this thread
//!      │ 1. PENDING is set                       its entry point; REGISTERED remembers it by handle
//!      │ 2. symbol napi_register_module_v1       the entry point, with the version that
//!      │                                         node_api_module_get_api_version_v1 gives
//!      │ 3. REGISTERED has the handle            loaded before: no constructor ran this time
//!      ▼ 4. nothing                              "Module did not self-register"
//! ```
//!
//! A library stays loaded until the process ends: a thread of it can live longer than its runtime.

use core::cell::Cell;
use core::ffi::CStr;
use core::ptr;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use crate::types::{GetVersion, Init, Module};

#[cfg(any(windows, test))]
mod pe;
#[cfg_attr(unix, path = "loader/unix.rs")]
#[cfg_attr(windows, path = "loader/windows.rs")]
mod sys;

#[cfg(windows)]
pub(crate) use sys::end_process;

const ENTRY: &CStr = c"napi_register_module_v1";
const GET_VERSION: &CStr = c"node_api_module_get_api_version_v1";

/// The version of an addon that names none.
const OLD_VERSION: i32 = 8;

thread_local! {
    /// The module that a constructor of the library that is being opened registered.
    static PENDING: Cell<*const Module> = const { Cell::new(ptr::null()) };
    /// The library that is being opened is an addon for the C++ interface of V8.
    static OLD: Cell<bool> = const { Cell::new(false) };
}

/// The entry points that `napi_module_register` gave, by the handle of the library.
static REGISTERED: Mutex<Option<HashMap<usize, Option<Init>>>> = Mutex::new(None);

/// The entry point of an addon.
pub(crate) struct Found {
    /// `None`: it registered itself without one.
    pub(crate) init: Option<Init>,
    pub(crate) version: i32,
}

/// `napi_module_register`: a constructor of a library calls it.
pub(crate) fn register(module: *const Module) {
    PENDING.set(module);
}

/// `node_module_register`: a constructor of an addon for the C++ interface of V8 calls it.
pub(crate) fn register_old() {
    OLD.set(true);
}

/// Opens `file`. `Err`: the text of node's `ERR_DLOPEN_FAILED`.
pub(crate) fn open(file: &Path, flags: i32) -> Result<Found, String> {
    // One library at a time, as in node: another thread that opens the same one finds its record.
    let mut registered = REGISTERED.lock().unwrap_or_else(PoisonError::into_inner);
    PENDING.set(ptr::null());
    OLD.set(false);
    let library = sys::open(file, flags)?;
    let pending = PENDING.replace(ptr::null());
    // SAFETY: the record that the library gave to `napi_module_register`: a static of the library, which
    // is loaded.
    if let Some(m) = unsafe { pending.as_ref() } {
        let init = m.nm_register_func;
        registered.get_or_insert_default().insert(library, init);
        return Ok(Found {
            init,
            version: OLD_VERSION,
        });
    }
    if let Some(entry) = sys::symbol(library, ENTRY) {
        // SAFETY: the symbol of this name is a function of this type (`NAPI_MODULE_INIT`).
        let init = unsafe { core::mem::transmute::<ptr::NonNull<()>, Init>(entry) };
        let version = sys::symbol(library, GET_VERSION).map_or(OLD_VERSION, |f| {
            // SAFETY: as above; the function takes nothing and gives a constant.
            unsafe { core::mem::transmute::<ptr::NonNull<()>, GetVersion>(f)() }
        });
        return Ok(Found {
            init: Some(init),
            version,
        });
    }
    match registered.as_ref().and_then(|r| r.get(&library)) {
        Some(init) => Ok(Found {
            init: *init,
            version: OLD_VERSION,
        }),
        None if OLD.get() => Err(format!(
            "The module '{}' uses the C++ interface of V8, which ep9 does not have. It needs a version for Node-API.",
            file.display()
        )),
        None => Err(format!(
            "Module did not self-register: '{}'.",
            file.display()
        )),
    }
}

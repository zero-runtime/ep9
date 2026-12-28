//! `dlopen` and `dlsym`.

use core::ffi::{CStr, c_void};
use core::ptr::NonNull;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// The handle of the library `file`, never 0.
pub(super) fn open(file: &Path, flags: i32) -> Result<usize, String> {
    let Ok(name) = CString::new(file.as_os_str().as_bytes()) else {
        return Err(format!("{}: a path has no NUL", file.display()));
    };
    // SAFETY: a C string that lives through the call. The library runs its constructors here: this is
    // native code of the user's choice, which `seam::Permit` allows.
    let library = unsafe { libc::dlopen(name.as_ptr(), flags) };
    match NonNull::new(library) {
        Some(l) => Ok(l.addr().get()),
        None => Err(error()),
    }
}

fn error() -> String {
    // SAFETY: gives NULL or a C string that stays until the next call of the family on this thread.
    let text = unsafe { libc::dlerror().cast_const() };
    if text.is_null() {
        return "The library could not be loaded".into();
    }
    // SAFETY: not NULL; see above.
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

/// The address of `name` in the library itself or what it loaded.
pub(super) fn symbol(library: usize, name: &CStr) -> Option<NonNull<()>> {
    let library = core::ptr::with_exposed_provenance_mut::<c_void>(library);
    // SAFETY: a handle of `open`, which nobody closes, and a C string.
    NonNull::new(unsafe { libc::dlsym(library, name.as_ptr()) }).map(NonNull::cast)
}

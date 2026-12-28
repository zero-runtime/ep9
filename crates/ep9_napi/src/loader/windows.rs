//! `LoadLibraryExW` and `GetProcAddress`, as libuv's `uv_dlopen`.

use core::ffi::CStr;
use core::ptr::{self, NonNull};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

/// The handle of the library `file`, never 0. The error text ends with the file name, as in node.
pub(super) fn open(file: &Path, _flags: i32) -> Result<usize, String> {
    if std::fs::read(file).is_ok_and(|bytes| super::pe::imports_node(&bytes)) {
        return Err(format!(
            "{} imports node.exe itself and can only run in it: build it with node-gyp, or link it with a \
             delay-load of node.exe",
            file.display()
        ));
    }
    let wide: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a wide string with a 0 at its end that lives through the call. The library runs its
    // constructors here: native code of the user's choice, which `seam::Permit` allows. The flag makes the
    // system look for the libraries that it needs beside it first.
    let library = unsafe {
        LoadLibraryExW(
            wide.as_ptr(),
            ptr::null_mut(),
            LOAD_WITH_ALTERED_SEARCH_PATH,
        )
    };
    if library.is_null() {
        let e = io::Error::last_os_error();
        // std: "text (os error n)"; node has the text of the system, with its line end.
        let text = e.to_string();
        let text = text.split(" (os error").next().unwrap_or(&text);
        // (the text of ERROR_BAD_EXE_FORMAT has a place for the name, which libuv fills)
        let name = file.display().to_string();
        return Err(format!("{}\r\n{name}", text.replace("%1", &name)));
    }
    Ok(library.expose_provenance())
}

pub(super) fn symbol(library: usize, name: &CStr) -> Option<NonNull<()>> {
    let library = ptr::with_exposed_provenance_mut(library);
    // SAFETY: a handle of `open`, which nobody frees, and a C string.
    let f = unsafe { GetProcAddress(library, name.as_ptr().cast()) }?;
    NonNull::new(f as *mut ())
}

/// Ends the process at once: no destructor of a library runs.
pub(crate) fn end_process(status: u32) -> ! {
    // SAFETY: both calls take no pointer; the handle is the one of this process.
    unsafe { TerminateProcess(GetCurrentProcess(), status) };
    std::process::abort()
}

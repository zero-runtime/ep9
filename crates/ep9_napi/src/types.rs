//! The C types of Node-API version 10 (`js_native_api_types.h`, `node_api_types.h`, node v24.22.1): the
//! form of what crosses the border. Names are ours; the layout is the one of the headers.

use core::ffi::{c_char, c_int, c_uint, c_void};
use core::ptr::NonNull;

use crate::env::Env;
use crate::fail::Fail;

/// `napi_status`. An `i32`, not a Rust enum: the numbers are part of the C API.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Status(pub c_int);

macro_rules! statuses {
    ($($name:ident = $n:literal, $text:expr;)*) => {
        impl Status {
            $(#[allow(dead_code)] // The whole list of the C API; ep9 never gives some of them.
            pub const $name: Status = Status($n);)*

            /// The text of `napi_get_last_error_info`, node's words.
            pub(crate) fn message(self) -> Option<&'static core::ffi::CStr> {
                match self.0 {
                    $($n => $text,)*
                    _ => None,
                }
            }
        }
    };
}

statuses! {
    OK = 0, None;
    INVALID_ARG = 1, Some(c"Invalid argument");
    OBJECT_EXPECTED = 2, Some(c"An object was expected");
    STRING_EXPECTED = 3, Some(c"A string was expected");
    NAME_EXPECTED = 4, Some(c"A string or symbol was expected");
    FUNCTION_EXPECTED = 5, Some(c"A function was expected");
    NUMBER_EXPECTED = 6, Some(c"A number was expected");
    BOOLEAN_EXPECTED = 7, Some(c"A boolean was expected");
    ARRAY_EXPECTED = 8, Some(c"An array was expected");
    GENERIC_FAILURE = 9, Some(c"Unknown failure");
    PENDING_EXCEPTION = 10, Some(c"An exception is pending");
    CANCELLED = 11, Some(c"The async work item was cancelled");
    ESCAPE_CALLED_TWICE = 12, Some(c"napi_escape_handle already called on scope");
    HANDLE_SCOPE_MISMATCH = 13, Some(c"Invalid handle scope usage");
    CALLBACK_SCOPE_MISMATCH = 14, Some(c"Invalid callback scope usage");
    QUEUE_FULL = 15, Some(c"Thread-safe function queue is full");
    CLOSING = 16, Some(c"Thread-safe function handle is closing");
    BIGINT_EXPECTED = 17, Some(c"A bigint was expected");
    DATE_EXPECTED = 18, Some(c"A date was expected");
    ARRAYBUFFER_EXPECTED = 19, Some(c"An arraybuffer was expected");
    DETACHABLE_ARRAYBUFFER_EXPECTED = 20, Some(c"A detachable arraybuffer was expected");
    WOULD_DEADLOCK = 21, Some(c"Main thread would deadlock");
    NO_EXTERNAL_BUFFERS_ALLOWED = 22, Some(c"External buffers are not allowed");
    CANNOT_RUN_JS = 23, Some(c"Cannot run JavaScript");
}

/// `NAPI_AUTO_LENGTH`: the text ends at its first 0.
pub const AUTO_LENGTH: usize = usize::MAX;

/// `NAPI_VERSION_EXPERIMENTAL`.
pub const EXPERIMENTAL: i32 = i32::MAX;

/// The newest version of Node-API that this crate has.
pub const VERSION: i32 = 10;

/// What the pointers of the C API that hide something lead to. Nothing here reads through one.
#[repr(C)]
pub struct Hidden {
    _none: [u8; 0],
}

/// `napi_env`: the address of an [`Env`], or anything that an addon made up. `env::current` decides.
pub type EnvPtr = *mut Env;
/// `napi_value`: the address of a slot of the handle stack ([`Env::value`] tests it), or NULL.
pub type Value = *mut Hidden;
/// `napi_callback_info`: the number of a running call (`call::CallInfo`).
pub type InfoPtr = *mut Hidden;
/// `napi_ref`, `napi_deferred`, `napi_handle_scope`, `napi_async_work` and the like: an id ([`crate::slab`])
/// in the form of a pointer.
pub type Id = *mut Hidden;
/// A pointer of the addon that ep9 carries and never reads.
pub type Data = *mut c_void;

// Functions of an addon. "unwind": an exception of C++ that leaves one is no undefined behaviour; it ends the
// process (`crate::call::guarded`).
pub type CCallback = unsafe extern "C-unwind" fn(EnvPtr, InfoPtr) -> Value;
pub type Finalize = unsafe extern "C-unwind" fn(EnvPtr, Data, Data);
pub type CleanupHook = unsafe extern "C-unwind" fn(Data);
pub type AsyncCleanupHook = unsafe extern "C-unwind" fn(Id, Data);
pub type Execute = unsafe extern "C-unwind" fn(EnvPtr, Data);
pub type Complete = unsafe extern "C-unwind" fn(EnvPtr, Status, Data);
pub type CallJs = unsafe extern "C-unwind" fn(EnvPtr, Value, Data, Data);
pub type Init = unsafe extern "C-unwind" fn(EnvPtr, Value) -> Value;
/// `node_api_noenv_finalize`
pub type LastFinalize = unsafe extern "C-unwind" fn(Data, Data);
pub type GetVersion = unsafe extern "C-unwind" fn() -> i32;

/// `napi_property_attributes` (bits).
pub mod attr {
    pub const WRITABLE: i32 = 1;
    pub const ENUMERABLE: i32 = 1 << 1;
    pub const CONFIGURABLE: i32 = 1 << 2;
    pub const STATIC: i32 = 1 << 10;
}

/// `napi_property_descriptor`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PropertyItem {
    pub utf8name: *const c_char,
    pub name: Value,
    pub method: Option<CCallback>,
    pub getter: Option<CCallback>,
    pub setter: Option<CCallback>,
    pub value: Value,
    pub attributes: c_int,
    pub data: Data,
}

impl PropertyItem {
    pub(crate) fn has(&self, bit: i32) -> bool {
        self.attributes & bit != 0
    }
}

/// `napi_extended_error_info`.
#[repr(C)]
pub struct ErrorInfo {
    pub error_message: *const c_char,
    pub engine_reserved: *mut c_void,
    pub engine_error_code: u32,
    pub error_code: Status,
}

/// `napi_type_tag`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TypeTag {
    pub lower: u64,
    pub upper: u64,
}

/// `napi_node_version`.
#[repr(C)]
pub struct NodeVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub release: *const c_char,
}

/// `napi_module`: what `napi_module_register` gets.
#[repr(C)]
pub struct Module {
    pub nm_version: c_int,
    pub nm_flags: c_uint,
    pub nm_filename: *const c_char,
    pub nm_register_func: Option<Init>,
    pub nm_modname: *const c_char,
    pub nm_priv: *mut c_void,
    pub reserved: [*mut c_void; 4],
}

/// A pointer parameter where a function of the C API writes one result.
///
/// The C API says: NULL, or valid for one write of `T`. Nothing can test the second half, for node as
/// for ep9; every exported function has it in its contract ([`crate::abi`]), so the one `unsafe` write
/// is here.
#[repr(transparent)]
pub struct Out<T>(*mut T);

/// An [`Out`] that is not NULL.
pub(crate) struct Place<T>(NonNull<T>);

impl<T> Out<T> {
    #[cfg(test)]
    pub(crate) fn from_raw(p: *mut T) -> Out<T> {
        Out(p)
    }

    /// CHECK_ARG of node: NULL is an invalid argument.
    #[inline(always)]
    pub(crate) fn need(&self) -> Result<Place<T>, Fail> {
        self.get().ok_or(Fail::ARG)
    }

    /// `None`: NULL, where the C API allows it.
    #[inline(always)]
    pub(crate) fn get(&self) -> Option<Place<T>> {
        NonNull::new(self.0).map(Place)
    }

    /// Writes `v` if the addon asked for it.
    #[inline(always)]
    pub(crate) fn give(&self, v: T) {
        if let Some(p) = self.get() {
            p.set(v);
        }
    }

    #[inline(always)]
    pub(crate) fn is_null(&self) -> bool {
        self.0.is_null()
    }
}

impl<T> Place<T> {
    #[inline(always)]
    pub(crate) fn as_ptr(&self) -> *mut T {
        self.0.as_ptr()
    }

    #[inline(always)]
    pub(crate) fn set(&self, v: T) {
        // SAFETY: the contract of the C API (`Out`): not NULL here, so valid for one write.
        unsafe { self.0.write(v) }
    }

    /// The first of `len` places in a row (an out buffer): the slice of them.
    ///
    /// # Safety
    /// The addon said that `len` values of `T` fit at this address, and nothing else reads or writes
    /// them while the slice lives.
    #[inline(always)]
    pub(crate) unsafe fn slice<'a>(&self, len: usize) -> &'a mut [T] {
        // SAFETY: caller contract.
        unsafe { core::slice::from_raw_parts_mut(self.0.as_ptr(), len) }
    }
}

impl<T: Copy> Place<T> {
    /// What stands there, for a parameter that goes both ways.
    #[inline(always)]
    pub(crate) fn read(&self) -> T {
        // SAFETY: the contract of the C API: an [in-out] pointer is valid for a read too.
        unsafe { self.0.read() }
    }
}

/// A pointer parameter that a function of the C API reads: NULL, or valid for reads of the count that
/// comes with it, while the call runs (the contract of [`crate::abi`]).
#[repr(transparent)]
pub struct In<T>(*const T);

impl<T> In<T> {
    /// For a pointer that came inside a structure of the C API: the same contract.
    pub(crate) fn from_ptr(p: *const T) -> In<T> {
        In(p)
    }

    pub(crate) fn cast<U>(self) -> In<U> {
        In(self.0.cast())
    }

    /// The address, for the finalizer of the memory.
    pub(crate) fn as_data(&self) -> Data {
        self.0.cast_mut().cast()
    }
}

impl<T: Copy> In<T> {
    #[inline(always)]
    pub(crate) fn is_null(&self) -> bool {
        self.0.is_null()
    }

    /// The `len` values. NULL with a `len` above 0 is an invalid argument.
    #[inline(always)]
    pub(crate) fn slice<'a>(&self, len: usize) -> Result<&'a [T], Fail> {
        if len == 0 {
            return Ok(&[]);
        }
        if self.0.is_null() || len > isize::MAX as usize / size_of::<T>().max(1) {
            return Err(Fail::ARG);
        }
        // SAFETY: the contract of the C API: not NULL, so valid for reads of `len` values; the slice
        // stays inside this call.
        Ok(unsafe { core::slice::from_raw_parts(self.0, len) })
    }

    pub(crate) fn one(&self) -> Result<T, Fail> {
        self.slice(1).map(|s| s[0])
    }
}

/// A code unit of a text whose end can be a 0.
pub(crate) trait Unit: Copy + PartialEq {
    const END: Self;
}

impl Unit for u8 {
    const END: u8 = 0;
}

impl Unit for u16 {
    const END: u16 = 0;
}

impl<T: Unit> In<T> {
    /// The text: `len` units, or up to the first 0 for [`AUTO_LENGTH`]. NULL gives an empty text only
    /// for a `len` of 0; a length above `INT_MAX` is an invalid argument (node's checks).
    #[inline(always)]
    pub(crate) fn text<'a>(&self, len: usize) -> Result<&'a [T], Fail> {
        if len == AUTO_LENGTH {
            return self.text_auto();
        }
        if len > i32::MAX as usize {
            return Err(Fail::ARG);
        }
        self.slice(len)
    }

    #[inline(never)]
    fn text_auto<'a>(&self) -> Result<&'a [T], Fail> {
        if self.0.is_null() {
            return Err(Fail::ARG);
        }
        let mut n = 0;
        // SAFETY: the contract of the C API: a text of automatic length ends with a 0, so each unit
        // up to it is valid for reads.
        while unsafe { *self.0.add(n) } != T::END {
            n += 1;
        }
        self.slice(n)
    }
}

impl In<u8> {
    /// Reads a NUL-terminated byte string in a single pass, returning `(bytes, is_ascii)`.
    #[inline]
    pub(crate) fn c_bytes_ascii<'a>(&self) -> Result<(&'a [u8], bool), Fail> {
        if self.0.is_null() {
            return Err(Fail::ARG);
        }
        let mut n = 0usize;
        let mut hi = 0u8;
        loop {
            // SAFETY: the contract of the C API: a NUL-terminated text is valid for reads up to its
            // terminating 0 byte.
            let b = unsafe { *self.0.add(n) };
            if b == 0 {
                break;
            }
            hi |= b;
            n += 1;
        }
        Ok((self.slice(n)?, hi < 0x80))
    }
}

const _: () = {
    assert!(size_of::<Out<u8>>() == size_of::<usize>());
    assert!(size_of::<In<u8>>() == size_of::<usize>());
    assert!(size_of::<PropertyItem>() == 64);
    assert!(size_of::<ErrorInfo>() == 24);
};

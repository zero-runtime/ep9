//! Why a function of the C API does not give `napi_ok`.

use ep9_vm::Throw;

use crate::types::Status;

/// The error side of the functions of `crate::abi`.
pub(crate) enum Fail {
    /// `napi_set_last_error(env, status)`.
    Status(Status),
    /// JS code or an internal method threw. The exception becomes the pending exception of the env, and
    /// the answer is `napi_pending_exception`, or the status that node gives at this place.
    Threw(Throw, Status),
    /// The status alone: `napi_get_last_error_info` keeps what it had (node forgets it at a few places).
    Silent(Status),
}

impl Fail {
    pub(crate) const ARG: Fail = Fail::Status(Status::INVALID_ARG);
    /// The handle stack or a table is full, or the system has no memory. V8 ends the process there.
    pub(crate) const FULL: Fail = Fail::Status(Status::GENERIC_FAILURE);

    /// For `map_err`: the throw is caught, but the function answers `status`.
    pub(crate) fn threw(status: Status) -> impl Fn(Throw) -> Fail {
        move |t| Fail::Threw(t, status)
    }
}

impl From<Status> for Fail {
    fn from(s: Status) -> Fail {
        Fail::Status(s)
    }
}

impl From<Throw> for Fail {
    fn from(t: Throw) -> Fail {
        Fail::Threw(t, Status::PENDING_EXCEPTION)
    }
}

pub(crate) type Res<T = ()> = Result<T, Fail>;

/// RETURN_STATUS_IF_FALSE of node.
#[inline(always)]
pub(crate) fn ensure(ok: bool, status: Status) -> Res {
    if ok {
        Ok(())
    } else {
        Err(Fail::Status(status))
    }
}

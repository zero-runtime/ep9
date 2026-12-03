//! The error type of the runtime and the exit statuses (H40 rule A-4: the statuses of the ep9 CLI).

/// The run ended with no error.
pub(crate) const EXIT_OK: u8 = 0;
/// An uncaught error, an unhandled rejection or a compile error of the entry.
pub(crate) const EXIT_JS_ERROR: u8 = 1;
/// A usage or I/O error.
pub(crate) const EXIT_USAGE: u8 = 2;
/// An ep9 bug (a panic, an internal compile error, an isolate that cannot be made).
pub(crate) const EXIT_INTERNAL: u8 = 70;

/// Why a runtime could not start or run its entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RtError {
    /// This thread has a runtime already (rule A-1: one runtime per thread).
    ThreadTaken,
    /// The isolate could not be made.
    Isolate(String),
    /// The entry file could not be read.
    Io(String),
    /// JS ended the run with this exit status: an uncaught error, an unhandled rejection or a
    /// compile error of the entry. The report is written already.
    Js(u8),
}

impl RtError {
    /// The exit status of the error (H40 rule A-4).
    pub fn exit_status(&self) -> u8 {
        match self {
            RtError::ThreadTaken | RtError::Isolate(_) => EXIT_INTERNAL,
            RtError::Io(_) => EXIT_USAGE,
            RtError::Js(status) => *status,
        }
    }
}

impl std::fmt::Display for RtError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RtError::ThreadTaken => f.write_str("this thread has a runtime already"),
            RtError::Isolate(m) => write!(f, "cannot create the isolate: {m}"),
            RtError::Io(m) => f.write_str(m),
            RtError::Js(status) => write!(f, "the program ended with exit status {status}"),
        }
    }
}

impl std::error::Error for RtError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_error_has_the_cli_exit_status() {
        assert_eq!(RtError::ThreadTaken.exit_status(), 70);
        assert_eq!(RtError::Isolate("x".into()).exit_status(), 70);
        assert_eq!(RtError::Io("x".into()).exit_status(), 2);
        assert_eq!(RtError::Js(1).exit_status(), 1);
    }
}

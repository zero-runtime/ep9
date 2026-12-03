//! The per-thread state of a runtime. A host function is a plain fn pointer with no captured
//! state (`HostFn`), so it reaches the loop, the loader and the output through this thread-local.
//! It holds no JS value (rule G-1; H40 rule 3), and no borrow of it lives across a call into JS
//! (rule G-5): the loop and the loader borrow their own state inside each call only.
//!
//! Rule A-1: one runtime per thread. [`install`] fails while one is installed; the runtime's
//! drop removes it (HH-8, a host data slot on the isolate, would replace this thread-local).

use std::cell::RefCell;
use std::io::Write as _;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use crate::error::RtError;
use crate::loop_::Loop;
use crate::module::Loader;
use crate::options::Stdio;

/// What the host functions of a runtime share.
pub(crate) struct Shared {
    pub(crate) lp: Loop,
    pub(crate) loader: Rc<RefCell<Loader>>,
    pub(crate) out: Out,
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<Shared>>> = const { RefCell::new(None) };
}

/// Makes `shared` the runtime of this thread; [`RtError::ThreadTaken`] if one is there.
pub(crate) fn install(shared: Rc<Shared>) -> Result<(), RtError> {
    CURRENT.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_some() {
            return Err(RtError::ThreadTaken);
        }
        *c = Some(shared);
        Ok(())
    })
}

/// True while this thread has a runtime.
pub(crate) fn taken() -> bool {
    CURRENT.with(|c| c.borrow().is_some())
}

/// Removes the runtime of this thread (its drop).
pub(crate) fn uninstall() {
    // Take it out first: the drop of `Shared` then runs with no borrow of the cell.
    let old = CURRENT.with(|c| c.borrow_mut().take());
    drop(old);
}

/// The runtime of this thread. The borrow of the cell ends before this returns.
pub(crate) fn current() -> Option<Rc<Shared>> {
    CURRENT.with(|c| c.borrow().clone())
}

/// Where `print` and the error reports go ([`Stdio`]).
pub(crate) enum Out {
    Inherit,
    Capture(Arc<Mutex<Vec<u8>>>),
}

impl From<Stdio> for Out {
    fn from(s: Stdio) -> Out {
        match s {
            Stdio::Inherit => Out::Inherit,
            Stdio::Capture(buf) => Out::Capture(buf),
        }
    }
}

impl Out {
    /// `print` output. A closed stdout (`ep9rt x.js | head -1`) is not a JS error.
    pub(crate) fn print(&self, bytes: &[u8]) {
        match self {
            Out::Inherit => {
                let _ = std::io::stdout().lock().write_all(bytes);
            }
            Out::Capture(buf) => buf
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend_from_slice(bytes),
        }
    }

    /// One report line (an uncaught error): stdout is flushed first, as the ep9 CLI does.
    pub(crate) fn error_line(&self, text: &str) {
        match self {
            Out::Inherit => {
                let _ = std::io::stdout().flush();
                let _ = writeln!(std::io::stderr().lock(), "{text}");
            }
            Out::Capture(buf) => {
                let mut b = buf.lock().unwrap_or_else(PoisonError::into_inner);
                b.extend_from_slice(text.as_bytes());
                b.push(b'\n');
            }
        }
    }

    pub(crate) fn flush(&self) {
        if let Out::Inherit = self {
            let _ = std::io::stdout().flush();
        }
    }
}

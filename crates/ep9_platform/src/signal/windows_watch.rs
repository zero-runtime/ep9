//! Windows: Ctrl+C, Ctrl+Break and the close of the console as signals, and the size of the console.

use std::io::{Error, ErrorKind, Result};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT,
    GetConsoleScreenBufferInfo, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
    SetConsoleCtrlHandler,
};

use super::{NSIG, SIGBREAK, SIGHUP, SIGINT, SIGWINCH};
use crate::signal::watch::deliver;

/// The signals of `before_end`: none.
pub(crate) const ENDS: &[i32] = &[];

/// Each watcher that is there now.
const NOW: u64 = u64::MAX;

/// The system calls it on a thread of its own, so it may take locks and call the watchers itself. 1: the
/// signal is taken; 0: the next handler gets it, one of the host or the last one, which ends the process.
unsafe extern "system" fn on_console(event: u32) -> i32 {
    match event {
        CTRL_C_EVENT => i32::from(deliver(SIGINT, NOW)),
        CTRL_BREAK_EVENT => i32::from(deliver(SIGBREAK, NOW)),
        CTRL_CLOSE_EVENT if deliver(SIGHUP, NOW) => {
            // Windows ends the process as soon as this returns, and after some seconds in any case: the
            // program gets that time.
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
        _ => 0,
    }
}

/// Nothing to put back: with no watcher `on_console` gives the event to the handlers that were there.
pub(crate) struct Old(());

impl Old {
    pub(crate) fn is_default(&self) -> bool {
        false
    }
}

pub(crate) fn start(sig: i32) -> Result<Old> {
    static HANDLER: AtomicBool = AtomicBool::new(false);
    if !(1..NSIG).contains(&sig) {
        return Err(Error::from(ErrorKind::InvalidInput));
    }
    if matches!(sig, SIGINT | SIGBREAK | SIGHUP) && !HANDLER.swap(true, Ordering::AcqRel) {
        // SAFETY: the function has the form that the call wants and lives as long as the process. It never
        // goes: a call that takes a handler away waits for one that runs, and that of a close never ends.
        if unsafe { SetConsoleCtrlHandler(Some(on_console), 1) } == 0 {
            HANDLER.store(false, Ordering::Release);
            return Err(Error::last_os_error());
        }
    }
    // (the size is asked here, so a change right after the start of the watch counts)
    if sig == SIGWINCH
        && let Some(now) = size()
    {
        let turn = WINDOW.fetch_add(1, Ordering::AcqRel) + 1;
        std::thread::Builder::new()
            .name("ep9-window".into())
            .stack_size(256 << 10)
            .spawn(move || window(turn, now))?;
    }
    Ok(Old(()))
}

/// Counts the starts and stops of the thread below: it ends when this is not its own number.
static WINDOW: AtomicU32 = AtomicU32::new(0);

/// Windows tells a change of the size only to a program that reads the console in raw mode, so this thread
/// asks (only while somebody watches SIGWINCH, and only if there is a console). `now`: the size at the start.
fn window(turn: u32, mut now: (i32, i32)) {
    while WINDOW.load(Ordering::Acquire) == turn {
        std::thread::sleep(Duration::from_millis(200));
        if let Some(new) = size().filter(|s| *s != now) {
            now = new;
            if WINDOW.load(Ordering::Acquire) == turn {
                deliver(SIGWINCH, NOW);
            }
        }
    }
}

/// The columns and rows of the console that stdout or stderr has, as `process.stdout` shows them.
fn size() -> Option<(i32, i32)> {
    [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .into_iter()
        .find_map(|n| {
            let mut i = CONSOLE_SCREEN_BUFFER_INFO::default();
            // SAFETY: `i` lives for the call. A handle that is no console gives an error, and nobody closes
            // the standard handles.
            let ok = unsafe { GetConsoleScreenBufferInfo(GetStdHandle(n), &raw mut i) };
            let rows = i32::from(i.srWindow.Bottom) - i32::from(i.srWindow.Top) + 1;
            (ok != 0).then(|| (i32::from(i.dwSize.X), rows))
        })
}

pub(crate) fn stop(sig: i32, _old: &Old, _own: bool) {
    if sig == SIGWINCH {
        WINDOW.fetch_add(1, Ordering::AcqRel);
    }
}

pub(crate) fn unblock(_sig: i32) -> bool {
    false
}

pub(crate) fn block(_sig: i32) {}

pub(crate) fn block_terminal_stop() -> bool {
    true
}

pub(crate) fn unblock_terminal_stop() {}

pub(crate) fn is_default(_sig: i32) -> bool {
    false
}

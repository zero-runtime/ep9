//! `node:child_process`: `lib/child_process.js` (a port of node's `lib/child_process.js` and of parts of
//! `lib/internal/child_process.js`, MIT) on the host functions here.
//!
//! ```text
//!  spawnSync, execSync, execFileSync ─► n.spawnSync(options) ─► run.rs: this thread waits
//!  spawn, exec, execFile             ─► n.spawn(options)     ─► watch.rs: threads, a handle of the loop
//!     Task::Wake(handle)  ─► [`turn`]       ─► dispatch(child, kind, a, b)      a turn for each event
//!     Task::Close(handle) ─► [`close_turn`] ─► dispatch(child, SHUT, stream)    'close' of a stream
//! ```
//!
//! | Not here | What a call does |
//! |---|---|
//! | `fork`, `stdio: 'ipc'`, `process.send` | an error with that name |
//! | a stream or a pipe for the descriptors from 3 on | an error with that name |
//! | a socket or a pipe object of this process as a stream of the child | the error of a bad `stdio` |
//!
//! Gaps to node: on Windows the first argument (`argv0`) is the path of the program, and a child that
//! is not detached does not end with this process (node puts it into a job object).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod run;
mod watch;
mod windows;

use std::io::{Error, ErrorKind};
use std::time::Duration;

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use self::run::{End, Limits, Options, SIGKILL, Slot, Trouble};
use self::watch::Event;
use super::{buffer, event_target, fs, host_load, k_of, object_of, run_lib, shared};
use crate::keep;
use crate::state::Shared;

pub(crate) use watch::Children;

/// The `K.mods` key of the function that gets the events of the children. Not a module id.
const DISPATCH: &str = "ep9:child_process";

/// Makes `node:child_process`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 11] = [
        ("errors", 0, event_target::host_errors),
        ("load", 1, host_load),
        ("spawnSync", 1, host_spawn_sync),
        ("spawn", 1, host_spawn),
        ("kill", 2, host_kill),
        ("setRef", 3, host_set_ref),
        ("read", 3, host_read),
        ("write", 2, host_write),
        ("close", 2, host_close),
        ("shut", 1, host_shut),
        ("systemError", 1, host_system_error),
    ];
    let n = object_of(cx, &table, k.into())?;
    let signals = cx.new_object();
    for (name, number) in SIGNALS {
        cx.create_data_property_or_throw(signals, *name, Local::int32(*number))?;
    }
    cx.create_data_property_or_throw(n, "signals", signals)?;
    let f = run_lib(
        cx,
        "node:child_process",
        include_str!("lib/child_process.js"),
    )?;
    let record = cx.call(f, Local::undefined(), &[n.into()])?;
    let dispatch = cx.get_v(record, "dispatch")?;
    keep::mods_set(cx, k, DISPATCH, dispatch)?;
    cx.get_v(record, "exports")
}

/// The signals of the system by name (`os.constants.signals`).
#[cfg(target_os = "macos")]
const SIGNALS: &[(&str, i32)] = &[
    ("SIGHUP", 1),
    ("SIGINT", 2),
    ("SIGQUIT", 3),
    ("SIGILL", 4),
    ("SIGTRAP", 5),
    ("SIGABRT", 6),
    ("SIGIOT", 6),
    ("SIGBUS", 10),
    ("SIGFPE", 8),
    ("SIGKILL", SIGKILL),
    ("SIGUSR1", 30),
    ("SIGSEGV", 11),
    ("SIGUSR2", 31),
    ("SIGPIPE", 13),
    ("SIGALRM", 14),
    ("SIGTERM", 15),
    ("SIGCHLD", 20),
    ("SIGCONT", 19),
    ("SIGSTOP", 17),
    ("SIGTSTP", 18),
    ("SIGTTIN", 21),
    ("SIGTTOU", 22),
    ("SIGURG", 16),
    ("SIGXCPU", 24),
    ("SIGXFSZ", 25),
    ("SIGVTALRM", 26),
    ("SIGPROF", 27),
    ("SIGWINCH", 28),
    ("SIGIO", 23),
    ("SIGINFO", 29),
    ("SIGSYS", 12),
];
#[cfg(windows)]
const SIGNALS: &[(&str, i32)] = &[
    ("SIGHUP", 1),
    ("SIGINT", 2),
    ("SIGQUIT", 3),
    ("SIGILL", 4),
    ("SIGABRT", 22),
    ("SIGFPE", 8),
    ("SIGKILL", SIGKILL),
    ("SIGSEGV", 11),
    ("SIGTERM", 15),
    ("SIGBREAK", 21),
    ("SIGWINCH", 28),
];
#[cfg(not(any(target_os = "macos", windows)))]
const SIGNALS: &[(&str, i32)] = &[
    ("SIGHUP", 1),
    ("SIGINT", 2),
    ("SIGQUIT", 3),
    ("SIGILL", 4),
    ("SIGTRAP", 5),
    ("SIGABRT", 6),
    ("SIGIOT", 6),
    ("SIGBUS", 7),
    ("SIGFPE", 8),
    ("SIGKILL", SIGKILL),
    ("SIGUSR1", 10),
    ("SIGSEGV", 11),
    ("SIGUSR2", 12),
    ("SIGPIPE", 13),
    ("SIGALRM", 14),
    ("SIGTERM", 15),
    ("SIGCHLD", 17),
    ("SIGSTKFLT", 16),
    ("SIGCONT", 18),
    ("SIGSTOP", 19),
    ("SIGTSTP", 20),
    ("SIGTTIN", 21),
    ("SIGTTOU", 22),
    ("SIGURG", 23),
    ("SIGXCPU", 24),
    ("SIGXFSZ", 25),
    ("SIGVTALRM", 26),
    ("SIGPROF", 27),
    ("SIGWINCH", 28),
    ("SIGIO", 29),
    ("SIGPOLL", 29),
    ("SIGPWR", 30),
    ("SIGSYS", 31),
];

// ---- values --------------------------------------------------------------------------------------

/// The numbers of `stdio` that are no descriptor (`lib/child_process.js`).
const PIPE: i32 = -1;
const IGNORE: i32 = -2;
const INHERIT: i32 = -3;

/// The errors that this module makes itself: the code, its number on Linux, on macOS and in libuv on
/// Windows.
const ERRORS: [(&str, i32, i32, i32); 6] = [
    ("ECANCELED", 125, 89, -4081),
    ("EPIPE", 32, 32, -4047),
    ("ESRCH", 3, 3, -4040),
    ("ETIMEDOUT", 110, 60, -4039),
    ("ENOBUFS", 105, 55, -4060),
    ("ENOSYS", 38, 78, -4054),
];

/// The number of libuv for a code of [`ERRORS`].
fn system_code(code: &str) -> (&'static str, i32) {
    let row = ERRORS.iter().find(|r| r.0 == code);
    let &(code, linux, mac, windows) = row.unwrap_or(&("UNKNOWN", 4094, 4094, -4094));
    let errno = if cfg!(windows) {
        windows
    } else if cfg!(target_os = "macos") {
        -mac
    } else {
        -linux
    };
    (code, errno)
}

/// `[code, errno]` of libuv for an error: what the host functions give in place of a result.
fn uv_pair<'s>(cx: &mut Cx<'s>, code: &str, errno: i32) -> JsResult<Local<'s>> {
    let pair = cx.new_array();
    let code = cx.new_string(code)?;
    cx.create_data_property_index_or_throw(pair, 0, code)?;
    cx.create_data_property_index_or_throw(pair, 1, Local::int32(errno))?;
    Ok(pair.into())
}

fn error_pair<'s>(cx: &mut Cx<'s>, e: &Error) -> JsResult<Local<'s>> {
    let (code, errno) = uv_of(e);
    uv_pair(cx, code, errno)
}

/// The code and the number of libuv for an error.
fn uv_of(e: &Error) -> (&'static str, i32) {
    match (e.raw_os_error(), e.kind()) {
        // (a broken pipe of Windows has 2 numbers; node gives EPIPE for both)
        (_, ErrorKind::BrokenPipe) => system_code("EPIPE"),
        (Some(3), _) if cfg!(unix) => system_code("ESRCH"),
        _ => fs::system_error(e),
    }
}

/// The items of the Array `v`, each as a string.
fn strings<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let Some(list) = v.as_object() else {
        return Ok(out);
    };
    let n = cx.get(list, "length")?.as_number().unwrap_or(0.0) as u64;
    for i in 0..n {
        let item = cx.get_index(list, i)?;
        out.push(cx.to_rust_string(item)?);
    }
    Ok(out)
}

/// An option that is a string, or undefined or null.
fn text<'s>(cx: &mut Cx<'s>, o: Local<'s>, key: &str) -> JsResult<Option<String>> {
    let v = cx.get_v(o, key)?;
    match v.is_undefined_or_null() {
        true => Ok(None),
        false => Ok(Some(cx.to_rust_string(v)?)),
    }
}

fn flag<'s>(cx: &mut Cx<'s>, o: Local<'s>, key: &str) -> JsResult<bool> {
    Ok(cx.get_v(o, key)?.as_bool() == Some(true))
}

/// The bytes of a view.
fn bytes<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<u8>> {
    let mut out: Vec<u8> = Vec::new();
    if let Some((buffer, start, len)) = crate::web::buffer_source(cx, v)? {
        cx.read_buffer_bytes(buffer, start, len, &mut out)?;
    }
    Ok(out)
}

/// The options that `lib/child_process.js` checked. The inner error: a stream of the child is a
/// descriptor that is not open.
fn options<'s>(cx: &mut Cx<'s>, rt: &Shared, o: Local<'s>) -> JsResult<Result<Options, Error>> {
    let list = cx.get_v(o, "envPairs")?;
    let env = strings(cx, list)?
        .into_iter()
        .map(|pair| {
            // (the first char can be a `=`: Windows has such names)
            let at = pair
                .char_indices()
                .skip(1)
                .find(|(_, c)| *c == '=')
                .map_or(pair.len(), |(at, _)| at);
            let (key, value) = pair.split_at_checked(at).unwrap_or((&pair, ""));
            (
                key.to_string(),
                value.get(1..).unwrap_or_default().to_string(),
            )
        })
        .collect::<Vec<(String, String)>>();
    let here = rt.proc.cwd.display().to_string();
    let cwd = match text(cx, o, "cwd")? {
        Some(cwd) => Some(rt.proc.cwd.join(cwd).display().to_string()),
        // (the runtime can have a folder of its own: `RuntimeOptions::cwd`)
        None if std::env::current_dir().is_ok_and(|d| d == rt.proc.cwd) => None,
        None => Some(here.clone()),
    };
    let mut stdio = [Slot::Null, Slot::Null, Slot::Null];
    let slots = cx.get_v(o, "slots")?;
    let mut bad = None;
    for (i, slot) in (0..).zip(&mut stdio) {
        let v = match slots.as_object() {
            Some(list) => cx.get_index(list, i)?,
            None => Local::undefined(),
        };
        *slot = match v.as_int32() {
            Some(PIPE) => Slot::Pipe,
            Some(IGNORE) | None => Slot::Null,
            Some(INHERIT) => Slot::Inherit,
            Some(fd) => match fs::copy(rt, fd) {
                Ok(file) => Slot::File(file),
                Err(e) => {
                    bad.get_or_insert(e);
                    Slot::Null
                }
            },
        };
    }
    let id = |v: Local<'s>| v.as_int32().map(i32::cast_unsigned);
    let (uid, gid) = (cx.get_v(o, "uid")?, cx.get_v(o, "gid")?);
    let args = cx.get_v(o, "args")?;
    let options = Options {
        file: text(cx, o, "file")?.unwrap_or_default(),
        args: strings(cx, args)?,
        cwd,
        search_cwd: here,
        env,
        stdio,
        detached: flag(cx, o, "detached")?,
        hide: flag(cx, o, "windowsHide")?,
        verbatim: flag(cx, o, "windowsVerbatimArguments")?,
        uid: id(uid),
        gid: id(gid),
    };
    Ok(match bad {
        Some(e) => Err(e),
        None => Ok(options),
    })
}

/// The name of a signal, or its number as a text if the system has no name for it.
fn signal_name(signal: i32) -> String {
    let known = SIGNALS.iter().find(|(_, n)| *n == signal);
    known.map_or_else(|| signal.to_string(), |(name, _)| (*name).to_string())
}

// ---- the blocking form ---------------------------------------------------------------------------

/// `n.spawnSync(options)`: `{ error?, status, signal, output, pid }` as node's binding gives it;
/// `error` is `[code, errno]`, and `output` has stdout and stderr (null: no pipe).
fn host_spawn_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let rt = shared(cx)?;
    let o = args.get(0);
    let input = cx.get_v(o, "input")?;
    let input = bytes(cx, input)?;
    let timeout = cx.get_v(o, "timeout")?.as_number().filter(|t| *t > 0.0);
    let signal = cx.get_v(o, "killSignal")?;
    let limits = Limits {
        // (a time that no Duration can hold is no limit)
        timeout: timeout.and_then(|ms| Duration::try_from_secs_f64(ms / 1000.0).ok()),
        max_buffer: cx.get_v(o, "maxBuffer")?.as_number(),
        kill_signal: signal.as_int32().unwrap_or(15),
    };
    let ran = match options(cx, &rt, o)? {
        Err(e) => Err(e),
        Ok(options) => {
            rt.out.flush();
            run::run(options, input, &limits)
        }
    };
    let result = cx.new_object();
    let set =
        |cx: &mut Cx<'s>, key: &str, v: Local<'s>| cx.create_data_property_or_throw(result, key, v);
    let ran = match ran {
        Ok(ran) => ran,
        Err(e) => {
            let e = error_pair(cx, &e)?;
            set(cx, "error", e)?;
            for key in ["status", "signal", "output"] {
                set(cx, key, Local::null())?;
            }
            set(cx, "pid", Local::int32(0))?;
            return Ok(result.into());
        }
    };
    if let Some(trouble) = &ran.trouble {
        let e = match trouble {
            Trouble::System(e) => error_pair(cx, e)?,
            Trouble::TimedOut | Trouble::TooMuchOutput => {
                let code = match trouble {
                    Trouble::TimedOut => "ETIMEDOUT",
                    _ => "ENOBUFS",
                };
                let (code, errno) = system_code(code);
                uv_pair(cx, code, errno)?
            }
        };
        set(cx, "error", e)?;
    }
    let (status, signal) = end_values(cx, ran.end)?;
    set(cx, "status", status)?;
    set(cx, "signal", signal)?;
    let output = cx.new_array();
    cx.create_data_property_index_or_throw(output, 0, Local::null())?;
    for (i, bytes) in (1..).zip(&ran.output) {
        let v = match bytes {
            Some(bytes) => buffer::new_buffer(cx, k, bytes)?,
            None => Local::null(),
        };
        cx.create_data_property_index_or_throw(output, i, v)?;
    }
    set(cx, "output", output.into())?;
    set(cx, "pid", Local::number(f64::from(ran.pid)))?;
    Ok(result.into())
}

/// The exit code or null, and the name of the signal or null.
fn end_values<'s>(cx: &mut Cx<'s>, end: End) -> JsResult<(Local<'s>, Local<'s>)> {
    Ok(match end {
        End::Code(code) => (Local::number(code as f64), Local::null()),
        End::Signal(signal) => (Local::null(), cx.new_string(&signal_name(signal))?.into()),
    })
}

// ---- the form beside the program ------------------------------------------------------------------

/// The kinds of event of `dispatch` in `lib/child_process.js`.
const DATA: i32 = 0;
const CLOSED: i32 = 1;
const WRITTEN: i32 = 2;
const ENDED: i32 = 3;
const SHUT: i32 = 4;

/// The turn of an event of the child `id` ([`Children::events`]).
pub(crate) fn turn<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    rt: &Shared,
    id: u32,
) -> JsResult<()> {
    let Some(event) = rt.children.next(&rt.lp, id) else {
        return Ok(());
    };
    let none = Local::undefined();
    let error = |cx: &mut Cx<'s>, r: Result<(), Error>| match r {
        Ok(()) => Ok(none),
        Err(e) => error_pair(cx, &e),
    };
    let (kind, a, b) = match event {
        Event::Data(i, bytes) => {
            let bytes = buffer::new_buffer(cx, k, &bytes)?;
            (DATA, Local::int32(i as i32), bytes)
        }
        Event::Closed(i, r) => (CLOSED, Local::int32(i as i32), error(cx, r)?),
        Event::Written(r) => (WRITTEN, error(cx, r)?, none),
        Event::Ended => {
            let end = rt.children.take_end(&rt.lp, id).unwrap_or(End::Code(0));
            let (code, signal) = end_values(cx, end)?;
            (ENDED, code, signal)
        }
    };
    dispatch(cx, k, id, [Local::int32(kind), a, b])
}

/// The turn of a handle that closed: a stream of a child may have it.
pub(crate) fn close_turn<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    rt: &Shared,
    handle: u32,
) -> JsResult<()> {
    let Some((id, i)) = rt.children.closed(handle) else {
        return Ok(());
    };
    let (kind, i) = (Local::int32(SHUT), Local::int32(i as i32));
    dispatch(cx, k, id, [kind, i, Local::undefined()])
}

/// Calls the function of `lib/child_process.js` that gets the events.
fn dispatch<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: u32,
    [kind, a, b]: [Local<'s>; 3],
) -> JsResult<()> {
    if let Some(f) = keep::mods_get(cx, k, DISPATCH)? {
        let id = Local::number(f64::from(id));
        cx.call(f, Local::undefined(), &[id, kind, a, b])?;
    }
    Ok(())
}

/// `n.spawn(options)`: `[handle, pid]`, or `[handle, code, errno]` if the child did not start: then the
/// handle has the ends of its streams.
fn host_spawn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let mut pipes = [false; 2];
    let started = match options(cx, &rt, args.get(0))? {
        Err(e) => Err(e),
        Ok(options) => {
            rt.out.flush();
            let [_, out, err] = options.stdio.each_ref().map(|s| matches!(s, Slot::Pipe));
            pipes = [out, err];
            rt.children.spawn(&rt.lp, options)
        }
    };
    let list = cx.new_array();
    let push =
        |cx: &mut Cx<'s>, i: u64, v: Local<'s>| cx.create_data_property_index_or_throw(list, i, v);
    match started {
        Ok((id, pid)) => {
            push(cx, 0, Local::number(f64::from(id)))?;
            push(cx, 1, Local::number(f64::from(pid)))?;
        }
        Err(e) => {
            // (no thread for them: the streams stay open, as in a process with no thread left)
            let id = rt.children.none(&rt.lp, pipes).unwrap_or(0);
            let (code, errno) = uv_of(&e);
            let code = cx.new_string(code)?;
            push(cx, 0, Local::number(f64::from(id)))?;
            push(cx, 1, code.into())?;
            push(cx, 2, Local::int32(errno))?;
        }
    }
    Ok(list.into())
}

/// The handle id of an argument (0 is none).
fn handle(v: Local<'_>) -> u32 {
    v.as_number().unwrap_or(0.0) as u32
}

/// The number of a stream of a child: 0 to 2.
fn stream(v: Local<'_>) -> Option<usize> {
    v.as_int32()
        .and_then(|i| usize::try_from(i).ok())
        .filter(|i| *i < 3)
}

/// `n.kill(handle, signal)`: true, false (the child has ended) or `[code, errno]`.
fn host_kill<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let signal = args.get(1).as_int32().unwrap_or(15);
    // (node on Windows: a signal that does not exist there ends the child as SIGKILL does)
    let signal = if cfg!(windows) && ![0, 2, 3, 15].contains(&signal) {
        SIGKILL
    } else {
        signal
    };
    match rt.children.kill(&rt.lp, handle(args.get(0)), signal) {
        Ok(sent) => Ok(Local::boolean(sent)),
        Err(e) if e.kind() == ErrorKind::Unsupported => {
            let (code, errno) = system_code("ENOSYS");
            uv_pair(cx, code, errno)
        }
        Err(e) => error_pair(cx, &e),
    }
}

/// `n.setRef(handle, stream | undefined, on)`.
fn host_set_ref<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let on = args.get(2).as_bool() == Some(true);
    let id = handle(args.get(0));
    rt.children.set_ref(&rt.lp, id, stream(args.get(1)), on);
    Ok(Local::undefined())
}

/// `n.read(handle, stream, on)`.
fn host_read<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let on = args.get(2).as_bool() == Some(true);
    if let Some(i) = stream(args.get(1)).filter(|i| *i > 0) {
        rt.children.read(&rt.lp, handle(args.get(0)), i, on);
    }
    Ok(Local::undefined())
}

/// `n.write(handle, view)`: undefined or `[code, errno]`.
fn host_write<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let bytes = bytes(cx, args.get(1))?;
    match rt.children.write(&rt.lp, handle(args.get(0)), bytes) {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => error_pair(cx, &e),
    }
}

/// `n.close(handle, stream)`.
fn host_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    if let Some(i) = stream(args.get(1)) {
        rt.children.close(&rt.lp, handle(args.get(0)), i);
    }
    Ok(Local::undefined())
}

/// `n.shut(handle)`: the end of stdin, after its writes.
fn host_shut<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    rt.children.shut(&rt.lp, handle(args.get(0)), 0);
    Ok(Local::undefined())
}

/// `n.systemError(code)`: the `errno` of libuv for a code.
fn host_system_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let code = cx.to_rust_string(args.get(0))?;
    Ok(Local::int32(system_code(&code).1))
}

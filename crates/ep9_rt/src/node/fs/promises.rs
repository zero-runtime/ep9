//! Async callback forms, `node:fs/promises`, and the remaining sync operations of `node:fs`.
//!
//! ```text
//!  one Rust core per operation ─► 3 thin shells from one table row:
//!    fs.xSync(..)     ─► prepare ─► exec sync
//!    fs.x(.., cb)     ─► prepare (check cb at Node's step) ─► PendingOp in next POLL ─► cb
//!    fs.promises.x(..)─► prepare (throw rejects)           ─► PendingOp in next POLL ─► Promise
//! ```
//!
//! Multi-step operations (`readFile`, `writeFile`, `truncate`, `lchmod`, `rm`, `rmdir`, recursive
//! `promises.readdir`) advance across POLL phases through a single cached Rust closure (`step_fn`)
//! and `Works::ops` (pure Rust state; all JS objects live in a GC-traced `state` record stored in
//! `K.cb[id]`). Blocking OS calls (pipes, FIFOs, large copies) hand off to `work::submit_thread`.
//!
//! Copyright Joyent, Inc. and other Node contributors (ported from Node.js v24.22.1 `lib/fs.js`,
//! `lib/internal/fs/promises.js`, `lib/internal/fs/read/context.js`, `lib/internal/fs/rimraf.js`,
//! `lib/internal/fs/utils.js`; MIT: `THIRD-PARTY-LICENSE`).

use std::ffi::{OsStr, OsString};

use ep9_os::files as os_files;
use ep9_vm::{
    Args, Cx, ErrorKind, IntrinsicId, JsArray, JsObject, JsResult, Local, PropertyDescriptor,
    Throw, WellKnownSymbol,
};

use super::super::buffer::{self, Enc};
#[cfg(not(target_os = "macos"))]
use super::super::throw_code;
use super::super::{path as node_path, path_win32, process, shared, timers};
use super::checks::{self, LinkType, Name, Names, Options, RmOptions};
use super::copy;
#[cfg(unix)]
use super::copy::FileCopy;
use super::error::{throw_uv, throw_uv_of_js, throw_uv_pair, uv, uv_of};
use super::front::{
    self, OWN_ACCESS, OWN_CLOSE, OWN_EXISTS, OWN_LSTAT_SYNC, OWN_OPEN, OWN_OPEN_SYNC,
    OWN_WRITE_FILE, OWN_WRITE_FILE_ASYNC, Steps,
};
use super::remove::Removal;
use super::work::{self, Call, Gave, ThreadRun, ThreadTarget};
use super::{
    FsPath, cp, dir, files, handle, more, ops, parts, promises_iter, realpath, stats, system_error,
    watch,
};
use crate::keep;
use crate::web::slots;

// ---- state record slots (`K.cb[id] = [step_fn, state]`) ------------------------------------------
// Compact layout:
//   0: S_ID       pending op id (int32)
//   1: S_TARGET   callback or promise
//   2: callee     origin callee (promises only; read on rejection for async stack traces)
//   3: this       origin this   (promises only; read on rejection for async stack traces)
//   4..=7: S_EXTRA0..S_EXTRA3 (allocated only when extras are passed)
//   8: S_EARLY    only written during `work::last_calls` (at process exit)
//   9: S_VAL      saved result/error from `early`

const S_ID: u64 = 0;
pub(super) const S_TARGET: u64 = 1;
pub(super) const S_EXTRA0: u64 = 4;
const S_EXTRA1: u64 = 5;
const S_EXTRA2: u64 = 6;
const S_EXTRA3: u64 = 7;
const S_EARLY: u64 = 8;
const S_VAL: u64 = 9;

/// 512 KiB chunk limit for `readFile`.
const READ_CHUNK: u64 = 512 * 1024;
/// Maximum concurrent `rimraf` removals.
const MAX_REMOVALS: usize = 16;

// ---- AsyncPath -----------------------------------------------------------------------------------

/// A path captured for an async call. On Windows it captures the current directory at call time
/// (matching Node); on Unix it keeps the raw path and resolves against cwd at POLL time.
pub(super) enum AsyncPath {
    #[cfg(windows)]
    Fixed(FsPath, usize),
    #[cfg(not(windows))]
    Raw(OsString),
}

/// `O_SYMLINK` on macOS.
#[cfg(target_os = "macos")]
const O_SYMLINK: i32 = 0x200000;

impl AsyncPath {
    pub(super) fn capture(cx: &mut Cx<'_>, given: OsString) -> JsResult<AsyncPath> {
        #[cfg(windows)]
        {
            let fixed = FsPath::of(cx, given)?;
            let rt = shared(cx)?;
            let folder = rt.files.works.folder(rt.proc.cwd.now());
            Ok(AsyncPath::Fixed(fixed, folder))
        }
        #[cfg(not(windows))]
        {
            let _ = cx;
            Ok(AsyncPath::Raw(given))
        }
    }

    fn from_given<'s>(cx: &mut Cx<'s>, given: checks::Given<'s>) -> JsResult<AsyncPath> {
        let raw = given.name(cx)?;
        AsyncPath::capture(cx, raw)
    }

    pub(super) fn resolve(&self, cx: &mut Cx<'_>) -> JsResult<FsPath> {
        match self {
            #[cfg(windows)]
            AsyncPath::Fixed(p, _) => {
                let _ = cx;
                Ok(FsPath {
                    at: p.at.clone(),
                    given: p.given.clone(),
                    same: p.same,
                })
            }
            #[cfg(not(windows))]
            AsyncPath::Raw(raw) => FsPath::light(cx, raw.clone()),
        }
    }

    /// Consumes this path into an [`FsPath`] without cloning the underlying `OsString`.
    pub(super) fn into_fs_path(self, cx: &mut Cx<'_>) -> JsResult<FsPath> {
        match self {
            #[cfg(windows)]
            AsyncPath::Fixed(p, _) => {
                let _ = cx;
                Ok(p)
            }
            #[cfg(not(windows))]
            AsyncPath::Raw(raw) => FsPath::light(cx, raw),
        }
    }

    pub(super) fn given_os(&self) -> &OsStr {
        match self {
            #[cfg(windows)]
            AsyncPath::Fixed(p, _) => p.given(),
            #[cfg(not(windows))]
            AsyncPath::Raw(raw) => raw.as_os_str(),
        }
    }

    #[cfg(windows)]
    fn folder(&self) -> usize {
        let AsyncPath::Fixed(_, f) = *self;
        f
    }
}

// ---- Mode & PendingOp ----------------------------------------------------------------------------

/// How a completed [`PendingOp`] reports its outcome to JS.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Mode {
    /// Promise: fulfill/resolve or reject with async stack trace.
    Promise = 0,
    /// Standard callback: `cb(err)` on error, `cb(null)` on undefined, `cb(null, val)` otherwise.
    Callback = 1,
    /// `stat` / `lstat` / `fstat` / `readFile` / `readdir` callback: always `cb(null, val)` on ok.
    CallbackAlwaysTwo = 2,
    /// `read` / `write` / `readv` / `writev`: `cb(err, 0, extra)` or `cb(null, count, extra)`.
    CallbackCountAndArg = 3,
    /// `fs.exists`: `cb(true)` on ok, `cb(false)` on error.
    CallbackExists = 4,
    /// `fs.close(fd)` with default callback: throw on error, no-op on ok.
    DefaultClose = 5,
}

impl Mode {
    fn from_code(code: i32) -> Mode {
        match code {
            0 => Mode::Promise,
            2 => Mode::CallbackAlwaysTwo,
            3 => Mode::CallbackCountAndArg,
            4 => Mode::CallbackExists,
            5 => Mode::DefaultClose,
            _ => Mode::Callback,
        }
    }
}

/// Pure-Rust state of an in-flight async file operation stored in `Works::ops`.
/// Large/multi-stage variants are boxed so `size_of::<PendingOp>()` stays <= 48 bytes.
pub(super) enum PendingOp {
    Access {
        mode: Mode,
        path: AsyncPath,
        access_mode: i32,
    },
    Simple {
        mode: Mode,
        plan: Box<Plan>,
    },
    CopyFile(Box<CopyFileOp>),
    Open {
        mode: Mode,
        path: AsyncPath,
        flags: i32,
        file_mode: u32,
    },
    Close {
        mode: Mode,
        fd: i32,
    },
    Stat {
        mode: Mode,
        path: AsyncPath,
        link: bool,
        no_throw: bool,
        bigint: bool,
    },
    Fstat {
        mode: Mode,
        fd: i32,
        bigint: bool,
    },
    Mkdir {
        mode: Mode,
        path: AsyncPath,
        file_mode: u32,
        recursive: bool,
    },
    Read {
        mode: Mode,
        fd: i32,
        offset: u64,
        length: u64,
        at: Option<u64>,
    },
    Write {
        mode: Mode,
        fd: i32,
        offset: u64,
        length: u64,
        at: Option<u64>,
        closes: u32,
    },
    Readv {
        mode: Mode,
        fd: i32,
        at: Option<u64>,
    },
    Writev {
        mode: Mode,
        fd: i32,
        at: Option<u64>,
        closes: u32,
        min_size: f64,
    },
    Readdir(Box<ReaddirOp>),
    ReaddirWalk(Box<ReaddirWalkOp>),
    ReadFile(Box<ReadFileOp>),
    WriteFile(Box<WriteFileOp>),
    Truncate(Box<TruncateOp>),
    #[cfg(target_os = "macos")]
    Lchmod(Box<LchmodOp>),
    Rimraf(Box<RimrafOp>),
    MkdtempDisposable(Box<MkdtempDisposableOp>),
    Symlink(Box<SymlinkOp>),
    Realpath {
        mode: Mode,
        path: AsyncPath,
        native: bool,
    },
    OpenDir(Box<dir::OpenDirOp>),
    DirRead(Box<dir::DirReadOp>),
    DirClose(dir::DirCloseOp),
    OpenHandle(Box<handle::OpenHandleOp>),
    WatchStat(Box<watch::WatchStatOp>),
    Cp(Box<cp::CpPendingOp>),
}

pub(super) struct CopyFileOp {
    mode: Mode,
    src: AsyncPath,
    dest: AsyncPath,
    flags: i32,
    stage: CopyStage,
}

pub(super) struct ReaddirOp {
    mode: Mode,
    path: AsyncPath,
    names: Names,
    recursive: bool,
    with_file_types: bool,
}

pub(super) struct ReaddirWalkOp {
    mode: Mode,
    names: Names,
    with_file_types: bool,
    /// LIFO stack of `(parent_dir, relative_shown)` to read in future POLLs.
    stack: Vec<(OsString, OsString)>,
    started: bool,
    base: AsyncPath,
}

pub(super) struct TruncateOp {
    mode: Mode,
    stage: TruncateStage,
    is_promise: bool,
}

#[cfg(target_os = "macos")]
pub(super) struct LchmodOp {
    mode: Mode,
    stage: LchmodStage,
    is_promise: bool,
}

pub(super) struct MkdtempDisposableOp {
    mode: Mode,
    prefix: AsyncPath,
    cwd: Option<String>,
}

pub(super) struct SymlinkOp {
    mode: Mode,
    target: AsyncPath,
    link: AsyncPath,
    link_type: LinkType,
    two_step: bool,
}

pub(super) enum CopyStage {
    Start,
    #[cfg(unix)]
    Steps(FileCopy),
    Thread,
}

pub(super) struct ReadFileOp {
    pub(super) mode: Mode,
    pub(super) stage: ReadFileStage,
    pub(super) is_user_fd: bool,
    pub(super) is_handle_promise: bool,
    pub(super) has_signal: bool,
    pub(super) enc: Option<Enc>,
    pub(super) has_enc_val: bool,
    pub(super) is_utf8: bool,
    /// True when `options` object was stored in `S_EXTRA1` and `encoding` is read after `open`.
    pub(super) defer_enc: bool,
}

pub(super) enum ReadFileStage {
    Open {
        path: AsyncPath,
        flags: i32,
    },
    Stat {
        fd: i32,
    },
    ReadPieces {
        fd: i32,
        pieces: files::Pieces,
        is_unsized: bool,
    },
    ReadSized {
        fd: i32,
        pos: u64,
        size: u64,
    },
    Close {
        fd: i32,
        has_err: bool,
        bytes: Option<Vec<u8>>,
        sized: Option<(u64, u64)>,
    },
}

pub(super) struct WriteFileOp {
    pub(super) mode: Mode,
    pub(super) stage: WriteFileStage,
    pub(super) is_user_fd: bool,
    pub(super) flush: bool,
    pub(super) has_signal: bool,
    /// True when `fsp.writeFile` kept an object `options` in `S_EXTRA3` for post-open `signal`/`encoding` reads.
    pub(super) has_opts_obj: bool,
    pub(super) chunk_limit: u64,
    /// Owned bytes for string writes (no JS Buffer needed on the fast path).
    pub(super) bytes: Option<Vec<u8>>,
}

pub(super) enum WriteFileStage {
    Open {
        path: AsyncPath,
        flags: i32,
        file_mode: u32,
    },
    AfterOpen {
        fd: i32,
        closes: u32,
    },
    Write {
        fd: i32,
        offset: u64,
        remaining: u64,
        closes: u32,
    },
    Flush {
        fd: i32,
    },
    Close {
        fd: i32,
        has_err: bool,
    },
}

pub(super) enum TruncateStage {
    Open { path: AsyncPath, len: u64 },
    Ftruncate { fd: i32, len: u64, closes: u32 },
    Close { fd: i32, has_err: bool },
}

#[cfg(target_os = "macos")]
pub(super) enum LchmodStage {
    Open { path: AsyncPath, file_mode: u32 },
    Fchmod { fd: i32, file_mode: u32 },
    Close { fd: i32, has_err: bool },
}

pub(super) struct RimrafOp {
    mode: Mode,
    path: AsyncPath,
    opts: RmOptions,
    tries: i64,
    stage: RimrafStage,
    /// `true` for `rmdir({ recursive: true })` (if not dir, call `rmdir`).
    is_rmdir: bool,
    /// `true` for `promises.rmdir` (uses `stat`, not `lstat`).
    follow_link: bool,
    /// `true` when this op currently holds one of the 16 removal slots.
    holds_slot: bool,
}

enum RimrafStage {
    ValidateStat,
    BeginRemoval,
    StepRemoval(Removal),
    RmdirOnly,
}

impl PendingOp {
    /// Finishes work that must complete before isolate drop (e.g., `worker.terminate()`).
    pub(super) fn finish_on_drop(self) {
        #[cfg(unix)]
        match self {
            PendingOp::CopyFile(op) => {
                if let CopyStage::Steps(mut copy) = op.stage {
                    while let Ok(false) = copy.step() {}
                }
            }
            PendingOp::Cp(op) => op.finish_on_drop(),
            _ => {}
        }
    }

    /// True if `work::last_calls` (at process exit) must skip this op.
    pub(super) fn skip_at_exit(&self) -> bool {
        matches!(
            self,
            PendingOp::Rimraf(op) if matches!(op.stage, RimrafStage::StepRemoval(_))
        ) || matches!(
            self,
            PendingOp::Cp(op) if op.is_new_mutation()
        ) || matches!(
            self,
            PendingOp::WatchStat(_)
                | PendingOp::OpenDir(_)
                | PendingOp::DirRead(_)
                | PendingOp::OpenHandle(_)
        )
    }

    fn mode(&self) -> Mode {
        match self {
            PendingOp::Access { mode, .. }
            | PendingOp::Simple { mode, .. }
            | PendingOp::Open { mode, .. }
            | PendingOp::Close { mode, .. }
            | PendingOp::Stat { mode, .. }
            | PendingOp::Fstat { mode, .. }
            | PendingOp::Mkdir { mode, .. }
            | PendingOp::Read { mode, .. }
            | PendingOp::Write { mode, .. }
            | PendingOp::Readv { mode, .. }
            | PendingOp::Writev { mode, .. }
            | PendingOp::Realpath { mode, .. } => *mode,
            PendingOp::CopyFile(op) => op.mode,
            PendingOp::Readdir(op) => op.mode,
            PendingOp::ReaddirWalk(op) => op.mode,
            PendingOp::ReadFile(op) => op.mode,
            PendingOp::WriteFile(op) => op.mode,
            PendingOp::Truncate(op) => op.mode,
            #[cfg(target_os = "macos")]
            PendingOp::Lchmod(op) => op.mode,
            PendingOp::Rimraf(op) => op.mode,
            PendingOp::MkdtempDisposable(op) => op.mode,
            PendingOp::Symlink(op) => op.mode,
            PendingOp::OpenDir(op) => op.mode,
            PendingOp::DirRead(_) | PendingOp::WatchStat(_) => Mode::Callback,
            PendingOp::DirClose(op) => op.mode,
            PendingOp::OpenHandle(_) | PendingOp::Cp(_) => Mode::Promise,
        }
    }
}

/// Outcome of running one `step_op`: callback/promise delivery happens in `step_fn` OUTSIDE the
/// `step_op` error catch so an exception thrown by user callback code is never caught and
/// re-delivered as an operation failure.
pub(super) enum StepOutcome<'s> {
    /// More POLL phases, a worker thread, a retry timer, or a concurrency slot wait remain.
    Pending,
    /// Operation finished; settle/deliver outside `step_op`.
    Done {
        mode: Mode,
        failed: bool,
        val: Local<'s>,
    },
    /// User-fd `readFile` callback finished; schedule via `process.nextTick` outside `step_op`.
    NextTick {
        cb: Local<'s>,
        args: [Local<'s>; 2],
        argc: usize,
    },
    /// Propagate an uncaught exception directly (matching Node's uncaught async throw, e.g.
    /// `fs.writeFile(p, detachedDataView, cb)`).
    Uncaught(Local<'s>),
}

impl<'s> StepOutcome<'s> {
    fn done(mode: Mode, failed: bool, val: Local<'s>) -> StepOutcome<'s> {
        StepOutcome::Done { mode, failed, val }
    }
}

/// Shared step context passed to op step handlers (avoids long argument lists).
#[derive(Clone, Copy)]
pub(super) struct StepCtx<'s> {
    pub(super) record: Local<'s>,
    pub(super) state: Local<'s, JsArray>,
    id: u32,
    pub(super) early: bool,
}

impl<'s> StepCtx<'s> {
    fn thread_target(self, cx: &mut Cx<'s>) -> JsResult<ThreadTarget<'s>> {
        Ok(ThreadTarget {
            k: checks::keep(cx, self.record)?,
            step_fn: front::step_fn_of(cx, self.record)?,
            state: self.state,
            old_id: self.id,
            early: self.early,
        })
    }

    pub(super) fn finish(
        self,
        mode: Mode,
        failed: bool,
        val: Local<'s>,
    ) -> JsResult<StepOutcome<'s>> {
        Ok(StepOutcome::done(mode, failed, val))
    }

    pub(super) fn next_poll(self, cx: &mut Cx<'s>, op: PendingOp) -> JsResult<StepOutcome<'s>> {
        if self.early {
            park_early(cx, self.state, self.id, op)?;
        } else {
            continue_poll(cx, self.record, self.state, op)?;
        }
        Ok(StepOutcome::Pending)
    }
}

/// Runs `f` with Windows `process.cwd` temporarily fixed to `path`'s call-time folder.
pub(super) fn with_async_folder<'s, R>(
    cx: &mut Cx<'s>,
    path: &AsyncPath,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<R>,
) -> JsResult<R> {
    #[cfg(windows)]
    {
        with_folder_idx(cx, path.folder(), f)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        f(cx)
    }
}

#[cfg(windows)]
fn with_folder_idx<'s, R>(
    cx: &mut Cx<'s>,
    folder: usize,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<R>,
) -> JsResult<R> {
    let saved = shared(cx)?.files.works.folder_at(folder);
    if saved.is_some() {
        shared(cx)?.proc.cwd.fix(saved);
        let r = f(cx);
        let _ = shared(cx).map(|rt| rt.proc.cwd.fix(None));
        return r;
    }
    f(cx)
}

// ---- Scheduling & step driver --------------------------------------------------------------------

/// Creates a pending Promise with the realm's `Promise.prototype`.
#[inline(never)]
pub(super) fn new_promise<'s>(cx: &mut Cx<'s>) -> Local<'s, JsObject> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    cx.new_promise(proto)
}

/// Catches a thrown exception, rejects `promise` with it, and returns `promise`.
#[inline(never)]
pub(super) fn reject_thrown<'s>(
    cx: &mut Cx<'s>,
    promise: Local<'s, JsObject>,
    t: Throw,
) -> JsResult<Local<'s>> {
    let e = cx.catch_exception(t)?;
    cx.reject_promise(promise, e);
    Ok(promise.into())
}

/// Builds and catches a libuv-style JS error object for `e` / `syscall`.
#[inline(never)]
fn uv_err<'s>(cx: &mut Cx<'s>, e: &std::io::Error, syscall: &str) -> JsResult<Local<'s>> {
    let t = throw_uv(cx, uv_of(e), syscall, None);
    cx.catch_exception(t)
}

/// Builds and catches a JS-level libuv error object (e.g. `write`).
#[inline(never)]
fn uv_err_js<'s>(cx: &mut Cx<'s>, code: super::error::Uv, syscall: &str) -> JsResult<Local<'s>> {
    let t = throw_uv_of_js(cx, code, syscall);
    cx.catch_exception(t)
}

/// Closes `fd` and aggregates any close error with `op_err` (returns `Some(err)` on failure).
#[inline(never)]
fn close_and_agg<'s>(
    cx: &mut Cx<'s>,
    fd: i32,
    op_err: Option<Local<'s>>,
) -> JsResult<Option<Local<'s>>> {
    let close_r = shared(cx)?.files.close(fd);
    if op_err.is_none() && close_r.is_ok() {
        return Ok(None);
    }
    let close_err = match close_r {
        Ok(()) => Local::undefined(),
        Err(e) => uv_err(cx, &e, "close")?,
    };
    let err = checks::aggregate_two_errors(cx, close_err, op_err.unwrap_or(Local::undefined()))?;
    Ok(Some(err))
}

/// Cold path for `files::open_waits`: submits `Call::Open` to the fs thread pool.
#[inline(never)]
pub(super) fn open_via_thread<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    path: std::path::PathBuf,
    flags: i32,
    mode: u32,
    op: PendingOp,
) -> JsResult<Option<(Box<PendingOp>, std::io::Result<std::fs::File>)>> {
    let target = sc.thread_target(cx)?;
    let call = Call::Open {
        path: path.clone(),
        flags,
        mode,
    };
    match work::submit_thread(cx, target, op, None, call)? {
        ThreadRun::Spawned | ThreadRun::Deferred => Ok(None),
        ThreadRun::Ready(boxed, Ok(Gave::File(f))) => Ok(Some((boxed, Ok(f)))),
        ThreadRun::Ready(boxed, Err(e)) => Ok(Some((boxed, Err(e)))),
        ThreadRun::Ready(boxed, _) => Ok(Some((boxed, files::open(&path, flags, mode)))),
    }
}

pub(super) fn copy_via_thread<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    src: std::path::PathBuf,
    dest: std::path::PathBuf,
    mode: i32,
    op: PendingOp,
) -> JsResult<Option<(Box<PendingOp>, std::io::Result<()>)>> {
    let target = sc.thread_target(cx)?;
    let call = Call::Copy {
        src: src.clone(),
        dest: dest.clone(),
        mode,
    };
    match work::submit_thread(cx, target, op, None, call)? {
        ThreadRun::Spawned | ThreadRun::Deferred => Ok(None),
        ThreadRun::Ready(boxed, Ok(_)) => Ok(Some((boxed, Ok(())))),
        ThreadRun::Ready(boxed, Err(e)) => Ok(Some((boxed, Err(e)))),
    }
}

/// Node's name of the request of an operation, by the target in its state: a callback or a promise.
fn kind_of<'s>(cx: &Cx<'s>, state: Local<'s, JsArray>) -> &'static str {
    let target = cx.dense_element(state, S_TARGET);
    match target.is_some_and(|f| f.is_callable()) {
        true => "FSREQCALLBACK",
        false => "FSREQPROMISE",
    }
}

/// Schedules a [`PendingOp`] with optional extra JS values kept in `S_EXTRA0..S_EXTRA3`.
/// Uses compact 2-slot (callback) / 4-slot (promise) / `4 + n`-slot records.
#[inline(never)]
pub(super) fn schedule_op_extra<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    target: Local<'s>,
    callee: Local<'s>,
    this: Local<'s>,
    extras: &[Local<'s>],
    op: PendingOp,
) -> JsResult<()> {
    let step_fn = front::step_fn_of(cx, record)?;
    let k = checks::keep(cx, record)?;
    let rt = shared(cx)?;
    let id = rt.lp.next_id();
    let id_val = Local::int32(id.cast_signed());
    let state = if extras.is_empty() {
        if callee.is_undefined() {
            cx.new_record(&[id_val, target])
        } else {
            cx.new_record(&[id_val, target, callee, this])
        }
    } else {
        let mut items = [
            id_val,
            target,
            callee,
            this,
            Local::undefined(),
            Local::undefined(),
            Local::undefined(),
            Local::undefined(),
        ];
        let n = extras.len().min(4);
        for (dst, src) in items.iter_mut().skip(4).zip(extras.iter().take(n)) {
            *dst = *src;
        }
        cx.new_record(items.get(..4 + n).unwrap_or(&items))
    };
    let entry = cx.new_record(&[step_fn, state.into()]);
    keep::store(cx, k, id, kind_of(cx, state), entry)?;
    rt.files.works.ops.borrow_mut().insert(id, op);
    rt.lp.start_op(id);
    Ok(())
}

/// Re-registers an existing `state` + `op` for the next POLL phase.
#[inline(never)]
fn continue_poll<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    state: Local<'s, JsArray>,
    op: PendingOp,
) -> JsResult<()> {
    let step_fn = front::step_fn_of(cx, record)?;
    let k = checks::keep(cx, record)?;
    let rt = shared(cx)?;
    let id = rt.lp.next_id();
    front::put_slot(cx, state.into(), S_ID, Local::int32(id.cast_signed()));
    let entry = cx.new_record(&[step_fn, state.into()]);
    keep::store(cx, k, id, kind_of(cx, state), entry)?;
    rt.files.works.ops.borrow_mut().insert(id, op);
    rt.lp.start_op(id);
    Ok(())
}

/// Parks an op during `early == true` after finishing one intermediate stage so `early == false`
/// later advances without re-running the finished stage.
#[inline(never)]
fn park_early<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    id: u32,
    op: PendingOp,
) -> JsResult<()> {
    front::put_slot(cx, state.into(), S_EARLY, Local::int32(1));
    shared(cx)?.files.works.ops.borrow_mut().insert(id, op);
    Ok(())
}

/// Finishes an op: in `early == true`, saves encoded `(mode, failed)` and `val` without invoking
/// callback/promise; otherwise delivers immediately.
fn finish<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    mode: Mode,
    failed: bool,
    val: Local<'s>,
    early: bool,
) -> JsResult<()> {
    if early {
        // S_EARLY encoding: 1 = parked intermediate stage; >= 2 = 2 + (mode as i32) * 2 + failed.
        let tag = 2 + i32::from(mode as u8) * 2 + i32::from(failed);
        front::put_slot(cx, state.into(), S_EARLY, Local::int32(tag));
        front::put_slot(cx, state.into(), S_VAL, val);
        return Ok(());
    }
    deliver(cx, state, mode, failed, val)
}

/// Delivers a settled outcome (`failed`, `val`) according to [`Mode`].
#[inline(never)]
fn deliver<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    mode: Mode,
    failed: bool,
    val: Local<'s>,
) -> JsResult<()> {
    let [target] = slots(cx, state, S_TARGET)?;
    match mode {
        Mode::Promise => {
            if let Some(promise) = target.as_object() {
                if failed {
                    let (callee, this) = if cx.array_length(state).unwrap_or(0) >= 4 {
                        let [c, t] = slots(cx, state, 2)?;
                        (c, t)
                    } else {
                        (Local::undefined(), Local::undefined())
                    };
                    let err_state = cx.new_record(&[promise.into(), callee, this, val]);
                    cx.await_host(Local::undefined(), reject_with_stack, err_state)?;
                } else if val.is_object() {
                    cx.resolve_pending(promise, val)?;
                } else {
                    cx.fulfill_promise(promise, val);
                }
            }
        }
        Mode::Callback => {
            if failed {
                cx.call(target, Local::undefined(), &[val])?;
            } else if val.is_undefined() {
                cx.call(target, Local::undefined(), &[Local::null()])?;
            } else {
                cx.call(target, Local::undefined(), &[Local::null(), val])?;
            }
        }
        Mode::CallbackAlwaysTwo => {
            if failed {
                cx.call(target, Local::undefined(), &[val])?;
            } else {
                cx.call(target, Local::undefined(), &[Local::null(), val])?;
            }
        }
        Mode::CallbackCountAndArg => {
            let [extra] = slots(cx, state, S_EXTRA1)?;
            if failed {
                cx.call(target, Local::undefined(), &[val, Local::int32(0), extra])?;
            } else {
                let count = if cx.to_boolean(val) {
                    val
                } else {
                    Local::int32(0)
                };
                cx.call(target, Local::undefined(), &[Local::null(), count, extra])?;
            }
        }
        Mode::CallbackExists => {
            cx.call(target, Local::undefined(), &[Local::boolean(!failed)])?;
        }
        Mode::DefaultClose => {
            if failed && !val.is_undefined_or_null() {
                return Err(cx.throw(val));
            }
        }
    }
    Ok(())
}

/// HostFlow microtask that captures the async stack trace on `err` and rejects `promise`.
#[inline(never)]
pub(super) fn reject_with_stack<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    _got: Local<'s>,
    _rejected: bool,
) -> JsResult<()> {
    let [promise_v, _callee, _this, err] = slots(cx, state, 0)?;
    if let Some(o) = err.as_object()
        && !cx.is_proxy(o)
        && let Err(t) = cx.capture_stack_trace(o, Local::undefined())
    {
        // Frozen / non-extensible error or non-configurable `stack`: clear pending exception
        // so we never return Ok(()) with a dangling VM exception (H20 R4).
        let _ = cx.catch_exception(t);
    }
    if let Some(promise) = promise_v.as_object() {
        cx.reject_promise(promise, err);
    }
    Ok(())
}

/// Cold path for `step_fn` once `work::last_calls` (`early`) has ever run.
/// Returns `Ok(true)` if the call is fully handled and should return immediately.
#[inline(never)]
fn step_fn_check_early<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    early: bool,
) -> JsResult<bool> {
    if cx.array_length(state).unwrap_or(0) <= S_EARLY {
        return Ok(false);
    }
    let [early_v] = slots(cx, state, S_EARLY)?;
    if let Some(tag) = early_v.as_int32() {
        if tag >= 2 {
            if early {
                return Ok(true);
            }
            let [saved_val] = slots(cx, state, S_VAL)?;
            let code = tag - 2;
            let mode = Mode::from_code(code / 2);
            let failed = (code & 1) != 0;
            deliver(cx, state, mode, failed, saved_val)?;
            return Ok(true);
        }
        if tag == -1 {
            if early {
                return Ok(true);
            }
            let [saved_val] = slots(cx, state, S_VAL)?;
            return Err(cx.throw(saved_val));
        }
        if tag == 1 {
            if early {
                return Ok(true);
            }
            front::put_slot(cx, state.into(), S_EARLY, Local::undefined());
        }
    }
    Ok(false)
}

/// The single cached `step_fn(state, early)` closure for all Rust `PendingOp`s.
pub(super) fn step_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let Some(state) = args.get(0).as_array() else {
        return Ok(Local::undefined());
    };
    let early = args.get(1).as_bool() == Some(true);
    let [id_v] = slots(cx, state, S_ID)?;
    let id = id_v.as_int32().unwrap_or(0).cast_unsigned();
    let rt = shared(cx)?;
    if (early || rt.files.works.ever_early.get()) && step_fn_check_early(cx, state, early)? {
        return Ok(Local::undefined());
    }
    let Some(op) = rt.files.works.ops.borrow_mut().remove(&id) else {
        return Ok(Local::undefined());
    };
    let mode = op.mode();
    let answer = work::take_answer(&rt.files.works, id);
    let sc = StepCtx {
        record,
        state,
        id,
        early,
    };
    let mut op_slot = Some(op);
    match step_op(cx, sc, &mut op_slot, answer) {
        Ok(StepOutcome::Pending) => {}
        Ok(StepOutcome::Done { mode, failed, val }) => {
            finish(cx, state, mode, failed, val, early)?;
        }
        Ok(StepOutcome::NextTick { cb, args, argc }) => {
            push_next_tick(cx, record, cb, args.get(..argc).unwrap_or(&args))?;
        }
        Ok(StepOutcome::Uncaught(err)) => {
            if early {
                front::put_slot(cx, state.into(), S_EARLY, Local::int32(-1));
                front::put_slot(cx, state.into(), S_VAL, err);
                return Ok(Local::undefined());
            }
            return Err(cx.throw(err));
        }
        Err(t) => {
            let e = cx.catch_exception(t)?;
            if early && parts::is_no_room(cx, e)? {
                if let Some(op) = op_slot {
                    shared(cx)?.files.works.ops.borrow_mut().insert(id, op);
                }
                return Err(cx.throw(e));
            }
            finish(cx, state, mode, true, e, early)?;
        }
    }
    Ok(Local::undefined())
}

// ---- Helpers for `promises_iter.rs` --------------------------------------------------------------

pub(super) fn schedule_open_promise<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    path: AsyncPath,
    flags: i32,
    file_mode: u32,
) -> JsResult<Local<'s, JsObject>> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let op = PendingOp::Open {
        mode: Mode::Promise,
        path,
        flags,
        file_mode,
    };
    schedule_op_extra(cx, record, promise.into(), origin.0, origin.1, &[], op)?;
    Ok(promise)
}

pub(super) fn schedule_sync_promise<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    fd: i32,
) -> JsResult<Local<'s, JsObject>> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let op = PendingOp::Simple {
        mode: Mode::Promise,
        plan: Box::new(Plan::Fsync { fd }),
    };
    schedule_op_extra(
        cx,
        record,
        promise.into(),
        Local::undefined(),
        Local::undefined(),
        &[],
        op,
    )?;
    Ok(promise)
}

pub(super) fn schedule_close_promise<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    fd: i32,
) -> JsResult<Local<'s, JsObject>> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let op = PendingOp::Close {
        mode: Mode::Promise,
        fd,
    };
    schedule_op_extra(
        cx,
        record,
        promise.into(),
        Local::undefined(),
        Local::undefined(),
        &[],
        op,
    )?;
    Ok(promise)
}

pub(super) fn schedule_write_chunk_promise<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    fd: i32,
    view: Local<'s>,
    offset: u64,
    length: u64,
    closes: u32,
) -> JsResult<Local<'s, JsObject>> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let op = PendingOp::Write {
        mode: Mode::Promise,
        fd,
        offset,
        length,
        at: None,
        closes,
    };
    schedule_op_extra(
        cx,
        record,
        promise.into(),
        Local::undefined(),
        Local::undefined(),
        &[view, view],
        op,
    )?;
    Ok(promise)
}

// ---- `step_op` dispatch --------------------------------------------------------------------------

fn step_op<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    op_slot: &mut Option<PendingOp>,
    answer: Option<std::io::Result<Gave>>,
) -> JsResult<StepOutcome<'s>> {
    // Borrow single-step ops first so `early && is_no_room` can restore `op_slot` for retry on
    // an empty stack (`turn.rs::hand_over`).
    match op_slot.as_ref() {
        Some(PendingOp::Access {
            mode,
            path,
            access_mode,
        }) => {
            let p = path.resolve(cx)?;
            ops::exec_access(cx, &p, *access_mode)?;
            return sc.finish(*mode, false, Local::undefined());
        }
        Some(PendingOp::Stat {
            mode,
            path,
            link,
            no_throw,
            bigint,
        }) => {
            let p = path.resolve(cx)?;
            let v = match super::stat_numbers(cx, &p, *link, *no_throw)? {
                Some(nums) => {
                    let sr = front::stats_record(cx, sc.record)?;
                    stats::of_numbers(cx, sr, &nums, *bigint)?
                }
                None => Local::undefined(),
            };
            return sc.finish(*mode, false, v);
        }
        Some(PendingOp::Fstat { mode, fd, bigint }) => {
            let nums = shared(cx)?
                .files
                .get(*fd)
                .and_then(|f| super::numbers_of(&f))
                .map_err(|e| throw_uv(cx, uv_of(&e), "fstat", None))?;
            let sr = front::stats_record(cx, sc.record)?;
            let v = stats::of_numbers(cx, sr, &nums, *bigint)?;
            return sc.finish(*mode, false, v);
        }
        Some(PendingOp::Close { mode, fd }) => {
            return match shared(cx)?.files.close(*fd) {
                Ok(()) => sc.finish(*mode, false, Local::undefined()),
                Err(e) => Err(throw_uv(cx, uv_of(&e), "close", None)),
            };
        }
        Some(PendingOp::Mkdir {
            mode,
            path,
            file_mode,
            recursive,
        }) => {
            let p = path.resolve(cx)?;
            let v = if *recursive {
                super::mkdir_all(cx, &p, *file_mode, true)?
            } else {
                super::mkdir_at(cx, &p, *file_mode, false)?
            };
            return sc.finish(*mode, false, v);
        }
        Some(PendingOp::Simple { mode, plan }) if answer.is_none() && !cfg!(windows) => {
            let extra = if matches!(**plan, Plan::Mkdtemp { .. } | Plan::Readlink { .. })
                && cx.array_length(sc.state).unwrap_or(0) > S_EXTRA0
            {
                let [v] = slots(cx, sc.state, S_EXTRA0)?;
                v
            } else {
                Local::undefined()
            };
            let val = exec_plan_here(cx, sc.record, plan, extra, true)?;
            return sc.finish(*mode, false, val);
        }
        _ => {}
    }
    let Some(op) = op_slot.take() else {
        return Ok(StepOutcome::Pending);
    };
    match op {
        PendingOp::Simple { mode, plan } => step_simple(cx, sc, mode, plan, answer),
        PendingOp::CopyFile(op) => step_copy_file(cx, sc, op, answer),
        PendingOp::Open {
            mode,
            path,
            flags,
            file_mode,
        } => step_open(cx, sc, mode, path, (flags, file_mode), answer),
        PendingOp::Read {
            mode,
            fd,
            offset,
            length,
            at,
        } => step_read(cx, sc, mode, (fd, offset, length, at), answer),
        PendingOp::Write {
            mode,
            fd,
            offset,
            length,
            at,
            closes,
        } => step_write(cx, sc, mode, (fd, offset, length, at, closes), answer),
        PendingOp::Readv { mode, fd, at } => step_readv(cx, sc, mode, fd, at, answer),
        PendingOp::Writev {
            mode,
            fd,
            at,
            closes,
            min_size,
        } => step_writev(cx, sc, mode, (fd, at, closes, min_size), answer),
        PendingOp::Readdir(op) => step_readdir(cx, sc, *op),
        PendingOp::ReaddirWalk(op) => step_readdir_walk(cx, sc, op),
        PendingOp::ReadFile(op) => step_read_file(cx, sc, op, answer),
        PendingOp::WriteFile(op) => step_write_file(cx, sc, op, answer),
        PendingOp::Truncate(op) => step_truncate(cx, sc, op, answer),
        #[cfg(target_os = "macos")]
        PendingOp::Lchmod(op) => step_lchmod(cx, sc, op, answer),
        PendingOp::Rimraf(op) => step_rimraf(cx, sc, op),
        PendingOp::MkdtempDisposable(op) => step_mkdtemp_disposable(cx, sc, *op),
        PendingOp::Symlink(op) => step_symlink(cx, sc, op),
        PendingOp::Realpath { mode, path, native } => step_realpath(cx, sc, mode, path, native),
        PendingOp::OpenDir(op) => dir::step_open_dir(cx, sc, *op),
        PendingOp::DirRead(op) => dir::step_dir_read(cx, sc, *op),
        PendingOp::DirClose(op) => dir::step_dir_close(cx, sc, op),
        PendingOp::OpenHandle(op) => handle::step_open_handle(cx, sc, op, answer),
        PendingOp::WatchStat(op) => watch::step_watch_stat(cx, sc, *op),
        PendingOp::Cp(op) => cp::step_cp_op(cx, sc, *op, answer),
        PendingOp::Access { .. }
        | PendingOp::Stat { .. }
        | PendingOp::Fstat { .. }
        | PendingOp::Close { .. }
        | PendingOp::Mkdir { .. } => Ok(StepOutcome::Pending),
    }
}

#[inline(never)]
fn step_readdir<'s>(cx: &mut Cx<'s>, sc: StepCtx<'s>, op: ReaddirOp) -> JsResult<StepOutcome<'s>> {
    let v = if op.recursive {
        with_async_folder(cx, &op.path, |cx| {
            let p = op.path.resolve(cx)?;
            front::walk(cx, sc.record, p, op.names, op.with_file_types)
        })?
    } else {
        let p = op.path.into_fs_path(cx)?;
        let parent = if op.with_file_types {
            let [given] = slots(cx, sc.state, S_EXTRA0)?;
            let is_bytes = cx.typed_array_element(given) == Some(buffer::UINT8);
            Some(if is_bytes {
                given
            } else {
                parts::exact(cx, sc.record, p.given())?
            })
        } else {
            None
        };
        front::entries(cx, sc.record, &p, op.names, parent)?
    };
    sc.finish(op.mode, false, v)
}

#[inline(never)]
fn step_mkdtemp_disposable<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    op: MkdtempDisposableOp,
) -> JsResult<StepOutcome<'s>> {
    let [enc] = slots(cx, sc.state, S_EXTRA0)?;
    let dir_os = run_mkdtemp_os(cx, &op.prefix)?;
    let dir = encode_os_name(cx, sc.record, &dir_os, enc)?;
    let full = resolve_disposable_path(cx, sc.record, dir, op.cwd.as_deref())?;
    let obj = make_async_disposable(cx, sc.record, dir, full)?;
    sc.finish(op.mode, false, obj)
}

#[inline(never)]
fn step_realpath<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mode: Mode,
    path: AsyncPath,
    native: bool,
) -> JsResult<StepOutcome<'s>> {
    let [enc_or_opts] = slots(cx, sc.state, S_EXTRA0)?;
    let p = path.into_fs_path(cx)?;
    let v = if native {
        match std::fs::canonicalize(&p.at) {
            Ok(real) => encode_os_name(
                cx,
                sc.record,
                crate::module::plain(real).as_os_str(),
                enc_or_opts,
            )?,
            Err(e) => return Err(p.fail(cx, &e, "realpath")),
        }
    } else {
        let real = match (p.real(), p.given().to_str()) {
            (Ok(Some(r)), _) => r.into_os_string(),
            (_, Some(text)) => {
                let full = realpath::resolve(cx, &[text.to_owned()])?;
                realpath::walk(cx, full)?.into()
            }
            (Err(e), None) => return Err(p.fail(cx, &e, "realpath")),
            (Ok(None), None) => p.given().to_os_string(),
        };
        let opts = match enc_or_opts.as_object() {
            Some(o) => Options::Given(o),
            None if enc_or_opts.is_string() => Options::Named(enc_or_opts),
            None => Options::Empty,
        };
        encode_realpath_result(cx, sc.record, &opts, &real)?
    };
    sc.finish(mode, false, v)
}

// ---- `SimpleOp`: 19 operations, 1 core + 3 shells from 1 table row -------------------------------

pub(super) const OP_ACCESS: u8 = 0;
pub(super) const OP_CHMOD: u8 = 1;
pub(super) const OP_CHOWN: u8 = 2;
pub(super) const OP_COPY_FILE: u8 = 3;
pub(super) const OP_FCHMOD: u8 = 4;
pub(super) const OP_FCHOWN: u8 = 5;
pub(super) const OP_FDATASYNC: u8 = 6;
pub(super) const OP_FSYNC: u8 = 7;
pub(super) const OP_FTRUNCATE: u8 = 8;
pub(super) const OP_FUTIMES: u8 = 9;
pub(super) const OP_LCHOWN: u8 = 10;
pub(super) const OP_LINK: u8 = 11;
pub(super) const OP_LUTIMES: u8 = 12;
pub(super) const OP_MKDTEMP: u8 = 13;
pub(super) const OP_READLINK: u8 = 14;
pub(super) const OP_RENAME: u8 = 15;
pub(super) const OP_STATFS: u8 = 16;
pub(super) const OP_UNLINK: u8 = 17;
pub(super) const OP_UTIMES: u8 = 18;

pub(super) enum Plan {
    Access {
        path: AsyncPath,
        mode: i32,
    },
    Chmod {
        path: AsyncPath,
        mode: u32,
    },
    Chown {
        path: AsyncPath,
        uid: Option<u32>,
        gid: Option<u32>,
        link: bool,
    },
    CopyFile {
        src: AsyncPath,
        dest: AsyncPath,
        mode: i32,
    },
    Fchmod {
        fd: i32,
        mode: u32,
    },
    Fchown {
        fd: i32,
        uid: Option<u32>,
        gid: Option<u32>,
    },
    Fdatasync {
        fd: i32,
    },
    Fsync {
        fd: i32,
    },
    Ftruncate {
        fd: i32,
        len: u64,
        closes: u32,
    },
    Futimes {
        fd: i32,
        atime: f64,
        mtime: f64,
    },
    Link {
        existing: AsyncPath,
        new_path: AsyncPath,
    },
    Mkdtemp {
        prefix: AsyncPath,
    },
    Readlink {
        path: AsyncPath,
    },
    Rename {
        old: AsyncPath,
        new_path: AsyncPath,
    },
    Statfs {
        path: AsyncPath,
        bigint: bool,
    },
    Unlink {
        path: AsyncPath,
    },
    Utimes {
        path: AsyncPath,
        atime: f64,
        mtime: f64,
        link: bool,
    },
}

/// Shape of a `SimpleOp` row: `(arg_count_before_cb, check_cb_first, last_arg_optional)`.
const fn simple_meta(op: u8) -> (usize, bool, bool) {
    match op {
        OP_ACCESS => (2, false, true),
        OP_CHMOD => (2, false, false),
        OP_CHOWN => (3, true, false),
        OP_COPY_FILE => (3, false, true),
        OP_FCHMOD => (2, false, false),
        OP_FCHOWN => (3, false, false),
        OP_FDATASYNC => (1, true, false),
        OP_FSYNC => (1, true, false),
        OP_FTRUNCATE => (2, false, true),
        OP_FUTIMES => (3, false, false),
        OP_LCHOWN => (3, true, false),
        OP_LINK => (2, true, false),
        OP_LUTIMES => (3, true, false),
        OP_MKDTEMP => (2, true, true),
        OP_READLINK => (2, true, true),
        OP_RENAME => (2, true, false),
        OP_STATFS => (2, true, true),
        OP_UNLINK => (1, true, false),
        OP_UTIMES => (3, true, false),
        _ => (1, true, false),
    }
}

fn check_mid_cb<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    mid_cb: &mut Option<Local<'s>>,
) -> JsResult<()> {
    if let Some(cb) = mid_cb.take() {
        checks::function(cx, record, cb, "cb")?;
    }
    Ok(())
}

/// Validates arguments for `op`, checking `mid_cb` at Node's exact callback-validation point.
/// Returns `(plan, encoding_extra)`. Non-generic so there is only one compiled copy.
#[inline(never)]
fn prepare_simple<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    op: u8,
    [a, b, c]: [Local<'s>; 3],
    is_promise: bool,
    mid_cb: &mut Option<Local<'s>>,
) -> JsResult<(Plan, Local<'s>)> {
    let mut extra = Local::undefined();
    let plan = match op {
        OP_ACCESS => {
            let g = checks::given_path(cx, record, a, "path")?;
            check_mid_cb(cx, record, mid_cb)?;
            let mode = checks::valid_mode_0_7(cx, b)?;
            let path = AsyncPath::from_given(cx, g)?;
            Plan::Access { path, mode }
        }
        OP_CHMOD => {
            let g = checks::given_path(cx, record, a, "path")?;
            let mode = checks::mode(cx, record, b, "mode", None)?;
            let path = AsyncPath::from_given(cx, g)?;
            Plan::Chmod { path, mode }
        }
        OP_CHOWN | OP_LCHOWN => {
            let g = checks::given_path(cx, record, a, "path")?;
            let (uid, gid) = checks::check_owner(cx, record, b, c)?;
            let path = AsyncPath::from_given(cx, g)?;
            Plan::Chown {
                path,
                uid,
                gid,
                link: op == OP_LCHOWN,
            }
        }
        OP_COPY_FILE => {
            let src_g = checks::given_path(cx, record, a, "src")?;
            let dest_g = checks::given_path(cx, record, b, "dest")?;
            check_mid_cb(cx, record, mid_cb)?;
            let mode = checks::valid_mode_0_7(cx, c)?;
            let src = AsyncPath::from_given(cx, src_g)?;
            let dest = AsyncPath::from_given(cx, dest_g)?;
            Plan::CopyFile { src, dest, mode }
        }
        OP_FCHMOD => {
            let mode = checks::mode(cx, record, b, "mode", None)?;
            check_mid_cb(cx, record, mid_cb)?;
            let fd = super::fd_of(cx, a)?;
            Plan::Fchmod { fd, mode }
        }
        OP_FCHOWN => {
            let (uid, gid) = checks::check_owner(cx, record, b, c)?;
            check_mid_cb(cx, record, mid_cb)?;
            let fd = super::fd_of(cx, a)?;
            Plan::Fchown { fd, uid, gid }
        }
        OP_FDATASYNC => {
            check_mid_cb(cx, record, mid_cb)?;
            let fd = super::fd_of(cx, a)?;
            Plan::Fdatasync { fd }
        }
        OP_FSYNC => {
            check_mid_cb(cx, record, mid_cb)?;
            let fd = super::fd_of(cx, a)?;
            Plan::Fsync { fd }
        }
        OP_FTRUNCATE => {
            let len_v = if b.is_undefined() { Local::int32(0) } else { b };
            let len = checks::integer(
                cx,
                record,
                len_v,
                "len",
                -checks::MAX_SAFE,
                checks::MAX_SAFE,
            )?;
            let len = len.max(0) as u64;
            check_mid_cb(cx, record, mid_cb)?;
            let fd = super::fd_of(cx, a)?;
            let closes = shared(cx)?.files.closes(fd);
            Plan::Ftruncate { fd, len, closes }
        }
        OP_FUTIMES => {
            let atime = checks::to_unix_timestamp(cx, record, b, "atime")?;
            let mtime = checks::to_unix_timestamp(cx, record, c, "mtime")?;
            check_mid_cb(cx, record, mid_cb)?;
            let fd = super::fd_of(cx, a)?;
            Plan::Futimes { fd, atime, mtime }
        }
        OP_LINK => {
            let existing = checks::given_path(cx, record, a, "existingPath")?;
            let new_p = checks::given_path(cx, record, b, "newPath")?;
            let existing = AsyncPath::from_given(cx, existing)?;
            let new_path = AsyncPath::from_given(cx, new_p)?;
            Plan::Link { existing, new_path }
        }
        OP_LUTIMES | OP_UTIMES => {
            let g = checks::given_path(cx, record, a, "path")?;
            let atime = checks::to_unix_timestamp(cx, record, b, "time")?;
            let mtime = checks::to_unix_timestamp(cx, record, c, "time")?;
            let path = AsyncPath::from_given(cx, g)?;
            Plan::Utimes {
                path,
                atime,
                mtime,
                link: op == OP_LUTIMES,
            }
        }
        OP_MKDTEMP => {
            let opts = checks::options(cx, record, b, Options::Empty)?;
            extra = opts.get(cx, record, Name::Encoding)?;
            let g = checks::given_path(cx, record, a, "prefix")?;
            let raw = g.name(cx)?;
            checks::warn_non_portable_template(cx, record, &raw)?;
            let prefix = AsyncPath::capture(cx, raw)?;
            Plan::Mkdtemp { prefix }
        }
        OP_READLINK => {
            let opts = checks::options(cx, record, b, Options::Empty)?;
            extra = opts.get(cx, record, Name::Encoding)?;
            let name = if is_promise { "oldPath" } else { "path" };
            let g = checks::given_path(cx, record, a, name)?;
            let path = AsyncPath::from_given(cx, g)?;
            Plan::Readlink { path }
        }
        OP_RENAME => {
            let old = checks::given_path(cx, record, a, "oldPath")?;
            let new_p = checks::given_path(cx, record, b, "newPath")?;
            let old = AsyncPath::from_given(cx, old)?;
            let new_path = AsyncPath::from_given(cx, new_p)?;
            Plan::Rename { old, new_path }
        }
        OP_STATFS => {
            let g = checks::given_path(cx, record, a, "path")?;
            let bigint = if b.is_undefined() {
                false
            } else {
                let v = checks::get_name(cx, record, b, Name::BigInt)?;
                cx.to_boolean(v)
            };
            let path = AsyncPath::from_given(cx, g)?;
            Plan::Statfs { path, bigint }
        }
        _ => {
            // OP_UNLINK
            let g = checks::given_path(cx, record, a, "path")?;
            let path = AsyncPath::from_given(cx, g)?;
            Plan::Unlink { path }
        }
    };
    Ok((plan, extra))
}

/// Executes a [`Plan`] synchronously (used by `simple_sync` and single-POLL `step_simple`).
#[inline(never)]
fn exec_plan_here<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    plan: &Plan,
    extra: Local<'s>,
    check_closes: bool,
) -> JsResult<Local<'s>> {
    match plan {
        Plan::Access { path, mode } => {
            let p = path.resolve(cx)?;
            ops::exec_access(cx, &p, *mode)?;
        }
        Plan::Chmod { path, mode } => {
            let p = path.resolve(cx)?;
            ops::exec_chmod(cx, &p, *mode)?;
        }
        Plan::Chown {
            path,
            uid,
            gid,
            link,
        } => {
            let p = path.resolve(cx)?;
            ops::exec_chown(cx, &p, *uid, *gid, *link)?;
        }
        Plan::CopyFile { src, dest, mode } => {
            let (s, d) = (src.resolve(cx)?, dest.resolve(cx)?);
            if let Err(e) = copy::copy_file(&s.at, &d.at, *mode) {
                return Err(throw_uv_pair(
                    cx,
                    copy::copy_error(&e),
                    "copyfile",
                    &s.shown(),
                    &d.shown(),
                ));
            }
        }
        Plan::Fchmod { fd, mode } => {
            let m = *mode;
            ops::on_fd_sync(cx, *fd, "fchmod", |f| ops::fchmod_file(f, m))?;
        }
        Plan::Fchown { fd, uid, gid } => {
            #[cfg(unix)]
            {
                let (u, g) = (*uid, *gid);
                ops::on_fd_sync(cx, *fd, "fchown", |f| ops::fchown_file(f, u, g))?;
            }
            #[cfg(windows)]
            {
                // libuv `uv_fs_fchown` is a no-op on Windows (does not fail with EBADF).
                let _ = (fd, uid, gid);
            }
        }
        Plan::Fdatasync { fd } => {
            ops::on_fd_sync(cx, *fd, "fdatasync", os_files::sync_data)?;
        }
        Plan::Fsync { fd } => {
            ops::on_fd_sync(cx, *fd, "fsync", os_files::sync_all)?;
        }
        Plan::Ftruncate { fd, len, closes } => {
            if check_closes && shared(cx)?.files.closes(*fd) != *closes {
                return Err(throw_uv(cx, uv("EBADF"), "ftruncate", None));
            }
            let n = *len;
            ops::on_fd_sync(cx, *fd, "ftruncate", |f| os_files::set_len(f, n))?;
        }
        Plan::Futimes { fd, atime, mtime } => {
            let (a, m) = (*atime, *mtime);
            ops::on_fd_sync(cx, *fd, "futime", |f| {
                ops::times_of_f64(a, m).and_then(|t| os_files::set_file_times(f, &t))
            })?;
        }
        Plan::Link { existing, new_path } => {
            let (e, n) = (existing.resolve(cx)?, new_path.resolve(cx)?);
            ops::exec_link(cx, &e, &n)?;
        }
        Plan::Mkdtemp { prefix } => {
            let dir_os = run_mkdtemp_os(cx, prefix)?;
            return encode_os_name(cx, record, &dir_os, extra);
        }
        Plan::Readlink { path } => {
            let p = path.resolve(cx)?;
            let target = match std::fs::read_link(&p.at) {
                Ok(t) => crate::module::plain(t),
                Err(e) if cfg!(windows) && e.raw_os_error() == Some(4390) => {
                    return Err(p.fail_uv(cx, uv("EINVAL"), "readlink"));
                }
                Err(e) => return Err(p.fail(cx, &e, "readlink")),
            };
            return encode_os_name(cx, record, target.as_os_str(), extra);
        }
        Plan::Rename { old, new_path } => {
            let (o, n) = (old.resolve(cx)?, new_path.resolve(cx)?);
            ops::exec_rename(cx, &o, &n)?;
        }
        Plan::Statfs { path, bigint } => {
            let p = path.resolve(cx)?;
            return ops::exec_statfs(cx, record, &p, *bigint);
        }
        Plan::Unlink { path } => {
            let p = path.resolve(cx)?;
            super::unlink_at(cx, &p)?;
        }
        Plan::Utimes {
            path,
            atime,
            mtime,
            link,
        } => {
            let p = path.resolve(cx)?;
            ops::exec_utimes(cx, &p, *atime, *mtime, *link)?;
        }
    }
    Ok(Local::undefined())
}

/// Executes a `SimpleOp` in its POLL phase (with Windows pipe thread offload for `f*` ops).
#[inline(never)]
fn step_simple<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mode: Mode,
    plan: Box<Plan>,
    answer: Option<std::io::Result<Gave>>,
) -> JsResult<StepOutcome<'s>> {
    let extra = if matches!(*plan, Plan::Mkdtemp { .. } | Plan::Readlink { .. })
        && cx.array_length(sc.state).unwrap_or(0) > S_EXTRA0
    {
        let [v] = slots(cx, sc.state, S_EXTRA0)?;
        v
    } else {
        Local::undefined()
    };
    if let Some(ans) = answer {
        let syscall = plan_fd_syscall(&plan);
        return match ans {
            Ok(_) => sc.finish(mode, false, Local::undefined()),
            Err(e) => Err(throw_uv(cx, uv_of(&e), syscall, None)),
        };
    }
    // On Windows, a call on a pipe/terminal blocks while another thread/program holds it.
    if cfg!(windows)
        && let Some((fd, syscall, call)) = plan_pipe_call(cx, &plan)?
    {
        let target = sc.thread_target(cx)?;
        let op = PendingOp::Simple { mode, plan };
        match work::submit_thread(cx, target, op, Some((fd, true)), call)? {
            ThreadRun::Spawned | ThreadRun::Deferred => return Ok(StepOutcome::Pending),
            ThreadRun::Ready(_, Ok(_)) => {
                return sc.finish(mode, false, Local::undefined());
            }
            ThreadRun::Ready(_, Err(e)) => return Err(throw_uv(cx, uv_of(&e), syscall, None)),
        }
    }
    let val = exec_plan_here(cx, sc.record, &plan, extra, true)?;
    sc.finish(mode, false, val)
}

fn plan_fd_syscall(plan: &Plan) -> &'static str {
    match plan {
        Plan::Fchmod { .. } => "fchmod",
        Plan::Fchown { .. } => "fchown",
        Plan::Fdatasync { .. } => "fdatasync",
        Plan::Fsync { .. } => "fsync",
        Plan::Ftruncate { .. } => "ftruncate",
        Plan::Futimes { .. } => "futime",
        _ => "fs",
    }
}

fn plan_pipe_call(cx: &mut Cx<'_>, plan: &Plan) -> JsResult<Option<(i32, &'static str, Call)>> {
    let fd = match plan {
        Plan::Fchmod { fd, .. }
        | Plan::Fdatasync { fd }
        | Plan::Fsync { fd }
        | Plan::Ftruncate { fd, .. }
        | Plan::Futimes { fd, .. } => *fd,
        // On Windows `fchown` is a no-op; never offload it.
        _ => return Ok(None),
    };
    if let Plan::Ftruncate { closes, .. } = plan
        && shared(cx)?.files.closes(fd) != *closes
    {
        return Err(throw_uv(cx, uv("EBADF"), "ftruncate", None));
    }
    let rt = shared(cx)?;
    let Ok(file) = rt.files.get(fd) else {
        return Ok(None);
    };
    // Check `write = false` so Windows terminals/consoles also offload (matching old ops.rs).
    if !rt.files.works.is_pipe((fd, false), &file) {
        return Ok(None);
    }
    let syscall = plan_fd_syscall(plan);
    let call: Call = match *plan {
        Plan::Fchmod { mode, .. } => Call::On {
            file,
            call: Box::new(move |f| ops::fchmod_file(f, mode)),
        },
        Plan::Fdatasync { .. } => Call::On {
            file,
            call: Box::new(os_files::sync_data),
        },
        Plan::Fsync { .. } => Call::On {
            file,
            call: Box::new(os_files::sync_all),
        },
        Plan::Ftruncate { len, .. } => Call::On {
            file,
            call: Box::new(move |f| os_files::set_len(f, len)),
        },
        Plan::Futimes { atime, mtime, .. } => Call::On {
            file,
            call: Box::new(move |f| {
                ops::times_of_f64(atime, mtime).and_then(|t| os_files::set_file_times(f, &t))
            }),
        },
        _ => return Ok(None),
    };
    Ok(Some((fd, syscall, call)))
}

/// Thin const-generic shell 1: sync form (`fs.xSync`).
pub(super) fn simple_sync<'s, const OP: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    run_simple_sync(cx, &args, OP)
}

#[inline(never)]
fn run_simple_sync<'s>(cx: &mut Cx<'s>, args: &Args<'s>, op: u8) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let mut no_cb = None;
    let (plan, extra) = prepare_simple(
        cx,
        record,
        op,
        [args.get(0), args.get(1), args.get(2)],
        false,
        &mut no_cb,
    )?;
    exec_plan_here(cx, record, &plan, extra, false)
}

/// Thin const-generic shell 2: callback form (`fs.x`).
pub(super) fn simple_cb<'s, const OP: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    run_simple_cb(cx, &args, OP)
}

#[inline(never)]
fn run_simple_cb<'s>(cx: &mut Cx<'s>, args: &Args<'s>, op: u8) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (count, first, optional) = simple_meta(op);
    let at = if optional && args.get(count - 1).is_callable() {
        count - 1
    } else {
        count
    };
    let cb = args.get(at);
    let mut a = [args.get(0), args.get(1), args.get(2)];
    if let Some(slot) = a.get_mut(at) {
        *slot = Local::undefined();
    }
    for slot in a.iter_mut().skip(count) {
        *slot = Local::undefined();
    }
    let mut pending_cb = Some(cb);
    if first {
        check_mid_cb(cx, record, &mut pending_cb)?;
    }
    let (plan, extra) = prepare_simple(cx, record, op, a, false, &mut pending_cb)?;
    check_mid_cb(cx, record, &mut pending_cb)?;
    let pending = plan_to_pending(plan, Mode::Callback);
    let extras = if extra.is_undefined() {
        &[][..]
    } else {
        std::slice::from_ref(&extra)
    };
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        extras,
        pending,
    )?;
    Ok(Local::undefined())
}

fn plan_to_pending(plan: Plan, mode: Mode) -> PendingOp {
    match plan {
        Plan::Access { path, mode: am } => PendingOp::Access {
            mode,
            path,
            access_mode: am,
        },
        Plan::CopyFile {
            src,
            dest,
            mode: flags,
        } => PendingOp::CopyFile(Box::new(CopyFileOp {
            mode,
            src,
            dest,
            flags,
            stage: CopyStage::Start,
        })),
        plan => PendingOp::Simple {
            mode,
            plan: Box::new(plan),
        },
    }
}

/// Thin const-generic shell 3: promise form (`fs.promises.x`).
pub(super) fn simple_promise<'s, const OP: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    run_simple_promise(cx, this, &args, OP)
}

#[inline(never)]
fn run_simple_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    op: u8,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let promise = new_promise(cx);
    let started = (|| -> JsResult<()> {
        let mut no_cb = None;
        let (plan, extra) = prepare_simple(
            cx,
            record,
            op,
            [args.get(0), args.get(1), args.get(2)],
            true,
            &mut no_cb,
        )?;
        let pending = plan_to_pending(plan, Mode::Promise);
        let extras = if extra.is_undefined() {
            &[][..]
        } else {
            std::slice::from_ref(&extra)
        };
        schedule_op_extra(
            cx,
            record,
            promise.into(),
            args.callee().into(),
            this,
            extras,
            pending,
        )
    })();
    match started {
        Ok(()) => Ok(promise.into()),
        Err(t) => reject_thrown(cx, promise, t),
    }
}

/// Schedules a `SimpleOp` fd operation (`fchmod`, `fchown`, `fdatasync`, `fsync`, `ftruncate`,
/// `futimes`) directly as a `PendingOp::Simple` returning a Promise (for `FileHandle`).
#[inline(never)]
pub(super) fn schedule_simple_fd_promise<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    op: u8,
    args: [Local<'s>; 3],
) -> JsResult<Local<'s, JsObject>> {
    let mut no_cb = None;
    let (plan, _) = prepare_simple(cx, record, op, args, true, &mut no_cb)?;
    let promise = new_promise(cx);
    let pending = PendingOp::Simple {
        mode: Mode::Promise,
        plan: Box::new(plan),
    };
    schedule_op_extra(cx, record, promise.into(), origin.0, origin.1, &[], pending)?;
    Ok(promise)
}

pub(super) fn schedule_fstat_promise<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    fd: i32,
    bigint: bool,
) -> JsResult<Local<'s, JsObject>> {
    let promise = new_promise(cx);
    let op = PendingOp::Fstat {
        mode: Mode::Promise,
        fd,
        bigint,
    };
    schedule_op_extra(cx, record, promise.into(), origin.0, origin.1, &[], op)?;
    Ok(promise)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn schedule_read_promise<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    fd: i32,
    view: Local<'s>,
    offset: u64,
    length: u64,
    at: Option<u64>,
) -> JsResult<Local<'s, JsObject>> {
    let promise = new_promise(cx);
    let op = PendingOp::Read {
        mode: Mode::Promise,
        fd,
        offset,
        length,
        at,
    };
    schedule_op_extra(
        cx,
        record,
        promise.into(),
        origin.0,
        origin.1,
        &[Local::undefined(), view],
        op,
    )?;
    Ok(promise)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn schedule_write_promise<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    fd: i32,
    view: Local<'s>,
    offset: u64,
    length: u64,
    at: Option<u64>,
    closes: u32,
) -> JsResult<Local<'s, JsObject>> {
    let promise = new_promise(cx);
    let op = PendingOp::Write {
        mode: Mode::Promise,
        fd,
        offset,
        length,
        at,
        closes,
    };
    schedule_op_extra(
        cx,
        record,
        promise.into(),
        origin.0,
        origin.1,
        &[view, view],
        op,
    )?;
    Ok(promise)
}

pub(super) fn schedule_readv_promise<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    fd: i32,
    views: Local<'s>,
    at: Option<u64>,
) -> JsResult<Local<'s, JsObject>> {
    let promise = new_promise(cx);
    let op = PendingOp::Readv {
        mode: Mode::Promise,
        fd,
        at,
    };
    schedule_op_extra(cx, record, promise.into(), origin.0, origin.1, &[views], op)?;
    Ok(promise)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn schedule_writev_promise<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    fd: i32,
    views: Local<'s>,
    at: Option<u64>,
    closes: u32,
    min_size: f64,
) -> JsResult<Local<'s, JsObject>> {
    let promise = new_promise(cx);
    let op = PendingOp::Writev {
        mode: Mode::Promise,
        fd,
        at,
        closes,
        min_size,
    };
    schedule_op_extra(cx, record, promise.into(), origin.0, origin.1, &[views], op)?;
    Ok(promise)
}

// ---- `CopyFile` step -----------------------------------------------------------------------------

#[inline(never)]
fn step_copy_file<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut op: Box<CopyFileOp>,
    answer: Option<std::io::Result<Gave>>,
) -> JsResult<StepOutcome<'s>> {
    let (s, d) = (op.src.resolve(cx)?, op.dest.resolve(cx)?);
    let fail = |cx: &mut Cx<'s>, e: &std::io::Error| {
        Err(throw_uv_pair(
            cx,
            copy::copy_error(e),
            "copyfile",
            &s.shown(),
            &d.shown(),
        ))
    };
    let stage = std::mem::replace(&mut op.stage, CopyStage::Start);
    let mode = op.mode;
    let flags = op.flags;
    match stage {
        CopyStage::Thread => match answer {
            Some(Ok(_)) => sc.finish(mode, false, Local::undefined()),
            Some(Err(e)) => fail(cx, &e),
            None => sc.finish(mode, false, Local::undefined()),
        },
        #[cfg(unix)]
        CopyStage::Steps(mut fc) => {
            if sc.early {
                loop {
                    match fc.step() {
                        Ok(true) => return sc.finish(mode, false, Local::undefined()),
                        Ok(false) => {}
                        Err(e) => return fail(cx, &e),
                    }
                }
            }
            match fc.step() {
                Ok(true) => sc.finish(mode, false, Local::undefined()),
                Ok(false) => {
                    op.stage = CopyStage::Steps(fc);
                    sc.next_poll(cx, PendingOp::CopyFile(op))
                }
                Err(e) => fail(cx, &e),
            }
        }
        CopyStage::Start => {
            if copy::one_call(&s.at, &d.at) {
                let target = sc.thread_target(cx)?;
                let call = Call::Copy {
                    src: s.at.clone(),
                    dest: d.at.clone(),
                    mode: flags,
                };
                // Keep `CopyStage::Start` when `early`/ending so `ThreadRun::Deferred` does not
                // leave `op` in `CopyStage::Thread` (which would later skip copying).
                op.stage = if sc.early || shared(cx)?.files.works.ending() {
                    CopyStage::Start
                } else {
                    CopyStage::Thread
                };
                return match work::submit_thread(cx, target, PendingOp::CopyFile(op), None, call)? {
                    ThreadRun::Spawned | ThreadRun::Deferred => Ok(StepOutcome::Pending),
                    ThreadRun::Ready(_, Ok(_)) => sc.finish(mode, false, Local::undefined()),
                    ThreadRun::Ready(_, Err(e)) => fail(cx, &e),
                };
            }
            #[cfg(unix)]
            {
                match FileCopy::begin(&s.at, &d.at, flags, true) {
                    Ok(None) => sc.finish(mode, false, Local::undefined()),
                    Ok(Some(mut fc)) => {
                        if sc.early {
                            loop {
                                match fc.step() {
                                    Ok(true) => return sc.finish(mode, false, Local::undefined()),
                                    Ok(false) => {}
                                    Err(e) => return fail(cx, &e),
                                }
                            }
                        }
                        match fc.step() {
                            Ok(true) => sc.finish(mode, false, Local::undefined()),
                            Ok(false) => {
                                op.stage = CopyStage::Steps(fc);
                                sc.next_poll(cx, PendingOp::CopyFile(op))
                            }
                            Err(e) => fail(cx, &e),
                        }
                    }
                    Err(e) => fail(cx, &e),
                }
            }
            #[cfg(windows)]
            {
                match copy::copy_file(&s.at, &d.at, flags) {
                    Ok(()) => sc.finish(mode, false, Local::undefined()),
                    Err(e) => fail(cx, &e),
                }
            }
        }
    }
}

// ---- `open`, `close`, `stat`, `lstat`, `fstat`, `mkdir`, `read`, `write`, `readv`, `writev` -----

#[inline(never)]
fn step_open<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mode: Mode,
    path: AsyncPath,
    (flags, file_mode): (i32, u32),
    answer: Option<std::io::Result<Gave>>,
) -> JsResult<StepOutcome<'s>> {
    let p = path.resolve(cx)?;
    let file = match answer {
        Some(Ok(Gave::File(f))) => Ok(f),
        Some(Err(e)) => Err(e),
        _ if files::open_waits(&p.at, flags) => {
            let op = PendingOp::Open {
                mode,
                path,
                flags,
                file_mode,
            };
            match open_via_thread(cx, sc, p.at.clone(), flags, file_mode, op)? {
                None => return Ok(StepOutcome::Pending),
                Some((_, res)) => res,
            }
        }
        _ => files::open(&p.at, flags, file_mode),
    };
    let fd = super::opened(cx, &p, file)?;
    sc.finish(mode, false, fd)
}

#[inline(never)]
fn step_read<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mode: Mode,
    (fd, offset, length, at): (i32, u64, u64, Option<u64>),
    answer: Option<std::io::Result<Gave>>,
) -> JsResult<StepOutcome<'s>> {
    let [view] = slots(cx, sc.state, S_EXTRA1)?;
    let (buffer, start, len) = super::view_bytes(cx, view)?;
    let room = len.saturating_sub(offset).min(length).min(super::IO_MAX);
    let to = start + offset.min(len);
    let count = usize::try_from(room).unwrap_or(0);
    let read = match answer {
        Some(Ok(gave)) => {
            let bytes = super::bytes_read(gave);
            let got = bytes.get(..count).unwrap_or(&bytes);
            cx.write_buffer_bytes(buffer, to, got)?;
            Ok(bytes.len())
        }
        Some(Err(e)) => Err(e),
        None => {
            if let Some(res) = try_pipe_read(cx, fd, count, at)? {
                match res {
                    PipeRead::Immediate(Ok(bytes)) => {
                        let got = bytes.get(..count).unwrap_or(&bytes);
                        cx.write_buffer_bytes(buffer, to, got)?;
                        Ok(bytes.len())
                    }
                    PipeRead::Immediate(Err(e)) => Err(e),
                    PipeRead::Call(call) => {
                        let target = sc.thread_target(cx)?;
                        let op = PendingOp::Read {
                            mode,
                            fd,
                            offset,
                            length,
                            at,
                        };
                        match work::submit_thread(cx, target, op, Some((fd, false)), call)? {
                            ThreadRun::Spawned | ThreadRun::Deferred => {
                                return Ok(StepOutcome::Pending);
                            }
                            ThreadRun::Ready(_, Ok(gave)) => {
                                let bytes = super::bytes_read(gave);
                                let got = bytes.get(..count).unwrap_or(&bytes);
                                cx.write_buffer_bytes(buffer, to, got)?;
                                Ok(bytes.len())
                            }
                            ThreadRun::Ready(_, Err(e)) => Err(e),
                        }
                    }
                }
            } else {
                super::read_into(cx, fd, buffer, to, room, at)?
            }
        }
    };
    let n = super::read_count(cx, read)?;
    sc.finish(mode, false, n)
}

enum PipeRead {
    Immediate(std::io::Result<Vec<u8>>),
    Call(Call),
}

fn try_pipe_read(
    cx: &mut Cx<'_>,
    fd: i32,
    count: usize,
    at: Option<u64>,
) -> JsResult<Option<PipeRead>> {
    let rt = shared(cx)?;
    let way = (fd, false);
    let works = &rt.files.works;
    let Ok(file) = rt.files.get(fd) else {
        return Ok(None);
    };
    if !works.is_pipe(way, &file) {
        return Ok(None);
    }
    if works.can_try(way, at) {
        let mut bytes: Vec<u8> = vec![0; count.min(files::PIECE_NO_SIZE)];
        if let Some(read) = os_files::read_now(&file, &mut bytes) {
            return Ok(Some(PipeRead::Immediate(files::read_result(read).map(
                |n| {
                    bytes.truncate(n);
                    bytes
                },
            ))));
        }
    }
    Ok(Some(PipeRead::Call(Call::Read {
        file,
        fd,
        count,
        at,
    })))
}

enum PipeWrite {
    Immediate(std::io::Result<usize>),
    Call(Call),
}

fn try_pipe_write(
    cx: &mut Cx<'_>,
    fd: i32,
    bytes: &mut Vec<u8>,
    at: Option<u64>,
) -> JsResult<Option<PipeWrite>> {
    let rt = shared(cx)?;
    let way = (fd, true);
    let works = &rt.files.works;
    let Ok(file) = rt.files.get(fd) else {
        return Ok(None);
    };
    if !works.is_pipe(way, &file) {
        return Ok(None);
    }
    if matches!(fd, 1 | 2) && !matches!(rt.out.captured(), Ok(None)) {
        return Ok(None);
    }
    let mut from = 0;
    if works.can_try(way, at)
        && bytes.len() <= super::AT_ONCE
        && let Some(written) = os_files::write_now(&file, bytes)
    {
        match written {
            Ok(n) if n < bytes.len() => from = n,
            r => return Ok(Some(PipeWrite::Immediate(r))),
        }
    }
    let parts = files::in_parts(&file, fd);
    Ok(Some(PipeWrite::Call(Call::Write {
        file,
        fd,
        bytes: std::mem::take(bytes),
        from,
        at,
        parts,
    })))
}

#[inline(never)]
fn step_write<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mode: Mode,
    (fd, offset, length, at, closes): (i32, u64, u64, Option<u64>, u32),
    answer: Option<std::io::Result<Gave>>,
) -> JsResult<StepOutcome<'s>> {
    let written = match answer {
        Some(Ok(Gave::Count(n))) => Ok(n),
        Some(Err(e)) => Err(e),
        _ => {
            if shared(cx)?.files.closes(fd) != closes {
                return Err(throw_uv_of_js(cx, uv("EBADF"), "write"));
            }
            let [view] = slots(cx, sc.state, S_EXTRA0)?;
            let mut bytes = super::bytes_at(cx, view, offset, length)?;
            if let Some(pw) = try_pipe_write(cx, fd, &mut bytes, at)? {
                match pw {
                    PipeWrite::Immediate(r) => r,
                    PipeWrite::Call(call) => {
                        let target = sc.thread_target(cx)?;
                        let op = PendingOp::Write {
                            mode,
                            fd,
                            offset,
                            length,
                            at,
                            closes,
                        };
                        match work::submit_thread(cx, target, op, Some((fd, true)), call)? {
                            ThreadRun::Spawned | ThreadRun::Deferred => {
                                return Ok(StepOutcome::Pending);
                            }
                            ThreadRun::Ready(_, Ok(Gave::Count(n))) => Ok(n),
                            ThreadRun::Ready(_, Err(e)) => Err(e),
                            ThreadRun::Ready(_, _) => Ok(0),
                        }
                    }
                }
            } else {
                let rt = shared(cx)?;
                rt.files.write(&rt.out, fd, &bytes, at)
            }
        }
    };
    let n = written
        .map(|n| Local::number(n as f64))
        .map_err(|e| throw_uv_of_js(cx, uv_of(&e), "write"))?;
    sc.finish(mode, false, n)
}

#[inline(never)]
fn step_readv<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mode: Mode,
    fd: i32,
    at: Option<u64>,
    answer: Option<std::io::Result<Gave>>,
) -> JsResult<StepOutcome<'s>> {
    let [views_arg] = slots(cx, sc.state, S_EXTRA0)?;
    let list = cx.scratch_list();
    let places = ops::views_of(cx, views_arg, &list)?;
    if places.is_empty() {
        return Err(throw_uv(cx, uv("EINVAL"), "read", None));
    }
    let room = places
        .iter()
        .map(|(_, len)| *len)
        .fold(0u64, u64::saturating_add)
        .min(super::IO_MAX);
    let room = usize::try_from(room).unwrap_or(0);
    let read = match answer {
        Some(Ok(gave)) => Ok(super::bytes_read(gave)),
        Some(Err(e)) => Err(e),
        None => {
            if let Some(pr) = try_pipe_read(cx, fd, room, at)? {
                match pr {
                    PipeRead::Immediate(r) => r,
                    PipeRead::Call(call) => {
                        let target = sc.thread_target(cx)?;
                        let op = PendingOp::Readv { mode, fd, at };
                        match work::submit_thread(cx, target, op, Some((fd, false)), call)? {
                            ThreadRun::Spawned | ThreadRun::Deferred => {
                                return Ok(StepOutcome::Pending);
                            }
                            ThreadRun::Ready(_, Ok(gave)) => Ok(super::bytes_read(gave)),
                            ThreadRun::Ready(_, Err(e)) => Err(e),
                        }
                    }
                }
            } else {
                let mut bytes: Vec<u8> = vec![0; room];
                shared(cx)?.files.read(fd, &mut bytes, at).map(|n| {
                    bytes.truncate(n);
                    bytes
                })
            }
        }
    };
    let bytes = read.map_err(|e| throw_uv(cx, uv_of(&e), "read", None))?;
    let n = ops::scatter_readv(cx, &list, &places, &bytes)?;
    sc.finish(mode, false, n)
}

#[inline(never)]
fn step_writev<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mode: Mode,
    (fd, at, closes, min_size): (i32, Option<u64>, u32, f64),
    answer: Option<std::io::Result<Gave>>,
) -> JsResult<StepOutcome<'s>> {
    let written = match answer {
        Some(Ok(Gave::Count(n))) => Ok(n),
        Some(Err(e)) => Err(e),
        _ => {
            if shared(cx)?.files.closes(fd) != closes {
                return Err(throw_uv(cx, uv("EBADF"), "write", None));
            }
            let [views_arg] = slots(cx, sc.state, S_EXTRA0)?;
            let mut bytes = ops::gather_writev(cx, views_arg, Some(min_size))?;
            if let Some(pw) = try_pipe_write(cx, fd, &mut bytes, at)? {
                match pw {
                    PipeWrite::Immediate(r) => r,
                    PipeWrite::Call(call) => {
                        let target = sc.thread_target(cx)?;
                        let op = PendingOp::Writev {
                            mode,
                            fd,
                            at,
                            closes,
                            min_size,
                        };
                        match work::submit_thread(cx, target, op, Some((fd, true)), call)? {
                            ThreadRun::Spawned | ThreadRun::Deferred => {
                                return Ok(StepOutcome::Pending);
                            }
                            ThreadRun::Ready(_, Ok(Gave::Count(n))) => Ok(n),
                            ThreadRun::Ready(_, Err(e)) => Err(e),
                            ThreadRun::Ready(_, _) => Ok(0),
                        }
                    }
                }
            } else {
                let rt = shared(cx)?;
                rt.files.write(&rt.out, fd, &bytes, at)
            }
        }
    };
    let n = written
        .map(|n| Local::number(n as f64))
        .map_err(|e| throw_uv(cx, uv_of(&e), "write", None))?;
    sc.finish(mode, false, n)
}

// ---- `ReaddirWalk` (multi-POLL LIFO for `promises.readdir({ recursive: true })`) ----------------

#[inline(never)]
fn step_readdir_walk<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut op: Box<ReaddirWalkOp>,
) -> JsResult<StepOutcome<'s>> {
    let [results_v] = slots(cx, sc.state, S_EXTRA0)?;
    let results = match results_v.as_array() {
        Some(a) => a,
        None => {
            let a = cx.new_array();
            front::put_slot(cx, sc.state.into(), S_EXTRA0, a);
            a
        }
    };
    let (parent, shown) = if !op.started {
        let p = op.base.resolve(cx)?;
        (p.given().to_os_string(), OsString::new())
    } else if let Some(pair) = op.stack.pop() {
        pair
    } else {
        return sc.finish(op.mode, false, results.into());
    };
    let (list, subdirs_meta) = with_async_folder(cx, &op.base, |cx| {
        let path = FsPath::of(cx, parent.clone())?;
        let list = super::read_entries(cx, &path, true)?;
        let mut is_dirs: Vec<bool> = Vec::with_capacity(list.len());
        for (name, kind) in &list {
            let full = super::below(&parent, name);
            let is_folder = match *kind {
                super::KIND_FOLDER => true,
                super::KIND_LINK if !op.with_file_types => FsPath::of(cx, full)?.is_folder(),
                _ => false,
            };
            is_dirs.push(is_folder);
        }
        Ok((list, is_dirs))
    })?;
    let dirent_rec = front::dirent_record(cx, sc.record)?;
    let parent_val = if op.with_file_types {
        parts::exact(cx, sc.record, &parent)?
    } else {
        Local::undefined()
    };
    let start_len = cx.array_length(results).unwrap_or(0);
    let mut subdirs: Vec<(OsString, OsString)> = Vec::new();
    for (out_len, ((name, kind), is_folder)) in
        (start_len..).zip(list.into_iter().zip(subdirs_meta))
    {
        let full = super::below(&parent, &name);
        let place = if shown.is_empty() {
            name.clone()
        } else {
            super::below(&shown, &name)
        };
        let entry = if op.with_file_types {
            let n = op.names.value(cx, sc.record, &name)?;
            stats::entry(cx, dirent_rec, n, Local::int32(kind), parent_val)?
        } else {
            op.names.value(cx, sc.record, &place)?
        };
        cx.create_data_property_index_or_throw(results, out_len, entry)?;
        if is_folder {
            subdirs.push((full, place));
        }
    }
    op.stack.extend(subdirs);
    if op.stack.is_empty() {
        sc.finish(op.mode, false, results.into())
    } else {
        op.started = true;
        sc.next_poll(cx, PendingOp::ReaddirWalk(op))
    }
}

// ---- `ReadFileOp` (4-POLL state machine matching Node 24.22.1) -----------------------------------

#[inline(never)]
fn step_read_file<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut op: Box<ReadFileOp>,
    answer: Option<std::io::Result<Gave>>,
) -> JsResult<StepOutcome<'s>> {
    let stage = std::mem::replace(&mut op.stage, ReadFileStage::Stat { fd: -1 });
    match stage {
        ReadFileStage::Open { path, flags } => {
            let p = path.resolve(cx)?;
            let file = match answer {
                Some(Ok(Gave::File(f))) => Ok(f),
                Some(Err(e)) => Err(e),
                _ if files::open_waits(&p.at, flags) => {
                    op.stage = ReadFileStage::Open { path, flags };
                    match open_via_thread(
                        cx,
                        sc,
                        p.at.clone(),
                        flags,
                        0o666,
                        PendingOp::ReadFile(op),
                    )? {
                        None => return Ok(StepOutcome::Pending),
                        Some((boxed, res)) => {
                            let PendingOp::ReadFile(o) = *boxed else {
                                return Ok(StepOutcome::Pending);
                            };
                            op = o;
                            res
                        }
                    }
                }
                _ => files::open(&p.at, flags, 0o666),
            };
            let fd = match file {
                Ok(f) => shared(cx)?.files.add(f),
                Err(e) => return Err(p.fail(cx, &e, "open")),
            };
            if op.defer_enc {
                let enc_r = (|| -> JsResult<(Local<'s>, bool, bool, Option<Enc>)> {
                    let [opts_v] = slots(cx, sc.state, S_EXTRA1)?;
                    let encoding = checks::get_name(cx, sc.record, opts_v, Name::Encoding)?;
                    let (is_utf8, has_enc_val, enc) = decode_read_enc(cx, encoding)?;
                    Ok((encoding, is_utf8, has_enc_val, enc))
                })();
                match enc_r {
                    Ok((encoding, is_utf8, has_enc_val, enc)) => {
                        front::put_slot(cx, sc.state.into(), S_EXTRA1, encoding);
                        op.is_utf8 = is_utf8;
                        op.has_enc_val = has_enc_val;
                        op.enc = enc;
                        op.defer_enc = false;
                    }
                    Err(t) => {
                        let e = cx.catch_exception(t)?;
                        return read_file_fail(cx, sc, op, fd, e);
                    }
                }
            }
            if !sc.early && op.mode == Mode::Promise && op.has_signal {
                let [signal] = slots(cx, sc.state, S_EXTRA0)?;
                match checks::check_aborted_err(cx, sc.record, signal) {
                    Ok(Some(abort_err)) => return read_file_fail(cx, sc, op, fd, abort_err),
                    Ok(None) => {}
                    Err(t) => {
                        let e = cx.catch_exception(t)?;
                        return read_file_fail(cx, sc, op, fd, e);
                    }
                }
            }
            op.stage = ReadFileStage::Stat { fd };
            sc.next_poll(cx, PendingOp::ReadFile(op))
        }
        ReadFileStage::Stat { fd } => {
            let size_r = (|| -> JsResult<u64> {
                let f = shared(cx)?
                    .files
                    .get(fd)
                    .map_err(|e| throw_uv(cx, uv_of(&e), "fstat", None))?;
                let size = files::size_of_open(&f);
                super::check_size(cx, size, false)?;
                Ok(size)
            })();
            let size = match size_r {
                Ok(s) => s,
                Err(t) => {
                    let e = cx.catch_exception(t)?;
                    return read_file_fail(cx, sc, op, fd, e);
                }
            };
            if !sc.early && op.has_signal {
                let [signal] = slots(cx, sc.state, S_EXTRA0)?;
                match checks::check_aborted_err(cx, sc.record, signal) {
                    Ok(Some(abort_err)) => return read_file_fail(cx, sc, op, fd, abort_err),
                    Ok(None) => {}
                    Err(t) => {
                        let e = cx.catch_exception(t)?;
                        return read_file_fail(cx, sc, op, fd, e);
                    }
                }
            }
            if size == 0 || op.is_utf8 {
                op.stage = ReadFileStage::ReadPieces {
                    fd,
                    pieces: files::Pieces::new(size),
                    is_unsized: size == 0,
                };
            } else {
                let k = checks::keep(cx, sc.record)?;
                let buf = match super::empty_buffer(cx, k, size) {
                    Ok(b) => b,
                    Err(t) => {
                        let e = cx.catch_exception(t)?;
                        return read_file_fail(cx, sc, op, fd, e);
                    }
                };
                front::put_slot(cx, sc.state.into(), S_EXTRA2, buf);
                op.stage = ReadFileStage::ReadSized { fd, pos: 0, size };
            }
            sc.next_poll(cx, PendingOp::ReadFile(op))
        }
        ReadFileStage::ReadPieces {
            fd,
            mut pieces,
            is_unsized,
        } => {
            let end_r = match answer {
                Some(Ok(gave)) => {
                    let bytes = super::bytes_read(gave);
                    Ok(pieces.add(&bytes))
                }
                Some(Err(e)) => Err(e),
                None => {
                    if is_unsized
                        && let Some(pr) = try_pipe_read(cx, fd, files::PIECE_NO_SIZE, None)?
                    {
                        match pr {
                            PipeRead::Immediate(Ok(bytes)) => Ok(pieces.add(&bytes)),
                            PipeRead::Immediate(Err(e)) => Err(e),
                            PipeRead::Call(call) => {
                                let target = sc.thread_target(cx)?;
                                op.stage = ReadFileStage::ReadPieces {
                                    fd,
                                    pieces,
                                    is_unsized,
                                };
                                match work::submit_thread(
                                    cx,
                                    target,
                                    PendingOp::ReadFile(op),
                                    Some((fd, false)),
                                    call,
                                )? {
                                    ThreadRun::Spawned | ThreadRun::Deferred => {
                                        return Ok(StepOutcome::Pending);
                                    }
                                    ThreadRun::Ready(boxed, Ok(gave)) => {
                                        let PendingOp::ReadFile(mut o) = *boxed else {
                                            return Ok(StepOutcome::Pending);
                                        };
                                        let ReadFileStage::ReadPieces { pieces: p, .. } =
                                            std::mem::replace(
                                                &mut o.stage,
                                                ReadFileStage::Stat { fd: -1 },
                                            )
                                        else {
                                            return Ok(StepOutcome::Pending);
                                        };
                                        op = o;
                                        pieces = p;
                                        let bytes = super::bytes_read(gave);
                                        Ok(pieces.add(&bytes))
                                    }
                                    ThreadRun::Ready(boxed, Err(e)) => {
                                        let PendingOp::ReadFile(o) = *boxed else {
                                            return Ok(StepOutcome::Pending);
                                        };
                                        op = o;
                                        let err = uv_err(cx, &e, "read")?;
                                        return read_file_fail(cx, sc, op, fd, err);
                                    }
                                }
                            }
                        }
                    } else {
                        let rt = shared(cx)?;
                        pieces.next(|buf| rt.files.read(fd, buf, None))
                    }
                }
            };
            match end_r {
                Err(e) => {
                    let err = uv_err(cx, &e, "read")?;
                    read_file_fail(cx, sc, op, fd, err)
                }
                Ok(true) => {
                    let bytes = pieces.end();
                    if op.is_user_fd {
                        return read_file_finish_bytes(cx, sc, &op, bytes);
                    }
                    op.stage = ReadFileStage::Close {
                        fd,
                        has_err: false,
                        bytes: Some(bytes),
                        sized: None,
                    };
                    sc.next_poll(cx, PendingOp::ReadFile(op))
                }
                Ok(false) => {
                    if !sc.early && op.has_signal {
                        let [signal] = slots(cx, sc.state, S_EXTRA0)?;
                        match checks::check_aborted_err(cx, sc.record, signal) {
                            Ok(Some(abort_err)) => {
                                return read_file_fail(cx, sc, op, fd, abort_err);
                            }
                            Ok(None) => {}
                            Err(t) => {
                                let e = cx.catch_exception(t)?;
                                return read_file_fail(cx, sc, op, fd, e);
                            }
                        }
                    }
                    op.stage = ReadFileStage::ReadPieces {
                        fd,
                        pieces,
                        is_unsized,
                    };
                    sc.next_poll(cx, PendingOp::ReadFile(op))
                }
            }
        }
        ReadFileStage::ReadSized { fd, mut pos, size } => {
            let [buf_v] = slots(cx, sc.state, S_EXTRA2)?;
            let chunk = (size - pos).min(READ_CHUNK);
            let read_r = match (|| -> JsResult<std::io::Result<usize>> {
                let (buffer, start, len) = super::view_bytes(cx, buf_v)?;
                let room = len.saturating_sub(pos).min(chunk).min(super::IO_MAX);
                super::read_into(cx, fd, buffer, start + pos.min(len), room, None)
            })() {
                Ok(r) => r,
                Err(t) => {
                    let e = cx.catch_exception(t)?;
                    return read_file_fail(cx, sc, op, fd, e);
                }
            };
            match read_r {
                Err(e) => {
                    let err = uv_err(cx, &e, "read")?;
                    read_file_fail(cx, sc, op, fd, err)
                }
                Ok(n) => {
                    pos += n as u64;
                    if n == 0 || pos >= size {
                        if op.is_user_fd {
                            return read_file_finish_sized(cx, sc, &op, buf_v, (pos, size));
                        }
                        op.stage = ReadFileStage::Close {
                            fd,
                            has_err: false,
                            bytes: None,
                            sized: Some((pos, size)),
                        };
                    } else {
                        if !sc.early && op.has_signal {
                            let [signal] = slots(cx, sc.state, S_EXTRA0)?;
                            match checks::check_aborted_err(cx, sc.record, signal) {
                                Ok(Some(abort_err)) => {
                                    return read_file_fail(cx, sc, op, fd, abort_err);
                                }
                                Ok(None) => {}
                                Err(t) => {
                                    let e = cx.catch_exception(t)?;
                                    return read_file_fail(cx, sc, op, fd, e);
                                }
                            }
                        }
                        op.stage = ReadFileStage::ReadSized { fd, pos, size };
                    }
                    sc.next_poll(cx, PendingOp::ReadFile(op))
                }
            }
        }
        ReadFileStage::Close {
            fd,
            has_err,
            bytes,
            sized,
        } => {
            let op_err = if has_err {
                let [v] = slots(cx, sc.state, S_EXTRA3)?;
                Some(v)
            } else {
                None
            };
            if let Some(final_err) = close_and_agg(cx, fd, op_err)? {
                return sc.finish(op.mode, true, final_err);
            }
            if let Some(bytes) = bytes {
                read_file_finish_bytes(cx, sc, &op, bytes)
            } else if let Some((pos, size)) = sized {
                let [buf_v] = slots(cx, sc.state, S_EXTRA2)?;
                read_file_finish_sized(cx, sc, &op, buf_v, (pos, size))
            } else {
                sc.finish(op.mode, false, Local::undefined())
            }
        }
    }
}

#[inline(never)]
fn read_file_fail<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut op: Box<ReadFileOp>,
    fd: i32,
    err: Local<'s>,
) -> JsResult<StepOutcome<'s>> {
    if op.is_user_fd {
        if op.is_handle_promise || sc.early {
            return sc.finish(op.mode, true, err);
        }
        let [cb] = slots(cx, sc.state, S_TARGET)?;
        return Ok(StepOutcome::NextTick {
            cb,
            args: [err, Local::undefined()],
            argc: 1,
        });
    }
    front::put_slot(cx, sc.state.into(), S_EXTRA3, err);
    op.stage = ReadFileStage::Close {
        fd,
        has_err: true,
        bytes: None,
        sized: None,
    };
    sc.next_poll(cx, PendingOp::ReadFile(op))
}

#[inline(never)]
fn read_file_finish_bytes<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    op: &ReadFileOp,
    bytes: Vec<u8>,
) -> JsResult<StepOutcome<'s>> {
    let val = decode_file_bytes(cx, sc.record, sc.state, op, bytes)?;
    if op.is_user_fd && !op.is_handle_promise && !sc.early {
        let [cb] = slots(cx, sc.state, S_TARGET)?;
        return Ok(StepOutcome::NextTick {
            cb,
            args: [Local::null(), val],
            argc: 2,
        });
    }
    sc.finish(op.mode, false, val)
}

#[inline(never)]
fn read_file_finish_sized<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    op: &ReadFileOp,
    buf_v: Local<'s>,
    (pos, size): (u64, u64),
) -> JsResult<StepOutcome<'s>> {
    let mut data = buf_v;
    if pos < size {
        let slice = cx.get_v(data, "slice")?;
        data = cx.call(slice, data, &[Local::int32(0), Local::number(pos as f64)])?;
    }
    if op.has_enc_val {
        let [encoding] = slots(cx, sc.state, S_EXTRA1)?;
        let to_str = cx.get_v(data, "toString")?;
        data = cx.call(to_str, data, &[encoding])?;
    }
    if op.is_user_fd && !op.is_handle_promise && !sc.early {
        let [cb] = slots(cx, sc.state, S_TARGET)?;
        return Ok(StepOutcome::NextTick {
            cb,
            args: [Local::null(), data],
            argc: 2,
        });
    }
    sc.finish(op.mode, false, data)
}

/// Decodes raw bytes from `readFile` respecting `Buffer.prototype.toString` monkey-patches!
#[inline(never)]
fn decode_file_bytes<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    state: Local<'s, JsArray>,
    op: &ReadFileOp,
    bytes: Vec<u8>,
) -> JsResult<Local<'s>> {
    if !op.has_enc_val {
        let k = checks::keep(cx, record)?;
        return buffer::new_buffer(cx, k, &bytes);
    }
    if let Some(enc) = op.enc
        && front::buffer_to_string_untouched(cx, record)?
    {
        return buffer::bytes_text(cx, bytes, enc);
    }
    let [encoding] = slots(cx, state, S_EXTRA1)?;
    let k = checks::keep(cx, record)?;
    let buf = buffer::new_buffer(cx, k, &bytes)?;
    let to_str = cx.get_v(buf, "toString")?;
    cx.call(to_str, buf, &[encoding])
}

// ---- `WriteFileOp` (3-POLL state machine matching Node 24.22.1) ----------------------------------

#[inline(never)]
fn step_write_file<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut op: Box<WriteFileOp>,
    answer: Option<std::io::Result<Gave>>,
) -> JsResult<StepOutcome<'s>> {
    let [signal, view, saved_err] = slots(cx, sc.state, S_EXTRA0)?;
    let stage = std::mem::replace(
        &mut op.stage,
        WriteFileStage::Close {
            fd: -1,
            has_err: false,
        },
    );
    match stage {
        WriteFileStage::Open {
            path,
            flags,
            file_mode,
        } => {
            let p = path.resolve(cx)?;
            let file = match answer {
                Some(Ok(Gave::File(f))) => Ok(f),
                Some(Err(e)) => Err(e),
                _ if files::open_waits(&p.at, flags) => {
                    op.stage = WriteFileStage::Open {
                        path,
                        flags,
                        file_mode,
                    };
                    match open_via_thread(
                        cx,
                        sc,
                        p.at.clone(),
                        flags,
                        file_mode,
                        PendingOp::WriteFile(op),
                    )? {
                        None => return Ok(StepOutcome::Pending),
                        Some((boxed, res)) => {
                            let PendingOp::WriteFile(o) = *boxed else {
                                return Ok(StepOutcome::Pending);
                            };
                            op = o;
                            res
                        }
                    }
                }
                _ => files::open(&p.at, flags, file_mode),
            };
            let fd = match file {
                Ok(f) => shared(cx)?.files.add(f),
                Err(e) => return Err(p.fail(cx, &e, "open")),
            };
            let closes = shared(cx)?.files.closes(fd);
            if sc.early {
                // Defer post-open JS/options/view checks until normal polling so `last_calls`
                // never runs user getters or throws before `exit` / `reallyExit`.
                op.stage = WriteFileStage::AfterOpen { fd, closes };
                return sc.next_poll(cx, PendingOp::WriteFile(op));
            }
            write_file_after_open(cx, sc, op, fd, closes, signal, view)
        }
        WriteFileStage::AfterOpen { fd, closes } => {
            if sc.early {
                op.stage = WriteFileStage::AfterOpen { fd, closes };
                return sc.next_poll(cx, PendingOp::WriteFile(op));
            }
            write_file_after_open(cx, sc, op, fd, closes, signal, view)
        }
        WriteFileStage::Write {
            fd,
            offset,
            remaining,
            closes,
        } => {
            if answer.is_none() && !sc.early && op.has_signal {
                match checks::check_aborted_err(cx, sc.record, signal) {
                    Ok(Some(abort_err)) => return write_file_fail(cx, sc, op, fd, abort_err),
                    Ok(None) => {}
                    Err(t) => {
                        let e = cx.catch_exception(t)?;
                        return write_file_fail(cx, sc, op, fd, e);
                    }
                }
            }
            let chunk_len = remaining.min(op.chunk_limit);
            let written_r = match answer {
                Some(Ok(Gave::Count(n))) => Ok(n),
                Some(Err(e)) => Err(e),
                _ => {
                    if shared(cx)?.files.closes(fd) != closes {
                        let err = uv_err_js(cx, uv("EBADF"), "write")?;
                        return write_file_fail(cx, sc, op, fd, err);
                    }
                    let bytes_res: JsResult<Vec<u8>> = match &op.bytes {
                        Some(b) => {
                            let start = usize::try_from(offset).unwrap_or(b.len());
                            let end = start.saturating_add(usize::try_from(chunk_len).unwrap_or(0));
                            Ok(b.get(start..end.min(b.len())).unwrap_or_default().to_vec())
                        }
                        None => super::bytes_at(cx, view, offset, chunk_len),
                    };
                    let mut chunk = match bytes_res {
                        Ok(b) => b,
                        Err(t) => {
                            let err = cx.catch_exception(t)?;
                            return write_file_fail(cx, sc, op, fd, err);
                        }
                    };
                    if let Some(pw) = try_pipe_write(cx, fd, &mut chunk, None)? {
                        match pw {
                            PipeWrite::Immediate(r) => r,
                            PipeWrite::Call(call) => {
                                let target = sc.thread_target(cx)?;
                                op.stage = WriteFileStage::Write {
                                    fd,
                                    offset,
                                    remaining,
                                    closes,
                                };
                                match work::submit_thread(
                                    cx,
                                    target,
                                    PendingOp::WriteFile(op),
                                    Some((fd, true)),
                                    call,
                                )? {
                                    ThreadRun::Spawned | ThreadRun::Deferred => {
                                        return Ok(StepOutcome::Pending);
                                    }
                                    ThreadRun::Ready(boxed, Ok(Gave::Count(n))) => {
                                        let PendingOp::WriteFile(o) = *boxed else {
                                            return Ok(StepOutcome::Pending);
                                        };
                                        op = o;
                                        Ok(n)
                                    }
                                    ThreadRun::Ready(boxed, Err(e)) => {
                                        let PendingOp::WriteFile(o) = *boxed else {
                                            return Ok(StepOutcome::Pending);
                                        };
                                        op = o;
                                        Err(e)
                                    }
                                    ThreadRun::Ready(_, _) => return Ok(StepOutcome::Pending),
                                }
                            }
                        }
                    } else {
                        let rt = shared(cx)?;
                        rt.files.write(&rt.out, fd, &chunk, None)
                    }
                }
            };
            let n = match written_r {
                Ok(n) => n as u64,
                Err(e) => {
                    let err = uv_err_js(cx, uv_of(&e), "write")?;
                    return write_file_fail(cx, sc, op, fd, err);
                }
            };
            let next_rem = remaining.saturating_sub(n);
            if next_rem > 0 {
                if !sc.early && op.has_signal {
                    match checks::check_aborted_err(cx, sc.record, signal) {
                        Ok(Some(abort_err)) => return write_file_fail(cx, sc, op, fd, abort_err),
                        Ok(None) => {}
                        Err(t) => {
                            let e = cx.catch_exception(t)?;
                            return write_file_fail(cx, sc, op, fd, e);
                        }
                    }
                }
                if op.bytes.is_none() && op.mode == Mode::Promise {
                    match super::view_bytes(cx, view) {
                        Ok((buf, _, _)) => {
                            if cx.is_detached_buffer(buf) {
                                let t = cx.throw_type_error(
                                    "Cannot perform Construct on a detached ArrayBuffer",
                                );
                                let err = cx.catch_exception(t)?;
                                return write_file_fail(cx, sc, op, fd, err);
                            }
                        }
                        Err(t) => {
                            let err = cx.catch_exception(t)?;
                            return write_file_fail(cx, sc, op, fd, err);
                        }
                    }
                }
                op.stage = WriteFileStage::Write {
                    fd,
                    offset: offset + n,
                    remaining: next_rem,
                    closes,
                };
                sc.next_poll(cx, PendingOp::WriteFile(op))
            } else if op.flush {
                op.stage = WriteFileStage::Flush { fd };
                sc.next_poll(cx, PendingOp::WriteFile(op))
            } else if op.is_user_fd {
                sc.finish(op.mode, false, Local::undefined())
            } else {
                op.stage = WriteFileStage::Close { fd, has_err: false };
                sc.next_poll(cx, PendingOp::WriteFile(op))
            }
        }
        WriteFileStage::Flush { fd } => {
            let sync_r = match answer {
                Some(Ok(_)) => Ok(()),
                Some(Err(e)) => Err(e),
                None => {
                    let rt = shared(cx)?;
                    if cfg!(windows)
                        && let Ok(file) = rt.files.get(fd)
                        && rt.files.works.is_pipe((fd, false), &file)
                    {
                        let target = sc.thread_target(cx)?;
                        let call = Call::On {
                            file,
                            call: Box::new(os_files::sync_all),
                        };
                        op.stage = WriteFileStage::Flush { fd };
                        match work::submit_thread(
                            cx,
                            target,
                            PendingOp::WriteFile(op),
                            Some((fd, true)),
                            call,
                        )? {
                            ThreadRun::Spawned | ThreadRun::Deferred => {
                                return Ok(StepOutcome::Pending);
                            }
                            ThreadRun::Ready(boxed, Ok(_)) => {
                                let PendingOp::WriteFile(o) = *boxed else {
                                    return Ok(StepOutcome::Pending);
                                };
                                op = o;
                                Ok(())
                            }
                            ThreadRun::Ready(boxed, Err(e)) => {
                                let PendingOp::WriteFile(o) = *boxed else {
                                    return Ok(StepOutcome::Pending);
                                };
                                op = o;
                                Err(e)
                            }
                        }
                    } else {
                        rt.files.get(fd).and_then(|f| os_files::sync_all(&f))
                    }
                }
            };
            if let Err(e) = sync_r {
                let err = uv_err(cx, &e, "fsync")?;
                return write_file_fail(cx, sc, op, fd, err);
            }
            if op.is_user_fd {
                sc.finish(op.mode, false, Local::undefined())
            } else {
                op.stage = WriteFileStage::Close { fd, has_err: false };
                sc.next_poll(cx, PendingOp::WriteFile(op))
            }
        }
        WriteFileStage::Close { fd, has_err } => {
            if let Some(final_err) = close_and_agg(cx, fd, has_err.then_some(saved_err))? {
                return sc.finish(op.mode, true, final_err);
            }
            sc.finish(op.mode, false, Local::undefined())
        }
    }
}

#[inline(never)]
fn write_file_after_open<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut op: Box<WriteFileOp>,
    fd: i32,
    closes: u32,
    mut signal: Local<'s>,
    view: Local<'s>,
) -> JsResult<StepOutcome<'s>> {
    if op.has_opts_obj {
        op.has_opts_obj = false;
        let [opts_v] = slots(cx, sc.state, S_EXTRA3)?;
        front::put_slot(cx, sc.state.into(), S_EXTRA3, Local::undefined());
        signal = match checks::get_name(cx, sc.record, opts_v, Name::Signal) {
            Ok(v) => v,
            Err(t) => {
                let err = cx.catch_exception(t)?;
                return write_file_fail(cx, sc, op, fd, err);
            }
        };
        front::put_slot(cx, sc.state.into(), S_EXTRA0, signal);
        op.has_signal = !signal.is_undefined_or_null();
        if let Err(t) = checks::get_name(cx, sc.record, opts_v, Name::Encoding) {
            let err = cx.catch_exception(t)?;
            return write_file_fail(cx, sc, op, fd, err);
        }
    }
    if op.has_signal {
        match checks::check_aborted_err(cx, sc.record, signal) {
            Ok(Some(abort_err)) => return write_file_fail(cx, sc, op, fd, abort_err),
            Ok(None) => {}
            Err(t) => {
                let e = cx.catch_exception(t)?;
                return write_file_fail(cx, sc, op, fd, e);
            }
        }
    }
    let total = match &op.bytes {
        Some(b) => b.len() as u64,
        None => {
            if op.mode == Mode::Promise {
                if let Err(t) = checks::is_custom_iterable(cx, sc.record, view) {
                    let err = cx.catch_exception(t)?;
                    return write_file_fail(cx, sc, op, fd, err);
                }
                match super::view_bytes(cx, view) {
                    Ok((buf, _, len)) => {
                        if cx.is_detached_buffer(buf) {
                            let t = cx.throw_type_error(
                                "Cannot perform Construct on a detached ArrayBuffer",
                            );
                            let err = cx.catch_exception(t)?;
                            return write_file_fail(cx, sc, op, fd, err);
                        }
                        len
                    }
                    Err(t) => {
                        let err = cx.catch_exception(t)?;
                        return write_file_fail(cx, sc, op, fd, err);
                    }
                }
            } else {
                // Callback form: Node's `writeAll` reads `data.byteLength` right after open
                // (throwing `TypeError` on detached DataView as an uncaught async error).
                match front::byte_length_of(cx, sc.record, view) {
                    Ok(bl) => bl.max(0.0) as u64,
                    Err(t) => {
                        let err = cx.catch_exception(t)?;
                        let _ = shared(cx)?.files.close(fd);
                        return Ok(StepOutcome::Uncaught(err));
                    }
                }
            }
        }
    };
    if total == 0 && op.mode == Mode::Promise {
        op.stage = if op.flush {
            WriteFileStage::Flush { fd }
        } else {
            WriteFileStage::Close { fd, has_err: false }
        };
    } else {
        op.stage = WriteFileStage::Write {
            fd,
            offset: 0,
            remaining: total,
            closes,
        };
    }
    sc.next_poll(cx, PendingOp::WriteFile(op))
}

#[inline(never)]
fn write_file_fail<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut op: Box<WriteFileOp>,
    fd: i32,
    err: Local<'s>,
) -> JsResult<StepOutcome<'s>> {
    if op.is_user_fd {
        return sc.finish(op.mode, true, err);
    }
    front::put_slot(cx, sc.state.into(), S_EXTRA2, err);
    op.stage = WriteFileStage::Close { fd, has_err: true };
    sc.next_poll(cx, PendingOp::WriteFile(op))
}

// ---- `Truncate` & `Lchmod` multi-POLL steps ------------------------------------------------------

#[inline(never)]
fn step_truncate<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut op: Box<TruncateOp>,
    answer: Option<std::io::Result<Gave>>,
) -> JsResult<StepOutcome<'s>> {
    let [len_v, saved_err] = slots(cx, sc.state, S_EXTRA0)?;
    let stage = std::mem::replace(
        &mut op.stage,
        TruncateStage::Close {
            fd: -1,
            has_err: false,
        },
    );
    match stage {
        TruncateStage::Open { path, len } => {
            let p = path.into_fs_path(cx)?;
            let flags = files::FLAGS.rdwr;
            let file = match answer {
                Some(Ok(Gave::File(f))) => Ok(f),
                Some(Err(e)) => Err(e),
                _ => files::open(&p.at, flags, 0o666),
            };
            let fd = match file {
                Ok(f) => shared(cx)?.files.add(f),
                Err(e) => return Err(p.fail(cx, &e, "open")),
            };
            let closes = shared(cx)?.files.closes(fd);
            let final_len = if op.is_promise {
                match checks::integer(
                    cx,
                    sc.record,
                    len_v,
                    "len",
                    -checks::MAX_SAFE,
                    checks::MAX_SAFE,
                ) {
                    Ok(n) => n.max(0) as u64,
                    Err(t) => {
                        let err = cx.catch_exception(t)?;
                        front::put_slot(cx, sc.state.into(), S_EXTRA1, err);
                        op.stage = TruncateStage::Close { fd, has_err: true };
                        return sc.next_poll(cx, PendingOp::Truncate(op));
                    }
                }
            } else {
                len
            };
            op.stage = TruncateStage::Ftruncate {
                fd,
                len: final_len,
                closes,
            };
            sc.next_poll(cx, PendingOp::Truncate(op))
        }
        TruncateStage::Ftruncate { fd, len, closes } => {
            let res = if shared(cx)?.files.closes(fd) != closes {
                Err(throw_uv(cx, uv("EBADF"), "ftruncate", None))
            } else {
                ops::on_fd_sync(cx, fd, "ftruncate", |f| os_files::set_len(f, len))
            };
            let has_err = match res {
                Ok(()) => false,
                Err(t) => {
                    let err = cx.catch_exception(t)?;
                    front::put_slot(cx, sc.state.into(), S_EXTRA1, err);
                    true
                }
            };
            op.stage = TruncateStage::Close { fd, has_err };
            sc.next_poll(cx, PendingOp::Truncate(op))
        }
        TruncateStage::Close { fd, has_err } => {
            if let Some(final_err) = close_and_agg(cx, fd, has_err.then_some(saved_err))? {
                return sc.finish(op.mode, true, final_err);
            }
            sc.finish(op.mode, false, Local::undefined())
        }
    }
}

#[cfg(target_os = "macos")]
#[inline(never)]
fn step_lchmod<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut op: Box<LchmodOp>,
    _answer: Option<std::io::Result<Gave>>,
) -> JsResult<StepOutcome<'s>> {
    let [mode_v, saved_err] = slots(cx, sc.state, S_EXTRA0)?;
    let stage = std::mem::replace(
        &mut op.stage,
        LchmodStage::Close {
            fd: -1,
            has_err: false,
        },
    );
    match stage {
        LchmodStage::Open { path, file_mode } => {
            let p = path.into_fs_path(cx)?;
            let flags = files::FLAGS.wronly | O_SYMLINK;
            let fd = match files::open(&p.at, flags, 0o666) {
                Ok(f) => shared(cx)?.files.add(f),
                Err(e) => return Err(p.fail(cx, &e, "open")),
            };
            let final_mode = if op.is_promise {
                match checks::mode(cx, sc.record, mode_v, "mode", None) {
                    Ok(m) => m,
                    Err(t) => {
                        let err = cx.catch_exception(t)?;
                        front::put_slot(cx, sc.state.into(), S_EXTRA1, err);
                        op.stage = LchmodStage::Close { fd, has_err: true };
                        return sc.next_poll(cx, PendingOp::Lchmod(op));
                    }
                }
            } else {
                file_mode
            };
            op.stage = LchmodStage::Fchmod {
                fd,
                file_mode: final_mode,
            };
            sc.next_poll(cx, PendingOp::Lchmod(op))
        }
        LchmodStage::Fchmod { fd, file_mode } => {
            let res = ops::on_fd_sync(cx, fd, "fchmod", |f| ops::fchmod_file(f, file_mode));
            let has_err = match res {
                Ok(()) => false,
                Err(t) => {
                    let err = cx.catch_exception(t)?;
                    front::put_slot(cx, sc.state.into(), S_EXTRA1, err);
                    true
                }
            };
            op.stage = LchmodStage::Close { fd, has_err };
            sc.next_poll(cx, PendingOp::Lchmod(op))
        }
        LchmodStage::Close { fd, has_err } => {
            if let Some(final_err) = close_and_agg(cx, fd, has_err.then_some(saved_err))? {
                return sc.finish(op.mode, true, final_err);
            }
            sc.finish(op.mode, false, Local::undefined())
        }
    }
}

// ---- `RimrafOp` (16-slot cap, 2 ms turns, retry timer, `!recursive` dir guard) -------------------

fn release_removal_slot(cx: &mut Cx<'_>, holds_slot: &mut bool) -> JsResult<()> {
    if !*holds_slot {
        return Ok(());
    }
    *holds_slot = false;
    let rt = shared(cx)?;
    let works = &rt.files.works;
    let cur = works.active_removals.get();
    works.active_removals.set(cur.saturating_sub(1));
    let next = works.waiting_removals.borrow_mut().pop_front();
    if let Some(waiting_id) = next {
        rt.lp.start_op(waiting_id);
    }
    Ok(())
}

fn is_retryable_rimraf(code: &str) -> bool {
    matches!(code, "EBUSY" | "EMFILE" | "ENFILE" | "ENOTEMPTY" | "EPERM")
}

#[inline(never)]
fn step_rimraf<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut op: Box<RimrafOp>,
) -> JsResult<StepOutcome<'s>> {
    let [given_path_v] = slots(cx, sc.state, S_EXTRA0)?;
    let stage = std::mem::replace(&mut op.stage, RimrafStage::BeginRemoval);
    match stage {
        RimrafStage::ValidateStat => {
            let p = op.path.resolve(cx)?;
            let link = !op.follow_link;
            let meta = if link {
                std::fs::symlink_metadata(&p.at)
            } else {
                std::fs::metadata(&p.at)
            };
            match meta {
                Err(e) => {
                    let u = uv_of(&e);
                    if !op.is_rmdir && op.opts.force && u.0 == "ENOENT" {
                        op.stage = RimrafStage::BeginRemoval;
                        return sc.next_poll(cx, PendingOp::Rimraf(op));
                    }
                    let sc_name = if link { "lstat" } else { "stat" };
                    Err(p.fail_uv(cx, u, sc_name))
                }
                Ok(m) => {
                    let is_dir = m.is_dir();
                    if op.is_rmdir && !is_dir {
                        op.stage = RimrafStage::RmdirOnly;
                    } else if is_dir && !op.opts.recursive {
                        let class = front::system_error_class(cx, sc.record)?;
                        let err = system_error::is_directory(cx, class, given_path_v)?;
                        return sc.finish(op.mode, true, err);
                    } else {
                        op.stage = RimrafStage::BeginRemoval;
                    }
                    sc.next_poll(cx, PendingOp::Rimraf(op))
                }
            }
        }
        RimrafStage::RmdirOnly => {
            let p = op.path.resolve(cx)?;
            ops::exec_rmdir(cx, &p)?;
            sc.finish(op.mode, false, Local::undefined())
        }
        RimrafStage::BeginRemoval => {
            if sc.early {
                // Base `host_rimraf` never starts or advances deletions during shutdown (`last_calls`).
                op.stage = RimrafStage::BeginRemoval;
                return sc.next_poll(cx, PendingOp::Rimraf(op));
            }
            if !op.holds_slot {
                let rt = shared(cx)?;
                let works = &rt.files.works;
                let active = works.active_removals.get();
                if active >= MAX_REMOVALS {
                    let step_fn = front::step_fn_of(cx, sc.record)?;
                    let k = checks::keep(cx, sc.record)?;
                    let new_id = rt.lp.next_id();
                    front::put_slot(
                        cx,
                        sc.state.into(),
                        S_ID,
                        Local::int32(new_id.cast_signed()),
                    );
                    let entry = cx.new_record(&[step_fn, sc.state.into()]);
                    keep::store(cx, k, new_id, kind_of(cx, sc.state), entry)?;
                    works.ops.borrow_mut().insert(new_id, PendingOp::Rimraf(op));
                    works.waiting_removals.borrow_mut().push_back(new_id);
                    return Ok(StepOutcome::Pending);
                }
            }
            let p = op.path.resolve(cx)?;
            if !op.holds_slot {
                let works = &shared(cx)?.files.works;
                works.active_removals.set(works.active_removals.get() + 1);
                op.holds_slot = true;
            }
            if !op.opts.recursive && std::fs::symlink_metadata(&p.at).is_ok_and(|m| m.is_dir()) {
                release_removal_slot(cx, &mut op.holds_slot)?;
                let class = front::system_error_class(cx, sc.record)?;
                let err = system_error::is_directory(cx, class, given_path_v)?;
                return sc.finish(op.mode, true, err);
            }
            let r = match Removal::begin(&p.at) {
                Ok(None) => Ok(()),
                Ok(Some(mut rem)) => {
                    if !rem.turn() {
                        op.stage = RimrafStage::StepRemoval(rem);
                        let res = sc.next_poll(cx, PendingOp::Rimraf(op));
                        if res.is_err() {
                            let mut held = true;
                            let _ = release_removal_slot(cx, &mut held);
                        }
                        return res;
                    }
                    rem.result()
                }
                Err(f) => Err(f),
            };
            rimraf_attempt_done(cx, sc, op, r)
        }
        RimrafStage::StepRemoval(mut rem) => {
            if sc.early {
                op.stage = RimrafStage::StepRemoval(rem);
                return sc.next_poll(cx, PendingOp::Rimraf(op));
            }
            if !rem.turn() {
                op.stage = RimrafStage::StepRemoval(rem);
                let res = continue_poll(cx, sc.record, sc.state, PendingOp::Rimraf(op));
                if let Err(t) = res {
                    let mut held = true;
                    let _ = release_removal_slot(cx, &mut held);
                    return Err(t);
                }
                return Ok(StepOutcome::Pending);
            }
            let r = rem.result();
            rimraf_attempt_done(cx, sc, op, r)
        }
    }
}

fn rimraf_attempt_done<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut op: Box<RimrafOp>,
    result: Result<(), super::remove::Failed>,
) -> JsResult<StepOutcome<'s>> {
    release_removal_slot(cx, &mut op.holds_slot)?;
    match result {
        Ok(()) => sc.finish(op.mode, false, Local::undefined()),
        Err(failed) => {
            let u = uv_of(&failed.error);
            if !sc.early && is_retryable_rimraf(u.0) && op.tries < op.opts.max_retries {
                op.tries += 1;
                op.stage = RimrafStage::BeginRemoval;
                let delay = (op.tries as f64) * (op.opts.retry_delay as f64);
                schedule_rimraf_retry(cx, sc.record, sc.state, op, delay)?;
                return Ok(StepOutcome::Pending);
            }
            let at = crate::module::plain(failed.at);
            let shown = at.to_string_lossy();
            Err(throw_uv(cx, u, failed.syscall, Some(&shown)))
        }
    }
}

/// Schedules a retry timer via the internal `timers::set_timeout` (unaffected by user patching
/// `globalThis.setTimeout`).
#[inline(never)]
fn schedule_rimraf_retry<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    state: Local<'s, JsArray>,
    op: Box<RimrafOp>,
    delay_ms: f64,
) -> JsResult<()> {
    let k = checks::keep(cx, record)?;
    let step_fn = front::step_fn_of(cx, record)?;
    let rt = shared(cx)?;
    let new_id = rt.lp.next_id();
    front::put_slot(cx, state.into(), S_ID, Local::int32(new_id.cast_signed()));
    let entry = cx.new_record(&[step_fn, state.into()]);
    keep::store(cx, k, new_id, kind_of(cx, state), entry)?;
    rt.files
        .works
        .ops
        .borrow_mut()
        .insert(new_id, PendingOp::Rimraf(op));
    let timer_rec = keep::timers(cx, k)?;
    let set_to = cx.new_builtin_closure(timers::set_timeout, "setTimeout", 2, timer_rec);
    let wake = cx.new_builtin_closure(rimraf_retry_wake, "", 0, Local::int32(new_id.cast_signed()));
    cx.call(
        set_to,
        Local::undefined(),
        &[wake.into(), Local::number(delay_ms)],
    )?;
    Ok(())
}

fn rimraf_retry_wake<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let id = cx
        .closure_data(args.callee())
        .as_int32()
        .unwrap_or(0)
        .cast_unsigned();
    shared(cx)?.lp.start_op(id);
    Ok(Local::undefined())
}

// ---- `Symlink` step ------------------------------------------------------------------------------

#[inline(never)]
fn step_symlink<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut op: Box<SymlinkOp>,
) -> JsResult<StepOutcome<'s>> {
    if cfg!(windows) && op.link_type == LinkType::Auto {
        let detected = with_async_folder(cx, &op.link, |cx| {
            detect_windows_link_type(cx, op.target.given_os(), op.link.given_os())
        })?;
        if op.two_step {
            op.link_type = detected;
            op.two_step = false;
            return sc.next_poll(cx, PendingOp::Symlink(op));
        }
        op.link_type = detected;
    }
    let flags = op.link_type.flags();
    let target_p = with_async_folder(cx, &op.link, |cx| {
        prepare_symlink_target(cx, op.target.given_os(), op.link.given_os(), flags)
    })?;
    let link_p = op.link.into_fs_path(cx)?;
    ops::exec_symlink(cx, &target_p, &link_p, flags)?;
    sc.finish(op.mode, false, Local::undefined())
}

fn detect_windows_link_type(cx: &mut Cx<'_>, target: &OsStr, link: &OsStr) -> JsResult<LinkType> {
    if !cfg!(windows) {
        return Ok(LinkType::File);
    }
    let link_s = link.to_string_lossy().into_owned();
    let target_s = target.to_string_lossy().into_owned();
    let resolved = node_path::with_cwd(cx, |c| {
        path_win32::resolve(&[link_s, "..".to_owned(), target_s], c)
    })?;
    let p = FsPath::of(cx, resolved.into())?;
    Ok(if p.at.is_dir() {
        LinkType::Dir
    } else {
        LinkType::File
    })
}

fn prepare_symlink_target(
    cx: &mut Cx<'_>,
    target: &OsStr,
    link: &OsStr,
    flags: i32,
) -> JsResult<FsPath> {
    if cfg!(windows) {
        let target_s = target.to_string_lossy().into_owned();
        let link_s = link.to_string_lossy().into_owned();
        let processed = if flags == 2 {
            node_path::with_cwd(cx, |c| {
                let res = path_win32::resolve(&[link_s, "..".to_owned(), target_s], c);
                path_win32::to_namespaced_path(&res, c)
            })?
        } else if path_win32::is_absolute(&target_s) {
            node_path::with_cwd(cx, |c| path_win32::to_namespaced_path(&target_s, c))?
        } else {
            target_s.replace('/', "\\")
        };
        return FsPath::of(cx, processed.into());
    }
    FsPath::of(cx, target.to_os_string())
}

// ---- Shared encoding & nextTick helpers ----------------------------------------------------------

/// Encodes an `OsStr` result of `readlink`/`mkdtemp`/`realpath` respecting `Buffer.prototype.toString`.
#[inline(never)]
fn encode_os_name<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    name: &OsStr,
    encoding: Local<'s>,
) -> JsResult<Local<'s>> {
    let is_text = !cx.to_boolean(encoding)
        || checks::is_text(cx, encoding, "utf8")?
        || checks::is_text(cx, encoding, "utf-8")?;
    if is_text {
        return Ok(cx.new_string(&name.to_string_lossy())?.into());
    }
    if checks::is_text(cx, encoding, "buffer")? {
        return checks::new_buffer(cx, record, name.as_encoded_bytes());
    }
    if front::buffer_to_string_untouched(cx, record)?
        && let Some(enc) = buffer::name_enc(cx, encoding)?
    {
        return buffer::bytes_text(cx, name.as_encoded_bytes().to_vec(), enc);
    }
    let buf = checks::new_buffer(cx, record, name.as_encoded_bytes())?;
    let to_str = cx.get_v(buf, "toString")?;
    cx.call(to_str, buf, &[encoding])
}

/// Node's `encodeRealpathResult`.
#[inline(never)]
fn encode_realpath_result<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    options: &Options<'s>,
    real: &OsStr,
) -> JsResult<Local<'s>> {
    let encoding = options.get(cx, record, Name::Encoding)?;
    let mut names = Names::Text;
    if cx.to_boolean(encoding) {
        let encoding = options.get(cx, record, Name::Encoding)?;
        if !checks::is_text(cx, encoding, "utf8")? {
            let mut encoding = options.get(cx, record, Name::Encoding)?;
            if !checks::is_text(cx, encoding, "buffer")? {
                encoding = options.get(cx, record, Name::Encoding)?;
                if !front::buffer_to_string_untouched(cx, record)?
                    || buffer::name_enc(cx, encoding)?.is_none()
                {
                    let buf = checks::new_buffer(cx, record, real.as_encoded_bytes())?;
                    let to_str = cx.get_v(buf, "toString")?;
                    return cx.call(to_str, buf, &[encoding]);
                }
            }
            names = Names::of(cx, encoding)?;
        }
    }
    names.value(cx, record, real)
}

#[inline(never)]
fn run_mkdtemp_os(cx: &mut Cx<'_>, prefix: &AsyncPath) -> JsResult<OsString> {
    #[cfg(windows)]
    let fixed = {
        let rt = shared(cx)?;
        let saved = rt.files.works.folder_at(prefix.folder());
        if saved.is_some() {
            rt.proc.cwd.fix(saved);
            true
        } else {
            false
        }
    };
    let result = (|| -> JsResult<OsString> {
        let raw = prefix.given_os();
        let mut last = std::io::Error::from(std::io::ErrorKind::AlreadyExists);
        for _ in 0..1000 {
            let mut given = raw.to_os_string();
            given.push(ops::six_letters());
            let candidate = FsPath::of(cx, given)?;
            match super::make_dir(&candidate.at, 0o700) {
                Ok(()) => return Ok(candidate.given().to_os_string()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = e,
                Err(e) => {
                    last = e;
                    break;
                }
            }
        }
        let mut shown = raw.to_string_lossy().into_owned();
        shown.push_str("XXXXXX");
        Err(throw_uv(cx, uv_of(&last), "mkdtemp", Some(&shown)))
    })();
    #[cfg(windows)]
    if fixed {
        let _ = shared(cx).map(|rt| rt.proc.cwd.fix(None));
    }
    result
}

#[inline(never)]
pub(super) fn push_next_tick<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    cb: Local<'s>,
    args: &[Local<'s>],
) -> JsResult<()> {
    let k = checks::keep(cx, record)?;
    let proc_obj = super::super::get(cx, k, "node:process")?;
    let next_tick = cx.get_v(proc_obj, "nextTick")?;
    let mut call_args = [
        cb,
        Local::undefined(),
        Local::undefined(),
        Local::undefined(),
    ];
    let n = args.len().min(3);
    for (dst, src) in call_args.iter_mut().skip(1).zip(args.iter().take(n)) {
        *dst = *src;
    }
    let slice = call_args.get(..1 + n).unwrap_or(&call_args);
    cx.call(next_tick, proc_obj, slice)?;
    Ok(())
}

fn read_option_or<'s>(cx: &mut Cx<'s>, obj: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    match obj.as_object() {
        Some(o) => cx.get(o, name),
        None => Ok(Local::undefined()),
    }
}

pub(super) fn place_of(v: Local<'_>) -> Option<u64> {
    if v.is_number() {
        super::safe_position(v)
    } else {
        None
    }
}

#[inline(never)]
fn string_to_buffer<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    data: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<Local<'s>> {
    let enc_arg = if cx.to_boolean(encoding) {
        encoding
    } else {
        cx.key("utf8").value()
    };
    let buf_cls = checks::buffer_class(cx, record)?;
    let from = cx.get_v(buf_cls, "from")?;
    cx.call(from, buf_cls, &[data, enc_arg])
}

/// Converts a JS string to `Vec<u8>` fast when `Buffer.from` is untouched, else via `Buffer.from`.
fn string_to_bytes_fast<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    data: Local<'s>,
    encoding: Option<Local<'s>>,
) -> JsResult<Vec<u8>> {
    let enc_v = encoding.filter(|v| cx.to_boolean(*v));
    if let Some(s) = data.as_string()
        && front::buffer_from_untouched(cx, record)?
    {
        match enc_v {
            None => return buffer::utf8_bytes(cx, s),
            Some(v) => {
                if let Some(enc) = buffer::name_enc(cx, v)? {
                    return buffer::text_bytes(cx, s, enc);
                }
            }
        }
    }
    let buf = string_to_buffer(cx, record, data, enc_v.unwrap_or(Local::undefined()))?;
    process::chunk_bytes(cx, buf)
}

fn write_mode<'s>(cx: &mut Cx<'s>, record: Local<'s>, mode: Option<Local<'s>>) -> JsResult<u32> {
    match mode {
        Some(m) => checks::mode(cx, record, m, "mode", Some(0o666)),
        None => Ok(0o666),
    }
}

// ---- Public Host Functions: `readFile`, `writeFile`, `appendFile` --------------------------------

#[inline(never)]
fn decode_read_enc<'s>(
    cx: &mut Cx<'s>,
    encoding: Local<'s>,
) -> JsResult<(bool, bool, Option<Enc>)> {
    let is_utf8 = checks::is_text(cx, encoding, "utf8")? || checks::is_text(cx, encoding, "utf-8")?;
    let has_enc_val = cx.to_boolean(encoding);
    let enc = if is_utf8 {
        Some(Enc::Utf8)
    } else if has_enc_val {
        buffer::name_enc(cx, encoding)?
    } else {
        None
    };
    Ok((is_utf8, has_enc_val, enc))
}

/// `fs.readFile(path, options, callback)`.
pub(super) fn read_file_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let what = args.get(0);
    let opts_arg = args.get(1);
    let cb = if cx.to_boolean(args.get(2)) {
        args.get(2)
    } else {
        opts_arg
    };
    checks::function(cx, record, cb, "cb")?;
    let options = checks::options(cx, record, opts_arg, Options::Default)?;
    checks::refuse_user_buffer(cx, record, &options)?;
    let encoding = options.get(cx, record, Name::Encoding)?;
    let signal = options.get(cx, record, Name::Signal)?;
    let (is_utf8, has_enc_val, enc) = decode_read_enc(cx, encoding)?;
    if let Some(fd) = checks::as_fd(cx, what)? {
        let data = cx.new_record(&[
            record,
            cb,
            signal,
            encoding,
            Local::int32(fd),
            Local::boolean(is_utf8),
            Local::boolean(has_enc_val),
        ]);
        let start_fn = cx.new_builtin_closure(read_file_fd_tick, "", 0, data);
        push_next_tick(cx, record, start_fn.into(), &[])?;
        return Ok(Local::undefined());
    }
    if let Some(err) = checks::check_aborted_err(cx, record, signal)? {
        cx.call(cb, Local::undefined(), &[err])?;
        return Ok(Local::undefined());
    }
    let flags = match options.read(cx, record, Name::Flag)? {
        Some(v) => checks::flags(cx, record, v)?,
        None => 0,
    };
    let given = checks::given_path(cx, record, what, "path")?;
    let path = AsyncPath::from_given(cx, given)?;
    let op = PendingOp::ReadFile(Box::new(ReadFileOp {
        mode: Mode::CallbackAlwaysTwo,
        stage: ReadFileStage::Open { path, flags },
        is_user_fd: false,
        is_handle_promise: false,
        has_signal: !signal.is_undefined_or_null(),
        enc,
        has_enc_val,
        is_utf8,
        defer_enc: false,
    }));
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[signal, encoding, Local::undefined(), Local::undefined()],
        op,
    )?;
    Ok(Local::undefined())
}

fn read_file_fd_tick<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [record, cb, signal, encoding, fd_v, is_utf8_v, has_enc_v] = slots(cx, data, 0)?;
    let fd = fd_v.as_int32().unwrap_or(-1);
    let is_utf8 = is_utf8_v.as_bool() == Some(true);
    let has_enc_val = has_enc_v.as_bool() == Some(true);
    let enc = if is_utf8 {
        Some(Enc::Utf8)
    } else if has_enc_val {
        buffer::name_enc(cx, encoding)?
    } else {
        None
    };
    let op = PendingOp::ReadFile(Box::new(ReadFileOp {
        mode: Mode::CallbackAlwaysTwo,
        stage: ReadFileStage::Stat { fd },
        is_user_fd: true,
        is_handle_promise: false,
        has_signal: !signal.is_undefined_or_null(),
        enc,
        has_enc_val,
        is_utf8,
        defer_enc: false,
    }));
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[signal, encoding, Local::undefined(), Local::undefined()],
        op,
    )?;
    Ok(Local::undefined())
}

/// `fs.promises.readFile(path, options)`.
pub(super) fn read_file_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let what = args.get(0);
    let origin = (args.callee().into(), this);
    let promise = new_promise(cx);
    let started = (|| -> JsResult<Option<Local<'s, JsObject>>> {
        let is_fh = more::is_file_handle(cx, record, what)?;
        let options = checks::options(cx, record, args.get(1), Options::Default)?;
        checks::refuse_user_buffer(cx, record, &options)?;
        if is_fh {
            let fd_val = cx.get_v(what, "fd")?;
            let p = promises_iter::read_file_handle(cx, record, origin, fd_val, &options)?;
            return Ok(Some(p));
        }
        let flag_v = options.read(cx, record, Name::Flag)?;
        let signal = options.get(cx, record, Name::Signal)?;
        checks::throw_if_aborted(cx, record, signal)?;
        let given = checks::given_path(cx, record, what, "path")?;
        let flags = match flag_v {
            Some(v) if cx.to_boolean(v) => checks::flags(cx, record, v)?,
            _ => 0,
        };
        let (enc_slot, defer_enc, is_utf8, has_enc_val, enc) = match options {
            Options::Given(o) => (o.into(), true, false, false, None),
            _ => {
                let encoding = options.get(cx, record, Name::Encoding)?;
                let (u, h, e) = decode_read_enc(cx, encoding)?;
                (encoding, false, u, h, e)
            }
        };
        let path = AsyncPath::from_given(cx, given)?;
        let op = PendingOp::ReadFile(Box::new(ReadFileOp {
            mode: Mode::Promise,
            stage: ReadFileStage::Open { path, flags },
            is_user_fd: false,
            is_handle_promise: false,
            has_signal: !signal.is_undefined_or_null(),
            enc,
            has_enc_val,
            is_utf8,
            defer_enc,
        }));
        schedule_op_extra(
            cx,
            record,
            promise.into(),
            origin.0,
            origin.1,
            &[signal, enc_slot, Local::undefined(), Local::undefined()],
            op,
        )?;
        Ok(None)
    })();
    match started {
        Ok(Some(fh_p)) => Ok(fh_p.into()),
        Ok(None) => Ok(promise.into()),
        Err(t) => reject_thrown(cx, promise, t),
    }
}

/// `fs.writeFile(file, data, options, cb)`.
pub(super) fn write_file_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (what, data, opts_arg) = (args.get(0), args.get(1), args.get(2));
    let cb = if cx.to_boolean(args.get(3)) {
        args.get(3)
    } else {
        opts_arg
    };
    checks::function(cx, record, cb, "cb")?;
    let options = checks::options(cx, record, opts_arg, Options::Default)?;
    write_file_cb_inner(cx, record, what, data, &options, cb, false)
}

#[inline(never)]
fn write_file_cb_inner<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    what: Local<'s>,
    data: Local<'s>,
    options: &Options<'s>,
    cb: Local<'s>,
    append: bool,
) -> JsResult<Local<'s>> {
    let flag_v = options.read(cx, record, Name::Flag)?;
    let flag_nonempty = flag_v.filter(|v| cx.to_boolean(*v));
    let flush = match options.read(cx, record, Name::Flush)? {
        Some(v) if !v.is_undefined_or_null() => checks::boolean(cx, record, v, "options.flush")?,
        _ => false,
    };
    let steps = Steps::of(cx, record)?;
    let is_view = process::is_view(cx, data);
    let mut owned_bytes: Option<Vec<u8>> = None;
    let mut view = data;
    if !is_view {
        checks::string_or_view(cx, record, data, "data")?;
        let enc_v = options.read(cx, record, Name::Encoding)?;
        if steps.are_own::<4>(cx, OWN_WRITE_FILE_ASYNC) {
            owned_bytes = Some(string_to_bytes_fast(cx, record, data, enc_v)?);
        } else {
            view = string_to_buffer(cx, record, data, enc_v.unwrap_or(Local::undefined()))?;
        }
    }
    let signal = options.get(cx, record, Name::Signal)?;
    let mut own_all = steps.are_own::<4>(cx, OWN_WRITE_FILE_ASYNC);
    if !own_all && let Some(bytes) = owned_bytes.take() {
        view = checks::new_buffer(cx, record, &bytes)?;
    }
    if let Some(fd_num) = checks::as_fd(cx, what)? {
        if let Some(err) = checks::check_aborted_err(cx, record, signal)? {
            cx.call(cb, Local::undefined(), &[err])?;
            return Ok(Local::undefined());
        }
        let fd = checks::validated_fd(cx, record, what)?;
        let _ = fd_num;
        if own_all {
            let total = match &owned_bytes {
                Some(b) => b.len() as u64,
                None => front::byte_length_of(cx, record, view)?.max(0.0) as u64,
            };
            let closes = shared(cx)?.files.closes(fd);
            let op = PendingOp::WriteFile(Box::new(WriteFileOp {
                mode: Mode::Callback,
                stage: WriteFileStage::Write {
                    fd,
                    offset: 0,
                    remaining: total,
                    closes,
                },
                is_user_fd: true,
                flush,
                has_signal: !signal.is_undefined_or_null(),
                has_opts_obj: false,
                chunk_limit: u64::MAX,
                bytes: owned_bytes,
            }));
            schedule_op_extra(
                cx,
                record,
                cb,
                Local::undefined(),
                Local::undefined(),
                &[signal, view, Local::undefined()],
                op,
            )?;
            return Ok(Local::undefined());
        }
        return write_file_replaced_write(
            cx,
            record,
            (what, true),
            (view, 0.0),
            (signal, flush),
            cb,
        );
    }
    if let Some(err) = checks::check_aborted_err(cx, record, signal)? {
        cx.call(cb, Local::undefined(), &[err])?;
        return Ok(Local::undefined());
    }
    let own_open = steps.are_own::<1>(cx, OWN_OPEN);
    let mode_v = options.read(cx, record, Name::Mode)?;
    own_all = own_open && steps.are_own::<3>(cx, OWN_CLOSE);
    if !own_all && let Some(bytes) = owned_bytes.take() {
        view = checks::new_buffer(cx, record, &bytes)?;
    }
    if own_all {
        let given = checks::given_path(cx, record, what, "path")?;
        let file_mode = write_mode(cx, record, mode_v)?;
        let default_flags = promises_iter::write_default_flags(append);
        let flags = match flag_nonempty {
            Some(v) => checks::flags(cx, record, v)?,
            None => default_flags,
        };
        let path = AsyncPath::from_given(cx, given)?;
        let op = PendingOp::WriteFile(Box::new(WriteFileOp {
            mode: Mode::Callback,
            stage: WriteFileStage::Open {
                path,
                flags,
                file_mode,
            },
            is_user_fd: false,
            flush,
            has_signal: !signal.is_undefined_or_null(),
            has_opts_obj: false,
            chunk_limit: u64::MAX,
            bytes: owned_bytes,
        }));
        schedule_op_extra(
            cx,
            record,
            cb,
            Local::undefined(),
            Local::undefined(),
            &[signal, view, Local::undefined()],
            op,
        )?;
        return Ok(Local::undefined());
    }
    // Replaced `fs.open` / `fs.write` / `fs.fsync` / `fs.close` slow path.
    let flag_arg = flag_nonempty.unwrap_or_else(|| cx.key(if append { "a" } else { "w" }).value());
    let mode_arg = mode_v.unwrap_or(Local::int32(0o666));
    let on_open_data = cx.new_record(&[record, view, signal, Local::boolean(flush), cb]);
    let on_open = cx.new_builtin_closure(wf_on_open, "", 2, on_open_data);
    steps.call(cx, "open", &[what, flag_arg, mode_arg, on_open.into()])?;
    Ok(Local::undefined())
}

fn wf_on_open<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [record, view, signal, flush_v, cb] = slots(cx, data, 0)?;
    let err = args.get(0);
    if cx.to_boolean(err) {
        cx.call(cb, Local::undefined(), &[err])?;
        return Ok(Local::undefined());
    }
    let fd = args.get(1);
    let flush = flush_v.as_bool() == Some(true);
    write_file_replaced_write(cx, record, (fd, false), (view, 0.0), (signal, flush), cb)
}

#[inline(never)]
fn write_file_replaced_write<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    (fd, is_user_fd): (Local<'s>, bool),
    (view, offset): (Local<'s>, f64),
    (signal, flush): (Local<'s>, bool),
    cb: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(abort_err) = checks::check_aborted_err(cx, record, signal)? {
        return wf_replaced_end(cx, record, fd, is_user_fd, abort_err, cb);
    }
    let total = front::byte_length_of(cx, record, view)?;
    let length = total - offset;
    let steps = Steps::of(cx, record)?;
    let state = cx.new_record(&[
        record,
        fd,
        Local::boolean(is_user_fd),
        view,
        Local::number(offset),
        Local::number(length),
        signal,
        Local::boolean(flush),
        cb,
    ]);
    let on_write = cx.new_builtin_closure(wf_on_write, "", 2, state);
    steps.call(
        cx,
        "write",
        &[
            fd,
            view,
            Local::number(offset),
            Local::number(length),
            Local::null(),
            on_write.into(),
        ],
    )?;
    Ok(Local::undefined())
}

fn wf_on_write<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [record, fd, user_v, view, off_v, len_v, signal, flush_v, cb] = slots(cx, data, 0)?;
    let is_user_fd = user_v.as_bool() == Some(true);
    let flush = flush_v.as_bool() == Some(true);
    let err = args.get(0);
    if cx.to_boolean(err) {
        return wf_replaced_end(cx, record, fd, is_user_fd, err, cb);
    }
    let written = cx.to_number(args.get(1))?;
    let length = len_v.as_number().unwrap_or(0.0);
    let offset = off_v.as_number().unwrap_or(0.0);
    if written != length {
        return write_file_replaced_write(
            cx,
            record,
            (fd, is_user_fd),
            (view, offset + written),
            (signal, flush),
            cb,
        );
    }
    if flush {
        let steps = Steps::of(cx, record)?;
        let end_data = cx.new_record(&[record, fd, Local::boolean(is_user_fd), cb]);
        let on_sync = cx.new_builtin_closure(wf_on_sync, "", 1, end_data);
        steps.call(cx, "fsync", &[fd, on_sync.into()])?;
        return Ok(Local::undefined());
    }
    wf_replaced_end(cx, record, fd, is_user_fd, Local::null(), cb)
}

fn wf_on_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [record, fd, user_v, cb] = slots(cx, data, 0)?;
    wf_replaced_end(
        cx,
        record,
        fd,
        user_v.as_bool() == Some(true),
        args.get(0),
        cb,
    )
}

fn wf_replaced_end<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    fd: Local<'s>,
    is_user_fd: bool,
    err: Local<'s>,
    cb: Local<'s>,
) -> JsResult<Local<'s>> {
    if is_user_fd {
        cx.call(cb, Local::undefined(), &[err])?;
        return Ok(Local::undefined());
    }
    let steps = Steps::of(cx, record)?;
    let close_data = cx.new_record(&[err, cb]);
    let on_close = cx.new_builtin_closure(wf_on_close, "", 1, close_data);
    steps.call(cx, "close", &[fd, on_close.into()])?;
    Ok(Local::undefined())
}

fn wf_on_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [op_err, cb] = slots(cx, data, 0)?;
    let close_err = args.get(0);
    let final_err = if cx.to_boolean(op_err) {
        checks::aggregate_two_errors(cx, close_err, op_err)?
    } else {
        close_err
    };
    cx.call(cb, Local::undefined(), &[final_err])?;
    Ok(Local::undefined())
}

/// `fs.appendFile(file, data, options, cb)`.
pub(super) fn append_file_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (what, data, opts_arg) = (args.get(0), args.get(1), args.get(2));
    let cb = if cx.to_boolean(args.get(3)) {
        args.get(3)
    } else {
        opts_arg
    };
    checks::function(cx, record, cb, "cb")?;
    let steps = Steps::of(cx, record)?;
    let options = checks::options(cx, record, opts_arg, Options::Default)?;
    if steps.are_own::<1>(cx, OWN_WRITE_FILE) && what.is_string() {
        if let Options::Given(o) = options
            && let Some(copied) = checks::copied(cx, record, o)?
        {
            return write_file_cb_inner(cx, record, what, data, &copied, cb, true);
        }
        if !matches!(options, Options::Given(_)) && checks::is_free(cx, record)? {
            return write_file_cb_inner(cx, record, what, data, &options, cb, true);
        }
    }
    let copy = make_append_options_copy(cx, record, options)?;
    if checks::as_fd(cx, what)?.is_some() {
        let a_key = cx.key("a");
        cx.put(copy, "flag", a_key.value())?;
    }
    if steps.are_own::<1>(cx, OWN_WRITE_FILE) {
        let copy_opts = checks::options(cx, record, copy.into(), Options::Default)?;
        return write_file_cb_inner(cx, record, what, data, &copy_opts, cb, false);
    }
    steps.call(cx, "writeFile", &[what, data, copy.into(), cb])?;
    Ok(Local::undefined())
}

#[inline(never)]
fn make_append_options_copy<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    options: Options<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let source = match options {
        Options::Given(o) => o,
        other => {
            let obj = cx.new_object();
            let enc = match other {
                Options::Named(e) => e,
                _ => cx.key("utf8").value(),
            };
            cx.create_data_property_or_throw(obj, "encoding", enc)?;
            cx.create_data_property_or_throw(obj, "mode", Local::int32(0o666))?;
            let a_val = cx.key("a").value();
            cx.create_data_property_or_throw(obj, "flag", a_val)?;
            obj
        }
    };
    let copy = checks::copy_object(cx, source.into())?;
    let flag = checks::get_name(cx, record, copy.into(), Name::Flag)?;
    if !cx.to_boolean(flag) {
        let a_val = cx.key("a").value();
        cx.put(copy, "flag", a_val)?;
    }
    Ok(copy)
}

/// `fs.promises.writeFile(path, data, options)`.
pub(super) fn write_file_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let origin = (args.callee().into(), this);
    write_file_promise_inner(
        cx,
        record,
        origin,
        args.get(0),
        args.get(1),
        args.get(2),
        false,
    )
}

/// `fs.promises.appendFile(path, data, options)`.
pub(super) fn append_file_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let origin = (args.callee().into(), this);
    let opts_arg = args.get(2);
    let prepared = (|| -> JsResult<Local<'s>> {
        let opts = checks::options(cx, record, opts_arg, Options::Default)?;
        let copy = make_append_options_copy(cx, record, opts)?;
        Ok(copy.into())
    })();
    match prepared {
        Ok(copy_opts) => write_file_promise_inner(
            cx,
            record,
            origin,
            args.get(0),
            args.get(1),
            copy_opts,
            true,
        ),
        Err(t) => {
            let p = new_promise(cx);
            reject_thrown(cx, p, t)
        }
    }
}

#[inline(never)]
fn write_file_promise_inner<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    what: Local<'s>,
    data: Local<'s>,
    opts_arg: Local<'s>,
    append: bool,
) -> JsResult<Local<'s>> {
    let promise = new_promise(cx);
    let started = (|| -> JsResult<Option<Local<'s, JsObject>>> {
        let is_fh = more::is_file_handle(cx, record, what)?;
        let options = checks::options(cx, record, opts_arg, Options::Default)?;
        let flag_v = if is_fh {
            None
        } else {
            options.read(cx, record, Name::Flag)?
        };
        let flush = match options.read(cx, record, Name::Flush)? {
            Some(v) if !v.is_undefined_or_null() => {
                checks::boolean(cx, record, v, "options.flush")?
            }
            _ => false,
        };
        let is_view = process::is_view(cx, data);
        let is_iter = !is_view && checks::is_custom_iterable(cx, record, data)?;
        let mut owned_bytes: Option<Vec<u8>> = None;
        let mut view = data;
        if !is_view && !is_iter {
            checks::string_or_view(cx, record, data, "data")?;
            let enc_v = options.read(cx, record, Name::Encoding)?;
            if is_fh {
                view = string_to_buffer(cx, record, data, enc_v.unwrap_or(Local::undefined()))?;
            } else {
                owned_bytes = Some(string_to_bytes_fast(cx, record, data, enc_v)?);
            }
        }
        let signal = options.get(cx, record, Name::Signal)?;
        checks::abort_signal_opt(cx, record, signal)?;
        checks::throw_if_aborted(cx, record, signal)?;
        if is_fh {
            let fd_val = cx.get_v(what, "fd")?;
            let fh_enc = options.get(cx, record, Name::Encoding)?;
            let p =
                promises_iter::write_file_handle(cx, record, origin, fd_val, view, signal, fh_enc)?;
            return Ok(Some(p));
        }
        let mode_v = options.read(cx, record, Name::Mode)?;
        let given = checks::given_path(cx, record, what, "path")?;
        let flags = match flag_v {
            Some(v) if cx.to_boolean(v) => checks::flags(cx, record, v)?,
            _ => promises_iter::write_default_flags(append),
        };
        let file_mode = write_mode(cx, record, mode_v)?;
        if is_iter {
            let raw_path = given.name(cx)?;
            let (iter_enc, defer_enc) = match options {
                Options::Given(o) => (o.into(), true),
                Options::Named(s) => (s, false),
                _ => (Local::undefined(), false),
            };
            let p = promises_iter::start_write_iterable_path(
                cx,
                promises_iter::WriteIterArgs {
                    origin,
                    record,
                    path: raw_path,
                    flags,
                    mode: file_mode,
                    data,
                    signal,
                    encoding: iter_enc,
                    defer_enc,
                    flush,
                },
            )?;
            return Ok(Some(p));
        }
        let path = AsyncPath::from_given(cx, given)?;
        let opts_obj = match options {
            Options::Given(o) => Some(Local::from(o)),
            _ => None,
        };
        let op = PendingOp::WriteFile(Box::new(WriteFileOp {
            mode: Mode::Promise,
            stage: WriteFileStage::Open {
                path,
                flags,
                file_mode,
            },
            is_user_fd: false,
            flush,
            has_signal: !signal.is_undefined_or_null(),
            has_opts_obj: opts_obj.is_some(),
            chunk_limit: promises_iter::WRITE_CHUNK,
            bytes: owned_bytes,
        }));
        if let Some(opts_v) = opts_obj {
            schedule_op_extra(
                cx,
                record,
                promise.into(),
                origin.0,
                origin.1,
                &[signal, view, Local::undefined(), opts_v],
                op,
            )?;
        } else {
            schedule_op_extra(
                cx,
                record,
                promise.into(),
                origin.0,
                origin.1,
                &[signal, view, Local::undefined()],
                op,
            )?;
        }
        Ok(None)
    })();
    match started {
        Ok(Some(p)) => Ok(p.into()),
        Ok(None) => Ok(promise.into()),
        Err(t) => reject_thrown(cx, promise, t),
    }
}

// ---- `stat`, `lstat`, `fstat`, `readdir`, `mkdir`, `open`, `close` -------------------------------

/// `fs.stat(path, options, cb)`.
pub(super) fn stat_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (opts_arg, cb) = if args.get(1).is_callable() {
        (Local::undefined(), args.get(1))
    } else {
        (args.get(1), args.get(2))
    };
    let options = if opts_arg.is_undefined_or_null() || !opts_arg.is_object() {
        Options::Empty
    } else {
        checks::options(cx, record, opts_arg, Options::Empty)?
    };
    checks::function(cx, record, cb, "cb")?;
    let given = checks::given_path(cx, record, args.get(0), "path")?;
    let signal = options.get(cx, record, Name::Signal)?;
    if let Some(err) = checks::check_aborted_err(cx, record, signal)? {
        cx.call(cb, Local::undefined(), &[err])?;
        return Ok(Local::undefined());
    }
    let no_throw = options.get(cx, record, Name::ThrowIfNoEntry)?.as_bool() == Some(false);
    let bi_v = options.get(cx, record, Name::BigInt)?;
    let bigint = cx.to_boolean(bi_v);
    let path = AsyncPath::from_given(cx, given)?;
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[],
        PendingOp::Stat {
            mode: Mode::CallbackAlwaysTwo,
            path,
            link: false,
            no_throw,
            bigint,
        },
    )?;
    Ok(Local::undefined())
}

/// `fs.lstat(path, options, cb)`.
pub(super) fn lstat_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (opts_arg, cb) = if args.get(1).is_callable() {
        (Local::undefined(), args.get(1))
    } else {
        (args.get(1), args.get(2))
    };
    checks::function(cx, record, cb, "cb")?;
    let given = checks::given_path(cx, record, args.get(0), "path")?;
    let bigint = if opts_arg.is_undefined() {
        false
    } else {
        let bi_v = checks::get_name(cx, record, opts_arg, Name::BigInt)?;
        cx.to_boolean(bi_v)
    };
    let path = AsyncPath::from_given(cx, given)?;
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[],
        PendingOp::Stat {
            mode: Mode::CallbackAlwaysTwo,
            path,
            link: true,
            no_throw: false,
            bigint,
        },
    )?;
    Ok(Local::undefined())
}

/// `fs.fstat(fd, options, cb)`.
pub(super) fn fstat_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (opts_arg, cb) = if args.get(1).is_callable() {
        (Local::undefined(), args.get(1))
    } else {
        (args.get(1), args.get(2))
    };
    checks::function(cx, record, cb, "cb")?;
    let bigint = if opts_arg.is_undefined() {
        false
    } else {
        let bi_v = checks::get_name(cx, record, opts_arg, Name::BigInt)?;
        cx.to_boolean(bi_v)
    };
    let fd = super::fd_of(cx, args.get(0))?;
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[],
        PendingOp::Fstat {
            mode: Mode::CallbackAlwaysTwo,
            fd,
            bigint,
        },
    )?;
    Ok(Local::undefined())
}

/// `fs.promises.stat` and `fs.promises.lstat`.
pub(super) fn stat_promise<'s, const LINK: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    run_stat_promise(cx, this, &args, LINK)
}

#[inline(never)]
fn run_stat_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    link: bool,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let promise = new_promise(cx);
    let started = (|| -> JsResult<()> {
        let given = checks::given_path(cx, record, args.get(0), "path")?;
        let opts = args.get(1);
        let (no_throw, bigint) = if opts.is_undefined() {
            (false, false)
        } else {
            let bi_v = checks::get_name(cx, record, opts, Name::BigInt)?;
            let bi = cx.to_boolean(bi_v);
            let nt = if link {
                false
            } else {
                checks::get_name(cx, record, opts, Name::ThrowIfNoEntry)?.as_bool() == Some(false)
            };
            (nt, bi)
        };
        let path = AsyncPath::from_given(cx, given)?;
        schedule_op_extra(
            cx,
            record,
            promise.into(),
            args.callee().into(),
            this,
            &[],
            PendingOp::Stat {
                mode: Mode::Promise,
                path,
                link,
                no_throw,
                bigint,
            },
        )
    })();
    match started {
        Ok(()) => Ok(promise.into()),
        Err(t) => reject_thrown(cx, promise, t),
    }
}

/// `fs.readdir(path, options, cb)`.
pub(super) fn readdir_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let given_arg = args.get(0);
    let opts_arg = args.get(1);
    let cb = if opts_arg.is_callable() {
        opts_arg
    } else {
        args.get(2)
    };
    checks::function(cx, record, cb, "cb")?;
    let options = checks::options(cx, record, opts_arg, Options::Empty)?;
    let given = checks::given_path(cx, record, given_arg, "path")?;
    let rec_v = options.get(cx, record, Name::Recursive)?;
    if !rec_v.is_undefined_or_null() {
        let rec_v2 = options.get(cx, record, Name::Recursive)?;
        checks::boolean(cx, record, rec_v2, "options.recursive")?;
    }
    let encoding = options.get(cx, record, Name::Encoding)?;
    let rec_v3 = options.get(cx, record, Name::Recursive)?;
    let recursive = cx.to_boolean(rec_v3);
    let wft_v = options.get(cx, record, Name::WithFileTypes)?;
    let with_file_types = cx.to_boolean(wft_v);
    let names = Names::of(cx, encoding)?;
    let path = AsyncPath::from_given(cx, given)?;
    let extras = if with_file_types {
        std::slice::from_ref(&given_arg)
    } else {
        &[][..]
    };
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        extras,
        PendingOp::Readdir(Box::new(ReaddirOp {
            mode: Mode::CallbackAlwaysTwo,
            path,
            names,
            recursive,
            with_file_types,
        })),
    )?;
    Ok(Local::undefined())
}

/// `fs.promises.readdir(path, options)`.
pub(super) fn readdir_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let promise = new_promise(cx);
    let started = (|| -> JsResult<()> {
        let given_arg = args.get(0);
        let options = checks::options(cx, record, args.get(1), Options::Empty)?;
        let (encoding, recursive, with_file_types) = match options {
            Options::Given(o) => {
                let copy = checks::copy_object(cx, o.into())?;
                let c_opts = Options::Given(copy);
                let enc = c_opts.get(cx, record, Name::Encoding)?;
                let rec_v = c_opts.get(cx, record, Name::Recursive)?;
                let rec = cx.to_boolean(rec_v);
                let wft_v = c_opts.get(cx, record, Name::WithFileTypes)?;
                let wft = cx.to_boolean(wft_v);
                (enc, rec, wft)
            }
            Options::Named(enc) => (enc, false, false),
            _ => (Local::undefined(), false, false),
        };
        let given = checks::given_path(cx, record, given_arg, "path")?;
        let names = Names::of(cx, encoding)?;
        let path = AsyncPath::from_given(cx, given)?;
        let op = if recursive {
            PendingOp::ReaddirWalk(Box::new(ReaddirWalkOp {
                mode: Mode::Promise,
                names,
                with_file_types,
                stack: Vec::new(),
                started: false,
                base: path,
            }))
        } else {
            PendingOp::Readdir(Box::new(ReaddirOp {
                mode: Mode::Promise,
                path,
                names,
                recursive: false,
                with_file_types,
            }))
        };
        let extras = if recursive {
            &[Local::undefined()][..]
        } else if with_file_types {
            std::slice::from_ref(&given_arg)
        } else {
            &[][..]
        };
        schedule_op_extra(
            cx,
            record,
            promise.into(),
            args.callee().into(),
            this,
            extras,
            op,
        )
    })();
    match started {
        Ok(()) => Ok(promise.into()),
        Err(t) => reject_thrown(cx, promise, t),
    }
}

/// `fs.mkdir(path, options, cb)`.
pub(super) fn mkdir_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let opts = args.get(1);
    let (mut file_mode, mut recursive) = (0o777, false);
    let cb = if opts.is_callable() {
        opts
    } else {
        if opts.is_number() || opts.is_string() {
            file_mode = checks::mode(cx, record, opts, "mode", None)?;
        } else if cx.to_boolean(opts) {
            let rv = checks::get_name(cx, record, opts, Name::Recursive)?;
            if !rv.is_undefined() {
                let rv2 = checks::get_name(cx, record, opts, Name::Recursive)?;
                recursive = checks::boolean(cx, record, rv2, "options.recursive")?;
            }
            let mv = checks::get_name(cx, record, opts, Name::Mode)?;
            if !mv.is_undefined() {
                let mv2 = checks::get_name(cx, record, opts, Name::Mode)?;
                file_mode = checks::mode(cx, record, mv2, "options.mode", None)?;
            }
        }
        args.get(2)
    };
    checks::function(cx, record, cb, "cb")?;
    let given = checks::given_path(cx, record, args.get(0), "path")?;
    let path = AsyncPath::from_given(cx, given)?;
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[],
        PendingOp::Mkdir {
            mode: Mode::Callback,
            path,
            file_mode,
            recursive,
        },
    )?;
    Ok(Local::undefined())
}

/// `fs.promises.mkdir(path, options)`.
pub(super) fn mkdir_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let promise = new_promise(cx);
    let started = (|| -> JsResult<()> {
        let opts = args.get(1);
        let (mut rec_v, mut mode_v) = (Local::undefined(), Local::undefined());
        if opts.is_number() || opts.is_string() {
            mode_v = opts;
        } else if cx.to_boolean(opts) {
            rec_v = checks::get_name(cx, record, opts, Name::Recursive)?;
            mode_v = checks::get_name(cx, record, opts, Name::Mode)?;
        }
        let given = checks::given_path(cx, record, args.get(0), "path")?;
        let recursive = if rec_v.is_undefined() {
            false
        } else {
            checks::boolean(cx, record, rec_v, "options.recursive")?
        };
        let file_mode = checks::mode(cx, record, mode_v, "mode", Some(0o777))?;
        let path = AsyncPath::from_given(cx, given)?;
        schedule_op_extra(
            cx,
            record,
            promise.into(),
            args.callee().into(),
            this,
            &[],
            PendingOp::Mkdir {
                mode: Mode::Promise,
                path,
                file_mode,
                recursive,
            },
        )
    })();
    match started {
        Ok(()) => Ok(promise.into()),
        Err(t) => reject_thrown(cx, promise, t),
    }
}

/// `fs.open(file, flags, mode, cb)`.
pub(super) fn open_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let given = checks::given_path(cx, record, args.get(0), "path")?;
    let (flags_v, file_mode, cb) = if args.len() < 3 {
        (None, 0o666, args.get(1))
    } else if args.get(2).is_callable() {
        (Some(args.get(1)), 0o666, args.get(2))
    } else {
        let m = checks::mode(cx, record, args.get(2), "mode", Some(0o666))?;
        (Some(args.get(1)), m, args.get(3))
    };
    let flags = match flags_v {
        Some(v) => checks::flags(cx, record, v)?,
        None => 0,
    };
    checks::function(cx, record, cb, "cb")?;
    let path = AsyncPath::from_given(cx, given)?;
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[],
        PendingOp::Open {
            mode: Mode::Callback,
            path,
            flags,
            file_mode,
        },
    )?;
    Ok(Local::undefined())
}

/// `fs.close(fd, cb)`.
pub(super) fn close_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let cb = args.get(1);
    let is_default = cb.is_undefined();
    if !is_default {
        checks::function(cx, record, cb, "cb")?;
    }
    let fd = super::fd_of(cx, args.get(0))?;
    let mode = if is_default {
        Mode::DefaultClose
    } else {
        Mode::Callback
    };
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[],
        PendingOp::Close { mode, fd },
    )?;
    Ok(Local::undefined())
}

// ---- `read`, `write`, `readv`, `readvSync`, `writev`, `writevSync` -------------------------------

/// `fs.read(fd, buffer, offset, length, position, cb)`.
pub(super) fn read_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let fd = checks::validated_fd(cx, record, args.get(0))?;
    let (mut buf, mut offset, mut length, mut position, cb) = (
        args.get(1),
        args.get(2),
        args.get(3),
        args.get(4),
        args.get(5),
    );
    let cb = if args.len() <= 4 {
        let params;
        let cb_out;
        if args.len() == 4 {
            checks::validate_object_or_null(cx, record, offset)?;
            cb_out = length;
            params = offset;
        } else if args.len() == 3 {
            if !process::is_view(cx, buf) {
                params = buf;
                let b = read_option_or(cx, params, "buffer")?;
                buf = if b.is_undefined() {
                    alloc_default_read_buf(cx, record)?
                } else {
                    b
                };
            } else {
                params = Local::null();
            }
            cb_out = offset;
        } else {
            cb_out = buf;
            buf = alloc_default_read_buf(cx, record)?;
            params = Local::null();
        }
        checks::validate_object_or_null(cx, record, params)?;
        let off = read_option_or(cx, params, "offset")?;
        offset = if off.is_undefined() {
            Local::int32(0)
        } else {
            off
        };
        let len = read_option_or(cx, params, "length")?;
        length = if len.is_undefined() {
            let bl = if buf.is_undefined_or_null() {
                f64::NAN
            } else {
                front::byte_length_of(cx, record, buf)?
            };
            front::minus_number(cx, bl, offset)?
        } else {
            len
        };
        let pos = read_option_or(cx, params, "position")?;
        position = if pos.is_undefined() {
            Local::null()
        } else {
            pos
        };
        cb_out
    } else {
        cb
    };
    checks::validate_buffer(cx, record, buf)?;
    checks::function(cx, record, cb, "cb")?;
    let (off_u, len_u, at) = checks::read_range(cx, record, buf, offset, length, position)?;
    if len_u == 0 {
        push_next_tick(cx, record, cb, &[Local::null(), Local::int32(0), buf])?;
        return Ok(Local::undefined());
    }
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[Local::undefined(), buf],
        PendingOp::Read {
            mode: Mode::CallbackCountAndArg,
            fd,
            offset: off_u,
            length: len_u,
            at,
        },
    )?;
    Ok(Local::undefined())
}

fn alloc_default_read_buf<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s>> {
    let cls = checks::buffer_class(cx, record)?;
    let alloc = cx.get_v(cls, "alloc")?;
    cx.call(alloc, cls, &[Local::int32(16384)])
}

/// `fs.write(fd, buffer, offset, length, position, cb)`.
pub(super) fn write_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let fd = checks::validated_fd(cx, record, args.get(0))?;
    let orig = args.get(1);
    let (mut offset, mut length, mut position, mut cb) =
        (args.get(2), args.get(3), args.get(4), args.get(5));
    let (bytes_view, off_u, len_u, at) = if process::is_view(cx, orig) {
        if !cx.to_boolean(cb) {
            cb = if cx.to_boolean(position) {
                position
            } else if cx.to_boolean(length) {
                length
            } else {
                offset
            };
        }
        checks::function(cx, record, cb, "cb")?;
        if offset.is_null() || (offset.is_object() && !offset.is_callable()) {
            let params = offset;
            let off = read_option_or(cx, params, "offset")?;
            offset = if off.is_undefined() {
                Local::int32(0)
            } else {
                off
            };
            let len = read_option_or(cx, params, "length")?;
            length = if len.is_undefined() {
                let bl = front::byte_length_of(cx, record, orig)?;
                front::minus_number(cx, bl, offset)?
            } else {
                len
            };
            let pos = read_option_or(cx, params, "position")?;
            position = if pos.is_undefined() {
                Local::null()
            } else {
                pos
            };
        } else if offset.is_callable() {
            offset = Local::int32(0);
        }
        let (o, l, a) = checks::write_range(cx, record, orig, offset, length, position)?;
        (orig, o, l, a)
    } else {
        if !position.is_callable() {
            if offset.is_callable() {
                position = offset;
                offset = Local::null();
            } else {
                position = length;
            }
            length = cx.key("utf8").value();
        }
        cb = position;
        let (bytes, a) = checks::write_text(cx, record, orig, offset, length)?;
        checks::function(cx, record, cb, "cb")?;
        let l = front::byte_length_of(cx, record, bytes)? as u64;
        (bytes, 0, l, a)
    };
    let closes = shared(cx)?.files.closes(fd);
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[bytes_view, orig],
        PendingOp::Write {
            mode: Mode::CallbackCountAndArg,
            fd,
            offset: off_u,
            length: len_u,
            at,
            closes,
        },
    )?;
    Ok(Local::undefined())
}

/// `fs.readvSync(fd, buffers, position)`.
pub(super) fn readv_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let buffers = args.get(1);
    checks::validate_buffer_array(cx, record, buffers)?;
    let fd = super::fd_of(cx, args.get(0))?;
    ops::readv_sync_core(cx, fd, buffers, place_of(args.get(2)))
}

/// `fs.readv(fd, buffers, position, cb)`.
pub(super) fn readv_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let fd = checks::validated_fd(cx, record, args.get(0))?;
    let buffers = args.get(1);
    let len = checks::validate_buffer_array(cx, record, buffers)?;
    let cb = if cx.to_boolean(args.get(3)) {
        args.get(3)
    } else {
        args.get(2)
    };
    checks::function(cx, record, cb, "cb")?;
    let (list, _) = checks::take_buffers(cx, record, buffers)?;
    let at = place_of(args.get(2));
    if len == 0 {
        let t = throw_uv(cx, uv("EINVAL"), "read", None);
        let err = cx.catch_exception(t)?;
        cx.call(cb, Local::undefined(), &[err, Local::int32(0), buffers])?;
        return Ok(Local::undefined());
    }
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[list.into(), buffers],
        PendingOp::Readv {
            mode: Mode::CallbackCountAndArg,
            fd,
            at,
        },
    )?;
    Ok(Local::undefined())
}

/// `fs.writevSync(fd, buffers, position)`.
pub(super) fn writev_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let buffers = args.get(1);
    let len = checks::validate_buffer_array(cx, record, buffers)?;
    if len == 0 {
        return Ok(Local::int32(0));
    }
    let fd = super::fd_of(cx, args.get(0))?;
    ops::writev_sync_core(cx, fd, buffers, place_of(args.get(2)))
}

/// `fs.writev(fd, buffers, position, cb)`.
pub(super) fn writev_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let fd = checks::validated_fd(cx, record, args.get(0))?;
    let buffers = args.get(1);
    let len = checks::validate_buffer_array(cx, record, buffers)?;
    let cb = if cx.to_boolean(args.get(3)) {
        args.get(3)
    } else {
        args.get(2)
    };
    checks::function(cx, record, cb, "cb")?;
    if len == 0 {
        push_next_tick(cx, record, cb, &[Local::null(), Local::int32(0), buffers])?;
        return Ok(Local::undefined());
    }
    let (list, size) = checks::take_buffers(cx, record, buffers)?;
    let closes = shared(cx)?.files.closes(fd);
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[list.into(), buffers],
        PendingOp::Writev {
            mode: Mode::CallbackCountAndArg,
            fd,
            at: place_of(args.get(2)),
            closes,
            min_size: size,
        },
    )?;
    Ok(Local::undefined())
}

// ---- `truncate`, `lchmod`, `exists`, `exists[promisify.custom]` ----------------------------------

/// `fs.truncateSync(file, len = 0)`.
pub(super) fn truncate_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let file = args.get(0);
    let len_arg = if args.get(1).is_undefined() {
        Local::int32(0)
    } else {
        args.get(1)
    };
    let steps = Steps::of(cx, record)?;
    if steps.are_own::<1>(cx, OWN_OPEN_SYNC) {
        let path = checks::path(cx, record, file)?;
        let f = files::open(&path.at, files::FLAGS.rdwr, 0o666)
            .map_err(|e| path.fail(cx, &e, "open"))?;
        if steps.are_own_after_truncate_sync(cx) {
            let len = checks::integer(
                cx,
                record,
                len_arg,
                "len",
                -checks::MAX_SAFE,
                checks::MAX_SAFE,
            )?;
            let res = os_files::set_len(&f, len.max(0) as u64);
            drop(f);
            return match res {
                Ok(()) => Ok(Local::undefined()),
                Err(e) => Err(throw_uv(cx, uv_of(&e), "ftruncate", None)),
            };
        }
        let fd = Local::int32(shared(cx)?.files.add(f));
        steps.closing(cx, fd, false, |cx| {
            steps.call(cx, "ftruncateSync", &[fd, len_arg])?;
            Ok(())
        })?;
        return Ok(Local::undefined());
    }
    let rplus = cx.key("r+").value();
    let fd = steps.call(cx, "openSync", &[file, rplus])?;
    steps.closing(cx, fd, false, |cx| {
        steps.call(cx, "ftruncateSync", &[fd, len_arg])?;
        Ok(())
    })?;
    Ok(Local::undefined())
}

/// `fs.truncate(file, len, cb)`.
pub(super) fn truncate_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let file = args.get(0);
    let (len_v, cb) = if args.get(1).is_callable() {
        (Local::int32(0), args.get(1))
    } else if args.get(1).is_undefined() {
        (Local::int32(0), args.get(2))
    } else {
        (args.get(1), args.get(2))
    };
    let len = checks::integer(
        cx,
        record,
        len_v,
        "len",
        -checks::MAX_SAFE,
        checks::MAX_SAFE,
    )?;
    let len = len.max(0) as u64;
    checks::function(cx, record, cb, "cb")?;
    let steps = Steps::of(cx, record)?;
    if steps.are_own::<1>(cx, OWN_OPEN) {
        let given = checks::given_path(cx, record, file, "path")?;
        let path = AsyncPath::from_given(cx, given)?;
        if steps.are_own::<1>(cx, OWN_CLOSE) {
            schedule_op_extra(
                cx,
                record,
                cb,
                Local::undefined(),
                Local::undefined(),
                &[Local::undefined(), Local::undefined()],
                PendingOp::Truncate(Box::new(TruncateOp {
                    mode: Mode::Callback,
                    stage: TruncateStage::Open { path, len },
                    is_promise: false,
                })),
            )?;
            return Ok(Local::undefined());
        }
        let data = cx.new_record(&[record, Local::number(len as f64), cb]);
        let on_open = cx.new_builtin_closure(trunc_on_open, "", 2, data);
        schedule_op_extra(
            cx,
            record,
            on_open.into(),
            Local::undefined(),
            Local::undefined(),
            &[],
            PendingOp::Open {
                mode: Mode::Callback,
                path,
                flags: files::FLAGS.rdwr,
                file_mode: 0o666,
            },
        )?;
        return Ok(Local::undefined());
    }
    let data = cx.new_record(&[record, Local::number(len as f64), cb]);
    let on_open = cx.new_builtin_closure(trunc_on_open, "", 2, data);
    let rplus = cx.key("r+").value();
    steps.call(cx, "open", &[file, rplus, on_open.into()])?;
    Ok(Local::undefined())
}

fn trunc_on_open<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [record, len_v, cb] = slots(cx, data, 0)?;
    let err = args.get(0);
    if cx.to_boolean(err) {
        cx.call(cb, Local::undefined(), &[err])?;
        return Ok(Local::undefined());
    }
    let fd_v = args.get(1);
    let fd = super::fd_of(cx, fd_v)?;
    let len = len_v.as_number().unwrap_or(0.0) as u64;
    let closes = shared(cx)?.files.closes(fd);
    let done_data = cx.new_record(&[record, fd_v, cb]);
    let on_trunc = cx.new_builtin_closure(trunc_on_done, "", 1, done_data);
    schedule_op_extra(
        cx,
        record,
        on_trunc.into(),
        Local::undefined(),
        Local::undefined(),
        &[],
        PendingOp::Simple {
            mode: Mode::Callback,
            plan: Box::new(Plan::Ftruncate { fd, len, closes }),
        },
    )?;
    Ok(Local::undefined())
}

fn trunc_on_done<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [record, fd_v, cb] = slots(cx, data, 0)?;
    wf_replaced_end(cx, record, fd_v, false, args.get(0), cb)
}

/// `fs.promises.truncate(file, len = 0)`.
pub(super) fn truncate_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let promise = new_promise(cx);
    let started = (|| -> JsResult<()> {
        let given = checks::given_path(cx, record, args.get(0), "path")?;
        let len_v = if args.get(1).is_undefined() {
            Local::int32(0)
        } else {
            args.get(1)
        };
        let path = AsyncPath::from_given(cx, given)?;
        schedule_op_extra(
            cx,
            record,
            promise.into(),
            args.callee().into(),
            this,
            &[len_v, Local::undefined()],
            PendingOp::Truncate(Box::new(TruncateOp {
                mode: Mode::Promise,
                stage: TruncateStage::Open { path, len: 0 },
                is_promise: true,
            })),
        )
    })();
    match started {
        Ok(()) => Ok(promise.into()),
        Err(t) => reject_thrown(cx, promise, t),
    }
}

/// `fs.lchmodSync(file, mode)` (macOS).
#[cfg(target_os = "macos")]
pub(super) fn lchmod_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (file, mode_v) = (args.get(0), args.get(1));
    let flags = files::FLAGS.wronly | O_SYMLINK;
    let steps = Steps::of(cx, record)?;
    if steps.are_own::<1>(cx, OWN_OPEN_SYNC) {
        let path = checks::path(cx, record, file)?;
        let f = files::open(&path.at, flags, 0o666).map_err(|e| path.fail(cx, &e, "open"))?;
        if steps.are_own_after_lchmod_sync(cx) {
            let mode = checks::mode(cx, record, mode_v, "mode", None)?;
            let res = ops::fchmod_file(&f, mode);
            drop(f);
            return match res {
                Ok(()) => Ok(Local::undefined()),
                Err(e) => Err(throw_uv(cx, uv_of(&e), "fchmod", None)),
            };
        }
        let fd = Local::int32(shared(cx)?.files.add(f));
        steps.closing(cx, fd, false, |cx| {
            steps.call(cx, "fchmodSync", &[fd, mode_v])?;
            Ok(())
        })?;
        return Ok(Local::undefined());
    }
    let fd = steps.call(cx, "openSync", &[file, Local::int32(flags)])?;
    steps.closing(cx, fd, false, |cx| {
        steps.call(cx, "fchmodSync", &[fd, mode_v])?;
        Ok(())
    })?;
    Ok(Local::undefined())
}

/// `fs.lchmod(file, mode, cb)` (macOS).
#[cfg(target_os = "macos")]
pub(super) fn lchmod_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (file, mode_v, cb) = (args.get(0), args.get(1), args.get(2));
    checks::function(cx, record, cb, "cb")?;
    let file_mode = checks::mode(cx, record, mode_v, "mode", None)?;
    let steps = Steps::of(cx, record)?;
    let flags = files::FLAGS.wronly | O_SYMLINK;
    if steps.are_own::<1>(cx, OWN_OPEN) {
        let given = checks::given_path(cx, record, file, "path")?;
        let path = AsyncPath::from_given(cx, given)?;
        if steps.are_own::<1>(cx, OWN_CLOSE) && steps.are_own::<1>(cx, front::OWN_FCHMOD) {
            schedule_op_extra(
                cx,
                record,
                cb,
                Local::undefined(),
                Local::undefined(),
                &[Local::undefined(), Local::undefined()],
                PendingOp::Lchmod(Box::new(LchmodOp {
                    mode: Mode::Callback,
                    stage: LchmodStage::Open { path, file_mode },
                    is_promise: false,
                })),
            )?;
            return Ok(Local::undefined());
        }
        let data = cx.new_record(&[record, Local::number(f64::from(file_mode)), cb]);
        let on_open = cx.new_builtin_closure(lchmod_on_open, "", 2, data);
        schedule_op_extra(
            cx,
            record,
            on_open.into(),
            Local::undefined(),
            Local::undefined(),
            &[],
            PendingOp::Open {
                mode: Mode::Callback,
                path,
                flags,
                file_mode: 0o666,
            },
        )?;
        return Ok(Local::undefined());
    }
    let data = cx.new_record(&[record, Local::number(f64::from(file_mode)), cb]);
    let on_open = cx.new_builtin_closure(lchmod_on_open, "", 2, data);
    steps.call(cx, "open", &[file, Local::int32(flags), on_open.into()])?;
    Ok(Local::undefined())
}

#[cfg(target_os = "macos")]
fn lchmod_on_open<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [record, mode_v, cb] = slots(cx, data, 0)?;
    let err = args.get(0);
    if cx.to_boolean(err) {
        cx.call(cb, Local::undefined(), &[err])?;
        return Ok(Local::undefined());
    }
    let fd_v = args.get(1);
    let steps = Steps::of(cx, record)?;
    let done_data = cx.new_record(&[record, fd_v, cb]);
    let on_done = cx.new_builtin_closure(trunc_on_done, "", 1, done_data);
    steps.call(cx, "fchmod", &[fd_v, mode_v, on_done.into()])?;
    Ok(Local::undefined())
}

/// `fs.promises.lchmod(file, mode)`.
pub(super) fn lchmod_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let promise = new_promise(cx);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (this, &args);
        let msg = "The lchmod() method is not implemented";
        let t = throw_code(cx, ErrorKind::Error, msg, "ERR_METHOD_NOT_IMPLEMENTED");
        reject_thrown(cx, promise, t)
    }
    #[cfg(target_os = "macos")]
    {
        let record = cx.closure_data(args.callee());
        let started = (|| -> JsResult<()> {
            let given = checks::given_path(cx, record, args.get(0), "path")?;
            let path = AsyncPath::from_given(cx, given)?;
            schedule_op_extra(
                cx,
                record,
                promise.into(),
                args.callee().into(),
                this,
                &[args.get(1), Local::undefined()],
                PendingOp::Lchmod(Box::new(LchmodOp {
                    mode: Mode::Promise,
                    stage: LchmodStage::Open { path, file_mode: 0 },
                    is_promise: true,
                })),
            )
        })();
        match started {
            Ok(()) => Ok(promise.into()),
            Err(t) => reject_thrown(cx, promise, t),
        }
    }
}

/// `fs.exists(file, cb)`.
pub(super) fn exists_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (file, cb) = (args.get(0), args.get(1));
    checks::function(cx, record, cb, "cb")?;
    let steps = Steps::of(cx, record)?;
    if steps.are_own::<1>(cx, OWN_ACCESS) {
        let given = match checks::given_path(cx, record, file, "path") {
            Ok(g) => g,
            Err(t) => {
                let _ = cx.catch_exception(t)?;
                cx.call(cb, Local::undefined(), &[Local::boolean(false)])?;
                return Ok(Local::undefined());
            }
        };
        let raw = match given.name(cx) {
            Ok(r) => r,
            Err(t) => {
                let _ = cx.catch_exception(t)?;
                cx.call(cb, Local::undefined(), &[Local::boolean(false)])?;
                return Ok(Local::undefined());
            }
        };
        let path = AsyncPath::capture(cx, raw)?;
        schedule_op_extra(
            cx,
            record,
            cb,
            Local::undefined(),
            Local::undefined(),
            &[],
            PendingOp::Access {
                mode: Mode::CallbackExists,
                path,
                access_mode: 0,
            },
        )?;
        return Ok(Local::undefined());
    }
    let wrap = cx.new_builtin_closure(exists_access_cb, "", 1, cb);
    if let Err(t) = steps.call(cx, "access", &[file, Local::int32(0), wrap.into()]) {
        let _ = cx.catch_exception(t)?;
        cx.call(cb, Local::undefined(), &[Local::boolean(false)])?;
    }
    Ok(Local::undefined())
}

fn exists_access_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let cb = cx.closure_data(args.callee());
    let ok = !cx.to_boolean(args.get(0));
    cx.call(cb, Local::undefined(), &[Local::boolean(ok)])?;
    Ok(Local::undefined())
}

/// `fs.exists[Symbol.for("nodejs.util.promisify.custom")]`.
pub(super) fn exists_promisify<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let file = args.get(0);
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let (resolve, _) = cx.create_resolving_functions(promise);
    let steps = Steps::of(cx, record)?;
    if steps.are_own::<1>(cx, OWN_EXISTS) && steps.are_own::<1>(cx, OWN_ACCESS) {
        let given = match checks::given_path(cx, record, file, "path") {
            Ok(g) => g,
            Err(t) => {
                let _ = cx.catch_exception(t)?;
                cx.fulfill_promise(promise, Local::boolean(false));
                return Ok(promise.into());
            }
        };
        let raw = match given.name(cx) {
            Ok(r) => r,
            Err(t) => {
                let _ = cx.catch_exception(t)?;
                cx.fulfill_promise(promise, Local::boolean(false));
                return Ok(promise.into());
            }
        };
        let path = AsyncPath::capture(cx, raw)?;
        schedule_op_extra(
            cx,
            record,
            resolve.into(),
            Local::undefined(),
            Local::undefined(),
            &[],
            PendingOp::Access {
                mode: Mode::CallbackExists,
                path,
                access_mode: 0,
            },
        )?;
        return Ok(promise.into());
    }
    if let Err(t) = steps.call(cx, "exists", &[file, resolve.into()]) {
        let e = cx.catch_exception(t)?;
        cx.reject_promise(promise, e);
    }
    Ok(promise.into())
}

// ---- `rm`, `rmdir`, `rmdirSync`, `mkdtempDisposable`, `mkdtempDisposableSync` --------------------

/// `fs.rm(file, options, cb)`.
pub(super) fn rm_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (opts_arg, cb) = if args.get(1).is_callable() {
        (Local::undefined(), args.get(1))
    } else {
        (args.get(1), args.get(2))
    };
    let file_arg = args.get(0);
    let given = checks::given_path(cx, record, file_arg, "path")?;
    let opts = checks::validate_rm_options(cx, record, opts_arg, true)?;
    let path = AsyncPath::from_given(cx, given)?;
    let path_val = if file_arg.is_string() {
        file_arg
    } else {
        parts::exact(cx, record, path.given_os())?
    };
    let steps = Steps::of(cx, record)?;
    if steps.are_own::<1>(cx, front::OWN_LSTAT) {
        return schedule_op_extra(
            cx,
            record,
            cb,
            Local::undefined(),
            Local::undefined(),
            &[path_val],
            PendingOp::Rimraf(Box::new(RimrafOp {
                mode: Mode::Callback,
                path,
                opts,
                tries: 0,
                stage: RimrafStage::ValidateStat,
                is_rmdir: false,
                follow_link: false,
                holds_slot: false,
            })),
        )
        .map(|()| Local::undefined());
    }
    // Replaced `fs.lstat` slow path (still guarded against deleting a real dir when !recursive!).
    rm_with_replaced_lstat(
        cx,
        record,
        (path_val, path, opts, false),
        (Mode::Callback, cb, Local::undefined(), Local::undefined()),
    )?;
    Ok(Local::undefined())
}

/// `fs.promises.rm(file, options)`.
pub(super) fn rm_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let promise = new_promise(cx);
    let started = (|| -> JsResult<()> {
        let file_arg = args.get(0);
        let given = checks::given_path(cx, record, file_arg, "path")?;
        let opts = checks::validate_rm_options(cx, record, args.get(1), true)?;
        let path = AsyncPath::from_given(cx, given)?;
        let path_val = if file_arg.is_string() {
            file_arg
        } else {
            parts::exact(cx, record, path.given_os())?
        };
        let steps = Steps::of(cx, record)?;
        if steps.are_own::<1>(cx, front::OWN_LSTAT) {
            return schedule_op_extra(
                cx,
                record,
                promise.into(),
                args.callee().into(),
                this,
                &[path_val],
                PendingOp::Rimraf(Box::new(RimrafOp {
                    mode: Mode::Promise,
                    path,
                    opts,
                    tries: 0,
                    stage: RimrafStage::ValidateStat,
                    is_rmdir: false,
                    follow_link: false,
                    holds_slot: false,
                })),
            );
        }
        rm_with_replaced_lstat(
            cx,
            record,
            (path_val, path, opts, false),
            (Mode::Promise, promise.into(), args.callee().into(), this),
        )
    })();
    match started {
        Ok(()) => Ok(promise.into()),
        Err(t) => reject_thrown(cx, promise, t),
    }
}

#[inline(never)]
fn rm_with_replaced_lstat<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    (path_val, path, opts, is_rmdir): (Local<'s>, AsyncPath, RmOptions, bool),
    (mode, target, callee, this): (Mode, Local<'s>, Local<'s>, Local<'s>),
) -> JsResult<()> {
    let steps = Steps::of(cx, record)?;
    let mode_tag = if mode == Mode::Promise { 1 } else { 0 };
    #[cfg(windows)]
    let folder = Local::number(path.folder() as f64);
    #[cfg(not(windows))]
    let folder = {
        let _ = path;
        Local::undefined()
    };
    let data = cx.new_record(&[
        record,
        path_val,
        folder,
        Local::boolean(opts.recursive),
        Local::boolean(opts.force),
        Local::number(opts.retry_delay as f64),
        Local::number(opts.max_retries as f64),
        Local::boolean(is_rmdir),
        Local::int32(mode_tag),
        target,
        callee,
        this,
    ]);
    let on_lstat = cx.new_builtin_closure(rm_on_replaced_lstat, "", 2, data);
    steps.call(cx, "lstat", &[path_val, on_lstat.into()])?;
    Ok(())
}

#[inline(never)]
fn rm_on_replaced_lstat<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [
        record,
        path_val,
        folder_v,
        rec_v,
        force_v,
        delay_v,
        retries_v,
        rmdir_v,
        mode_v,
        target,
        callee,
        this,
    ] = slots(cx, data, 0)?;
    let mode = if mode_v.as_int32() == Some(1) {
        Mode::Promise
    } else {
        Mode::Callback
    };
    let opts = RmOptions {
        recursive: rec_v.as_bool() == Some(true),
        force: force_v.as_bool() == Some(true),
        retry_delay: delay_v.as_number().unwrap_or(100.0) as i64,
        max_retries: retries_v.as_number().unwrap_or(0.0) as i64,
    };
    let is_rmdir = rmdir_v.as_bool() == Some(true);
    let err = args.get(0);
    let stats_v = args.get(1);
    let run = (|| -> JsResult<()> {
        let settle_err = |cx: &mut Cx<'s>, e: Local<'s>| -> JsResult<()> {
            if mode == Mode::Promise {
                if let Some(p) = target.as_object() {
                    cx.reject_promise(p, e);
                }
            } else {
                cx.call(target, Local::undefined(), &[e])?;
            }
            Ok(())
        };
        let capture_path = |cx: &mut Cx<'s>| -> JsResult<AsyncPath> {
            #[cfg(windows)]
            {
                let folder = folder_v.as_number().unwrap_or(0.0) as usize;
                with_folder_idx(cx, folder, |cx| {
                    let p = super::path_of(cx, path_val)?;
                    AsyncPath::capture(cx, p.given().to_os_string())
                })
            }
            #[cfg(not(windows))]
            {
                let _ = folder_v;
                let p = super::path_of(cx, path_val)?;
                AsyncPath::capture(cx, p.given().to_os_string())
            }
        };
        if cx.to_boolean(err) {
            let code = cx.get_v(err, "code")?;
            if !is_rmdir && opts.force && checks::is_text(cx, code, "ENOENT")? {
                let ap = capture_path(cx)?;
                schedule_op_extra(
                    cx,
                    record,
                    target,
                    callee,
                    this,
                    &[path_val],
                    PendingOp::Rimraf(Box::new(RimrafOp {
                        mode,
                        path: ap,
                        opts,
                        tries: 0,
                        stage: RimrafStage::BeginRemoval,
                        is_rmdir,
                        follow_link: false,
                        holds_slot: false,
                    })),
                )?;
                return Ok(());
            }
            return settle_err(cx, err);
        }
        let is_dir = if !stats_v.is_undefined_or_null() {
            let f = cx.get_v(stats_v, "isDirectory")?;
            let r = cx.call(f, stats_v, &[])?;
            cx.to_boolean(r)
        } else {
            false
        };
        let ap = capture_path(cx)?;
        if is_rmdir && !is_dir {
            schedule_op_extra(
                cx,
                record,
                target,
                callee,
                this,
                &[path_val],
                PendingOp::Rimraf(Box::new(RimrafOp {
                    mode,
                    path: ap,
                    opts,
                    tries: 0,
                    stage: RimrafStage::RmdirOnly,
                    is_rmdir: true,
                    follow_link: false,
                    holds_slot: false,
                })),
            )?;
            return Ok(());
        }
        if is_dir && !opts.recursive {
            let class = front::system_error_class(cx, record)?;
            let e = system_error::is_directory(cx, class, path_val)?;
            return settle_err(cx, e);
        }
        schedule_op_extra(
            cx,
            record,
            target,
            callee,
            this,
            &[path_val],
            PendingOp::Rimraf(Box::new(RimrafOp {
                mode,
                path: ap,
                opts,
                tries: 0,
                stage: RimrafStage::BeginRemoval,
                is_rmdir,
                follow_link: false,
                holds_slot: false,
            })),
        )?;
        Ok(())
    })();
    if let Err(t) = run {
        if mode == Mode::Promise {
            let e = cx.catch_exception(t)?;
            if let Some(p) = target.as_object() {
                cx.reject_promise(p, e);
            }
            return Ok(Local::undefined());
        }
        return Err(t);
    }
    Ok(Local::undefined())
}

/// `fs.rmdirSync(file, options)`.
pub(super) fn rmdir_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (file_arg, opts_arg) = (args.get(0), args.get(1));
    let given = checks::given_path(cx, record, file_arg, "path")?;
    let wants_rec = if opts_arg.is_undefined_or_null() {
        false
    } else {
        let rv = checks::get_name(cx, record, opts_arg, Name::Recursive)?;
        cx.to_boolean(rv)
    };
    if !wants_rec {
        checks::validate_rm_options(cx, record, opts_arg, false)?;
        let p = given.at_call(cx)?;
        ops::exec_rmdir(cx, &p)?;
        return Ok(Local::undefined());
    }
    checks::warn_recursive_rmdir(cx, record)?;
    let spread_opts = cx.new_object();
    if let Some(o) = opts_arg.as_object() {
        front::spread(cx, spread_opts, o)?;
    }
    cx.create_data_property_or_throw(spread_opts, "force", Local::boolean(false))?;
    let opts = checks::validate_rm_options(cx, record, spread_opts.into(), true)?;
    let steps = Steps::of(cx, record)?;
    let p = given.at_call(cx)?;
    let path_val = if file_arg.is_string() {
        file_arg
    } else {
        parts::exact(cx, record, p.given())?
    };
    let is_dir = if steps.are_own::<1>(cx, OWN_LSTAT_SYNC) {
        match std::fs::symlink_metadata(&p.at) {
            Ok(m) => m.is_dir(),
            Err(e) => return Err(p.fail(cx, &e, "lstat")),
        }
    } else {
        let how = cx.new_object();
        cx.create_data_property_or_throw(how, "throwIfNoEntry", Local::boolean(true))?;
        let stats_v = steps.call(cx, "lstatSync", &[path_val, how.into()])?;
        if !stats_v.is_undefined_or_null() {
            let f = cx.get_v(stats_v, "isDirectory")?;
            let r = cx.call(f, stats_v, &[])?;
            cx.to_boolean(r)
        } else {
            false
        }
    };
    if !is_dir {
        ops::exec_rmdir(cx, &p)?;
    } else if !opts.recursive {
        let class = front::system_error_class(cx, record)?;
        let e = system_error::is_directory(cx, class, path_val);
        return Err(system_error::throw(cx, e));
    } else {
        super::rm_at(
            cx,
            &p,
            true,
            opts.max_retries,
            opts.retry_delay.unsigned_abs(),
        )?;
    }
    Ok(Local::undefined())
}

/// `fs.rmdir(file, options, cb)`.
pub(super) fn rmdir_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (opts_arg, cb) = if args.get(1).is_callable() {
        (Local::undefined(), args.get(1))
    } else {
        (args.get(1), args.get(2))
    };
    checks::function(cx, record, cb, "cb")?;
    let file_arg = args.get(0);
    let given = checks::given_path(cx, record, file_arg, "path")?;
    let wants_rec = if opts_arg.is_undefined_or_null() {
        false
    } else {
        let rv = checks::get_name(cx, record, opts_arg, Name::Recursive)?;
        cx.to_boolean(rv)
    };
    if !wants_rec {
        checks::validate_rm_options(cx, record, opts_arg, false)?;
        let path = AsyncPath::from_given(cx, given)?;
        let path_val = if file_arg.is_string() {
            file_arg
        } else {
            parts::exact(cx, record, path.given_os())?
        };
        schedule_op_extra(
            cx,
            record,
            cb,
            Local::undefined(),
            Local::undefined(),
            &[path_val],
            PendingOp::Rimraf(Box::new(RimrafOp {
                mode: Mode::Callback,
                path,
                opts: RmOptions::DEFAULT_RM,
                tries: 0,
                stage: RimrafStage::RmdirOnly,
                is_rmdir: true,
                follow_link: false,
                holds_slot: false,
            })),
        )?;
        return Ok(Local::undefined());
    }
    checks::warn_recursive_rmdir(cx, record)?;
    let spread_opts = cx.new_object();
    if let Some(o) = opts_arg.as_object() {
        front::spread(cx, spread_opts, o)?;
    }
    cx.create_data_property_or_throw(spread_opts, "force", Local::boolean(false))?;
    let opts = checks::validate_rm_options(cx, record, spread_opts.into(), true)?;
    let path = AsyncPath::from_given(cx, given)?;
    let path_val = if file_arg.is_string() {
        file_arg
    } else {
        parts::exact(cx, record, path.given_os())?
    };
    let steps = Steps::of(cx, record)?;
    if steps.are_own::<1>(cx, front::OWN_LSTAT) {
        schedule_op_extra(
            cx,
            record,
            cb,
            Local::undefined(),
            Local::undefined(),
            &[path_val],
            PendingOp::Rimraf(Box::new(RimrafOp {
                mode: Mode::Callback,
                path,
                opts,
                tries: 0,
                stage: RimrafStage::ValidateStat,
                is_rmdir: true,
                follow_link: false,
                holds_slot: false,
            })),
        )?;
    } else {
        rm_with_replaced_lstat(
            cx,
            record,
            (path_val, path, opts, true),
            (Mode::Callback, cb, Local::undefined(), Local::undefined()),
        )?;
    }
    Ok(Local::undefined())
}

/// `fs.promises.rmdir(file, options)`.
pub(super) fn rmdir_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let promise = new_promise(cx);
    let started = (|| -> JsResult<()> {
        let file_arg = args.get(0);
        let given = checks::given_path(cx, record, file_arg, "path")?;
        let opts = checks::validate_rm_options(cx, record, args.get(1), false)?;
        let path = AsyncPath::from_given(cx, given)?;
        let path_val = if file_arg.is_string() {
            file_arg
        } else {
            parts::exact(cx, record, path.given_os())?
        };
        let stage = if opts.recursive {
            checks::warn_recursive_rmdir(cx, record)?;
            RimrafStage::ValidateStat
        } else {
            RimrafStage::RmdirOnly
        };
        schedule_op_extra(
            cx,
            record,
            promise.into(),
            args.callee().into(),
            this,
            &[path_val],
            PendingOp::Rimraf(Box::new(RimrafOp {
                mode: Mode::Promise,
                path,
                opts,
                tries: 0,
                stage,
                is_rmdir: true,
                follow_link: true,
                holds_slot: false,
            })),
        )
    })();
    match started {
        Ok(()) => Ok(promise.into()),
        Err(t) => reject_thrown(cx, promise, t),
    }
}

/// `fs.mkdtempDisposableSync(prefix, options)`.
pub(super) fn mkdtemp_disposable_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let mut no_cb = None;
    let (plan, extra) = prepare_simple(
        cx,
        record,
        OP_MKDTEMP,
        [args.get(0), args.get(1), Local::undefined()],
        false,
        &mut no_cb,
    )?;
    let dir = exec_plan_here(cx, record, &plan, extra, false)?;
    let full = resolve_disposable_path(cx, record, dir, None)?;
    let full_str = cx.new_string(&full)?;
    let remove = cx.new_builtin_closure(disposable_remove_sync, "remove", 0, full_str);
    let dispose = cx.new_builtin_closure(disposable_sync_dispose, "[Symbol.dispose]", 0, remove);
    let obj = cx.new_object();
    cx.create_data_property_or_throw(obj, "path", dir)?;
    cx.create_data_property_or_throw(obj, "remove", remove)?;
    let sym = cx.well_known_symbol(WellKnownSymbol::DISPOSE);
    cx.create_data_property_or_throw(obj, sym, dispose)?;
    Ok(obj.into())
}

fn disposable_remove_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let full = cx.to_rust_string(cx.closure_data(args.callee()))?;
    let path = FsPath::of(cx, full.into())?;
    super::rm_at(cx, &path, true, 0, 100)?;
    Ok(Local::undefined())
}

fn disposable_sync_dispose<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let remove = cx.closure_data(args.callee());
    cx.call(remove, Local::undefined(), &[])?;
    Ok(Local::undefined())
}

/// `fs.promises.mkdtempDisposable(prefix, options)`.
pub(super) fn mkdtemp_disposable_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let promise = new_promise(cx);
    let started = (|| -> JsResult<()> {
        let cwd = if cfg!(windows) {
            Some(shared(cx)?.proc.cwd.now().to_string_lossy().into_owned())
        } else {
            None
        };
        let mut no_cb = None;
        let (plan, extra) = prepare_simple(
            cx,
            record,
            OP_MKDTEMP,
            [args.get(0), args.get(1), Local::undefined()],
            true,
            &mut no_cb,
        )?;
        let Plan::Mkdtemp { prefix } = plan else {
            return Ok(());
        };
        schedule_op_extra(
            cx,
            record,
            promise.into(),
            args.callee().into(),
            this,
            &[extra],
            PendingOp::MkdtempDisposable(Box::new(MkdtempDisposableOp {
                mode: Mode::Promise,
                prefix,
                cwd,
            })),
        )
    })();
    match started {
        Ok(()) => Ok(promise.into()),
        Err(t) => reject_thrown(cx, promise, t),
    }
}

#[inline(never)]
fn resolve_disposable_path<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    dir: Local<'s>,
    saved_cwd: Option<&str>,
) -> JsResult<String> {
    if !dir.is_string() {
        return Err(checks::invalid_arg_type(
            cx,
            record,
            "paths[1]",
            &["string"],
            dir,
        ));
    }
    let dir_s = cx.to_rust_string(dir)?;
    if cfg!(windows) {
        let cwd_s = match saved_cwd {
            Some(c) => c.to_owned(),
            None => shared(cx)?.proc.cwd.now().to_string_lossy().into_owned(),
        };
        node_path::with_cwd(cx, |c| path_win32::resolve(&[cwd_s, dir_s], c))
    } else {
        let cwd_s = match saved_cwd {
            Some(c) => c.to_owned(),
            None => shared(cx)?.proc.cwd.now().to_string_lossy().into_owned(),
        };
        Ok(node_path::resolve_str(&[cwd_s.clone(), dir_s], &cwd_s))
    }
}

#[inline(never)]
fn make_async_disposable<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    dir: Local<'s>,
    full: String,
) -> JsResult<Local<'s>> {
    let full_str = cx.new_string(&full)?;
    let data = cx.new_record(&[record, full_str.into()]);
    let remove = cx.new_builtin_closure(disposable_remove_async, "remove", 0, data);
    let dispose =
        cx.new_builtin_closure(disposable_async_dispose, "[Symbol.asyncDispose]", 0, remove);
    let obj = cx.new_object_with_proto(Local::null());
    cx.create_data_property_or_throw(obj, "path", dir)?;
    cx.create_data_property_or_throw(obj, "remove", remove)?;
    let sym = cx.well_known_symbol(WellKnownSymbol::ASYNC_DISPOSE);
    cx.create_data_property_or_throw(obj, sym, dispose)?;
    Ok(obj.into())
}

fn disposable_remove_async<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [record, full_str] = slots(cx, data, 0)?;
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let full = cx.to_rust_string(full_str)?;
    let path = AsyncPath::capture(cx, full.into())?;
    schedule_op_extra(
        cx,
        record,
        promise.into(),
        args.callee().into(),
        this,
        &[full_str],
        PendingOp::Rimraf(Box::new(RimrafOp {
            mode: Mode::Promise,
            path,
            opts: RmOptions {
                recursive: true,
                force: true,
                retry_delay: 100,
                max_retries: 0,
            },
            tries: 0,
            stage: RimrafStage::BeginRemoval,
            is_rmdir: false,
            follow_link: false,
            holds_slot: false,
        })),
    )?;
    Ok(promise.into())
}

fn disposable_async_dispose<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let remove = cx.closure_data(args.callee());
    cx.call(remove, Local::undefined(), &[])
}

// ---- `symlink`, `realpath`, `realpath.native` ----------------------------------------------------

/// `fs.symlinkSync(target, link, type)`.
pub(super) fn symlink_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let mut link_type = checks::validate_link_type(cx, record, args.get(2))?;
    let target_g = checks::given_path(cx, record, args.get(0), "target")?;
    let link_g = checks::given_path(cx, record, args.get(1), "path")?;
    let target_os = target_g.name(cx)?;
    let link_os = link_g.name(cx)?;
    if cfg!(windows) && link_type == LinkType::Auto {
        link_type = detect_windows_link_type(cx, &target_os, &link_os)?;
    }
    let flags = link_type.flags();
    let link_p = FsPath::light(cx, link_os.clone())?;
    let target_p = prepare_symlink_target(cx, &target_os, &link_os, flags)?;
    ops::exec_symlink(cx, &target_p, &link_p, flags)?;
    Ok(Local::undefined())
}

/// `fs.symlink(target, link, type, cb)`.
pub(super) fn symlink_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (link_type, cb) = if args.get(3).is_undefined() {
        let cb = args.get(2);
        checks::function(cx, record, cb, "cb")?;
        (LinkType::Auto, cb)
    } else {
        let lt = checks::validate_link_type(cx, record, args.get(2))?;
        (lt, args.get(3))
    };
    let target_g = checks::given_path(cx, record, args.get(0), "target")?;
    let link_g = checks::given_path(cx, record, args.get(1), "path")?;
    let target = AsyncPath::from_given(cx, target_g)?;
    let link = AsyncPath::from_given(cx, link_g)?;
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[],
        PendingOp::Symlink(Box::new(SymlinkOp {
            mode: Mode::Callback,
            target,
            link,
            link_type,
            two_step: false,
        })),
    )?;
    Ok(Local::undefined())
}

/// `fs.promises.symlink(target, link, type)`.
pub(super) fn symlink_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let promise = new_promise(cx);
    let started = (|| -> JsResult<()> {
        let link_type = checks::validate_link_type(cx, record, args.get(2))?;
        let target_g = checks::given_path(cx, record, args.get(0), "target")?;
        let link_g = checks::given_path(cx, record, args.get(1), "path")?;
        let target = AsyncPath::from_given(cx, target_g)?;
        let link = AsyncPath::from_given(cx, link_g)?;
        schedule_op_extra(
            cx,
            record,
            promise.into(),
            args.callee().into(),
            this,
            &[],
            PendingOp::Symlink(Box::new(SymlinkOp {
                mode: Mode::Promise,
                target,
                link,
                link_type,
                two_step: cfg!(windows) && link_type == LinkType::Auto,
            })),
        )
    })();
    match started {
        Ok(()) => Ok(promise.into()),
        Err(t) => reject_thrown(cx, promise, t),
    }
}

/// `fs.realpath(file, options, cb)`.
pub(super) fn realpath_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (opts_arg, cb) = if args.get(1).is_callable() {
        (Local::undefined(), args.get(1))
    } else {
        let cb = args.get(2);
        checks::function(cx, record, cb, "cb")?;
        (args.get(1), cb)
    };
    let options = checks::options(cx, record, opts_arg, Options::Empty)?;
    let mut raw = checks::realpath_argument(cx, record, args.get(0))?;
    // Node resolves string paths against cwd at call time on all systems.
    if let Some(s) = raw.to_str() {
        let resolved = realpath::resolve(cx, &[s.to_owned()])?;
        raw = resolved.into();
    }
    let path = AsyncPath::capture(cx, if raw.is_empty() { ".".into() } else { raw })?;
    let enc_or_opts = match options {
        Options::Given(o) => o.into(),
        Options::Named(s) => s,
        _ => Local::undefined(),
    };
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[enc_or_opts],
        PendingOp::Realpath {
            mode: Mode::Callback,
            path,
            native: false,
        },
    )?;
    Ok(Local::undefined())
}

/// `fs.realpath.native(file, options, cb)`.
pub(super) fn realpath_native_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let cb = if cx.to_boolean(args.get(2)) {
        args.get(2)
    } else {
        args.get(1)
    };
    checks::function(cx, record, cb, "cb")?;
    let options = checks::options(cx, record, args.get(1), Options::Empty)?;
    let encoding = options.get(cx, record, Name::Encoding)?;
    let given = checks::given_path(cx, record, args.get(0), "path")?;
    let path = AsyncPath::from_given(cx, given)?;
    schedule_op_extra(
        cx,
        record,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[encoding],
        PendingOp::Realpath {
            mode: Mode::Callback,
            path,
            native: true,
        },
    )?;
    Ok(Local::undefined())
}

/// `fs.promises.realpath(file, options)`.
pub(super) fn realpath_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let promise = new_promise(cx);
    let started = (|| -> JsResult<()> {
        let options = checks::options(cx, record, args.get(1), Options::Empty)?;
        let encoding = options.get(cx, record, Name::Encoding)?;
        let given = checks::given_path(cx, record, args.get(0), "path")?;
        let path = AsyncPath::from_given(cx, given)?;
        schedule_op_extra(
            cx,
            record,
            promise.into(),
            args.callee().into(),
            this,
            &[encoding],
            PendingOp::Realpath {
                mode: Mode::Promise,
                path,
                native: true,
            },
        )
    })();
    match started {
        Ok(()) => Ok(promise.into()),
        Err(t) => reject_thrown(cx, promise, t),
    }
}

// ---- Misc exports: `_toUnixTimestamp`, `F_OK`..`X_OK`, not-built stubs, `Utf8Stream` --------------

/// `fs._toUnixTimestamp(time, name = 'time')`.
pub(super) fn to_unix_timestamp_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let ts = checks::to_unix_timestamp_lazy(cx, record, args.get(0), args.get(1))?;
    Ok(Local::number(ts))
}

/// Deprecated `fs.F_OK` / `R_OK` / `W_OK` / `X_OK` getter.
pub(super) fn deprecated_const<'s, const WHICH: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    run_deprecated_const(cx, &args, WHICH)
}

#[inline(never)]
fn run_deprecated_const<'s>(cx: &mut Cx<'s>, args: &Args<'s>, which: u8) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (name, val) = match which {
        0 => ("F_OK", 0),
        1 => ("R_OK", 4),
        2 => ("W_OK", 2),
        _ => ("X_OK", 1),
    };
    checks::warn_deprecated_constant(cx, record, name)?;
    Ok(Local::int32(val))
}

#[inline(never)]
fn throw_not_built(cx: &mut Cx<'_>, name: &str) -> Throw {
    let mut msg = String::from("ep9_rt has no ");
    msg.push_str(name);
    msg.push_str(" of node:fs yet");
    cx.throw_error(ErrorKind::Error, &msg)
}

pub(super) fn not_built<'s, const WHICH: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    run_not_built(cx, WHICH)
}

#[inline(never)]
fn run_not_built<'s>(cx: &mut Cx<'s>, which: u8) -> JsResult<Local<'s>> {
    let name = match which {
        0 => "glob",
        1 => "globSync",
        2 => "openAsBlob",
        3 => "promises.glob",
        4 => "promises.watch",
        _ => "Utf8Stream",
    };
    Err(throw_not_built(cx, name))
}

/// `fs.watch(filename, options)`: validates arguments, then throws not-built.
pub(super) fn watch_stub<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let _ = checks::options(cx, record, args.get(1), Options::Empty)?;
    let _ = checks::given_path(cx, record, args.get(0), "path")?;
    Err(throw_not_built(cx, "watch"))
}

/// Lazy getter `fs.Utf8Stream`: builds the host class on first read.
pub(super) fn get_utf8_stream<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let [mut cls] = slots(cx, record, front::UTF8_STREAM)?;
    if cls.is_undefined() {
        let made = cx.new_host_class(utf8_stream_table, Local::undefined(), None)?;
        cls = made.into();
        front::put_slot(cx, record, front::UTF8_STREAM, cls);
    }
    Ok(cls)
}

fn utf8_stream_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(
            cx.throw_type_error("Class constructor Utf8Stream cannot be invoked without 'new'")
        );
    }
    Err(throw_not_built(cx, "Utf8Stream"))
}

fn utf8_stream_table(t: &mut ep9_vm::HostTable) {
    t.file("node:fs");
    t.class("Utf8Stream", 0, utf8_stream_ctor);
}

/// Helper for `fs.rs` / `front.rs` to attach `Symbol.for("nodejs.util.promisify.args")` and
/// `Symbol.for("nodejs.util.promisify.custom")`.
pub(super) fn attach_extra_properties<'s>(
    cx: &mut Cx<'s>,
    exports: Local<'s, JsObject>,
    record: Local<'s>,
) -> JsResult<()> {
    if let Some(rp) = cx.get(exports, "realpath")?.as_object() {
        let f = cx.new_builtin_closure(realpath_native_cb, "", 3, record);
        cx.create_data_property_or_throw(rp, "native", f)?;
    }
    if let Some(ex) = cx.get(exports, "exists")?.as_object() {
        let f = cx.new_builtin_closure(exists_promisify, "exists", 1, record);
        let name = cx.new_string("nodejs.util.promisify.custom")?;
        let key: Local<'s, ep9_vm::JsKey> = cx.symbol_for(name)?.into();
        let hidden = PropertyDescriptor::data(f.into(), false, false, false);
        cx.define_property_or_throw(ex, key, hidden)?;
    }
    let name = cx.new_string("nodejs.util.promisify.args")?;
    let args_key: Local<'s, ep9_vm::JsKey> = cx.symbol_for(name)?.into();
    for (fn_name, a, b) in [
        ("read", "bytesRead", "buffer"),
        ("readv", "bytesRead", "buffers"),
        ("write", "bytesWritten", "buffer"),
        ("writev", "bytesWritten", "buffer"),
    ] {
        let arr = cx.new_array();
        let sa = cx.new_string(a)?;
        let sb = cx.new_string(b)?;
        cx.create_data_property_index_or_throw(arr, 0, sa)?;
        cx.create_data_property_index_or_throw(arr, 1, sb)?;
        if let Some(f) = cx.get(exports, fn_name)?.as_object() {
            let hidden = PropertyDescriptor::data(arr.into(), false, false, false);
            cx.define_property_or_throw(f, args_key, hidden)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use crate::{Entry, EntryKind, RuntimeOptions, Stdio};

    /// Security guard: a replaced `fs.lstat` lying "not a directory" must never allow `fs.rm` or
    /// `fs.promises.rm` without `recursive: true` to delete a real directory.
    #[test]
    fn rm_with_lying_lstat_never_deletes_directory() {
        const CODE: &str = "
            const [fs, os, path] = ['fs', 'os', 'path'].map((n) => process.getBuiltinModule(n));
            const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-rm-guard-'));
            const keep = path.join(dir, 'keep');
            fs.mkdirSync(keep);
            fs.writeFileSync(path.join(keep, 'inside'), 'precious');
            const orig = fs.lstat;
            fs.lstat = (p, cb) => cb(null, { isDirectory: () => false });
            (async () => {
              const e1 = await new Promise((r) => fs.rm(keep, (e) => r(e)));
              const e2 = await fs.promises.rm(keep).then(() => null, (e) => e);
              fs.lstat = orig;
              console.log(e1?.code, e2?.code, fs.existsSync(path.join(keep, 'inside')));
              fs.rmSync(dir, { recursive: true, force: true });
            })();";
        let out = Arc::<Mutex<Vec<u8>>>::default();
        let options = RuntimeOptions {
            entry: Entry::Eval {
                code: CODE.into(),
                kind: EntryKind::Script,
            },
            stdio: Stdio::Capture(Arc::clone(&out)),
            ..RuntimeOptions::default()
        };
        let status = crate::run(options);
        let text = out
            .lock()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        assert_eq!(
            (status, text.as_str()),
            (0, "ERR_FS_EISDIR ERR_FS_EISDIR true\n")
        );
    }
}

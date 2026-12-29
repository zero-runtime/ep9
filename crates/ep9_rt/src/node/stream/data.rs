//! Shared state record, symbols, keys, read sites, bit flags and small call helpers for
//! `node:stream` (a port of Node.js v24.22.1 `lib/internal/streams/*`, MIT: `THIRD-PARTY-LICENSE`).
//!
//! All JS values needed across calls live in one [`StreamData`] record (`JsArray`), which is the
//! closure data of every host function of the module (H40 rule 4). No Rust borrow lives across a
//! call into JS (H40 rule 12).

use ep9_vm::{
    Args, Cx, ErrorKind, IntrinsicId, JsArray, JsKey, JsObject, JsResult, Local, ReadSite, Rest,
    Throw,
};

use crate::node::errors::{self, Code, Text, Word};
use crate::node::{buffer, event_target, get, process};

// ---- shared kState bits (lib/internal/streams/utils.js) ----------------------------------------

pub(super) const K_OBJECT_MODE: u32 = 1 << 0;
pub(super) const K_ERROR_EMITTED: u32 = 1 << 1;
pub(super) const K_AUTO_DESTROY: u32 = 1 << 2;
pub(super) const K_EMIT_CLOSE: u32 = 1 << 3;
pub(super) const K_DESTROYED: u32 = 1 << 4;
pub(super) const K_CLOSED: u32 = 1 << 5;
pub(super) const K_CLOSE_EMITTED: u32 = 1 << 6;
pub(super) const K_ERRORED: u32 = 1 << 7;
pub(super) const K_CONSTRUCTED: u32 = 1 << 8;

// ---- ReadableState kState bits (lib/internal/streams/readable.js) ------------------------------

pub(super) const R_ENDED: u32 = 1 << 9;
pub(super) const R_END_EMITTED: u32 = 1 << 10;
pub(super) const R_READING: u32 = 1 << 11;
pub(super) const R_SYNC: u32 = 1 << 12;
pub(super) const R_NEED_READABLE: u32 = 1 << 13;
pub(super) const R_EMITTED_READABLE: u32 = 1 << 14;
pub(super) const R_READABLE_LISTENING: u32 = 1 << 15;
pub(super) const R_RESUME_SCHEDULED: u32 = 1 << 16;
pub(super) const R_MULTI_AWAIT_DRAIN: u32 = 1 << 17;
pub(super) const R_READING_MORE: u32 = 1 << 18;
pub(super) const R_DATA_EMITTED: u32 = 1 << 19;
pub(super) const R_DEFAULT_UTF8_ENCODING: u32 = 1 << 20;
pub(super) const R_DECODER: u32 = 1 << 21;
pub(super) const R_ENCODING: u32 = 1 << 22;
pub(super) const R_HAS_FLOWING: u32 = 1 << 23;
pub(super) const R_FLOWING: u32 = 1 << 24;
pub(super) const R_HAS_PAUSED: u32 = 1 << 25;
pub(super) const R_PAUSED: u32 = 1 << 26;
pub(super) const R_DATA_LISTENING: u32 = 1 << 27;
pub(super) const R_END_SCHEDULED: u32 = 1 << 28;
pub(super) const R_EOF_READABLE_PENDING: u32 = 1 << 29;

// ---- WritableState kState bits (lib/internal/streams/writable.js) ------------------------------

pub(super) const W_SYNC: u32 = 1 << 9;
pub(super) const W_FINAL_CALLED: u32 = 1 << 10;
pub(super) const W_NEED_DRAIN: u32 = 1 << 11;
pub(super) const W_ENDING: u32 = 1 << 12;
pub(super) const W_FINISHED: u32 = 1 << 13;
pub(super) const W_DECODE_STRINGS: u32 = 1 << 14;
pub(super) const W_WRITING: u32 = 1 << 15;
pub(super) const W_BUFFER_PROCESSING: u32 = 1 << 16;
pub(super) const W_PREFINISHED: u32 = 1 << 17;
pub(super) const W_ALL_BUFFERS: u32 = 1 << 18;
pub(super) const W_ALL_NOOP: u32 = 1 << 19;
pub(super) const W_ON_FINISHED: u32 = 1 << 20;
pub(super) const W_HAS_WRITABLE: u32 = 1 << 21;
pub(super) const W_WRITABLE: u32 = 1 << 22;
pub(super) const W_CORKED: u32 = 1 << 23;
pub(super) const W_DEFAULT_UTF8_ENCODING: u32 = 1 << 24;
pub(super) const W_WRITE_CB: u32 = 1 << 25;
pub(super) const W_EXPECT_WRITE_CB: u32 = 1 << 26;
pub(super) const W_AFTER_WRITE_TICK_INFO: u32 = 1 << 27;
pub(super) const W_AFTER_WRITE_PENDING: u32 = 1 << 28;
pub(super) const W_BUFFERED: u32 = 1 << 29;
pub(super) const W_ENDED: u32 = 1 << 30;

// ep9 fast-file bits for process.stdout / process.stderr (lib/tty.js, lib/process.js).
pub(super) const W_FAST: u32 = 1 << 31;
pub(super) const W_FAST_READY: u32 = W_FAST | K_CONSTRUCTED | W_DEFAULT_UTF8_ENCODING;
pub(super) const W_FAST_MASK: u32 = W_FAST_READY
    | K_OBJECT_MODE
    | K_DESTROYED
    | K_ERRORED
    | W_ENDING
    | W_WRITING
    | W_CORKED
    | W_BUFFERED
    | W_NEED_DRAIN;

// ---- ReadSites (indices 6..=25; 0..=5 belong to node/events/) ----------------------------------

pub(super) static SITE_WRITABLE_STATE: ReadSite = ReadSite::new(6, "_writableState");
pub(super) static SITE_UNDER_WRITE: ReadSite = ReadSite::new(7, "_write");
pub(super) static SITE_UNDER_WRITEV: ReadSite = ReadSite::new(8, "_writev");
pub(super) static SITE_NEXT_TICK: ReadSite = ReadSite::new(9, "nextTick");
pub(super) static SITE_EMIT: ReadSite = ReadSite::new(10, "emit");
pub(super) static SITE_IS_ENCODING: ReadSite = ReadSite::new(11, "isEncoding");
pub(super) static SITE_BUFFER_FROM: ReadSite = ReadSite::new(12, "from");
pub(super) static SITE_IS_ABV: ReadSite = ReadSite::new(13, "_isArrayBufferView");
pub(super) static SITE_U8_TO_BUF: ReadSite = ReadSite::new(14, "_uint8ArrayToBuffer");
pub(super) static SITE_READABLE_STATE: ReadSite = ReadSite::new(15, "_readableState");
pub(super) static SITE_PROTOTYPE: ReadSite = ReadSite::new(16, "prototype");
pub(super) static SITE_UNDER_FINAL: ReadSite = ReadSite::new(17, "_final");
pub(super) static SITE_UNDER_DESTROY: ReadSite = ReadSite::new(18, "_destroy");
pub(super) static SITE_UNDER_CONSTRUCT: ReadSite = ReadSite::new(19, "_construct");
pub(super) static SITE_DESTROY: ReadSite = ReadSite::new(20, "destroy");
pub(super) static SITE_ARRAY_PUSH: ReadSite = ReadSite::new(21, "push");
pub(super) static SITE_UNDER_READ: ReadSite = ReadSite::new(22, "_read");
pub(super) static SITE_READ: ReadSite = ReadSite::new(23, "read");
pub(super) static SITE_RESUME: ReadSite = ReadSite::new(24, "resume");
pub(super) static SITE_PAUSE: ReadSite = ReadSite::new(25, "pause");

// ---- StreamData record layout ------------------------------------------------------------------

/// Indices into the module's closure-data record (`JsArray`).
#[derive(Clone, Copy, Debug)]
#[repr(u8)]
pub(super) enum StreamItem {
    // Symbols (unique)
    KState,
    KOnConstructed,
    KDestroy,
    KConstruct,
    KOnFinishedVal,
    KErroredVal,
    KDefaultEncodingVal,
    KWriteCbVal,
    KAfterWriteTickInfoVal,
    KBufferedVal,
    KFastFile,
    KDecoderVal,
    KEncodingVal,
    KShapeMode,
    KCapture,

    // Symbols (Symbol.for)
    KRejection,
    KIsDestroyed,
    KIsErrored,
    KIsReadable,
    KIsWritable,
    KIsDisturbed,
    KIsClosedPromise,
    KControllerErrorFunction,
    KCustomPromisify,

    // Interned keys (JsKey)
    KeyWritableState,
    KeyReadableState,
    KeyHighWaterMark,
    KeyLength,
    KeyCorked,
    KeyOnwrite,
    KeyWritelen,
    KeyBufferedIndex,
    KeyPendingcb,
    KeyBuffer,
    KeyBufferIndex,
    KeyPipes,
    KeyAwaitDrainWriters,
    KeyEvents,
    KeyUnderWrite,
    KeyUnderWritev,
    KeyUnderFinal,
    KeyUnderDestroy,
    KeyUnderConstruct,
    KeyEmit,
    KeyOn,
    KeyOnce,
    KeyRemoveListener,
    KeyListenerCount,
    KeyNextTick,
    KeyPrototype,
    KeyDestroy,
    KeyUncork,
    KeyCount,
    KeyCb,
    KeyStream,
    KeyState,
    KeyChunk,
    KeyEncoding,
    KeyCallback,
    KeyFile,
    KeyOwn,
    KeyTick,
    KeyWrite,
    KeyIsEncoding,
    KeyFrom,
    KeyIsArrayBufferView,
    KeyUint8ArrayToBuffer,
    KeyErrored,
    KeyDestroyed,
    KeyWritable,
    KeyReadable,
    KeyDefaultEncoding,
    KeyDecodeStrings,
    KeyPush,
    KeyWritecb,
    KeyBuffered,
    KeyEnded,
    KeyEndEmitted,
    KeyFinished,
    KeyAutoDestroy,
    KeyEmitClose,
    KeyClosed,
    KeyErrorEmitted,
    KeyReadableHwm,
    KeyWritableHwm,
    KeyObjectMode,
    KeyReadableObjectMode,
    KeyWritableObjectMode,
    KeyClose,
    KeyError,
    KeyPrefinish,
    KeyFinish,
    KeyDrain,
    KeyUtf8,
    KeyBufferStr,
    KeyEmptyStr,
    KeyUnderRead,
    KeyRead,
    KeyResume,
    KeyPause,
    KeyData,
    KeyEnd,
    KeyUnpipe,
    KeyPipe,
    KeyRemoveAllListeners,
    KeyHasUnpiped,
    KeyAllocUnsafe,
    KeySet,
    KeySlice,
    KeyUnshift,
    KeySplice,
    KeyAllowHalfOpen,
    KeyWritableEnded,
    KeyWritableNeedDrain,
    KeyReadableEnded,
    KeyFlowing,
    KeyDecoder,
    KeyNeedDrain,
    KeyConstruct,
    KeySignal,
    KeyMaxListeners,
    KeyCaptureRejections,
    KeyCall,
    KeyApply,

    // External modules, classes & intrinsics
    Keep,
    EventEmitter,
    AddAbortListener,
    BufferCtor,
    FastBuffer,
    Process,
    IsArrayBufferView,
    IsUint8Array,
    Uint8ArrayToBuffer,
    FnHasInstance,
    KEmptyObject,

    // Stream classes & functions
    StreamClass,
    WritableClass,
    WritableProto,
    WritableWriteFn,
    WritableStateClass,
    WritableStateProto,
    ReadableStateClass,
    ReadableStateProto,
    ReadableClass,
    ReadableProto,
    ReadableFromImpl,
    CreateAsyncIteratorFn,
    DuplexClass,
    DuplexProto,
    TransformClass,
    PassThroughClass,
    PipelineFn,
    PromisesObj,
    FastWritesObj,
    EosFn,
    UndestroyFn,

    // Shared host callbacks (no allocation per call)
    NopFn,
    AfterWriteFn,
    AfterWriteTickFn,
    AfterFastTickFn,
    OnwriteErrorFn,
    ErrorBufferFn,
    FinishFn,
    FinishMaybeNtFn,
    EmitErrorNtFn,
    EmitCloseNtFn,
    EmitErrorCloseNtFn,
    ConstructNtFn,
    EmitCloseLegacyFn,
    EmitErrorCloseLegacyFn,
    EmitReadableNtFn,
    MaybeReadMoreNtFn,
    UpdateReadableListeningNtFn,
    NReadingNtFn,
    ResumeNtFn,
    EndReadableNtFn,
    EndWritableNtFn,

    // Model templates & prototype-epoch caches
    WStateLike,
    WStateWarmLike,
    WStateFreeEpoch,
    RStateLike,
    RStateFreeEpoch,
    RInstReadLike,
    RInstBareLike,
    RInstFreeEpoch,
    WEventsLike,
    REventsLike,
    UnpipeInfoLike,
    TickInfoLike,
    FastTickLike,
    BufEntryLike,
    FastFileLike,

    // Mutable per-realm stream defaults
    DefaultHwmBytes,
    DefaultHwmObject,

    // Constant values for HostTable::item
    NullSlot,
}

pub(super) const STREAM_ITEMS: usize = StreamItem::NullSlot as usize + 1;

/// The record of the `node:stream` module whose host function is running.
#[derive(Clone, Copy)]
pub(super) struct StreamData<'s>(Local<'s, JsArray>);

impl<'s> StreamData<'s> {
    pub(super) fn create(cx: &mut Cx<'s>) -> StreamData<'s> {
        StreamData(cx.new_record(&[Local::undefined(); STREAM_ITEMS]))
    }

    #[inline(always)]
    pub(super) fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<StreamData<'s>> {
        StreamData::from_local(cx, cx.closure_data(args.callee()))
    }

    #[inline(always)]
    pub(super) fn from_local(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<StreamData<'s>> {
        match v.as_array() {
            Some(a) => Ok(StreamData(a)),
            None => Err(cx.throw_type_error("ep9_rt: a function of node:stream with no data")),
        }
    }

    #[inline(always)]
    pub(super) fn value(self) -> Local<'s> {
        self.0.into()
    }

    #[inline(always)]
    pub(super) fn array(self) -> Local<'s, JsArray> {
        self.0
    }

    #[inline(always)]
    pub(super) fn item(self, cx: &Cx<'s>, i: StreamItem) -> Local<'s> {
        cx.record_item(self.0, i as usize)
            .unwrap_or(Local::undefined())
    }

    #[inline(never)]
    pub(super) fn key(self, cx: &mut Cx<'s>, i: StreamItem) -> JsResult<Local<'s, JsKey>> {
        self.key_here(cx, i)
    }

    #[inline(always)]
    pub(super) fn key_here(self, cx: &mut Cx<'s>, i: StreamItem) -> JsResult<Local<'s, JsKey>> {
        match cx.as_key(self.item(cx, i)) {
            Some(k) => Ok(k),
            None => Err(cx.throw_type_error("ep9_rt: the record of node:stream has no such key")),
        }
    }

    #[inline(never)]
    pub(super) fn object(self, cx: &mut Cx<'s>, i: StreamItem) -> JsResult<Local<'s, JsObject>> {
        match self.item(cx, i).as_object() {
            Some(o) => Ok(o),
            None => Err(cx.throw_type_error("ep9_rt: the record of node:stream has no object")),
        }
    }

    pub(super) fn put(
        self,
        cx: &mut Cx<'s>,
        i: StreamItem,
        v: impl Into<Local<'s>>,
    ) -> JsResult<()> {
        set_slot(cx, self.0, i as u64, v)
    }
}

/// Writes `v` into slot `i` of an internal `new_record` `JsArray`, falling back to
/// `create_data_property_index_or_throw` when `Cx::set_human_fast_paths(false)` is active.
#[inline]
pub(super) fn set_slot<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    i: u64,
    v: impl Into<Local<'s>>,
) -> JsResult<()> {
    let v = v.into();
    if cx.set_dense_item(list, i, v) {
        return Ok(());
    }
    set_slot_slow(cx, list, i, v)
}

#[cold]
#[inline(never)]
fn set_slot_slow<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    i: u64,
    v: Local<'s>,
) -> JsResult<()> {
    cx.create_data_property_index_or_throw(list, i, v)
}

// ---- old-kind constructible host functions -----------------------------------------------------

/// `new f(...)` of a `function name() {}` method: creates `this` from `new.target`.
#[cold]
#[inline(never)]
pub(super) fn new_this<'s>(
    cx: &mut Cx<'s>,
    new_target: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    Ok(cx
        .ordinary_create_from_constructor(new_target, IntrinsicId::ObjectPrototype)?
        .into())
}

/// Shared thunk wrapper for cold constructible host functions (keeps `.text` small).
#[inline(never)]
pub(super) fn run_old<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
    body: fn(&mut Cx<'s>, StreamData<'s>, Local<'s>, Args<'s>) -> JsResult<Local<'s>>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let nt = new_target.as_object();
    let this = match nt {
        None => this,
        Some(target) => new_this(cx, target)?,
    };
    let r = body(cx, d, this, args)?;
    Ok(if nt.is_some() && !r.is_object() {
        this
    } else {
        r
    })
}

macro_rules! stream_old_members {
    ($($(#[$doc:meta])* $vis:vis $name:ident = $body:path;)*) => {$(
        $(#[$doc])*
        $vis fn $name<'s>(
            cx: &mut ep9_vm::Cx<'s>,
            this: ep9_vm::Local<'s>,
            args: ep9_vm::Args<'s>,
            new_target: ep9_vm::Local<'s>,
        ) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
            $crate::node::stream::data::run_old(cx, this, args, new_target, $body)
        }
    )*};
}
pub(super) use stream_old_members;

// ---- fast property reads & calls ---------------------------------------------------------------

#[inline(always)]
pub(super) fn read_site_or<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    site: &'static ReadSite,
    base: Local<'s>,
    key_item: StreamItem,
) -> JsResult<Local<'s>> {
    if let Some(v) = cx.read_site(site, base) {
        return Ok(v);
    }
    let key = d.key_here(cx, key_item)?;
    cx.read_prop(base, key)
}

/// Out-of-line [`read_site_or`] for cold paths (avoids expanding the inline cache at ~55 sites).
#[inline(never)]
pub(super) fn read_site_cold<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    site: &'static ReadSite,
    base: Local<'s>,
    key_item: StreamItem,
) -> JsResult<Local<'s>> {
    read_site_or(cx, d, site, base, key_item)
}

/// `list.push(item)` via `SITE_ARRAY_PUSH`, invoking any replaced, inherited, or own `push`.
#[inline(never)]
pub(super) fn array_push<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    list: Local<'s>,
    item: Local<'s>,
    what: &str,
) -> JsResult<()> {
    let f = read_site_cold(cx, d, &SITE_ARRAY_PUSH, list, StreamItem::KeyPush)?;
    call_method(cx, f, list, what, &[item])?;
    Ok(())
}

#[inline(never)]
pub(super) fn read_name<'s>(
    cx: &mut Cx<'s>,
    base: Local<'s>,
    name: &'static str,
) -> JsResult<Local<'s>> {
    cx.get_v(base, name)
}

#[inline(never)]
pub(super) fn read_key<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    base: Local<'s>,
    item: StreamItem,
) -> JsResult<Local<'s>> {
    let key = d.key_here(cx, item)?;
    cx.read_prop(base, key)
}

#[inline]
pub(super) fn truthy_key<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    base: Local<'s>,
    item: StreamItem,
) -> JsResult<bool> {
    let v = read_key(cx, d, base, item)?;
    Ok(cx.to_boolean(v))
}

#[inline]
pub(super) fn truthy_name<'s>(
    cx: &mut Cx<'s>,
    base: Local<'s>,
    name: &'static str,
) -> JsResult<bool> {
    let v = read_name(cx, base, name)?;
    Ok(cx.to_boolean(v))
}

#[inline]
pub(super) fn num_key<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    base: Local<'s>,
    item: StreamItem,
) -> JsResult<f64> {
    let v = read_key(cx, d, base, item)?;
    cx.to_number(v)
}

#[inline(never)]
pub(super) fn write_key<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    base: Local<'s>,
    item: StreamItem,
    v: Local<'s>,
) -> JsResult<()> {
    let key = d.key_here(cx, item)?;
    cx.write_prop(base, key, v)
}

/// `base[key](...args)`, throwing a TypeError naming `what` if not callable.
#[inline(never)]
pub(super) fn invoke_key<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    base: Local<'s>,
    item: StreamItem,
    what: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let key = d.key_here(cx, item)?;
    let f = match cx.kept_prop(base, key) {
        Some(f) => f,
        None => cx.read_prop(base, key)?,
    };
    call_method(cx, f, base, what, args)
}

#[inline(never)]
pub(super) fn invoke_name<'s>(
    cx: &mut Cx<'s>,
    base: Local<'s>,
    name: &'static str,
    what: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = cx.get_v(base, name)?;
    call_method(cx, f, base, what, args)
}

#[inline(always)]
pub(super) fn call_method<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    this: Local<'s>,
    what: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    if !f.is_callable() {
        return Err(not_a_function(cx, what));
    }
    cx.call(f, this, args)
}

#[cold]
#[inline(never)]
pub(super) fn not_a_function(cx: &mut Cx<'_>, what: &str) -> Throw {
    cx.throw_type_error(&format!("{what} is not a function"))
}

/// `stream.emit(event, ...args)` using `SITE_EMIT`.
#[inline(never)]
pub(super) fn emit<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = read_site_or(cx, d, &SITE_EMIT, stream, StreamItem::KeyEmit)?;
    call_method(cx, f, stream, "stream.emit", args)
}

/// `process.nextTick(fn, ...args)` using `SITE_NEXT_TICK`.
#[inline(never)]
pub(super) fn next_tick<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    f: Local<'s>,
    rest: &[Local<'s>],
) -> JsResult<()> {
    let proc = d.item(cx, StreamItem::Process);
    let nt = read_site_or(cx, d, &SITE_NEXT_TICK, proc, StreamItem::KeyNextTick)?;
    if !nt.is_callable() {
        return Err(not_a_function(cx, "process.nextTick"));
    }
    let mut buf = [Local::undefined(); 6];
    if let Some(slice) = buf.get_mut(..rest.len() + 1)
        && let Some((first, tail)) = slice.split_first_mut()
    {
        *first = f;
        tail.copy_from_slice(rest);
        cx.call(nt, proc, slice)?;
        return Ok(());
    }
    let mut b = cx.args_builder();
    b.push(cx, f)?;
    for &v in rest {
        b.push(cx, v)?;
    }
    cx.call_built(nt, proc, b)?;
    Ok(())
}

/// Reads `state[kState]` as a 32-bit bitmask (ToInt32, as JS bitwise ops do).
#[inline(never)]
pub(super) fn state_bits<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: Local<'s>,
) -> JsResult<u32> {
    let k_state = d.key_here(cx, StreamItem::KState)?;
    if let Some(v) = cx.field_at(state, k_state, 0)
        && let Some(n) = v.as_int32()
    {
        return Ok(n as u32);
    }
    state_bits_slow(cx, state, k_state)
}

#[cold]
#[inline(never)]
fn state_bits_slow<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s>,
    k_state: Local<'s, JsKey>,
) -> JsResult<u32> {
    let v = cx.read_prop(state, k_state)?;
    if let Some(n) = v.as_int32() {
        return Ok(n as u32);
    }
    Ok(cx.to_int32(v)? as u32)
}

/// Writes `state[kState] = bits as i32`.
#[inline(never)]
pub(super) fn set_state_bits<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: Local<'s>,
    bits: u32,
) -> JsResult<()> {
    let v = Local::int32(bits as i32);
    for item in [
        StreamItem::WStateWarmLike,
        StreamItem::WStateLike,
        StreamItem::RStateLike,
    ] {
        if let Some(like) = d.item(cx, item).as_object()
            && let Some(f) = cx.fields_like(state, like)
            && cx.set_field(&f, 0, v)
        {
            return Ok(());
        }
    }
    let k_state = d.key_here(cx, StreamItem::KState)?;
    cx.write_prop(state, k_state, v)
}

/// `state[kState] |= mask`.
#[inline(never)]
pub(super) fn or_state_bits<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: Local<'s>,
    mask: u32,
) -> JsResult<u32> {
    let bits = state_bits(cx, d, state)? | mask;
    set_state_bits(cx, d, state, bits)?;
    Ok(bits)
}

/// `state[kState] &= !mask`.
#[inline(never)]
pub(super) fn clear_state_bits<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    state: Local<'s>,
    mask: u32,
) -> JsResult<u32> {
    let bits = state_bits(cx, d, state)? & !mask;
    set_state_bits(cx, d, state, bits)?;
    Ok(bits)
}

/// `a + b` for stream numeric counters (`length`, `pendingcb`, `corked`).
#[inline(always)]
pub(super) fn add_i32<'s>(cx: &mut Cx<'s>, v: Local<'s>, delta: i32) -> JsResult<Local<'s>> {
    if let Some(n) = v.as_int32()
        && let Some(sum) = n.checked_add(delta)
    {
        return Ok(Local::int32(sum));
    }
    add_num_slow(cx, v, f64::from(delta))
}

#[cold]
#[inline(never)]
pub(super) fn add_num_slow<'s>(cx: &mut Cx<'s>, v: Local<'s>, delta: f64) -> JsResult<Local<'s>> {
    let n = cx.to_number(v)?;
    Ok(Local::number(n + delta))
}

/// `a + b` where both are JS values (for `state.length += len`).
#[inline(always)]
pub(super) fn add_vals<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<Local<'s>> {
    if let (Some(x), Some(y)) = (a.as_int32(), b.as_int32())
        && let Some(sum) = x.checked_add(y)
    {
        return Ok(Local::int32(sum));
    }
    if let (Some(x), Some(y)) = (a.as_number(), b.as_number()) {
        return Ok(Local::number(x + y));
    }
    add_vals_slow(cx, a, b)
}

#[cold]
#[inline(never)]
fn add_vals_slow<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<Local<'s>> {
    let x = cx.to_number(a)?;
    let y = cx.to_number(b)?;
    Ok(Local::number(x + y))
}

/// `a - b` where both are JS values (for `state.length -= state.writelen`).
#[inline(always)]
pub(super) fn sub_vals<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<Local<'s>> {
    if let (Some(x), Some(y)) = (a.as_int32(), b.as_int32())
        && let Some(diff) = x.checked_sub(y)
    {
        return Ok(Local::int32(diff));
    }
    if let (Some(x), Some(y)) = (a.as_number(), b.as_number()) {
        return Ok(Local::number(x - y));
    }
    sub_vals_slow(cx, a, b)
}

#[cold]
#[inline(never)]
fn sub_vals_slow<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<Local<'s>> {
    let x = cx.to_number(a)?;
    let y = cx.to_number(b)?;
    Ok(Local::number(x - y))
}

/// `v === 0`.
#[inline(always)]
pub(super) fn is_zero(v: Local<'_>) -> bool {
    v.as_int32() == Some(0) || v.as_number() == Some(0.0)
}

/// True if every field of `model` can be written onto a fresh object with no setter or read-only
/// property on its prototype chain (cached by `cx.prototype_changes()`, as in `node/fs/stats.rs`).
#[inline]
pub(super) fn is_template_free<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    epoch_item: StreamItem,
    model: Local<'s, JsObject>,
) -> bool {
    let seen = d.item(cx, epoch_item);
    let is_fresh = |now: u32| Local::number(f64::from(now)).is_same_bits(&seen);
    cx.prototype_changes().is_some_and(is_fresh) || check_template_free(cx, d, epoch_item, model)
}

#[inline(never)]
fn check_template_free<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    epoch_item: StreamItem,
    model: Local<'s, JsObject>,
) -> bool {
    let Ok(above) = cx.get_prototype_of(model) else {
        return false;
    };
    if let Some(above) = above.as_object() {
        let mut keys = (0..).map_while(|i| cx.field_key(model, i));
        if !keys.all(|key| cx.reads_undefined(above, key)) {
            return false;
        }
    }
    if let Some(now) = cx.prototype_changes() {
        let _ = d.put(cx, epoch_item, Local::number(f64::from(now)));
    }
    true
}

// ---- Buffer & view checks (respecting replaced public members) ---------------------------------

/// `Buffer.isEncoding(encoding)`, fast path when `Buffer.isEncoding` is the native host function.
#[inline(never)]
pub(super) fn buffer_is_encoding<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    encoding: Local<'s>,
) -> JsResult<bool> {
    let buf = d.item(cx, StreamItem::BufferCtor);
    let f = read_site_cold(cx, d, &SITE_IS_ENCODING, buf, StreamItem::KeyIsEncoding)?;
    if buffer::is_native_is_encoding(cx, f) {
        return Ok(buffer::name_enc(cx, encoding)?.is_some());
    }
    let r = call_method(cx, f, buf, "Buffer.isEncoding", &[encoding])?;
    Ok(cx.to_boolean(r))
}

/// `Buffer.from(chunk, encoding)`, respecting a replaced `Buffer.from`.
#[inline(never)]
pub(super) fn buffer_from<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    chunk: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<Local<'s>> {
    let buf = d.item(cx, StreamItem::BufferCtor);
    let f = read_site_cold(cx, d, &SITE_BUFFER_FROM, buf, StreamItem::KeyFrom)?;
    call_method(cx, f, buf, "Buffer.from", &[chunk, encoding])
}

/// `chunk instanceof Buffer` with fast `known_instance` check.
/// Returns `(is_buffer, js_may_have_run)`.
#[inline(always)]
pub(super) fn is_buffer_instance<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    chunk: Local<'s>,
) -> JsResult<(bool, bool)> {
    let buf = d.item(cx, StreamItem::BufferCtor);
    if let Some(known) = cx.known_instance(chunk, buf) {
        return Ok((known, false));
    }
    Ok((cx.instance_of(chunk, buf)?, true))
}

/// `Stream._isArrayBufferView(chunk)`, respecting a replaced `Stream._isArrayBufferView`.
#[inline(never)]
pub(super) fn is_abv<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, chunk: Local<'s>) -> JsResult<bool> {
    let stream_ctor = d.item(cx, StreamItem::StreamClass);
    let f = read_site_cold(
        cx,
        d,
        &SITE_IS_ABV,
        stream_ctor,
        StreamItem::KeyIsArrayBufferView,
    )?;
    if buffer::check::host_of(IntrinsicId::ArrayBuffer, "isView")
        .is_some_and(|host| cx.runs_host(f, host))
    {
        return Ok(process::is_view(cx, chunk));
    }
    let r = call_method(cx, f, stream_ctor, "Stream._isArrayBufferView", &[chunk])?;
    Ok(cx.to_boolean(r))
}

/// `Stream._uint8ArrayToBuffer(chunk)`, respecting a replaced `Stream._uint8ArrayToBuffer`.
#[inline(never)]
pub(super) fn u8_to_buffer<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    chunk: Local<'s>,
) -> JsResult<Local<'s>> {
    let stream_ctor = d.item(cx, StreamItem::StreamClass);
    let f = read_site_cold(
        cx,
        d,
        &SITE_U8_TO_BUF,
        stream_ctor,
        StreamItem::KeyUint8ArrayToBuffer,
    )?;
    let orig = d.item(cx, StreamItem::Uint8ArrayToBuffer);
    if f.is_same_bits(&orig) {
        return uint8_array_to_buffer_steps(cx, d, chunk);
    }
    call_method(cx, f, stream_ctor, "Stream._uint8ArrayToBuffer", &[chunk])
}

/// `new FastBuffer(chunk.buffer, chunk.byteOffset, chunk.byteLength)`.
pub(super) fn uint8_array_to_buffer_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    chunk: Local<'s>,
) -> JsResult<Local<'s>> {
    let buf = read_name(cx, chunk, "buffer")?;
    let offset = read_name(cx, chunk, "byteOffset")?;
    let len = read_name(cx, chunk, "byteLength")?;
    let fast = d.item(cx, StreamItem::FastBuffer);
    Ok(cx.construct(fast, &[buf, offset, len], fast)?.into())
}

// ---- errors (node/errors/) ---------------------------------------------------------------------

/// Constructs (does not throw) a coded stream error with optional `%s` argument.
#[cold]
#[inline(never)]
pub(super) fn make_code_error<'s>(
    cx: &mut Cx<'s>,
    code: Code,
    arg: Option<&str>,
) -> JsResult<Local<'s>> {
    let mut text = Text::new();
    match arg {
        Some(word) => {
            let (before, after) = code.text().split_once("%s").unwrap_or((code.text(), ""));
            text.push(before);
            text.push(word);
            text.push(after);
        }
        None => text.push(code.text()),
    }
    let msg = text.finish(cx)?;
    Ok(errors::new_error(cx, code, msg)?.into())
}

#[cold]
#[inline(never)]
pub(super) fn throw_code_error(cx: &mut Cx<'_>, code: Code, arg: Option<&str>) -> Throw {
    match arg {
        Some(word) => errors::throw_with(cx, code, &[word]),
        None => errors::throw_with(cx, code, &[]),
    }
}

/// Constructs (does not throw) `ERR_INVALID_ARG_TYPE`.
#[cold]
#[inline(never)]
pub(super) fn make_arg_type_error<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    name: &str,
    expected: &[&str],
    actual: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = d.object(cx, StreamItem::Keep)?;
    let rec = get(cx, k, event_target::ERRORS)?;
    let f = read_name(cx, rec, "invalidArgType")?;
    let name_s = cx.new_string(name)?;
    let list = cx.new_array();
    for (i, &w) in expected.iter().enumerate() {
        let s = cx.new_string(w)?;
        cx.create_data_property_index_or_throw(list, i as u64, s)?;
    }
    cx.call(f, Local::undefined(), &[name_s.into(), list.into(), actual])
}

#[cold]
#[inline(never)]
pub(super) fn throw_arg_type<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    expected: &[&str],
    actual: Local<'s>,
) -> Throw {
    let expected = expected
        .iter()
        .map(|&w| Word::from(w))
        .collect::<Vec<Word<'_>>>();
    errors::invalid_arg_type(cx, &name.into(), &expected, actual)
}

#[cold]
#[inline(never)]
pub(super) fn throw_arg_value<'s>(cx: &mut Cx<'s>, name: &str, actual: Local<'s>) -> Throw {
    errors::invalid_arg_value(cx, &name.into(), actual, &"is invalid".into())
}

#[cold]
#[inline(never)]
pub(super) fn new_abort_error<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    cause: Option<Local<'s>>,
) -> JsResult<Local<'s>> {
    let k = d.object(cx, StreamItem::Keep)?;
    let rec = get(cx, k, event_target::ERRORS)?;
    let class = read_name(cx, rec, "AbortError")?;
    match cause {
        None => Ok(cx.construct(class, &[], class)?.into()),
        Some(c) => {
            let opts = cx.new_object();
            cx.create_data_property_or_throw(opts, "cause", c)?;
            Ok(cx
                .construct(class, &[Local::undefined(), opts.into()], class)?
                .into())
        }
    }
}

/// `aggregateTwoErrors(innerError, outerError)` (lib/internal/errors.js).
pub(super) fn aggregate_two_errors<'s>(
    cx: &mut Cx<'s>,
    inner: Local<'s>,
    outer: Local<'s>,
) -> JsResult<Local<'s>> {
    if cx.to_boolean(inner) && cx.to_boolean(outer) && !cx.is_strictly_equal(inner, outer) {
        let errs = read_name(cx, outer, "errors")?;
        if cx.is_array_or_throw(errs)? {
            invoke_name(cx, errs, "push", "outerError.errors.push", &[inner])?;
            return Ok(outer);
        }
        let pair = cx.create_array_from_list(&[outer, inner])?;
        let msg = read_name(cx, outer, "message")?;
        let agg_ctor: Local<'s> = cx.intrinsic(IntrinsicId::AggregateError).into();
        let err = cx.construct(agg_ctor, &[pair.into(), msg], agg_ctor)?;
        let code = read_name(cx, outer, "code")?;
        cx.put(err, "code", code)?;
        return Ok(err.into());
    }
    Ok(if cx.to_boolean(inner) { inner } else { outer })
}

/// `once(callback)` (lib/internal/util.js): returns a function that invokes `callback` at most once.
pub(super) fn once_wrap<'s>(cx: &mut Cx<'s>, callback: Local<'s>) -> Local<'s> {
    let state = cx.new_record(&[Local::boolean(false), callback]);
    cx.new_builtin_closure(once_invoker, "", 0, state).into()
}

fn once_invoker<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(state) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    if cx.dense_element(state, 0).and_then(|v| v.as_bool()) == Some(true) {
        return Ok(Local::undefined());
    }
    set_slot(cx, state, 0, Local::boolean(true))?;
    let cb = cx.dense_element(state, 1).unwrap_or(Local::undefined());
    if !cb.is_callable() {
        return Err(cx.throw_error(ErrorKind::TypeError, "callback is not a function"));
    }
    cx.call_args(cb, this, args.rest(0))
}

/// Shared `nop` arrow function `() => {}`.
pub(super) fn nop_fn<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// `isString(v)` equal to `text`.
#[inline(always)]
pub(super) fn is_str_eq<'s>(cx: &mut Cx<'s>, v: Local<'s>, text: &str) -> JsResult<bool> {
    let Some(s) = v.as_string() else {
        return Ok(false);
    };
    if cx.string_len(s) != text.len() {
        return Ok(false);
    }
    Ok(cx.to_rust_string(s)? == text)
}

/// Creates a plain object with `new_template` and `new_object_from` for internal literal objects.
#[inline(always)]
pub(super) fn make_literal<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    template: StreamItem,
    values: &[Local<'s>],
) -> JsResult<Local<'s, JsObject>> {
    let like = d.object(cx, template)?;
    if let Some(o) = cx.new_object_from(like, values) {
        return Ok(o);
    }
    make_literal_slow(cx, like, values)
}

#[cold]
#[inline(never)]
fn make_literal_slow<'s>(
    cx: &mut Cx<'s>,
    like: Local<'s, JsObject>,
    values: &[Local<'s>],
) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    for (i, &v) in values.iter().enumerate() {
        if let Some(k) = cx.field_key(like, i) {
            cx.create_data_property_or_throw(o, k, v)?;
        }
    }
    Ok(o)
}

/// Host function `n.aggregateTwoErrors(inner, outer)` for remaining JS in `lib/stream.js`.
pub(super) fn host_aggregate_two_errors<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    aggregate_two_errors(cx, args.get(0), args.get(1))
}

/// Host function `n.once(cb)` for remaining JS in `lib/stream.js`.
pub(super) fn host_once<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(once_wrap(cx, args.get(0)))
}

/// `args.rest(start)` copied into a JS Array (for JS callbacks taking `...args`).
pub(super) fn rest_to_array<'s>(cx: &mut Cx<'s>, rest: Rest<'s>) -> JsResult<Local<'s, JsArray>> {
    let list = cx.new_array();
    for (i, v) in rest.iter().enumerate() {
        cx.create_data_property_index_or_throw(list, i as u64, v)?;
    }
    Ok(list)
}

//! `crypto.argon2` and `crypto.argon2Sync`: a port of `lib/internal/crypto/argon2.js` and
//! `src/crypto/crypto_argon2.cc` of node v24.22.1 (MIT) backed by `ep9_platform::argon2`.
//!
//! ```text
//!  argon2Sync(alg, params)
//!    ─► validate_and_extract (exact node getter & validation order)
//!    ─► Argon2::hash_into directly into Buffer (<= 4 KiB) or zeroized scratch
//!
//!  argon2(alg, params, callback)
//!    ─► validate_and_extract + validateFunction(callback) + CheckSizeInt32
//!    ─► copy inputs into SecretBytes (no SharedArrayBuffer race after return)
//!    ─► keep::store(op, [argon2_done, token, callback]) + lp.begin_op(op)
//!    ─► submit WorkItem to bounded lazy worker pool (UV_THREADPOOL_SIZE, default 4)
//!    ─► worker computes Argon2 ─► stores outcome ─► waker.post(Task::Completion)
//!    ─► POLL turn ─► argon2_done(token, callback) ─► callback(null, buf) or callback(err)
//! ```
//!
//! Pending entries live in a thread-local table keyed by `(token, Weak<Shared>)`. Dead
//! runtimes (e.g. a terminated `worker_threads` worker) are pruned automatically, and
//! `keep::call_early` during `process.exit()` passes a boolean instead of the callback,
//! which [`argon2_done`] treats as a no-op so pending callbacks do not fire during exit.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};

use ep9_platform::argon2::{
    self as platform_argon2, Algorithm, Argon2, Memory, TagLen, Version, clear_internal_memory,
    physical_memory_bytes,
};
use ep9_vm::{Args, Cx, ErrorKind, FlatStr, HostTable, JsResult, JsStr, Local};

use super::Item;
use super::calls;
use super::checks::{self, old_kind};
use super::data::Data;
use crate::keep;
use crate::loop_::{Task, Waker};
use crate::node::errors::validate;
use crate::node::{buffer, shared, throw_code};
use crate::state::Shared;
use crate::web::buffer_source;

pub(super) const FILE: &str = "node:internal/crypto/argon2";

const MAX_U32: u64 = 4_294_967_295;
const MAX_U32_F64: f64 = 4_294_967_295.0;
const MAX_PARALLELISM_F64: f64 = 16_777_215.0;
const MAX_INT32_LEN: u64 = i32::MAX as u64;
const INLINE_LIMIT: usize = 128;
const DIRECT_BUFFER_LIMIT: u32 = 4096;
const PARALLEL_MEMORY_THRESHOLD_KIB: u32 = 512;
const MAX_JS_SAFE_TOKEN: u64 = (1u64 << 53) - 1;
const MAX_QUEUE_BUDGET_BYTES: usize = 256 * 1024 * 1024;
const PENDING_OP_OVERHEAD: usize = size_of::<WorkItem>() + size_of::<PendingEntry>() + 128;

const BUFFER_LIKE_TYPES: [&str; 5] = ["string", "ArrayBuffer", "Buffer", "TypedArray", "DataView"];

/// The Argon2 exports of `node:crypto`, in node's property order.
pub(super) fn members(t: &mut HostTable) {
    t.file(FILE);
    t.method("argon2", 3, argon2).enumerable().constructs();
    t.method("argon2Sync", 2, argon2_sync)
        .enumerable()
        .constructs();
}

// ---- zeroizing byte buffers ----------------------------------------------------------------------

/// Owned byte buffer that securely wipes and frees its backing storage on drop while holding
/// an optional [`MemoryPermit`] against [`MemoryBudget`] until after the allocation is released.
struct SecretBytes {
    bytes: Vec<u8>,
    _permit: Option<MemoryPermit>,
}

impl SecretBytes {
    fn empty() -> SecretBytes {
        SecretBytes {
            bytes: Vec::new(),
            _permit: None,
        }
    }

    fn from_vec_with_permit(bytes: Vec<u8>, permit: Option<MemoryPermit>) -> SecretBytes {
        SecretBytes {
            bytes,
            _permit: permit,
        }
    }

    fn try_zeroed_total(budget: &Arc<MemoryBudget>, len: usize) -> Option<SecretBytes> {
        let permit = if len == 0 {
            None
        } else {
            Some(budget.try_acquire_total(len)?)
        };
        let mut bytes: Vec<u8> = Vec::new();
        bytes.try_reserve_exact(len).ok()?;
        bytes.resize(len, 0);
        Some(SecretBytes {
            bytes,
            _permit: permit,
        })
    }

    fn try_zeroed_queued(budget: &Arc<MemoryBudget>, len: usize) -> Option<SecretBytes> {
        let permit = if len == 0 {
            None
        } else {
            Some(budget.try_acquire_queued(len)?)
        };
        let mut bytes: Vec<u8> = Vec::new();
        bytes.try_reserve_exact(len).ok()?;
        bytes.resize(len, 0);
        Some(SecretBytes {
            bytes,
            _permit: permit,
        })
    }

    fn as_slice(&self) -> &[u8] {
        &self.bytes
    }

    fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}

impl Drop for SecretBytes {
    fn drop(&mut self) {
        clear_internal_memory(&mut self.bytes);
        self.bytes.clear();
        self.bytes.shrink_to_fit();
        // `_permit` drops after `Drop::drop` finishes, once the buffer has been wiped and freed.
    }
}

/// Stack-buffered input for `argon2Sync` (falls back to budget-tracked heap above
/// [`INLINE_LIMIT`]), wiping sensitive buffers and releasing any permit on drop.
struct SyncBytes {
    inline: [u8; INLINE_LIMIT],
    inline_len: usize,
    heap: Vec<u8>,
    on_heap: bool,
    sensitive: bool,
    _permit: Option<MemoryPermit>,
}

impl SyncBytes {
    fn empty(sensitive: bool) -> SyncBytes {
        SyncBytes {
            inline: [0u8; INLINE_LIMIT],
            inline_len: 0,
            heap: Vec::new(),
            on_heap: false,
            sensitive,
            _permit: None,
        }
    }

    fn from_vec(bytes: Vec<u8>, sensitive: bool, permit: Option<MemoryPermit>) -> SyncBytes {
        SyncBytes {
            inline: [0u8; INLINE_LIMIT],
            inline_len: 0,
            heap: bytes,
            on_heap: true,
            sensitive,
            _permit: permit,
        }
    }

    fn from_inline(src: &[u8], sensitive: bool) -> SyncBytes {
        let mut out = SyncBytes::empty(sensitive);
        if let Some(dst) = out.inline.get_mut(..src.len()) {
            dst.copy_from_slice(src);
            out.inline_len = src.len();
        }
        out
    }

    fn as_slice(&self) -> &[u8] {
        if self.on_heap {
            &self.heap
        } else {
            self.inline.get(..self.inline_len).unwrap_or_default()
        }
    }
}

impl Drop for SyncBytes {
    fn drop(&mut self) {
        if self.sensitive {
            if self.on_heap {
                clear_internal_memory(&mut self.heap);
            } else if let Some(used) = self.inline.get_mut(..self.inline_len) {
                clear_internal_memory(used);
            }
        }
        if self.on_heap {
            self.heap.clear();
            self.heap.shrink_to_fit();
        }
        // `_permit` drops after `Drop::drop` finishes, once `self.heap` is freed.
    }
}

// ---- parameter parsing & validation --------------------------------------------------------------

/// Exact UTF-8 encoded byte length of `text`, matching `Buffer.byteLength(str, 'utf8')`
/// without allocating native memory (unpaired UTF-16 surrogates encode as U+FFFD = 3 bytes).
fn utf8_byte_len(text: JsStr<'_>) -> usize {
    match text {
        JsStr::Latin1(bytes) if bytes.is_ascii() => bytes.len(),
        JsStr::Latin1(bytes) => bytes.iter().map(|&b| if b < 0x80 { 1 } else { 2 }).sum(),
        JsStr::Utf16(units) => {
            let mut total = 0usize;
            let mut i = 0usize;
            while let Some(&u) = units.get(i) {
                if u < 0x80 {
                    total += 1;
                    i += 1;
                } else if u < 0x800 {
                    total += 2;
                    i += 1;
                } else if (0xD800..=0xDBFF).contains(&u)
                    && let Some(&lo) = units.get(i + 1)
                    && (0xDC00..=0xDFFF).contains(&lo)
                {
                    total += 4;
                    i += 2;
                } else {
                    total += 3;
                    i += 1;
                }
            }
            total
        }
    }
}

/// Encode `text` into `dst` (caller must have already reserved `utf8_byte_len(text)` bytes).
fn encode_utf8_into(text: JsStr<'_>, dst: &mut Vec<u8>) {
    match text {
        JsStr::Latin1(bytes) if bytes.is_ascii() => dst.extend_from_slice(bytes),
        JsStr::Latin1(bytes) => {
            for &b in bytes {
                if b < 0x80 {
                    dst.push(b);
                } else {
                    dst.push(0xC0 | (b >> 6));
                    dst.push(0x80 | (b & 0x3F));
                }
            }
        }
        JsStr::Utf16(units) => {
            let mut buf = [0u8; 4];
            for ch in std::char::decode_utf16(units.iter().copied()) {
                let c = ch.unwrap_or(char::REPLACEMENT_CHARACTER);
                dst.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
}

/// Encode `text` into a fixed stack slice (`dst.len() >= utf8_byte_len(text)`), returning the
/// number of bytes written.
fn encode_utf8_into_slice(text: JsStr<'_>, dst: &mut [u8]) -> usize {
    match text {
        JsStr::Latin1(bytes) if bytes.is_ascii() => {
            let n = bytes.len();
            if let Some(out) = dst.get_mut(..n) {
                out.copy_from_slice(bytes);
                n
            } else {
                0
            }
        }
        JsStr::Latin1(bytes) => {
            let mut pos = 0usize;
            for &b in bytes {
                if b < 0x80 {
                    if let Some(slot) = dst.get_mut(pos) {
                        *slot = b;
                        pos += 1;
                    }
                } else if let Some(out) = dst.get_mut(pos..pos + 2) {
                    out.copy_from_slice(&[0xC0 | (b >> 6), 0x80 | (b & 0x3F)]);
                    pos += 2;
                }
            }
            pos
        }
        JsStr::Utf16(units) => {
            let mut pos = 0usize;
            let mut tmp = [0u8; 4];
            for ch in std::char::decode_utf16(units.iter().copied()) {
                let c = ch.unwrap_or(char::REPLACEMENT_CHARACTER);
                let enc = c.encode_utf8(&mut tmp).as_bytes();
                if let Some(out) = dst.get_mut(pos..pos + enc.len()) {
                    out.copy_from_slice(enc);
                    pos += enc.len();
                }
            }
            pos
        }
    }
}

/// A validated input before bytes are snapshotted or UTF-8 encoded.
///
/// Validation checks byte lengths without allocating native copies; encoding and copying happen
/// only after all parameter getters and callback checks finish and memory permits are acquired.
enum CheckedInput<'s> {
    Empty,
    String {
        flat: Local<'s, FlatStr>,
        utf8_len: usize,
    },
    Buffer(Local<'s>),
}

struct CheckedParams<'s> {
    algorithm: Algorithm,
    parallelism: u32,
    tag_length: u32,
    memory: u32,
    passes: u32,
    message: CheckedInput<'s>,
    nonce: CheckedInput<'s>,
    secret: CheckedInput<'s>,
    associated_data: CheckedInput<'s>,
}

fn parse_algorithm<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Algorithm> {
    let s = checks::string(cx, v, "algorithm")?;
    let flat = cx.flatten(s)?;
    let alg = match cx.json_units(flat) {
        JsStr::Latin1(b"argon2d") => Some(Algorithm::Argon2d),
        JsStr::Latin1(b"argon2i") => Some(Algorithm::Argon2i),
        JsStr::Latin1(b"argon2id") => Some(Algorithm::Argon2id),
        JsStr::Utf16(units) if units.len() == 7 || units.len() == 8 => {
            let mut ascii = [0u8; 8];
            let mut ok = true;
            for (dst, &unit) in ascii.iter_mut().zip(units.iter()) {
                if unit < 128 {
                    *dst = unit as u8;
                } else {
                    ok = false;
                    break;
                }
            }
            if ok {
                match ascii.get(..units.len()) {
                    Some(b"argon2d") => Some(Algorithm::Argon2d),
                    Some(b"argon2i") => Some(Algorithm::Argon2i),
                    Some(b"argon2id") => Some(Algorithm::Argon2id),
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    };
    match alg {
        Some(a) => Ok(a),
        None => Err(checks::invalid_arg_value(
            cx,
            "algorithm",
            v,
            Some("must be one of: 'argon2d', 'argon2i', 'argon2id'"),
        )),
    }
}

fn check_buffer_or_string<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: &str,
    len_name: &str,
    min_len: u64,
    range_text: &str,
) -> JsResult<CheckedInput<'s>> {
    if let Some(s) = v.as_string() {
        let flat = cx.flatten(s)?;
        let utf8_len = utf8_byte_len(cx.json_units(flat));
        let len = utf8_len as u64;
        if len < min_len || len > MAX_U32 {
            return Err(checks::out_of_range(
                cx,
                len_name,
                range_text,
                Local::number(len as f64),
            ));
        }
        return Ok(CheckedInput::String { flat, utf8_len });
    }

    let Some((_, _, byte_len)) = buffer_source(cx, v)? else {
        return Err(checks::invalid_arg_type(cx, name, &BUFFER_LIKE_TYPES, v));
    };
    if byte_len < min_len || byte_len > MAX_U32 {
        return Err(checks::out_of_range(
            cx,
            len_name,
            range_text,
            Local::number(byte_len as f64),
        ));
    }
    Ok(CheckedInput::Buffer(v))
}

/// Exact port of `check(algorithm, parameters)` in `lib/internal/crypto/argon2.js`.
fn check_params<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<CheckedParams<'s>> {
    let algorithm = parse_algorithm(cx, args.get(0))?;
    let params = checks::object(cx, args.get(1), "parameters")?;

    // Match node's destructuring getter order: parallelism, tagLength, memory, passes,
    // then message, nonce, numeric checks, secret, associatedData.
    let parallelism_v = calls::read(cx, params.into(), "parallelism")?;
    let tag_length_v = calls::read(cx, params.into(), "tagLength")?;
    let memory_v = calls::read(cx, params.into(), "memory")?;
    let passes_v = calls::read(cx, params.into(), "passes")?;

    let message_v = calls::read(cx, params.into(), "message")?;
    let message = check_buffer_or_string(
        cx,
        message_v,
        "parameters.message",
        "parameters.message.byteLength",
        0,
        ">= 0 && <= 4294967295",
    )?;

    let nonce_v = calls::read(cx, params.into(), "nonce")?;
    let nonce = check_buffer_or_string(
        cx,
        nonce_v,
        "parameters.nonce",
        "parameters.nonce.byteLength",
        8,
        ">= 8 && <= 4294967295",
    )?;

    let parallelism = validate::integer(
        cx,
        parallelism_v,
        "parameters.parallelism".into(),
        (1.0, MAX_PARALLELISM_F64),
    )? as u32;
    let tag_length = validate::integer(
        cx,
        tag_length_v,
        "parameters.tagLength".into(),
        (4.0, MAX_U32_F64),
    )? as u32;
    let memory = validate::integer(
        cx,
        memory_v,
        "parameters.memory".into(),
        (8.0 * f64::from(parallelism), MAX_U32_F64),
    )? as u32;
    let passes =
        validate::integer(cx, passes_v, "parameters.passes".into(), (1.0, MAX_U32_F64))? as u32;

    // Match node's `if (parameters.secret !== undefined) secret = getArrayBufferOrView(parameters.secret, ...)`
    // conditional second property read for both `secret` and `associatedData`.
    let secret = if calls::read(cx, params.into(), "secret")?.is_undefined() {
        CheckedInput::Empty
    } else {
        let secret_v = calls::read(cx, params.into(), "secret")?;
        check_buffer_or_string(
            cx,
            secret_v,
            "parameters.secret",
            "parameters.secret.byteLength",
            0,
            ">= 0 && <= 4294967295",
        )?
    };

    let associated_data = if calls::read(cx, params.into(), "associatedData")?.is_undefined() {
        CheckedInput::Empty
    } else {
        let ad_v = calls::read(cx, params.into(), "associatedData")?;
        check_buffer_or_string(
            cx,
            ad_v,
            "parameters.associatedData",
            "parameters.associatedData.byteLength",
            0,
            ">= 0 && <= 4294967295",
        )?
    };

    Ok(CheckedParams {
        algorithm,
        parallelism,
        tag_length,
        memory,
        passes,
        message,
        nonce,
        secret,
        associated_data,
    })
}

fn check_int32_len(cx: &mut Cx<'_>, len: u64, label: &str) -> JsResult<()> {
    if len > MAX_INT32_LEN {
        return Err(throw_code(
            cx,
            ErrorKind::RangeError,
            &format!("{label} is too large"),
            "ERR_OUT_OF_RANGE",
        ));
    }
    Ok(())
}

/// Snapshot a [`CheckedInput`] into stack-or-heap [`SyncBytes`], checking `i32::MAX` and
/// charging any heap allocation against `budget` before allocating.
fn read_sync_bytes<'s>(
    cx: &mut Cx<'s>,
    budget: &Arc<MemoryBudget>,
    input: &CheckedInput<'s>,
    label: &str,
    sensitive: bool,
) -> JsResult<SyncBytes> {
    match *input {
        CheckedInput::Empty => Ok(SyncBytes::empty(sensitive)),
        CheckedInput::String { flat, utf8_len } => {
            check_int32_len(cx, utf8_len as u64, label)?;
            if utf8_len == 0 {
                return Ok(SyncBytes::empty(sensitive));
            }
            if utf8_len <= INLINE_LIMIT {
                let mut out = SyncBytes::empty(sensitive);
                let written = encode_utf8_into_slice(cx.json_units(flat), &mut out.inline);
                out.inline_len = written;
                return Ok(out);
            }
            let permit = budget
                .try_acquire_total(utf8_len)
                .ok_or_else(|| calls::error(cx, "Memory allocation error"))?;
            let mut dst: Vec<u8> = Vec::new();
            if dst.try_reserve_exact(utf8_len).is_err() {
                return Err(calls::error(cx, "Memory allocation error"));
            }
            encode_utf8_into(cx.json_units(flat), &mut dst);
            Ok(SyncBytes::from_vec(dst, sensitive, Some(permit)))
        }
        CheckedInput::Buffer(v) => {
            let Some((buf, off, len)) = buffer_source(cx, v)? else {
                return Ok(SyncBytes::empty(sensitive));
            };
            check_int32_len(cx, len, label)?;
            if len == 0 {
                return Ok(SyncBytes::empty(sensitive));
            }
            let n =
                usize::try_from(len).map_err(|_| calls::error(cx, "Memory allocation error"))?;
            if !cx.is_shared_array_buffer(buf) && n <= INLINE_LIMIT {
                let mut out = SyncBytes::empty(sensitive);
                cx.fill_buffer_bytes(buf, off, len, |src| {
                    if let Some(dst) = out.inline.get_mut(..src.len()) {
                        dst.copy_from_slice(src);
                        out.inline_len = src.len();
                    }
                })?;
                return Ok(out);
            }
            let permit = budget
                .try_acquire_total(n)
                .ok_or_else(|| calls::error(cx, "Memory allocation error"))?;
            let mut dst: Vec<u8> = Vec::new();
            if dst.try_reserve_exact(n).is_err() {
                return Err(calls::error(cx, "Memory allocation error"));
            }
            cx.read_buffer_bytes(buf, off, len, &mut dst)?;
            if dst.len() <= INLINE_LIMIT {
                let out = SyncBytes::from_inline(&dst, sensitive);
                if sensitive {
                    clear_internal_memory(&mut dst);
                }
                return Ok(out);
            }
            Ok(SyncBytes::from_vec(dst, sensitive, Some(permit)))
        }
    }
}

/// Snapshot a [`CheckedInput`] into owned [`SecretBytes`] for background worker execution,
/// reserving its bytes against `budget` before encoding or copying into the async queue.
fn read_async_bytes<'s>(
    cx: &mut Cx<'s>,
    budget: &Arc<MemoryBudget>,
    input: &CheckedInput<'s>,
    label: &str,
) -> JsResult<SecretBytes> {
    match *input {
        CheckedInput::Empty => Ok(SecretBytes::empty()),
        CheckedInput::String { flat, utf8_len } => {
            check_int32_len(cx, utf8_len as u64, label)?;
            if utf8_len == 0 {
                return Ok(SecretBytes::empty());
            }
            let permit = budget
                .try_acquire_queued(utf8_len)
                .ok_or_else(|| calls::error(cx, "Memory allocation error"))?;
            let mut dst: Vec<u8> = Vec::new();
            if dst.try_reserve_exact(utf8_len).is_err() {
                return Err(calls::error(cx, "Memory allocation error"));
            }
            encode_utf8_into(cx.json_units(flat), &mut dst);
            Ok(SecretBytes::from_vec_with_permit(dst, Some(permit)))
        }
        CheckedInput::Buffer(v) => {
            let Some((buf, off, len)) = buffer_source(cx, v)? else {
                return Ok(SecretBytes::empty());
            };
            check_int32_len(cx, len, label)?;
            if len == 0 {
                return Ok(SecretBytes::empty());
            }
            let n =
                usize::try_from(len).map_err(|_| calls::error(cx, "Memory allocation error"))?;
            let permit = budget
                .try_acquire_queued(n)
                .ok_or_else(|| calls::error(cx, "Memory allocation error"))?;
            let mut dst: Vec<u8> = Vec::new();
            if dst.try_reserve_exact(n).is_err() {
                return Err(calls::error(cx, "Memory allocation error"));
            }
            cx.read_buffer_bytes(buf, off, len, &mut dst)?;
            Ok(SecretBytes::from_vec_with_permit(dst, Some(permit)))
        }
    }
}

fn hardware_threads() -> u32 {
    static HW: OnceLock<u32> = OnceLock::new();
    *HW.get_or_init(|| {
        std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .clamp(1, 32) as u32
    })
}

fn build_argon2(
    cx: &mut Cx<'_>,
    algorithm: Algorithm,
    memory: u32,
    passes: u32,
    parallelism: u32,
    tag_length: u32,
) -> JsResult<Argon2> {
    let threads = if parallelism > 1 && memory >= PARALLEL_MEMORY_THRESHOLD_KIB {
        parallelism.min(hardware_threads())
    } else {
        1
    };
    let cfg = platform_argon2::Params::builder()
        .memory(Memory::kib(u64::from(memory)))
        .passes(passes)
        .lanes(parallelism)
        .threads(threads)
        .tag_len(TagLen::bytes(u64::from(tag_length)))
        .build()
        .map_err(|e| calls::error(cx, e.message()))?;
    Ok(Argon2::new(algorithm, Version::V0x13, cfg))
}

// ---- aggregate native memory budget --------------------------------------------------------------

/// Process-wide admission budget for concurrent Argon2 native allocations.
///
/// Tracks two coupled caps:
/// - `total_limit` (75% of detected physical/cgroup RAM): covers every live Argon2 arena,
///   queued input buffer, per-item queue overhead, and completed unclaimed output tag.
/// - `queue_limit` (`min(256 MiB, total_limit / 4)`): caps queued inputs, queue overhead, and
///   completed unclaimed tags so async bursts cannot exhaust RAM or starve active arenas.
struct MemoryBudget {
    total_limit: usize,
    total_in_flight: AtomicUsize,
    queue_limit: usize,
    queue_in_flight: AtomicUsize,
}

#[derive(Clone, Copy)]
enum PermitKind {
    Total,
    Queued,
}

fn try_reserve_counter(counter: &AtomicUsize, limit: usize, bytes: usize) -> bool {
    if bytes == 0 {
        return true;
    }
    if bytes > limit {
        return false;
    }
    let mut cur = counter.load(Ordering::Acquire);
    loop {
        let Some(next) = cur.checked_add(bytes) else {
            return false;
        };
        if next > limit {
            return false;
        }
        match counter.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(actual) => cur = actual,
        }
    }
}

impl MemoryBudget {
    fn new(total_limit: usize) -> MemoryBudget {
        let queue_limit = (total_limit / 4)
            .min(MAX_QUEUE_BUDGET_BYTES)
            .max(total_limit.min(1));
        MemoryBudget::with_queue_limit(total_limit, queue_limit)
    }

    fn with_queue_limit(total_limit: usize, queue_limit: usize) -> MemoryBudget {
        MemoryBudget {
            total_limit,
            total_in_flight: AtomicUsize::new(0),
            queue_limit: queue_limit.min(total_limit),
            queue_in_flight: AtomicUsize::new(0),
        }
    }

    fn try_acquire_total(self: &Arc<Self>, bytes: usize) -> Option<MemoryPermit> {
        if !try_reserve_counter(&self.total_in_flight, self.total_limit, bytes) {
            return None;
        }
        Some(MemoryPermit {
            budget: Arc::clone(self),
            bytes,
            kind: PermitKind::Total,
        })
    }

    fn try_acquire_queued(self: &Arc<Self>, bytes: usize) -> Option<MemoryPermit> {
        if !try_reserve_counter(&self.queue_in_flight, self.queue_limit, bytes) {
            return None;
        }
        if !try_reserve_counter(&self.total_in_flight, self.total_limit, bytes) {
            self.queue_in_flight.fetch_sub(bytes, Ordering::AcqRel);
            return None;
        }
        Some(MemoryPermit {
            budget: Arc::clone(self),
            bytes,
            kind: PermitKind::Queued,
        })
    }
}

struct MemoryPermit {
    budget: Arc<MemoryBudget>,
    bytes: usize,
    kind: PermitKind,
}

impl Drop for MemoryPermit {
    fn drop(&mut self) {
        if self.bytes == 0 {
            return;
        }
        self.budget
            .total_in_flight
            .fetch_sub(self.bytes, Ordering::AcqRel);
        if matches!(self.kind, PermitKind::Queued) {
            self.budget
                .queue_in_flight
                .fetch_sub(self.bytes, Ordering::AcqRel);
        }
    }
}

static MEMORY_BUDGET: OnceLock<Arc<MemoryBudget>> = OnceLock::new();

fn memory_budget() -> &'static Arc<MemoryBudget> {
    MEMORY_BUDGET.get_or_init(|| {
        let limit = physical_memory_bytes().map_or(usize::MAX / 2, |phys| phys - phys / 4);
        Arc::new(MemoryBudget::new(limit))
    })
}

fn arena_native_bytes(argon2: &Argon2) -> Option<usize> {
    usize::try_from(argon2.params().memory_blocks())
        .ok()?
        .checked_mul(1024)
}

// ---- crypto.argon2Sync ---------------------------------------------------------------------------

/// `crypto.argon2Sync(algorithm, parameters)`.
fn argon2_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // Match JS `[[Construct]]` ordering: resolve `newTarget.prototype` before parameter getters.
    let _constructed = old_kind(cx, nt, Local::undefined())?;
    let data = Data::of(cx, &args)?;
    let k = data.object(cx, Item::Keep)?;
    let checked = check_params(cx, &args)?;

    let budget = memory_budget();
    prune_dead_pending();
    let pass = read_sync_bytes(cx, budget, &checked.message, "pass", true)?;
    let salt = read_sync_bytes(cx, budget, &checked.nonce, "salt", false)?;
    let secret = read_sync_bytes(cx, budget, &checked.secret, "secret", true)?;
    let ad = read_sync_bytes(cx, budget, &checked.associated_data, "ad", false)?;

    let tag_len = usize::try_from(checked.tag_length)
        .map_err(|_| calls::error(cx, "Memory allocation error"))?;
    let argon2 = build_argon2(
        cx,
        checked.algorithm,
        checked.memory,
        checked.passes,
        checked.parallelism,
        checked.tag_length,
    )?;

    let arena_bytes =
        arena_native_bytes(&argon2).ok_or_else(|| calls::error(cx, "Memory allocation error"))?;

    let buf = if checked.tag_length <= DIRECT_BUFFER_LIMIT {
        let total_bytes = arena_bytes
            .checked_add(tag_len)
            .ok_or_else(|| calls::error(cx, "Memory allocation error"))?;
        let _permit = budget
            .try_acquire_total(total_bytes)
            .ok_or_else(|| calls::error(cx, "Memory allocation error"))?;
        let made = buffer::filled_buffer(cx, k, u64::from(checked.tag_length), |out| {
            argon2
                .hash_into_with_ad(
                    pass.as_slice(),
                    salt.as_slice(),
                    secret.as_slice(),
                    ad.as_slice(),
                    out,
                )
                .map(|()| out.len())
        })?;
        match made {
            Ok(buf) => buf,
            Err(e) => return Err(calls::error(cx, e.message())),
        }
    } else {
        let arena_permit = budget
            .try_acquire_total(arena_bytes)
            .ok_or_else(|| calls::error(cx, "Memory allocation error"))?;
        let mut out = SecretBytes::try_zeroed_total(budget, tag_len)
            .ok_or_else(|| calls::error(cx, "Memory allocation error"))?;
        let hashed = argon2.hash_into_with_ad(
            pass.as_slice(),
            salt.as_slice(),
            secret.as_slice(),
            ad.as_slice(),
            out.as_mut_slice(),
        );
        drop(arena_permit);
        if let Err(e) = hashed {
            return Err(calls::error(cx, e.message()));
        }
        buffer::new_buffer(cx, k, out.as_slice())?
    };

    Ok(buf)
}

// ---- background thread pool & pending table for crypto.argon2 ------------------------------------

type Argon2Outcome = Result<SecretBytes, &'static str>;
type OutcomeSlot = Arc<Mutex<Option<Argon2Outcome>>>;

struct WorkItem {
    argon2: Argon2,
    tag_length: usize,
    budget: Arc<MemoryBudget>,
    pass: SecretBytes,
    salt: SecretBytes,
    secret: SecretBytes,
    ad: SecretBytes,
    outcome: OutcomeSlot,
    cancelled: Arc<AtomicBool>,
    waker: Waker,
    op_id: u32,
}

fn complete_slot(
    outcome: &OutcomeSlot,
    cancelled: &AtomicBool,
    waker: &Waker,
    op_id: u32,
    res: Argon2Outcome,
) {
    if cancelled.load(Ordering::Acquire) {
        return;
    }
    {
        let mut slot = outcome.lock().unwrap_or_else(PoisonError::into_inner);
        if cancelled.load(Ordering::Acquire) {
            return;
        }
        *slot = Some(res);
    }
    waker.post(Task::Completion {
        op: op_id,
        result: Ok(0),
    });
}

impl WorkItem {
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn fail(self, msg: &'static str) {
        let WorkItem {
            pass,
            salt,
            secret,
            ad,
            outcome,
            cancelled,
            waker,
            op_id,
            ..
        } = self;
        drop(pass);
        drop(salt);
        drop(secret);
        drop(ad);
        complete_slot(&outcome, &cancelled, &waker, op_id, Err(msg));
    }

    fn run(self) {
        if self.is_cancelled() {
            return;
        }
        let WorkItem {
            argon2,
            tag_length,
            budget,
            pass,
            salt,
            secret,
            ad,
            outcome,
            cancelled,
            waker,
            op_id,
        } = self;

        let res: Option<Argon2Outcome> = match arena_native_bytes(&argon2)
            .and_then(|arena_bytes| budget.try_acquire_total(arena_bytes))
        {
            None => Some(Err("Memory allocation error")),
            Some(arena_permit) => match SecretBytes::try_zeroed_queued(&budget, tag_length) {
                None => Some(Err("Memory allocation error")),
                Some(mut out) => {
                    let hashed = argon2.hash_into_with_ad_cancellable(
                        pass.as_slice(),
                        salt.as_slice(),
                        secret.as_slice(),
                        ad.as_slice(),
                        out.as_mut_slice(),
                        &cancelled,
                    );
                    drop(arena_permit);
                    match hashed {
                        Ok(true) => Some(Ok(out)),
                        Ok(false) => None,
                        Err(e) => Some(Err(e.message())),
                    }
                }
            },
        };

        // Release queued input permits immediately; `PendingEntry._op_permit` and any completed
        // output tag permit stay charged until POLL consumes the entry or teardown removes it.
        drop(pass);
        drop(salt);
        drop(secret);
        drop(ad);

        if let Some(res) = res {
            complete_slot(&outcome, &cancelled, &waker, op_id, res);
        }
    }
}

struct PoolState {
    queue: VecDeque<WorkItem>,
    spawned: usize,
    idle: usize,
}

struct Argon2Pool {
    state: Mutex<PoolState>,
    cv: Condvar,
    max_workers: usize,
}

static POOL: OnceLock<Argon2Pool> = OnceLock::new();

fn pool_size_from_env() -> usize {
    std::env::var("UV_THREADPOOL_SIZE")
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .map_or(4, |n| n.clamp(1, 128))
}

fn pool() -> &'static Argon2Pool {
    POOL.get_or_init(|| Argon2Pool::new(pool_size_from_env()))
}

fn purge_cancelled_if_init() {
    if let Some(p) = POOL.get() {
        p.purge_cancelled();
    }
}

fn worker_loop() {
    let p = pool();
    loop {
        let item = {
            let mut st = p.state.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if let Some(work) = st.queue.pop_front() {
                    if work.is_cancelled() {
                        drop(st);
                        drop(work);
                        st = p.state.lock().unwrap_or_else(PoisonError::into_inner);
                        continue;
                    }
                    break work;
                }
                st.idle += 1;
                st = p.cv.wait(st).unwrap_or_else(PoisonError::into_inner);
                st.idle = st.idle.saturating_sub(1);
            }
        };
        item.run();
    }
}

fn spawn_worker_thread() -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("ep9-argon2".to_owned())
        .spawn(worker_loop)
        .map(|_| ())
}

impl Argon2Pool {
    fn new(max_workers: usize) -> Argon2Pool {
        Argon2Pool {
            state: Mutex::new(PoolState {
                queue: VecDeque::new(),
                spawned: 0,
                idle: 0,
            }),
            cv: Condvar::new(),
            max_workers: max_workers.max(1),
        }
    }

    fn purge_cancelled(&self) {
        let mut dropped: Vec<WorkItem> = Vec::new();
        {
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let mut i = 0;
            while i < st.queue.len() {
                let is_dead = st.queue.get(i).is_some_and(WorkItem::is_cancelled);
                if is_dead {
                    if let Some(item) = st.queue.remove(i) {
                        dropped.push(item);
                    }
                } else {
                    i += 1;
                }
            }
        }
        drop(dropped);
    }

    fn submit(&self, item: WorkItem) {
        self.submit_with_spawn(item, spawn_worker_thread);
    }

    /// Enqueue `item`, spawning a worker if needed. If spawning fails and no worker threads
    /// exist, complete queued jobs asynchronously with an error rather than blocking the
    /// event loop with inline memory-hard hashing.
    fn submit_with_spawn(&self, item: WorkItem, spawn: fn() -> std::io::Result<()>) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.queue.push_back(item);
        let need_spawn = st.idle == 0 && st.spawned < self.max_workers;
        if need_spawn {
            st.spawned += 1;
        }
        drop(st);

        if need_spawn && spawn().is_err() {
            let mut failed: Vec<WorkItem> = Vec::new();
            {
                let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                st.spawned = st.spawned.saturating_sub(1);
                if st.spawned == 0 {
                    while let Some(work) = st.queue.pop_front() {
                        failed.push(work);
                    }
                }
            }
            if !failed.is_empty() {
                for work in failed {
                    work.fail("Argon2 worker thread creation failed");
                }
                return;
            }
        }
        self.cv.notify_one();
    }
}

struct PendingEntry {
    token: u64,
    owner: Weak<Shared>,
    outcome: OutcomeSlot,
    cancelled: Arc<AtomicBool>,
    _op_permit: MemoryPermit,
}

struct PendingTable {
    entries: Vec<PendingEntry>,
}

impl PendingTable {
    const fn new() -> PendingTable {
        PendingTable {
            entries: Vec::new(),
        }
    }

    fn prune_dead(&mut self) {
        let mut pruned = false;
        self.entries.retain(|e| {
            if e.owner.strong_count() > 0 {
                true
            } else {
                e.cancelled.store(true, Ordering::Release);
                let _ = e
                    .outcome
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                pruned = true;
                false
            }
        });
        if pruned {
            purge_cancelled_if_init();
        }
    }
}

impl Drop for PendingTable {
    fn drop(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        for entry in self.entries.drain(..) {
            entry.cancelled.store(true, Ordering::Release);
            let _ = entry
                .outcome
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
        }
        purge_cancelled_if_init();
    }
}

thread_local! {
    static NEXT_TOKEN: Cell<u64> = const { Cell::new(1) };
    static PENDING: RefCell<PendingTable> = const { RefCell::new(PendingTable::new()) };
}

fn next_token() -> u64 {
    NEXT_TOKEN.with(|cell| {
        let t = cell.get();
        let next = if t >= MAX_JS_SAFE_TOKEN { 1 } else { t + 1 };
        cell.set(next);
        t
    })
}

fn prune_dead_pending() {
    PENDING.with(|cell| {
        cell.borrow_mut().prune_dead();
    });
}

fn insert_pending(
    token: u64,
    owner: &Rc<Shared>,
    outcome: OutcomeSlot,
    cancelled: Arc<AtomicBool>,
    op_permit: MemoryPermit,
) {
    PENDING.with(|cell| {
        let mut table = cell.borrow_mut();
        table.prune_dead();
        table.entries.push(PendingEntry {
            token,
            owner: Rc::downgrade(owner),
            outcome,
            cancelled,
            _op_permit: op_permit,
        });
    });
}

/// Remove and return the completed outcome for `(token, owner)`. Returns `None` if no matching
/// entry exists or if its background job has not completed yet.
fn take_completed(token: u64, owner: &Rc<Shared>) -> Option<Argon2Outcome> {
    let weak_owner = Rc::downgrade(owner);
    PENDING.with(|cell| {
        let mut table = cell.borrow_mut();
        table.prune_dead();
        let pos = table
            .entries
            .iter()
            .position(|e| e.token == token && e.owner.ptr_eq(&weak_owner))?;
        let ready = table.entries.get(pos).and_then(|e| {
            e.outcome
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        });
        if ready.is_some() {
            table.entries.swap_remove(pos);
        }
        ready
    })
}

// ---- crypto.argon2 -------------------------------------------------------------------------------

/// Cached completion host function `argon2_done(token, callback)`.
fn done_fn<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s>> {
    let cached = data.item(cx, Item::Argon2Done);
    if !cached.is_undefined() {
        return Ok(cached);
    }
    let f = calls::closure(cx, argon2_done, "", 2, data.value());
    data.put(cx, Item::Argon2Done, f)?;
    Ok(f)
}

/// `crypto.argon2(algorithm, parameters, callback)`.
fn argon2<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // Match JS `[[Construct]]` ordering: resolve `newTarget.prototype` before parameter getters
    // or submitting background work.
    let constructed = old_kind(cx, nt, Local::undefined())?;
    let data = Data::of(cx, &args)?;
    let k = data.object(cx, Item::Keep)?;
    let checked = check_params(cx, &args)?;
    let callback = args.get(2);
    checks::function(cx, callback, "callback")?;

    let budget = memory_budget();
    prune_dead_pending();
    let pass = read_async_bytes(cx, budget, &checked.message, "pass")?;
    let salt = read_async_bytes(cx, budget, &checked.nonce, "salt")?;
    let secret = read_async_bytes(cx, budget, &checked.secret, "secret")?;
    let ad = read_async_bytes(cx, budget, &checked.associated_data, "ad")?;
    let op_permit = budget
        .try_acquire_queued(PENDING_OP_OVERHEAD)
        .ok_or_else(|| calls::error(cx, "Memory allocation error"))?;

    let tag_length = usize::try_from(checked.tag_length)
        .map_err(|_| calls::error(cx, "Memory allocation error"))?;
    let argon2 = build_argon2(
        cx,
        checked.algorithm,
        checked.memory,
        checked.passes,
        checked.parallelism,
        checked.tag_length,
    )?;

    let rt = shared(cx)?;
    let op_id = rt.lp.next_id();
    let token = next_token();
    let done = done_fn(cx, data)?;
    let entry = cx.new_record(&[done, Local::number(token as f64), callback]);
    keep::store(cx, k, op_id, "ARGON2REQUEST", entry)?;

    let outcome: OutcomeSlot = Arc::new(Mutex::new(None));
    let cancelled = Arc::new(AtomicBool::new(false));
    insert_pending(
        token,
        &rt,
        Arc::clone(&outcome),
        Arc::clone(&cancelled),
        op_permit,
    );
    rt.lp.begin_op(op_id);
    let waker = rt.lp.waker();

    pool().submit(WorkItem {
        argon2,
        tag_length,
        budget: Arc::clone(budget),
        pass,
        salt,
        secret,
        ad,
        outcome,
        cancelled,
        waker,
        op_id,
    });

    Ok(constructed)
}

/// Completion entry invoked from `keep::call` on POLL completion.
fn argon2_done<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // `keep::call_early` runs before `process.reallyExit` (which JS may intercept to continue
    // execution). Returning here without cancelling prevents pending callbacks from firing during
    // `process.on('exit')` while allowing intercepted exits to settle the operation cleanly.
    let callback = args.get(1);
    if !callback.is_callable() {
        return Ok(Local::undefined());
    }
    let Some(token_f) = args.get(0).as_number() else {
        return Ok(Local::undefined());
    };
    if !token_f.is_finite() || token_f < 1.0 || token_f > MAX_JS_SAFE_TOKEN as f64 {
        return Ok(Local::undefined());
    }
    let token = token_f as u64;
    let rt = shared(cx)?;
    // Drop the `PENDING` borrow before any JS allocation or callback invocation (H40 rule 12).
    let Some(outcome) = take_completed(token, &rt) else {
        return Ok(Local::undefined());
    };
    let data = Data::of(cx, &args)?;
    let k = data.object(cx, Item::Keep)?;

    match outcome {
        Ok(secret_bytes) => {
            let made = buffer::new_buffer(cx, k, secret_bytes.as_slice());
            drop(secret_bytes);
            match made {
                Ok(buf) => {
                    calls::call(cx, callback, Local::undefined(), &[Local::null(), buf])?;
                }
                Err(t) => {
                    let err = cx.catch_exception(t)?;
                    calls::call(cx, callback, Local::undefined(), &[err])?;
                }
            }
        }
        Err(msg) => {
            let t = calls::error(cx, msg);
            let err = cx.catch_exception(t)?;
            calls::call(cx, callback, Local::undefined(), &[err])?;
        }
    }
    Ok(Local::undefined())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
    use crate::runtime::Runtime;

    fn run_js_with_opts(code: &str, fast: bool, mut opts: RuntimeOptions) -> (u8, String) {
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        opts.entry = Entry::Eval {
            code: code.to_owned(),
            kind: EntryKind::Auto,
        };
        opts.stdio = Stdio::Capture(Arc::clone(&buf));
        opts.clock = ClockKind::Monotonic;
        let status = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                struct RestoreFastPaths(Runtime);
                impl Drop for RestoreFastPaths {
                    fn drop(&mut self) {
                        if std::thread::panicking() {
                            return;
                        }
                        let _ = self.0.isolate().with_cx(|cx| {
                            cx.set_human_fast_paths(true);
                            Ok(())
                        });
                    }
                }
                let mut rt = RestoreFastPaths(Runtime::new(opts).ok()?);
                let toggle: ep9_vm::HostFn = if fast {
                    |cx, _, _, _| {
                        cx.set_human_fast_paths(true);
                        Ok(ep9_vm::Local::undefined())
                    }
                } else {
                    |cx, _, _, _| {
                        cx.set_human_fast_paths(false);
                        Ok(ep9_vm::Local::undefined())
                    }
                };
                rt.0.isolate()
                    .register_host_function("__setFast", 0, toggle);
                Some(rt.0.run_main())
            })
            .ok()
            .and_then(|t| t.join().ok())
            .flatten()
            .unwrap_or(u8::MAX);
        let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        (status, out)
    }

    fn run_js(code: &str, fast: bool) -> (u8, String) {
        run_js_with_opts(code, fast, RuntimeOptions::default())
    }

    #[test]
    fn argon2_matches_with_human_fast_paths_off() {
        let code = r#"
globalThis.process; globalThis.Buffer;
const crypto = require('node:crypto');
__setFast();
const base = {
  message: Buffer.alloc(32, 0x01),
  nonce: Buffer.alloc(16, 0x02),
  secret: Buffer.alloc(8, 0x03),
  associatedData: Buffer.alloc(12, 0x04),
  parallelism: 4,
  tagLength: 32,
  memory: 32,
  passes: 3,
};
const syncHex = ['argon2d', 'argon2i', 'argon2id'].map((a) =>
  crypto.argon2Sync(a, base).toString('hex')
);
let pending = 3;
const asyncHex = new Array(3);
['argon2d', 'argon2i', 'argon2id'].forEach((a, i) => {
  crypto.argon2(a, base, (err, buf) => {
    if (err) throw err;
    asyncHex[i] = buf.toString('hex');
    if (--pending === 0) {
      print(JSON.stringify({ syncHex, asyncHex }));
    }
  });
});
"#;
        let (s_on, out_on) = run_js(code, true);
        let (s_off, out_off) = run_js(code, false);
        assert_eq!(s_on, 0, "fast=true failed: {out_on}");
        assert_eq!(s_off, 0, "fast=false failed: {out_off}");
        assert_eq!(out_on, out_off);
        assert!(
            out_on.contains("0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659")
        );
    }

    #[test]
    fn argon2_process_exit_does_not_fire_pending_callback() {
        let code = r#"
globalThis.process; globalThis.Buffer;
const crypto = require('node:crypto');
let fired = false;
crypto.argon2('argon2id', {
  message: 'password',
  nonce: 'saltsalt',
  parallelism: 1,
  tagLength: 32,
  memory: 16384,
  passes: 4,
}, () => { fired = true; });
process.on('exit', () => { print('fired=' + fired); });
process.exit(0);
"#;
        let (status, out) = run_js(code, true);
        assert_eq!(status, 0, "exit failed: {out}");
        assert_eq!(out.trim(), "fired=false");
    }

    #[test]
    fn argon2_worker_threads_concurrent_and_terminate() {
        let code = r#"
globalThis.process; globalThis.Buffer;
const { Worker } = require('node:worker_threads');
const crypto = require('node:crypto');
const expected = '0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659';

const workerScript = `
  const { parentPort } = require('node:worker_threads');
  const crypto = require('node:crypto');
  const p = {
    message: Buffer.alloc(32, 0x01),
    nonce: Buffer.alloc(16, 0x02),
    secret: Buffer.alloc(8, 0x03),
    associatedData: Buffer.alloc(12, 0x04),
    parallelism: 4,
    tagLength: 32,
    memory: 32,
    passes: 3,
  };
  const s = crypto.argon2Sync('argon2id', p).toString('hex');
  crypto.argon2('argon2id', p, (err, b) => {
    parentPort.postMessage({ err: err ? err.message : null, sync: s, async: b.toString('hex') });
  });
`;

const termScript = `
  const { parentPort } = require('node:worker_threads');
  const crypto = require('node:crypto');
  for (let i = 0; i < 8; i++) {
    crypto.argon2('argon2id', {
      message: 'pwd',
      nonce: 'saltsalt',
      parallelism: 1,
      tagLength: 32,
      memory: 16384,
      passes: 6,
    }, () => {});
  }
  parentPort.postMessage('started');
`;

const results = [];
let remaining = 4;
for (let i = 0; i < 4; i++) {
  const w = new Worker(workerScript, { eval: true });
  w.on('message', (m) => {
    results.push(m.err === null && m.sync === expected && m.async === expected);
    if (--remaining === 0) {
      const tw = new Worker(termScript, { eval: true });
      tw.on('message', () => {
        tw.terminate().then(() => {
          const after = crypto.argon2Sync('argon2id', {
            message: Buffer.alloc(32, 0x01),
            nonce: Buffer.alloc(16, 0x02),
            secret: Buffer.alloc(8, 0x03),
            associatedData: Buffer.alloc(12, 0x04),
            parallelism: 4,
            tagLength: 32,
            memory: 32,
            passes: 3,
          }).toString('hex');
          print(JSON.stringify({ ok: results.every(Boolean), count: results.length, after: after === expected }));
        });
      });
    }
  });
}
"#;
        let (status, out) = run_js(code, true);
        assert_eq!(status, 0, "worker_threads test failed: {out}");
        assert_eq!(out.trim(), r#"{"ok":true,"count":4,"after":true}"#);
    }

    #[test]
    fn memory_budget_enforces_per_call_and_aggregate_limits() {
        let b = Arc::new(super::MemoryBudget::with_queue_limit(1024, 512));
        assert!(b.try_acquire_total(1025).is_none());
        let p1 = b.try_acquire_total(600);
        assert!(p1.is_some());
        assert!(b.try_acquire_total(500).is_none());
        let p2 = b.try_acquire_total(424);
        assert!(p2.is_some());
        assert!(b.try_acquire_total(1).is_none());
        drop(p1);
        drop(p2);
        let p3 = b.try_acquire_total(1024);
        assert!(p3.is_some());
        drop(p3);
        assert_eq!(b.total_in_flight.load(super::Ordering::Acquire), 0);
        assert_eq!(b.queue_in_flight.load(super::Ordering::Acquire), 0);

        // Queued allocations count against both queue_limit and total_limit.
        assert!(b.try_acquire_queued(513).is_none());
        let q1 = b.try_acquire_queued(400);
        assert!(q1.is_some());
        assert!(b.try_acquire_queued(113).is_none());
        // Remaining 624 bytes of total_limit are still free for arenas.
        let a1 = b.try_acquire_total(624);
        assert!(a1.is_some());
        assert!(b.try_acquire_total(1).is_none());
        drop(a1);
        drop(q1);
        assert_eq!(b.total_in_flight.load(super::Ordering::Acquire), 0);
        assert_eq!(b.queue_in_flight.load(super::Ordering::Acquire), 0);
    }

    #[test]
    fn memory_budget_tracks_queued_inputs_and_completed_tags_until_freed() {
        use std::sync::atomic::AtomicBool;

        use crate::loop_::{ParkReactor, Reactor};

        let reactor = ParkReactor::new();
        let budget = Arc::new(super::MemoryBudget::with_queue_limit(256 * 1024, 4096));
        let cfg_res = super::platform_argon2::Params::builder()
            .memory(super::Memory::kib(64))
            .passes(1)
            .lanes(1)
            .tag_len(super::TagLen::bytes(64))
            .build();
        assert!(cfg_res.is_ok());
        let Ok(cfg) = cfg_res else {
            return;
        };

        let pass_permit = budget.try_acquire_queued(1024);
        let salt_permit = budget.try_acquire_queued(16);
        let op_permit = budget.try_acquire_queued(super::PENDING_OP_OVERHEAD);
        assert!(pass_permit.is_some() && salt_permit.is_some() && op_permit.is_some());
        let Some(op_permit) = op_permit else {
            return;
        };

        let queued_before = 1024 + 16 + super::PENDING_OP_OVERHEAD;
        assert_eq!(
            budget.queue_in_flight.load(super::Ordering::Acquire),
            queued_before
        );
        assert_eq!(
            budget.total_in_flight.load(super::Ordering::Acquire),
            queued_before
        );
        // Queue cap prevents further unbounded input queueing while items sit in flight.
        assert!(budget.try_acquire_queued(4096).is_none());

        let outcome: super::OutcomeSlot = Arc::new(Mutex::new(None));
        let item = super::WorkItem {
            argon2: super::Argon2::new(super::Algorithm::Argon2id, super::Version::V0x13, cfg),
            tag_length: 64,
            budget: Arc::clone(&budget),
            pass: super::SecretBytes::from_vec_with_permit(vec![0x42; 1024], pass_permit),
            salt: super::SecretBytes::from_vec_with_permit(vec![0x24; 16], salt_permit),
            secret: super::SecretBytes::empty(),
            ad: super::SecretBytes::empty(),
            outcome: Arc::clone(&outcome),
            cancelled: Arc::new(AtomicBool::new(false)),
            waker: reactor.waker(),
            op_id: 11,
        };
        item.run();

        // After run completes, inputs + arena are released, while the 64-byte completed tag
        // and the pending operation permit stay charged until POLL consumes the entry.
        assert_eq!(
            budget.queue_in_flight.load(super::Ordering::Acquire),
            64 + super::PENDING_OP_OVERHEAD
        );
        assert_eq!(
            budget.total_in_flight.load(super::Ordering::Acquire),
            64 + super::PENDING_OP_OVERHEAD
        );

        let taken = outcome
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        assert!(matches!(taken, Some(Ok(ref b)) if b.as_slice().len() == 64));
        drop(taken);
        drop(op_permit);
        assert_eq!(budget.queue_in_flight.load(super::Ordering::Acquire), 0);
        assert_eq!(budget.total_in_flight.load(super::Ordering::Acquire), 0);
    }

    #[test]
    fn failed_completions_remain_charged_until_poll_consumes_pending() {
        use std::sync::atomic::AtomicBool;

        use crate::loop_::{ParkReactor, Reactor};

        let reactor = ParkReactor::new();
        let cap = super::PENDING_OP_OVERHEAD * 2;
        // Arena needs 64 KiB (> total_limit = cap), so WorkItem::run fails admission fast.
        let budget = Arc::new(super::MemoryBudget::with_queue_limit(cap, cap));
        let cfg_res = super::platform_argon2::Params::builder()
            .memory(super::Memory::kib(64))
            .passes(1)
            .lanes(1)
            .tag_len(super::TagLen::bytes(32))
            .build();
        assert!(cfg_res.is_ok());
        let Ok(cfg) = cfg_res else {
            return;
        };

        let Some(p1) = budget.try_acquire_queued(super::PENDING_OP_OVERHEAD) else {
            return;
        };
        let Some(p2) = budget.try_acquire_queued(super::PENDING_OP_OVERHEAD) else {
            return;
        };
        let out1: super::OutcomeSlot = Arc::new(Mutex::new(None));
        let out2: super::OutcomeSlot = Arc::new(Mutex::new(None));

        // 1. Arena admission failure.
        super::WorkItem {
            argon2: super::Argon2::new(super::Algorithm::Argon2id, super::Version::V0x13, cfg),
            tag_length: 32,
            budget: Arc::clone(&budget),
            pass: super::SecretBytes::empty(),
            salt: super::SecretBytes::empty(),
            secret: super::SecretBytes::empty(),
            ad: super::SecretBytes::empty(),
            outcome: Arc::clone(&out1),
            cancelled: Arc::new(AtomicBool::new(false)),
            waker: reactor.waker(),
            op_id: 21,
        }
        .run();

        // 2. Worker spawn failure.
        let pool = super::Argon2Pool::new(1);
        fn always_fail() -> std::io::Result<()> {
            Err(std::io::Error::other("EAGAIN"))
        }
        pool.submit_with_spawn(
            super::WorkItem {
                argon2: super::Argon2::new(super::Algorithm::Argon2id, super::Version::V0x13, cfg),
                tag_length: 32,
                budget: Arc::clone(&budget),
                pass: super::SecretBytes::empty(),
                salt: super::SecretBytes::empty(),
                secret: super::SecretBytes::empty(),
                ad: super::SecretBytes::empty(),
                outcome: Arc::clone(&out2),
                cancelled: Arc::new(AtomicBool::new(false)),
                waker: reactor.waker(),
                op_id: 22,
            },
            always_fail,
        );

        // Both completions failed before POLL, yet their per-op permits remain held so a 3rd
        // submission in the same turn is rejected at the queue cap.
        assert!(matches!(
            out1.lock().unwrap_or_else(PoisonError::into_inner).as_ref(),
            Some(Err("Memory allocation error"))
        ));
        assert!(matches!(
            out2.lock().unwrap_or_else(PoisonError::into_inner).as_ref(),
            Some(Err("Argon2 worker thread creation failed"))
        ));
        assert_eq!(budget.queue_in_flight.load(super::Ordering::Acquire), cap);
        assert!(
            budget
                .try_acquire_queued(super::PENDING_OP_OVERHEAD)
                .is_none()
        );

        // Simulating POLL consuming both pending entries releases all permits back to 0.
        drop(p1);
        drop(p2);
        assert_eq!(budget.queue_in_flight.load(super::Ordering::Acquire), 0);
        assert_eq!(budget.total_in_flight.load(super::Ordering::Acquire), 0);
    }

    #[test]
    fn pool_spawn_failure_fails_async_without_blocking() {
        use std::sync::atomic::AtomicBool;
        use std::time::Duration;

        use crate::loop_::{ParkReactor, Reactor};

        let mut reactor = ParkReactor::new();
        let waker = reactor.waker();
        let pool = super::Argon2Pool::new(1);
        let budget = Arc::new(super::MemoryBudget::with_queue_limit(
            1024 * 1024,
            64 * 1024,
        ));
        let outcome: super::OutcomeSlot = Arc::new(Mutex::new(None));
        let cancelled = Arc::new(AtomicBool::new(false));
        let cfg_res = super::platform_argon2::Params::builder()
            .memory(super::Memory::kib(64))
            .passes(1)
            .lanes(1)
            .tag_len(super::TagLen::bytes(32))
            .build();
        assert!(cfg_res.is_ok());
        let Ok(cfg) = cfg_res else {
            return;
        };
        let item = super::WorkItem {
            argon2: super::Argon2::new(super::Algorithm::Argon2id, super::Version::V0x13, cfg),
            tag_length: 32,
            budget: Arc::clone(&budget),
            pass: super::SecretBytes::from_vec_with_permit(
                b"pwd".to_vec(),
                budget.try_acquire_queued(3),
            ),
            salt: super::SecretBytes::from_vec_with_permit(
                b"saltsalt".to_vec(),
                budget.try_acquire_queued(8),
            ),
            secret: super::SecretBytes::empty(),
            ad: super::SecretBytes::empty(),
            outcome: Arc::clone(&outcome),
            cancelled,
            waker,
            op_id: 7,
        };
        fn always_fail() -> std::io::Result<()> {
            Err(std::io::Error::other("EAGAIN"))
        }
        pool.submit_with_spawn(item, always_fail);

        assert_eq!(budget.total_in_flight.load(super::Ordering::Acquire), 0);
        assert_eq!(budget.queue_in_flight.load(super::Ordering::Acquire), 0);

        let guard = outcome.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(matches!(
            guard.as_ref(),
            Some(Err("Argon2 worker thread creation failed"))
        ));
        drop(guard);

        let mut tasks: Vec<super::Task> = Vec::new();
        reactor.wait(Some(Duration::ZERO), &mut (), &mut tasks);
        assert_eq!(tasks.len(), 1);
        assert!(matches!(
            tasks.first(),
            Some(super::Task::Completion { op: 7, .. })
        ));
    }

    #[test]
    fn pool_purge_cancelled_drops_terminated_backlog() {
        use std::sync::atomic::{AtomicBool, Ordering};

        use crate::loop_::{ParkReactor, Reactor};

        let reactor = ParkReactor::new();
        let pool = super::Argon2Pool::new(1);
        let budget = Arc::new(super::MemoryBudget::with_queue_limit(
            1024 * 1024,
            64 * 1024,
        ));
        let cfg_res = super::platform_argon2::Params::builder()
            .memory(super::Memory::kib(64))
            .passes(1)
            .lanes(1)
            .tag_len(super::TagLen::bytes(32))
            .build();
        assert!(cfg_res.is_ok());
        let Ok(cfg) = cfg_res else {
            return;
        };
        let make = |op_id: u32, cancelled: Arc<AtomicBool>| super::WorkItem {
            argon2: super::Argon2::new(super::Algorithm::Argon2id, super::Version::V0x13, cfg),
            tag_length: 32,
            budget: Arc::clone(&budget),
            pass: super::SecretBytes::from_vec_with_permit(
                b"pwd".to_vec(),
                budget.try_acquire_queued(3),
            ),
            salt: super::SecretBytes::from_vec_with_permit(
                b"saltsalt".to_vec(),
                budget.try_acquire_queued(8),
            ),
            secret: super::SecretBytes::empty(),
            ad: super::SecretBytes::empty(),
            outcome: Arc::new(Mutex::new(None)),
            cancelled,
            waker: reactor.waker(),
            op_id,
        };

        let c1 = Arc::new(AtomicBool::new(false));
        let c2 = Arc::new(AtomicBool::new(false));
        {
            let mut st = pool.state.lock().unwrap_or_else(PoisonError::into_inner);
            st.queue.push_back(make(1, Arc::clone(&c1)));
            st.queue.push_back(make(2, Arc::clone(&c2)));
        }
        let per_item = 3 + 8;
        assert_eq!(budget.queue_in_flight.load(Ordering::Acquire), per_item * 2);
        c1.store(true, Ordering::Release);
        pool.purge_cancelled();

        let st = pool.state.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(st.queue.len(), 1);
        assert_eq!(st.queue.front().map(|w| w.op_id), Some(2));
        assert_eq!(budget.queue_in_flight.load(Ordering::Acquire), per_item);
        drop(st);
        drop(pool);
        assert_eq!(budget.queue_in_flight.load(Ordering::Acquire), 0);
        assert_eq!(budget.total_in_flight.load(Ordering::Acquire), 0);
    }

    #[test]
    fn argon2_worker_terminate_cancels_active_hashes_and_unblocks_pool() {
        let code = r#"
globalThis.process; globalThis.Buffer;
const { Worker } = require('node:worker_threads');
const crypto = require('node:crypto');
const expected = '0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659';

const heavyWorker = `
  const { parentPort } = require('node:worker_threads');
  const crypto = require('node:crypto');
  for (let i = 0; i < 4; i++) {
    crypto.argon2('argon2id', {
      message: 'heavy-pass',
      nonce: 'heavy-salt',
      parallelism: 1,
      tagLength: 32,
      memory: 32768,
      passes: 25,
    }, () => {});
  }
  parentPort.postMessage('queued');
`;

const w = new Worker(heavyWorker, { eval: true });
w.on('message', () => {
  setTimeout(() => {
    w.terminate().then(() => {
      const t0 = performance.now();
      crypto.argon2('argon2id', {
        message: Buffer.alloc(32, 0x01),
        nonce: Buffer.alloc(16, 0x02),
        secret: Buffer.alloc(8, 0x03),
        associatedData: Buffer.alloc(12, 0x04),
        parallelism: 4,
        tagLength: 32,
        memory: 32,
        passes: 3,
      }, (err, buf) => {
        if (err) throw err;
        const elapsed = performance.now() - t0;
        print(JSON.stringify({ matched: buf.toString('hex') === expected, prompt: elapsed < 4000 }));
      });
    });
  }, 30);
});
"#;
        let (status, out) = run_js(code, true);
        assert_eq!(status, 0, "worker cancel test failed: {out}");
        assert_eq!(out.trim(), r#"{"matched":true,"prompt":true}"#);
    }

    #[test]
    fn argon2_buffer_alloc_failure_settles_callback_and_promisify() {
        let code = r#"
globalThis.process; globalThis.Buffer;
const crypto = require('node:crypto');
const util = require('node:util');
const p = {
  message: 'password',
  nonce: 'somesalt',
  parallelism: 1,
  tagLength: 20 * 1024 * 1024,
  memory: 64,
  passes: 1,
};
let cbCount = 0;
let cbRange = false;
let cbBufUndef = false;
let promRange = false;

crypto.argon2('argon2id', p, (err, buf) => {
  cbCount++;
  cbRange = err instanceof RangeError;
  cbBufUndef = buf === undefined;
  util.promisify(crypto.argon2)('argon2id', p).then(
    () => { print('UNEXPECTED_RESOLVE'); },
    (e) => {
      promRange = e instanceof RangeError;
      print(JSON.stringify({ cbCount, cbRange, cbBufUndef, promRange }));
    }
  );
});
"#;
        let mut opts = RuntimeOptions::default();
        opts.heap.max_heap_bytes = 16 << 20;
        let (status, out) = run_js_with_opts(code, true, opts);
        assert_eq!(status, 0, "constrained heap test failed: {out}");
        assert_eq!(
            out.trim(),
            r#"{"cbCount":1,"cbRange":true,"cbBufUndef":true,"promRange":true}"#
        );
    }

    #[test]
    fn argon2_intercepted_process_exit_still_completes() {
        let code = r#"
globalThis.process; globalThis.Buffer;
const crypto = require('node:crypto');
const expected = '0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659';
const origReallyExit = process.reallyExit;
let intercepted = false;
process.reallyExit = () => {
  intercepted = true;
  process.reallyExit = origReallyExit;
};
crypto.argon2('argon2id', {
  message: Buffer.alloc(32, 0x01),
  nonce: Buffer.alloc(16, 0x02),
  secret: Buffer.alloc(8, 0x03),
  associatedData: Buffer.alloc(12, 0x04),
  parallelism: 4,
  tagLength: 32,
  memory: 32,
  passes: 3,
}, (err, buf) => {
  if (err) throw err;
  print(JSON.stringify({ intercepted, matched: buf.toString('hex') === expected }));
});
process.exit(0);
"#;
        let (status, out) = run_js(code, true);
        assert_eq!(status, 0, "intercepted exit test failed: {out}");
        assert_eq!(out.trim(), r#"{"intercepted":true,"matched":true}"#);
    }

    #[test]
    fn utf8_validation_and_reentrant_getter_match_and_release_budget() {
        use ep9_vm::JsStr;

        // Verify exact UTF-8 byte length and encoding across ASCII, Latin-1 high bytes, BMP,
        // supplementary emoji (surrogate pairs), and unpaired high/low surrogates.
        let latin1: &[u8] = &[b'a', 0x7F, 0x80, 0xE9, 0xFF];
        let want_latin1 = [b'a', 0x7F, 0xC2, 0x80, 0xC3, 0xA9, 0xC3, 0xBF];
        assert_eq!(
            super::utf8_byte_len(JsStr::Latin1(latin1)),
            want_latin1.len()
        );
        let mut vec_out = Vec::new();
        super::encode_utf8_into(JsStr::Latin1(latin1), &mut vec_out);
        assert_eq!(vec_out, want_latin1);
        let mut slice_out = [0u8; 32];
        let n = super::encode_utf8_into_slice(JsStr::Latin1(latin1), &mut slice_out);
        assert_eq!(slice_out.get(..n), Some(want_latin1.as_slice()));

        // UTF-16: 'A' (1B), U+00E9 (2B), U+2603 (3B), U+1F600 (4B), unpaired low (3B), 'x' (1B),
        // unpaired high (3B).
        let utf16: &[u16] = &[
            0x0041, 0x00E9, 0x2603, 0xD83D, 0xDE00, 0xDC00, 0x0078, 0xD800,
        ];
        let want_utf16 = "A\u{00E9}\u{2603}\u{1F600}\u{FFFD}x\u{FFFD}".as_bytes();
        assert_eq!(super::utf8_byte_len(JsStr::Utf16(utf16)), want_utf16.len());
        vec_out.clear();
        super::encode_utf8_into(JsStr::Utf16(utf16), &mut vec_out);
        assert_eq!(vec_out, want_utf16);
        let n2 = super::encode_utf8_into_slice(JsStr::Utf16(utf16), &mut slice_out);
        assert_eq!(slice_out.get(..n2), Some(want_utf16));

        // Reentrant getter calling argon2Sync with large non-ASCII UTF-16 strings.
        let code = r#"
globalThis.process; globalThis.Buffer;
const crypto = require('node:crypto');
const bigStr = '\u2603'.repeat(2000);
const nonce = '12345678';
const direct = crypto.argon2Sync('argon2id', {
  message: bigStr,
  nonce,
  parallelism: 1,
  tagLength: 32,
  memory: 64,
  passes: 1,
}).toString('hex');
let nestedHex = '';
const outer = crypto.argon2Sync('argon2id', {
  parallelism: 1,
  tagLength: 32,
  memory: 64,
  passes: 1,
  message: bigStr,
  get nonce() {
    nestedHex = crypto.argon2Sync('argon2id', {
      message: bigStr,
      nonce,
      parallelism: 1,
      tagLength: 32,
      memory: 64,
      passes: 1,
    }).toString('hex');
    return nonce;
  },
}).toString('hex');
print(JSON.stringify({ matched: direct === outer && nestedHex === direct }));
"#;
        let (status, out) = run_js(code, true);
        assert_eq!(status, 0, "reentrant getter test failed: {out}");
        assert_eq!(out.trim(), r#"{"matched":true}"#);
    }

    #[test]
    fn argon2_oom_fails_cleanly_sync_and_async() {
        let code = r#"
globalThis.process; globalThis.Buffer;
const crypto = require('node:crypto');
const p = {
  message: 'password',
  nonce: 'somesalt',
  parallelism: 1,
  tagLength: 32,
  memory: 2 ** 31 - 1,
  passes: 1,
};
let syncOk = false;
try {
  crypto.argon2Sync('argon2id', p);
} catch (e) {
  syncOk = e instanceof Error && e.name === 'Error' && e.code === undefined;
}
crypto.argon2('argon2id', p, (err, buf) => {
  const asyncOk = err instanceof Error && err.name === 'Error' && err.code === undefined && buf === undefined;
  print(JSON.stringify({ syncOk, asyncOk }));
});
"#;
        let (status, out) = run_js(code, true);
        assert_eq!(status, 0, "oom test failed: {out}");
        assert_eq!(out.trim(), r#"{"syncOk":true,"asyncOk":true}"#);
    }
}

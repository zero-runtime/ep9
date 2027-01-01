// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/zlib.js and src/node_zlib.cc (v24.22.1).

//! `node:zlib`: a port of `lib/zlib.js` and of the classes behind it in `src/node_zlib.cc` of node v24.22.1 (MIT:
//! `THIRD-PARTY-LICENSE`, "Node.js"). The codecs are in the crate `ep9_zlib`.
//!
//! ```text
//!  new Gzip(options) ─► a Transform (stream.rs)       gzip(data, cb), gzipSync(data)  (oneshot.rs)
//!      │ _transform(chunk) ─► _handle.write()             │ no stream: the codec alone
//!      ▼                                                  ▼
//!  _handle (handle.rs): its id ─► State.live[id] ─► the codec ─► a thread of pool.rs ─► Task::Completion
//!      ▲                                                                                     │
//!      └────────── processCallback: push(output), the next write or the callback ◄───────────┘
//! ```
//!
//! | File | What |
//! |---|---|
//! | `mod.rs` | the record, the exports, the constants, `crc32` |
//! | `options.rs` | the options: node's checks, in node's order |
//! | `stream.rs` | the classes that a program sees, and their methods |
//! | `handle.rs` | the class of `stream._handle`: the codec, its jobs, its end |
//! | `oneshot.rs` | the 22 functions that take all the data at once |
//!
//! - A codec is Rust data in [`State`] by id; its handle holds the id. It goes at `close()`, or when the handle is dead
//!   (a weak root, H40 rule 4). A stream with no byte so far has none.
//! - No borrow of [`State`] lives across a call into JS (H40 rule 12).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod handle;
mod oneshot;
mod options;
mod stream;

use ep9_vm::{
    Args, Cx, HostFn, HostTable, HostTableFn, JsObject, JsResult, JsStr, Local, PropAttrs,
    PropertyDescriptor,
};

pub(crate) use handle::State;

use super::buffer;
use super::buffer::check::{invalid_type, old_kind};
use super::crypto::calls::{self, define, read};
use super::crypto::data::Data;
use super::crypto::lists::{define_numbers, numbers};
use super::errors::validate;
use super::get;
use crate::web::buffer_source;

const FILE: &str = "node:zlib";

/// The places of the record.
#[derive(Clone, Copy)]
#[repr(u64)]
pub(super) enum It {
    Keep,
    Process,
    /// `Buffer`, and `buffer.kMaxLength` as it was when this module was made.
    Buffer,
    MaxLength,
    /// `Transform` and `finished` of `node:stream`.
    Transform,
    Finished,
    /// The symbols of node.
    KError,
    Owner,
    /// The code `DEP0184` had its warning.
    Warned,
    /// The count of the changes of prototypes at the last look: `Object.prototype` has no option of zlib; the prototypes of
    /// the classes are as this module made them.
    OptionsFree,
    ClassesFree,
    /// Functions that are made once.
    OnError,
    ProcessCallback,
    Finish,
    FinishOneshot,
    Noop,
    OnData,
    OnFail,
    OnEnd,
    Constants,
    Codes,
    /// The classes, in the order of [`KINDS`].
    Classes,
}

/// The places after the classes: the model objects of the 5 classes of handles; the 6 buffers with no byte whose write
/// means a flush, by the number of the flush; the names of the fields of a handle.
const LIKES: u64 = It::Classes as u64 + KINDS.len() as u64;
const FLUSHES: u64 = LIKES + 5;
const FIELDS: u64 = FLUSHES + 6;
/// The keys of the options, and the templates of the streams, by the number of the class.
const OPTIONS: u64 = FIELDS + handle::FIELDS.len() as u64;
const STREAMS: u64 = OPTIONS + options::NAMES as u64;
const ITEMS: usize = STREAMS as usize + KINDS.len();

impl From<It> for u64 {
    fn from(i: It) -> u64 {
        i as u64
    }
}

pub(super) type D<'s> = Data<'s>;

/// The 11 kinds of streams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Kind {
    Deflate,
    Inflate,
    Gzip,
    Gunzip,
    DeflateRaw,
    InflateRaw,
    Unzip,
    BrotliCompress,
    BrotliDecompress,
    ZstdCompress,
    ZstdDecompress,
}

/// What each kind has.
struct Row {
    kind: Kind,
    name: &'static str,
    /// The functions `createX`, `x` and `xSync`.
    create: &'static str,
    later: &'static str,
    now: &'static str,
    table: HostTableFn,
    functions: [HostFn; 3],
}

macro_rules! kinds {
    ($($kind:ident $create:literal $later:literal $now:literal $form:ident;)*) => {
        const KINDS: [Row; [$(Kind::$kind),*].len()] = [$(Row {
            kind: Kind::$kind,
            name: stringify!($kind),
            create: $create,
            later: $later,
            now: $now,
            table: |t| {
                t.file(FILE);
                t.$form(stringify!($kind), 1, stream::construct::<{ Kind::$kind as u8 }>);
            },
            functions: [
                stream::create::<{ Kind::$kind as u8 }>,
                oneshot::later::<{ Kind::$kind as u8 }>,
                oneshot::at_once::<{ Kind::$kind as u8 }>,
            ],
        }),*];
    };
}

kinds! {
    Deflate "createDeflate" "deflate" "deflateSync" function_class;
    Inflate "createInflate" "inflate" "inflateSync" function_class;
    Gzip "createGzip" "gzip" "gzipSync" function_class;
    Gunzip "createGunzip" "gunzip" "gunzipSync" function_class;
    DeflateRaw "createDeflateRaw" "deflateRaw" "deflateRawSync" function_class;
    InflateRaw "createInflateRaw" "inflateRaw" "inflateRawSync" function_class;
    Unzip "createUnzip" "unzip" "unzipSync" function_class;
    BrotliCompress "createBrotliCompress" "brotliCompress" "brotliCompressSync" function_class;
    BrotliDecompress "createBrotliDecompress" "brotliDecompress" "brotliDecompressSync" function_class;
    ZstdCompress "createZstdCompress" "zstdCompress" "zstdCompressSync" class;
    ZstdDecompress "createZstdDecompress" "zstdDecompress" "zstdDecompressSync" class;
}

impl Kind {
    /// The kind of a host function of this module, which has its number as a constant.
    fn of(n: u8) -> Kind {
        KINDS
            .get(usize::from(n))
            .map_or(Kind::Deflate, |row| row.kind)
    }

    /// The class of this kind.
    fn class<'s>(self, cx: &Cx<'s>, d: D<'s>) -> Local<'s> {
        d.item(cx, It::Classes as u64 + self as u64)
    }

    fn name(self) -> &'static str {
        KINDS.get(self as usize).map_or("", |row| row.name)
    }
}

/// The order of node for the functions with and without `Sync`, and for `createX`.
const CALLS: [Kind; 11] = [
    Kind::Deflate,
    Kind::Gzip,
    Kind::DeflateRaw,
    Kind::Unzip,
    Kind::Inflate,
    Kind::Gunzip,
    Kind::InflateRaw,
    Kind::BrotliCompress,
    Kind::BrotliDecompress,
    Kind::ZstdCompress,
    Kind::ZstdDecompress,
];
const CREATES: [Kind; 11] = [
    Kind::Deflate,
    Kind::Inflate,
    Kind::DeflateRaw,
    Kind::InflateRaw,
    Kind::Gzip,
    Kind::Gunzip,
    Kind::Unzip,
    Kind::BrotliCompress,
    Kind::BrotliDecompress,
    Kind::ZstdCompress,
    Kind::ZstdDecompress,
];

/// The names that a program can import from `node:zlib`, in the order of node.
pub(super) const NAMES: &[&str] = &[
    "crc32",
    "Deflate",
    "Inflate",
    "Gzip",
    "Gunzip",
    "DeflateRaw",
    "InflateRaw",
    "Unzip",
    "BrotliCompress",
    "BrotliDecompress",
    "ZstdCompress",
    "ZstdDecompress",
    "deflate",
    "deflateSync",
    "gzip",
    "gzipSync",
    "deflateRaw",
    "deflateRawSync",
    "unzip",
    "unzipSync",
    "inflate",
    "inflateSync",
    "gunzip",
    "gunzipSync",
    "inflateRaw",
    "inflateRawSync",
    "brotliCompress",
    "brotliCompressSync",
    "brotliDecompress",
    "brotliDecompressSync",
    "zstdCompress",
    "zstdCompressSync",
    "zstdDecompress",
    "zstdDecompressSync",
    "createDeflate",
    "createInflate",
    "createDeflateRaw",
    "createInflateRaw",
    "createGzip",
    "createGunzip",
    "createUnzip",
    "createBrotliCompress",
    "createBrotliDecompress",
    "createZstdCompress",
    "createZstdDecompress",
    "constants",
    "codes",
];

const CODES: &str = "Z_OK=0 Z_STREAM_END=1 Z_NEED_DICT=2 Z_ERRNO=-1 Z_STREAM_ERROR=-2 Z_DATA_ERROR=-3 \
     Z_MEM_ERROR=-4 Z_BUF_ERROR=-5 Z_VERSION_ERROR=-6";
const CONSTANTS: &str = "Z_NO_FLUSH=0 Z_PARTIAL_FLUSH=1 Z_SYNC_FLUSH=2 Z_FULL_FLUSH=3 Z_FINISH=4 Z_BLOCK=5 Z_OK=0 \
     Z_STREAM_END=1 Z_NEED_DICT=2 Z_ERRNO=-1 Z_STREAM_ERROR=-2 Z_DATA_ERROR=-3 Z_MEM_ERROR=-4 \
     Z_BUF_ERROR=-5 Z_VERSION_ERROR=-6 Z_NO_COMPRESSION=0 Z_BEST_SPEED=1 Z_BEST_COMPRESSION=9 \
     Z_DEFAULT_COMPRESSION=-1 Z_FILTERED=1 Z_HUFFMAN_ONLY=2 Z_RLE=3 Z_FIXED=4 Z_DEFAULT_STRATEGY=0 \
     ZLIB_VERNUM=4897 DEFLATE=1 INFLATE=2 GZIP=3 GUNZIP=4 DEFLATERAW=5 INFLATERAW=6 UNZIP=7 \
     BROTLI_DECODE=8 BROTLI_ENCODE=9 ZSTD_DECOMPRESS=11 ZSTD_COMPRESS=10 Z_MIN_WINDOWBITS=8 \
     Z_MAX_WINDOWBITS=15 Z_DEFAULT_WINDOWBITS=15 Z_MIN_CHUNK=64 Z_MAX_CHUNK=Infinity \
     Z_DEFAULT_CHUNK=16384 Z_MIN_MEMLEVEL=1 Z_MAX_MEMLEVEL=9 Z_DEFAULT_MEMLEVEL=8 Z_MIN_LEVEL=-1 \
     Z_MAX_LEVEL=9 Z_DEFAULT_LEVEL=-1 BROTLI_OPERATION_PROCESS=0 BROTLI_OPERATION_FLUSH=1 \
     BROTLI_OPERATION_FINISH=2 BROTLI_OPERATION_EMIT_METADATA=3 BROTLI_PARAM_MODE=0 \
     BROTLI_MODE_GENERIC=0 BROTLI_MODE_TEXT=1 BROTLI_MODE_FONT=2 BROTLI_DEFAULT_MODE=0 \
     BROTLI_PARAM_QUALITY=1 BROTLI_MIN_QUALITY=0 BROTLI_MAX_QUALITY=11 BROTLI_DEFAULT_QUALITY=11 \
     BROTLI_PARAM_LGWIN=2 BROTLI_MIN_WINDOW_BITS=10 BROTLI_MAX_WINDOW_BITS=24 \
     BROTLI_LARGE_MAX_WINDOW_BITS=30 BROTLI_DEFAULT_WINDOW=22 BROTLI_PARAM_LGBLOCK=3 \
     BROTLI_MIN_INPUT_BLOCK_BITS=16 BROTLI_MAX_INPUT_BLOCK_BITS=24 \
     BROTLI_PARAM_DISABLE_LITERAL_CONTEXT_MODELING=4 BROTLI_PARAM_SIZE_HINT=5 \
     BROTLI_PARAM_LARGE_WINDOW=6 BROTLI_PARAM_NPOSTFIX=7 BROTLI_PARAM_NDIRECT=8 \
     BROTLI_DECODER_RESULT_ERROR=0 BROTLI_DECODER_RESULT_SUCCESS=1 \
     BROTLI_DECODER_RESULT_NEEDS_MORE_INPUT=2 BROTLI_DECODER_RESULT_NEEDS_MORE_OUTPUT=3 \
     BROTLI_DECODER_PARAM_DISABLE_RING_BUFFER_REALLOCATION=0 BROTLI_DECODER_PARAM_LARGE_WINDOW=1 \
     BROTLI_DECODER_NO_ERROR=0 BROTLI_DECODER_SUCCESS=1 BROTLI_DECODER_NEEDS_MORE_INPUT=2 \
     BROTLI_DECODER_NEEDS_MORE_OUTPUT=3 BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_NIBBLE=-1 \
     BROTLI_DECODER_ERROR_FORMAT_RESERVED=-2 BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_META_NIBBLE=-3 \
     BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_ALPHABET=-4 \
     BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_SAME=-5 BROTLI_DECODER_ERROR_FORMAT_CL_SPACE=-6 \
     BROTLI_DECODER_ERROR_FORMAT_HUFFMAN_SPACE=-7 \
     BROTLI_DECODER_ERROR_FORMAT_CONTEXT_MAP_REPEAT=-8 \
     BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_1=-9 BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_2=-10 \
     BROTLI_DECODER_ERROR_FORMAT_TRANSFORM=-11 BROTLI_DECODER_ERROR_FORMAT_DICTIONARY=-12 \
     BROTLI_DECODER_ERROR_FORMAT_WINDOW_BITS=-13 BROTLI_DECODER_ERROR_FORMAT_PADDING_1=-14 \
     BROTLI_DECODER_ERROR_FORMAT_PADDING_2=-15 BROTLI_DECODER_ERROR_FORMAT_DISTANCE=-16 \
     BROTLI_DECODER_ERROR_FORMAT_BLOCK_SWITCH=-17 BROTLI_DECODER_ERROR_DICTIONARY_NOT_SET=-19 \
     BROTLI_DECODER_ERROR_INVALID_ARGUMENTS=-20 BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MODES=-21 \
     BROTLI_DECODER_ERROR_ALLOC_TREE_GROUPS=-22 BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MAP=-25 \
     BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_1=-26 BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_2=-27 \
     BROTLI_DECODER_ERROR_ALLOC_BLOCK_TYPE_TREES=-30 BROTLI_DECODER_ERROR_UNREACHABLE=-31 \
     ZSTD_e_continue=0 ZSTD_e_flush=1 ZSTD_e_end=2 ZSTD_fast=1 ZSTD_dfast=2 ZSTD_greedy=3 \
     ZSTD_lazy=4 ZSTD_lazy2=5 ZSTD_btlazy2=6 ZSTD_btopt=7 ZSTD_btultra=8 ZSTD_btultra2=9 \
     ZSTD_c_compressionLevel=100 ZSTD_c_windowLog=101 ZSTD_c_hashLog=102 ZSTD_c_chainLog=103 \
     ZSTD_c_searchLog=104 ZSTD_c_minMatch=105 ZSTD_c_targetLength=106 ZSTD_c_strategy=107 \
     ZSTD_c_enableLongDistanceMatching=160 ZSTD_c_ldmHashLog=161 ZSTD_c_ldmMinMatch=162 \
     ZSTD_c_ldmBucketSizeLog=163 ZSTD_c_ldmHashRateLog=164 ZSTD_c_contentSizeFlag=200 \
     ZSTD_c_checksumFlag=201 ZSTD_c_dictIDFlag=202 ZSTD_c_nbWorkers=400 ZSTD_c_jobSize=401 \
     ZSTD_c_overlapLog=402 ZSTD_d_windowLogMax=100 ZSTD_CLEVEL_DEFAULT=3 ZSTD_error_no_error=0 \
     ZSTD_error_GENERIC=1 ZSTD_error_prefix_unknown=10 ZSTD_error_version_unsupported=12 \
     ZSTD_error_frameParameter_unsupported=14 ZSTD_error_frameParameter_windowTooLarge=16 \
     ZSTD_error_corruption_detected=20 ZSTD_error_checksum_wrong=22 \
     ZSTD_error_literals_headerWrong=24 ZSTD_error_dictionary_corrupted=30 \
     ZSTD_error_dictionary_wrong=32 ZSTD_error_dictionaryCreation_failed=34 \
     ZSTD_error_parameter_unsupported=40 ZSTD_error_parameter_combination_unsupported=41 \
     ZSTD_error_parameter_outOfBound=42 ZSTD_error_tableLog_tooLarge=44 \
     ZSTD_error_maxSymbolValue_tooLarge=46 ZSTD_error_maxSymbolValue_tooSmall=48 \
     ZSTD_error_stabilityCondition_notRespected=50 ZSTD_error_stage_wrong=60 \
     ZSTD_error_init_missing=62 ZSTD_error_memory_allocation=64 ZSTD_error_workSpace_tooSmall=66 \
     ZSTD_error_dstSize_tooSmall=70 ZSTD_error_srcSize_wrong=72 ZSTD_error_dstBuffer_null=74 \
     ZSTD_error_noForwardProgress_destFull=80 ZSTD_error_noForwardProgress_inputEmpty=82";

old_kind! {
    crc32 => crc32_steps;
}

fn exports(t: &mut HostTable) {
    t.file(FILE);
    t.method("crc32", 1, crc32).enumerable().constructs();
    for (i, row) in (It::Classes as u32..).zip(&KINDS) {
        t.item(row.name, i).enumerable();
    }
    for kind in CALLS {
        if let Some(row) = KINDS.get(kind as usize) {
            let [_, later, now] = row.functions;
            t.method(row.later, 3, later)
                .named("asyncBufferWrapper")
                .enumerable()
                .constructs();
            t.method(row.now, 2, now)
                .named("syncBufferWrapper")
                .enumerable()
                .constructs();
        }
    }
    // (node defines these with `Object.defineProperties`)
    let fixed = |configurable| PropAttrs {
        writable: false,
        enumerable: true,
        configurable,
    };
    for kind in CREATES {
        if let Some(row) = KINDS.get(kind as usize) {
            let [create, ..] = row.functions;
            t.method(row.create, 1, create)
                .attrs(fixed(true))
                .constructs();
        }
    }
    t.item("constants", It::Constants as u32)
        .attrs(fixed(false));
    t.item("codes", It::Codes as u32).attrs(fixed(false));
}

/// Makes the exports of `node:zlib`.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let d = Data::new::<ITEMS>(cx);
    d.put(cx, It::Keep, k)?;
    let process = get(cx, k, "node:process")?;
    d.put(cx, It::Process, process)?;
    let of_buffer = get(cx, k, "node:buffer")?;
    let class = read(cx, of_buffer, "Buffer")?;
    d.put(cx, It::Buffer, class)?;
    let most = read(cx, of_buffer, "kMaxLength")?;
    d.put(cx, It::MaxLength, most)?;
    let of_stream = get(cx, k, "node:stream")?;
    let transform = read(cx, of_stream, "Transform")?;
    d.put(cx, It::Transform, transform)?;
    let finished = read(cx, of_stream, "finished")?;
    d.put(cx, It::Finished, finished)?;
    for (at, name) in [(It::KError, "kError"), (It::Owner, "owner_symbol")] {
        let name = cx.new_string(name)?;
        let symbol = cx.new_symbol(name)?;
        d.put(cx, at, symbol)?;
    }
    options::make_keys(cx, d)?;
    handle::make_classes(cx, d)?;
    stream::make_classes(cx, d)?;

    let constants = cx.new_object_with_proto(Local::null());
    define_numbers(cx, constants, &mut numbers(CONSTANTS), true)?;
    d.put(cx, It::Constants, constants)?;
    let codes = make_codes(cx)?;
    d.put(cx, It::Codes, codes)?;
    let out = cx.new_object();
    cx.define_host_members(out, exports, d.value())?;
    // node: the names of the constants on the module itself, not enumerable (deprecated).
    let mut old = numbers(CONSTANTS).filter(|c| !c.0.starts_with("BROTLI"));
    define_numbers(cx, out, &mut old, false)?;
    Ok(out.into())
}

/// `zlib.codes`: name to number and number to name, frozen.
fn make_codes<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    define_numbers(cx, o, &mut numbers(CODES), true)?;
    for (name, n) in numbers(CODES) {
        let key = cx.to_property_key(Local::number(n))?;
        let name = calls::text(cx, name)?;
        define(
            cx,
            o,
            key,
            PropertyDescriptor::data(name, false, true, false),
        )?;
    }
    cx.prevent_extensions(o)?;
    Ok(o)
}

/// `crc32(data, value = 0)`.
fn crc32_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let (data, start) = (args.get(0), args.get(1));
    let place = match data.is_string() || super::process::is_view(cx, data) {
        true => buffer_source(cx, data)?,
        false => {
            let want = ["Buffer", "TypedArray", "DataView", "string"];
            return Err(invalid_type(cx, "data", &want, data));
        }
    };
    let start = match start.is_undefined() {
        true => 0,
        false => validate::integer(cx, start, "value".into(), validate::UINT32)? as u32,
    };
    let sum = if let Some(text) = data.as_string() {
        let flat = cx.flatten(text)?;
        match cx.json_units(flat) {
            JsStr::Latin1(b) if b.is_ascii() => ep9_zlib::crc32(b, start),
            _ => ep9_zlib::crc32(&buffer::utf8_bytes(cx, text)?, start),
        }
    } else if let Some((from, at, len)) = place {
        if cx.is_shared_array_buffer(from) {
            let mut bytes = Vec::new();
            cx.read_buffer_bytes(from, at, len, &mut bytes)?;
            ep9_zlib::crc32(&bytes, start)
        } else {
            cx.fill_buffer_bytes(from, at, len, |bytes| ep9_zlib::crc32(bytes, start))?
        }
    } else {
        start
    };
    Ok(Local::number(f64::from(sum)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers of the classes, and the names of the exports.
    #[test]
    fn the_lists_agree() {
        for (i, row) in KINDS.iter().enumerate() {
            assert_eq!((row.kind as usize, Kind::of(row.kind as u8)), (i, row.kind));
        }
        let row = |kind: Kind| KINDS.get(kind as usize);
        let mut all = vec!["crc32"];
        all.extend(KINDS.iter().map(|row| row.name));
        for kind in CALLS {
            all.extend(row(kind).iter().flat_map(|row| [row.later, row.now]));
        }
        all.extend(CREATES.iter().filter_map(|kind| Some(row(*kind)?.create)));
        all.extend(["constants", "codes"]);
        assert_eq!(all, NAMES);
        for (list, count) in [(CODES, 9), (CONSTANTS, 171)] {
            assert_eq!(numbers(list).count(), count);
            let odd = numbers(list).filter(|c| c.0.is_empty() || c.1.is_infinite());
            assert!(odd.eq(numbers(list).filter(|c| c.0 == "Z_MAX_CHUNK")));
        }
        let most = numbers(CONSTANTS).find(|c| c.0 == "Z_MAX_CHUNK");
        assert_eq!(most, Some(("Z_MAX_CHUNK", f64::INFINITY)));
    }
}

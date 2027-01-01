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

//! The options of the streams and of the functions of `node:zlib`: the checks of `Zlib`, `Brotli`, `Zstd` and `ZlibBase`
//! in the order of node, which a program sees by its getters and by the error that comes first.

use ep9_vm::{Cx, ErrorKind, IntrinsicId, JsObject, JsResult, Local, Throw};
use ep9_zlib::{Codec, Mode, PackBrotli, Settings, UnpackBrotli, UnpackZstd, Zlib, ZstdSettings};

use super::{D, It, Kind, OPTIONS};
use crate::node::buffer::check::invalid_type;
use crate::node::crypto::calls::read;
use crate::node::errors::{self, Code, throw_code, validate};
use crate::web::buffer_source;

/// The names of the options that this module reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Name {
    Flush,
    FinishFlush,
    ChunkSize,
    WindowBits,
    Level,
    MemLevel,
    Strategy,
    Dictionary,
    Info,
    MaxOutputLength,
    Params,
    PledgedSrcSize,
    RejectGarbageAfterEnd,
    /// This one and the 2 after it (`objectMode`, `writableObjectMode`) must not come to the stream.
    Encoding,
}

/// The texts of [`Name`], as the errors have them.
const TEXTS: [&str; 16] = [
    "options.flush",
    "options.finishFlush",
    "options.chunkSize",
    "options.windowBits",
    "options.level",
    "options.memLevel",
    "options.strategy",
    "options.dictionary",
    "options.info",
    "options.maxOutputLength",
    "options.params",
    "options.pledgedSrcSize",
    "options.rejectGarbageAfterEnd",
    "options.encoding",
    "options.objectMode",
    "options.writableObjectMode",
];
pub(super) const NAMES: usize = TEXTS.len();

impl Name {
    fn full(self) -> &'static str {
        TEXTS.get(self as usize).copied().unwrap_or("")
    }

    fn text(self) -> &'static str {
        self.full().trim_start_matches("options.")
    }
}

/// Puts the keys of the options into the record.
pub(super) fn make_keys<'s>(cx: &mut Cx<'s>, d: D<'s>) -> JsResult<()> {
    for (i, text) in (OPTIONS..).zip(TEXTS) {
        let key = cx.key(text.trim_start_matches("options.")).value();
        d.put(cx, i, key)?;
    }
    Ok(())
}

/// The options that a program gave.
pub(super) struct Opts<'s> {
    pub(super) v: Local<'s>,
    /// The values, if a read of them runs no code and always gives the same: `v` is an object of the program's own with
    /// data properties alone, below `Object.prototype` or nothing, and that has none of the names.
    own: Option<[Local<'s>; NAMES]>,
    /// `v` is no value, or an object as for `own` with no name but those of the codecs.
    is_known: bool,
}

impl<'s> Opts<'s> {
    pub(super) fn of(cx: &mut Cx<'s>, d: D<'s>, v: Local<'s>) -> JsResult<Opts<'s>> {
        let none = Local::undefined();
        let mut opts = Opts {
            v,
            own: v.is_undefined_or_null().then_some([none; NAMES]),
            is_known: v.is_undefined_or_null(),
        };
        let Some(o) = v.as_object() else {
            return Ok(opts);
        };
        let mut fields = [(cx.key(""), none); NAMES];
        let Some(count) = cx.own_data_fields(o, &mut fields) else {
            return Ok(opts);
        };
        let (above, plain) = (
            cx.get_prototype_of(o)?,
            cx.intrinsic(IntrinsicId::ObjectPrototype),
        );
        if !above.is_null() && !(above.is_same_bits(&plain) && is_free(cx, d, plain)?) {
            return Ok(opts);
        }
        let mut own = [none; NAMES];
        opts.is_known = true;
        for (key, value) in fields.iter().take(count) {
            let place = (OPTIONS..)
                .zip(&mut own)
                .find(|(i, _)| d.item(cx, *i).is_same_bits(key));
            match place {
                Some((i, place)) => {
                    *place = *value;
                    opts.is_known &= i < OPTIONS + Name::Encoding as u64;
                }
                None => opts.is_known = false,
            }
        }
        // (the parameters can have getters, which can change `v`)
        let has_params = own
            .get(Name::Params as usize)
            .is_some_and(|v| v.is_object());
        opts.own = (!has_params).then_some(own);
        Ok(opts)
    }

    pub(super) fn get(&self, cx: &mut Cx<'s>, name: Name) -> JsResult<Local<'s>> {
        match &self.own {
            Some(own) => Ok(own.get(name as usize).copied().unwrap_or(self.v)),
            None => read(cx, self.v, name.text()),
        }
    }

    /// Whether node's stream shows nothing of itself for these options: the program names nothing but what a codec takes,
    /// and does not ask for the engine (`info`).
    pub(super) fn is_plain(&self, cx: &mut Cx<'s>) -> JsResult<bool> {
        if !self.is_known {
            return Ok(false);
        }
        let info = match self.v.is_undefined_or_null() {
            true => self.v,
            false => self.get(cx, Name::Info)?,
        };
        Ok(!cx.to_boolean(info))
    }

    /// Whether a stream gets `v` as it is: reads run no code, and nothing in it would change the form of its data.
    pub(super) fn is_quiet(&self, cx: &Cx<'s>) -> bool {
        self.own.as_ref().is_some_and(|own| {
            let rest = own.iter().skip(Name::Encoding as usize);
            rest.into_iter().all(|v| !cx.to_boolean(*v))
        })
    }
}

/// Whether `Object.prototype` has none of the names, by the count of the changes of prototypes.
fn is_free<'s>(cx: &mut Cx<'s>, d: D<'s>, plain: Local<'s, JsObject>) -> JsResult<bool> {
    let Some(now) = cx.prototype_changes() else {
        return Ok(false);
    };
    let now = Local::number(f64::from(now));
    if d.item(cx, It::OptionsFree).is_same_bits(&now) {
        return Ok(true);
    }
    for i in 0..NAMES as u64 {
        let key = d.key(cx, OPTIONS + i)?;
        if !cx.reads_undefined(plain, key) {
            return Ok(false);
        }
    }
    d.put(cx, It::OptionsFree, now)?;
    Ok(true)
}

/// What makes the codec of a handle.
pub(super) enum Maker {
    /// The default settings, or numbers alone ([`word_of`]): no memory for a stream that nobody writes to.
    Word(i32),
    Codec(Box<Codec>),
    Zstd(Box<ZstdSettings>),
}

/// The options of one class: what makes the codec, and `_level` and `_strategy`.
pub(super) struct OfKind<'s> {
    pub(super) maker: Maker,
    pub(super) level: Local<'s>,
    pub(super) strategy: Local<'s>,
}

/// The options that all classes have.
pub(super) struct OfAll<'s> {
    pub(super) chunk_size: Local<'s>,
    pub(super) flush: Local<'s>,
    pub(super) finish_flush: Local<'s>,
    pub(super) full_flush: Local<'s>,
    pub(super) most_output: Local<'s>,
    /// `opts` is a value that the steps read: node's `if (opts)`.
    pub(super) has_some: bool,
}

/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
const DEFAULT_CHUNK: i32 = 16384;
const MIN_CHUNK: f64 = 64.0;

/// `[flush, finishFlush, fullFlush]`, and the largest number of a flush.
fn flushes(kind: Kind) -> ([i32; 3], i32) {
    match kind {
        Kind::BrotliCompress | Kind::BrotliDecompress => ([0, 2, 1], 3),
        Kind::ZstdCompress | Kind::ZstdDecompress => ([0, 2, 1], 2),
        _ => ([0, 4, 3], 5),
    }
}

/// `FLUSH_BOUND[this._flushBoundIdx]`: the place of the limits of `kind`.
pub(super) fn bound_index(kind: Kind) -> i32 {
    match flushes(kind).1 {
        5 => 0,
        3 => 1,
        _ => 2,
    }
}

/// The largest number of a flush for a [`bound_index`].
pub(super) fn flush_limit(index: Option<i32>) -> f64 {
    match index {
        Some(1) => 3.0,
        Some(2) => 2.0,
        _ => 5.0,
    }
}

/// `checkRangesOrGetDefault(opts[name], ..)`.
fn range<'s>(
    cx: &mut Cx<'s>,
    opts: &Opts<'s>,
    name: Name,
    limits: (f64, f64),
    other: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = opts.get(cx, name)?;
    let n = validate::range(cx, v, name.full().into(), limits)?;
    Ok(n.map_or(other, |_| v))
}

fn mode_of(kind: Kind) -> Mode {
    match kind {
        Kind::Deflate => Mode::Deflate,
        Kind::Inflate => Mode::Inflate,
        Kind::Gzip => Mode::Gzip,
        Kind::Gunzip => Mode::Gunzip,
        Kind::DeflateRaw => Mode::DeflateRaw,
        Kind::InflateRaw => Mode::InflateRaw,
        Kind::Unzip => Mode::Unzip,
        Kind::BrotliCompress => Mode::BrotliEncode,
        Kind::BrotliDecompress => Mode::BrotliDecode,
        Kind::ZstdCompress => Mode::ZstdCompress,
        Kind::ZstdDecompress => Mode::ZstdDecompress,
    }
}

/// `this._mode`.
pub(super) fn mode_number(kind: Kind) -> i32 {
    mode_of(kind) as i32
}

/// The numbers of a codec with no dictionary and no parameters in one: the kind (4 bits), the level and 1 (4), the
/// window (4), the memory (4), the strategy (3), strict (1).
fn word_of(kind: Kind, [level, window, memory, strategy]: [i32; 4], is_strict: bool) -> i32 {
    kind as i32
        | (level + 1) << 4
        | window << 8
        | memory << 12
        | strategy << 16
        | i32::from(is_strict) << 19
}

/// The codec of a [`Maker::Word`].
pub(super) fn codec_of(word: i32) -> Maker {
    let part = |at: u32, bits: u32| (word >> at) & ((1 << bits) - 1);
    let kind = Kind::of(part(0, 4) as u8);
    let is_strict = part(19, 1) == 1;
    match kind {
        Kind::BrotliCompress => match PackBrotli::new(Vec::new(), Vec::new()) {
            Some(codec) => Maker::Codec(Box::new(Codec::PackBrotli(codec))),
            None => Maker::Word(word),
        },
        Kind::BrotliDecompress => match UnpackBrotli::new(&[], Vec::new()) {
            Some(codec) => Maker::Codec(Box::new(Codec::UnpackBrotli(codec))),
            None => Maker::Word(word),
        },
        Kind::ZstdCompress => match ZstdSettings::new(&[], None, &[]) {
            Ok(settings) => Maker::Zstd(Box::new(settings)),
            Err(_) => Maker::Word(word),
        },
        Kind::ZstdDecompress => match UnpackZstd::new(&[], &[], is_strict) {
            Ok(codec) => Maker::Codec(Box::new(Codec::UnpackZstd(codec))),
            Err(_) => Maker::Word(word),
        },
        _ => Maker::Codec(Box::new(Codec::Zlib(Zlib::new(Settings {
            mode: mode_of(kind),
            level: part(4, 4) - 1,
            window_bits: part(8, 4) as u8,
            mem_level: part(12, 4),
            strategy: part(16, 3),
            dictionary: Vec::new(),
            is_strict,
        })))),
    }
}

/// `opts?.rejectGarbageAfterEnd === true`.
fn strict<'s>(cx: &mut Cx<'s>, opts: &Opts<'s>) -> JsResult<bool> {
    let v = opts.get(cx, Name::RejectGarbageAfterEnd)?;
    Ok(v.as_bool() == Some(true))
}

/// The steps of `Zlib`, `Brotli` and `Zstd` up to `ZlibBase.call(..)`.
pub(super) fn of_kind<'s>(cx: &mut Cx<'s>, kind: Kind, opts: &Opts<'s>) -> JsResult<OfKind<'s>> {
    let none = Local::undefined();
    let has_some = cx.to_boolean(opts.v);
    match kind {
        Kind::BrotliCompress
        | Kind::BrotliDecompress
        | Kind::ZstdCompress
        | Kind::ZstdDecompress => {
            let maker = match opts.v.is_undefined_or_null() {
                true => Maker::Word(word_of(kind, [0; 4], false)),
                false => with_params(cx, kind, opts)?,
            };
            return Ok(OfKind {
                maker,
                level: none,
                strategy: none,
            });
        }
        _ => {}
    }
    let window = match kind {
        Kind::Inflate | Kind::Gunzip | Kind::Unzip if has_some => 0,
        _ => 15,
    };
    if !has_some {
        return Ok(OfKind {
            maker: Maker::Word(word_of(kind, [-1, window, 8, 0], false)),
            level: Local::int32(-1),
            strategy: Local::int32(0),
        });
    }
    let window = window_of(cx, kind, opts, window)?;
    let level = range(cx, opts, Name::Level, (-1.0, 9.0), Local::int32(-1))?;
    let memory = range(cx, opts, Name::MemLevel, (1.0, 9.0), Local::int32(8))?;
    let strategy = range(cx, opts, Name::Strategy, (0.0, 4.0), Local::int32(0))?;
    let dictionary = dictionary_of(cx, opts)?;
    let is_strict = strict(cx, opts)?;
    // (numbers of these limits; the handle cuts a fraction off)
    let [level_n, memory, strategy_n] =
        [level, memory, strategy].map(|v| v.as_number().unwrap_or(0.0) as i32);
    let maker = match dictionary {
        Some(bytes) if !bytes.is_empty() => {
            Maker::Codec(Box::new(Codec::Zlib(Zlib::new(Settings {
                mode: mode_of(kind),
                level: level_n,
                window_bits: window as u8,
                mem_level: memory,
                strategy: strategy_n,
                dictionary: bytes,
                is_strict,
            }))))
        }
        _ => Maker::Word(word_of(
            kind,
            [level_n, window, memory, strategy_n],
            is_strict,
        )),
    };
    Ok(OfKind {
        maker,
        level,
        strategy,
    })
}

/// `options.windowBits`. For an unpacker with a header no value and 0 are the default: the size that the header says
/// (`other` is 0).
fn window_of<'s>(cx: &mut Cx<'s>, kind: Kind, opts: &Opts<'s>, other: i32) -> JsResult<i32> {
    // (two reads, as `opts.windowBits == null || opts.windowBits === 0`)
    let is_none = opts.get(cx, Name::WindowBits)?.is_undefined_or_null()
        || opts.get(cx, Name::WindowBits)?.as_number() == Some(0.0);
    if other == 0 && is_none {
        return Ok(0);
    }
    // (8 is good for deflate, and not for gzip)
    let least = if kind == Kind::Gzip { 9.0 } else { 8.0 };
    let bits = range(cx, opts, Name::WindowBits, (least, 15.0), Local::int32(15))?;
    Ok(bits.as_number().unwrap_or(15.0) as i32)
}

/// `options.dictionary` as bytes; `None` for undefined.
fn dictionary_of<'s>(cx: &mut Cx<'s>, opts: &Opts<'s>) -> JsResult<Option<Vec<u8>>> {
    let v = opts.get(cx, Name::Dictionary)?;
    if v.is_undefined() {
        return Ok(None);
    }
    let Some((from, at, len)) = buffer_source(cx, v)? else {
        let want = ["Buffer", "TypedArray", "DataView", "ArrayBuffer"];
        return Err(invalid_type(cx, "options.dictionary", &want, v));
    };
    let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    cx.read_buffer_bytes(from, at, len, &mut bytes)?;
    Ok(Some(bytes))
}

/// The largest number of a parameter: `kMaxBrotliParam`, `kMaxZstdCParam`, `kMaxZstdDParam`.
fn most_param(kind: Kind) -> f64 {
    match kind {
        Kind::ZstdCompress => 402.0,
        Kind::ZstdDecompress => 100.0,
        _ => 8.0,
    }
}

/// `options.params`: the numbers and the values, as the array of node has them.
fn params_of<'s>(cx: &mut Cx<'s>, kind: Kind, opts: &Opts<'s>) -> JsResult<Vec<(u32, u32)>> {
    let mut all: Vec<(u32, u32)> = Vec::new();
    let params = opts.get(cx, Name::Params)?;
    if !cx.to_boolean(params) {
        return Ok(all);
    }
    let params = cx.to_object(params)?;
    let keys = cx.own_property_keys(params)?;
    let mut i = 0;
    while let Some(name) = cx.dense_element(keys, i) {
        i += 1;
        if !name.is_string() {
            continue;
        }
        let key = cx.to_property_key(name)?;
        let own = cx.get_own_property(params, key)?;
        if own.is_none_or(|own| own.enumerable != Some(true)) {
            continue;
        }
        let n = cx.to_number(name)?;
        let is_good = n >= 0.0
            && n <= most_param(kind)
            && n.trunc() == n
            && all.iter().all(|p| f64::from(p.0) != n || p.1 == u32::MAX);
        if !is_good {
            let shown = cx.to_rust_string(name)?;
            let code = match kind {
                Kind::BrotliCompress | Kind::BrotliDecompress => Code::BrotliInvalidParam,
                _ => Code::ZstdInvalidParam,
            };
            return Err(errors::throw_with(cx, code, &[&shown]));
        }
        let v = cx.get(params, key)?;
        if !v.is_number() && v.as_bool().is_none() {
            let v = cx.get(params, key)?;
            return Err(invalid_type(cx, "options.params[key]", &["number"], v));
        }
        let v = cx.to_uint32(v)?;
        all.retain(|p| f64::from(p.0) != n);
        all.push((n as u32, v));
    }
    // (the handle reads them by their numbers; -1 is "not set")
    all.retain(|p| p.1 != u32::MAX);
    all.sort_unstable();
    Ok(all)
}

/// `pledgedSrcSize`, with the checks of the handle.
fn pledge_of<'s>(cx: &mut Cx<'s>, opts: &Opts<'s>) -> JsResult<Option<u64>> {
    let v = opts.get(cx, Name::PledgedSrcSize)?;
    if v.is_undefined() {
        return Ok(None);
    }
    let (kind, code, why) = match v.as_number() {
        None => (
            ErrorKind::TypeError,
            "ERR_INVALID_ARG_TYPE",
            "pledgedSrcSize must be a number",
        ),
        Some(n) if n.trunc() != n || n.abs() > MAX_SAFE => (
            ErrorKind::RangeError,
            "ERR_OUT_OF_RANGE",
            "pledgedSrcSize must be a safe integer",
        ),
        Some(n) if n < 0.0 => (
            ErrorKind::RangeError,
            "ERR_OUT_OF_RANGE",
            "pledgedSrcSize must be non-negative",
        ),
        Some(n) => return Ok(Some(n as u64)),
    };
    Err(throw_code(cx, kind, why, code))
}

/// `THROW_ERR_ZLIB_INITIALIZATION_FAILED`.
#[cold]
fn no_init(cx: &mut Cx<'_>, why: &str) -> Throw {
    throw_code(cx, ErrorKind::Error, why, "ERR_ZLIB_INITIALIZATION_FAILED")
}

/// The steps of `Brotli` and `Zstd` for options that are not undefined and not null.
fn with_params<'s>(cx: &mut Cx<'s>, kind: Kind, opts: &Opts<'s>) -> JsResult<Maker> {
    let params = params_of(cx, kind, opts)?;
    let dictionary = dictionary_of(cx, opts)?.unwrap_or_default();
    let is_brotli = matches!(kind, Kind::BrotliCompress | Kind::BrotliDecompress);
    let (pledge, is_strict) = match is_brotli {
        true => (None, false),
        false => (pledge_of(cx, opts)?, strict(cx, opts)?),
    };
    if params.is_empty() && dictionary.is_empty() && pledge.is_none() {
        return Ok(Maker::Word(word_of(kind, [0; 4], is_strict)));
    }
    let made = match kind {
        Kind::BrotliCompress => PackBrotli::new(params, dictionary)
            .map(Codec::PackBrotli)
            .ok_or("Initialization failed"),
        Kind::BrotliDecompress => UnpackBrotli::new(&params, dictionary)
            .map(Codec::UnpackBrotli)
            .ok_or("Initialization failed"),
        Kind::ZstdCompress => {
            return match ZstdSettings::new(&params, pledge, &dictionary) {
                Ok(settings) => Ok(Maker::Zstd(Box::new(settings))),
                Err((why, _)) => Err(no_init(cx, why)),
            };
        }
        _ => UnpackZstd::new(&params, &dictionary, is_strict)
            .map(Codec::UnpackZstd)
            .map_err(|e| e.0),
    };
    match made {
        Ok(codec) => Ok(Maker::Codec(Box::new(codec))),
        Err(why) => Err(no_init(cx, why)),
    }
}

/// The checks of `ZlibBase`.
pub(super) fn of_all<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    kind: Kind,
    opts: &Opts<'s>,
) -> JsResult<OfAll<'s>> {
    let ([flush, finish_flush, full_flush], limit) = flushes(kind);
    let most = d.item(cx, It::MaxLength);
    let mut all = OfAll {
        chunk_size: Local::int32(DEFAULT_CHUNK),
        flush: Local::int32(flush),
        finish_flush: Local::int32(finish_flush),
        full_flush: Local::int32(full_flush),
        most_output: most,
        has_some: cx.to_boolean(opts.v),
    };
    if !all.has_some {
        return Ok(all);
    }
    let size = opts.get(cx, Name::ChunkSize)?;
    if let Some(n) = validate::finite(cx, size, "options.chunkSize".into())? {
        if n < MIN_CHUNK {
            let name = "options.chunkSize".into();
            return Err(errors::out_of_range(cx, &name, ">= 64", size));
        }
        all.chunk_size = size;
    }
    let limits = (0.0, f64::from(limit));
    all.flush = range(cx, opts, Name::Flush, limits, all.flush)?;
    all.finish_flush = range(cx, opts, Name::FinishFlush, limits, all.finish_flush)?;
    let limits = (1.0, most.as_number().unwrap_or(f64::MAX));
    all.most_output = range(cx, opts, Name::MaxOutputLength, limits, most)?;
    let v = opts.get(cx, Name::RejectGarbageAfterEnd)?;
    if !v.is_undefined() {
        let v = opts.get(cx, Name::RejectGarbageAfterEnd)?;
        validate::boolean(cx, v, "options.rejectGarbageAfterEnd".into())?;
    }
    Ok(all)
}

/// `if (opts && opts.windowBits === 8) opts.windowBits = 9;` of `DeflateRaw`: zlib has no raw data with that window.
pub(super) fn fix_window<'s>(cx: &mut Cx<'s>, kind: Kind, opts: &mut Opts<'s>) -> JsResult<()> {
    if kind == Kind::DeflateRaw
        && cx.to_boolean(opts.v)
        && opts.get(cx, Name::WindowBits)?.as_number() == Some(8.0)
    {
        cx.put(opts.v, "windowBits", Local::int32(9))?;
        // (what it is now: a program can have made it read-only, for one)
        opts.own = None;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each number of a word comes back.
    #[test]
    fn words() {
        for kind in super::super::KINDS.map(|row| row.kind) {
            for word in [
                word_of(kind, [-1, 0, 1, 0], false),
                word_of(kind, [9, 15, 9, 4], true),
            ] {
                assert_eq!(Kind::of((word & 15) as u8), kind);
                assert!(!matches!(codec_of(word), Maker::Word(_)), "{kind:?}");
            }
        }
        let word = word_of(Kind::Gzip, [9, 15, 9, 4], true);
        assert_eq!(word, 2 | 10 << 4 | 15 << 8 | 9 << 12 | 4 << 16 | 1 << 19);
    }
}

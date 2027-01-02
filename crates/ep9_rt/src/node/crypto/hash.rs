//! `createHash`, `hash`, `getHashes` and the class `Hash`: a port of `lib/internal/crypto/hash.js` of
//! node v24.22.1 and of the class behind it in `src/crypto/crypto_hash.cc` (MIT).
//!
//! ```text
//!  a Hash   { _options, [kHandle]: handle, [kState]: { [kFinalized]: false } }   as node shows it
//!  handle   #pieces, #waiting, #sum, #kind                                        what node has in C++
//!
//!  update(text)  ─► #pieces keeps the string: 1 alone, more in a record; above 1 MiB and at 1,024 pieces
//!  update(view)  ─► its bytes go in at once ─► #sum, the state after all bytes so far ([`digest::STATE`])
//!  digest(enc)   ─► #sum, then #pieces ─► the digest: a Buffer or a text
//!  copy()        ─► a new handle with the same string, or with a copy of #sum
//! ```
//!
//! - The strings wait because most programs add one and ask for the digest: then no state is written. (Many
//!   small pieces hold much more memory than their bytes, so there is an end to it.) They are never joined:
//!   each one is its own UTF-8 text. A view does not wait: its owner can write into it. The bytes of a text in
//!   another encoding wait as an ArrayBuffer, up to 4 KiB of them ([`DECODED`]).
//! - A program can put other functions `update` and `digest` on a handle or on its prototype. So each step reads
//!   the function, as node's code does, and runs here only if it is still the first one ([`own_step`]).
//! - A field of a Hash and of the 2 objects behind it is read at its place while the object has the form of
//!   the model object ([`Item::LikeHash`] ..), else as a property. A program can write each of them.
//! - Only md5, sha1, sha224, sha256, sha384 and sha512. Another function that node has throws an error that
//!   says so.

use ep9_crypto::digest::{Alg, MAX_DIGEST, STATE, Sum};
use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsObject, JsResult, JsStr, JsString, Local, Throw};

use super::args;
use super::calls;
use super::checks::{self, old_kind};
use super::data::Data;
use super::lists::words;
use super::{BytesAt, Item, each_piece};
use crate::node::errors::{self, Code};
use crate::node::{buffer, buffer::Enc, process::is_view};
use crate::web::buffer_source;

pub(super) const FILE: &str = "node:internal/crypto/hash";

/// The strings that wait, at most: their units, and their count.
const FOLD: usize = 1 << 20;
const FOLD_COUNT: u32 = 1024;
/// A string with more units goes into the state before a copy (about 2 blocks of a hash function).
const LONG: usize = 128;
/// More decoded bytes than these do not wait: an ArrayBuffer above 8 KiB gets pages of its own, and each new
/// page is a fault (3 us on some machines).
const DECODED: usize = 4096;

// ---- the names ------------------------------------------------------------------------------------

/// OpenSSL's names of the functions that are here, in the order of `getHashes()`.
const NAMES: &str = "RSA-MD5 RSA-RIPEMD160 RSA-SHA1 RSA-SHA1-2 RSA-SHA224 RSA-SHA256 RSA-SHA3-224 RSA-SHA3-256 \
     RSA-SHA3-384 RSA-SHA3-512 RSA-SHA384 RSA-SHA512 RSA-SHA512/224 RSA-SHA512/256 RSA-SM3 blake2b-512 blake2b512 blake2s-256 \
     blake2s256 id-rsassa-pkcs1-v1_5-with-sha3-224 id-rsassa-pkcs1-v1_5-with-sha3-256 \
     id-rsassa-pkcs1-v1_5-with-sha3-384 id-rsassa-pkcs1-v1_5-with-sha3-512 keccak-224 keccak-256 keccak-384 keccak-512 \
     md4 md5 md5-sha1 md5WithRSAEncryption \
     ripemd ripemd-160 ripemd160 ripemd160WithRSA rmd160 sha-1 sha-224 sha-256 sha-256/192 sha-384 sha-512 sha-512/224 \
     sha-512/256 sha1 sha1WithRSAEncryption sha2-224 sha2-256 sha2-256/192 sha2-384 sha2-512 sha2-512/224 sha2-512/256 sha224 \
     sha224WithRSAEncryption sha256 sha256-192 sha256WithRSAEncryption sha3-224 sha3-256 sha3-384 sha3-512 sha384 \
     sha384WithRSAEncryption sha512 sha512-224 sha512-224WithRSAEncryption sha512-256 sha512-256WithRSAEncryption \
     sha512WithRSAEncryption shake128 shake256 sm3 sm3WithRSAEncryption \
     ssl3-md5 ssl3-sha1";

/// The function that `name` means, in large or small letters; `None` if there is none.
pub(super) fn lookup<'s>(cx: &mut Cx<'s>, name: Local<'s, JsString>) -> JsResult<Option<Alg>> {
    // (no name here is longer than 34)
    let mut lower = [0u8; 40];
    let flat = cx.flatten(name)?;
    let text;
    let units = match cx.json_units(flat) {
        JsStr::Latin1(units) => units,
        JsStr::Utf16(units) => {
            text = String::from_utf16_lossy(units);
            text.as_bytes()
        }
    };
    let len = units.len();
    let start = units.first_chunk::<40>().map_or(units, |start| start);
    if let Some(to) = lower.get_mut(..start.len()) {
        to.copy_from_slice(start);
    }
    lower.make_ascii_lowercase();
    Ok(lower.get(..len).and_then(Alg::of_name))
}

/// `getHashes()`.
fn get_hashes<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(calls::texts(cx, &mut words(NAMES))?.into())
}

// ---- the classes ----------------------------------------------------------------------------------

/// `Hash`, whose parent is the class of `stream.rs`.
pub(super) fn hash_class(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("Hash", 2, new_hash);
    t.method("copy", 1, copy).enumerable().constructs();
    t.method("_transform", 3, transform)
        .enumerable()
        .constructs();
    t.method("_flush", 1, flush).enumerable().constructs();
    t.method("update", 2, update).enumerable().constructs();
    t.method("digest", 1, digest).enumerable().constructs();
}

/// The class of the handle: node's functions in C++, with their names.
pub(super) fn handle_class(t: &mut HostTable) {
    t.function_class("Hash", 0, new_handle);
    t.method("update", 0, handle_update).enumerable();
    t.method("digest", 0, handle_digest).enumerable();
    t.constructor();
}

fn new_handle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(illegal(cx))
}

/// V8's error for a function of C++ whose receiver or argument has another class.
pub(super) fn illegal(cx: &mut Cx<'_>) -> Throw {
    calls::type_error(cx, "Illegal invocation")
}

/// The private fields of a handle, in the order of the model object; their names are the items from
/// [`Item::Fields`] on.
#[derive(Clone, Copy)]
enum Field {
    /// The strings (and ArrayBuffers of decoded strings) that wait: undefined, one, or a record of them.
    Pieces,
    /// The count of the pieces and their units, in one number ([`waiting`]).
    Waiting,
    /// undefined, or an ArrayBuffer with [`Sum::save`].
    Sum,
    /// The hash function, the phase and the length of the digest, in one number ([`Kind`]).
    Kind,
}

/// The phases of a handle: it takes bytes; its digest was read (it can be read again); it is a copy of one
/// whose digest was read, which OpenSSL makes, but neither takes bytes nor gives a digest.
const OPEN: i32 = 0;
const READ: i32 = 1;
const SPENT: i32 = 2;

/// The names of the fields.
pub(super) const FIELDS: [&str; 4] = ["#pieces", "#waiting", "#sum", "#kind"];

/// What [`Field::Kind`] says: the test of a handle reads all of it at once.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Kind {
    alg: Alg,
    /// [`OPEN`], [`READ`] or [`SPENT`].
    phase: i32,
    /// The bytes of the digest, for a function with a length to choose; else 0.
    len: u32,
}

/// The numbers of a length start at this bit: the phase has 2 bits below it, and the function 5.
const LENGTH: u32 = 7;

impl Kind {
    fn new(alg: Alg, len: Option<u32>) -> Kind {
        let len = match alg.is_xof() {
            true => len.unwrap_or(alg.size() as u32),
            false => 0,
        };
        Kind {
            alg,
            phase: OPEN,
            len,
        }
    }

    fn value<'s>(self) -> Local<'s> {
        let low = (self.alg as i32) << 2 | self.phase;
        match self.len < 1 << (31 - LENGTH) {
            true => Local::int32((self.len << LENGTH) as i32 | low),
            false => Local::number(f64::from(self.len) * f64::from(1 << LENGTH) + f64::from(low)),
        }
    }

    fn of(v: Local<'_>) -> Option<Kind> {
        let all = match v.as_int32() {
            Some(n) => i64::from(n),
            None => v.as_number()? as i64,
        };
        let low = (all & ((1 << LENGTH) - 1)) as i32;
        Some(Kind {
            alg: Alg::of_id(low >> 2)?,
            phase: low & 3,
            len: u32::try_from(all >> LENGTH).ok()?,
        })
    }
}

/// The bits of the units in [`Field::Waiting`]. The count of the pieces is above them.
const UNITS: u32 = 21;

/// [`Field::Waiting`] for `count` pieces (at most [`FOLD_COUNT`]) of `units` units, which stay below 2 ** 21: more
/// than [`FOLD`] do not wait. (One field, because each read or write of one is a test of the form of the handle.)
fn waiting<'s>(count: u32, units: usize) -> Local<'s> {
    let units = units.min(FOLD + 1) as u32;
    Local::int32((count << UNITS | units).cast_signed())
}

/// The count and the units of a [`waiting`].
fn count_and_units(both: i32) -> (u32, usize) {
    let both = both.cast_unsigned();
    (both >> UNITS, (both & ((1 << UNITS) - 1)) as usize)
}

/// The values of a new handle.
fn fresh<'s>(kind: Kind) -> [Local<'s>; FIELDS.len()] {
    let (none, zero) = (Local::undefined(), Local::int32(0));
    [none, zero, none, kind.value()]
}

/// The model object of the handles.
pub(super) fn model_values<'s>() -> [Local<'s>; FIELDS.len()] {
    fresh(Kind::new(Alg::Md5, None))
}

/// An object with the fields of a handle.
#[derive(Clone, Copy)]
struct HashHandle<'s> {
    o: Local<'s>,
    data: Data<'s>,
    like: Local<'s, JsObject>,
    /// `o` has the form of `like`. (No code of a program runs while a HashHandle is in use, so it stays.)
    is_plain: bool,
    kind: Kind,
}

impl<'s> HashHandle<'s> {
    /// `None` if `v` is not one.
    fn of(cx: &mut Cx<'s>, data: Data<'s>, v: Local<'s>) -> JsResult<Option<HashHandle<'s>>> {
        let like = data.object(cx, Item::LikeHandle)?;
        let plain = cx.field_of(v, like, Field::Kind as usize);
        let both = match plain {
            Some(both) => both,
            None => {
                let name = data.key(cx, Item::Fields as u64 + Field::Kind as u64)?;
                match cx.private_get(v, name) {
                    Some(both) => both,
                    None => return Ok(None),
                }
            }
        };
        let Some(kind) = Kind::of(both) else {
            return Err(broken(cx));
        };
        Ok(Some(HashHandle {
            o: v,
            data,
            like,
            is_plain: plain.is_some(),
            kind,
        }))
    }

    /// A new one with the fields `values`.
    fn make(
        cx: &mut Cx<'s>,
        data: Data<'s>,
        values: [Local<'s>; FIELDS.len()],
    ) -> JsResult<Local<'s>> {
        let like = data.object(cx, Item::LikeHandle)?;
        match cx.new_object_from(like, &values) {
            Some(o) => Ok(o.into()),
            None => Err(broken(cx)),
        }
    }

    fn get(self, cx: &mut Cx<'s>, field: Field) -> JsResult<Local<'s>> {
        let v = match self.is_plain {
            true => cx.field_of(self.o, self.like, field as usize),
            false => {
                let name = self.data.key(cx, Item::Fields as u64 + field as u64)?;
                cx.private_get(self.o, name)
            }
        };
        v.ok_or_else(|| broken(cx))
    }

    fn set(self, cx: &mut Cx<'s>, field: Field, v: Local<'s>) -> JsResult<()> {
        let done = match self.is_plain {
            true => cx.set_field_of(self.o, self.like, field as usize, v),
            false => {
                let name = self.data.key(cx, Item::Fields as u64 + field as u64)?;
                cx.private_set(self.o, name, v)
            }
        };
        if done { Ok(()) } else { Err(broken(cx)) }
    }

    /// The count of the pieces, and their units.
    fn waiting(self, cx: &mut Cx<'s>) -> JsResult<(u32, usize)> {
        let both = self.get(cx, Field::Waiting)?;
        Ok(count_and_units(both.as_int32().unwrap_or(0)))
    }

    fn is_open(self) -> bool {
        self.kind.phase == OPEN
    }

    /// The buffer of the state, if there is one.
    fn state(self, cx: &mut Cx<'s>) -> JsResult<Option<Local<'s, JsObject>>> {
        Ok(self.get(cx, Field::Sum)?.as_object())
    }

    /// The sum of the state `state` alone.
    fn load(self, cx: &mut Cx<'s>, state: Option<Local<'s, JsObject>>) -> JsResult<Sum> {
        let alg = self.kind.alg;
        let Some(state) = state else {
            return Ok(Sum::new(alg));
        };
        match cx.fill_buffer_bytes(state, 0, STATE as u64, |bytes| Sum::load(alg, bytes))? {
            Some(sum) => Ok(sum),
            None => Err(broken(cx)),
        }
    }

    /// The state, and the count of the pieces.
    fn parts(self, cx: &mut Cx<'s>) -> JsResult<(Option<Local<'s, JsObject>>, u32)> {
        Ok((self.state(cx)?, self.waiting(cx)?.0))
    }

    /// The sum so far, of the [`HashHandle::parts`]: the state, then the pieces.
    fn sum(
        self,
        cx: &mut Cx<'s>,
        (state, count): (Option<Local<'s, JsObject>>, u32),
    ) -> JsResult<Sum> {
        let mut sum = self.load(cx, state)?;
        if count == 0 {
            return Ok(sum);
        }
        let pieces = self.get(cx, Field::Pieces)?;
        match pieces.as_array() {
            None => add_piece(cx, pieces, &mut sum)?,
            Some(list) => {
                for i in 0..u64::from(count) {
                    let piece = cx.dense_element(list, i).unwrap_or(Local::undefined());
                    add_piece(cx, piece, &mut sum)?;
                }
            }
        }
        Ok(sum)
    }

    /// Puts the pieces, the bytes of `last`, and `bytes` into the state.
    fn fold(self, cx: &mut Cx<'s>, last: Option<BytesAt<'s>>, bytes: &[u8]) -> JsResult<()> {
        let (state, count) = self.parts(cx)?;
        let mut sum = self.sum(cx, (state, count))?;
        if let Some(last) = last {
            each_piece(cx, last, &mut |bytes| sum.update(bytes))?;
        }
        sum.update(bytes);
        match state {
            Some(state) => cx.write_buffer_bytes(state, 0, &sum.save())?,
            None => {
                let state = cx.new_array_buffer_with(Local::null(), &sum.save())?;
                self.set(cx, Field::Sum, state.into())?;
            }
        }
        if count != 0 {
            self.set(cx, Field::Pieces, Local::undefined())?;
            self.set(cx, Field::Waiting, Local::int32(0))?;
        }
        Ok(())
    }

    /// Keeps `piece`, a string or an ArrayBuffer that nobody else has, of `size` units (not 0).
    fn keep(self, cx: &mut Cx<'s>, piece: Local<'s>, size: usize) -> JsResult<()> {
        let (count, units) = self.waiting(cx)?;
        match count {
            0 => self.set(cx, Field::Pieces, piece)?,
            1 => {
                let first = self.get(cx, Field::Pieces)?;
                let list = cx.new_record(&[first, piece]);
                self.set(cx, Field::Pieces, list.into())?;
            }
            n => match self.get(cx, Field::Pieces)?.as_array() {
                Some(list) => cx.put_element(list, u64::from(n), piece, 0)?,
                None => return Err(broken(cx)),
            },
        }
        let (count, units) = (count + 1, units.saturating_add(size));
        self.set(cx, Field::Waiting, waiting(count, units))?;
        if units > FOLD || count == FOLD_COUNT {
            self.fold(cx, None, &[])?;
        }
        Ok(())
    }

    /// The values of a copy.
    fn copied(self, cx: &mut Cx<'s>) -> JsResult<[Local<'s>; FIELDS.len()]> {
        if !self.is_open() {
            return Ok(fresh(Kind {
                phase: SPENT,
                ..self.kind
            }));
        }
        // A list of pieces is not copied: both go on from the state after it. Nor is a long piece: a program
        // that makes many copies of one start would hash it again for each.
        let (count, units) = self.waiting(cx)?;
        if count > 1 || units > LONG {
            self.fold(cx, None, &[])?;
        }
        let mut values = fresh(self.kind);
        for field in [Field::Pieces, Field::Waiting] {
            if let Some(to) = values.get_mut(field as usize) {
                *to = self.get(cx, field)?;
            }
        }
        let state = self.state(cx)?;
        if state.is_some() {
            let bytes = self.load(cx, state)?.save();
            let state = cx.new_array_buffer_with(Local::null(), &bytes)?;
            if let Some(to) = values.get_mut(Field::Sum as usize) {
                *to = state.into();
            }
        }
        Ok(values)
    }
}

/// An object of this file has not the form that this file gave it.
#[cold]
pub(super) fn broken(cx: &mut Cx<'_>) -> Throw {
    calls::type_error(cx, "ep9_rt: this is not the state of a hash")
}

/// Adds the bytes of `piece` to `sum`: a string as UTF-8, or a view. Another value has none.
pub(super) fn add_piece<'s>(cx: &mut Cx<'s>, piece: Local<'s>, sum: &mut Sum) -> JsResult<()> {
    if let Some(text) = piece.as_string() {
        let flat = cx.flatten(text)?;
        if let JsStr::Latin1(b) = cx.json_units(flat)
            && b.is_ascii()
        {
            sum.update(b);
        } else {
            sum.update(&buffer::utf8_bytes(cx, text)?);
        }
        return Ok(());
    }
    match buffer_source(cx, piece)? {
        Some(place) => each_piece(cx, place, &mut |bytes| sum.update(bytes)),
        None => Ok(()),
    }
}

/// An error of OpenSSL as node gives it: the number, the reason, and the end of the code.
pub(super) fn openssl(cx: &mut Cx<'_>, number: &str, reason: &str, code: &str) -> Throw {
    const LIBRARY: &str = "digital envelope routines";
    let text = format!("error:{number}:{LIBRARY}::{reason}");
    let t = calls::error(cx, &text);
    let e = match cx.catch_exception(t) {
        Ok(e) => e,
        Err(t) => return t,
    };
    let code = format!("ERR_OSSL_EVP_{code}");
    if let Some(o) = e.as_object() {
        for (key, text) in [("library", LIBRARY), ("reason", reason), ("code", &code)] {
            let done = match calls::text(cx, text) {
                Ok(text) => calls::add(cx, o, key, text),
                Err(t) => Err(t),
            };
            if let Err(t) = done {
                return t;
            }
        }
    }
    cx.throw(e)
}

// ---- new Hash -------------------------------------------------------------------------------------

/// `new Hash(algorithm, options)`; a call with no `new` makes one too.
fn new_hash<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    // (`createHash` gives the record as its sign: no program has it)
    if !args.get(2).is_same_bits(&data.value()) {
        args::warn_once(cx, "DEP0179", "crypto.Hash constructor is deprecated.")?;
    }
    let target = match nt.as_object() {
        Some(target) => target,
        None => data.object(cx, Item::Hash)?,
    };
    let proto = cx.get_prototype_from_constructor(target, IntrinsicId::ObjectPrototype)?;
    let handle = start(cx, data, args.get(0), args.get(1))?;
    made(cx, data, proto, handle, args.get(1))
}

/// node's steps up to `this[kHandle]`: the handle.
fn start<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    algorithm: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = data.object(cx, Item::Keep)?;
    let is_copy = is_handle(cx, data, algorithm)?;
    if !is_copy {
        checks::string(cx, algorithm, "algorithm")?;
    }
    let mut length = None;
    if options.is_object() && !options.is_callable() {
        let v = calls::read(cx, options, "outputLength")?;
        if !v.is_undefined() {
            length = Some(checks::uint32(cx, v, "options.outputLength")?);
        }
    }
    let mut is_custom = false;
    if !is_copy && !options.is_undefined_or_null() {
        is_custom = custom(cx, k, options)?;
    }
    let values = match algorithm.as_string() {
        Some(name) => match lookup(cx, name)? {
            Some(alg) if !is_custom => {
                check_length(cx, alg, length)?;
                fresh(Kind::new(alg, length))
            }
            _ => return Err(calls::error(cx, "Digest method not supported")),
        },
        None => {
            let Some(from) = HashHandle::of(cx, data, algorithm)? else {
                return Err(illegal(cx));
            };
            check_length(cx, from.kind.alg, length)?;
            let mut values = from.copied(cx)?;
            // (a copy has the length of its own options, or the usual one: not that of the first)
            if from.kind.alg.is_xof()
                && let Some(to) = values.get_mut(Field::Kind as usize)
                && let Some(kind) = Kind::of(*to)
            {
                let len = Kind::new(kind.alg, length).len;
                *to = Kind { len, ..kind }.value();
            }
            values
        }
    };
    HashHandle::make(cx, data, values)
}

/// Only SHAKE has a length to choose.
fn check_length(cx: &mut Cx<'_>, alg: Alg, length: Option<u32>) -> JsResult<()> {
    match length {
        Some(n) if n as usize != alg.size() && !alg.is_xof() => Err(openssl(
            cx,
            "030000B2",
            "not XOF or invalid length",
            "NOT_XOF_OR_INVALID_LENGTH",
        )),
        _ => Ok(()),
    }
}

/// `v instanceof` the class of the handles.
fn is_handle<'s>(cx: &mut Cx<'s>, data: Data<'s>, v: Local<'s>) -> JsResult<bool> {
    let Some(mut o) = v.as_object() else {
        return Ok(false);
    };
    let class = data.object(cx, Item::HandleProto)?;
    // (`hops`: proxies can make a chain with no end; then this step throws, as in V8)
    let mut hops = 0;
    while let Some(up) = cx.prototype_walk_step(o, &mut hops)?.as_object() {
        if up.is_same_bits(&class) {
            return Ok(true);
        }
        o = up;
    }
    Ok(false)
}

/// Whether `options` has a `functionName` or a `customization` (of cSHAKE), after node's checks of them.
fn custom<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, options: Local<'s>) -> JsResult<bool> {
    let mut found = false;
    for name in ["options.functionName", "options.customization"] {
        let v = calls::read(cx, options, name.trim_start_matches("options."))?;
        if v.is_undefined() {
            continue;
        }
        found = true;
        let v = match v.as_string() {
            Some(text) => {
                let bytes = buffer::utf8_bytes(cx, text)?;
                buffer::new_buffer(cx, k, &bytes)?
            }
            None => v,
        };
        let Some(place) = buffer_source(cx, v)? else {
            let want = ["string", "ArrayBuffer", "Buffer", "TypedArray", "DataView"];
            return Err(checks::invalid_arg_type(cx, name, &want, v));
        };
        let mut has_zero = false;
        each_piece(cx, place, &mut |bytes| has_zero |= bytes.contains(&0))?;
        if has_zero {
            let reason = Some("must not contain NUL bytes");
            return Err(checks::invalid_arg_value(cx, name, v, reason));
        }
    }
    Ok(found)
}

/// A Hash with the prototype `proto`: node's 3 writes.
fn made<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    proto: Local<'s, JsObject>,
    handle: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    let like = data.object(cx, Item::LikeState)?;
    let Some(state) = cx.new_object_from(like, &[Local::boolean(false)]) else {
        return Err(broken(cx));
    };
    let keys = [
        data.key(cx, Item::KeyHandle)?,
        data.key(cx, Item::KeyState)?,
        data.key(cx, Item::KeyOptions)?,
    ];
    if proto.is_same_bits(&data.item(cx, Item::HashProto))
        // (a program can put a setter, or a property that nobody can write, on a prototype)
        && keys.iter().all(|key| cx.reads_undefined(proto, *key))
    {
        let like = data.object(cx, Item::LikeHash)?;
        if let Some(hash) = cx.new_object_from(like, &[handle, state.into(), options]) {
            return Ok(hash.into());
        }
    }
    let hash = cx.new_object_with_proto(proto);
    for (key, v) in keys.into_iter().zip([handle, state.into(), options]) {
        cx.put(hash, key, v)?;
    }
    Ok(hash.into())
}

/// `createHash(algorithm, options)`.
fn create_hash<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let class = data.object(cx, Item::Hash)?;
    let (algorithm, options) = (args.get(0), args.get(1));
    if options.is_undefined()
        && let Some(name) = algorithm.as_string()
        && let Ok(Some(alg)) = known(cx, name)
    {
        let proto = cx.get_prototype_from_constructor(class, IntrinsicId::ObjectPrototype)?;
        let handle = HashHandle::make(cx, data, fresh(Kind::new(alg, None)))?;
        return made(cx, data, proto, handle, options);
    }
    // (an error has the line of `new Hash` too)
    calls::construct(cx, class.into(), &[algorithm, options, data.value()])
}

/// The function with the short name `name`; `Ok(None)` says nothing.
fn known<'s>(cx: &mut Cx<'s>, name: Local<'s, JsString>) -> JsResult<Option<Alg>> {
    if cx.string_len(name) > 6 {
        return Ok(None);
    }
    let flat = cx.flatten(name)?;
    Ok(match cx.json_units(flat) {
        JsStr::Latin1(name) => Alg::of_short(name).filter(|alg| !alg.is_xof()),
        JsStr::Utf16(_) => None,
    })
}

// ---- the methods ----------------------------------------------------------------------------------

/// The places of the fields in the model object of a Hash.
pub(super) const AT_HANDLE: usize = 0;
pub(super) const AT_STATE: usize = 1;

/// The model objects of a Hash and of its state.
fn models<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<[Local<'s, JsObject>; 2]> {
    let hash = data.object(cx, Item::LikeHash)?;
    Ok([hash, data.object(cx, Item::LikeState)?])
}

/// `this[kState]`; an error if its `[kFinalized]` is true.
pub(super) fn open_state<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    [like, like_state]: [Local<'s, JsObject>; 2],
    this: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = match cx.field_of(this, like, AT_STATE) {
        Some(state) => state,
        None => {
            let key = data.key(cx, Item::KeyState)?;
            calls::read_key(cx, this, key)?
        }
    };
    let finalized = match cx.field_of(state, like_state, 0) {
        Some(finalized) => finalized,
        None => {
            let key = data.key(cx, Item::KeyFinalized)?;
            calls::read_key(cx, state, key)?
        }
    };
    if cx.to_boolean(finalized) {
        return Err(errors::throw_with(cx, Code::CryptoHashFinalized, &[]));
    }
    Ok(state)
}

/// `this[kHandle]`, with the model object of a Hash.
fn handle_of<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    like: Local<'s, JsObject>,
    this: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(handle) = cx.field_of(this, like, AT_HANDLE) {
        return Ok(handle);
    }
    let key = data.key(cx, Item::KeyHandle)?;
    calls::read_key(cx, this, key)
}

/// The functions of `this[kHandle]`, as V8 names them in the error for a value that is none.
const UPDATE: &str = "this[kHandle].update";
const DIGEST: &str = "this[kHandle].digest";

/// The function with the name `name` of the handle `v`.
fn step_of<'s>(cx: &mut Cx<'s>, data: Data<'s>, v: Local<'s>, name: Item) -> JsResult<Local<'s>> {
    let name = data.key(cx, name)?;
    calls::read_key(cx, v, name)
}

/// The handle `v`, if a call of its function `f` is a step of this file: `f` is the function `first`, and `v` has
/// the fields.
fn own_step<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
    f: Local<'s>,
    first: Item,
) -> JsResult<Option<HashHandle<'s>>> {
    match f.is_same_bits(&data.item(cx, first)) {
        true => HashHandle::of(cx, data, v),
        false => Ok(None),
    }
}

/// `hash.copy(options)`.
fn copy<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let likes = models(cx, data)?;
    open_state(cx, data, likes, this)?;
    let handle = handle_of(cx, data, likes[0], this)?;
    let class = data.object(cx, Item::Hash)?;
    calls::construct(cx, class.into(), &[handle, args.get(0), data.value()])
}

/// `hash.update(data, encoding)`.
fn update<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let likes = models(cx, data)?;
    open_state(cx, data, likes, this)?;
    let (chunk, encoding) = (args.get(0), args.get(1));
    if let Some(text) = chunk.as_string() {
        if !encoding.is_undefined() {
            check_encoding(cx, text, encoding)?;
        }
    } else if !is_view(cx, chunk) {
        return Err(no_chunk(cx, chunk));
    }
    let handle = handle_of(cx, data, likes[0], this)?;
    if !feed(cx, data, handle, chunk, encoding)? {
        return Err(errors::throw_with(cx, Code::CryptoHashUpdateFailed, &[]));
    }
    Ok(this)
}

pub(super) fn no_chunk<'s>(cx: &mut Cx<'s>, chunk: Local<'s>) -> Throw {
    let want = ["string", "Buffer", "TypedArray", "DataView"];
    checks::invalid_arg_type(cx, "data", &want, chunk)
}

/// `validateEncoding`: a text of an odd length is no hex. `encoding` is any value but undefined.
pub(super) fn check_encoding<'s>(
    cx: &mut Cx<'s>,
    text: Local<'s, JsString>,
    encoding: Local<'s>,
) -> JsResult<()> {
    let is_hex = if encoding.is_null() {
        false
    } else if encoding.is_string() {
        buffer::name_enc(cx, encoding)? == Some(Enc::Hex)
    } else {
        // (`normalizeEncoding` of a value that is no string: the length says which names it can be)
        let len = calls::read(cx, encoding, "length")?
            .as_number()
            .unwrap_or(0.0);
        if (3.0..=9.0).contains(&len) && len.trunc() == len {
            let name = cx.to_string(encoding)?;
            len == 3.0 && buffer::name_enc(cx, name.into())? == Some(Enc::Hex)
        } else {
            false
        }
    };
    let len = cx.string_len(text);
    if is_hex && !len.is_multiple_of(2) {
        let reason = format!("is invalid for data of length {len}");
        return Err(checks::invalid_arg_value(
            cx,
            "encoding",
            encoding,
            Some(&reason),
        ));
    }
    Ok(())
}

/// `v.update(chunk, encoding)` of node for the handle `v`, as a boolean.
fn feed<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
    chunk: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<bool> {
    let f = step_of(cx, data, v, Item::KeyUpdate)?;
    if let Some(handle) = own_step(cx, data, v, f, Item::FirstUpdate)? {
        return take(cx, handle, chunk, encoding);
    }
    let done = calls::call_as(cx, f, v, UPDATE, &[chunk, encoding])?;
    Ok(cx.to_boolean(done))
}

/// `update(chunk, encoding)` of the handle: false for bytes after the digest was read. (OpenSSL takes no bytes at
/// any time.)
fn take<'s>(
    cx: &mut Cx<'s>,
    handle: HashHandle<'s>,
    chunk: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<bool> {
    let Some(text) = chunk.as_string() else {
        if !is_view(cx, chunk) {
            return Err(no_chunk(cx, chunk));
        }
        // (a detached view has 0 bytes)
        return match buffer_source(cx, chunk)? {
            Some(place) if place.2 != 0 => {
                if !handle.is_open() {
                    return Ok(false);
                }
                handle.fold(cx, Some(place), &[])?;
                Ok(true)
            }
            _ => Ok(true),
        };
    };
    // A string stays as it is: the hash function takes its UTF-8 bytes. The bytes of another encoding wait in an
    // ArrayBuffer, or go in at once if there are many. No code of a program runs here: node calls no `Buffer.from`, which a program can replace.
    let (mut piece, mut size) = (chunk, cx.string_len(text));
    if let Some(enc) = buffer::name_enc(cx, encoding)?
        && enc != Enc::Utf8
    {
        let bytes = buffer::text_bytes(cx, text, enc)?;
        size = bytes.len();
        if size > DECODED {
            let is_open = handle.is_open();
            if is_open {
                handle.fold(cx, None, &bytes)?;
            }
            return Ok(is_open);
        }
        piece = cx.new_array_buffer_with(Local::null(), &bytes)?.into();
    }
    if size == 0 {
        return Ok(true);
    }
    if !handle.is_open() {
        return Ok(false);
    }
    handle.keep(cx, piece, size)?;
    Ok(true)
}

/// The form of a digest.
#[derive(Clone, Copy)]
pub(super) enum Out {
    Buffer,
    Text(Enc),
}

impl Out {
    /// The form with the name `name`: another name than one of an encoding is a Buffer.
    pub(super) fn of<'s>(cx: &mut Cx<'s>, name: Local<'s>) -> JsResult<Out> {
        Ok(match buffer::name_enc(cx, name)? {
            Some(enc) => Out::Text(enc),
            None => Out::Buffer,
        })
    }
}

/// The digest of `sum`, with the length `len` if its function has a length to choose.
fn give_sum<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    sum: Sum,
    len: u32,
    out: Out,
) -> JsResult<Local<'s>> {
    if sum.alg().is_xof() {
        let mut bytes: Vec<u8> = vec![0u8; len as usize];
        sum.finish_into(&mut bytes);
        return give(cx, k, &bytes, out);
    }
    let (bytes, size) = sum.finish();
    give(cx, k, bytes.get(..size).unwrap_or_default(), out)
}

/// The bytes in the form `out`.
pub(super) fn give<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    bytes: &[u8],
    out: Out,
) -> JsResult<Local<'s>> {
    match out {
        Out::Buffer => buffer::new_buffer(cx, k, bytes),
        Out::Text(Enc::Hex) if bytes.len() <= MAX_DIGEST => {
            let digit = |d: u8| if d < 10 { b'0' + d } else { b'a' + d - 10 };
            let mut text = [0u8; 2 * MAX_DIGEST];
            for (to, b) in text.as_chunks_mut::<2>().0.iter_mut().zip(bytes) {
                *to = [digit(b >> 4), digit(b & 15)];
            }
            let text = text.get(..2 * bytes.len()).unwrap_or_default();
            Ok(cx.new_string_latin1(text)?.into())
        }
        Out::Text(enc) => buffer::bytes_text(cx, bytes.to_vec(), enc),
    }
}

/// `f.call(v, ...args)`, where `f` is the function `digest` of the handle `v`: the argument is the encoding.
fn finish<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
    f: Local<'s>,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    match own_step(cx, data, v, f, Item::FirstDigest)? {
        Some(handle) => {
            let encoding = args.first().copied().unwrap_or(Local::undefined());
            read(cx, handle, encoding)
        }
        None => calls::call_as(cx, f, v, DIGEST, args),
    }
}

/// `digest(encoding)` of the handle. A second one gives the same: the pieces and the state stay.
fn read<'s>(cx: &mut Cx<'s>, handle: HashHandle<'s>, encoding: Local<'s>) -> JsResult<Local<'s>> {
    let out = Out::of(cx, encoding)?;
    if handle.kind.phase == SPENT {
        return Err(openssl(cx, "030000BC", "final error", "FINAL_ERROR"));
    }
    let parts = handle.parts(cx)?;
    let sum = handle.sum(cx, parts)?;
    let phase = READ;
    handle.set(
        cx,
        Field::Kind,
        Kind {
            phase,
            ..handle.kind
        }
        .value(),
    )?;
    let k = handle.data.object(cx, Item::Keep)?;
    give_sum(cx, k, sum, handle.kind.len, out)
}

/// `hash.digest(outputEncoding)`.
fn digest<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let likes = models(cx, data)?;
    let state = open_state(cx, data, likes, this)?;
    let handle = handle_of(cx, data, likes[0], this)?;
    let f = step_of(cx, data, handle, Item::KeyDigest)?;
    let mut encoding = args.get(0);
    if !encoding.is_string() && cx.to_boolean(encoding) {
        // (node: an explicit conversion of truthy values for backward compatibility. It runs code of a program,
        // after the reads of `this[kHandle]` and of its function, and before the call.)
        encoding = cx.to_string(encoding)?.into();
    }
    let sum = finish(cx, data, handle, f, &[encoding])?;
    let yes = Local::boolean(true);
    if !cx.set_field_of(state, likes[1], 0, yes) {
        let key = data.key(cx, Item::KeyFinalized)?;
        cx.put(state, key, yes)?;
    }
    old_kind(cx, nt, sum)
}

/// `hash._transform(chunk, encoding, callback)` of the stream.
fn transform<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let like = data.object(cx, Item::LikeHash)?;
    let handle = handle_of(cx, data, like, this)?;
    let done = feed(cx, data, handle, args.get(0), args.get(1))?;
    let callback = args.get(2);
    if !done {
        let e = checks::error_of(cx, Code::CryptoHashUpdateFailed)?;
        let v = calls::call_as(cx, callback, Local::undefined(), "callback", &[e])?;
        return old_kind(cx, nt, v);
    }
    calls::call_as(cx, callback, Local::undefined(), "callback", &[])?;
    old_kind(cx, nt, Local::undefined())
}

/// `hash._flush(callback)` of the stream.
fn flush<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let push = calls::read(cx, this, "push")?;
    let like = data.object(cx, Item::LikeHash)?;
    let handle = handle_of(cx, data, like, this)?;
    let f = step_of(cx, data, handle, Item::KeyDigest)?;
    let sum = finish(cx, data, handle, f, &[])?;
    calls::call_as(cx, push, this, "this.push", &[sum])?;
    calls::call_as(cx, args.get(0), Local::undefined(), "callback", &[])?;
    old_kind(cx, nt, Local::undefined())
}

/// `update` of the handle itself.
fn handle_update<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let Some(handle) = HashHandle::of(cx, data, this)? else {
        return Err(illegal(cx));
    };
    let done = take(cx, handle, args.get(0), args.get(1))?;
    Ok(Local::boolean(done))
}

/// `digest` of the handle itself.
fn handle_digest<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let Some(handle) = HashHandle::of(cx, data, this)? else {
        return Err(illegal(cx));
    };
    read(cx, handle, args.get(0))
}

// ---- crypto.hash ----------------------------------------------------------------------------------

/// `hash(algorithm, input, options)`.
pub(super) fn one_shot<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let k = data.object(cx, Item::Keep)?;
    let (algorithm, input, options) = (args.get(0), args.get(1), args.get(2));
    let name = checks::string(cx, algorithm, "algorithm")?;
    if !input.is_string() && !is_view(cx, input) {
        let want = ["Buffer", "TypedArray", "DataView", "string"];
        return Err(checks::invalid_arg_type(cx, "input", &want, input));
    }
    let mut encoding = Local::undefined();
    let mut length = Local::undefined();
    let mut is_custom = false;
    if options.is_string() {
        encoding = options;
    } else if !options.is_undefined() {
        let options = checks::object(cx, options, "options")?;
        length = calls::read(cx, options.into(), "outputLength")?;
        encoding = calls::read(cx, options.into(), "outputEncoding")?;
        is_custom = custom(cx, k, options.into())?;
    }
    let out = match encoding.is_undefined_or_null() {
        true => Out::Text(Enc::Hex),
        false => {
            let text = checks::string(cx, encoding, "outputEncoding")?;
            match buffer::name_enc(cx, encoding)? {
                Some(enc) => Out::Text(enc),
                None if cx.string_len(text) == 0 => Out::Text(Enc::Utf8),
                None if cx.to_rust_string(text)?.eq_ignore_ascii_case("buffer") => Out::Buffer,
                None => {
                    let name = "outputEncoding";
                    return Err(checks::invalid_arg_value(cx, name, encoding, None));
                }
            }
        }
    };
    let length = match length.is_undefined() {
        true => None,
        false => Some(checks::uint32(cx, length, "outputLength")?),
    };
    let alg = match lookup(cx, name)? {
        Some(alg) => alg,
        None => {
            let name = cx.to_rust_string(name)?;
            let text = format!("Digest method {name} is not supported");
            return Err(calls::error(cx, &text));
        }
    };
    if is_custom {
        return Err(calls::error(cx, "Digest options are not supported"));
    }
    if let Some(n) = length
        && n as usize != alg.size()
        && !alg.is_xof()
    {
        let name = cx.to_rust_string(name)?;
        let text = format!("Output length {n} is invalid for {name}, which does not support XOF");
        return Err(calls::error(cx, &text));
    }
    let mut sum = Sum::new(alg);
    add_piece(cx, input, &mut sum)?;
    let v = give_sum(cx, k, sum, Kind::new(alg, length).len, out)?;
    old_kind(cx, nt, v)
}

pub(super) const FUNCTIONS: [(&str, u32, ep9_vm::HostFn); 2] =
    [("createHash", 2, create_hash), ("getHashes", 0, get_hashes)];

#[cfg(test)]
mod tests {
    use super::*;

    /// `getHashes()` has each name once, in the order of `Array.prototype.sort`, and each is a function.
    #[test]
    fn the_names_are_sorted_and_known() {
        let names = || NAMES.split(' ').filter(|name| !name.is_empty());
        assert_eq!(names().count(), 76);
        assert!(names().is_sorted_by(|a, b| a < b));
        for name in names() {
            assert!(name.len() <= 40 && name.is_ascii());
            let lower = name.to_ascii_lowercase();
            assert!(Alg::of_name(lower.as_bytes()).is_some(), "{name}");
        }
        for name in [
            "",
            "md",
            "rsa-",
            "rsa-md4",
            "rsa-blake2b512",
            "rsa-keccak-256",
            "constructor",
            "withrsaencryption",
            "rsa-md5withrsaencryption",
        ] {
            assert!(Alg::of_name(name.as_bytes()).is_none(), "{name}");
        }
    }

    /// The largest count and more units than can wait are still 2 numbers.
    #[test]
    fn the_count_and_the_units_fit_in_one_number() {
        for count in [0, 1, FOLD_COUNT - 1, FOLD_COUNT] {
            for units in [0, 1, LONG, FOLD, FOLD + 1, usize::MAX] {
                let both = waiting(count, units).as_int32().map(count_and_units);
                assert_eq!(both, Some((count, units.min(FOLD + 1))));
            }
        }
    }

    #[test]
    fn a_kind_is_one_number() {
        assert_eq!(FIELDS.len(), Field::Kind as usize + 1);
        for alg in (0..).map_while(Alg::of_id) {
            for phase in [OPEN, READ, SPENT] {
                for len in [0, 16, (1 << 24) - 1, 1 << 24, u32::MAX] {
                    let kind = Kind { alg, phase, len };
                    assert_eq!(Kind::of(kind.value()), Some(kind));
                }
            }
        }
    }
}

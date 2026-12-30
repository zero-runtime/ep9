//! The classes `TextEncoder` and `TextDecoder` as host functions (a port of node v24.22.1's
//! `lib/internal/encoding.js`, MIT). No JS file runs for them.
//!
//! ```text
//!  make ─► a record of the symbols, keys and model objects (enum Item) = the closure data
//!       ─► Cx::new_host_class(text_encoder), (text_decoder)
//!  an object of a class: node's own symbol properties, which a program can list
//!    TextEncoder  { [encoder]: true }
//!    TextDecoder  { [decoder]: true, [flags], [encoding], [kIgnoreBOM], [kFatal], [state], [encoding id] }
//!  a method:  brand check (this[encoder] === true) ─► node's checks, in node's order ─► the steps
//! ```
//!
//! | Way | When | What |
//! |---|---|---|
//! | short | the object has the shape of the model object of its class (a new object that nobody changed) | a field is one load behind one test |
//! | long | any other object: a subclass, more properties, a frozen object, a proxy | the `[[Get]]` and `[[Set]]` of node, one by one |
//!
//! Both give the same: a program can write each symbol property, so nothing here trusts a value.

use ep9_vm::{
    Args, Cx, HostForm, HostTable, JsKey, JsObject, JsResult, Local, Throw, WellKnownSymbol,
};

use super::super::class_data::Data;
use super::super::class_errors::{
    BAD_ARG, Code, INSPECT, MIXED_BIGINT, bad_arg, binding_error, coded, constructor_of,
    invalid_this, no_new, push, push_value, too_deep, units,
};
use super::{
    Decoded, FLAG_FATAL, FLAG_IGNORE_BOM, FLAG_STREAM, decode_step, encode_into, encode_string,
    encoding_of_id, encoding_of_label,
};

/// The names of the encodings with a decoder, by their id, and the items that hold them as strings.
const NAMES: [&str; 3] = ["utf-8", "utf-16le", "utf-16be"];
const TEXTS: [Item; 3] = [Item::Utf8, Item::Utf16Le, Item::Utf16Be];

/// What a stack trace names for the functions, as node.
const FILE: &str = "node:internal/encoding";

/// The bit "BOM seen" of `codec::State::pack`.
const BOM_SEEN: u32 = 1 << 26;

/// The items of the record. First the symbols of a decoder, in the order of its properties.
#[derive(Clone, Copy)]
enum Item {
    Decoder,
    Flags,
    Encoding,
    IgnoreBom,
    Fatal,
    State,
    Id,
    Encoder,
    /// The model objects of the 2 classes and of the result of `encodeInto`.
    LikeEncoder,
    LikeDecoder,
    LikeInto,
    EncoderProto,
    DecoderProto,
    DecoderClass,
    /// The texts of [`NAMES`], in this order.
    Utf8,
    Utf16Le,
    Utf16Be,
    KeyStream,
    KeyFatal,
    KeyIgnoreBom,
}

const ITEMS: usize = Item::KeyIgnoreBom as usize + 1;

/// The index of the property of a decoder with the symbol `field`.
#[inline(always)]
const fn place(field: Item) -> usize {
    field as usize
}

/// The symbols of a decoder with their descriptions, in the order of its properties.
const FIELDS: [(Item, &str); 7] = [
    (Item::Decoder, "decoder"),
    (Item::Flags, "flags"),
    (Item::Encoding, "encoding"),
    (Item::IgnoreBom, "kIgnoreBOM"),
    (Item::Fatal, "kFatal"),
    (Item::State, "state"),
    (Item::Id, "encoding id"),
];

fn text_encoder(t: &mut HostTable) {
    t.file(FILE);
    t.class("TextEncoder", 0, new_encoder);
    t.getter("encoding", encoder_encoding)
        .enumerable()
        .short_getter::<EncoderEncoding>();
    t.method("encode", 0, encode).enumerable();
    t.method("encodeInto", 2, encode_into_method).enumerable();
    t.method(INSPECT, 2, encoder_inspect);
    t.text(WellKnownSymbol::TO_STRING_TAG, "TextEncoder");
}

fn text_decoder(t: &mut HostTable) {
    t.file(FILE);
    t.class("TextDecoder", 0, new_decoder);
    t.method("decode", 0, decode).enumerable();
    t.getter("encoding", decoder_encoding)
        .enumerable()
        .short_getter::<DecoderEncoding>();
    t.getter("fatal", decoder_fatal)
        .enumerable()
        .short_getter::<DecoderFlag<FLAG_FATAL>>();
    t.getter("ignoreBOM", decoder_ignore_bom)
        .enumerable()
        .short_getter::<DecoderFlag<FLAG_IGNORE_BOM>>();
    t.method(INSPECT, 2, decoder_inspect);
    t.text(WellKnownSymbol::TO_STRING_TAG, "TextDecoder");
}

/// The record `{ TextEncoder, TextDecoder }` (the bootstrap).
pub(super) fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let data = Data::new::<ITEMS>(cx);
    for (item, text) in FIELDS.into_iter().chain([(Item::Encoder, "encoder")]) {
        let text = cx.new_string(text)?;
        let symbol = cx.new_symbol(text)?;
        data.put(cx, item as u64, symbol)?;
    }
    for (item, text) in TEXTS.into_iter().zip(NAMES) {
        let text = cx.key(text);
        data.put(cx, item as u64, text.value())?;
    }
    for (item, text) in [
        (Item::KeyStream, "stream"),
        (Item::KeyFatal, "fatal"),
        (Item::KeyIgnoreBom, "ignoreBOM"),
    ] {
        let key = cx.key(text);
        data.put(cx, item as u64, key.value())?;
    }
    let out = cx.new_object();
    let encoder = cx.new_host_class(text_encoder, data.value(), None)?;
    let decoder = cx.new_host_class(text_decoder, data.value(), None)?;
    data.put(cx, Item::DecoderClass as u64, decoder)?;
    let yes = Local::boolean(true);
    let brand = data.key(cx, Item::Encoder as u64)?;
    let encoder_proto = cx.get(encoder, "prototype")?;
    data.put(cx, Item::EncoderProto as u64, encoder_proto)?;
    if let Some(proto) = encoder_proto.as_object() {
        let like = cx.new_template(proto, &[(brand, yes)]);
        data.put(cx, Item::LikeEncoder as u64, like)?;
    }
    let decoder_proto = cx.get(decoder, "prototype")?;
    data.put(cx, Item::DecoderProto as u64, decoder_proto)?;
    if let Some(proto) = decoder_proto.as_object() {
        let mut fields = [(brand, Local::undefined()); FIELDS.len()];
        let zero = Local::int32(0);
        let no = Local::boolean(false);
        let text = data.item(cx, Item::Utf8 as u64);
        for ((slot, (item, _)), v) in fields
            .iter_mut()
            .zip(FIELDS)
            .zip([yes, zero, text, no, no, zero, zero])
        {
            *slot = (data.key(cx, item as u64)?, v);
        }
        let like = cx.new_template(proto, &fields);
        data.put(cx, Item::LikeDecoder as u64, like)?;
    }
    let object_proto = cx.intrinsic(ep9_vm::IntrinsicId::ObjectPrototype);
    let (read, written) = (cx.key("read"), cx.key("written"));
    let like = cx.new_template(
        object_proto,
        &[(read, Local::int32(0)), (written, Local::int32(0))],
    );
    data.put(cx, Item::LikeInto as u64, like)?;
    cx.create_data_property_or_throw(out, "TextEncoder", encoder)?;
    cx.create_data_property_or_throw(out, "TextDecoder", decoder)?;
    Ok(out.into())
}

// ---- errors ------------------------------------------------------------------------------------

/// node's `validateObject` with `kValidateObjectAllowObjectsAndNull`: null, arrays and functions pass.
fn check_options<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<()> {
    if options.is_null() || options.is_object() {
        return Ok(());
    }
    let of = [&["object"][..], &[]];
    Err(bad_arg(cx, "options", of, options))
}

// ---- the fields of an object ---------------------------------------------------------------------

/// `this[field]` of an object of the class with the model object `like`, whose field `field` has the
/// index `i`.
#[inline(always)]
fn field<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
    (like, i): (Item, usize),
    field: Item,
) -> JsResult<Local<'s>> {
    if let Some(like) = data.item(cx, like as u64).as_object()
        && let Some(v) = cx.field_of(this, like, i)
    {
        return Ok(v);
    }
    let key = data.key(cx, field as u64)?;
    cx.get_v(this, key)
}

#[inline(always)]
fn decoder_field<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
    f: Item,
) -> JsResult<Local<'s>> {
    field(cx, data, this, (Item::LikeDecoder, place(f)), f)
}

/// The brand check of both classes: `this[brand] === true`.
#[inline(always)]
fn check<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
    like: Item,
    brand: Item,
) -> JsResult<()> {
    if !this.is_undefined_or_null()
        && field(cx, data, this, (like, 0), brand)?.as_bool() == Some(true)
    {
        return Ok(());
    }
    let name = match brand {
        Item::Encoder => "TextEncoder",
        _ => "TextDecoder",
    };
    Err(invalid_this(cx, name))
}

#[inline(always)]
fn check_encoder<'s>(cx: &mut Cx<'s>, data: Data<'s>, this: Local<'s>) -> JsResult<()> {
    check(cx, data, this, Item::LikeEncoder, Item::Encoder)
}

#[inline(always)]
fn check_decoder<'s>(cx: &mut Cx<'s>, data: Data<'s>, this: Local<'s>) -> JsResult<()> {
    check(cx, data, this, Item::LikeDecoder, Item::Decoder)
}

/// `this[state] = state`: throws for an object that takes no write, as node's.
fn set_state<'s>(cx: &mut Cx<'s>, data: Data<'s>, this: Local<'s>, state: u32) -> JsResult<()> {
    let v = Local::number(f64::from(state));
    if let Some(like) = data.item(cx, Item::LikeDecoder as u64).as_object()
        && cx.set_field_of(this, like, place(Item::State), v)
    {
        return Ok(());
    }
    let key = data.key(cx, Item::State as u64)?;
    cx.put(this, key, v)
}

// ---- TextEncoder -----------------------------------------------------------------------------------

/// `new TextEncoder()`: `this[encoder] = true`.
fn new_encoder<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(new_target) = new_target.as_object() else {
        return Err(no_new(cx, "TextEncoder"));
    };
    let data = Data::of(cx, &args)?;
    let proto =
        cx.get_prototype_from_constructor(new_target, ep9_vm::IntrinsicId::ObjectPrototype)?;
    let (brand, yes) = (data.key(cx, Item::Encoder as u64)?, Local::boolean(true));
    if proto.is_same_bits(&data.item(cx, Item::EncoderProto as u64))
        && cx.reads_undefined(proto, brand)
    {
        let like = data.object(cx, Item::LikeEncoder as u64)?;
        if let Some(o) = cx.new_object_from(like, &[yes]) {
            return Ok(o.into());
        }
    }
    let o = cx.new_object_with_proto(proto);
    cx.put(o, brand, yes)?;
    Ok(o.into())
}

/// The form of the getter `encoding` of a TextEncoder.
struct EncoderEncoding;

impl HostForm for EncoderEncoding {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = Data::from(data)?;
        let like = data.item(cx, Item::LikeEncoder as u64).as_object()?;
        cx.field_of(this, like, 0)?
            .as_bool()?
            .then(|| data.item(cx, Item::Utf8 as u64))
    }
}

fn encoder_encoding<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    check_encoder(cx, data, this)?;
    Ok(data.item(cx, Item::Utf8 as u64))
}

/// `encode(input = '')`.
fn encode<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    check_encoder(cx, data, this)?;
    let input = args.get(0);
    let text = match input.as_string() {
        Some(text) => text,
        None if input.is_undefined() => cx.new_string("")?,
        None => cx.to_string(input)?,
    };
    encode_string(cx, text)
}

/// `encodeInto(src, dest)`.
fn encode_into_method<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    check_encoder(cx, data, this)?;
    let Some(src) = args.get(0).as_string() else {
        let of = [&["string"][..], &[]];
        return Err(bad_arg(cx, "src", of, args.get(0)));
    };
    let Some((read, written)) = encode_into(cx, src, args.get(1))? else {
        let of = [&[][..], &["Uint8Array"]];
        return Err(bad_arg(cx, "dest", of, args.get(1)));
    };
    let counts = [Local::number(read as f64), Local::number(written as f64)];
    let like = data.object(cx, Item::LikeInto as u64)?;
    if let Some(o) = cx.new_object_from(like, &counts) {
        return Ok(o.into());
    }
    let o = cx.new_object();
    for (key, v) in ["read", "written"].into_iter().zip(counts) {
        cx.create_data_property_or_throw(o, key, v)?;
    }
    Ok(o.into())
}

fn encoder_inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    check_encoder(cx, data, this)?;
    if too_deep(args.get(0)) {
        return Ok(this);
    }
    let mut text = units("{ encoding: '");
    let encoding = cx.get_v(this, "encoding")?;
    push_value(cx, &mut text, encoding)?;
    push(&mut text, "' }");
    Ok(cx.new_string_utf16(&text)?.into())
}

// ---- TextDecoder -----------------------------------------------------------------------------------

/// node's `getEncodingFromLabel`: the label as it is, then in lower case and with no ASCII whitespace
/// at its ends.
fn encoding_from_label(label: &str) -> Option<&'static str> {
    encoding_of_label(label).or_else(|| {
        let label = label.to_lowercase();
        encoding_of_label(label.trim_matches(['\t', '\n', '\x0c', '\r', ' ']))
    })
}

/// `options[key]` when the read runs no code of the user; `None`: take the steps.
fn quiet_get<'s>(
    cx: &Cx<'s>,
    options: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
) -> Option<Local<'s>> {
    let mut own = [(key, Local::undefined()); 8];
    let n = cx.own_data_fields(options, &mut own)?;
    match own.iter().take(n).find(|(k, _)| k.is_same_bits(&key)) {
        Some((_, v)) => Some(*v),
        None => cx.reads_undefined(options, key).then(Local::undefined),
    }
}

fn not_supported<'s>(cx: &mut Cx<'s>, name: Local<'s>) -> Throw {
    let mut text = units("The \"");
    if let Err(t) = push_value(cx, &mut text, name) {
        return t;
    }
    push(&mut text, "\" encoding is not supported");
    coded(cx, Code::EncodingNotSupported, &text, &[])
}

/// `new TextDecoder(encoding = 'utf-8', options)`.
fn new_decoder<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(new_target) = new_target.as_object() else {
        return Err(no_new(cx, "TextDecoder"));
    };
    let data = Data::of(cx, &args)?;
    let proto =
        cx.get_prototype_from_constructor(new_target, ep9_vm::IntrinsicId::ObjectPrototype)?;
    let label = args.get(0);
    let (label, name) = match label.is_undefined() {
        true => (label, Some("utf-8")),
        false => {
            let label = cx.to_string(label)?;
            (label.into(), None)
        }
    };
    let options = args.get(1);
    if !options.is_undefined() {
        check_options(cx, options)?;
    }
    let name = match name {
        Some(name) => name,
        None => {
            // (a lone surrogate gives U+FFFD, which no label has)
            let text = cx.to_rust_string(label)?;
            match encoding_from_label(&text) {
                Some(name) => name,
                None => return Err(not_supported(cx, label)),
            }
        }
    };
    let id = NAMES.iter().position(|n| *n == name);
    let text = match id.and_then(|id| TEXTS.get(id)) {
        Some(&item) => data.item(cx, item as u64),
        None => cx.new_string(name)?.into(),
    };
    let options = options.as_object();
    let (key_fatal, key_bom) = (
        data.key(cx, Item::KeyFatal as u64)?,
        data.key(cx, Item::KeyIgnoreBom as u64)?,
    );
    let no = Local::undefined();
    // The options with no code of the user: both reads give the same.
    let quiet = match options {
        None => Some([no, no]),
        Some(o) => match (quiet_get(cx, o, key_fatal), quiet_get(cx, o, key_bom)) {
            (Some(fatal), Some(bom)) => Some([fatal, bom]),
            _ => None,
        },
    };
    let read = |cx: &mut Cx<'s>, key: Local<'s, JsKey>| -> JsResult<bool> {
        match options {
            Some(o) => {
                let v = cx.get(o, key)?;
                Ok(cx.to_boolean(v))
            }
            None => Ok(false),
        }
    };
    let (fatal, bom) = match quiet {
        Some([fatal, bom]) => (cx.to_boolean(fatal), cx.to_boolean(bom)),
        None => (read(cx, key_fatal)?, read(cx, key_bom)?),
    };
    let flags = if fatal { FLAG_FATAL } else { 0 } | if bom { FLAG_IGNORE_BOM } else { 0 };
    let flags = Local::number(f64::from(flags));
    let (yes, zero) = (Local::boolean(true), Local::int32(0));
    if quiet.is_some()
        && let Some(id) = id
        && proto.is_same_bits(&data.item(cx, Item::DecoderProto as u64))
    {
        let mut free = true;
        for (item, _) in FIELDS {
            let key = data.key(cx, item as u64)?;
            free &= cx.reads_undefined(proto, key);
        }
        let like = data.object(cx, Item::LikeDecoder as u64)?;
        let (bom, fatal) = (Local::boolean(bom), Local::boolean(fatal));
        let id = Local::number(id as f64);
        if free && let Some(o) = cx.new_object_from(like, &[yes, flags, text, bom, fatal, zero, id])
        {
            return Ok(o.into());
        }
    }
    let o = cx.new_object_with_proto(proto);
    let set = |cx: &mut Cx<'s>, item: Item, v: Local<'s>| -> JsResult<()> {
        let key = data.key(cx, item as u64)?;
        cx.put(o, key, v)
    };
    set(cx, Item::Decoder, yes)?;
    set(cx, Item::Flags, flags)?;
    set(cx, Item::Encoding, text)?;
    // node reads both options again.
    let bom = read(cx, key_bom)?;
    set(cx, Item::IgnoreBom, Local::boolean(bom))?;
    let fatal = read(cx, key_fatal)?;
    set(cx, Item::Fatal, Local::boolean(fatal))?;
    set(cx, Item::State, zero)?;
    let Some(id) = id else {
        return Err(not_supported(cx, text));
    };
    set(cx, Item::Id, Local::number(id as f64))?;
    Ok(o.into())
}

/// `decode(input, options)`.
fn decode<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    check_decoder(cx, data, this)?;
    let (input, options) = (args.get(0), args.get(1));
    let stream = if options.is_undefined() {
        false
    } else {
        check_options(cx, options)?;
        match options.as_object() {
            Some(o) => {
                let key = data.key(cx, Item::KeyStream as u64)?;
                let v = cx.get(o, key)?;
                cx.to_boolean(v)
            }
            None => false,
        }
    };
    let state = decoder_field(cx, data, this, Item::State)?;
    let id = decoder_field(cx, data, this, Item::Id)?.as_number();
    // node: the utf-8 path reads kFatal and kIgnoreBOM (the second reads of the options); the utf-16
    // converter has the flags (the first reads), as the getters.
    let mut flags = if id == Some(0.0) {
        let fatal = decoder_field(cx, data, this, Item::Fatal)?;
        let bom = decoder_field(cx, data, this, Item::IgnoreBom)?;
        let fatal = if cx.to_boolean(fatal) { FLAG_FATAL } else { 0 };
        fatal
            | if cx.to_boolean(bom) {
                FLAG_IGNORE_BOM
            } else {
                0
            }
    } else {
        decoder_field(cx, data, this, Item::Flags)?
            .as_number()
            .map_or(0, |n| n as u32)
    };
    if stream {
        flags |= FLAG_STREAM;
    }
    let state = match state.as_number() {
        Some(n) if (0.0..=f64::from(u32::MAX)).contains(&n) => n as u32,
        _ => 0,
    };
    let Some(encoding) = encoding_of_id(id.unwrap_or(-1.0)) else {
        return Err(cx.throw_type_error("ep9_rt: n.decode has no such encoding"));
    };
    match decode_step(cx, input, encoding, flags, state)? {
        // The next state is kept before an error object is made: a `code` setter may run JS that
        // decodes again.
        Decoded::Text(text, next) => {
            set_state(cx, data, this, next)?;
            Ok(text.into())
        }
        Decoded::Fatal(next) => {
            set_state(cx, data, this, next)?;
            let name = id.and_then(|id| NAMES.get(id as usize)).unwrap_or(&"");
            let text = format!("The encoded data was not valid for encoding {name}");
            Err(binding_error(
                cx,
                &text,
                "ERR_ENCODING_INVALID_ENCODED_DATA",
                &[],
            ))
        }
        Decoded::NoSource => Err(no_source(cx, data, this, input, (id, stream, state))),
    }
}

/// node's error for an input that is no BufferSource, one for each of its paths.
fn no_source<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
    input: Local<'s>,
    (id, stream, state): (Option<f64>, bool, u32),
) -> Throw {
    if id != Some(0.0) {
        let text = "The \"input\" argument must be an instance of SharedArrayBuffer, ArrayBuffer or ArrayBufferView.";
        return binding_error(cx, text, BAD_ARG, &[]);
    }
    // utf-8 with no pending bytes and no stream: node's binding sees the input, and the call ends the
    // stream first.
    let pending = (state >> 24) & 3;
    if !stream && pending == 0 {
        if let Err(t) = set_state(cx, data, this, 0) {
            return t;
        }
        let text = "The \"list\" argument must be an instance of SharedArrayBuffer, ArrayBuffer or ArrayBufferView.";
        return binding_error(cx, text, BAD_ARG, &[]);
    }
    // node: a call with no stream clears "BOM seen" before parseInput throws; the pending bytes stay.
    if !stream && let Err(t) = set_state(cx, data, this, state & !BOM_SEEN) {
        return t;
    }
    let of = [&[][..], &["ArrayBuffer", "ArrayBufferView"]];
    bad_arg(cx, "input", of, input)
}

/// The form of the getter `encoding` of a TextDecoder.
struct DecoderEncoding;

impl HostForm for DecoderEncoding {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = Data::from(data)?;
        let like = data.item(cx, Item::LikeDecoder as u64).as_object()?;
        cx.field_of(this, like, place(Item::Decoder))?
            .as_bool()?
            .then_some(())?;
        cx.field_of(this, like, place(Item::Encoding))
    }
}

/// The form of the getters `fatal` and `ignoreBOM` of a TextDecoder.
struct DecoderFlag<const FLAG: u32>;

impl<const FLAG: u32> HostForm for DecoderFlag<FLAG> {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = Data::from(data)?;
        let like = data.item(cx, Item::LikeDecoder as u64).as_object()?;
        cx.field_of(this, like, place(Item::Decoder))?
            .as_bool()?
            .then_some(())?;
        let flags = cx.field_of(this, like, place(Item::Flags))?.as_int32()? as u32;
        Some(Local::boolean(flags & FLAG != 0))
    }
}

fn decoder_encoding<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    check_decoder(cx, data, this)?;
    decoder_field(cx, data, this, Item::Encoding)
}

fn has_flag<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    flag: u32,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    check_decoder(cx, data, this)?;
    // `(this[kFlags] & flag) === flag`: a program can write the symbol.
    let flags = decoder_field(cx, data, this, Item::Flags)?;
    let flags = match flags.as_int32() {
        Some(flags) => flags as u32,
        None => {
            let Some(flags) = cx.to_numeric(flags)?.as_number() else {
                return Err(cx.throw_type_error(MIXED_BIGINT));
            };
            cx.to_uint32(Local::number(flags))?
        }
    };
    Ok(Local::boolean(flags & flag != 0))
}

fn decoder_fatal<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    has_flag(cx, this, args, FLAG_FATAL)
}

fn decoder_ignore_bom<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    has_flag(cx, this, args, FLAG_IGNORE_BOM)
}

fn decoder_inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    check_decoder(cx, data, this)?;
    if too_deep(args.get(0)) {
        return Ok(this);
    }
    let class = match constructor_of(cx, this)? {
        Some(class) => class,
        None => data.item(cx, Item::DecoderClass as u64),
    };
    let mut text = Vec::new();
    let name = cx.get_v(class, "name")?;
    push_value(cx, &mut text, name)?;
    for (before, key) in [
        (" { encoding: '", "encoding"),
        ("', fatal: ", "fatal"),
        (", ignoreBOM: ", "ignoreBOM"),
    ] {
        push(&mut text, before);
        let v = cx.get_v(this, key)?;
        push_value(cx, &mut text, v)?;
    }
    push(&mut text, " }");
    Ok(cx.new_string_utf16(&text)?.into())
}

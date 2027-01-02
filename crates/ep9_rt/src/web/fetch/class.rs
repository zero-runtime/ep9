//! What the fetch classes share: the record that is the closure data of each function, the model
//! object of each class, and the access to the fields of an object.
//!
//! ```text
//!  make ─► the record of the items ([`Item`]), kept in the private record of `keep.rs` (`Own::Fetch`)
//!       ─► Cx::new_host_class for Headers, Response, Request and ReadableStream
//!       ─► one model object per class (Cx::new_template): its prototype and its private fields
//!
//!  Headers            [list, sorted, flags]                        headers.rs
//!  Headers Iterator   [target, kind, index]                        headers.rs
//!  ReadableStream     [src, state]                                 body.rs
//!  Response           [src, stream, list, headers, bits, status, statusText]        response.rs
//!  Request            [src, stream, list, headers, bits, method, url, options, rid] request.rs
//!
//!  a new object      Cx::new_object_from(model, fields): 1 allocation
//!  a member          Obj::of(this): the brand check, 1 test of the shape; then a field is 1 load
//!
//!  of a subclass     { #inner }: an object with the prototype of the subclass, and in it an object of
//!                    the class with the fields. No program reaches the inner one.
//!  changed (more properties, frozen, another prototype): the private names, one by one
//! ```
//!
//! The state of an object is its private fields: no program reaches it, the GC sees it as ordinary
//! values, and Rust keeps none (H40 rule 3).

use std::marker::PhantomData;

use ep9_vm::{
    Args, Cx, HostForm, HostTable, HostTableFn, IntrinsicId, JsArray, JsFunction, JsKey, JsObject,
    JsResult, Local, WellKnownSymbol,
};

use super::super::class_data::Data;
use super::body::Owner;
use super::headers::LowerNames;
use super::{body, headers, request, response};

/// What a stack trace names for the functions, as node.
pub(super) const FILE: &str = "node:internal/deps/undici/undici";

/// The items of the record. First the model object of each class: [`Obj`] names a class by it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Item {
    Headers,
    Iterator,
    Stream,
    Response,
    Request,
    /// The classes that a program gets.
    HeadersClass,
    ResponseClass,
    RequestClass,
    /// The prototypes that the short ways test, and the first value of the members that they stand for.
    HeadersProto,
    ResponseProto,
    Entries,
    GetHeaders,
    GetStatus,
    GetStatusText,
    /// The private name of the inner object of an object of a subclass.
    Inner,
    /// The table of [`LowerNames`].
    Names,
    /// `['content-type', 'text/plain;charset=UTF-8']`, and `[]`: lists that every holder shares.
    TextList,
    EmptyList,
    /// The options of a Request with none (`request.rs`).
    Options,
    EmptyText,
    /// `'GET'`
    Get,
    /// The brand check of a URLSearchParams.
    IsParams,
    /// The value of `Request.prototype.attribute`.
    Undefined,
    /// The values of the getters that always give the same.
    False,
    Half,
    Default,
    KeyContentType,
    KeySetCookie,
    // The property keys that an init is read with.
    KeyBody,
    KeyCache,
    KeyCredentials,
    KeyDispatcher,
    KeyDuplex,
    KeyHeaders,
    KeyIntegrity,
    KeyKeepalive,
    KeyMethod,
    KeyMode,
    KeyPriority,
    KeyRedirect,
    KeyReferrer,
    KeyReferrerPolicy,
    KeySignal,
    KeyWindow,
    KeyStatus,
    KeyStatusText,
    KeyEntries,
    KeyToString,
    KeyJson,
    KeyParse,
    KeyStringify,
}

const ITEMS: usize = Item::KeyStringify as usize + 1;

/// The keys, from [`Item::KeyBody`] on.
const KEYS: [&str; ITEMS - Item::KeyBody as usize] = [
    "body",
    "cache",
    "credentials",
    "dispatcher",
    "duplex",
    "headers",
    "integrity",
    "keepalive",
    "method",
    "mode",
    "priority",
    "redirect",
    "referrer",
    "referrerPolicy",
    "signal",
    "window",
    "status",
    "statusText",
    "entries",
    "toString",
    "JSON",
    "parse",
    "stringify",
];

/// The record.
#[derive(Clone, Copy)]
pub(crate) struct Lib<'s>(Data<'s>);

impl<'s> Lib<'s> {
    /// The record of the host function that runs.
    #[inline(always)]
    pub(super) fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Lib<'s>> {
        Data::of(cx, args).map(Lib)
    }

    /// The lib whose [`Lib::value`] is `v`.
    pub(crate) fn from(v: Local<'s>) -> Option<Lib<'s>> {
        Data::from(v).map(Lib)
    }

    pub(crate) fn value(self) -> Local<'s> {
        self.0.value()
    }

    #[inline(always)]
    pub(super) fn item(self, cx: &Cx<'s>, item: Item) -> Local<'s> {
        self.0.item(cx, item as u64)
    }

    #[inline(always)]
    pub(super) fn key(self, cx: &mut Cx<'s>, item: Item) -> JsResult<Local<'s, JsKey>> {
        self.0.key(cx, item as u64)
    }

    pub(super) fn object(self, cx: &mut Cx<'s>, item: Item) -> JsResult<Local<'s, JsObject>> {
        self.0.object(cx, item as u64)
    }

    /// A list or a record of the lib.
    pub(super) fn array(self, cx: &mut Cx<'s>, item: Item) -> JsResult<Local<'s, JsArray>> {
        match self.item(cx, item).as_array() {
            Some(a) => Ok(a),
            None => Err(cx.throw_type_error("ep9_rt: broken fetch classes")),
        }
    }

    pub(super) fn names(self, cx: &Cx<'s>) -> Option<LowerNames<'s>> {
        LowerNames::of(self.item(cx, Item::Names))
    }

    /// Whether `proto` has the first member `member` at `key`, and as the same kind of property: the getter
    /// of an accessor (`getter`), or a value. A read of one kind runs code that a read of the other does not.
    pub(super) fn has_first(
        self,
        cx: &mut Cx<'s>,
        (proto, getter): (Item, bool),
        key: Local<'s, JsKey>,
        member: Item,
    ) -> bool {
        let member = self.item(cx, member);
        self.item(cx, proto)
            .as_object()
            .is_some_and(|proto| cx.own_is_as(proto, key, member, getter))
    }

    /// Whether `Headers.prototype` still has the first `entries` at both of its keys: then a Headers
    /// that nobody changed stands for its list, and no code runs to see that.
    pub(super) fn entries_are_first(self, cx: &mut Cx<'s>) -> bool {
        let iterator = cx.well_known_symbol(WellKnownSymbol::ITERATOR).into();
        self.has_first(cx, (Item::HeadersProto, false), iterator, Item::Entries)
            && self.has_first_entries(cx).is_ok_and(|first| first)
    }

    /// Whether `Headers.prototype.entries` is still the first one: a data property.
    pub(super) fn has_first_entries(self, cx: &mut Cx<'s>) -> JsResult<bool> {
        let key = self.key(cx, Item::KeyEntries)?;
        Ok(self.has_first(cx, (Item::HeadersProto, false), key, Item::Entries))
    }

    /// `f === Headers.prototype.entries`
    pub(super) fn is_entries(self, cx: &mut Cx<'s>, f: Local<'s>) -> JsResult<bool> {
        let key = self.key(cx, Item::KeyEntries)?;
        let proto = self.object(cx, Item::HeadersProto)?;
        let entries = cx.get(proto, key)?;
        Ok(cx.is_strictly_equal(f, entries))
    }

    /// A new object of the class with the model object `class` and the fields `fields`; for `proto`, the
    /// prototype of a subclass, an object with it that has this one inside.
    pub(super) fn make<const N: usize>(
        self,
        cx: &mut Cx<'s>,
        class: Item,
        proto: Option<Local<'s, JsObject>>,
        fields: [Local<'s>; N],
    ) -> JsResult<Local<'s, JsObject>> {
        let like = self.object(cx, class)?;
        let Some(o) = cx.new_object_from(like, &fields) else {
            return Err(cx.throw_type_error("ep9_rt: broken fetch classes"));
        };
        let Some(proto) = proto else {
            return Ok(o);
        };
        let inner = self.key(cx, Item::Inner)?;
        Ok(cx.new_private_object(proto, inner, o))
    }
}

/// An object of a class of the lib: the brand check gave it.
#[derive(Clone, Copy)]
pub(super) struct Obj<'s> {
    o: Local<'s>,
    /// The model object of the class.
    like: Local<'s, JsObject>,
}

impl<'s> Obj<'s> {
    /// `v` if it is an object of the class that nobody changed: no property of its own, the first
    /// prototype.
    #[inline(always)]
    pub(super) fn plain(cx: &Cx<'s>, lib: Lib<'s>, class: Item, v: Local<'s>) -> Option<Obj<'s>> {
        Obj::plain_first(cx, lib, class, v).map(|(o, _)| o)
    }

    /// [`Obj::plain`] with the value of field 0, which the check loads.
    #[inline(always)]
    pub(super) fn plain_first(
        cx: &Cx<'s>,
        lib: Lib<'s>,
        class: Item,
        v: Local<'s>,
    ) -> Option<(Obj<'s>, Local<'s>)> {
        let like = lib.item(cx, class).as_object()?;
        let first = cx.field_of(v, like, 0)?;
        Some((Obj { o: v, like }, first))
    }

    /// `v` if it is an object of the class `class` (`#x in v`).
    #[inline(always)]
    pub(super) fn of(cx: &Cx<'s>, lib: Lib<'s>, class: Item, v: Local<'s>) -> Option<Obj<'s>> {
        Obj::plain(cx, lib, class, v).or_else(|| Obj::other(cx, lib, class, v))
    }

    /// `v`, which is an object of the class: a field of another object, where only this lib puts it (never
    /// an object of a subclass: [`Obj::value`]).
    #[inline(always)]
    pub(super) fn known(cx: &Cx<'s>, lib: Lib<'s>, class: Item, v: Local<'s>) -> Option<Obj<'s>> {
        debug_assert!(Obj::of(cx, lib, class, v).is_some_and(|o| o.o.is_same_bits(&v)));
        let like = lib.item(cx, class).as_object()?;
        Some(Obj { o: v, like })
    }

    #[inline(never)]
    fn other(cx: &Cx<'s>, lib: Lib<'s>, class: Item, v: Local<'s>) -> Option<Obj<'s>> {
        Obj::other_first(cx, lib, class, v).map(|(o, _)| o)
    }

    #[inline(never)]
    fn other_first(
        cx: &Cx<'s>,
        lib: Lib<'s>,
        class: Item,
        v: Local<'s>,
    ) -> Option<(Obj<'s>, Local<'s>)> {
        let like = lib.item(cx, class).as_object()?;
        let (o, first) = other_field(cx, lib, v, like, 0)?;
        Some((Obj { o, like }, first))
    }

    /// [`Obj::of`] with the value of field 0, which the brand check loads.
    #[inline(always)]
    pub(super) fn with_first(
        cx: &Cx<'s>,
        lib: Lib<'s>,
        class: Item,
        v: Local<'s>,
    ) -> Option<(Obj<'s>, Local<'s>)> {
        Obj::plain_first(cx, lib, class, v).or_else(|| Obj::other_first(cx, lib, class, v))
    }

    /// The object itself, or the inner one of an object of a subclass: for a field of another object.
    pub(super) fn value(&self) -> Local<'s> {
        self.o
    }

    /// Field `i`.
    #[inline(always)]
    pub(super) fn get(&self, cx: &Cx<'s>, i: usize) -> Local<'s> {
        match cx.field_of(self.o, self.like, i) {
            Some(v) => v,
            None => self.other_get(cx, i),
        }
    }

    #[inline(never)]
    fn other_get(&self, cx: &Cx<'s>, i: usize) -> Local<'s> {
        // (each object of the class has all fields)
        cx.field_key(self.like, i)
            .and_then(|name| cx.private_get(self.o, name))
            .unwrap_or(Local::undefined())
    }

    #[inline(always)]
    pub(super) fn set(&self, cx: &mut Cx<'s>, i: usize, v: impl Into<Local<'s>>) {
        let v = v.into();
        if !cx.set_field_of(self.o, self.like, i, v) {
            self.other_set(cx, i, v);
        }
    }

    #[inline(never)]
    fn other_set(&self, cx: &mut Cx<'s>, i: usize, v: Local<'s>) {
        if let Some(name) = cx.field_key(self.like, i) {
            let done = cx.private_set(self.o, name, v);
            debug_assert!(done, "an object of the class has field {i}");
        }
    }

    /// Field `i`, a set of flags.
    #[inline(always)]
    pub(super) fn int(&self, cx: &Cx<'s>, i: usize) -> u32 {
        self.get(cx, i).as_int32().unwrap_or_default() as u32
    }

    #[inline(always)]
    pub(super) fn set_int(&self, cx: &mut Cx<'s>, i: usize, v: u32) {
        self.set(cx, i, Local::int32(v as i32));
    }

    /// Field `i`, a header list.
    #[inline(always)]
    pub(super) fn list(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<Local<'s, JsArray>> {
        match self.get(cx, i).as_array() {
            Some(list) => Ok(list),
            None => Err(cx.throw_type_error("ep9_rt: broken fetch classes")),
        }
    }
}

/// True if `v` is a `Headers`, `Request`, or `Response` (including subclasses).
pub(super) fn is_uncloneable<'s>(cx: &Cx<'s>, lib: Lib<'s>, v: Local<'s>) -> bool {
    Obj::of(cx, lib, Item::Headers, v).is_some()
        || Obj::of(cx, lib, Item::Request, v).is_some()
        || Obj::of(cx, lib, Item::Response, v).is_some()
}

/// The short form of a getter that gives field `FIELD` of an object of the class with the item `CLASS`:
/// it declines for null.
pub(super) struct FieldForm<const CLASS: usize, const FIELD: usize>;

impl<const CLASS: usize, const FIELD: usize> HostForm for FieldForm<CLASS, FIELD> {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = Data::from(data)?;
        let like = data.item(cx, CLASS as u64).as_object()?;
        let v = match cx.field_of(this, like, FIELD) {
            Some(v) => v,
            None => other_field(cx, Lib(data), this, like, FIELD)?.1,
        };
        (!v.is_null()).then_some(v)
    }
}

/// An object `v` of the class of the model object `like` that has another shape: the object that has the
/// fields, `v` or its inner one, with the value of field `i`.
#[inline(never)]
fn other_field<'s>(
    cx: &Cx<'s>,
    lib: Lib<'s>,
    v: Local<'s>,
    like: Local<'s, JsObject>,
    i: usize,
) -> Option<(Local<'s>, Local<'s>)> {
    let inner = lib.item(cx, Item::Inner);
    // The inner object is the first field of an object of a subclass.
    let own = v.as_object()?;
    if let Some(o) = cx.field_of(own, own, 0)
        && cx
            .field_key(own, 0)
            .is_some_and(|name| name.is_same_bits(&inner))
    {
        return Some((o, cx.field_of(o, like, i)?));
    }
    if let Some(field) = cx.private_get(v, cx.field_key(like, i)?) {
        return Some((v, field));
    }
    // (an object of a subclass that is frozen, or has a table of properties)
    let o = cx.private_get(v, cx.as_key(inner)?)?;
    Some((o, cx.field_of(o, like, i)?))
}

/// The short form of a getter of the class `C` that is [`Getter::of`].
pub(super) struct GetterForm<C, G>(PhantomData<(C, G)>);

/// What a getter gives, with no JS and no error; `None`: the host function has it.
pub(super) trait Getter {
    fn of<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, o: &Obj<'s>) -> Option<Local<'s>>;
}

impl<C: Owner, G: Getter> HostForm for GetterForm<C, G> {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let lib = Lib(Data::from(data)?);
        let o = Obj::of(cx, lib, C::CLASS, this)?;
        G::of(cx, lib, &o)
    }
}

/// The host function of the getter `G` of the class `C`.
pub(super) fn get<'s, C: Owner, G: Getter>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (lib, o) = body::receiver::<C>(cx, this, &args)?;
    Ok(G::of(cx, lib, &o).unwrap_or(Local::null()))
}

/// The getter `G` of the class `C` in the table `t`, with its short form.
pub(super) fn getter<C: Owner, G: Getter>(t: &mut HostTable, name: &'static str) {
    t.getter(name, get::<C, G>)
        .enumerable()
        .short_getter::<GetterForm<C, G>>();
}

/// A getter that always gives the item `ITEM`.
pub(super) struct Always<const ITEM: u32>;

impl<const ITEM: u32> Getter for Always<ITEM> {
    #[inline(always)]
    fn of<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, _: &Obj<'s>) -> Option<Local<'s>> {
        Some(lib.0.item(cx, u64::from(ITEM)))
    }
}

/// The prototype for the object of a constructor call: `None` is the one of the class (`new C`), else
/// the one of new.target, whose getter can run code. The TypeError of a class for a call.
pub(super) fn proto_of_new<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    new_target: Local<'s>,
    name: &str,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let Some(target) = new_target.as_object() else {
        return Err(cx.throw_type_error(&format!(
            "Class constructor {name} cannot be invoked without 'new'"
        )));
    };
    if new_target.is_same_bits(&args.callee()) {
        return Ok(None);
    }
    cx.get_prototype_from_constructor(target, IntrinsicId::ObjectPrototype)
        .map(Some)
}

/// The class of `table`, with its model object in the item `item`, whose fields are the private names
/// `names`. Gives the constructor and its prototype object.
fn class<'s, const N: usize>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    table: HostTableFn,
    item: Item,
    names: [&str; N],
) -> JsResult<(Local<'s, JsFunction>, Local<'s, JsObject>)> {
    let class = cx.new_host_class(table, lib.value(), None)?;
    let Some(proto) = cx.get(class, "prototype")?.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: a class with no prototype"));
    };
    model(cx, lib, proto, item, names)?;
    Ok((class, proto))
}

/// Puts the model object of the objects with the prototype `proto` into the item `item`.
fn model<'s, const N: usize>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    proto: Local<'s, JsObject>,
    item: Item,
    names: [&str; N],
) -> JsResult<()> {
    let first = cx.new_private_name("");
    let mut fields = [(first, Local::null()); N];
    for (slot, name) in fields.iter_mut().zip(names) {
        slot.0 = cx.new_private_name(name);
    }
    let like = cx.new_template(proto, &fields);
    lib.0.put(cx, item as u64, like)
}

/// The getter, or the value, of the own property `key` of `proto`, which was made just now.
fn first_member<'s>(
    cx: &mut Cx<'s>,
    proto: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
) -> JsResult<Local<'s>> {
    let own = cx.get_own_property(proto, key)?;
    let member = own.and_then(|own| own.get.or(own.value));
    Ok(member.unwrap_or(Local::undefined()))
}

/// Makes the classes. `is_params` is the brand check of a URLSearchParams.
pub(super) fn make<'s>(cx: &mut Cx<'s>, is_params: Local<'s>) -> JsResult<Lib<'s>> {
    let lib = Lib(Data::new::<ITEMS>(cx));
    let put = |cx: &mut Cx<'s>, item: Item, v: Local<'s>| lib.0.put(cx, item as u64, v);
    for (i, text) in KEYS.into_iter().enumerate() {
        let key = cx.key(text);
        lib.0
            .put(cx, (Item::KeyBody as usize + i) as u64, key.value())?;
    }
    put(cx, Item::IsParams, is_params)?;
    let names = LowerNames::make(cx);
    put(cx, Item::Names, names)?;
    let (name, text) = (
        cx.key(super::list::CONTENT_TYPE),
        cx.new_string(body::TEXT)?,
    );
    let list = cx.new_record(&[name.value(), text.into()]);
    put(cx, Item::TextList, list.into())?;
    let list = cx.new_record(&[]);
    put(cx, Item::EmptyList, list.into())?;
    let empty = cx.new_string("")?;
    put(cx, Item::EmptyText, empty.into())?;
    let get = cx.key("GET");
    put(cx, Item::Get, get.value())?;
    put(cx, Item::False, Local::boolean(false))?;
    for (item, text) in [
        (Item::Half, "half"),
        (Item::Default, "default"),
        (Item::KeyContentType, super::list::CONTENT_TYPE),
        (Item::KeySetCookie, super::list::SET_COOKIE),
    ] {
        let text = cx.key(text);
        put(cx, item, text.value())?;
    }
    let inner = cx.new_private_name("#inner");
    put(cx, Item::Inner, inner.value())?;
    let options = request::default_options(cx);
    put(cx, Item::Options, options)?;

    let fields = ["#list", "#sorted", "#flags"];
    let (headers, proto) = class(cx, lib, headers::table, Item::Headers, fields)?;
    put(cx, Item::HeadersProto, proto.into())?;
    let key = lib.key(cx, Item::KeyEntries)?;
    let entries = first_member(cx, proto, key)?;
    put(cx, Item::Entries, entries)?;

    // undici: the prototype of a Headers Iterator has no constructor.
    let above = cx.intrinsic(IntrinsicId::IteratorPrototype);
    let proto = cx.new_object_with_proto(above);
    cx.define_host_members(proto, headers::iterator_table, lib.value())?;
    let fields = ["#target", "#state"];
    model(cx, lib, proto, Item::Iterator, fields)?;

    let fields = ["#src", "#state"];
    class(cx, lib, body::stream_table, Item::Stream, fields)?;

    let fields = [
        "#src",
        "#stream",
        "#list",
        "#headers",
        "#bits",
        "#status",
        "#statusText",
    ];
    let (response, proto) = class(cx, lib, response::table, Item::Response, fields)?;
    put(cx, Item::ResponseProto, proto.into())?;
    for (item, key) in [
        (Item::GetHeaders, Item::KeyHeaders),
        (Item::GetStatus, Item::KeyStatus),
        (Item::GetStatusText, Item::KeyStatusText),
    ] {
        let key = lib.key(cx, key)?;
        let getter = first_member(cx, proto, key)?;
        put(cx, item, getter)?;
    }

    let fields = [
        "#src", "#stream", "#list", "#headers", "#bits", "#method", "#url", "#options", "#rid",
    ];
    let (request, _) = class(cx, lib, request::table, Item::Request, fields)?;
    for (item, class) in [
        (Item::HeadersClass, headers),
        (Item::ResponseClass, response),
        (Item::RequestClass, request),
    ] {
        put(cx, item, class.into())?;
    }
    Ok(lib)
}

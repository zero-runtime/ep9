//! The record of the classes `URL` and `URLSearchParams` (`class_data.rs`): the private names of their
//! fields, their model objects, and the values of the realm that the steps compare with or call.
//!
//! ```text
//!  a URL                { #href, #searchParams, #modified, 8 offsets, #schemeType }    12 private fields
//!  a URLSearchParams    { #list, #url, #text }                                          3
//!  an iterator of one   { #params, #kind, #index }                                      3
//! ```
//!
//! No program can read, list or write a private field, so the steps trust their values.

use ep9_vm::{Cx, IntrinsicId, JsObject, JsResult, Local, WellKnownSymbol};

use super::super::class_data::{Data, Place};

/// The private fields of a URL, in order.
#[derive(Clone, Copy)]
pub(in crate::web) enum Field {
    Href,
    /// The URLSearchParams of the URL, or undefined before the first read.
    SearchParams,
    /// Whether the list changed after the last write of the search: false, true, or [`LATER`].
    Modified,
    /// The offsets of the parts in the href; -1 for a part that the URL does not have.
    ProtocolEnd,
    UsernameEnd,
    HostStart,
    HostEnd,
    /// The number, not an offset.
    Port,
    PathnameStart,
    SearchStart,
    HashStart,
    /// `ep9_url::SchemeType`.
    SchemeType,
}

/// The fields of a URLSearchParams.
#[derive(Clone, Copy)]
pub(in crate::web) enum ParamsField {
    /// An Array: name, value, name, value, ..
    List,
    /// The URL whose search this is, or undefined.
    Url,
    /// The last text of `toString`, or undefined after a change.
    Text,
}

/// The fields of an iterator of a URLSearchParams.
#[derive(Clone, Copy)]
pub(in crate::web) enum StepField {
    Params,
    /// 0: names, 1: values, 2: pairs.
    Kind,
    Index,
}

pub(in crate::web) const URL_FIELDS: usize = Field::SchemeType as usize + 1;
const PARAMS_FIELDS: usize = 3;
const STEP_FIELDS: usize = 3;

const NAMES: [&str; URL_FIELDS + PARAMS_FIELDS + STEP_FIELDS] = [
    "#href",
    "#searchParams",
    "#modified",
    "#protocolEnd",
    "#usernameEnd",
    "#hostStart",
    "#hostEnd",
    "#port",
    "#pathnameStart",
    "#searchStart",
    "#hashStart",
    "#schemeType",
    "#list",
    "#url",
    "#text",
    "#params",
    "#kind",
    "#index",
];

/// The items with the first private name of each class.
const URL_NAMES: u64 = 0;
const PARAMS_NAMES: u64 = URL_NAMES + URL_FIELDS as u64;
const STEP_NAMES: u64 = PARAMS_NAMES + PARAMS_FIELDS as u64;

/// The items after the private names.
#[derive(Clone, Copy)]
pub(in crate::web) enum Item {
    /// The model objects.
    LikeUrl = NAMES.len() as isize,
    LikeParams,
    LikeStep,
    /// The empty string.
    Empty,
    Url,
    UrlProto,
    ParamsProto,
    /// Keys, each followed by the first function of the class for it.
    HrefKey,
    Href,
    HostKey,
    Host,
    SizeKey,
    Size,
    ToStringKey,
    ToString,
    /// The built-ins that node's files keep: a later patch of a prototype does not change the steps.
    ArrayValues,
    ArrayNext,
    ArraySpecies,
    ArraySlice,
    DecodeUriComponent,
    /// The model object of the result of `urlToHttpOptions`, and the first of the keys that the functions of
    /// `node:url` read and write ([`Part`]); undefined before the first `require("node:url")`.
    LikeOptions,
    Parts,
}

/// The properties of a URL and of an options object, by their places after [`Item::Parts`]: first the
/// fields of each result of `urlToHttpOptions`, in order.
#[derive(Clone, Copy)]
pub(in crate::web) enum Part {
    Protocol,
    Hostname,
    Hash,
    Search,
    Pathname,
    Path,
    Href,
    Port,
    Auth,
    Username,
    Password,
}

pub(super) const PARTS: [&str; Part::Password as usize + 1] = [
    "protocol", "hostname", "hash", "search", "pathname", "path", "href", "port", "auth",
    "username", "password",
];

/// The fields of each result of `urlToHttpOptions`.
pub(super) const OPTIONS: usize = Part::Href as usize + 1;

pub(in crate::web) const ITEMS: usize = Item::Parts as usize + PARTS.len();

/// The value of [`Field::Modified`] when the text of the list goes to the href at the next read of it: no
/// code of the program sees that this is late.
pub(in crate::web) const LATER: i32 = 1;

impl From<Field> for Place {
    #[inline(always)]
    fn from(f: Field) -> Place {
        Place {
            like: Item::LikeUrl as u64,
            index: f as usize,
            name: URL_NAMES + f as u64,
        }
    }
}

impl From<ParamsField> for Place {
    #[inline(always)]
    fn from(f: ParamsField) -> Place {
        Place {
            like: Item::LikeParams as u64,
            index: f as usize,
            name: PARAMS_NAMES + f as u64,
        }
    }
}

impl From<StepField> for Place {
    #[inline(always)]
    fn from(f: StepField) -> Place {
        Place {
            like: Item::LikeStep as u64,
            index: f as usize,
            name: STEP_NAMES + f as u64,
        }
    }
}

/// An object of one of the classes: it has the fields `F`.
pub(in crate::web) struct Object<'s, F> {
    pub(in crate::web) data: Data<'s>,
    pub(in crate::web) o: Local<'s, JsObject>,
    fields: core::marker::PhantomData<F>,
}

impl<F> Clone for Object<'_, F> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<F> Copy for Object<'_, F> {}

pub(in crate::web) type UrlObject<'s> = Object<'s, Field>;
pub(in crate::web) type Params<'s> = Object<'s, ParamsField>;
pub(in crate::web) type Cursor<'s> = Object<'s, StepField>;

impl<'s, F: Into<Place>> Object<'s, F> {
    /// `this` as an object of the class, if it has the field `brand`: the value of the field too.
    #[inline(always)]
    pub(in crate::web) fn of(
        cx: &Cx<'s>,
        data: Data<'s>,
        this: Local<'s>,
        brand: F,
    ) -> Option<(Self, Local<'s>)> {
        let v = data.field(cx, this, brand.into())?;
        Some((Self::new(data, this.as_object()?), v))
    }

    #[inline(always)]
    pub(in crate::web) fn new(data: Data<'s>, o: Local<'s, JsObject>) -> Self {
        Object {
            data,
            o,
            fields: core::marker::PhantomData,
        }
    }

    #[inline(always)]
    pub(in crate::web) fn get(self, cx: &Cx<'s>, field: F) -> Local<'s> {
        let v = self.data.field(cx, self.o, field.into());
        v.unwrap_or(Local::undefined())
    }

    #[inline(always)]
    pub(in crate::web) fn set(self, cx: &mut Cx<'s>, field: F, v: impl Into<Local<'s>>) {
        self.data.set_field(cx, self.o, field.into(), v);
    }
}

impl<'s> Params<'s> {
    /// A new URLSearchParams with the list `list`. `proto`: as [`Data::new_object`].
    pub(in crate::web) fn make(
        cx: &mut Cx<'s>,
        data: Data<'s>,
        proto: Option<Local<'s, JsObject>>,
        [list, url, text]: [Local<'s>; PARAMS_FIELDS],
    ) -> JsResult<Params<'s>> {
        let class = (Item::LikeParams as u64, PARAMS_NAMES);
        let o = data.new_object(cx, class, proto, &[list, url, text])?;
        Ok(Params::new(data, o))
    }
}

/// A new URL with the values `values`. `proto`: as [`Data::new_object`].
#[inline(always)]
pub(in crate::web) fn new_url_object<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    proto: Option<Local<'s, JsObject>>,
    values: &[Local<'s>; URL_FIELDS],
) -> JsResult<UrlObject<'s>> {
    let class = (Item::LikeUrl as u64, URL_NAMES);
    Ok(UrlObject::new(
        data,
        data.new_object(cx, class, proto, values)?,
    ))
}

/// A new iterator of the kind `kind` over `params`.
pub(in crate::web) fn new_step<'s>(
    cx: &mut Cx<'s>,
    params: Params<'s>,
    kind: i32,
) -> JsResult<Local<'s>> {
    let values = [params.o.into(), Local::int32(kind), Local::int32(0)];
    let class = (Item::LikeStep as u64, STEP_NAMES);
    Ok(params.data.new_object(cx, class, None, &values)?.into())
}

/// The record before the classes are there: the private names.
pub(in crate::web) fn new_record<'s>(cx: &mut Cx<'s>) -> JsResult<Data<'s>> {
    let data = Data::new::<ITEMS>(cx);
    for (i, name) in (URL_NAMES..).zip(NAMES) {
        let name = cx.new_private_name(name);
        data.put(cx, i, name.value())?;
    }
    Ok(data)
}

/// Fills the items after the private names (the bootstrap: no code of the program ran). `step_proto`:
/// the prototype of the iterators.
pub(in crate::web) fn fill<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    [url, params]: [Local<'s, JsObject>; 2],
    step_proto: Local<'s, JsObject>,
) -> JsResult<()> {
    let url_proto = object_at(cx, url, "prototype")?;
    let params_proto = object_at(cx, params, "prototype")?;
    let no = Local::undefined();
    let like = data.new_model(cx, URL_NAMES, url_proto, &[no; URL_FIELDS])?;
    data.put(cx, Item::LikeUrl as u64, like)?;
    let like = data.new_model(cx, PARAMS_NAMES, params_proto, &[no; PARAMS_FIELDS])?;
    data.put(cx, Item::LikeParams as u64, like)?;
    let like = data.new_model(cx, STEP_NAMES, step_proto, &[no; STEP_FIELDS])?;
    data.put(cx, Item::LikeStep as u64, like)?;
    let empty = cx.new_string("")?;
    data.put(cx, Item::Empty as u64, empty)?;
    data.put(cx, Item::Url as u64, url)?;
    data.put(cx, Item::UrlProto as u64, url_proto)?;
    data.put(cx, Item::ParamsProto as u64, params_proto)?;
    for (item, first, proto, key) in [
        (Item::HrefKey, Item::Href, url_proto, "href"),
        (Item::HostKey, Item::Host, url_proto, "host"),
        (Item::SizeKey, Item::Size, params_proto, "size"),
        (Item::ToStringKey, Item::ToString, params_proto, "toString"),
    ] {
        let key = cx.key(key);
        data.put(cx, item as u64, key.value())?;
        let own = cx.get_own_property(proto, key)?;
        let f = own.and_then(|own| own.get.or(own.value)).unwrap_or(no);
        data.put(cx, first as u64, f)?;
    }
    let array = cx.intrinsic(IntrinsicId::Array);
    let array_proto = cx.intrinsic(IntrinsicId::ArrayPrototype);
    let iterator_proto = cx.intrinsic(IntrinsicId::ArrayIteratorPrototype);
    let iterator = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
    let values = cx.get(array_proto, iterator)?;
    data.put(cx, Item::ArrayValues as u64, values)?;
    let next = cx.get(iterator_proto, "next")?;
    data.put(cx, Item::ArrayNext as u64, next)?;
    let species = cx.well_known_symbol(WellKnownSymbol::SPECIES);
    let species = cx.get_own_property(array, species)?.and_then(|d| d.get);
    data.put(cx, Item::ArraySpecies as u64, species.unwrap_or(no))?;
    let slice = cx.get(array_proto, "slice")?;
    data.put(cx, Item::ArraySlice as u64, slice)?;
    let g = cx.global();
    let decode = cx.get(g, "decodeURIComponent")?;
    data.put(cx, Item::DecodeUriComponent as u64, decode)
}

fn object_at<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: &str,
) -> JsResult<Local<'s, JsObject>> {
    match cx.get(o, key)?.as_object() {
        Some(o) => Ok(o),
        None => Err(cx.throw_type_error("ep9_rt: a class with no prototype")),
    }
}

//! The class `URL` (a port of the class of node v24.22.1's `lib/internal/url.js`, MIT). Its private
//! fields are in `url/record.rs`.
//!
//! ```text
//!  a getter ─► brand check ─► a part of the href between two offsets
//!  a setter ─► the waiting write of the list ─► the href ─► ToString(value) ─► update ─► the fields
//!  the list of url.searchParams changes ─► list_changed: #modified, and the URL loses its search
//!  toString, toJSON, get href, get search, a setter ─► write_back: the text of the list is the search
//! ```
//!
//! | `#modified` | What waits |
//! |---|---|
//! | false | nothing |
//! | true | node's steps: `size` and `toString` of the URLSearchParams give the search (a program can have patched them) |
//! | [`LATER`] | the text of the list: `size` and `toString` are the ones of the class, so nobody sees that they do not run |
//!
//! node writes the list back at each change of a URL that has a search: 2 updates of the href. With
//! [`LATER`] one update waits for the next read of the href or of the search. The other getters give the
//! same before and after it.

use ep9_vm::{
    Args, Cx, HostForm, HostTable, IntrinsicId, JsObject, JsResult, JsString, Local, Throw,
    WellKnownSymbol,
};

use super::super::class_data::Data;
use super::super::class_errors::{
    Code, INSPECT, coded, constructor_of, missing_args, no_new, push, push_value, too_deep, units,
};
use super::super::fetch::well_formed;
use super::super::url_params;
use super::record::{
    Field, Item, LATER, Params, ParamsField, URL_FIELDS, UrlObject, new_url_object,
};
use super::{Action, Fields, can_parse, invalid_url, parse, update};
use crate::node::inspect as node_inspect;

/// What a stack trace names for the functions, as node.
pub(in crate::web) const FILE: &str = "node:internal/url";

const HTTP: i32 = ep9_url::SchemeType::Http as i32;
const NOT_SPECIAL: i32 = ep9_url::SchemeType::NotSpecial as i32;
const HTTPS: i32 = ep9_url::SchemeType::Https as i32;
const FILE_SCHEME: i32 = ep9_url::SchemeType::File as i32;

pub(super) fn url_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("URL", 1, new_url);
    t.method("toString", 0, href).enumerable().short::<Href>(0);
    t.accessor("href", href, set_href)
        .enumerable()
        .short_getter::<Href>();
    t.getter("origin", origin).enumerable();
    t.accessor("protocol", protocol, set_protocol)
        .enumerable()
        .short_getter_gc::<Protocol>();
    t.accessor("username", username, set_username)
        .enumerable()
        .short_getter_gc::<Username>();
    t.accessor("password", password, set_password)
        .enumerable()
        .short_getter_gc::<Password>();
    t.accessor("host", host, set_host)
        .enumerable()
        .short_getter_gc::<Host>();
    t.accessor("hostname", hostname, set_hostname)
        .enumerable()
        .short_getter_gc::<Hostname>();
    t.accessor("port", port, set_port)
        .enumerable()
        .short_getter_gc::<Port>();
    t.accessor("pathname", pathname, set_pathname)
        .enumerable()
        .short_getter_gc::<Pathname>();
    t.accessor("search", search, set_search)
        .enumerable()
        .short_getter_gc::<Search>();
    t.getter("searchParams", search_params)
        .enumerable()
        .short_getter::<SearchParams>();
    t.accessor("hash", hash, set_hash)
        .enumerable()
        .short_getter_gc::<Hash>();
    t.method("toJSON", 0, href).enumerable().short::<Href>(0);
    t.method(INSPECT, 2, inspect);
    t.text(WellKnownSymbol::TO_STRING_TAG, "URL");
    t.on_class();
    t.method("parse", 1, parse_method).enumerable();
    t.method("canParse", 1, can_parse_method).enumerable();
}

// ---- the receiver --------------------------------------------------------------------------------

/// The name in the TypeError of a receiver that is no URL: what the member reads first.
#[derive(Clone, Copy)]
enum Reads {
    /// A private method.
    Brand,
    SearchParams,
    Context,
}

#[cold]
#[inline(never)]
fn bad_receiver(cx: &mut Cx<'_>, this: Local<'_>, reads: Reads) -> Throw {
    let name = match reads {
        // (V8 names the class, whose brand a private method needs)
        Reads::Brand => "URL",
        Reads::SearchParams => "#searchParams",
        Reads::Context => "#context",
    };
    let text = if this.is_undefined_or_null() {
        let what = if this.is_null() { "null" } else { "undefined" };
        format!("Cannot read properties of {what} (reading '{name}')")
    } else if matches!(reads, Reads::Brand) {
        "Receiver must be an instance of class URL".to_owned()
    } else {
        format!("Cannot read private member {name} from an object whose class did not declare it")
    };
    cx.throw_type_error(&text)
}

/// The URL `this`, and its href (a string, or false after an update that failed).
#[inline(always)]
fn receiver<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    reads: Reads,
) -> JsResult<(UrlObject<'s>, Local<'s>)> {
    let data = Data::of(cx, args)?;
    match UrlObject::of(cx, data, this, Field::Href) {
        Some(url) => Ok(url),
        None => Err(bad_receiver(cx, this, reads)),
    }
}

impl<'s> UrlObject<'s> {
    /// The offset `f`; `None`: the URL has no such part.
    #[inline(always)]
    fn at(self, cx: &Cx<'s>, f: Field) -> Option<usize> {
        usize::try_from(self.get(cx, f).as_int32()?).ok()
    }

    /// The offset `f` of a part that each URL has.
    #[inline(always)]
    fn start(self, cx: &Cx<'s>, f: Field) -> usize {
        self.at(cx, f).unwrap_or(0)
    }

    fn scheme_type(self, cx: &Cx<'s>) -> i32 {
        let v = self.get(cx, Field::SchemeType);
        v.as_int32().unwrap_or(NOT_SPECIAL)
    }

    fn href(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsString>> {
        let href = self.get(cx, Field::Href);
        text_of_href(cx, href)
    }

    /// The offset of the host after the `@` of the credentials.
    fn host_start(self, cx: &mut Cx<'s>, href: Local<'s, JsString>) -> JsResult<usize> {
        let at = self.start(cx, Field::HostStart);
        let flat = cx.flatten(href)?;
        let sign = cx.code_unit_at(flat, at) == Some(u16::from(b'@'));
        Ok(at + usize::from(sign))
    }

    /// Whether `this.x` runs the getter of the class ([`is_class_getter`]) for this object.
    fn has_class_getter(self, cx: &Cx<'s>, key: Item) -> bool {
        // (the shape of the model object: no own property, and the prototype of the class)
        let like = self.data.item(cx, Item::LikeUrl as u64).as_object();
        like.is_some_and(|like| cx.field_of(self.o, like, 0).is_some())
            && is_class_getter(cx, self.data, key)
    }
}

/// Whether the property of `URL.prototype` with the key in the item `key` still has the getter of the
/// class, which is the next item.
fn is_class_getter<'s>(cx: &Cx<'s>, data: Data<'s>, key: Item) -> bool {
    let proto = data.item(cx, Item::UrlProto as u64).as_object();
    let name = cx.as_key(data.item(cx, key as u64));
    proto
        .zip(name)
        .is_some_and(|(proto, name)| cx.own_is_as(proto, name, data.item(cx, key as u64 + 1), true))
}

#[inline(always)]
fn text_of_href<'s>(cx: &mut Cx<'s>, href: Local<'s>) -> JsResult<Local<'s, JsString>> {
    match href.as_string() {
        Some(href) => Ok(href),
        None => cx.to_string(href),
    }
}

/// The part `from..to` of the href (`to`: `None` for its end).
#[inline(always)]
fn part<'s>(
    cx: &mut Cx<'s>,
    href: Local<'s, JsString>,
    from: usize,
    to: Option<usize>,
) -> JsResult<Local<'s>> {
    let len = cx.string_len(href);
    let from = from.min(len);
    let to = to.map_or(len, |to| to.min(len));
    Ok(cx.substring(href, from, to.max(from))?.into())
}

/// The empty string.
fn empty<'s>(cx: &mut Cx<'s>, href: Local<'s, JsString>) -> JsResult<Local<'s>> {
    part(cx, href, 0, Some(0))
}

// ---- the constructor, parse, canParse ------------------------------------------------------------------

#[inline(always)]
fn to_text<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsString>> {
    match v.as_string() {
        Some(s) => Ok(s),
        None => cx.to_string(v),
    }
}

/// The input and the base of a parse: ToString of the first argument, then of a second one that is not
/// undefined.
#[inline(always)]
fn input_and_base<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
) -> JsResult<(Local<'s, JsString>, Option<Local<'s, JsString>>)> {
    if args.is_empty() {
        return Err(missing_args(cx, "\"url\" argument"));
    }
    let input = to_text(cx, args.get(0))?;
    let base = args.get(1);
    let base = match base.is_undefined() {
        true => None,
        false => Some(to_text(cx, base)?),
    };
    Ok((input, base))
}

/// `new URL(input, base)`.
fn new_url<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return Err(no_new(cx, "URL"));
    };
    let data = Data::of(cx, &args)?;
    // (the `prototype` of the class itself cannot change)
    let proto = match data.is_of(cx, Item::Url as u64, new_target) {
        true => None,
        false => Some(cx.get_prototype_from_constructor(target, IntrinsicId::ObjectPrototype)?),
    };
    let (input, base) = input_and_base(cx, &args)?;
    match parse(cx, input, base)? {
        Some(fields) => Ok(new_url_object(cx, data, proto, &fields)?.o.into()),
        None => Err(invalid_url(cx, input, base)),
    }
}

/// `new URL(input)` of the class itself, for the other steps of node's file.
pub(super) fn url_of_text<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    input: Local<'s, JsString>,
) -> JsResult<UrlObject<'s>> {
    match parse(cx, input, None)? {
        Some(fields) => new_url_object(cx, data, None, &fields),
        None => Err(invalid_url(cx, input, None)),
    }
}

/// `URL.parse(input, base)`: node makes the URL also for an input that does not parse, with an empty
/// href, and its public `href` tells the two apart.
fn parse_method<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let (input, base) = input_and_base(cx, &args)?;
    let fields = parse(cx, input, base)?;
    let quiet = is_class_getter(cx, data, Item::HrefKey);
    let fields = match fields {
        Some(fields) => fields,
        None if quiet => return Ok(Local::null()),
        None => {
            let zero = Local::int32(0);
            let mut fields = [zero; URL_FIELDS];
            let [href, params, modified, .., scheme_type] = &mut fields;
            *href = cx.new_string("")?.into();
            *params = Local::undefined();
            *modified = Local::boolean(false);
            *scheme_type = Local::int32(NOT_SPECIAL);
            fields
        }
    };
    let url = new_url_object(cx, data, None, &fields)?;
    if !quiet {
        let href = cx.get(url.o, "href")?;
        if !cx.to_boolean(href) {
            return Ok(Local::null());
        }
    }
    Ok(url.o.into())
}

/// `URL.canParse(input, base)`.
fn can_parse_method<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (input, base) = input_and_base(cx, &args)?;
    Ok(Local::boolean(can_parse(cx, input, base)?))
}

// ---- the search and the list ---------------------------------------------------------------------------

/// node's `#getSearchFromContext`.
fn search_of_href<'s>(cx: &mut Cx<'s>, url: UrlObject<'s>) -> JsResult<Local<'s>> {
    let href = url.href(cx)?;
    let Some(from) = url.at(cx, Field::SearchStart) else {
        return empty(cx, href);
    };
    let len = cx.string_len(href);
    let to = url.at(cx, Field::HashStart).unwrap_or(len);
    match to.saturating_sub(from) {
        0 | 1 => empty(cx, href),
        _ => part(cx, href, from, Some(to)),
    }
}

/// node's `#getSearchFromParams`: the public `size` and ToString of the URLSearchParams.
fn search_of_params<'s>(cx: &mut Cx<'s>, params: Local<'s>) -> JsResult<Local<'s, JsString>> {
    let size = match params.is_object() {
        true => cx.get_v(params, "size")?,
        false => Local::undefined(),
    };
    if !cx.to_boolean(size) {
        return cx.new_string("");
    }
    let text = cx.to_string(params)?;
    after_question(cx, text)
}

fn after_question<'s>(cx: &mut Cx<'s>, text: Local<'s, JsString>) -> JsResult<Local<'s, JsString>> {
    let question = cx.new_string("?")?;
    cx.string_concat(question, text)
}

fn is_later(modified: Local<'_>) -> bool {
    modified.as_int32() == Some(LATER)
}

/// node's `#ensureSearchParamsUpdated`: a change of the list goes to the href.
#[inline(always)]
fn write_back<'s>(cx: &mut Cx<'s>, url: UrlObject<'s>) -> JsResult<()> {
    match url.get(cx, Field::Modified).as_bool() {
        Some(false) => Ok(()),
        _ => write_back_now(cx, url),
    }
}

#[inline(never)]
fn write_back_now<'s>(cx: &mut Cx<'s>, url: UrlObject<'s>) -> JsResult<()> {
    let later = is_later(url.get(cx, Field::Modified));
    url.set(cx, Field::Modified, Local::boolean(false));
    // As node reads it: before `size` and `toString`, whose changes of this URL are lost.
    let href = url.href(cx)?;
    let params = url.get(cx, Field::SearchParams);
    let search = match Params::of(cx, url.data, params, ParamsField::List) {
        Some((params, _)) if later => {
            let text = url_params::text_of(cx, params)?;
            after_question(cx, text)?
        }
        _ => search_of_params(cx, params)?,
    };
    let made = update(cx, href, Action::Search, search)?;
    set_fields(cx, url, made, false)
}

/// The write of the list that waits as [`LATER`], which a setter does before its own steps.
fn write_later<'s>(cx: &mut Cx<'s>, url: UrlObject<'s>) -> JsResult<()> {
    match is_later(url.get(cx, Field::Modified)) {
        true => write_back_now(cx, url),
        false => Ok(()),
    }
}

/// node's `#updateContext`: the fields of an update go to the URL. `None`: the update failed, and the
/// href is `false`, as in node. `new_search`: the update can change the search, so a list of the URL
/// gets the pairs of the new one.
fn set_fields<'s>(
    cx: &mut Cx<'s>,
    url: UrlObject<'s>,
    made: Option<Fields<'s>>,
    new_search: bool,
) -> JsResult<()> {
    let params = url.get(cx, Field::SearchParams);
    let modified = url.get(cx, Field::Modified);
    let params = Params::of(cx, url.data, params, ParamsField::List).map(|(params, _)| params);
    let before = match params {
        Some(params) if new_search => Some(match cx.to_boolean(modified) {
            true => search_of_params(cx, params.o.into())?.into(),
            false => search_of_href(cx, url)?,
        }),
        _ => None,
    };
    match made {
        Some([href, _, _, numbers @ ..]) => {
            url.set(cx, Field::Href, href);
            for (field, v) in NUMBERS.into_iter().zip(numbers) {
                url.set(cx, field, v);
            }
        }
        None => url.set(cx, Field::Href, Local::boolean(false)),
    }
    let Some(params) = params else {
        return Ok(());
    };
    // Each setter does the waiting write before its steps, so this one is of a change that ToString of
    // the setter's value made. node wrote it to the href at once, and the setter's href is the one from
    // before it: that write is lost.
    write_is_lost(cx, url);
    if let Some(before) = before {
        // node: "If the search string has updated, URL becomes the source of truth, and we update
        // URLSearchParams. Only do this when we're expecting it to have changed, otherwise a change to
        // hash etc. would incorrectly compare the URLSearchParams state to the empty URL search state."
        let after = search_of_href(cx, url)?;
        if !cx.is_strictly_equal(before, after) {
            params.set(cx, ParamsField::Text, Local::undefined());
            let after = to_text(cx, after)?;
            let list = url_params::parse_search(cx, after)?;
            params.set(cx, ParamsField::List, list);
            url.set(cx, Field::Modified, Local::boolean(false));
        }
    }
    write_back(cx, url)
}

fn write_is_lost<'s>(cx: &mut Cx<'s>, url: UrlObject<'s>) {
    if is_later(url.get(cx, Field::Modified)) {
        url.set(cx, Field::Modified, Local::boolean(false));
    }
}

/// The fields that [`super::fields_of`] gives after the first 3.
const NUMBERS: [Field; URL_FIELDS - 3] = [
    Field::ProtocolEnd,
    Field::UsernameEnd,
    Field::HostStart,
    Field::HostEnd,
    Field::Port,
    Field::PathnameStart,
    Field::SearchStart,
    Field::HashStart,
    Field::SchemeType,
];

/// node's `setURLSearchParamsModified`: the list of the URLSearchParams of the URL `url` changed.
pub(in crate::web) fn list_changed<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    url: Local<'s, JsObject>,
) -> JsResult<()> {
    let url = UrlObject::new(data, url);
    let had_search =
        is_later(url.get(cx, Field::Modified)) || url.at(cx, Field::SearchStart).is_some();
    if had_search {
        let params = url.get(cx, Field::SearchParams);
        // (an empty list takes node's steps: the URL has no search after them)
        if let Some((params, list)) = Params::of(cx, data, params, ParamsField::List)
            && url_params::is_plain_list(cx, params, list)?
        {
            url.set(cx, Field::Modified, Local::int32(LATER));
            return Ok(());
        }
    }
    url.set(cx, Field::Modified, Local::boolean(true));
    if !had_search {
        return Ok(());
    }
    // node: "If URL has an existing search, remove it without cascading back to URLSearchParams. Do this
    // to avoid any internal confusion about whether URLSearchParams or URL is up-to-date."
    let href = url.href(cx)?;
    let search = cx.new_string("")?;
    let made = update(cx, href, Action::Search, search)?;
    set_fields(cx, url, made, false)
}

struct SearchParams;

impl HostForm for SearchParams {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let like = Data::from(data)?
            .item(cx, Item::LikeUrl as u64)
            .as_object()?;
        let params = cx.field_of(this, like, Field::SearchParams as usize)?;
        params.is_object().then_some(params)
    }
}

/// `get searchParams`: made at the first read, from the search in the href.
fn search_params<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (url, _) = receiver(cx, this, &args, Reads::SearchParams)?;
    let kept = url.get(cx, Field::SearchParams);
    if kept.is_object() {
        return Ok(kept);
    }
    let list = match url.at(cx, Field::SearchStart) {
        Some(from) => {
            let href = url.href(cx)?;
            let len = cx.string_len(href);
            let to = url.at(cx, Field::HashStart).unwrap_or(len);
            url_params::parse_part(cx, href, from + 1, to.min(len))?
        }
        None => cx.new_array(),
    };
    let values = [list.into(), this, Local::undefined()];
    let params = Params::make(cx, url.data, None, values)?;
    url.set(cx, Field::SearchParams, params.o);
    url.set(cx, Field::Modified, Local::boolean(false));
    Ok(params.o.into())
}

// ---- the getters ---------------------------------------------------------------------------------------

struct Href;

impl HostForm for Href {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let like = Data::from(data)?
            .item(cx, Item::LikeUrl as u64)
            .as_object()?;
        let modified = cx.field_of(this, like, Field::Modified as usize)?;
        (modified.as_bool() == Some(false)).then_some(())?;
        cx.field_of(this, like, Field::Href as usize)
    }
}

/// Allocating `short_getter_gc` forms of the URL part getters: read the receiver's private slots
/// against `LikeUrl`, returning the cached empty string when the part is absent and a substring (or
/// ASCII decimal port) when present. Declines on non-URL receivers, subclasses, or failed-update
/// (`href === false`) URLs so the full host getter runs.
#[inline(always)]
fn url_part_slice<'s>(
    cx: &mut Cx<'s>,
    href: Local<'s, JsString>,
    from: usize,
    to: usize,
) -> Option<Local<'s>> {
    let len = cx.string_len(href);
    let from = from.min(len);
    let to = to.min(len).max(from);
    cx.substring(href, from, to).ok().map(Into::into)
}

struct Protocol;
impl HostForm for Protocol {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let like = Data::from(data)?
            .item(cx, Item::LikeUrl as u64)
            .as_object()?;
        let href = cx.field_of(this, like, Field::Href as usize)?.as_string()?;
        let end = usize::try_from(
            cx.field_of(this, like, Field::ProtocolEnd as usize)?
                .as_int32()?,
        )
        .ok()?;
        url_part_slice(cx, href, 0, end)
    }
}

struct Username;
impl HostForm for Username {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = Data::from(data)?;
        let like = data.item(cx, Item::LikeUrl as u64).as_object()?;
        let from = usize::try_from(
            cx.field_of(this, like, Field::ProtocolEnd as usize)?
                .as_int32()?,
        )
        .ok()?
        .checked_add(2)?;
        let to = usize::try_from(
            cx.field_of(this, like, Field::UsernameEnd as usize)?
                .as_int32()?,
        )
        .ok()?;
        if from >= to {
            return Some(data.item(cx, Item::Empty as u64));
        }
        let href = cx.field_of(this, like, Field::Href as usize)?.as_string()?;
        url_part_slice(cx, href, from, to)
    }
}

struct Password;
impl HostForm for Password {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = Data::from(data)?;
        let like = data.item(cx, Item::LikeUrl as u64).as_object()?;
        let from = usize::try_from(
            cx.field_of(this, like, Field::UsernameEnd as usize)?
                .as_int32()?,
        )
        .ok()?;
        let to = usize::try_from(
            cx.field_of(this, like, Field::HostStart as usize)?
                .as_int32()?,
        )
        .ok()?;
        if from >= to {
            return Some(data.item(cx, Item::Empty as u64));
        }
        let href = cx.field_of(this, like, Field::Href as usize)?.as_string()?;
        url_part_slice(cx, href, from + 1, to)
    }
}

#[inline(always)]
fn url_host_start<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    like: Local<'s, JsObject>,
    href: Local<'s, JsString>,
) -> Option<usize> {
    let at = usize::try_from(
        cx.field_of(this, like, Field::HostStart as usize)?
            .as_int32()?,
    )
    .ok()?;
    let flat = cx.flatten(href).ok()?;
    let sign = cx.code_unit_at(flat, at) == Some(u16::from(b'@'));
    Some(at + usize::from(sign))
}

struct Host;
impl HostForm for Host {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = Data::from(data)?;
        let like = data.item(cx, Item::LikeUrl as u64).as_object()?;
        let href = cx.field_of(this, like, Field::Href as usize)?.as_string()?;
        let from = url_host_start(cx, this, like, href)?;
        let host_end = usize::try_from(
            cx.field_of(this, like, Field::HostEnd as usize)?
                .as_int32()?,
        )
        .ok()?;
        if from == host_end {
            return Some(data.item(cx, Item::Empty as u64));
        }
        let to = usize::try_from(
            cx.field_of(this, like, Field::PathnameStart as usize)?
                .as_int32()?,
        )
        .ok()?;
        url_part_slice(cx, href, from, to)
    }
}

struct Hostname;
impl HostForm for Hostname {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = Data::from(data)?;
        let like = data.item(cx, Item::LikeUrl as u64).as_object()?;
        let href = cx.field_of(this, like, Field::Href as usize)?.as_string()?;
        let from = url_host_start(cx, this, like, href)?;
        let host_end = usize::try_from(
            cx.field_of(this, like, Field::HostEnd as usize)?
                .as_int32()?,
        )
        .ok()?;
        if from >= host_end {
            return Some(data.item(cx, Item::Empty as u64));
        }
        url_part_slice(cx, href, from, host_end)
    }
}

struct Port;
impl HostForm for Port {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = Data::from(data)?;
        let like = data.item(cx, Item::LikeUrl as u64).as_object()?;
        let port = cx.field_of(this, like, Field::Port as usize)?.as_int32()?;
        if port < 0 {
            return Some(data.item(cx, Item::Empty as u64));
        }
        let mut p = u16::try_from(port).ok()?;
        let mut buf = [0u8; 5];
        let mut i = buf.len();
        loop {
            i = i.checked_sub(1)?;
            *buf.get_mut(i)? = b'0' + (p % 10) as u8;
            p /= 10;
            if p == 0 {
                break;
            }
        }
        cx.new_string_latin1(buf.get(i..)?).ok().map(Into::into)
    }
}

struct Pathname;
impl HostForm for Pathname {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let like = Data::from(data)?
            .item(cx, Item::LikeUrl as u64)
            .as_object()?;
        let href = cx.field_of(this, like, Field::Href as usize)?.as_string()?;
        let from = usize::try_from(
            cx.field_of(this, like, Field::PathnameStart as usize)?
                .as_int32()?,
        )
        .ok()?;
        let search = cx
            .field_of(this, like, Field::SearchStart as usize)?
            .as_int32()?;
        let hash = cx
            .field_of(this, like, Field::HashStart as usize)?
            .as_int32()?;
        let len = cx.string_len(href);
        let to = if search >= 0 {
            search as usize
        } else if hash >= 0 {
            hash as usize
        } else {
            len
        };
        url_part_slice(cx, href, from, to)
    }
}

struct Search;
impl HostForm for Search {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = Data::from(data)?;
        let like = data.item(cx, Item::LikeUrl as u64).as_object()?;
        let modified = cx.field_of(this, like, Field::Modified as usize)?;
        (modified.as_bool() == Some(false)).then_some(())?;
        let search = cx
            .field_of(this, like, Field::SearchStart as usize)?
            .as_int32()?;
        if search < 0 {
            return Some(data.item(cx, Item::Empty as u64));
        }
        let href = cx.field_of(this, like, Field::Href as usize)?.as_string()?;
        let from = search as usize;
        let len = cx.string_len(href);
        let hash = cx
            .field_of(this, like, Field::HashStart as usize)?
            .as_int32()?;
        let to = if hash >= 0 {
            (hash as usize).min(len)
        } else {
            len
        };
        if to.saturating_sub(from) <= 1 {
            return Some(data.item(cx, Item::Empty as u64));
        }
        url_part_slice(cx, href, from, to)
    }
}

struct Hash;
impl HostForm for Hash {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = Data::from(data)?;
        let like = data.item(cx, Item::LikeUrl as u64).as_object()?;
        let hash = cx
            .field_of(this, like, Field::HashStart as usize)?
            .as_int32()?;
        if hash < 0 {
            return Some(data.item(cx, Item::Empty as u64));
        }
        let href = cx.field_of(this, like, Field::Href as usize)?.as_string()?;
        let from = hash as usize;
        let len = cx.string_len(href);
        if len <= from + 1 {
            return Some(data.item(cx, Item::Empty as u64));
        }
        url_part_slice(cx, href, from, len)
    }
}

/// `toString()`, `toJSON()` and `get href`.
fn href<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (url, _) = receiver(cx, this, &args, Reads::Brand)?;
    // node: "Updates to URLSearchParams are lazily propagated to URL, so we need to check we're in sync."
    write_back(cx, url)?;
    Ok(url.get(cx, Field::Href))
}

/// `get origin`.
fn origin<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (url, href) = receiver(cx, this, &args, Reads::Context)?;
    let href = text_of_href(cx, href)?;
    let end = url.start(cx, Field::ProtocolEnd);
    match url.scheme_type(cx) {
        FILE_SCHEME => {}
        NOT_SPECIAL => {
            let protocol = part(cx, href, 0, Some(end))?;
            if is_text(cx, protocol, "blob:")?
                && let Some(origin) = origin_of_blob(cx, url.data, this)?
            {
                return Ok(origin);
            }
        }
        _ => {
            // `protocol//host`: with no credentials it is the start of the href.
            if url.start(cx, Field::HostStart) == end + 2
                && url.host_start(cx, href)? == end + 2
                && url.has_class_getter(cx, Item::HostKey)
            {
                let to = url.start(cx, Field::PathnameStart);
                return part(cx, href, 0, Some(to));
            }
            let protocol = part(cx, href, 0, Some(end))?;
            let host = cx.get_v(this, "host")?;
            return join(cx, protocol, "//", host);
        }
    }
    Ok(cx.new_string("null")?.into())
}

/// `${a}${between}${b}`
fn join<'s>(cx: &mut Cx<'s>, a: Local<'s>, between: &str, b: Local<'s>) -> JsResult<Local<'s>> {
    let a = cx.to_string(a)?;
    let b = cx.to_string(b)?;
    let between = cx.new_string(between)?;
    Ok(cx.concat_all(&[a, between, b])?.into())
}

fn is_text<'s>(cx: &mut Cx<'s>, v: Local<'s>, text: &str) -> JsResult<bool> {
    match v.as_string() {
        Some(s) if cx.string_len(s) == text.len() => Ok(cx.to_rust_string(s)? == text),
        _ => Ok(false),
    }
}

/// The origin of a `blob:` URL: the one of the URL in its path, if that is `http:` or `https:`. A throw of
/// the parse and of the getters of the new URL gives `None`, as node's try block.
fn origin_of_blob<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let path = cx.get_v(this, "pathname")?;
    let len = cx.get_v(path, "length")?;
    let len = match len.as_number() {
        Some(len) => len,
        None => cx.to_number(len)?,
    };
    if len.is_nan() || len <= 0.0 {
        return Ok(None);
    }
    match origin_of_path(cx, data, path) {
        Ok(origin) => Ok(origin),
        Err(t) => {
            cx.catch_exception(t)?;
            Ok(None)
        }
    }
}

fn origin_of_path<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    path: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let path = to_text(cx, path)?;
    let url = url_of_text(cx, data, path)?;
    if ![HTTP, HTTPS].contains(&url.scheme_type(cx)) {
        return Ok(None);
    }
    let protocol = cx.get(url.o, "protocol")?;
    let protocol = cx.to_string(protocol)?;
    let host = cx.get(url.o, "host")?;
    join(cx, protocol.into(), "//", host).map(Some)
}

/// `get protocol`.
fn protocol<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (url, href) = receiver(cx, this, &args, Reads::Context)?;
    let href = text_of_href(cx, href)?;
    let end = url.start(cx, Field::ProtocolEnd);
    part(cx, href, 0, Some(end))
}

/// `get username`.
fn username<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (url, href) = receiver(cx, this, &args, Reads::Context)?;
    let href = text_of_href(cx, href)?;
    let from = url.start(cx, Field::ProtocolEnd) + 2;
    let to = url.start(cx, Field::UsernameEnd);
    match from < to {
        true => part(cx, href, from, Some(to)),
        false => empty(cx, href),
    }
}

/// `get password`.
fn password<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (url, href) = receiver(cx, this, &args, Reads::Context)?;
    let href = text_of_href(cx, href)?;
    let from = url.start(cx, Field::UsernameEnd);
    let to = url.start(cx, Field::HostStart);
    match from < to {
        true => part(cx, href, from + 1, Some(to)),
        false => empty(cx, href),
    }
}

/// `get host`.
fn host<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (url, href) = receiver(cx, this, &args, Reads::Context)?;
    let href = text_of_href(cx, href)?;
    let from = url.host_start(cx, href)?;
    // node: "If we have an empty host, then the space between components.host_end and
    // components.pathname_start may be occupied by /."
    if from == url.start(cx, Field::HostEnd) {
        return empty(cx, href);
    }
    let to = url.start(cx, Field::PathnameStart);
    part(cx, href, from, Some(to))
}

/// `get hostname`.
fn hostname<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (url, href) = receiver(cx, this, &args, Reads::Context)?;
    let href = text_of_href(cx, href)?;
    let from = url.host_start(cx, href)?;
    let to = url.start(cx, Field::HostEnd);
    part(cx, href, from, Some(to))
}

/// `get port`.
fn port<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (url, href) = receiver(cx, this, &args, Reads::Context)?;
    match url.at(cx, Field::Port) {
        Some(port) => Ok(cx.to_string(Local::number(port as f64))?.into()),
        None => {
            let href = text_of_href(cx, href)?;
            empty(cx, href)
        }
    }
}

/// `get pathname`.
fn pathname<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (url, href) = receiver(cx, this, &args, Reads::Context)?;
    let href = text_of_href(cx, href)?;
    let from = url.start(cx, Field::PathnameStart);
    let to = match url.at(cx, Field::SearchStart) {
        Some(to) => Some(to),
        None => url.at(cx, Field::HashStart),
    };
    part(cx, href, from, to)
}

/// `get search`.
fn search<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (url, _) = receiver(cx, this, &args, Reads::Brand)?;
    write_back(cx, url)?;
    search_of_href(cx, url)
}

/// `get hash`.
fn hash<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (url, href) = receiver(cx, this, &args, Reads::Context)?;
    let href = text_of_href(cx, href)?;
    match url.at(cx, Field::HashStart) {
        Some(from) if cx.string_len(href) > from + 1 => part(cx, href, from, None),
        _ => empty(cx, href),
    }
}

// ---- the setters ---------------------------------------------------------------------------------------

/// `url.x = value` for each part but the href and the search.
#[inline(never)]
fn set_part<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    action: Action,
) -> JsResult<Local<'s>> {
    let (url, _) = receiver(cx, this, args, Reads::Context)?;
    write_later(cx, url)?;
    // (the href from before ToString of the value, which can run code)
    let href = url.href(cx)?;
    let value = to_text(cx, args.get(0))?;
    if let Some(made) = update(cx, href, action, value)? {
        set_fields(cx, url, Some(made), false)?;
    }
    Ok(Local::undefined())
}

macro_rules! setters {
    ($($name:ident $action:ident)*) => {$(
        fn $name<'s>(
            cx: &mut Cx<'s>,
            this: Local<'s>,
            args: Args<'s>,
            _nt: Local<'s>,
        ) -> JsResult<Local<'s>> {
            set_part(cx, this, &args, Action::$action)
        }
    )*};
}

setters! {
    set_protocol Protocol
    set_username Username
    set_password Password
    set_host Host
    set_hostname Hostname
    set_port Port
    set_pathname Pathname
    set_hash Hash
}

/// `url.href = value`: the value becomes a string before the brand check.
fn set_href<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let value = to_text(cx, args.get(0))?;
    let (url, _) = receiver(cx, this, &args, Reads::Context)?;
    write_later(cx, url)?;
    let href = url.href(cx)?;
    let Some(made) = update(cx, href, Action::Href, value)? else {
        let fields = [("input", value.into())];
        let text = units("Invalid URL");
        return Err(coded(cx, Code::InvalidUrl, &text, &fields));
    };
    set_fields(cx, url, Some(made), true)?;
    Ok(Local::undefined())
}

/// `url.search = value`.
fn set_search<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (url, _) = receiver(cx, this, &args, Reads::Context)?;
    write_later(cx, url)?;
    let href = url.href(cx)?;
    let value = to_text(cx, args.get(0))?;
    let value = well_formed(cx, value)?;
    write_later(cx, url)?;
    if let Some(made) = update(cx, href, Action::Search, value)? {
        set_fields(cx, url, Some(made), true)?;
    }
    Ok(Local::undefined())
}

// ---- util.inspect --------------------------------------------------------------------------------------

/// The public members that the custom form shows, in node's order.
const SHOWN: [&str; 12] = [
    "href",
    "origin",
    "protocol",
    "username",
    "password",
    "host",
    "hostname",
    "port",
    "pathname",
    "search",
    "searchParams",
    "hash",
];

/// `[util.inspect.custom](depth, opts)`.
fn inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let opts = args.get(1);
    if too_deep(args.get(0)) {
        return Ok(this);
    }
    let class = match constructor_of(cx, this)? {
        Some(class) => class,
        None => data.item(cx, Item::Url as u64),
    };
    let proto = cx.new_object();
    cx.create_data_property_or_throw(proto, "constructor", class)?;
    let shown = cx.new_object_with_proto(proto);
    for key in SHOWN {
        let v = cx.get_v(this, key)?;
        cx.put(shown, key, v)?;
    }
    let hidden = cx.get_v(opts, "showHidden")?;
    if cx.to_boolean(hidden) {
        let Some((url, _)) = UrlObject::of(cx, data, this, Field::Href) else {
            return Err(bad_receiver(cx, this, Reads::Context));
        };
        let name = cx.new_string("context")?;
        let symbol = cx.new_symbol(name)?;
        let state = context_view(cx, url)?;
        cx.put(shown, symbol, state)?;
    }
    let mut text = Vec::new();
    let name = cx.get_v(class, "name")?;
    push_value(cx, &mut text, name)?;
    push(&mut text, " ");
    let inner = inspect_with(cx, shown.into(), opts)?;
    push(&mut text, &inner);
    Ok(cx.new_string_utf16(&text)?.into())
}

/// `util.inspect(v, opts)` of the runtime, not one that a program patched.
pub(in crate::web) fn inspect_with<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    opts: Local<'s>,
) -> JsResult<String> {
    let no = Local::undefined();
    let opts = node_inspect::Options::from_call(cx, 2, opts, no, no)?;
    node_inspect::inspect_with(cx, v, &opts)
}

/// node's class `URLContext`, which `showHidden` prints: a view of the private fields.
fn context_class(t: &mut HostTable) {
    t.class("URLContext", 1, no_context);
    t.getter("hasPort", has_port);
    t.getter("hasSearch", has_search);
    t.getter("hasHash", has_hash);
}

/// The fields of node's URLContext, in its order.
const CONTEXT: [(&str, Field); 10] = [
    ("href", Field::Href),
    ("protocol_end", Field::ProtocolEnd),
    ("username_end", Field::UsernameEnd),
    ("host_start", Field::HostStart),
    ("host_end", Field::HostEnd),
    ("pathname_start", Field::PathnameStart),
    ("search_start", Field::SearchStart),
    ("hash_start", Field::HashStart),
    ("port", Field::Port),
    ("scheme_type", Field::SchemeType),
];

/// node's number for a part that the URL does not have (`uint32_t(-1)`).
const OMITTED: f64 = u32::MAX as f64;

fn context_view<'s>(cx: &mut Cx<'s>, url: UrlObject<'s>) -> JsResult<Local<'s>> {
    let class = cx.new_host_class(context_class, Local::undefined(), None)?;
    let proto = cx.get(class, "prototype")?;
    let Some(proto) = proto.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: a class with no prototype"));
    };
    let view = cx.new_object_with_proto(proto);
    for (name, field) in CONTEXT {
        let v = match url.get(cx, field) {
            v if v.as_int32() == Some(-1) => Local::number(OMITTED),
            v => v,
        };
        cx.create_data_property_or_throw(view, name, v)?;
    }
    Ok(view.into())
}

fn no_context<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(cx.throw_type_error("Illegal constructor"))
}

fn has<'s>(cx: &mut Cx<'s>, this: Local<'s>, key: &str) -> JsResult<Local<'s>> {
    let v = cx.get_v(this, key)?;
    Ok(Local::boolean(v.as_number() != Some(OMITTED)))
}

fn has_port<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    has(cx, this, "port")
}

fn has_search<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    has(cx, this, "search_start")
}

fn has_hash<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    has(cx, this, "hash_start")
}

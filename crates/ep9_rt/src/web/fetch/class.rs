//! The objects of `lib/fetch.js` that Rust makes: `new Headers`, `new Response`, the Request of
//! `Ep9.serve`, and what the getters `headers` and `body` make. A class of the lib has one private
//! field, `#s`, with an Array (the state; the head of the lib has the items). Rust knows the private
//! name, so it makes an object of the class, and reads its state, with no call into JS.
//!
//! ```text
//!  new Response(body, init)
//!     │ host_response
//!     ├─ body: none, a string, a handle;  init: none, a plain object of data properties, a
//!     │  Response with nothing changed;  its headers: none, a Headers with nothing changed, a
//!     │  plain object of primitives;  a status and a text that are right
//!     │        ─► the state, with no code of the user run
//!     └─ any other input ─► responseSteps(body, init) of the lib: the steps of undici, from the
//!                           start (nothing was read yet, or only what no code can see)
//! ```
//!
//! What makes the first way safe: a `[[Get]]` that the steps do is a data property of a plain
//! object (`Cx::own_data_fields`), or finds nothing and runs nothing (`Cx::reads_undefined`), or is
//! a member of a class of the lib that is still the one that the lib put there (`Cx::own_is`). An
//! input that must throw takes the second way, so the errors and their order are those of the lib.

use ep9_vm::{
    Args, Cx, HostFn, IntrinsicId, JsArray, JsKey, JsObject, JsResult, JsStr, JsString, Local,
    PropertyDescriptor, WellKnownSymbol,
};

use super::headers::{
    FLAG_BITS, FLAG_HAS_EMPTY, FLAG_SHARED, NameTarget, Names, copy_dense, find_name,
    list_len_even, well_formed,
};
use super::list::header_record;
use super::{put_slot, slot, slots};

/// The content type of a string body.
const TEXT_PLAIN: &str = "text/plain;charset=UTF-8";

/// The items of the state of a Response and of a Request (see the head of `lib/fetch.js`).
const SRC: u64 = 0;
const USED: u64 = 1;
const HS: u64 = 2;
const HANDLE: u64 = 3;
const HLIST: u64 = 4;
const HFLAGS: u64 = 5;
const HBOX: u64 = 6;
const HEADERS: u64 = 7;
/// Of a Request.
const RID: u64 = 12;
/// The number of items of the state of a Response.
const RESPONSE_LEN: usize = 10;

/// The items of the state of a handle: `[src, disturbed, locked]` ([`SRC`] is the first here too).
const DISTURBED: u64 = 1;
const LOCKED: u64 = 2;

/// The Array in the closure data of each function here (`n.fetchClasses` makes it): the private name,
/// the prototype and an instance (`…Like`) of each class, then what the constructors need.
#[derive(Clone, Copy)]
#[repr(usize)]
enum Part {
    Response,
    ResponseProto,
    ResponseLike,
    /// `['content-type', 'text/plain;charset=UTF-8']`, and `[]`: lists that every holder shares.
    TextList,
    EmptyList,
    /// The empty string.
    EmptyText,
    Request,
    RequestProto,
    RequestLike,
    Headers,
    HeadersProto,
    HeadersLike,
    Handle,
    HandleProto,
    HandleLike,
    /// `Headers.prototype.entries`, and 3 getters of `Response.prototype`, as the lib made them.
    Entries,
    GetHeaders,
    GetStatus,
    GetStatusText,
    /// The property keys "headers", "status", "statusText" and "entries".
    KeyHeaders,
    KeyStatus,
    KeyStatusText,
    KeyEntries,
    /// The table of [`Names`].
    Names,
    /// `headersSteps`, `responseSteps` and `throwIllegalInvocation` of the lib.
    HeadersSteps,
    ResponseSteps,
    BadThis,
}

const PARTS: usize = Part::BadThis as usize + 1;

/// The parts.
#[derive(Clone, Copy)]
struct Parts<'s>(Local<'s, JsArray>);

impl<'s> Parts<'s> {
    /// The parts of the function that runs.
    fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Parts<'s>> {
        match cx.closure_data(args.callee()).as_array() {
            Some(parts) => Ok(Parts(parts)),
            None => Err(cx.throw_type_error("ep9_rt: broken fetch classes")),
        }
    }

    fn get(&self, cx: &Cx<'s>, part: Part) -> Local<'s> {
        // The Array has each `Part`.
        cx.dense_element(self.0, part as u64)
            .unwrap_or(Local::undefined())
    }

    /// The private name `part`, or the property key.
    fn key(&self, cx: &mut Cx<'s>, part: Part) -> Local<'s, JsKey> {
        match cx.as_key(self.get(cx, part)) {
            Some(key) => key,
            None => cx.key(""),
        }
    }

    /// The state of `v` when it is an object of the class with the private name `class`.
    fn state(&self, cx: &mut Cx<'s>, class: Part, v: Local<'s>) -> Option<Local<'s, JsArray>> {
        let name = self.key(cx, class);
        cx.private_get(v, name)?.as_array()
    }

    /// The state of `v` when it is an object of the class `class` that user code did not change: it
    /// has the prototype of its class, and no property of its own.
    fn plain_state(
        &self,
        cx: &mut Cx<'s>,
        class: Part,
        proto: Part,
        v: Local<'s>,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        let (Some(state), Some(o)) = (self.state(cx, class, v), v.as_object()) else {
            return Ok(None);
        };
        // Not a proxy, which has no private field: no trap runs.
        let same = cx.own_data_fields(o, &mut []) == Some(0)
            && cx.get_prototype_of(o)?.is_same_bits(&self.get(cx, proto));
        Ok(same.then_some(state))
    }

    /// The state of the receiver `this` of a member of `class`; the `TypeError` "Illegal invocation" of
    /// the lib when it is none.
    fn receiver(
        &self,
        cx: &mut Cx<'s>,
        class: Part,
        this: Local<'s>,
    ) -> JsResult<Local<'s, JsArray>> {
        if let Some(state) = self.state(cx, class, this) {
            return Ok(state);
        }
        let bad_this = self.get(cx, Part::BadThis);
        cx.call(bad_this, Local::undefined(), &[])?;
        Err(cx.throw_type_error("Illegal invocation"))
    }

    /// Whether `proto` has, for each pair, the member that the lib put there.
    fn members_are(
        &self,
        cx: &mut Cx<'s>,
        proto: Part,
        members: impl IntoIterator<Item = (Part, Part)>,
    ) -> bool {
        let Some(proto) = self.get(cx, proto).as_object() else {
            return false;
        };
        members.into_iter().all(|(key, member)| {
            let key = self.key(cx, key);
            cx.own_is(proto, key, self.get(cx, member))
        })
    }

    /// Whether `Headers.prototype.entries` is the one of the lib. The steps read it for each object that
    /// is a HeadersInit, so a getter there would run.
    fn has_entries(&self, cx: &mut Cx<'s>) -> bool {
        self.members_are(cx, Part::HeadersProto, [(Part::KeyEntries, Part::Entries)])
    }

    /// With [`Parts::has_entries`]: whether a Headers that user code did not change stands for its list,
    /// as its iterator is the one of the lib.
    fn has_iterator(&self, cx: &mut Cx<'s>) -> bool {
        let iterator = cx.well_known_symbol(WellKnownSymbol::ITERATOR).into();
        self.get(cx, Part::HeadersProto)
            .as_object()
            .is_some_and(|proto| cx.own_is(proto, iterator, self.get(cx, Part::Entries)))
    }

    /// A new object of the class `class` with the state `state`. `proto` is the one of its class
    /// when `None`.
    fn object(
        &self,
        cx: &mut Cx<'s>,
        class: Part,
        proto: Option<Local<'s, JsObject>>,
        state: Local<'s, JsArray>,
    ) -> JsResult<Local<'s, JsObject>> {
        let (of_class, like) = match class {
            Part::Response => (Part::ResponseProto, Part::ResponseLike),
            Part::Request => (Part::RequestProto, Part::RequestLike),
            Part::Headers => (Part::HeadersProto, Part::HeadersLike),
            _ => (Part::HandleProto, Part::HandleLike),
        };
        if proto.is_none()
            && let Some(like) = self.get(cx, like).as_object()
            && let Some(o) = cx.new_object_like(like, state)
        {
            return Ok(o);
        }
        let Some(proto) = proto.or_else(|| self.get(cx, of_class).as_object()) else {
            return Err(cx.throw_type_error("ep9_rt: broken fetch classes"));
        };
        let name = self.key(cx, class);
        Ok(cx.new_private_object(proto, name, state))
    }
}

/// The prototype for the object of a constructor call: `None` is the one of the class (`new C`),
/// else the one of new.target, whose getter can run code. The `TypeError` of a class for a call.
fn proto_of_new<'s>(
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

/// The state that `steps` of the lib gives.
fn state_of_steps<'s>(
    cx: &mut Cx<'s>,
    steps: Local<'s>,
    args: &[Local<'s>],
) -> JsResult<Local<'s, JsArray>> {
    match cx.call(steps, Local::undefined(), args)?.as_array() {
        Some(state) => Ok(state),
        None => Err(cx.throw_type_error("ep9_rt: broken fetch classes")),
    }
}

/// The header list of an init.
struct InitList<'s> {
    list: Local<'s, JsArray>,
    /// `FLAG_SHARED` for the list of another object.
    flags: u32,
    /// The list has the content type of the body.
    typed: bool,
    /// The other holder of the list: its state, the item with its flags, and these flags.
    holder: Option<(Local<'s, JsArray>, u64, u32)>,
}

impl<'s> InitList<'s> {
    /// The list `list` of the state `holder`, whose item `at` has the flags `flags`. `None` for a
    /// list with an empty value: undici joins its values then.
    fn shared(
        holder: Local<'s, JsArray>,
        at: u64,
        list: Local<'s>,
        flags: Local<'s>,
    ) -> Option<InitList<'s>> {
        let flags = flags.as_number()? as u32;
        (flags & FLAG_HAS_EMPTY == 0).then_some(InitList {
            list: list.as_array()?,
            flags: flags & FLAG_BITS | FLAG_SHARED,
            typed: false,
            holder: Some((holder, at, flags)),
        })
    }

    /// Tells the other holder that its list is shared.
    fn share(&self, cx: &mut Cx<'s>) -> JsResult<()> {
        match self.holder {
            Some((state, at, flags)) if flags & FLAG_SHARED == 0 => {
                let flags = Local::number(f64::from(flags | FLAG_SHARED));
                put_slot(cx, state, at, flags)
            }
            _ => Ok(()),
        }
    }
}

/// `convertHeadersInit(v)` of the lib, for a Headers and for a plain object of primitives; `None`: the
/// lib takes the steps.
fn init_list<'s>(
    cx: &mut Cx<'s>,
    parts: &Parts<'s>,
    v: Local<'s>,
    content_type: Option<Local<'s, JsString>>,
) -> JsResult<Option<InitList<'s>>> {
    let Some(o) = v.as_object() else {
        return Ok(None);
    };
    if !parts.has_entries(cx) {
        return Ok(None);
    }
    if let Some(state) = parts.plain_state(cx, Part::Headers, Part::HeadersProto, v)? {
        if !parts.has_iterator(cx) {
            return Ok(None);
        }
        let [list, _, flags] = slots(cx, state, 0)?;
        return Ok(InitList::shared(state, 2, list, flags));
    }
    let iterator = cx.well_known_symbol(WellKnownSymbol::ITERATOR).into();
    if !cx.reads_undefined(o, iterator) {
        return Ok(None);
    }
    let names = Names::of(parts.get(cx, Part::Names));
    let list = header_record(cx, names, o, content_type)?;
    Ok(list.map(|list| InitList {
        list,
        flags: 0,
        typed: content_type.is_some(),
        holder: None,
    }))
}

/// `new Headers(init)`.
fn host_headers<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let proto = proto_of_new(cx, &args, new_target, "Headers")?;
    let parts = Parts::of(cx, &args)?;
    let init = args.get(0);
    let list = if init.is_undefined() {
        parts
            .get(cx, Part::EmptyList)
            .as_array()
            .map(|list| InitList {
                list,
                flags: FLAG_SHARED,
                typed: false,
                holder: None,
            })
    } else {
        init_list(cx, &parts, init, None)?
    };
    let state = match list {
        Some(init) => {
            init.share(cx)?;
            let flags = Local::number(f64::from(init.flags));
            cx.new_record(&[init.list.into(), Local::null(), flags])
        }
        None => state_of_steps(cx, parts.get(cx, Part::HeadersSteps), &[init])?,
    };
    Ok(parts.object(cx, Part::Headers, proto, state)?.into())
}

/// The init of a Response, read.
struct Init<'s> {
    headers: Option<InitList<'s>>,
    /// 200 to 599.
    status: i32,
    /// A right reason phrase.
    status_text: Local<'s>,
}

/// The status of an init with the value `v`; `None`: the lib takes the steps.
fn status_of(v: Local<'_>) -> Option<i32> {
    if v.is_undefined() {
        return Some(200);
    }
    // 101 is no status of a constructor.
    let code = v.as_number()?;
    (code.fract() == 0.0 && (200.0..=599.0).contains(&code)).then_some(code as i32)
}

/// Whether `text` is right as a reason phrase (`isReasonPhrase` of the lib). False for a text with
/// 2 bytes for each unit: the lib takes the steps.
fn is_reason_phrase<'s>(cx: &mut Cx<'s>, text: Local<'s, JsString>) -> JsResult<bool> {
    let text = cx.flatten(text)?;
    Ok(match cx.json_units(text) {
        JsStr::Latin1(units) => units.iter().all(|c| matches!(c, 9 | 32..=126 | 128..)),
        JsStr::Utf16(_) => false,
    })
}

/// Reads `init` (not undefined, not null) as the steps of the lib do; `None`: the lib does it.
fn read_init<'s>(
    cx: &mut Cx<'s>,
    parts: &Parts<'s>,
    init: Local<'s>,
    content_type: Option<Local<'s, JsString>>,
) -> JsResult<Option<Init<'s>>> {
    let Some(o) = init.as_object() else {
        return Ok(None);
    };
    if let Some(state) = parts.plain_state(cx, Part::Response, Part::ResponseProto, init)? {
        let getters = [
            (Part::KeyHeaders, Part::GetHeaders),
            (Part::KeyStatus, Part::GetStatus),
            (Part::KeyStatusText, Part::GetStatusText),
        ];
        if !parts.members_are(cx, Part::ResponseProto, getters) {
            return Ok(None);
        }
        let [list, flags, _, headers, status, status_text] = slots(cx, state, HLIST)?;
        let list = if !headers.is_null() {
            // Code has this Headers, so it can have changed it.
            init_list(cx, parts, headers, content_type)?
        } else if parts.has_entries(cx) && parts.has_iterator(cx) {
            // The list of the Headers that `init.headers` would make: it is not made for this.
            InitList::shared(state, HFLAGS, list, flags)
        } else {
            None
        };
        let (Some(list), Some(status)) = (list, status_of(status)) else {
            return Ok(None);
        };
        return Ok(Some(Init {
            headers: Some(list),
            status,
            status_text,
        }));
    }
    let keys = [Part::KeyHeaders, Part::KeyStatus, Part::KeyStatusText];
    let mut fields = [(parts.key(cx, Part::KeyHeaders), Local::undefined()); 8];
    let Some(count) = cx.own_data_fields(o, &mut fields) else {
        return Ok(None);
    };
    let mut values = [Local::undefined(); 3];
    for (slot, key) in values.iter_mut().zip(keys) {
        let key = parts.key(cx, key);
        let mut own = fields.iter().take(count);
        if let Some(&(_, v)) = own.find(|(k, _)| k.is_same_bits(&key)) {
            *slot = v;
        } else if !cx.reads_undefined(o, key) {
            return Ok(None);
        }
    }
    let [headers, status, status_text] = values;
    // These two first: an init that is for the steps then costs no header list here.
    let Some(status) = status_of(status) else {
        return Ok(None);
    };
    let status_text = if status_text.is_undefined() {
        parts.get(cx, Part::EmptyText)
    } else {
        match status_text.as_string() {
            Some(text) if is_reason_phrase(cx, text)? => status_text,
            _ => return Ok(None),
        }
    };
    let headers = if headers.is_undefined() {
        None
    } else {
        let Some(list) = init_list(cx, parts, headers, content_type)? else {
            return Ok(None);
        };
        Some(list)
    };
    Ok(Some(Init {
        headers,
        status,
        status_text,
    }))
}

/// The state of `new Response(body, init)` ([`RESPONSE_LEN`] items); `None`: the lib takes the steps.
fn response_state<'s>(
    cx: &mut Cx<'s>,
    parts: &Parts<'s>,
    body: Local<'s>,
    init: Local<'s>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let text_list = parts.get(cx, Part::TextList);
    let [name, text_plain]: [Local<'s>; 2] = slots(cx, text_list, 0)?;
    // The source of the body, the state of a handle, and the content type that the body needs.
    let (src, hs, content_type) = if body.is_undefined() || body.is_null() {
        (Local::null(), Local::null(), None)
    } else if let Some(text) = body.as_string() {
        let proto = cx.intrinsic(IntrinsicId::StringPrototype);
        let key = cx.well_known_symbol(WellKnownSymbol::ASYNC_ITERATOR);
        if !cx.reads_undefined(proto, key.into()) {
            return Ok(None);
        }
        let text = well_formed(cx, text)?;
        (text.into(), Local::null(), text_plain.as_string())
    } else if let Some(hs) = parts.state(cx, Part::Handle, body) {
        let [src, disturbed, locked] = slots(cx, hs, 0)?;
        if cx.to_boolean(disturbed) || cx.to_boolean(locked) {
            return Ok(None);
        }
        (src, hs.into(), None)
    } else {
        return Ok(None);
    };
    let mut status = 200;
    let mut status_text = parts.get(cx, Part::EmptyText);
    let mut headers = None;
    if !init.is_undefined() && !init.is_null() {
        let Some(read) = read_init(cx, parts, init, content_type)? else {
            return Ok(None);
        };
        // These have no body.
        if matches!(read.status, 204 | 205 | 304) && !src.is_null() {
            return Ok(None);
        }
        status = read.status;
        status_text = read.status_text;
        headers = read.headers;
    }
    let (list, flags) = match (headers, content_type) {
        (None, Some(_)) => (text_list, FLAG_SHARED),
        (None, None) => (parts.get(cx, Part::EmptyList), FLAG_SHARED),
        (Some(init), Some(text)) if !init.typed => {
            let Some(with) = with_content_type(cx, init.list, name, text)? else {
                return Ok(None);
            };
            // Shared as before, or a new list.
            let own = !with.is_same_bits(&init.list);
            if !own {
                init.share(cx)?;
            }
            let flags = if own {
                init.flags & !FLAG_SHARED
            } else {
                init.flags
            };
            (with.into(), flags)
        }
        (Some(init), _) => {
            init.share(cx)?;
            (init.list.into(), init.flags)
        }
    };
    let null = Local::null();
    let handle = if hs.is_null() { null } else { body };
    let state: [Local<'s>; RESPONSE_LEN] = [
        src,
        Local::boolean(false),
        hs,
        handle,
        list,
        Local::number(f64::from(flags)),
        null,
        null,
        Local::int32(status),
        status_text,
    ];
    Ok(Some(cx.new_record(&state)))
}

/// `list` when it has the name `name` ("content-type"), else a copy with the pair (`name`, `value`)
/// at the end; `None` for a list with a hole.
fn with_content_type<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    name: Local<'s>,
    value: Local<'s, JsString>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let (Some(len), Some(text)) = (list_len_even(cx, list), name.as_string()) else {
        return Ok(None);
    };
    let target = match cx.as_key(name) {
        Some(key) => NameTarget::Key(text, key),
        None => NameTarget::Str(text),
    };
    match find_name(cx, list, len, &target, true)? {
        None => Ok(None),
        Some(found) if found.first.is_some() => Ok(Some(list)),
        Some(_) => copy_dense(cx, list, len, &[name, value.into()]),
    }
}

/// `new Response(body = null, init = undefined)`.
fn host_response<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let proto = proto_of_new(cx, &args, new_target, "Response")?;
    let parts = Parts::of(cx, &args)?;
    let (body, init) = (args.get(0), args.get(1));
    let state = match response_state(cx, &parts, body, init)? {
        Some(state) => state,
        None => state_of_steps(cx, parts.get(cx, Part::ResponseSteps), &[body, init])?,
    };
    Ok(parts.object(cx, Part::Response, proto, state)?.into())
}

/// What a request turn of `src/serve.rs` needs of the classes.
#[derive(Clone, Copy)]
pub(crate) struct ServeParts<'s> {
    /// An instance of Request, for [`Cx::new_object_like`].
    pub(crate) request: Local<'s, JsObject>,
    /// The private name of a Response.
    pub(crate) response: Local<'s>,
    /// The header list of an answer with a string body and no other header: every such state has this
    /// one.
    pub(crate) text_list: Local<'s>,
}

/// The parts, from `serveRequest` of the record of the lib: `None` when user code put another
/// function there.
pub(crate) fn serve_parts<'s>(cx: &Cx<'s>, serve_request: Local<'s>) -> Option<ServeParts<'s>> {
    let data = cx.closure_data(serve_request).as_array()?;
    if !cx.array_length_is(data, PARTS as u64) {
        return None;
    }
    let parts = Parts(data);
    let response = parts.get(cx, Part::Response);
    let text_list = parts.get(cx, Part::TextList);
    let request = parts.get(cx, Part::RequestLike).as_object()?;
    (response.is_symbol() && text_list.as_array().is_some()).then_some(ServeParts {
        request,
        response,
        text_list,
    })
}

/// The status, the body and the header list of a Response.
pub(crate) struct Taken<'s> {
    pub(crate) status: Local<'s>,
    /// Null, a string or a Uint8Array.
    pub(crate) src: Local<'s>,
    pub(crate) list: Local<'s>,
}

/// Takes the body of the Response with the state `state`; `None`, and nothing changed, when it was
/// read or is locked.
///
/// The state lets go of the body: `true` comes in its place, which no step reads (each one tests
/// `used`, or the flags of the handle, before). An old word on the native stack can hold the last
/// Response for a while (the conservative scan), and then it holds no large body.
pub(crate) fn take_response<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
) -> JsResult<Option<Taken<'s>>> {
    let items: [Local<'s>; RESPONSE_LEN] = slots(cx, state, 0)?;
    let [src, used, hs, _, hlist, _, hbox, _, status, _] = items;
    let yes = Local::boolean(true);
    if !src.is_null() {
        if let Some(hs) = hs.as_array() {
            let [disturbed, locked] = slots(cx, hs, DISTURBED)?;
            if cx.to_boolean(disturbed) || cx.to_boolean(locked) {
                return Ok(None);
            }
            put_slot(cx, hs, SRC, yes)?;
            put_slot(cx, hs, DISTURBED, yes)?;
            put_slot(cx, hs, LOCKED, yes)?;
        } else {
            if cx.to_boolean(used) {
                return Ok(None);
            }
            put_slot(cx, state, USED, yes)?;
        }
        put_slot(cx, state, SRC, yes)?;
    }
    let list = match hbox.as_array() {
        Some(hbox) => slot(cx, hbox, 0)?,
        None => hlist,
    };
    Ok(Some(Taken { status, src, list }))
}

/// `serveRequest(method, url, body, rid)`: a Request of `Ep9.serve`.
fn host_serve_request<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = Parts::of(cx, &args)?;
    let state = request_state(cx, args.get(0), args.get(1), args.get(2), args.get(3));
    Ok(parts.object(cx, Part::Request, None, state)?.into())
}

/// The state of a Request of `Ep9.serve` (13 items): a URL and a method that the server checked, the
/// body (null or a Uint8Array), the token `rid`. Its header list comes at the first read.
pub(crate) fn request_state<'s>(
    cx: &mut Cx<'s>,
    method: Local<'s>,
    url: Local<'s>,
    body: Local<'s>,
    rid: Local<'s>,
) -> Local<'s, JsArray> {
    let (null, no, flags) = (Local::null(), Local::boolean(false), Local::int32(0));
    cx.new_record(&[
        body, no, null, null, null, flags, null, null, method, url, no, null, rid,
    ])
}

/// `newResponse(state)`: a Response with this state.
fn host_new_response<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    object_of_state(cx, &args, Part::Response)
}

/// `newRequest(state)`: a Request with this state.
fn host_new_request<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    object_of_state(cx, &args, Part::Request)
}

fn object_of_state<'s>(cx: &mut Cx<'s>, args: &Args<'s>, class: Part) -> JsResult<Local<'s>> {
    let parts = Parts::of(cx, args)?;
    match args.get(0).as_array() {
        Some(state) => Ok(parts.object(cx, class, None, state)?.into()),
        None => Err(cx.throw_type_error("ep9_rt: a state is an array")),
    }
}

/// `n.record(...items)`: the array `[...items]`, for the states that the lib makes (13 items at most).
pub(super) fn host_record<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut items = [Local::undefined(); 13];
    let Some(items) = items.get_mut(..args.len()) else {
        return Err(cx.throw_type_error("ep9_rt: n.record has too many items"));
    };
    for (item, v) in items.iter_mut().zip(args.iter()) {
        *item = v;
    }
    Ok(cx.new_record(items).into())
}

/// The Headers of the Response or Request state `s`, with the header list `list`: made at the first
/// read. Both hold one cell `[list, sorted, flags]` from now on, with no way back from the Headers to
/// `s`.
fn new_headers_of<'s>(
    cx: &mut Cx<'s>,
    parts: &Parts<'s>,
    s: Local<'s, JsArray>,
    list: Local<'s>,
    flags: Local<'s>,
) -> JsResult<Local<'s>> {
    let cell = cx.new_record(&[list, Local::null(), flags]);
    let headers = parts.object(cx, Part::Headers, None, cell)?;
    put_slot(cx, s, HLIST, Local::null())?;
    put_slot(cx, s, HBOX, cell)?;
    put_slot(cx, s, HEADERS, headers)?;
    Ok(headers.into())
}

/// `get Response.prototype.headers`.
fn host_response_headers<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = Parts::of(cx, &args)?;
    let s = parts.receiver(cx, Part::Response, this)?;
    let [list, flags, _, headers] = slots(cx, s, HLIST)?;
    if !headers.is_null() {
        return Ok(headers);
    }
    new_headers_of(cx, &parts, s, list, flags)
}

/// `get Request.prototype.headers`. A request of `Ep9.serve` has no list until the first read: a
/// handler that reads no header makes no header string (R40 3.4, F1).
fn host_request_headers<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = Parts::of(cx, &args)?;
    let s = parts.receiver(cx, Part::Request, this)?;
    let [list, flags, _, headers] = slots(cx, s, HLIST)?;
    if !headers.is_null() {
        return Ok(headers);
    }
    let (list, flags) = if list.is_null() {
        let rid = slot(cx, s, RID)?;
        // A header line can have an empty value.
        let list = crate::serve::request_headers(cx, rid)?;
        (list.into(), Local::number(f64::from(FLAG_HAS_EMPTY)))
    } else {
        (list, flags)
    };
    new_headers_of(cx, &parts, s, list, flags)
}

/// The value of `.body` of the state `s`: null, or the handle, made at the first read.
fn body_of<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    class: Part,
    this: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = Parts::of(cx, args)?;
    let s = parts.receiver(cx, class, this)?;
    let [src, used, _, handle] = slots(cx, s, SRC)?;
    if src.is_null() || !handle.is_null() {
        return Ok(handle);
    }
    let hs = cx.new_record(&[src, used, used]);
    let handle = parts.object(cx, Part::Handle, None, hs)?;
    put_slot(cx, s, HS, hs)?;
    put_slot(cx, s, HANDLE, handle)?;
    Ok(handle.into())
}

/// `get Response.prototype.body`.
fn host_response_body<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    body_of(cx, &args, Part::Response, this)
}

/// `get Request.prototype.body`.
fn host_request_body<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    body_of(cx, &args, Part::Request, this)
}

/// `n.fetchClasses([headers, handle, response, request, headersSteps, responseSteps,
/// throwIllegalInvocation])`: the first 4 are an instance of each class.
pub(super) fn host_fetch_classes<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let given: [Local<'s>; 7] = slots(cx, args.get(0), 0)?;
    let mut all = [Local::undefined(); PARTS];
    let mut put = |part: Part, v: Local<'s>| {
        if let Some(slot) = all.get_mut(part as usize) {
            *slot = v;
        }
    };
    let classes = [
        (Part::Headers, Part::HeadersProto, Part::HeadersLike),
        (Part::Handle, Part::HandleProto, Part::HandleLike),
        (Part::Response, Part::ResponseProto, Part::ResponseLike),
        (Part::Request, Part::RequestProto, Part::RequestLike),
    ];
    for ((name, proto, like), object) in classes.into_iter().zip(given) {
        let Some(object) = object.as_object() else {
            return Err(cx.throw_type_error("ep9_rt: n.fetchClasses needs objects"));
        };
        let Some(key) = cx.private_name(object) else {
            return Err(cx.throw_type_error("ep9_rt: n.fetchClasses needs a private name"));
        };
        let Some(of) = cx.get_prototype_of(object)?.as_object() else {
            return Err(cx.throw_type_error("ep9_rt: n.fetchClasses needs a prototype"));
        };
        put(name, key.value());
        put(proto, of.into());
        // Made here, so it has room for one field.
        put(like, cx.new_private_object(of, key, Local::null()).into());
    }
    let [
        headers,
        _,
        response,
        _,
        headers_steps,
        response_steps,
        bad_this,
    ] = given;
    put(Part::HeadersSteps, headers_steps);
    put(Part::ResponseSteps, response_steps);
    put(Part::BadThis, bad_this);
    let names = Names::make(cx);
    put(Part::Names, names);
    let (name, text) = (cx.key("content-type"), cx.new_string(TEXT_PLAIN)?);
    put(
        Part::TextList,
        cx.new_record(&[name.value(), text.into()]).into(),
    );
    put(Part::EmptyList, cx.new_record(&[]).into());
    put(Part::EmptyText, cx.new_string("")?.into());
    let keys = [
        (Part::KeyHeaders, "headers", Some(Part::GetHeaders)),
        (Part::KeyStatus, "status", Some(Part::GetStatus)),
        (Part::KeyStatusText, "statusText", Some(Part::GetStatusText)),
        (Part::KeyEntries, "entries", None),
    ];
    for (part, text, getter) in keys {
        let key = cx.key(text);
        put(part, key.value());
        let (member, of) = match getter {
            Some(getter) => (getter, response),
            None => (Part::Entries, headers),
        };
        // The lib made these prototypes just now.
        let proto = match of.as_object() {
            Some(o) => cx.get_prototype_of(o)?.as_object(),
            None => None,
        };
        let own = match proto {
            Some(proto) => cx.get_own_property(proto, key)?,
            None => None,
        };
        let own = own.and_then(|own| own.get.or(own.value));
        put(member, own.unwrap_or(Local::undefined()));
    }
    let env = cx.new_record(&all);
    let parts = Parts(env);
    let out = cx.new_object();
    let classes: [(&str, HostFn, Part); 2] = [
        ("Headers", host_headers, Part::HeadersProto),
        ("Response", host_response, Part::ResponseProto),
    ];
    for (name, f, proto) in classes {
        let Some(proto) = parts.get(cx, proto).as_object() else {
            return Err(cx.throw_type_error("ep9_rt: broken fetch classes"));
        };
        let class = cx.new_builtin_constructor(f, name, 0, env, proto);
        let link = PropertyDescriptor::data(class.into(), true, false, true);
        cx.define_property_or_throw(proto, "constructor", link)?;
        cx.create_data_property_or_throw(out, name, class)?;
    }
    // The members of the lib with these names are a place in the order of the keys.
    let getters: [(Part, &str, &str, HostFn); 4] = [
        (
            Part::ResponseProto,
            "headers",
            "get headers",
            host_response_headers,
        ),
        (Part::ResponseProto, "body", "get body", host_response_body),
        (
            Part::RequestProto,
            "headers",
            "get headers",
            host_request_headers,
        ),
        (Part::RequestProto, "body", "get body", host_request_body),
    ];
    for (proto, key, name, f) in getters {
        let getter = cx.new_builtin_closure(f, name, 0, env);
        if (proto as u64, key) == (Part::ResponseProto as u64, "headers") {
            put_slot(cx, env, Part::GetHeaders as u64, getter)?;
        }
        if let Some(proto) = parts.get(cx, proto).as_object() {
            let get = PropertyDescriptor {
                get: Some(getter.into()),
                ..PropertyDescriptor::default()
            };
            cx.define_property_or_throw(proto, key, get)?;
        }
    }
    let makers: [(&str, u32, HostFn); 3] = [
        ("serveRequest", 4, host_serve_request),
        ("newResponse", 1, host_new_response),
        ("newRequest", 1, host_new_request),
    ];
    for (name, length, f) in makers {
        let f = cx.new_builtin_closure(f, name, length, env);
        cx.create_data_property_or_throw(out, name, f)?;
    }
    Ok(out.into())
}

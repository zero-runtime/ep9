//! `class EventEmitter` of `lib/events.js`: the constructor, `init` and the members of the prototype.
//! Each function has the steps of node's function of the same name, in node's order. A member that node
//! calls by its public name (`this.on`, `this.emit`, `target.removeListener`, `EventEmitter.init`) is read
//! at that step; when it is still the function of this file, its steps run here with no call.

use ep9_vm::{
    Args, Cx, Fields, HostDataForm, HostFn, HostForm, HostTableFn, IntrinsicId, JsArray, JsKey,
    JsObject, JsResult, Local, OwnKind, Puts, ReadSite, Rest,
};

use super::data::{Data, Item};
use super::errors;
use super::statics::array_of;

/// The reads that each constructor call and each `emit` makes from one object, or from objects of one shape: the numbers
/// 0 to 5 of the read sites of `ep9_vm` are of this module.
static INIT: ReadSite = ReadSite::new(0, "init");
static CALL: ReadSite = ReadSite::new(1, "call");
static PROTOTYPE: ReadSite = ReadSite::new(2, "prototype");
static CAPTURE_REJECTIONS: ReadSite = ReadSite::new(3, "captureRejections");
static APPLY: ReadSite = ReadSite::new(4, "apply");
static EVENTS: ReadSite = ReadSite::new(5, "_events");
static LISTENER: ReadSite = ReadSite::new(22, "listener");

// ---- small steps ---------------------------------------------------------------------------------------

/// `v[name]`: one copy of these steps for all places that no program runs often.
#[inline(never)]
pub(super) fn read<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &'static str) -> JsResult<Local<'s>> {
    cx.get_v(v, name)
}

/// `f(...args)`, as [`read`].
#[inline(never)]
pub(super) fn call<'s>(cx: &mut Cx<'s>, f: Local<'s>, args: &[Local<'s>]) -> JsResult<Local<'s>> {
    cx.call(f, Local::undefined(), args)
}

/// A function of the module with the state `data`, as [`read`].
#[inline(never)]
pub(super) fn closure<'s>(
    cx: &mut Cx<'s>,
    f: HostFn,
    (name, length): (&'static str, u32),
    data: Local<'s>,
) -> Local<'s> {
    cx.new_builtin_closure(f, name, length, data).into()
}

/// The same for a function that node writes as `function name() {}` and gives to a program: it has a `prototype`, and
/// `new` runs it. `table` has it alone, with the key `f`.
#[inline(never)]
pub(super) fn old_closure<'s>(
    cx: &mut Cx<'s>,
    table: HostTableFn,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s>> {
    let one = cx.new_object();
    cx.define_host_members(one, table, data)?;
    cx.get(one, "f")
}

/// `this[field]` for one of the 5 fields of an emitter.
#[inline(never)]
pub(super) fn field<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    f: Item,
) -> JsResult<Local<'s>> {
    let key = d.key_here(cx, f)?;
    cx.read_prop_here(this, key)
}

/// `this[field] = v`.
#[inline(never)]
pub(super) fn set_field<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    f: Item,
    v: Local<'s>,
) -> JsResult<()> {
    let key = d.key_here(cx, f)?;
    cx.write_prop(this, key, v)
}

/// An emitter in the steps of one function. While its first properties are the 5 fields of
/// [`Item::Like`], as `init` makes them, a field is one load or store behind one test of the shape; else, and
/// after JS changed the shape, it is a `[[Get]]` or a `[[Set]]`.
#[derive(Clone, Copy)]
pub(super) struct Emitter<'s> {
    this: Local<'s>,
    fields: Option<Fields<'s>>,
}

impl<'s> Emitter<'s> {
    #[inline]
    pub(super) fn new(cx: &Cx<'s>, d: Data<'s>, this: Local<'s>) -> Emitter<'s> {
        let like = d.item(cx, Item::Like).as_object();
        let fields = like.and_then(|like| cx.fields_like(this, like));
        Emitter { this, fields }
    }

    #[inline(always)]
    pub(super) fn get(self, cx: &mut Cx<'s>, d: Data<'s>, f: Item) -> JsResult<Local<'s>> {
        if let Some(fields) = &self.fields
            && let Some(v) = cx.field(fields, f as usize)
        {
            return Ok(v);
        }
        field(cx, d, self.this, f)
    }

    #[inline(always)]
    fn set(self, cx: &mut Cx<'s>, d: Data<'s>, f: Item, v: Local<'s>) -> JsResult<()> {
        if let Some(fields) = &self.fields
            && cx.set_field(fields, f as usize, v)
        {
            return Ok(());
        }
        set_field(cx, d, self.this, f, v)
    }
}

/// `n + by` for a counter that a program can write.
#[inline]
fn add<'s>(cx: &mut Cx<'s>, n: Local<'s>, by: i32) -> JsResult<Local<'s>> {
    match n.as_int32().and_then(|n| n.checked_add(by)) {
        Some(sum) => Ok(Local::int32(sum)),
        None => add_any(cx, n, by),
    }
}

/// The number that `v < n` and `n < v` for a number `n` of listeners compare: ToNumeric, and the nearest number for
/// a BigInt (every whole number up to 2^53 has one of its own).
#[inline]
pub(super) fn to_compare<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    match v.as_number() {
        Some(n) => Ok(n),
        None => to_compare_any(cx, v),
    }
}

/// [`to_compare`] for a value that is no number: a program wrote it.
#[cold]
#[inline(never)]
fn to_compare_any<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    let n = cx.to_numeric(v)?;
    if let Some(n) = n.as_number() {
        return Ok(n);
    }
    Ok(cx.bigint_to_number(n))
}

/// `n - 1`: as [`add`], but a BigInt is an error (`n -= 1` has a number in it, `--n` has none).
#[inline]
fn one_less<'s>(cx: &mut Cx<'s>, n: Local<'s>) -> JsResult<Local<'s>> {
    if n.as_int32().is_none() {
        let numeric = cx.to_numeric(n)?;
        if cx.is_bigint(numeric) {
            let text = "Cannot mix BigInt and other types, use explicit conversions";
            return Err(cx.throw_type_error(text));
        }
        return add(cx, numeric, -1);
    }
    add(cx, n, -1)
}

/// [`add`] for a counter that is no small whole number: a program wrote it.
#[cold]
#[inline(never)]
fn add_any<'s>(cx: &mut Cx<'s>, n: Local<'s>, by: i32) -> JsResult<Local<'s>> {
    let n = cx.to_numeric(n)?;
    if let Some(n) = n.as_number() {
        return Ok(Local::number(n + f64::from(by)));
    }
    let small = cx.bigint_to_i128(n);
    if let Some(sum) = small.and_then(|n| n.checked_add(i128::from(by))) {
        return cx.bigint_from_i128(sum);
    }
    let text = cx.bigint_to_string(n, 10)?;
    let text = cx.to_rust_string(text)?;
    let sum = cx.new_string(&next_decimal(&text, by > 0))?;
    cx.to_bigint(sum)
}

/// The decimal number `text` (not 0) and 1 more (`up`) or 1 less.
#[cold]
fn next_decimal(text: &str, up: bool) -> String {
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", text),
    };
    // 9 and a carry is 0, 0 and a borrow is 9
    let grows = up == sign.is_empty();
    let (last, wrapped) = if grows { ('9', '0') } else { ('0', '9') };
    let head = digits.trim_end_matches(last);
    let mut out = String::from(sign);
    let mut rest = head.chars();
    match rest.next_back().and_then(|c| c.to_digit(10)) {
        Some(d) => {
            out.push_str(rest.as_str());
            let d = if grows { d + 1 } else { d - 1 };
            out.extend(char::from_digit(d, 10));
        }
        None => out.push('1'),
    }
    out.extend(core::iter::repeat_n(wrapped, digits.len() - head.len()));
    out
}

/// ToBoolean of a flag.
#[inline(always)]
fn is_true<'s>(cx: &Cx<'s>, v: Local<'s>) -> bool {
    v.as_bool().unwrap_or_else(|| cx.to_boolean(v))
}

/// `{ __proto__: null }`.
#[inline(never)]
fn no_events<'s>(cx: &mut Cx<'s>) -> Local<'s> {
    cx.new_instance(Local::null()).into()
}

/// The name of an event, as a key of `_events`. ToPropertyKey of an object runs code, so it comes at each
/// use, as in JS; any other value gives its key once.
#[derive(Clone, Copy)]
pub(super) struct Name<'s> {
    pub(super) value: Local<'s>,
    key: Option<Local<'s, JsKey>>,
}

impl<'s> Name<'s> {
    #[inline(always)]
    pub(super) fn new(cx: &mut Cx<'s>, value: Local<'s>) -> JsResult<Name<'s>> {
        let key = match cx.as_key(value) {
            Some(key) => Some(key),
            None if value.is_object() => None,
            None => Some(cx.to_property_key(value)?),
        };
        Ok(Name { value, key })
    }

    #[inline(always)]
    fn key(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsKey>> {
        match self.key {
            Some(key) => Ok(key),
            None => cx.to_property_key(self.value),
        }
    }

    #[inline(always)]
    fn is(self, cx: &Cx<'s>, d: Data<'s>, text: Item) -> bool {
        self.key
            .is_some_and(|key| key.is_same_bits(&d.item(cx, text)))
    }
}

/// `events[name]`.
#[inline(never)]
fn listed<'s>(cx: &mut Cx<'s>, events: Local<'s>, name: Name<'s>) -> JsResult<Local<'s>> {
    let key = name.key(cx)?;
    cx.read_prop_here(events, key)
}

/// `events[name] = v`.
#[inline(never)]
fn list<'s>(cx: &mut Cx<'s>, events: Local<'s>, name: Name<'s>, v: Local<'s>) -> JsResult<()> {
    let key = name.key(cx)?;
    cx.write_prop(events, key, v)
}

/// `delete events[name]`.
fn unlist<'s>(cx: &mut Cx<'s>, events: Local<'s>, name: Name<'s>) -> JsResult<()> {
    let o = cx.to_object(events)?;
    let key = name.key(cx)?;
    cx.delete_property_or_throw(o, key)
}

/// `a === b`. (Two values with the same bits can be the same NaN.)
#[inline(always)]
fn is_same<'s>(cx: &Cx<'s>, a: Local<'s>, b: Local<'s>) -> bool {
    match a.is_object() || b.is_object() {
        true => a.is_same_bits(&b),
        false => cx.is_strictly_equal(a, b),
    }
}

/// `f.listener`: a list has listeners of some shapes in turn, so their places are kept, not only the last one.
#[inline(never)]
fn listener_of<'s>(cx: &mut Cx<'s>, d: Data<'s>, f: Local<'s>) -> JsResult<Local<'s>> {
    let key = d.key_here(cx, Item::KeyListener)?;
    match cx.kept_prop(f, key) {
        Some(inner) => Ok(inner),
        None => cx.read_prop(f, key),
    }
}

/// `o[key]` for a method of a class above `o`.
#[inline(never)]
fn method<'s>(cx: &mut Cx<'s>, o: Local<'s>, key: Local<'s, JsKey>) -> JsResult<Local<'s>> {
    match cx.kept_prop(o, key) {
        Some(f) => Ok(f),
        None => cx.read_prop(o, key),
    }
}

/// `this[key](...args)`, where `what` is the text of the callee.
pub(super) fn invoke<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    key: Local<'s, JsKey>,
    what: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = method(cx, this, key)?;
    call_member(cx, f, this, what, args)
}

fn call_member<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    this: Local<'s>,
    what: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    if !f.is_callable() {
        return Err(cx.throw_type_error(&format!("{what} is not a function")));
    }
    cx.call(f, this, args)
}

/// node's `checkListener`.
#[inline]
fn check_listener<'s>(cx: &mut Cx<'s>, listener: Local<'s>) -> JsResult<()> {
    if listener.is_callable() {
        return Ok(());
    }
    Err(errors::arg_type(cx, "listener", &["function"], listener))
}

// ---- functions of the old kind -------------------------------------------------------------------------

/// The object that `new f(...)` of a member has as `this`.
#[cold]
#[inline(never)]
pub(super) fn new_this<'s>(
    cx: &mut Cx<'s>,
    new_target: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let this = cx.ordinary_create_from_constructor(new_target, IntrinsicId::ObjectPrototype)?;
    Ok(this.into())
}

/// Host functions with the steps of a body. node writes them as `function name() {}`: each has a
/// `prototype` and a `[[Construct]]`, whose result is `this` if the body gives no object.
macro_rules! members {
    ($($(#[$doc:meta])* $name:ident = $body:path;)*) => {$(
        $(#[$doc])*
        pub(super) fn $name<'s>(
            cx: &mut Cx<'s>,
            this: Local<'s>,
            args: Args<'s>,
            new_target: Local<'s>,
        ) -> JsResult<Local<'s>> {
            let d = Data::of(cx, &args)?;
            let new_target = new_target.as_object();
            let this = match new_target {
                None => this,
                Some(new_target) => new_this(cx, new_target)?,
            };
            let r = $body(cx, d, this, args)?;
            Ok(if new_target.is_some() && !r.is_object() { this } else { r })
        }
    )*};
}

/// The same for members that few programs call often: one copy of the steps around the body.
macro_rules! cold_members {
    ($($(#[$doc:meta])* $name:ident = $body:path;)*) => {$(
        $(#[$doc])*
        pub(super) fn $name<'s>(
            cx: &mut Cx<'s>,
            this: Local<'s>,
            args: Args<'s>,
            new_target: Local<'s>,
        ) -> JsResult<Local<'s>> {
            $crate::node::events::emitter::run(cx, this, args, new_target, $body)
        }
    )*};
}
pub(super) use cold_members;

/// The steps of a member with the body `body`.
#[inline(never)]
pub(super) fn run<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
    body: fn(&mut Cx<'s>, Data<'s>, Local<'s>, Args<'s>) -> JsResult<Local<'s>>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let new_target = new_target.as_object();
    let this = match new_target {
        None => this,
        Some(new_target) => new_this(cx, new_target)?,
    };
    let r = body(cx, d, this, args)?;
    Ok(match new_target.is_some() && !r.is_object() {
        true => this,
        false => r,
    })
}

members! {
    /// `EventEmitter.init(opts)`.
    init = init_body;
    emit = emit_body;
    /// `addListener` and `on`.
    add_listener = add_listener_body;
    once = once_body;
    /// `removeListener` and `off`.
    remove_listener = remove_listener_body;
}

cold_members! {
    set_max_listeners = set_max_listeners_body;
    get_max_listeners = get_max_listeners_body;
    prepend_listener = prepend_listener_body;
    prepend_once_listener = prepend_once_listener_body;
    remove_all_listeners = remove_all_listeners_body;
    listeners = listeners_body;
    raw_listeners = raw_listeners_body;
    listener_count = listener_count_body;
    event_names = event_names_body;
}

// ---- the constructor -----------------------------------------------------------------------------------

/// `function EventEmitter(opts) { EventEmitter.init.call(this, opts); }`, as `new`, `super()` and
/// `EventEmitter.call(this, opts)`.
pub(super) fn event_emitter<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let opts = args.get(0);
    let Some(new_target) = new_target.as_object() else {
        call_init(cx, d, (this, false), opts, None)?;
        return Ok(Local::undefined());
    };
    let class = d.item(cx, Item::Class);
    // GetPrototypeFromConstructor: `prototype` of a class is a constant, the one of `EventEmitter` is not
    let mut own = new_target.value().is_same_bits(&class);
    let constant = match own {
        true => None,
        false => cx.constant_prototype(new_target),
    };
    let proto = match constant {
        Some(proto) => proto.into(),
        None => {
            let proto = match cx.read_site(&PROTOTYPE, new_target.into()) {
                Some(proto) => proto,
                None => {
                    let key = d.key(cx, Item::KeyPrototype)?;
                    cx.read_prop(new_target.into(), key)?
                }
            };
            match proto.is_object() {
                true => proto,
                false => {
                    // (`EventEmitter.prototype` is no object: `init` reads it once more)
                    own = false;
                    cx.try_function_realm_intrinsic(new_target, IntrinsicId::ObjectPrototype)?
                }
            }
        }
    };
    let this = cx.new_instance(proto).into();
    call_init(cx, d, (this, true), opts, own.then_some(proto))?;
    Ok(this)
}

/// `EventEmitter.init.call(this, opts)`. `is_new`: the constructor just made `this`, so it has no property. `proto`:
/// `EventEmitter.prototype`, if it was just read.
#[inline]
fn call_init<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    (this, is_new): (Local<'s>, bool),
    opts: Local<'s>,
    proto: Option<Local<'s>>,
) -> JsResult<()> {
    let class = d.item(cx, Item::Class);
    // (a getter `init` can change the prototype)
    let (f, proto) = match cx.read_site(&INIT, class) {
        Some(f) => (f, proto),
        None => {
            let key = d.key(cx, Item::KeyInit)?;
            (cx.read_prop(class, key)?, None)
        }
    };
    if cx.runs_host(f, init)
        && let Some(call) = cx.read_site(&CALL, f)
        && cx.is_intrinsic(call, IntrinsicId::FunctionPrototypeCall)
    {
        return init_steps(cx, d, (this, is_new), opts, proto);
    }
    // a program's own function, or its own `call`
    let key = d.key(cx, Item::KeyCall)?;
    invoke(cx, f, key, "EventEmitter.init.call", &[this, opts]).map(|_| ())
}

fn init_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    init_steps(cx, d, (this, false), args.get(0), None)?;
    Ok(Local::undefined())
}

/// What the options say of `captureRejections`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Capture {
    /// No true value: that of the prototype.
    Above,
    /// `true`.
    On,
    /// JS has to tell, or it is an error.
    Unknown,
}

/// `opts?.captureRejections`, if it is known with no code run.
#[inline(always)]
fn capture_of<'s>(cx: &mut Cx<'s>, opts: Local<'s>) -> Capture {
    if opts.is_undefined_or_null() {
        return Capture::Above;
    }
    match cx.read_site(&CAPTURE_REJECTIONS, opts) {
        Some(on) if on.as_bool() == Some(true) => Capture::On,
        Some(on) if !cx.to_boolean(on) => Capture::Above,
        _ => Capture::Unknown,
    }
}

/// Returns `(kShapeMode, kCapture)` symbols from `EventEmitter`'s closure record for `node:stream`
/// instance templates (once per realm).
#[cold]
pub(in crate::node) fn stream_symbols<'s>(
    cx: &Cx<'s>,
    ee_class: Local<'s>,
) -> Option<(Local<'s, JsKey>, Local<'s, JsKey>)> {
    let ee_fn = ee_class.as_function()?;
    let d = Data::try_from(cx.closure_data(ee_fn))?;
    Some((
        cx.as_key(d.item(cx, Item::ShapeMode))?,
        cx.as_key(d.item(cx, Item::Capture))?,
    ))
}

/// Verifies `EventEmitter.init` and `Function.prototype.call` are untouched and returns the
/// `[kCapture]` value for a fresh stream instance, or `None` if JS steps must run instead.
#[inline]
pub(in crate::node) fn fast_stream_init_capture<'s>(
    cx: &mut Cx<'s>,
    ee_class: Local<'s>,
    capture_on: bool,
) -> Option<Local<'s>> {
    let ee_fn = ee_class.as_function()?;
    let d = Data::try_from(cx.closure_data(ee_fn))?;
    let f = cx.read_site(&INIT, ee_class)?;
    if !cx.runs_host(f, init) {
        return None;
    }
    let call = cx.read_site(&CALL, f)?;
    if !cx.is_intrinsic(call, IntrinsicId::FunctionPrototypeCall) {
        return None;
    }
    if capture_on {
        return Some(Local::boolean(true));
    }
    let proto = cx.read_site(&PROTOTYPE, ee_class)?;
    let key = cx.as_key(d.item(cx, Item::Capture))?;
    cx.kept_prop(proto, key)
}

/// Whether `f` is the `on` of node.
pub(in crate::node) fn is_first_on(cx: &Cx<'_>, f: Local<'_>) -> bool {
    cx.runs_host(f, add_listener)
}

/// Direct `EventEmitter.prototype.on(ty, listener)` for plain stream instances when `ee_on` is
/// unmodified [`add_listener`] and `target._events` has no `'newListener'` listener.
/// Returns `Ok(true)` if inserted without JS dispatch, or `Ok(false)` to fall back to JS.
#[inline(never)]
pub(in crate::node) fn direct_add_listener_if_quiet<'s>(
    cx: &mut Cx<'s>,
    ee_on: Local<'s>,
    target: Local<'s>,
    ty: Local<'s>,
    listener: Local<'s>,
) -> JsResult<bool> {
    if !cx.runs_host(ee_on, add_listener) {
        return Ok(false);
    }
    let Some(d) = Data::try_from(cx.closure_data(ee_on)) else {
        return Ok(false);
    };
    let ev_key = d.key_here(cx, Item::Events)?;
    let Some(events) = cx.stored_prop(target, ev_key) else {
        return Ok(false);
    };
    if !events.is_undefined() {
        let Some(ev_obj) = events.as_object() else {
            return Ok(false);
        };
        let nl_key = d.key_here(cx, Item::KeyNewListener)?;
        if !cx.reads_undefined(ev_obj, nl_key) {
            return Ok(false);
        }
    }
    add_steps(cx, d, target, ty, listener, false)?;
    Ok(true)
}

/// Direct `EventEmitter.prototype.removeListener(ty, listener)` for plain stream instances when
/// `ee_rm` is unmodified [`remove_listener`] and `target._events` has no `'removeListener'`
/// listener. Returns `Ok(true)` if removed (or absent) without JS dispatch, or `Ok(false)` to
/// fall back to JS.
#[inline(never)]
pub(in crate::node) fn direct_remove_listener_if_quiet<'s>(
    cx: &mut Cx<'s>,
    ee_rm: Local<'s>,
    target: Local<'s>,
    ty: Local<'s>,
    listener: Local<'s>,
) -> JsResult<bool> {
    if !cx.runs_host(ee_rm, remove_listener) {
        return Ok(false);
    }
    let Some(d) = Data::try_from(cx.closure_data(ee_rm)) else {
        return Ok(false);
    };
    let ev_key = d.key_here(cx, Item::Events)?;
    let Some(events) = cx.stored_prop(target, ev_key) else {
        return Ok(false);
    };
    if !events.is_undefined() {
        let Some(ev_obj) = events.as_object() else {
            return Ok(false);
        };
        let rm_key = d.key_here(cx, Item::KeyRemoveListener)?;
        if !cx.reads_undefined(ev_obj, rm_key) {
            return Ok(false);
        }
    }
    remove_steps(cx, d, target, ty, listener)?;
    Ok(true)
}

/// The steps of `init` for a new object, if none of them runs JS: the fields go in at once. False: nothing is done.
fn init_fields<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    (this, is_new): (Local<'s>, bool),
    capture: Capture,
    proto: Option<Local<'s>>,
) -> JsResult<bool> {
    let key = d.key(cx, Item::Events)?;
    if !is_new && let Some(events) = cx.own_prop(this, key) {
        return init_rest(cx, d, this, events, capture);
    }
    let like = d.object(cx, Item::Like)?;
    let Some(puts) = cx.plan_puts(this, like, 0) else {
        return match cx.stored_prop(this, key) {
            Some(events) => init_rest(cx, d, this, events, capture),
            None => Ok(false),
        };
    };
    let none_above = cx
        .above(&puts, Item::Events as usize)
        .is_some_and(|v| v.is_undefined());
    if !none_above || !has_no_max(cx, &puts, Item::MaxListeners as usize) {
        return Ok(false);
    }
    let capture = match capture {
        Capture::On => Some(Local::boolean(true)),
        _ => capture_above(cx, d, &puts, Item::Capture as usize, proto)?,
    };
    let Some(capture) = capture else {
        return Ok(false);
    };
    let values = [
        no_events(cx),
        Local::int32(0),
        Local::boolean(false),
        Local::undefined(),
        capture,
    ];
    Ok(cx.run_puts(&puts, &values))
}

/// [`init_fields`] for an object that has its own `_events` (a stream makes them first), which are `events`: the 3
/// other fields.
#[inline(never)]
fn init_rest<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    events: Local<'s>,
    capture: Capture,
) -> JsResult<bool> {
    let like = d.object(cx, Item::LikeRest)?;
    let Some(puts) = cx.plan_puts(this, like, 1) else {
        return Ok(false);
    };
    let Some(above) = cx.above(&puts, 0) else {
        return Ok(false);
    };
    if !events.is_object() || above.is_same_bits(&events) || !has_no_max(cx, &puts, 2) {
        return Ok(false);
    }
    let capture = match capture {
        Capture::On => Some(Local::boolean(true)),
        _ => capture_above(cx, d, &puts, 3, None)?,
    };
    let Some(capture) = capture else {
        return Ok(false);
    };
    let values = [Local::boolean(true), Local::undefined(), capture];
    Ok(cx.run_puts(&puts, &values))
}

/// True if key `i`, `_maxListeners`, has no true value above: `this._maxListeners ||= undefined` is a put.
#[inline(always)]
fn has_no_max<'s>(cx: &mut Cx<'s>, puts: &Puts<'s>, i: usize) -> bool {
    cx.above(puts, i)
        .is_some_and(|max| max.is_undefined() || !cx.to_boolean(max))
}

/// `EventEmitter.prototype[kCapture]`, key `i` of `puts`; `None` if JS has to tell.
#[inline]
fn capture_above<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    puts: &Puts<'s>,
    i: usize,
    proto: Option<Local<'s>>,
) -> JsResult<Option<Local<'s>>> {
    let proto = match proto {
        Some(proto) => Some(proto),
        None => {
            let class = d.item(cx, Item::Class);
            cx.read_site(&PROTOTYPE, class)
        }
    };
    let Some(proto) = proto else {
        return Ok(None);
    };
    if puts
        .holder()
        .is_some_and(|h| proto.is_same_bits(&h.value()))
    {
        return Ok(cx.above(puts, i));
    }
    let key = d.key(cx, Item::Capture)?;
    Ok(cx.stored_prop(proto, key))
}

/// node's `EventEmitter.init`.
fn init_steps<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    (this, is_new): (Local<'s>, bool),
    opts: Local<'s>,
    proto: Option<Local<'s>>,
) -> JsResult<()> {
    let capture = capture_of(cx, opts);
    if capture != Capture::Unknown && init_fields(cx, d, (this, is_new), capture, proto)? {
        return Ok(());
    }
    let key = d.key(cx, Item::Events)?;
    let mut shared = cx.read_prop(this, key)?.is_undefined();
    if !shared {
        let events = cx.read_prop(this, key)?;
        let o = cx.to_object(this)?;
        let proto = cx.get_prototype_of(o)?;
        let above = cx.read_prop(proto, key)?;
        shared = cx.is_strictly_equal(events, above);
    }
    if shared {
        let events = no_events(cx);
        cx.write_prop(this, key, events)?;
        let key = d.key(cx, Item::Count)?;
        cx.write_prop(this, key, Local::int32(0))?;
    }
    let key = d.key(cx, Item::ShapeMode)?;
    cx.write_prop(this, key, Local::boolean(!shared))?;
    let key = d.key(cx, Item::MaxListeners)?;
    let max = cx.read_prop(this, key)?;
    if !cx.to_boolean(max) {
        cx.write_prop(this, key, Local::undefined())?;
    }
    let capture = match opts.is_undefined_or_null() {
        true => None,
        false => errors::capture_option(cx, d, opts)?,
    };
    let capture = match capture {
        Some(capture) => capture,
        None => super::default_capture(cx, d)?,
    };
    let key = d.key(cx, Item::Capture)?;
    cx.write_prop(this, key, capture)
}

// ---- the largest count of listeners ----------------------------------------------------------------------

/// node's `_getMaxListeners`.
#[inline(never)]
pub(super) fn max_of<'s>(cx: &mut Cx<'s>, d: Data<'s>, that: Local<'s>) -> JsResult<Local<'s>> {
    if field(cx, d, that, Item::MaxListeners)?.is_undefined() {
        // (`EventEmitter.defaultMaxListeners` is an accessor that nobody can replace)
        return Ok(d.item(cx, Item::DefaultMax));
    }
    field(cx, d, that, Item::MaxListeners)
}

fn set_max_listeners_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = args.get(0);
    errors::check_count(cx, d, n, "setMaxListeners")?;
    set_field(cx, d, this, Item::MaxListeners, n)?;
    Ok(this)
}

fn get_max_listeners_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    max_of(cx, d, this)
}

// ---- emit ------------------------------------------------------------------------------------------------

/// `ReflectApply(f, this, args)`; a wrapper of `once` runs its steps here.
#[inline(never)]
fn call_listener<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    this: Local<'s>,
    args: Rest<'s>,
) -> JsResult<Local<'s>> {
    if cx.runs_host(f, once_wrapper) {
        return once_steps(cx, f, args);
    }
    if !f.is_callable() {
        return Err(errors::not_applicable(cx, f));
    }
    cx.call_args(f, this, args)
}

/// `f.apply(this, args)` where `apply` is not known to be the one of the realm.
#[cold]
#[inline(never)]
fn call_apply<'s>(
    cx: &mut Cx<'s>,
    key: Local<'s, JsKey>,
    f: Local<'s>,
    this: Local<'s>,
    args: Rest<'s>,
) -> JsResult<Local<'s>> {
    let list = cx.new_array();
    for (i, v) in (0..).zip(args.iter()) {
        cx.create_data_property_index_or_throw(list, i, v)?;
    }
    invoke(cx, f, key, "handler.apply", &[this, list.into()])
}

/// `emit(type, ...args)`.
fn emit_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let name = Name::new(cx, args.get(0))?;
    let rest = args.rest(1);
    let events = field(cx, d, this, Item::Events)?;
    if name.is(cx, d, Item::KeyError) {
        error_steps(cx, d, this, events, rest)?;
    } else if events.is_undefined() {
        return Ok(Local::boolean(false));
    }
    let handler = listed(cx, events, name)?;
    if handler.is_undefined() {
        return Ok(Local::boolean(false));
    }
    if handler.is_callable() {
        // node writes `handler.apply(this, args)` here, and `ReflectApply` for a list
        let result = match cx.read_site(&APPLY, handler) {
            Some(f) if cx.is_intrinsic(f, IntrinsicId::FunctionPrototypeApply) => {
                call_listener(cx, handler, this, rest)?
            }
            _ => {
                let key = d.key(cx, Item::KeyApply)?;
                call_apply(cx, key, handler, this, rest)?
            }
        };
        if !result.is_undefined_or_null() {
            catch(cx, d, this, result, name.value, rest)?;
        }
    } else {
        emit_list(cx, d, this, handler, name.value, rest)?;
    }
    Ok(Local::boolean(true))
}

/// The steps of `emit('error', ...)` before the listeners; it throws when there is none.
#[cold]
#[inline(never)]
fn error_steps<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    events: Local<'s>,
    args: Rest<'s>,
) -> JsResult<()> {
    if !events.is_undefined() {
        let monitor = d.key(cx, Item::ErrorMonitor)?;
        if !cx.read_prop(events, monitor)?.is_undefined() {
            let key = d.key(cx, Item::KeyEmit)?;
            let f = cx.read_prop(this, key)?;
            let mut list = cx.args_builder();
            list.push(cx, monitor.value())?;
            // `...args`: a program can replace the iterator of the Array that node has there
            if cx.array_steps_are_known() {
                for v in args.iter() {
                    list.push(cx, v)?;
                }
            } else if let Some(args) = array_of(cx, args)?.as_array() {
                each(cx, args, |cx, v| list.push(cx, v))?;
            }
            if !f.is_callable() {
                return Err(cx.throw_type_error("this.emit is not a function"));
            }
            cx.call_built(f, this, list)?;
        }
        let key = d.key(cx, Item::KeyError)?;
        if !cx.read_prop(events, key)?.is_undefined() {
            return Ok(());
        }
    }
    Err(errors::unhandled(cx, d, args.get(0)))
}

/// The listeners of the list `handler`, one after the other. `on` and `removeListener` make a new list
/// while the count `[kEmitting]` of this one is above 0.
fn emit_list<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    handler: Local<'s>,
    ty: Local<'s>,
    args: Rest<'s>,
) -> JsResult<()> {
    count_emitting(cx, d, handler, 1)?;
    let r = call_list(cx, d, this, handler, ty, args);
    // (`finally`: the throw of the steps here replaces the one of a listener)
    match r {
        Ok(()) => count_emitting(cx, d, handler, -1),
        Err(t) => {
            let at = cx.thrown_at();
            let e = cx.catch_exception(t)?;
            count_emitting(cx, d, handler, -1)?;
            Err(cx.throw_again(e, at))
        }
    }
}

/// `handler[kEmitting] += by`.
#[inline(never)]
fn count_emitting<'s>(cx: &mut Cx<'s>, d: Data<'s>, handler: Local<'s>, by: i32) -> JsResult<()> {
    let key = d.key(cx, Item::Emitting)?;
    let n = cx.read_prop(handler, key)?;
    let n = add(cx, n, by)?;
    cx.write_prop(handler, key, n)
}

fn call_list<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    handler: Local<'s>,
    ty: Local<'s>,
    args: Rest<'s>,
) -> JsResult<()> {
    let mut i = 0;
    while i < length_of(cx, handler)? {
        cx.poll_interrupt()?;
        let f = element_of(cx, handler, i)?;
        let result = call_listener(cx, f, this, args)?;
        if !result.is_undefined_or_null() {
            catch(cx, d, this, result, ty, args)?;
        }
        i += 1;
    }
    Ok(())
}

/// `list.length`, for an index below it. A program can put a list with no end in sight into `_events`, so each loop over
/// one asks for an interrupt at each step: a worker ends in the middle of it.
#[inline(never)]
fn length_of<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<u64> {
    match cx.array_length(list) {
        Some(n) => Ok(n),
        // (`i < n` for whole numbers `i`: up to the next whole number)
        None => Ok(any_length(cx, list)?.ceil() as u64),
    }
}

/// `list.length`, for a list that is no Array, as the number that `<` compares.
#[cold]
#[inline(never)]
fn any_length<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<f64> {
    let n = read(cx, list, "length")?;
    to_compare(cx, n)
}

/// An index of a list: an exact `u64` (every real Array has `length <= u32::MAX`), or an IEEE-754 `f64`
/// for a non-Array whose `length` a program wrote (fractional, `>= 2^32`, `1e20`, `Infinity`).
#[derive(Clone, Copy, PartialEq)]
enum ListAt {
    Fast(u64),
    Float(f64),
}

impl ListAt {
    #[inline(always)]
    fn is_zero(self) -> bool {
        match self {
            ListAt::Fast(i) => i == 0,
            ListAt::Float(x) => x == 0.0,
        }
    }
}

/// The state of `for (let i = list.length - 1; i >= 0; i--)`.
enum Down {
    /// Real Array (`length <= u32::MAX`): counts down `n - 1, ..., 0`.
    Fast(u64),
    /// Non-Array: counts down JS `Number` `i, i - 1.0, ...` while `i >= 0.0`.
    Float(f64),
}

impl Down {
    #[inline(always)]
    fn next(&mut self) -> Option<ListAt> {
        match self {
            Down::Fast(n) => {
                if *n == 0 {
                    return None;
                }
                *n -= 1;
                Some(ListAt::Fast(*n))
            }
            Down::Float(i) => {
                if i.is_nan() || *i < 0.0 {
                    return None;
                }
                let cur = *i;
                *i -= 1.0;
                Some(ListAt::Float(cur))
            }
        }
    }
}

/// The start of `for (let i = list.length - 1; i >= 0; i--)`.
fn steps_down<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<Down> {
    match cx.array_length(list) {
        Some(n) => Ok(Down::Fast(n)),
        None => any_steps_down(cx, list),
    }
}

/// [`steps_down`] for a list that is no Array.
#[cold]
#[inline(never)]
fn any_steps_down<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<Down> {
    let n = read(cx, list, "length")?;
    let last = one_less(cx, n)?.as_number().unwrap_or(f64::NAN);
    Ok(Down::Float(last))
}

/// `list[i]`.
#[inline]
fn element_of<'s>(cx: &mut Cx<'s>, list: Local<'s>, i: u64) -> JsResult<Local<'s>> {
    let Some(o) = list.as_object() else {
        let key = cx.to_property_key(Local::number(i as f64))?;
        return cx.read_prop(list, key);
    };
    match cx.dense_element(o, i) {
        Some(f) => Ok(f),
        None => cx.get_index(o, i),
    }
}

/// `list[i]` for an index of [`steps_down`].
#[inline(always)]
fn item_at<'s>(cx: &mut Cx<'s>, list: Local<'s>, at: ListAt) -> JsResult<Local<'s>> {
    match at {
        ListAt::Fast(i) => element_of(cx, list, i),
        ListAt::Float(x) => item_at_f64(cx, list, x),
    }
}

/// `list[x]` for a JS Number index `x`.
#[cold]
#[inline(never)]
fn item_at_f64<'s>(cx: &mut Cx<'s>, list: Local<'s>, x: f64) -> JsResult<Local<'s>> {
    if x >= 0.0 && x.fract() == 0.0 && x <= u32::MAX as f64 {
        return element_of(cx, list, x as u64);
    }
    let key = float_key(cx, x)?;
    cx.read_prop(list, key)
}

/// The property key of a JS Number index.
#[cold]
#[inline(never)]
fn float_key<'s>(cx: &mut Cx<'s>, x: f64) -> JsResult<Local<'s, JsKey>> {
    cx.to_property_key(Local::number(x))
}

/// node's `addCatch` for a result that is not undefined and not null.
#[inline(never)]
fn catch<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    result: Local<'s>,
    ty: Local<'s>,
    args: Rest<'s>,
) -> JsResult<()> {
    let capture = field(cx, d, this, Item::Capture)?;
    if !is_true(cx, capture) {
        return Ok(());
    }
    super::capture::add_catch(cx, d, this, result, ty, args)
}

// ---- on, once --------------------------------------------------------------------------------------------

fn add_listener_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    add_steps(cx, d, this, args.get(0), args.get(1), false)?;
    Ok(this)
}

fn prepend_listener_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    add_steps(cx, d, this, args.get(0), args.get(1), true)?;
    Ok(this)
}

/// node's `_addListener`.
fn add_steps<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    target: Local<'s>,
    ty: Local<'s>,
    listener: Local<'s>,
    prepend: bool,
) -> JsResult<()> {
    check_listener(cx, listener)?;
    let name = Name::new(cx, ty)?;
    let emitter = Emitter::new(cx, d, target);
    let mut events = emitter.get(cx, d, Item::Events)?;
    let mut existing = Local::undefined();
    if events.is_undefined() {
        events = no_events(cx);
        emitter.set(cx, d, Item::Events, events)?;
        emitter.set(cx, d, Item::Count, Local::int32(0))?;
    } else {
        // The event comes before the listener is there: a listener of 'newListener' that adds one does not
        // see itself.
        let key = d.key(cx, Item::KeyNewListener)?;
        if !cx.read_prop(events, key)?.is_undefined() {
            tell(cx, d, target, key, ty, listener)?;
            events = emitter.get(cx, d, Item::Events)?;
        }
        existing = listed(cx, events, name)?;
    }
    if existing.is_undefined() {
        list(cx, events, name, listener)?;
        let n = emitter.get(cx, d, Item::Count)?;
        let n = add(cx, n, 1)?;
        return emitter.set(cx, d, Item::Count, n);
    }
    add_to_list(cx, d, target, (events, name), existing, listener, prepend)
}

/// `target.emit('newListener', type, listener.listener ?? listener)`.
#[cold]
#[inline(never)]
fn tell<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    target: Local<'s>,
    event: Local<'s, JsKey>,
    ty: Local<'s>,
    listener: Local<'s>,
) -> JsResult<()> {
    let key = d.key(cx, Item::KeyEmit)?;
    let f = cx.read_prop(target, key)?;
    let inner = listener_of(cx, d, listener)?;
    let shown = if inner.is_undefined_or_null() {
        listener
    } else {
        inner
    };
    call_member(cx, f, target, "target.emit", &[event.value(), ty, shown]).map(|_| ())
}

/// The part of [`add_steps`] for an event that has a listener.
#[inline(never)]
fn add_to_list<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    target: Local<'s>,
    (events, name): (Local<'s>, Name<'s>),
    existing: Local<'s>,
    listener: Local<'s>,
    prepend: bool,
) -> JsResult<()> {
    let handlers = if existing.is_callable() {
        let two = match prepend {
            true => [listener, existing],
            false => [existing, listener],
        };
        let two = cx.create_array_from_list(&two)?.into();
        let key = d.key(cx, Item::Emitting)?;
        cx.write_prop(two, key, Local::int32(0))?;
        list(cx, events, name, two)?;
        two
    } else {
        let handlers = own_list(cx, d, (events, name), existing)?;
        let (key, what) = match prepend {
            true => ("unshift", "existing.unshift"),
            false => ("push", "existing.push"),
        };
        let key = cx.key(key);
        invoke(cx, handlers, key, what, &[listener])?;
        handlers
    };
    // A list of more listeners than the largest count can be a leak: one warning for each list.
    let max = max_of(cx, d, target)?;
    if to_compare(cx, max)? > 0.0 {
        let n = match cx.array_length(handlers) {
            Some(n) => n as f64,
            None => {
                let n = read(cx, handlers, "length")?;
                to_compare(cx, n)?
            }
        };
        if n > to_compare(cx, max)? {
            let key = d.key(cx, Item::KeyWarned)?;
            let warned = cx.read_prop(handlers, key)?;
            if !cx.to_boolean(warned) {
                cx.write_prop(handlers, key, Local::boolean(true))?;
                return errors::warn_leak(cx, d, target, name.value, handlers, max);
            }
        }
    }
    Ok(())
}

/// node's `ensureMutableListenerArray`: a copy in its place while an `emit` walks over `handler`.
fn own_list<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    (events, name): (Local<'s>, Name<'s>),
    handler: Local<'s>,
) -> JsResult<Local<'s>> {
    let key = d.key(cx, Item::Emitting)?;
    let n = cx.read_prop(handler, key)?;
    let emits = match n.as_int32() {
        Some(n) => n > 0,
        None => to_compare(cx, n)? > 0.0,
    };
    if !emits {
        return Ok(handler);
    }
    // node's `cloneEventListenerArray`
    let copy = array_clone(cx, handler)?;
    cx.write_prop(copy, key, Local::int32(0))?;
    let key = d.key(cx, Item::KeyWarned)?;
    let warned = cx.read_prop(handler, key)?;
    if cx.to_boolean(warned) {
        cx.write_prop(copy, key, Local::boolean(true))?;
    }
    list(cx, events, name, copy)?;
    Ok(copy)
}

/// The places of the state of a wrapper of `once`: the closure data of [`once_wrapper`].
mod state {
    pub(super) const FIRED: u64 = 0;
    pub(super) const TARGET: u64 = 1;
    pub(super) const TYPE: u64 = 2;
    pub(super) const LISTENER: u64 = 3;
    pub(super) const DATA: u64 = 4;
}

/// node's `_onceWrap`.
fn once_wrap<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    target: Local<'s>,
    ty: Local<'s>,
    listener: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = cx.new_record(&[Local::boolean(false), target, ty, listener, d.value()]);
    let Some(model) = d.item(cx, Item::Wrapper).as_function() else {
        return Err(cx.throw_type_error("ep9_rt: no wrapper of node:events"));
    };
    Ok(cx.new_closure_like(model, state.into(), listener)?.into())
}

/// The function that `once` adds: `function wrapper() {}` of node, so `new` runs it too.
pub(super) fn once_wrapper<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(new_target) = new_target.as_object() else {
        return once_steps(cx, args.callee().into(), args.rest(0));
    };
    let this = new_this(cx, new_target)?;
    let r = once_steps(cx, args.callee().into(), args.rest(0))?;
    Ok(if r.is_object() { r } else { this })
}

fn once_steps<'s>(cx: &mut Cx<'s>, wrapper: Local<'s>, args: Rest<'s>) -> JsResult<Local<'s>> {
    cx.check_native_stack()?;
    cx.poll_interrupt()?;
    let Some(state) = cx.closure_data(wrapper).as_array() else {
        return Ok(Local::undefined());
    };
    let item = |cx: &Cx<'s>, i: u64| cx.dense_element(state, i).unwrap_or(Local::undefined());
    if item(cx, state::FIRED).as_bool() == Some(true) {
        return Ok(Local::undefined());
    }
    cx.set_dense_item(state, state::FIRED, Local::boolean(true));
    let (target, ty) = (item(cx, state::TARGET), item(cx, state::TYPE));
    let data = item(cx, state::DATA);
    let d = Data::from(cx, data)?;
    let key = d.key(cx, Item::KeyRemoveListener)?;
    let f = method(cx, target, key)?;
    if cx.runs_host(f, remove_listener) {
        remove_steps(cx, d, target, ty, wrapper)?;
    } else {
        call_member(cx, f, target, "target.removeListener", &[ty, wrapper])?;
    }
    let listener = item(cx, state::LISTENER);
    if !listener.is_callable() {
        return Err(errors::not_applicable(cx, listener));
    }
    // Through the VM call path so nested `once` wrappers push real frames and hit stack limits in both debug
    // and release builds (no Rust-to-Rust recursion or release tail-call loop).
    cx.call_args(listener, target, args)
}

/// `this[key](type, _onceWrap(this, type, listener))`, whose steps are those of `ours`.
#[inline(never)]
fn add_once<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: Args<'s>,
    prepend: bool,
) -> JsResult<Local<'s>> {
    let (key, ours, what): (Item, HostFn, &str) = match prepend {
        true => (
            Item::KeyPrependListener,
            prepend_listener,
            "this.prependListener",
        ),
        false => (Item::KeyOn, add_listener, "this.on"),
    };
    let (ty, listener) = (args.get(0), args.get(1));
    check_listener(cx, listener)?;
    let key = d.key(cx, key)?;
    let f = method(cx, this, key)?;
    let wrapper = once_wrap(cx, d, this, ty, listener)?;
    if cx.runs_host(f, ours) {
        add_steps(cx, d, this, ty, wrapper, prepend)?;
    } else {
        call_member(cx, f, this, what, &[ty, wrapper])?;
    }
    Ok(this)
}

fn once_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    add_once(cx, d, this, args, false)
}

fn prepend_once_listener_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    add_once(cx, d, this, args, true)
}

// ---- removeListener ----------------------------------------------------------------------------------------

/// Zero-frame short form for `off(type, listener)` / `removeListener(type, listener)`:
/// - returns `this` when no event or no matching single listener is present, and
/// - removes a matching single listener directly when `_eventsCount === 1`, `!shapeMode`, and no
///   `removeListener` listener is registered on `_events`.
pub(super) struct OffShort;

impl HostDataForm for OffShort {
    fn answer<'s>(
        cx: &mut Cx<'s>,
        data: Local<'s>,
        this: Local<'s>,
        ty: Local<'s>,
        listener: Local<'s>,
    ) -> Option<Local<'s>> {
        if !listener.is_callable() {
            return None;
        }
        let name = cx.as_key(ty)?;
        let d = data.as_array().map(Data::from_array);
        let fields = d.and_then(|d| {
            let like = d.item(cx, Item::Like).as_object()?;
            cx.fields_like(this, like)
        });
        let events = match &fields {
            Some(fields) => cx.field(fields, Item::Events as usize)?,
            None => cx.read_site(&EVENTS, this)?,
        };
        if events.is_undefined() {
            return Some(this);
        }
        if !events.is_object() {
            return None;
        }
        let handler = cx.stored_prop(events, name)?;
        if handler.is_undefined() {
            return Some(this);
        }
        if is_same(cx, handler, listener) {
            let d = d?;
            let fields = fields?;
            if cx.field(&fields, Item::Count as usize)?.as_int32() == Some(1)
                && cx.field(&fields, Item::ShapeMode as usize)?.as_bool() == Some(false)
            {
                let rm_key = cx.as_key(d.item(cx, Item::KeyRemoveListener))?;
                if cx.stored_prop(events, rm_key)?.is_undefined() {
                    let fresh = no_events(cx);
                    if cx.set_field(&fields, Item::Count as usize, Local::int32(0)) {
                        if cx.set_field(&fields, Item::Events as usize, fresh) {
                            return Some(this);
                        }
                        let _ = cx.set_field(&fields, Item::Count as usize, Local::int32(1));
                    }
                }
            }
            return None;
        }
        if handler.is_callable() {
            let inner = cx.read_site(&LISTENER, handler)?;
            if !is_same(cx, inner, listener) {
                return Some(this);
            }
        }
        None
    }
}

fn remove_listener_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    remove_steps(cx, d, this, args.get(0), args.get(1))?;
    Ok(this)
}

fn remove_steps<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    ty: Local<'s>,
    listener: Local<'s>,
) -> JsResult<()> {
    check_listener(cx, listener)?;
    let name = Name::new(cx, ty)?;
    let emitter = Emitter::new(cx, d, this);
    let events = emitter.get(cx, d, Item::Events)?;
    if events.is_undefined() {
        return Ok(());
    }
    let handler = listed(cx, events, name)?;
    if handler.is_undefined() {
        return Ok(());
    }
    if !is_same(cx, handler, listener) {
        let inner = listener_of(cx, d, handler)?;
        if !is_same(cx, inner, listener) {
            return match handler.is_callable() {
                true => Ok(()),
                false => remove_from_list(cx, d, this, (events, name), handler, listener),
            };
        }
    }
    let n = emitter.get(cx, d, Item::Count)?;
    let n = one_less(cx, n)?;
    emitter.set(cx, d, Item::Count, n)?;
    let mode = emitter.get(cx, d, Item::ShapeMode)?;
    if is_true(cx, mode) {
        list(cx, events, name, Local::undefined())?;
    } else if is_zero(emitter.get(cx, d, Item::Count)?) {
        let events = no_events(cx);
        emitter.set(cx, d, Item::Events, events)?;
    } else {
        unlist(cx, events, name)?;
    }
    let key = d.key(cx, Item::KeyRemoveListener)?;
    if !cx.read_prop(events, key)?.is_undefined() {
        let emit = d.key(cx, Item::KeyEmit)?;
        let f = cx.read_prop(this, emit)?;
        let inner = listener_of(cx, d, handler)?;
        let shown = if cx.to_boolean(inner) {
            inner
        } else {
            listener
        };
        call_member(cx, f, this, "this.emit", &[key.value(), ty, shown])?;
    }
    Ok(())
}

/// `n === 0`.
#[inline(always)]
fn is_zero(n: Local<'_>) -> bool {
    n.as_int32() == Some(0) || n.as_number() == Some(0.0)
}

#[inline(never)]
fn remove_from_list<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    (events, name): (Local<'s>, Name<'s>),
    handler: Local<'s>,
    listener: Local<'s>,
) -> JsResult<()> {
    let handlers = own_list(cx, d, (events, name), handler)?;
    let mut down = steps_down(cx, handlers)?;
    let at = loop {
        let Some(at) = down.next() else {
            return Ok(());
        };
        cx.poll_interrupt()?;
        if listens(cx, d, handlers, at, listener)? {
            break at;
        }
    };
    if at.is_zero() {
        let key = cx.key("shift");
        invoke(cx, handlers, key, "list.shift", &[])?;
    } else {
        splice_one(cx, handlers, at)?;
    }
    let is_one = match cx.array_length(handlers) {
        Some(n) => n == 1,
        None => read(cx, handlers, "length")?.as_number() == Some(1.0),
    };
    if is_one {
        let one = element_of(cx, handlers, 0)?;
        list(cx, events, name, one)?;
    }
    let key = d.key(cx, Item::KeyRemoveListener)?;
    if !cx.read_prop(events, key)?.is_undefined() {
        let emit = d.key(cx, Item::KeyEmit)?;
        invoke(
            cx,
            this,
            emit,
            "this.emit",
            &[key.value(), name.value, listener],
        )?;
    }
    Ok(())
}

/// `list[i] === listener || list[i].listener === listener`.
#[inline]
fn listens<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    list: Local<'s>,
    at: ListAt,
    listener: Local<'s>,
) -> JsResult<bool> {
    // (the read of an element of an Array runs no code: one is as good as two)
    let known = match at {
        ListAt::Fast(i) => list.as_object().and_then(|o| cx.dense_element(o, i)),
        ListAt::Float(_) => None,
    };
    let f = match known {
        Some(f) => f,
        None => item_at(cx, list, at)?,
    };
    if is_same(cx, f, listener) {
        return Ok(true);
    }
    let f = match known {
        Some(f) => f,
        None => item_at(cx, list, at)?,
    };
    let inner = listener_of(cx, d, f)?;
    Ok(is_same(cx, inner, listener))
}

/// node's `spliceOne` of `lib/internal/util.js`: the elements behind `at` move down, then `list.pop()`.
fn splice_one<'s>(cx: &mut Cx<'s>, handlers: Local<'s>, at: ListAt) -> JsResult<()> {
    let o = cx.to_object(handlers)?;
    let mut i = match at {
        ListAt::Fast(mut i) => {
            // The usual list: no code runs up to the first element that needs the steps below.
            let n = cx.array_length(handlers).unwrap_or(0);
            while i + 1 < n
                && let Some(next) = cx.dense_element(o, i + 1)
                && cx.set_dense_item(o, i, next)
            {
                i += 1;
                cx.poll_interrupt()?;
            }
            i as f64
        }
        ListAt::Float(x) => x,
    };
    loop {
        let n = match cx.array_length(handlers) {
            Some(n) => n as f64,
            None => any_length(cx, handlers)?,
        };
        let next_i = i + 1.0;
        let more = next_i < n;
        if !more {
            break;
        }
        cx.poll_interrupt()?;
        let next = item_at_f64(cx, handlers, next_i)?;
        // (an own element of an Array: the store runs no code, so it can be tried first)
        let own = i >= 0.0
            && i.fract() == 0.0
            && i <= u32::MAX as f64
            && cx.dense_element(o, i as u64).is_some();
        let stored = own
            && (cx.set_dense_item(o, i as u64, next) || cx.set_index(o, i as u64, next, false)?);
        if !stored {
            let key = float_key(cx, i)?;
            cx.put(o, key, next)?;
        }
        i = next_i;
    }
    let key = cx.key("pop");
    invoke(cx, handlers, key, "list.pop", &[])?;
    Ok(())
}

/// `for (const v of list) step(v)`.
pub(super) fn each<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    mut step: impl FnMut(&mut Cx<'s>, Local<'s>) -> JsResult<()>,
) -> JsResult<()> {
    // (nobody replaced the iterator of an Array or its `next`: the values are read here, with no result objects)
    let known = cx.array_steps_are_known();
    let mut steps = cx.get_iterator(list)?;
    let mut i = 0;
    loop {
        let v = if !known {
            cx.iterator_step_value(&mut steps)?
        } else if i < cx.array_length(list).unwrap_or(0) {
            Some(element_of(cx, list.into(), i)?)
        } else {
            None
        };
        let Some(v) = v else {
            return Ok(());
        };
        i += 1;
        cx.poll_interrupt()?;
        let done = step(cx, v);
        if done.is_err() {
            return cx.iterator_close(&steps, done);
        }
    }
}

fn remove_all_listeners_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let events = field(cx, d, this, Item::Events)?;
    if events.is_undefined() {
        return Ok(this);
    }
    let all = args.is_empty();
    let key = d.key(cx, Item::KeyRemoveListener)?;
    // Nobody listens for 'removeListener': no event.
    if cx.read_prop(events, key)?.is_undefined() {
        if all {
            clear(cx, d, this)?;
        } else {
            let name = Name::new(cx, args.get(0))?;
            if !listed(cx, events, name)?.is_undefined() {
                let n = field(cx, d, this, Item::Count)?;
                let n = add(cx, n, -1)?;
                set_field(cx, d, this, Item::Count, n)?;
                if is_zero(n) {
                    let events = no_events(cx);
                    set_field(cx, d, this, Item::Events, events)?;
                } else {
                    unlist(cx, events, name)?;
                }
            }
        }
        set_field(cx, d, this, Item::ShapeMode, Local::boolean(false))?;
        return Ok(this);
    }
    // One 'removeListener' for each listener of each event.
    if all {
        let Some(o) = events.as_object() else {
            return Err(cx.throw_type_error("Reflect.ownKeys called on non-object"));
        };
        let keys = cx.own_property_keys(o)?;
        let member = cx.key("removeAllListeners");
        each(cx, keys, |cx, k| {
            if !k.is_same_bits(&key) {
                invoke(cx, this, member, "this.removeAllListeners", &[k])?;
            }
            Ok(())
        })?;
        invoke(cx, this, member, "this.removeAllListeners", &[key.value()])?;
        clear(cx, d, this)?;
        set_field(cx, d, this, Item::ShapeMode, Local::boolean(false))?;
        return Ok(this);
    }
    let name = Name::new(cx, args.get(0))?;
    let handlers = listed(cx, events, name)?;
    let member = d.key(cx, Item::KeyRemoveListener)?;
    if handlers.is_callable() {
        invoke(
            cx,
            this,
            member,
            "this.removeListener",
            &[name.value, handlers],
        )?;
    } else if !handlers.is_undefined() {
        // The last one first.
        let mut down = steps_down(cx, handlers)?;
        while let Some(at) = down.next() {
            cx.poll_interrupt()?;
            let key = d.key(cx, Item::KeyRemoveListener)?;
            let f = method(cx, this, key)?;
            let one = item_at(cx, handlers, at)?;
            call_member(cx, f, this, "this.removeListener", &[name.value, one])?;
        }
    }
    Ok(this)
}

/// `this._events = { __proto__: null }; this._eventsCount = 0;`
fn clear<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<()> {
    let events = no_events(cx);
    set_field(cx, d, this, Item::Events, events)?;
    set_field(cx, d, this, Item::Count, Local::int32(0))
}

// ---- the lists ---------------------------------------------------------------------------------------------

/// node's `arrayClone`. The copy of a list that a program wrote can be any object (`Symbol.species`).
fn array_clone<'s>(cx: &mut Cx<'s>, handlers: Local<'s>) -> JsResult<Local<'s>> {
    let n = match cx.array_length(handlers) {
        Some(n) => n as f64,
        None => read(cx, handlers, "length")?.as_number().unwrap_or(0.0),
    };
    // (node copies these lengths element by element, every other length with `slice`)
    let mut few = [Local::undefined(); 6];
    if [2.0, 3.0, 4.0, 5.0, 6.0].contains(&n)
        && let Some(few) = few.get_mut(..n as usize)
    {
        if cx.dense_items(handlers, 0, few) != few.len() {
            for (i, slot) in (0..).zip(few.iter_mut()) {
                *slot = element_of(cx, handlers, i)?;
            }
        }
        return Ok(cx.create_array_from_list(few)?.into());
    }
    ep9_builtins::array::slice_all(cx, handlers)
}

/// node's `_listeners`.
fn list_steps<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    ty: Local<'s>,
    unwrap: bool,
) -> JsResult<Local<'s>> {
    let events = field(cx, d, this, Item::Events)?;
    if events.is_undefined() {
        return Ok(cx.new_array().into());
    }
    let name = Name::new(cx, ty)?;
    let handler = listed(cx, events, name)?;
    if handler.is_undefined() {
        return Ok(cx.new_array().into());
    }
    if handler.is_callable() {
        let mut one = handler;
        if unwrap {
            let inner = listener_of(cx, d, handler)?;
            if cx.to_boolean(inner) {
                one = inner;
            }
        }
        return Ok(cx.create_array_from_list(&[one])?.into());
    }
    let copy = array_clone(cx, handler)?;
    if unwrap {
        // node's `unwrapListeners`
        let mut i = 0;
        while i < length_of(cx, copy)? {
            cx.poll_interrupt()?;
            let f = element_of(cx, copy, i)?;
            let inner = listener_of(cx, d, f)?;
            if inner.is_callable() {
                let o = cx.to_object(copy)?;
                cx.set_index(o, i, inner, true)?;
            }
            i += 1;
        }
    }
    Ok(copy)
}

fn listeners_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    list_steps(cx, d, this, args.get(0), true)
}

fn raw_listeners_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    list_steps(cx, d, this, args.get(0), false)
}

/// The form of `listenerCount(name)` for the usual emitter: no frame, no code run.
pub(super) struct CountOf;

impl HostForm for CountOf {
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        name: Local<'s>,
        listener: Local<'s>,
    ) -> Option<Local<'s>> {
        let name = cx.as_key(name)?;
        let events = cx.read_site(&EVENTS, this)?;
        if events.is_undefined() {
            return Some(Local::int32(0));
        }
        if !events.is_object() || !listener.is_undefined() {
            return None;
        }
        let handler = cx.stored_prop(events, name)?;
        if handler.is_undefined() || handler.is_callable() {
            return Some(Local::int32(i32::from(handler.is_callable())));
        }
        let n = cx.array_length(handler)?;
        Some(Local::int32(i32::try_from(n).ok()?))
    }
}

/// `listenerCount(type, listener)`.
fn listener_count_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let events = field(cx, d, this, Item::Events)?;
    if events.is_undefined() {
        return Ok(Local::int32(0));
    }
    let name = Name::new(cx, args.get(0))?;
    let handler = listed(cx, events, name)?;
    if handler.is_undefined() {
        return Ok(Local::int32(0));
    }
    let listener = args.get(1);
    let any = listener.is_undefined_or_null();
    if handler.is_callable() {
        if any || is_same(cx, listener, handler) {
            return Ok(Local::int32(1));
        }
        let inner = listener_of(cx, d, handler)?;
        return Ok(Local::int32(i32::from(is_same(cx, listener, inner))));
    }
    if any {
        return match cx.array_length(handler) {
            Some(n) => Ok(Local::number(n as f64)),
            None => read(cx, handler, "length"),
        };
    }
    let mut found = 0;
    for i in 0..length_of(cx, handler)? {
        cx.poll_interrupt()?;
        found += i32::from(listens(cx, d, handler, ListAt::Fast(i), listener)?);
    }
    Ok(Local::int32(found))
}

/// The names of the events with a listener, if `events` has at most `MOST` plain keys and no code can run.
#[inline]
fn known_names<'s, const MOST: usize>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    events: Local<'s, JsObject>,
) -> JsResult<Option<Local<'s>>> {
    let mut fields = [(d.key(cx, Item::KeyError)?, Local::undefined()); MOST];
    if !cx.array_steps_are_known() {
        return Ok(None);
    }
    let Some(n) = cx.own_data_fields(events, &mut fields) else {
        return Ok(None);
    };
    let mut names = [Local::undefined(); MOST];
    let mut count = 0;
    let listened = fields.iter().take(n).filter(|(_, v)| !v.is_undefined());
    for (slot, (name, _)) in names.iter_mut().zip(listened) {
        *slot = name.value();
        count += 1;
    }
    let names = names.get(..count).unwrap_or(&[]);
    Ok(Some(cx.create_array_from_list(names)?.into()))
}

/// [`known_names`] of more events.
#[inline(never)]
fn many_names<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    events: Local<'s, JsObject>,
) -> JsResult<Option<Local<'s>>> {
    known_names::<128>(cx, d, events)
}

/// The names of `keys`, the own keys of `events`, that have a listener, if each key is an enumerable one with a text, and
/// no code can run: for any number of them.
fn all_names<'s>(
    cx: &mut Cx<'s>,
    events: Local<'s, JsObject>,
    keys: Local<'s, JsArray>,
) -> JsResult<Option<Local<'s>>> {
    if !cx.array_steps_are_known() {
        return Ok(None);
    }
    let Some(values) = cx.own_enumerable(events, OwnKind::Values)? else {
        return Ok(None);
    };
    let n = cx.array_length(keys).unwrap_or(0);
    // (as many values as keys: value i is that of key i)
    if cx.array_length(values) != Some(n) {
        return Ok(None);
    }
    let none = |cx: &Cx<'s>, i: u64| cx.dense_element(values, i).is_none_or(|v| v.is_undefined());
    if !(0..n).any(|i| none(cx, i)) {
        // (no program has seen the list of the keys)
        return Ok(Some(keys.into()));
    }
    let names = cx.new_array();
    let mut count = 0;
    for i in 0..n {
        cx.poll_interrupt()?;
        if !none(cx, i)
            && let Some(k) = cx.dense_element(keys, i)
        {
            cx.create_data_property_index_or_throw(names, count, k)?;
            count += 1;
        }
    }
    Ok(Some(names.into()))
}

fn event_names_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if is_zero(field(cx, d, this, Item::Count)?) {
        return Ok(cx.new_array().into());
    }
    let events = field(cx, d, this, Item::Events)?;
    let Some(o) = events.as_object() else {
        return Err(cx.throw_type_error("Reflect.ownKeys called on non-object"));
    };
    // (an event with no listener leaves its key while `[kShapeMode]` is on)
    if let Some(names) = known_names::<16>(cx, d, o)? {
        return Ok(names);
    }
    if let Some(names) = many_names(cx, d, o)? {
        return Ok(names);
    }
    let keys = cx.own_property_keys(o)?;
    if let Some(names) = all_names(cx, o, keys)? {
        return Ok(names);
    }
    let names = cx.new_array();
    let mut n = 0;
    each(cx, keys, |cx, k| {
        let key = cx.to_property_key(k)?;
        if !cx.get(o, key)?.is_undefined() {
            cx.create_data_property_index_or_throw(names, n, k)?;
            n += 1;
        }
        Ok(())
    })?;
    Ok(names.into())
}

#[cfg(test)]
mod tests {
    use super::next_decimal;

    #[test]
    fn a_decimal_number_and_one() {
        for n in [
            1_i128, 2, 8, 9, 10, 11, 19, 20, 99, 100, 101, 1999, 2000, 909, 990,
        ] {
            for n in [n, -n] {
                assert_eq!(
                    next_decimal(&n.to_string(), true).parse(),
                    Ok(n + 1),
                    "{n} up"
                );
                assert_eq!(
                    next_decimal(&n.to_string(), false).parse(),
                    Ok(n - 1),
                    "{n} down"
                );
            }
        }
    }
}

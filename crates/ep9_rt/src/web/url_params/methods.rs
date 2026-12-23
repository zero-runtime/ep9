//! `n.paramsMethods(env)`: the methods append, delete, get, getAll, has, set, sort and forEach of
//! `URLSearchParams.prototype` as host functions (in the form of `n.headersMethods`,
//! `web/fetch/headers.rs`). `Args::len()` is free there, so no method makes an `arguments` object.
//!
//! ```text
//!  p.get("a") ─► host function ─► env[0] with this ─► the state s, or null: env[1] throws node's error
//!      s = { list, url, text }               the 3 values that the class keeps in its field #s
//!      list = [name, value, name, value ..]  flat; url: the URL of the list, or undefined
//!      text: the last text of toString, or undefined
//!   ├─ the arguments are there, each is no object and no symbol, and the list is an Array of an
//!   │  even length with no hole: the steps run here; no code of the user runs in them (but for an
//!   │  index setter on a prototype, which push calls at the same place in both forms)
//!   └─ else ─► env[4..]: the steps in JS, with the state and the count of the arguments. They
//!      convert the arguments, throw node's errors and read a hole through the prototype chain
//!  a change ─► s.text = undefined, and env[2](url) when the list has a URL (its search is old now)
//! ```
//!
//! No code of the user runs while a scan runs, so the list stays as it is. `forEach` reads the state
//! again after each call of the callback, and `append` and `set` after a push: the setter there can
//! call `toString`, which makes `s.text` again. `getAll` reads the list again after each push to its
//! result, and at a hole it gives the rest to `env[3]`.

use core::cmp::Ordering;

use ep9_vm::{
    Args, Cx, HostFn, IntrinsicId, JsArray, JsObject, JsResult, JsStr, JsString, Local,
    WellKnownSymbol,
};

use super::{CHUNK, chunk_of, is_plain, plain_usv, push};

/// The slots of `env`, which each method has as its closure data.
const ENV_STATE: u64 = 0;
const ENV_BAD_THIS: u64 = 1;
const ENV_CHANGED: u64 = 2;
/// The loop of `getAll` in JS, from an item on.
const ENV_GET_ALL_FROM: u64 = 3;
/// The first of the JS steps, in the order of [`METHODS`].
const ENV_STEPS: u64 = 4;

/// The methods: name, `length`, function.
const METHODS: [(&str, u32, HostFn); 8] = [
    ("append", 2, append),
    ("delete", 1, delete),
    ("get", 1, get),
    ("getAll", 1, get_all),
    ("has", 1, has),
    ("set", 2, set),
    ("sort", 0, sort),
    ("forEach", 1, for_each),
];

/// The place of a method in [`METHODS`].
#[derive(Clone, Copy)]
enum Method {
    Append,
    Delete,
    Get,
    GetAll,
    Has,
    Set,
    Sort,
    ForEach,
}

/// A call of a method on a URLSearchParams.
struct ParamsCall<'s> {
    env: Local<'s, JsArray>,
    /// The state of the receiver.
    s: Local<'s, JsObject>,
}

/// What a state holds, read at once.
struct ParamsState<'s> {
    list: Local<'s, JsArray>,
    /// The length of `list`, even.
    len: u64,
    url: Local<'s>,
    text: Local<'s>,
}

/// `n.paramsMethods(env)`: an object with the methods, each a builtin closure (no constructor, no
/// `prototype`).
pub(in crate::web) fn host_params_methods<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env = args.get(0).as_array();
    let env = env.filter(|&env| cx.array_length_is(env, ENV_STEPS + METHODS.len() as u64));
    let Some(env) = env else {
        return Err(cx.throw_type_error("ep9_rt: n.paramsMethods needs its functions"));
    };
    let out = cx.new_object();
    for (name, length, f) in METHODS {
        let method = cx.new_builtin_closure(f, name, length, env);
        cx.create_data_property_or_throw(out, name, method)?;
    }
    Ok(out.into())
}

impl<'s> ParamsCall<'s> {
    /// The brand check of `this`: node's ERR_INVALID_THIS for any other receiver.
    fn new(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>) -> JsResult<ParamsCall<'s>> {
        let Some(env) = cx.closure_data(args.callee()).as_array() else {
            return Err(cx.throw_type_error("ep9_rt: broken URLSearchParams method env"));
        };
        let state = cx.get_index(env, ENV_STATE)?;
        let state = cx.call(state, this, &[])?;
        if let Some(s) = state.as_object() {
            return Ok(ParamsCall { env, s });
        }
        let bad_this = cx.get_index(env, ENV_BAD_THIS)?;
        cx.call(bad_this, Local::undefined(), &[])?;
        Err(cx.throw_type_error("ep9_rt: broken URLSearchParams method env"))
    }

    /// The state, or `None` when the list is not one that a scan can take.
    fn state(&self, cx: &Cx<'s>) -> Option<ParamsState<'s>> {
        let no_key = cx.well_known_symbol(WellKnownSymbol::ITERATOR).into();
        let mut fields = [(no_key, Local::undefined()); 3];
        if cx.own_data_fields(self.s, &mut fields) != Some(fields.len()) {
            return None;
        }
        let [(_, list), (_, url), (_, text)] = fields;
        let list = list.as_array()?;
        let len = cx.array_length(list).filter(|n| n.is_multiple_of(2))?;
        Some(ParamsState {
            list,
            len,
            url,
            text,
        })
    }

    /// The JS steps of `method`.
    fn steps(&self, cx: &mut Cx<'s>, method: Method, args: &Args<'s>) -> JsResult<Local<'s>> {
        let f = cx.get_index(self.env, ENV_STEPS + method as u64)?;
        let count = Local::number(args.len() as f64);
        let args = [self.s.into(), count, args.get(0), args.get(1)];
        cx.call(f, Local::undefined(), &args)
    }

    /// The end of a change: the text goes, and the URL learns of it.
    fn changed(&self, cx: &mut Cx<'s>, state: &ParamsState<'s>) -> JsResult<Local<'s>> {
        if !state.text.is_undefined() {
            cx.set(self.s, "text", Local::undefined(), true)?;
        }
        self.tell(cx, state.url)
    }

    /// The steps of push for a pair that goes to the end of the list, then the end of a change.
    fn push(
        &self,
        cx: &mut Cx<'s>,
        state: ParamsState<'s>,
        name: Local<'s, JsString>,
        value: Local<'s, JsString>,
    ) -> JsResult<Local<'s>> {
        push(cx, state.list, name, value)?;
        // An index setter on a prototype can have made the text again. There is a state: the length
        // is even after a push.
        let state = self.state(cx).unwrap_or(state);
        self.changed(cx, &state)
    }

    /// Tells the URL of the list, if it has one, that its search is old.
    fn tell(&self, cx: &mut Cx<'s>, url: Local<'s>) -> JsResult<Local<'s>> {
        if !url.is_undefined() {
            let f = cx.get_index(self.env, ENV_CHANGED)?;
            cx.call(f, Local::undefined(), &[url])?;
        }
        Ok(Local::undefined())
    }
}

/// The name, and the value when there is one, that a scan looks for.
struct Want<'s> {
    name: Local<'s, JsString>,
    value: Option<Local<'s, JsString>>,
}

impl<'s> Want<'s> {
    /// The arguments of `get`, `getAll`, `has` and `delete` (`with_value`: the last 2 have a value
    /// argument, and `undefined` is none). `None`: there is none, or its ToString can run code.
    fn new(cx: &mut Cx<'s>, args: &Args<'s>, with_value: bool) -> JsResult<Option<Want<'s>>> {
        let (name, value) = (args.get(0), args.get(1));
        if args.is_empty() || !is_plain(name) || (with_value && !is_plain(value)) {
            return Ok(None);
        }
        let name = plain_usv(cx, name)?;
        let value = if with_value && !value.is_undefined() {
            Some(plain_usv(cx, value)?)
        } else {
            None
        };
        Ok(Some(Want { name, value }))
    }

    /// Whether the pair (`name`, `value`) of a list is one of these.
    fn is(&self, cx: &Cx<'s>, [name, value]: [Local<'s>; 2]) -> bool {
        cx.is_strictly_equal(name, self.name)
            && self.value.is_none_or(|v| cx.is_strictly_equal(value, v))
    }
}

/// Runs `each` with the index and the values of each pair of the list, until it gives true. `None`
/// when a pair has a hole; else whether `each` gave true. No JS runs.
fn scan<'s>(
    cx: &mut Cx<'s>,
    state: &ParamsState<'s>,
    mut each: impl FnMut(&mut Cx<'s>, u64, [Local<'s>; 2]) -> JsResult<bool>,
) -> JsResult<Option<bool>> {
    let mut items = [Local::undefined(); CHUNK];
    let mut from = 0;
    while from < state.len {
        cx.poll_interrupt()?;
        let Some(items) = chunk_of(cx, state.list, from, state.len, &mut items) else {
            return Ok(None);
        };
        for pair in items.as_chunks::<2>().0 {
            if each(cx, from, *pair)? {
                return Ok(Some(true));
            }
            from += 2;
        }
    }
    Ok(Some(false))
}

/// Whether the list has no hole. A change asks before its first write.
fn is_dense<'s>(cx: &mut Cx<'s>, state: &ParamsState<'s>) -> JsResult<bool> {
    Ok(scan(cx, state, |_, _, _| Ok(false))?.is_some())
}

/// `URLSearchParams.prototype.append(name, value)`.
fn append<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let call = ParamsCall::new(cx, this, &args)?;
    let (name, value) = (args.get(0), args.get(1));
    if args.len() >= 2 && is_plain(name) && is_plain(value) {
        let name = plain_usv(cx, name)?;
        let value = plain_usv(cx, value)?;
        if let Some(state) = call.state(cx) {
            return call.push(cx, state, name, value);
        }
    }
    call.steps(cx, Method::Append, &args)
}

/// Keeps the pairs of the list for which `keep` gives true, in place, and gives their count of
/// items. The list has no hole, so each write is the one of an own element.
fn compact<'s>(
    cx: &mut Cx<'s>,
    state: &ParamsState<'s>,
    mut keep: impl FnMut(&mut Cx<'s>, u64, [Local<'s>; 2]) -> JsResult<bool>,
) -> JsResult<u64> {
    let list = state.list;
    let mut write = 0;
    scan(cx, state, |cx, at, pair| {
        if keep(cx, at, pair)? {
            if write != at {
                cx.set_index(list, write, pair[0], true)?;
                cx.set_index(list, write + 1, pair[1], true)?;
            }
            write += 2;
        }
        Ok(false)
    })?;
    if write != state.len {
        cx.set(list, "length", Local::number(write as f64), true)?;
    }
    Ok(write)
}

/// `URLSearchParams.prototype.delete(name, value)`.
fn delete<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let call = ParamsCall::new(cx, this, &args)?;
    let mut found = false;
    if let Some(want) = Want::new(cx, &args, true)?
        && let Some(state) = call.state(cx)
        && let Some(_) = scan(cx, &state, |cx, _, pair| {
            found |= want.is(cx, pair);
            Ok(false)
        })?
    {
        if found {
            compact(cx, &state, |cx, _, pair| Ok(!want.is(cx, pair)))?;
            return call.changed(cx, &state);
        }
        return call.tell(cx, state.url);
    }
    call.steps(cx, Method::Delete, &args)
}

/// `URLSearchParams.prototype.get(name)`.
fn get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let call = ParamsCall::new(cx, this, &args)?;
    let mut value = Local::null();
    if let Some(want) = Want::new(cx, &args, false)?
        && let Some(state) = call.state(cx)
        && let Some(_) = scan(cx, &state, |cx, _, pair| {
            let found = want.is(cx, pair);
            if found {
                value = pair[1];
            }
            Ok(found)
        })?
    {
        return Ok(value);
    }
    call.steps(cx, Method::Get, &args)
}

/// `URLSearchParams.prototype.getAll(name)`.
fn get_all<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let call = ParamsCall::new(cx, this, &args)?;
    if let Some(want) = Want::new(cx, &args, false)?
        && let Some(ParamsState { list, len, .. }) = call.state(cx)
    {
        let out = cx.new_array();
        let mut items = [Local::undefined(); CHUNK];
        let mut from = 0;
        while from < len {
            cx.poll_interrupt()?;
            let Some(items) = chunk_of(cx, list, from, len, &mut items) else {
                let f = cx.get_index(call.env, ENV_GET_ALL_FROM)?;
                let (from, len) = (Local::number(from as f64), Local::number(len as f64));
                let args = [list.into(), want.name.into(), out.into(), from, len];
                return cx.call(f, Local::undefined(), &args);
            };
            for &pair in items.as_chunks::<2>().0 {
                from += 2;
                if want.is(cx, pair) {
                    // The steps of push. An index setter on a prototype can change the list there,
                    // so the items after this pair are read again.
                    let n = cx.array_length(out).unwrap_or(0);
                    cx.set_index(out, n, pair[1], true)?;
                    if !cx.array_length_is(out, n + 1) {
                        cx.set(out, "length", Local::number((n + 1) as f64), true)?;
                    }
                    break;
                }
            }
        }
        return Ok(out.into());
    }
    call.steps(cx, Method::GetAll, &args)
}

/// `URLSearchParams.prototype.has(name, value)`.
fn has<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let call = ParamsCall::new(cx, this, &args)?;
    if let Some(want) = Want::new(cx, &args, true)?
        && let Some(state) = call.state(cx)
        && let Some(found) = scan(cx, &state, |cx, _, pair| Ok(want.is(cx, pair)))?
    {
        return Ok(Local::boolean(found));
    }
    call.steps(cx, Method::Has, &args)
}

/// `URLSearchParams.prototype.set(name, value)`.
fn set<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let call = ParamsCall::new(cx, this, &args)?;
    let value = args.get(1);
    if args.len() >= 2
        && is_plain(value)
        && let Some(want) = Want::new(cx, &args, false)?
    {
        let value = plain_usv(cx, value)?;
        if let Some(state) = call.state(cx)
            && is_dense(cx, &state)?
        {
            // The first pair of the name gets the value, the others go.
            let mut found = false;
            compact(cx, &state, |cx, at, pair| {
                if !want.is(cx, pair) {
                    return Ok(true);
                }
                if found {
                    return Ok(false);
                }
                found = true;
                // No pair before the first one went, so its place is `at`.
                cx.set_index(state.list, at + 1, value, true)?;
                Ok(true)
            })?;
            if !found {
                return call.push(cx, state, want.name, value);
            }
            return call.changed(cx, &state);
        }
    }
    call.steps(cx, Method::Set, &args)
}

/// The order of two strings by code units (IsLessThan of strings).
fn cmp_units(a: JsStr<'_>, b: JsStr<'_>) -> Ordering {
    let wide = |b: &u8| u16::from(*b);
    match (a, b) {
        (JsStr::Latin1(a), JsStr::Latin1(b)) => a.cmp(b),
        (JsStr::Utf16(a), JsStr::Utf16(b)) => a.cmp(b),
        (JsStr::Latin1(a), JsStr::Utf16(b)) => a.iter().map(wide).cmp(b.iter().copied()),
        (JsStr::Utf16(a), JsStr::Latin1(b)) => a.iter().copied().cmp(b.iter().map(wide)),
    }
}

/// `URLSearchParams.prototype.sort()`: a stable sort of the pairs by name, in code units.
fn sort<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let call = ParamsCall::new(cx, this, &args)?;
    if let Some(state) = call.state(cx) {
        // The items of the list with flat names, rooted while the sort moves only their numbers.
        let items = cx.scratch_list();
        let mut in_order = true;
        let whole = scan(cx, &state, |cx, at, [name, value]| {
            let Some(name) = name.as_string() else {
                return Ok(true);
            };
            let name = cx.flatten(name)?;
            if at != 0
                && let Some(before) = items.get(items.len() - 2).as_string()
            {
                let before = cx.flatten(before)?;
                in_order &= cmp_units(cx.json_units(before), cx.json_units(name)).is_le();
            }
            items.push(name);
            items.push(value);
            Ok(false)
        })?;
        if whole == Some(false) {
            if !in_order {
                let mut order: Vec<u32> = (0..(state.len / 2) as u32).collect::<Vec<u32>>();
                let mut failed = None;
                order.sort_by(|&a, &b| {
                    let mut flat = |pair: u32| {
                        let name = items.get(2 * pair as usize).as_string()?;
                        // Flat already: no allocation.
                        cx.flatten(name).map_err(|t| failed = Some(t)).ok()
                    };
                    let (a, b) = (flat(a), flat(b));
                    match (a, b) {
                        (Some(a), Some(b)) => cmp_units(cx.json_units(a), cx.json_units(b)),
                        _ => Ordering::Equal,
                    }
                });
                if let Some(t) = failed {
                    return Err(t);
                }
                for (to, &pair) in order.iter().enumerate() {
                    if to % 64 == 0 {
                        cx.poll_interrupt()?;
                    }
                    let (to, pair) = (2 * to as u64, 2 * pair as usize);
                    cx.set_index(state.list, to, items.get(pair), true)?;
                    cx.set_index(state.list, to + 1, items.get(pair + 1), true)?;
                }
            }
            return call.changed(cx, &state);
        }
    }
    call.steps(cx, Method::Sort, &args)
}

/// `URLSearchParams.prototype.forEach(callback, thisArg)`.
fn for_each<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let call = ParamsCall::new(cx, this, &args)?;
    let (callback, this_arg) = (args.get(0), args.get(1));
    let mut from = 0u64;
    if cx.is_callable(callback) {
        // The callback can change the list, or give the state another one.
        while let Some(state) = call.state(cx) {
            cx.poll_interrupt()?;
            if from >= state.len {
                return Ok(Local::undefined());
            }
            let mut pair = [Local::undefined(); 2];
            if cx.dense_items(state.list, from, &mut pair) != 2 {
                break;
            }
            let [name, value] = pair;
            cx.call(callback, this_arg, &[value, name, this])?;
            from += 2;
        }
    }
    let f = cx.get_index(call.env, ENV_STEPS + Method::ForEach as u64)?;
    let from = Local::number(from as f64);
    let args = [this, call.s.into(), from, callback, this_arg];
    cx.call(f, Local::undefined(), &args)
}

/// `n.plainParams(p, list, proto, size, toString)`: whether the size getter of the URLSearchParams
/// `p` and ToString of `p` are the ones of the class and give what `list` holds, so nobody sees when
/// they run. `proto` is `URLSearchParams.prototype`; `size` and `toString` are its first functions.
///
/// | Guard | Why |
/// |---|---|
/// | `p` is a plain object with no own property | no `size` or `toString` of its own, no proxy |
/// | its prototypes are `proto`, then %Object.prototype% | where the 3 names are looked up |
/// | `size` and `toString` of `proto` are the first ones | no patch |
/// | neither prototype has `Symbol.toPrimitive` | ToString reads it before `toString` |
/// | `list` has strings only, and no hole | a hole reads the prototype chain, and the text of another |
/// |  | value (a getter of a prototype can bring one) throws or runs code |
pub(in crate::web) fn host_plain_params<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (Some(p), Some(list), Some(proto)) = (
        args.get(0).as_object(),
        args.get(1).as_array(),
        args.get(2).as_object(),
    ) else {
        return Ok(Local::boolean(false));
    };
    let object_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let plain = cx.own_data_fields(p, &mut []) == Some(0)
        && cx.get_prototype_of(p)?.is_same_bits(&proto)
        && cx.get_prototype_of(proto)?.is_same_bits(&object_proto);
    if !plain {
        return Ok(Local::boolean(false));
    }
    let to_primitive = cx.well_known_symbol(WellKnownSymbol::TO_PRIMITIVE);
    let size = cx.get_own_property(proto, "size")?.and_then(|d| d.get);
    let text = cx
        .get_own_property(proto, "toString")?
        .and_then(|d| d.value);
    let same = |f: Option<Local<'s>>, want: Local<'s>| f.is_some_and(|f| f.is_same_bits(&want));
    let plain = same(size, args.get(3))
        && same(text, args.get(4))
        && !cx.has_own_property(proto, to_primitive)?
        && !cx.has_own_property(object_proto, to_primitive)?;
    let len = cx.array_length(list).unwrap_or(0);
    let state = ParamsState {
        list,
        len,
        url: Local::undefined(),
        text: Local::undefined(),
    };
    let no_string =
        |_: &mut Cx<'s>, _, pair: [Local<'s>; 2]| Ok(!pair.iter().all(|v| v.is_string()));
    Ok(Local::boolean(
        plain && len.is_multiple_of(2) && scan(cx, &state, no_string)? == Some(false),
    ))
}

//! `util.MIMEType` and `util.MIMEParams`: a port of node's lib/internal/mime.js (v24.22.1, MIT: `THIRD-PARTY-LICENSE`,
//! "Node.js").
//!
//! ```text
//!  new MIMEType("text/plain; charset=utf-8")
//!    #mime  ─► [type, subtype, MIMEParams]
//!  MIMEParams
//!    #params ─► [Map name ─► value, the text that is not read yet]
//! ```
//!
//! The names are in lower case, and each name and value is Latin-1 text. The text of the parameters is read at the
//! first use, as in node. `entries()`, `keys()` and `values()` give the iterators of the Map (node: generators over
//! them).

use std::collections::HashSet;

use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsObject, JsResult, JsString, Local, ObjectClass, PropAttrs,
    WellKnownSymbol,
};

use super::super::errors::{self, Code, Text};
use super::super::event_target::data::{Data, Item};

const FILE: &str = "node:internal/mime";

/// The items of the record of both classes.
#[derive(Clone, Copy)]
enum Mi {
    /// The private names of the two states.
    Mime,
    Params,
    /// The class MIMEParams.
    ParamsClass,
    Len,
}

impl Item for Mi {
    fn at(self) -> u64 {
        self as u64
    }
}

/// The items of the state of a MIMEType.
const TYPE: u64 = 0;
const SUBTYPE: u64 = 1;
const OF_PARAMS: u64 = 2;
/// The text of `toString()`, and the text of the parameters that it has.
const WHOLE: u64 = 3;
const WHOLE_OF: u64 = 4;

/// The items of the state of a MIMEParams.
const MAP: u64 = 0;
const SOURCE: u64 = 1;
/// The text of `toString()`, until the parameters change.
const TEXT: u64 = 2;

const QUOTE: u16 = b'"' as u16;
const BACKSLASH: u16 = b'\\' as u16;
const SEMICOLON: u16 = b';' as u16;
const EQUALS: u16 = b'=' as u16;
const SLASH: u16 = b'/' as u16;

const HIDDEN: PropAttrs = PropAttrs {
    writable: true,
    enumerable: false,
    configurable: true,
};

fn type_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("MIMEType", 1, new_type);
    t.accessor("type", type_get::<TYPE>, type_set::<TYPE>);
    t.accessor("subtype", type_get::<SUBTYPE>, type_set::<SUBTYPE>);
    t.getter("essence", essence);
    t.getter("params", type_get::<OF_PARAMS>);
    t.method("toString", 0, type_text);
    t.same("toJSON", "toString").attrs(HIDDEN);
    t.on_class();
    t.method("parse", 1, type_parse);
}

fn params_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("MIMEParams", 0, new_params);
    t.method("delete", 1, params_delete);
    t.method("get", 1, params_get);
    t.method("has", 1, params_has);
    t.method("set", 2, params_set);
    t.method("entries", 0, params_list::<2>);
    t.method("keys", 0, params_list::<0>);
    t.method("values", 0, params_list::<1>);
    t.method("toString", 0, params_text);
    t.same(WellKnownSymbol::ITERATOR, "entries").attrs(HIDDEN);
    t.same("toJSON", "toString").attrs(HIDDEN);
}

/// `{ MIMEType, MIMEParams }`
pub(super) fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let d = Data::make::<{ Mi::Len as usize }>(cx);
    for (at, name) in [(Mi::Mime, "#mime"), (Mi::Params, "#params")] {
        let name = cx.new_private_name(name);
        d.put(cx, at, name.value())?;
    }
    let out = cx.new_object();
    let params = cx.new_host_class(params_table, d.value(), None)?;
    d.put(cx, Mi::ParamsClass, params)?;
    let class = cx.new_host_class(type_table, d.value(), None)?;
    cx.put(out, "MIMEType", class)?;
    cx.put(out, "MIMEParams", params)?;
    Ok(out.into())
}

// ---- the texts -------------------------------------------------------------------------------------------

/// A byte of an HTTP token.
fn is_token(u: u16) -> bool {
    u8::try_from(u).is_ok_and(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// A unit that a quoted string of HTTP can have.
fn is_quotable(u: u16) -> bool {
    matches!(u, 0x09 | 0x20..=0x7e | 0x80..=0xff)
}

fn is_space(u: u16) -> bool {
    matches!(u, 0x09 | 0x0a | 0x0d | 0x20)
}

fn first_not(s: &[u16], ok: fn(u16) -> bool) -> Option<usize> {
    s.iter().position(|&u| !ok(u))
}

fn without_end(s: &[u16]) -> &[u16] {
    let end = s.iter().rposition(|&u| !is_space(u)).map_or(0, |i| i + 1);
    s.get(..end).unwrap_or_default()
}

fn lower(s: &[u16]) -> Vec<u16> {
    let big = u16::from(b'A')..=u16::from(b'Z');
    s.iter()
        .map(|&u| if big.contains(&u) { u + 32 } else { u })
        .collect()
}

fn units<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<u16>> {
    let s = cx.to_string(v)?;
    let to = cx.string_len(s);
    let s = cx.flatten(s)?;
    let mut out = Vec::new();
    cx.push_code_units(s, 0, to, &mut out);
    Ok(out)
}

/// `ERR_INVALID_MIME_SYNTAX`
fn no_syntax(cx: &mut Cx<'_>, what: &str, s: &[u16], at: Option<usize>) -> ep9_vm::Throw {
    let mut text = Text::new();
    text.push_all(["The MIME syntax for a ", what, " in \""]);
    text.push_units(s);
    text.push("\" is invalid");
    if let Some(at) = at {
        text.push_all([" at ", &at.to_string()]);
    }
    errors::throw(cx, Code::InvalidMimeSyntax, text)
}

/// A type or a subtype, or why there is none.
struct NoPart(&'static str, Option<usize>);

/// `parseTypeAndSubtype`: the type, the subtype, and where the parameters start.
fn parts(s: &[u16]) -> Result<(Vec<u16>, Vec<u16>, usize), NoPart> {
    let from = first_not(s, is_space).unwrap_or(s.len());
    let rest = s.get(from..).unwrap_or_default();
    let slash = rest.iter().position(|&u| u == SLASH);
    let ty = rest.get(..slash.unwrap_or(rest.len())).unwrap_or_default();
    let bad = first_not(ty, is_token);
    let Some(slash) = slash.filter(|_| !ty.is_empty() && bad.is_none()) else {
        return Err(NoPart("type", bad));
    };
    let from = from + slash + 1;
    let rest = s.get(from..).unwrap_or_default();
    let semicolon = rest.iter().position(|&u| u == SEMICOLON);
    let raw = rest
        .get(..semicolon.unwrap_or(rest.len()))
        .unwrap_or_default();
    let subtype = without_end(raw);
    let bad = first_not(subtype, is_token);
    if subtype.is_empty() || bad.is_some() {
        return Err(NoPart("subtype", bad));
    }
    let end = from + raw.len() + usize::from(semicolon.is_some());
    Ok((lower(ty), lower(subtype), end))
}

/// The steps of `#parse`: the parameters of `s`, each name once.
fn pairs(s: &[u16]) -> Vec<(Vec<u16>, Vec<u16>)> {
    let mut out: Vec<(Vec<u16>, Vec<u16>)> = Vec::new();
    let mut seen = HashSet::new();
    let s = without_end(s);
    let find = |from: usize, ok: &dyn Fn(u16) -> bool| {
        let rest = s.get(from..).unwrap_or_default();
        from + rest.iter().position(|&u| ok(u)).unwrap_or(rest.len())
    };
    let mut at = 0;
    while at < s.len() {
        at = find(at, &|u| !is_space(u));
        let end = find(at, &|u| u == SEMICOLON || u == EQUALS);
        let name = lower(s.get(at..end).unwrap_or_default());
        at = end + 1;
        if s.get(end) == Some(&SEMICOLON) {
            continue;
        }
        let value = match s.get(at) {
            None => break,
            Some(&QUOTE) => {
                at += 1;
                let mut value = Vec::new();
                loop {
                    let u = s.get(at).copied();
                    at += usize::from(u.is_some());
                    match u {
                        None | Some(QUOTE) => break,
                        Some(BACKSLASH) => match s.get(at) {
                            Some(&u) => {
                                value.push(u);
                                at += 1;
                            }
                            None => value.push(BACKSLASH),
                        },
                        Some(u) => value.push(u),
                    }
                }
                value
            }
            Some(_) => {
                let end = find(at, &|u| u == SEMICOLON);
                let value = without_end(s.get(at..end).unwrap_or_default());
                at = end;
                if value.is_empty() {
                    continue;
                }
                value.to_vec()
            }
        };
        if !name.is_empty()
            && name.iter().all(|&u| is_token(u))
            && value.iter().all(|&u| is_quotable(u))
            && seen.insert(name.clone())
        {
            out.push((name, value));
        }
        at += 1;
    }
    out
}

/// `encode`: the value, in quotes if it is no token.
fn push_value(out: &mut Vec<u16>, v: &[u16]) {
    if !v.is_empty() && v.iter().all(|&u| is_token(u)) {
        out.extend_from_slice(v);
        return;
    }
    out.push(QUOTE);
    for &u in v {
        if u == QUOTE || u == BACKSLASH {
            out.push(BACKSLASH);
        }
        out.push(u);
    }
    out.push(QUOTE);
}

// ---- MIMEType ----------------------------------------------------------------------------------------------

/// The state of `this`: node's TypeError for a receiver with no private field.
fn state<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    at: Mi,
) -> JsResult<Local<'s, ep9_vm::JsArray>> {
    let name = d.key(cx, at)?;
    let found = this.as_object().and_then(|o| cx.private_get(o, name));
    match found.and_then(|v| v.as_array()) {
        Some(state) => Ok(state),
        None => {
            let (field, class) = match at {
                Mi::Mime => ("#type", "MIMEType"),
                _ => ("#parse", "MIMEParams"),
            };
            let text = match at {
                Mi::Mime => format!(
                    "Cannot read private member {field} from an object whose class did not declare it"
                ),
                _ => format!("Receiver must be an instance of class {class}"),
            };
            Err(cx.throw_type_error(&text))
        }
    }
}

fn part<'s>(cx: &Cx<'s>, state: Local<'s, ep9_vm::JsArray>, i: u64) -> Local<'s> {
    cx.dense_element(state, i).unwrap_or(Local::undefined())
}

fn new_params_with<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    proto: Local<'s, JsObject>,
    source: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let name = d.key(cx, Mi::Params)?;
    let map = cx.intrinsic(IntrinsicId::MapPrototype);
    let map = cx.new_collection(map, ObjectClass::Map);
    let state = cx.new_record(&[map.into(), source, Local::undefined()]);
    Ok(cx.new_private_object(proto, name, state))
}

/// A MIMEType of the text `s` with the prototype of `class`, or why there is none.
fn type_of<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    class: Local<'s, JsObject>,
    s: &[u16],
) -> JsResult<Result<Local<'s, JsObject>, NoPart>> {
    let (ty, subtype, from) = match parts(s) {
        Ok(found) => found,
        Err(no) => return Ok(Err(no)),
    };
    let proto = cx.get_prototype_from_constructor(class, IntrinsicId::ObjectPrototype)?;
    let source = cx.new_string_utf16(s.get(from..).unwrap_or_default())?;
    let params = d.object(cx, Mi::ParamsClass)?;
    let params = cx.get(params, "prototype")?;
    let params = cx.to_object(params)?;
    let params = new_params_with(cx, d, params, source.into())?;
    let (ty, subtype) = (cx.new_string_utf16(&ty)?, cx.new_string_utf16(&subtype)?);
    let none = Local::undefined();
    let state = cx.new_record(&[ty.into(), subtype.into(), params.into(), none, none]);
    let name = d.key(cx, Mi::Mime)?;
    Ok(Ok(cx.new_private_object(proto, name, state)))
}

/// `new MIMEType(text)`
fn new_type<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(class) = nt.as_object() else {
        return Err(super::super::event_target::fail::no_new(
            cx, &args, "MIMEType",
        ));
    };
    let d = Data::of(cx, &args)?;
    let s = units(cx, args.get(0))?;
    if !args.get(1).is_undefined_or_null() {
        return Err(errors::throw_with(cx, Code::IllegalConstructor, &[]));
    }
    match type_of(cx, d, class, &s)? {
        Ok(made) => Ok(made.into()),
        Err(NoPart(what, at)) => Err(no_syntax(cx, what, &s, at)),
    }
}

/// `MIMEType.parse(text)`: `null` for a text that is none.
fn type_parse<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let s = units(cx, args.get(0))?;
    let class = cx.to_object(this)?;
    Ok(match type_of(cx, d, class, &s)? {
        Ok(made) => made.into(),
        Err(_) => Local::null(),
    })
}

fn type_get<'s, const I: u64>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state(cx, d, this, Mi::Mime)?;
    Ok(part(cx, state, I))
}

fn type_set<'s, const I: u64>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let s = units(cx, args.get(0))?;
    let bad = first_not(&s, is_token);
    if s.is_empty() || bad.is_some() {
        let what = if I == TYPE { "type" } else { "subtype" };
        return Err(no_syntax(cx, what, &s, bad));
    }
    let state = state(cx, d, this, Mi::Mime)?;
    let s = cx.new_string_utf16(&lower(&s))?;
    cx.set_dense_item(state, I, s);
    cx.set_dense_item(state, WHOLE, Local::undefined());
    Ok(Local::undefined())
}

fn essence_units<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<Vec<u16>> {
    let state = state(cx, d, this, Mi::Mime)?;
    let (ty, subtype) = (part(cx, state, TYPE), part(cx, state, SUBTYPE));
    let mut out = units(cx, ty)?;
    out.push(SLASH);
    out.extend(units(cx, subtype)?);
    Ok(out)
}

fn essence<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let text = essence_units(cx, d, this)?;
    Ok(cx.new_string_utf16(&text)?.into())
}

fn type_text<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let state = state(cx, d, this, Mi::Mime)?;
    let params = part(cx, state, OF_PARAMS);
    let params = params_string(cx, d, params)?;
    let whole = part(cx, state, WHOLE);
    if whole.is_string() && part(cx, state, WHOLE_OF).is_same_bits(&params) {
        return Ok(whole);
    }
    let mut text = essence_units(cx, d, this)?;
    let of = units(cx, params)?;
    if !of.is_empty() {
        text.push(SEMICOLON);
        text.extend(of);
    }
    let whole = cx.new_string_utf16(&text)?;
    cx.set_dense_item(state, WHOLE, whole);
    cx.set_dense_item(state, WHOLE_OF, params);
    Ok(whole.into())
}

// ---- MIMEParams --------------------------------------------------------------------------------------------

/// `new MIMEParams()`: with no parameters, whatever the arguments are.
fn new_params<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(class) = nt.as_object() else {
        return Err(super::super::event_target::fail::no_new(
            cx,
            &args,
            "MIMEParams",
        ));
    };
    let d = Data::of(cx, &args)?;
    let proto = cx.get_prototype_from_constructor(class, IntrinsicId::ObjectPrototype)?;
    Ok(new_params_with(cx, d, proto, Local::undefined())?.into())
}

/// The Map of `this`, with the parameters of its text.
fn map_of<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let state = state(cx, d, this, Mi::Params)?;
    let map = part(cx, state, MAP);
    let map = cx.to_object(map)?;
    let source = part(cx, state, SOURCE);
    if !source.is_undefined() {
        let s = units(cx, source)?;
        for (name, v) in pairs(&s) {
            let (name, v) = (cx.new_string_utf16(&name)?, cx.new_string_utf16(&v)?);
            cx.collection_set(map, ObjectClass::Map, name, v)?;
        }
        cx.set_dense_item(state, SOURCE, Local::undefined());
    }
    Ok(map)
}

/// The parameters change: their text is no longer that of `toString()`.
fn changes<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<()> {
    let state = state(cx, d, this, Mi::Params)?;
    cx.set_dense_item(state, TEXT, Local::undefined());
    Ok(())
}

/// The Map, and the name in lower case.
fn with_name<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(Local<'s, JsObject>, Local<'s, JsString>)> {
    let d = Data::of(cx, args)?;
    let map = map_of(cx, d, this)?;
    let name = lower(&units(cx, args.get(0))?);
    Ok((map, cx.new_string_utf16(&name)?))
}

fn params_delete<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (map, name) = with_name(cx, this, &args)?;
    let d = Data::of(cx, &args)?;
    changes(cx, d, this)?;
    cx.collection_delete(map, ObjectClass::Map, name)?;
    Ok(Local::undefined())
}

fn params_get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (map, name) = with_name(cx, this, &args)?;
    let found = cx.collection_get(map, ObjectClass::Map, name)?;
    Ok(found.unwrap_or(Local::null()))
}

fn params_has<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (map, name) = with_name(cx, this, &args)?;
    Ok(Local::boolean(cx.collection_has(
        map,
        ObjectClass::Map,
        name,
    )?))
}

fn params_set<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let map = map_of(cx, d, this)?;
    let name = lower(&units(cx, args.get(0))?);
    let v = units(cx, args.get(1))?;
    let bad = first_not(&name, is_token);
    if name.is_empty() || bad.is_some() {
        return Err(no_syntax(cx, "parameter name", &name, bad));
    }
    if let Some(bad) = first_not(&v, is_quotable) {
        return Err(no_syntax(cx, "parameter value", &v, Some(bad)));
    }
    let (name, v) = (cx.new_string_utf16(&name)?, cx.new_string_utf16(&v)?);
    changes(cx, d, this)?;
    cx.collection_set(map, ObjectClass::Map, name, v)?;
    Ok(Local::undefined())
}

/// `keys()` (0), `values()` (1), `entries()` (2)
fn params_list<'s, const WHAT: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let map = map_of(cx, d, this)?;
    let it = cx.new_collection_iterator(map, ObjectClass::Map, WHAT != 1, WHAT != 0)?;
    Ok(it.into())
}

fn params_string<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let state = state(cx, d, this, Mi::Params)?;
    let known = part(cx, state, TEXT);
    if known.is_string() {
        return Ok(known);
    }
    let map = map_of(cx, d, this)?;
    let mut out = Vec::new();
    let mut all = cx.collection_cursor(map, ObjectClass::Map)?;
    while let Some((name, v)) = cx.collection_next(&mut all) {
        cx.poll_interrupt()?;
        if !out.is_empty() {
            out.push(SEMICOLON);
        }
        out.extend(units(cx, name)?);
        out.push(EQUALS);
        push_value(&mut out, &units(cx, v)?);
    }
    let text = cx.new_string_utf16(&out)?;
    cx.set_dense_item(state, TEXT, text);
    Ok(text.into())
}

fn params_text<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    params_string(cx, d, this)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn the_parameters_of_a_text() {
        let show = |s: &str| {
            let all = pairs(&u(s));
            let text = |v: &[u16]| String::from_utf16_lossy(v);
            all.iter()
                .map(|(n, v)| format!("{}=[{}]", text(n), text(v)))
                .collect::<Vec<String>>()
                .join(" ")
        };
        for (s, want) in [
            ("", ""),
            (" charset=utf-8", "charset=[utf-8]"),
            ("A=b;a=c; b = d ", "a=[b]"),
            ("a=\"x;y\\\"z\";b=2", "a=[x;y\"z] b=[2]"),
            ("a=\"x\\", "a=[x\\]"),
            ("a=\"x\"  junk;b=2", "a=[x] b=[2]"),
            ("a;b=;c=3;", "c=[3]"),
        ] {
            assert_eq!(show(s), want, "{s}");
        }
    }
}

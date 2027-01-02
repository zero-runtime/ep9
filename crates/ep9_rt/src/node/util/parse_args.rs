//! `util.parseArgs`: a port of node's lib/internal/util/parse_args (v24.22.1, MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  config ─► the checks ─► [`Known`]: the options, in their order, in Rust
//!  args   ─► [`split`] ─► [`Token`]s (texts in Rust; the value of token i is item i of an Array)
//!  tokens ─► the strict checks, `values` and `positionals` ─► the defaults ─► `tokens`, if the program wants them
//! ```

use std::collections::VecDeque;

use ep9_vm::{Args, Cx, JsArray, JsObject, JsResult, JsString, Local};

use super::super::errors::{self, Code, Text, validate};
use super::super::event_target::js;
use super::super::{get, inspect, shared};
use crate::keep;

/// An option of the config.
struct Known {
    name: Vec<u16>,
    is_string: bool,
    short: Option<u16>,
    multiple: bool,
}

enum Kind {
    Option {
        name: Vec<u16>,
        raw: Vec<u16>,
        /// `None`: there is no value.
        inline: Option<bool>,
    },
    Positional,
    End,
}

struct Token {
    kind: Kind,
    index: i32,
}

const DASH: u16 = b'-' as u16;
const EQUALS: u16 = b'=' as u16;

/// `objectGetOwn(o, name)`.
fn own<'s>(cx: &mut Cx<'s>, o: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    let object = cx.to_object(o)?;
    match cx.has_own_property(object, name)? {
        true => js::get(cx, o, name),
        false => Ok(Local::undefined()),
    }
}

fn units<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Vec<u16>> {
    let to = cx.string_len(s);
    let s = cx.flatten(s)?;
    let mut out = Vec::new();
    cx.push_code_units(s, 0, to, &mut out);
    Ok(out)
}

fn text(s: &[u16]) -> String {
    String::from_utf16_lossy(s)
}

/// The option with the short name `short`, else the short name itself.
fn long_of(known: &[Known], short: u16) -> (Vec<u16>, bool) {
    match known.iter().find(|k| k.short == Some(short)) {
        Some(k) => (k.name.clone(), k.is_string),
        None => (vec![short], takes_value(known, &[short])),
    }
}

fn find<'k>(known: &'k [Known], name: &[u16]) -> Option<&'k Known> {
    known.iter().find(|k| k.name == name)
}

fn takes_value(known: &[Known], name: &[u16]) -> bool {
    find(known, name).is_some_and(|k| k.is_string)
}

/// `parseArgs(config)`
pub(super) fn parse_args<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let config = match args.get(0).is_undefined() {
        true => cx.new_object().into(),
        false => args.get(0),
    };
    let or = |cx: &mut Cx<'s>, name, other| -> JsResult<Local<'s>> {
        let v = own(cx, config, name)?;
        Ok(if v.is_undefined_or_null() { other } else { v })
    };
    let given = own(cx, config, "args")?;
    let list = match given.is_undefined_or_null() {
        true => main_args(cx)?,
        false => given,
    };
    let strict = or(cx, "strict", Local::boolean(true))?;
    let not_strict = Local::boolean(!cx.to_boolean(strict));
    let positionals = or(cx, "allowPositionals", not_strict)?;
    let wants_tokens = or(cx, "tokens", Local::boolean(false))?;
    let negative = or(cx, "allowNegative", Local::boolean(false))?;
    let none = cx.new_object_with_proto(Local::null());
    let options = or(cx, "options", none.into())?;
    validate::array(cx, list, "args".into())?;
    for (v, name) in [
        (strict, "strict"),
        (positionals, "allowPositionals"),
        (wants_tokens, "tokens"),
        (negative, "allowNegative"),
    ] {
        validate::boolean(cx, v, name.into())?;
    }
    validate::object(cx, options, "options".into(), 0)?;
    let on = |v: Local<'s>| v.as_bool() == Some(true);
    let rules = Rules {
        strict: on(strict),
        positionals: on(positionals),
        negative: on(negative),
    };
    let defaults = cx.new_array();
    let known = known_options(cx, options, defaults)?;

    let values = cx.new_array();
    let mut tokens = split(cx, list, &known, values)?;
    let found = cx.new_object_with_proto(Local::null());
    let rest = cx.new_array();
    for (i, token) in tokens.iter_mut().enumerate() {
        cx.poll_interrupt()?;
        let v = cx
            .dense_element(values, i as u64)
            .unwrap_or(Local::undefined());
        match &mut token.kind {
            Kind::Option { name, raw, inline } => {
                if rules.strict {
                    check_usage(cx, &known, &rules, (name, raw), v)?;
                    check_look(cx, (name, raw), *inline, v)?;
                }
                store(cx, &known, &rules, name, v, found)?;
            }
            Kind::Positional => {
                if !rules.positionals {
                    let v = cx.to_rust_string(v)?;
                    return Err(errors::throw_with(
                        cx,
                        Code::ParseArgsUnexpectedPositional,
                        &[&v],
                    ));
                }
                push(cx, rest, v)?;
            }
            Kind::End => {}
        }
    }
    let proto: Vec<u16> = "__proto__".encode_utf16().collect();
    for (i, option) in known.iter().enumerate() {
        let v = cx
            .dense_element(defaults, i as u64)
            .unwrap_or(Local::undefined());
        if v.is_undefined() || option.name == proto {
            continue;
        }
        let name = cx.new_string_utf16(&option.name)?;
        let key = cx.to_property_key(name)?;
        if cx.get(found, key)?.is_undefined() {
            cx.set(found, key, v, true)?;
        }
    }
    let result = cx.new_object();
    cx.put(result, "values", found)?;
    cx.put(result, "positionals", rest)?;
    if on(wants_tokens) {
        let tokens = shown(cx, &tokens, values)?;
        cx.put(result, "tokens", tokens)?;
    }
    Ok(result.into())
}

struct Rules {
    strict: bool,
    positionals: bool,
    negative: bool,
}

/// Appends `v` to an Array of ours.
pub(super) fn push<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    v: impl Into<Local<'s>>,
) -> JsResult<()> {
    let n = cx.array_length(list).unwrap_or(0);
    cx.create_data_property_index_or_throw(list, n, v)
}

/// `getMainArgs()`: `process.argv` behind the program, and its file if there is one.
fn main_args<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let k = keep::of_global(cx)?;
    let process = get(cx, k, "node:process")?;
    let argv = js::get(cx, process, "argv")?;
    let from = if shared(cx)?.proc.is_eval { 1 } else { 2 };
    let out = cx.new_array();
    let argv = cx.to_object(argv)?;
    for i in from..length(cx, argv)? {
        let v = cx.get_index(argv, i)?;
        push(cx, out, v)?;
    }
    Ok(out.into())
}

fn length<'s>(cx: &mut Cx<'s>, list: Local<'s, JsObject>) -> JsResult<u64> {
    let n = cx.get(list, "length")?;
    cx.to_length(n)
}

/// The checks of `options`, and what the rest of the steps reads of it. `defaults`: gets the default of each option.
fn known_options<'s>(
    cx: &mut Cx<'s>,
    options: Local<'s>,
    defaults: Local<'s, JsArray>,
) -> JsResult<Vec<Known>> {
    let options = cx.to_object(options)?;
    let names = inspect::own_enumerable_string_keys(cx, options)?;
    let mut known = Vec::new();
    for i in 0..cx.array_length(names).unwrap_or(0) {
        cx.poll_interrupt()?;
        let name = cx.get_index(names, i)?;
        let key = cx.to_property_key(name)?;
        let option = cx.get(options, key)?;
        let name = cx.to_string(name)?;
        let shown = format!("options.{}", cx.to_rust_string(name)?);
        validate::object(cx, option, shown.as_str().into(), 0)?;
        let ty = own(cx, option, "type")?;
        let is = |cx: &mut Cx<'s>, text| {
            let text = cx.key(text).value();
            cx.is_strictly_equal(ty, text)
        };
        let is_string = is(cx, "string");
        if !is_string && !is(cx, "boolean") {
            let name = format!("{shown}.type");
            let want = ["('string|boolean')".into()];
            return Err(no_type(cx, &name, &want, ty));
        }
        let has = |cx: &mut Cx<'s>, name| {
            let o = cx.to_object(option)?;
            cx.has_own_property(o, name)
        };
        let mut short = None;
        if has(cx, "short")? {
            let v = js::get(cx, option, "short")?;
            let name = format!("{shown}.short");
            validate::string(cx, v, name.as_str().into())?;
            let text = match v.as_string() {
                Some(s) => units(cx, s)?,
                None => Vec::new(),
            };
            let [unit] = text[..] else {
                let reason = "must be a single character".into();
                return Err(errors::invalid_arg_value(
                    cx,
                    &name.as_str().into(),
                    v,
                    &reason,
                ));
            };
            short = Some(unit);
        }
        let multiple = own(cx, option, "multiple")?;
        if has(cx, "multiple")? {
            let name = format!("{shown}.multiple");
            validate::boolean(cx, multiple, name.as_str().into())?;
        }
        let multiple = cx.to_boolean(multiple);
        let default = own(cx, option, "default")?;
        if !default.is_undefined() {
            check_default(
                cx,
                default,
                &format!("{shown}.default"),
                (is_string, multiple),
            )?;
        }
        push(cx, defaults, default)?;
        known.push(Known {
            name: units(cx, name)?,
            is_string,
            short,
            multiple,
        });
    }
    Ok(known)
}

/// `validateUnion`: the text has no "of type", as that of node.
fn no_type<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    want: &[errors::Word<'_>],
    v: Local<'s>,
) -> ep9_vm::Throw {
    errors::invalid_arg_type(cx, &name.into(), want, v)
}

fn check_default<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: &str,
    (is_string, multiple): (bool, bool),
) -> JsResult<()> {
    let one = |cx: &mut Cx<'s>, v, name: &str| match is_string {
        true => validate::string(cx, v, name.into()),
        false => validate::boolean(cx, v, name.into()),
    };
    if !multiple {
        return one(cx, v, name);
    }
    validate::array(cx, v, name.into())?;
    let list = cx.to_object(v)?;
    let mut i = 0;
    while i < length(cx, list)? {
        let v = cx.get_index(list, i)?;
        one(cx, v, &format!("{name}[{i}]"))?;
        i += 1;
    }
    Ok(())
}

/// `argsToTokens`: `values` gets the value of each token.
fn split<'s>(
    cx: &mut Cx<'s>,
    args: Local<'s>,
    known: &[Known],
    values: Local<'s, JsArray>,
) -> JsResult<Vec<Token>> {
    let args = cx.to_object(args)?;
    let count = length(cx, args)?;
    // (`ArrayPrototypeSlice`)
    let list = cx.new_array();
    for i in 0..count {
        let v = cx.get_index(args, i)?;
        push(cx, list, v)?;
    }
    let item = |cx: &Cx<'s>, i| cx.dense_element(list, i).unwrap_or(Local::undefined());
    let mut out: Vec<Token> = Vec::new();
    // What `-abc` became; it comes before the rest.
    let mut group: VecDeque<Vec<u16>> = VecDeque::new();
    let mut expanded = 0usize;
    let (mut at, mut index) = (0u64, -1i32);
    while !group.is_empty() || at < count {
        cx.poll_interrupt()?;
        let (arg, v) = match group.pop_front() {
            Some(arg) => {
                let v = cx.new_string_utf16(&arg)?;
                (arg, v.into())
            }
            None => {
                let v = item(cx, at);
                at += 1;
                if v.is_undefined_or_null() {
                    let what = if v.is_null() { "null" } else { "undefined" };
                    let text = format!("Cannot read properties of {what} (reading 'length')");
                    return Err(cx.throw_type_error(&text));
                }
                let arg = match v.as_string() {
                    Some(s) => units(cx, s)?,
                    None => Vec::new(),
                };
                (arg, v)
            }
        };
        match expanded {
            0 => index += 1,
            _ => expanded -= 1,
        }
        let mut add = |cx: &mut Cx<'s>, kind, index, v: Local<'s>| {
            out.push(Token { kind, index });
            push(cx, values, v)
        };
        let undefined = Local::undefined();
        if arg == [DASH, DASH] {
            add(cx, Kind::End, index, undefined)?;
            while let Some(arg) = group.pop_front() {
                index += 1;
                let v = cx.new_string_utf16(&arg)?;
                add(cx, Kind::Positional, index, v.into())?;
            }
            for i in at..count {
                index += 1;
                let v = item(cx, i);
                add(cx, Kind::Positional, index, v)?;
            }
            break;
        }
        if let [DASH, first, rest @ ..] = &arg[..]
            && *first != DASH
            && !rest.is_empty()
        {
            let (name, is_string) = long_of(known, *first);
            if is_string {
                // -fFILE
                let v = cx.new_string_utf16(rest)?;
                let (raw, inline) = (vec![DASH, *first], Some(true));
                add(cx, Kind::Option { name, raw, inline }, index, v.into())?;
                continue;
            }
            // -abfFILE is -a -b -fFILE
            let mut parts = Vec::new();
            let mut letters = arg.get(1..).unwrap_or_default();
            while let [short, rest @ ..] = letters {
                if long_of(known, *short).1 && !rest.is_empty() {
                    parts.push([&[DASH], letters].concat());
                    break;
                }
                parts.push(vec![DASH, *short]);
                letters = rest;
            }
            expanded = parts.len();
            for part in parts.into_iter().rev() {
                group.push_front(part);
            }
            continue;
        }
        if let [DASH, DASH, first, rest @ ..] = &arg[..]
            && let Some(n) = rest.iter().position(|&u| u == EQUALS)
            && let (name, [_, value @ ..]) = rest.split_at(n)
        {
            // --foo=bar
            let v = cx.new_string_utf16(value)?;
            let (name, inline) = ([&[*first], name].concat(), Some(true));
            let raw = [&[DASH, DASH], &name[..]].concat();
            add(cx, Kind::Option { name, raw, inline }, index, v.into())?;
            continue;
        }
        let option = match &arg[..] {
            [DASH, DASH, name @ ..] => {
                (!name.is_empty()).then(|| (name.to_vec(), takes_value(known, name)))
            }
            [DASH, short] => Some(long_of(known, *short)),
            _ => None,
        };
        if let Some((name, is_string)) = option {
            // (the next argument, also one that looks like an option)
            let mut next = undefined;
            if is_string {
                if let Some(part) = group.pop_front() {
                    next = cx.new_string_utf16(&part)?.into();
                } else if at < count && !item(cx, at).is_undefined_or_null() {
                    next = item(cx, at);
                    at += 1;
                }
            }
            let has = !next.is_undefined();
            let inline = has.then_some(false);
            add(
                cx,
                Kind::Option {
                    name,
                    raw: arg,
                    inline,
                },
                index,
                next,
            )?;
            if has {
                index += 1;
            }
            continue;
        }
        add(cx, Kind::Positional, index, v)?;
    }
    Ok(out)
}

fn no_value(cx: &mut Cx<'_>, text: &str) -> ep9_vm::Throw {
    errors::throw_with(cx, Code::ParseArgsInvalidOptionValue, &[text])
}

/// `no-foo` ─► `foo`, for a token that says no.
fn said_no(name: &[u16]) -> Option<&[u16]> {
    let no: [u16; 3] = [b'n'.into(), b'o'.into(), DASH];
    name.strip_prefix(&no[..])
}

/// `checkOptionUsage`
fn check_usage<'s>(
    cx: &mut Cx<'s>,
    known: &[Known],
    rules: &Rules,
    (name, raw): (&[u16], &[u16]),
    v: Local<'s>,
) -> JsResult<()> {
    let option = find(known, name).or_else(|| {
        let positive = said_no(name).filter(|_| rules.negative)?;
        find(known, positive).filter(|k| !k.is_string)
    });
    let Some(option) = option else {
        let mut message = Text::new();
        message.push("Unknown option '");
        message.push_units(raw);
        message.push("'");
        if rules.positionals {
            message.push(
                ". To specify a positional argument starting with a '-', place it at the end of the command \
                 after '--', as in '-- ",
            );
            message.push(&crate::node::vm::quoted_units(raw.iter().copied()));
        }
        return Err(errors::throw(cx, Code::ParseArgsUnknownOption, message));
    };
    let name = text(&option.name);
    let shown = match option.short {
        Some(short) => format!("-{}, --{name}", text(&[short])),
        None => format!("--{name}"),
    };
    if option.is_string && !v.is_string() {
        return Err(no_value(
            cx,
            &format!("Option '{shown} <value>' argument missing"),
        ));
    }
    if !option.is_string && !v.is_undefined_or_null() {
        return Err(no_value(
            cx,
            &format!("Option '{shown}' does not take an argument"),
        ));
    }
    Ok(())
}

/// `checkOptionLikeValue`
fn check_look<'s>(
    cx: &mut Cx<'s>,
    (name, raw): (&[u16], &[u16]),
    inline: Option<bool>,
    v: Local<'s>,
) -> JsResult<()> {
    let Some(s) = v.as_string().filter(|_| inline != Some(true)) else {
        return Ok(());
    };
    let v = units(cx, s)?;
    if v.len() < 2 || v.first() != Some(&DASH) {
        return Ok(());
    }
    let (name, short) = (text(name), text(raw));
    let example = match short.starts_with("--") {
        true => format!("'{short}=-XYZ'"),
        false => format!("'--{name}=-XYZ' or '{short}-XYZ'"),
    };
    let text = format!(
        "Option '{short}' argument is ambiguous.\nDid you forget to specify the option argument for '{short}'?\n\
         To specify an option argument starting with a dash use {example}."
    );
    Err(no_value(cx, &text))
}

/// `storeOption`: it also gives the token the name without `no-`.
fn store<'s>(
    cx: &mut Cx<'s>,
    known: &[Known],
    rules: &Rules,
    name: &mut Vec<u16>,
    v: Local<'s>,
    values: Local<'s, JsObject>,
) -> JsResult<()> {
    if name.iter().copied().eq("__proto__".encode_utf16()) {
        return Ok(());
    }
    let mut v = v;
    if v.is_undefined()
        && rules.negative
        && let Some(positive) = said_no(name)
    {
        *name = positive.to_vec();
        v = Local::boolean(false);
    }
    if v.is_undefined_or_null() {
        v = Local::boolean(true);
    }
    let text = cx.new_string_utf16(name)?;
    let key = cx.to_property_key(text)?;
    if !find(known, name).is_some_and(|k| k.multiple) {
        return cx.set(values, key, v, true).map(|_| ());
    }
    match cx.get(values, key)?.as_array() {
        Some(list) => push(cx, list, v),
        None => {
            let list = cx.new_array();
            push(cx, list, v)?;
            cx.set(values, key, list, true).map(|_| ())
        }
    }
}

/// The objects of `tokens`.
fn shown<'s>(
    cx: &mut Cx<'s>,
    tokens: &[Token],
    values: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsArray>> {
    let out = cx.new_array();
    for (i, token) in tokens.iter().enumerate() {
        cx.poll_interrupt()?;
        let v = cx
            .dense_element(values, i as u64)
            .unwrap_or(Local::undefined());
        let o = cx.new_object();
        let kind = match token.kind {
            Kind::Option { .. } => "option",
            Kind::Positional => "positional",
            Kind::End => "option-terminator",
        };
        let kind = cx.key(kind).value();
        cx.put(o, "kind", kind)?;
        if let Kind::Option { name, raw, .. } = &token.kind {
            let (name, raw) = (cx.new_string_utf16(name)?, cx.new_string_utf16(raw)?);
            cx.put(o, "name", name)?;
            cx.put(o, "rawName", raw)?;
        }
        cx.put(o, "index", Local::int32(token.index))?;
        if !matches!(token.kind, Kind::End) {
            cx.put(o, "value", v)?;
        }
        if let Kind::Option { inline, .. } = &token.kind {
            let inline = inline.map_or(Local::undefined(), Local::boolean);
            cx.put(o, "inlineValue", inline)?;
        }
        push(cx, out, o)?;
    }
    Ok(out)
}

// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/internal/util/inspect.js (inspectDefaultOptions,
// inspect.defaultOptions, inspect.custom, inspect.colors with defineColorAlias, inspect.styles,
// stylizeWithColor, stylizeNoColor, and cross-context stylize wrapper), v24.22.1. MIT
// (THIRD-PARTY-LICENSE, "Node.js").

//! The JS-visible glue of `util.inspect` and the internal record `K.mods["ep9:inspect"]`
//! (replaces `node/lib/inspect.js`).
//!
//! All color, alias and style tables are stored as packed `\0`-delimited strings with zero static
//! pointer relocations.

use ep9_vm::{
    Args, Cx, HostFn, HostTable, IntrinsicId, JsObject, JsResult, Local, PropValue,
    PropertyDescriptor,
};

use super::util_inspect_fn;
use crate::node::errors;

/// Packed names of the 44 enumerable `util.inspect.colors` entries in node's exact order.
pub(super) const COLOR_NAMES: &str = "\
reset\0bold\0dim\0italic\0underline\0blink\0inverse\0hidden\0strikethrough\0doubleunderline\0\
black\0red\0green\0yellow\0blue\0magenta\0cyan\0white\0\
bgBlack\0bgRed\0bgGreen\0bgYellow\0bgBlue\0bgMagenta\0bgCyan\0bgWhite\0\
framed\0overlined\0\
gray\0redBright\0greenBright\0yellowBright\0blueBright\0magentaBright\0cyanBright\0whiteBright\0\
bgGray\0bgRedBright\0bgGreenBright\0bgYellowBright\0bgBlueBright\0bgMagentaBright\0bgCyanBright\0bgWhiteBright";

/// The `[open, close]` numeric pair for each entry of [`COLOR_NAMES`].
pub(super) const COLOR_CODES: [(u8, u8); 44] = [
    (0, 0),
    (1, 22),
    (2, 22),
    (3, 23),
    (4, 24),
    (5, 25),
    (7, 27),
    (8, 28),
    (9, 29),
    (21, 24),
    (30, 39),
    (31, 39),
    (32, 39),
    (33, 39),
    (34, 39),
    (35, 39),
    (36, 39),
    (37, 39),
    (40, 49),
    (41, 49),
    (42, 49),
    (43, 49),
    (44, 49),
    (45, 49),
    (46, 49),
    (47, 49),
    (51, 54),
    (53, 55),
    (90, 39),
    (91, 39),
    (92, 39),
    (93, 39),
    (94, 39),
    (95, 39),
    (96, 39),
    (97, 39),
    (100, 49),
    (101, 49),
    (102, 49),
    (103, 49),
    (104, 49),
    (105, 49),
    (106, 49),
    (107, 49),
];

/// Packed `target=alias` pairs of the 12 non-enumerable `util.inspect.colors` aliases in node's order.
pub(super) const COLOR_ALIASES: &str = "\
gray=grey\0gray=blackBright\0bgGray=bgGrey\0bgGray=bgBlackBright\0dim=faint\0\
strikethrough=crossedout\0strikethrough=strikeThrough\0strikethrough=crossedOut\0\
hidden=conceal\0inverse=swapColors\0inverse=swapcolors\0doubleunderline=doubleUnderline";

/// Packed `style=color` pairs of `util.inspect.styles` in node's exact order.
const STYLES: &str = "\
special=cyan\0number=yellow\0bigint=yellow\0boolean=yellow\0undefined=grey\0\
null=bold\0string=green\0symbol=green\0date=magenta\0regexp=red\0module=underline";

fn inspect_fn_table(t: &mut HostTable) {
    t.file("node:internal/util/inspect");
    t.function_class("inspect", 2, util_inspect_fn);
}

/// Looks up a built-in host function directly from `ep9_builtins::TABLE` so user monkeypatching
/// before the first `require('util')` cannot hijack node's primordials.
pub(super) fn builtin_host_fn(target: IntrinsicId, name: &str) -> Option<(HostFn, u32)> {
    ep9_builtins::TABLE.modules.iter().find_map(|module| {
        let on = module.props.iter().filter(|on| on.target == target);
        on.flat_map(|on| on.props).find_map(|p| {
            let PropValue::Builtin(i) = p.value else {
                return None;
            };
            let def = module.defs.get(usize::from(i))?;
            (def.name == name).then_some((def.f, def.length))
        })
    })
}

/// Makes the record `K.mods["ep9:inspect"]` (replaces `lib/inspect.js`).
/// `defaults` (behind `inspect.defaultOptions`) and `primordials` (5 table-backed builtins +
/// startup-captured `Object.prototype.toString`) are initialized lazily on first access.
pub(crate) fn make_inspect_record<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let inspect_fn = cx.new_host_class(inspect_fn_table, Local::undefined(), None)?;

    // Capture `Object.prototype.toString` now (VM block 0 builtin; user code could patch it
    // after `require('util')`). The other 5 primordials come from immutable `ep9_builtins::TABLE`.
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let obj_to_string = cx.get(obj_proto, "toString")?;

    // Internal record `K.mods["ep9:inspect"]`: field 0 = `inspect`, field 1 = `defaults`
    // (undefined until `util.inspect.defaultOptions` is read/written, matching `field_at(..., 1)`
    // in `node/console.rs`).
    let rec = cx.new_object_with_proto(Local::null());
    cx.create_data_property_or_throw(rec, "inspect", inspect_fn)?;
    cx.create_data_property_or_throw(rec, "defaults", Local::undefined())?;

    // 1. `inspect.custom = Symbol.for('nodejs.util.inspect.custom')`.
    let custom_name = cx.new_string("nodejs.util.inspect.custom")?;
    let custom_sym = cx.symbol_for(custom_name)?;
    cx.create_data_property_or_throw(inspect_fn, "custom", custom_sym)?;

    // 2. `inspect.defaultOptions` accessor (non-enumerable, non-configurable; get/set named
    // "get"/"set"); lazily creates and caches the sealed 12-option `defaults` object in `rec`.
    let get_defaults = cx.new_builtin_closure(default_options_get, "get", 0, rec);
    let set_defaults = cx.new_builtin_closure(default_options_set, "set", 1, rec);
    cx.define_property_or_throw(
        inspect_fn,
        "defaultOptions",
        PropertyDescriptor {
            value: None,
            get: Some(get_defaults.into()),
            set: Some(set_defaults.into()),
            writable: None,
            enumerable: Some(false),
            configurable: Some(false),
        },
    )?;

    // 3. `inspect.colors` (null prototype, 44 enumerable pairs + 12 non-enumerable alias accessors).
    let colors = cx.new_object_with_proto(Local::null());
    for (name, (open, close)) in COLOR_NAMES.split('\0').zip(COLOR_CODES) {
        let pair = cx.create_array_from_list(&[
            Local::int32(i32::from(open)),
            Local::int32(i32::from(close)),
        ])?;
        cx.create_data_property_or_throw(colors, name, pair)?;
    }
    for entry in COLOR_ALIASES.split('\0') {
        if let Some((target, alias)) = entry.split_once('=') {
            let target_key = cx.key(target).value();
            let get = cx.new_builtin_closure(color_alias_get, "get", 0, target_key);
            let set = cx.new_builtin_closure(color_alias_set, "set", 1, target_key);
            cx.define_property_or_throw(
                colors,
                alias,
                PropertyDescriptor {
                    value: None,
                    get: Some(get.into()),
                    set: Some(set.into()),
                    writable: None,
                    enumerable: Some(false),
                    configurable: Some(true),
                },
            )?;
        }
    }
    cx.create_data_property_or_throw(inspect_fn, "colors", colors)?;

    // 4. `inspect.styles` (null prototype, 11 enumerable string entries).
    let styles = cx.new_object_with_proto(Local::null());
    for entry in STYLES.split('\0') {
        if let Some((style, color)) = entry.split_once('=') {
            let color_s = cx.new_string(color)?;
            cx.create_data_property_or_throw(styles, style, color_s)?;
        }
    }
    cx.create_data_property_or_throw(inspect_fn, "styles", styles)?;

    // 5. `stylizeNoColor`, `stylizeWithColor`, and lazy `primordials`.
    let stylize_no_color =
        cx.new_builtin_closure(stylize_no_color_fn, "stylizeNoColor", 1, Local::undefined());
    let stylize_with_color =
        cx.new_builtin_closure(stylize_with_color_fn, "stylizeWithColor", 2, inspect_fn);
    cx.create_data_property_or_throw(rec, "stylizeNoColor", stylize_no_color)?;
    cx.create_data_property_or_throw(rec, "stylizeWithColor", stylize_with_color)?;

    // Store `[cached_primordials, obj_to_string]` in closure data so `primordials_get` caches the
    // table without redefining `rec.primordials` (keeping `rec` in fast shape so `field_at(..., 1)`
    // for `rec.defaults` in `node/console.rs` never degrades to dictionary lookup).
    let prim_data = cx.new_record(&[Local::undefined(), obj_to_string]);
    let get_prim = cx.new_builtin_closure(primordials_get, "get", 0, prim_data);
    cx.define_property_or_throw(
        rec,
        "primordials",
        PropertyDescriptor {
            value: None,
            get: Some(get_prim.into()),
            set: None,
            writable: None,
            enumerable: Some(true),
            configurable: Some(true),
        },
    )?;
    Ok(rec.into())
}

/// Lazily builds the sealed `inspectDefaultOptions` object on first `defaultOptions` get/set.
#[cold]
#[inline(never)]
fn get_or_init_defaults<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    if let Some(d) = cx.get(rec, "defaults")?.as_object() {
        return Ok(d);
    }
    let defaults = cx.new_object();
    let default_entries: [(&str, Local<'s>); 12] = [
        ("showHidden", Local::boolean(false)),
        ("depth", Local::int32(2)),
        ("colors", Local::boolean(false)),
        ("customInspect", Local::boolean(true)),
        ("showProxy", Local::boolean(false)),
        ("maxArrayLength", Local::int32(100)),
        ("maxStringLength", Local::int32(10000)),
        ("breakLength", Local::int32(80)),
        ("compact", Local::int32(3)),
        ("sorted", Local::boolean(false)),
        ("getters", Local::boolean(false)),
        ("numericSeparator", Local::boolean(false)),
    ];
    for (k, v) in default_entries {
        cx.define_property_or_throw(defaults, k, PropertyDescriptor::data(v, true, true, false))?;
    }
    cx.prevent_extensions(defaults)?;
    cx.put(rec, "defaults", defaults)?;
    Ok(defaults)
}

#[cold]
#[inline(never)]
fn primordials_get<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(data) = cx.closure_data(args.callee()).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: primordials state missing"));
    };
    if let Some(cached) = cx.dense_element(data, 0)
        && !cached.is_undefined()
    {
        return Ok(cached);
    }
    let obj_to_string = cx.dense_element(data, 1).unwrap_or(Local::undefined());
    let p = make_primordials(cx, obj_to_string)?;
    super::set_slot(cx, data, 0, p.into())?;
    Ok(p.into())
}

/// Captures the 6 built-in primordials used by `inspect.rs`, `console.rs` and `console_state.rs`.
fn make_primordials<'s>(
    cx: &mut Cx<'s>,
    obj_to_string: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let p = cx.new_object_with_proto(Local::null());
    let from_table: [(&str, IntrinsicId, &str); 5] = [
        ("NumberParseInt", IntrinsicId::Number, "parseInt"),
        ("NumberParseFloat", IntrinsicId::Number, "parseFloat"),
        ("JSONStringify", IntrinsicId::Json, "stringify"),
        ("ArrayPrototypeSort", IntrinsicId::ArrayPrototype, "sort"),
        ("ObjectKeys", IntrinsicId::Object, "keys"),
    ];
    for (key, target, name) in from_table {
        let func = match builtin_host_fn(target, name) {
            Some((f, len)) => cx
                .new_builtin_closure(f, name, len, Local::undefined())
                .into(),
            None => {
                let obj = cx.intrinsic(target);
                cx.get(obj, name)?
            }
        };
        cx.create_data_property_or_throw(p, key, func)?;
    }
    cx.create_data_property_or_throw(p, "ObjectPrototypeToString", obj_to_string)?;
    Ok(p)
}

fn default_options_get<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(rec) = cx.closure_data(args.callee()).as_object() else {
        return Err(cx.throw_type_error("ep9_rt: defaultOptions record missing"));
    };
    Ok(get_or_init_defaults(cx, rec)?.into())
}

fn default_options_set<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let options = args.get(0);
    if options.is_null()
        || !options.is_object()
        || options.is_callable()
        || cx.is_array_or_throw(options)?
    {
        return Err(errors::invalid_arg_type(
            cx,
            &"options".into(),
            &["Object".into()],
            options,
        ));
    }
    let Some(rec) = cx.closure_data(args.callee()).as_object() else {
        return Err(cx.throw_type_error("ep9_rt: defaultOptions record missing"));
    };
    let defaults = get_or_init_defaults(cx, rec)?;
    let Some(opts_obj) = options.as_object() else {
        return Ok(defaults.into());
    };
    // Exact Object.assign(inspectDefaultOptions, options) steps (string + symbol own enumerable keys).
    let keys = cx.own_property_keys(opts_obj)?;
    let len = cx.array_length(keys).unwrap_or(0);
    for i in 0..len {
        let k = cx.get_index(keys, i)?;
        let key = cx.to_property_key(k)?;
        if cx
            .get_own_property(opts_obj, key)?
            .is_some_and(|d| d.enumerable == Some(true))
        {
            let v = cx.get(opts_obj, key)?;
            cx.put(defaults, key, v)?;
        }
    }
    Ok(defaults.into())
}

pub(super) fn color_alias_get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let target = cx.closure_data(args.callee());
    let key = cx.to_property_key(target)?;
    cx.get_v(this, key)
}

fn color_alias_set<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let target = cx.closure_data(args.callee());
    let key = cx.to_property_key(target)?;
    cx.put(this, key, args.get(0))?;
    Ok(Local::undefined())
}

fn stylize_no_color_fn<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(args.get(0))
}

/// `stylizeWithColor(str, styleType)` (`lib/internal/util/inspect.js`): reads `inspect.styles`
/// and `inspect.colors` dynamically at each call and preserves lone surrogates.
fn stylize_with_color_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let str_arg = args.get(0);
    let style_type = args.get(1);
    let inspect = cx.closure_data(args.callee());
    let styles = cx.get_v(inspect, "styles")?;
    if styles.is_undefined_or_null() {
        return Err(cx.throw_type_error(if styles.is_null() {
            "Cannot read properties of null"
        } else {
            "Cannot read properties of undefined"
        }));
    }
    let style_key = cx.to_property_key(style_type)?;
    let style = cx.get_v(styles, style_key)?;
    if !style.is_undefined() {
        let colors = cx.get_v(inspect, "colors")?;
        if colors.is_undefined_or_null() {
            return Err(cx.throw_type_error(if colors.is_null() {
                "Cannot read properties of null"
            } else {
                "Cannot read properties of undefined"
            }));
        }
        let color_key = cx.to_property_key(style)?;
        let color = cx.get_v(colors, color_key)?;
        if !color.is_undefined() {
            let v0 = cx.get_v(color, "0")?;
            let c0 = cx.to_string(v0)?;
            let str_s = cx.to_string(str_arg)?;
            let v1 = cx.get_v(color, "1")?;
            let c1 = cx.to_string(v1)?;
            let esc = cx.new_string("\u{001b}[")?;
            let m = cx.new_string("m")?;
            return Ok(cx.concat_all(&[esc, c0, m, str_s, esc, c1, m])?.into());
        }
    }
    Ok(str_arg)
}

/// Cross-context `stylize` wrapper (`getUserOptions` in `lib/internal/util/inspect.js`):
/// null-prototype function that calls `stylize(value, flavour)`, converts to string, and falls
/// back to `value` if either throws.
pub(crate) fn make_cross_stylize<'s>(
    cx: &mut Cx<'s>,
    stylize: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let f = cx.new_builtin_closure(cross_stylize_fn, "", 2, stylize);
    cx.set_prototype_of(f, Local::null())?;
    Ok(f.into())
}

fn cross_stylize_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let value = args.get(0);
    let flavour = args.get(1);
    let stylize = cx.closure_data(args.callee());
    let res = match cx.call(stylize, Local::undefined(), &[value, flavour]) {
        Ok(v) => cx.to_string(v),
        Err(t) => Err(t),
    };
    match res {
        Ok(s) => Ok(s.into()),
        Err(t) => {
            cx.catch_exception(t)?;
            Ok(value)
        }
    }
}

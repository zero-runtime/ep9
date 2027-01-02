//! The `util.inspect` of `console` and `node:util` (lane L5 design section 8: a small inspect
//! in stage 3; node's options and `util.inspect.custom` in stage 4, map M4 S4 RT-NODE-B).
//! Written for ep9 from node's documented output; its rules follow node v24.22.1
//! `lib/internal/util/inspect.js` (MIT, `THIRD-PARTY-LICENSE`): `formatValue`, `formatRaw`,
//! `formatProperty`, `formatPrimitive`, `formatNumber`, `formatError` (in part),
//! `getUserOptions`, `getConstructorName`, `addPrototypeProperties`, `getPrefix`,
//! `formatArrayBuffer`, `formatExtraProperties`, `reduceToSingleString`, `groupArrayElements`,
//! `isBelowBreakLength` and the 2 ** 27 budget of `formatRaw`.
//!
//! | Value | Form |
//! |---|---|
//! | string (nested), number, bigint, symbol | `'a'`, `-0`, `1n`, `Symbol(x)`; a long string with line breaks is split at them |
//! | array, typed array | `[ 1, 2 ]`, `Foo(2) [ 1, 2 ]`, `Uint8Array(2) [ 1, 2 ]`, a run of holes as one `<n empty items>` entry, `... n more items` |
//! | object | `{ a: 1, 'b-c': 2, Symbol(s): 3 }`, `Foo {}`, `Foo [tag] {}`, `[Object: null prototype] {}`, `Object <[Object: null prototype] {}> {}`, `[Getter]` |
//! | ArrayBuffer, SharedArrayBuffer, DataView | `ArrayBuffer { [Uint8Contents]: <01 02>, [byteLength]: 2 }`, `DataView { [byteLength]: 2, [byteOffset]: 0, [buffer]: ... }` |
//! | function, class | `[Function: f]`, `[AsyncFunction: f]`, `[class A extends B]` |
//! | Map, Set, Promise, WeakMap, WeakSet | `Map(1) { 'a' => 1 }`, `Set(1) { 1 }`, `Promise { <pending> }`, `WeakMap { <items unknown> }` |
//! | boxed primitive | `[Number: 1]`, `[String: 'a']`, `[Boolean: true]`, `[BigInt: 1n]`, `[Symbol: Symbol(a)]` |
//! | Error (and an object that inherits from `Error.prototype`) | its `stack` (`[Error: m]` if the stack has no frames, node's `improveStack` head; a stack that is not a string as node's `getStackString` prints it, with no depth limit; `[object Error]` if that throws), then its own keys and `[cause]` |
//! | Date, RegExp | `toISOString()`, the regexp text |
//! | deeper than the depth | `[Object]`, `[Array]`, `[Foo]` |
//! | a cycle | `<ref *1> { a: [Circular *1] }` |
//! | an object with a `[util.inspect.custom]` function | the function's result (a string as is; any other value inspected) |
//!
//! The options ([`Options`]) are node's: `showHidden` (the keys that are not enumerable, as
//! `[key]`), `depth` (null: no limit), `colors` (`util.inspect.styles` and `.colors`, through
//! the `stylizeWithColor` of `node/util/inspect_glue.rs`), `customInspect`, `maxArrayLength`,
//! `maxStringLength`, `breakLength`, `compact`, `sorted`, `getters`, `numericSeparator` and a
//! `stylize` function. `console` reads them from `util.inspect.defaultOptions` once `node:util`
//! (the record `K.mods["ep9:inspect"]`) exists, else it uses node's defaults; nothing is made at
//! startup.
//!
//! A custom inspect function is called as node's `formatValue` calls it: with `this` the value,
//! the depth left (`depth - recurseTimes`, or null), node's options object (`getUserOptions`:
//! `stylize` and the 12 options, then the keys of the caller's options; for a value that is not
//! an instance of this realm's `Object`, a null-prototype copy with the primitive values only
//! and a `stylize` that catches throws) and `util.inspect` itself. Not for `util.inspect` as the
//! function, nor for an object that is the `prototype` of its own `constructor`. The first call
//! makes the record (`node/util/inspect_glue.rs`).
//!
//! A proxy is shown as its target, with no trap ([`Inspector::object`]); with `showProxy` as
//! `Proxy [ target, handler ]`.
//!
//! Not here yet (gaps, G): the entries of a Map or Set iterator, a module namespace and an `arguments` object (no kind
//! read: route W6-HOOKS), the name of the constructor that made a null-prototype object (V8's
//! map constructor: route W6-HOOKS), node's `wellKnownPrototypes` table (the same names unless
//! a built-in prototype's `constructor` is changed), and node's stack-frame lines (`... n lines
//! matching cause`, the colors of node's core frames). After a throw that node catches (the
//! value of a getter with `getters`, a stack value), node keeps the indentation and the
//! `seen` list as they were at the throw; ep9 restores them (so the lines after it can have
//! other spaces). Text is built as Rust strings: a huge output costs a copy at each level
//! (node's V8 ropes do not).
//!
//! The objects on the path (for cycles) are in one scratch list made at the start with a fixed
//! size (a scratch list takes a push only while it is the innermost one), so no `Local` goes
//! into Rust heap memory (H40 rule 3). An error whose `stack` is not a string gets a list of
//! `MAX_PATH` slots for its stack value (node formats that value with no depth limit).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Cx, IntrinsicId, IteratorPart, JsObject, JsResult, JsString, Local, ObjectClass, PrimitiveType,
    PromiseState, ScratchList,
};

use super::util::types::{is_arguments_like, is_namespace_like};
use crate::keep;
use crate::web::is_url;

/// The `K.mods` key of the record of `node/util/inspect_glue.rs`: `{ inspect, defaults,
/// stylizeNoColor, stylizeWithColor, primordials }`. Not a module id.
pub(crate) const RECORD: &str = "ep9:inspect";

/// The most objects on the path that this inspector tracks (a deeper one prints as at the
/// depth limit).
const MAX_PATH: usize = 1000;
/// node's `kMinLineLength`.
const MIN_LINE_LENGTH: usize = 16;

/// node's option names, in the order of `inspectDefaultOptions` (and of `getUserOptions`).
pub(crate) const OPTION_NAMES: [&str; 12] = [
    "showHidden",
    "depth",
    "colors",
    "customInspect",
    "showProxy",
    "maxArrayLength",
    "maxStringLength",
    "breakLength",
    "compact",
    "sorted",
    "getters",
    "numericSeparator",
];
const SHOW_HIDDEN: usize = 0;
const DEPTH: usize = 1;
const COLORS: usize = 2;
const CUSTOM_INSPECT: usize = 3;
const SHOW_PROXY: usize = 4;
const MAX_ARRAY: usize = 5;
const MAX_STRING: usize = 6;
const BREAK_LENGTH: usize = 7;
const COMPACT: usize = 8;
const SORTED: usize = 9;
const GETTERS: usize = 10;
const NUMERIC_SEPARATOR: usize = 11;

/// node's `ctx` of one `util.inspect` call: the 12 option values as JS values, the `stylize`
/// option and the caller's options object (`ctx.userOptions`).
#[derive(Clone, Copy)]
pub(crate) struct Options<'s> {
    raw: [Local<'s>; 12],
    stylize: Option<Local<'s>>,
    user: Option<Local<'s, JsObject>>,
}

impl<'s> Options<'s> {
    /// node's `inspectDefaultOptions` (the constants, before any change by user code).
    fn constants() -> Options<'s> {
        Options {
            raw: [
                Local::boolean(false),
                Local::number(2.0),
                Local::boolean(false),
                Local::boolean(true),
                Local::boolean(false),
                Local::number(100.0),
                Local::number(10000.0),
                Local::number(80.0),
                Local::number(3.0),
                Local::boolean(false),
                Local::boolean(false),
                Local::boolean(false),
            ],
            stylize: None,
            user: None,
        }
    }

    /// A ctx with the values of `util.inspect.defaultOptions` (node's `inspectDefaultOptions`,
    /// which user code can change) once the record exists, else node's constants.
    pub(crate) fn defaults(cx: &mut Cx<'s>) -> JsResult<Options<'s>> {
        let mut o = Options::constants();
        if let Some(record) = record_if_made(cx)? {
            let d = cx.get(record, "defaults")?;
            if let Some(d) = d.as_object() {
                for (i, name) in OPTION_NAMES.iter().enumerate() {
                    let v = cx.get(d, *name)?;
                    o.set(i, v);
                }
            }
        }
        Ok(o)
    }

    fn set(&mut self, i: usize, v: Local<'s>) {
        if let Some(slot) = self.raw.get_mut(i) {
            *slot = v;
        }
    }

    fn get(&self, i: usize) -> Local<'s> {
        self.raw.get(i).copied().unwrap_or(Local::undefined())
    }

    /// The value of the option `name` (one of [`OPTION_NAMES`]; another name: undefined).
    pub(crate) fn named(&self, name: &str) -> Local<'s> {
        OPTION_NAMES
            .iter()
            .position(|n| *n == name)
            .map_or(Local::undefined(), |i| self.get(i))
    }

    /// node's `inspect(value, opts, depth, colors)` with `argc` arguments: the legacy depth and
    /// colors, a boolean `opts` (showHidden), and each own enumerable key of `opts` (an option
    /// name or `stylize`; another key makes `opts` the user options); then `null` limits are
    /// `Infinity`.
    pub(crate) fn from_call(
        cx: &mut Cx<'s>,
        argc: usize,
        opts: Local<'s>,
        depth: Local<'s>,
        colors: Local<'s>,
    ) -> JsResult<Options<'s>> {
        let mut o = Options::defaults(cx)?;
        if argc > 1 {
            if argc > 2 {
                if !depth.is_undefined() {
                    o.set(DEPTH, depth);
                }
                if argc > 3 && !colors.is_undefined() {
                    o.set(COLORS, colors);
                }
            }
            if opts.is_bool() {
                o.set(SHOW_HIDDEN, opts);
            } else if cx.to_boolean(opts) {
                o.apply(cx, opts)?;
            }
        }
        o.finish();
        Ok(o)
    }

    /// The option keys of `opts` (node's loop over `ObjectKeys(opts)`).
    pub(crate) fn apply(&mut self, cx: &mut Cx<'s>, opts: Local<'s>) -> JsResult<()> {
        let obj = cx.to_object(opts)?;
        let keys = own_enumerable_string_keys(cx, obj)?;
        let n = array_length(cx, keys)?;
        for i in 0..n {
            let k = cx.get_index(keys, i)?;
            let name = cx.to_rust_string(k)?;
            if name == "stylize" {
                let v = cx.get(obj, "stylize")?;
                self.stylize = Some(v);
            } else if let Some(idx) = OPTION_NAMES.iter().position(|n| *n == name) {
                let key = cx.to_property_key(k)?;
                let v = cx.get(obj, key)?;
                self.set(idx, v);
            } else if self.user.is_none() {
                self.user = Some(obj);
            }
        }
        Ok(())
    }

    /// `{ ...options, depth: 0, customInspect: false }` (the custom inspection of a Timeout).
    pub(super) fn one_level(&mut self) {
        self.set(DEPTH, Local::int32(0));
        self.set(CUSTOM_INSPECT, Local::boolean(false));
    }

    /// node: `maxArrayLength` and `maxStringLength` of null are `Infinity`.
    pub(crate) fn finish(&mut self) {
        for i in [MAX_ARRAY, MAX_STRING] {
            if self.get(i).is_null() {
                self.set(i, Local::number(f64::INFINITY));
            }
        }
    }
}

/// node's `ctx.compact`.
#[derive(Clone, Copy, PartialEq)]
enum Compact {
    /// `true`: the old single-line form.
    True,
    /// A number: lines up the inner `n` levels.
    Num(f64),
    /// Any other value: one entry per line.
    Other,
}

/// node's `ctx.getters`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Getters {
    Off,
    All,
    Get,
    Set,
}

/// The options read once per call.
#[derive(Clone, Copy)]
struct Parsed {
    show_hidden: bool,
    /// `None`: `depth: null`.
    depth: Option<f64>,
    custom_inspect: bool,
    show_proxy: bool,
    max_array: f64,
    max_string: f64,
    break_length: f64,
    compact: Compact,
    /// 0: not sorted; 1: the default order; 2: the comparator of `raw[SORTED]`.
    sorted: u8,
    getters: Getters,
    numeric_separator: bool,
}

fn parse<'s>(cx: &mut Cx<'s>, o: &Options<'s>) -> JsResult<Parsed> {
    let num = |cx: &mut Cx<'s>, v: Local<'s>| -> JsResult<f64> { cx.to_number(v) };
    let depth = o.get(DEPTH);
    let depth = if depth.is_null() {
        None
    } else {
        Some(num(cx, depth)?)
    };
    let compact = o.get(COMPACT);
    let compact = if compact.as_bool() == Some(true) {
        Compact::True
    } else if let Some(n) = compact.as_number() {
        Compact::Num(n)
    } else {
        Compact::Other
    };
    let sorted = o.get(SORTED);
    let sorted = if !cx.to_boolean(sorted) {
        0
    } else if sorted.as_bool() == Some(true) {
        1
    } else {
        2
    };
    let g = o.get(GETTERS);
    let getters = if g.as_bool() == Some(true) {
        Getters::All
    } else if let Some(s) = g.as_string() {
        match cx.to_rust_string(s)?.as_str() {
            "get" => Getters::Get,
            "set" => Getters::Set,
            _ => Getters::Off,
        }
    } else {
        Getters::Off
    };
    Ok(Parsed {
        show_hidden: cx.to_boolean(o.get(SHOW_HIDDEN)),
        depth,
        custom_inspect: cx.to_boolean(o.get(CUSTOM_INSPECT)),
        show_proxy: cx.to_boolean(o.get(SHOW_PROXY)),
        max_array: num(cx, o.get(MAX_ARRAY))?,
        max_string: num(cx, o.get(MAX_STRING))?,
        break_length: num(cx, o.get(BREAK_LENGTH))?,
        compact,
        sorted,
        getters,
        numeric_separator: cx.to_boolean(o.get(NUMERIC_SEPARATOR)),
    })
}

/// How the elements of a formatted object are joined (node's `kObjectType`, `kArrayExtrasType`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Extras {
    Object,
    Array,
}

/// One entry of node's `ctx.budget`: an indentation and the UTF-16 length made at it.
type LevelLength = (usize, usize);

struct Inspector<'a, 's> {
    /// Slots `0..cap`: the objects on the path; slots `cap..2 * cap`: the objects that a cycle
    /// names (`*1` is slot `cap`).
    roots: &'a ScratchList<'s>,
    cap: usize,
    path_len: usize,
    circular_len: usize,
    indentation: usize,
    /// node's `ctx.currentDepth`; `None`: NaN (set in a stack value, see [`Inspector::nan`]).
    current_depth: Option<usize>,
    /// Inside the stack value of an error (node's `getStackString` calls `formatValue` with no
    /// `recurseTimes`): node's depth is NaN there, so no depth limit applies, a custom inspect
    /// function gets NaN as its depth and no entry list goes on one line.
    nan: bool,
    opts: &'a Options<'s>,
    p: Parsed,
    /// node's `ctx.stylize` when it is not the identity: `stylizeWithColor` (colors) or the
    /// `stylize` option.
    stylize: Option<Local<'s>>,
    colors: bool,
    /// node's `ctx.budget`: the UTF-16 length of the text made so far at each indentation.
    budget: Vec<LevelLength>,
    /// node's `typedArray` argument of `formatValue`: set for the one value of a TypedArray's
    /// extra key; [`Inspector::raw`] takes it.
    typed_buffer: bool,
    /// True when the formatted text carries [`RAW_LONE`] marks for raw lone surrogates (or
    /// literal `U+FFFF` protected alongside them) so JS callers keep exact UTF-16 code units.
    raw_lone: bool,
}

/// `util.inspect(v, { depth })` with the other options from `util.inspect.defaultOptions`
/// (the stage 3 entry point; `event_target.rs` of lane w6-evt calls it).
pub(crate) fn inspect<'s>(cx: &mut Cx<'s>, v: Local<'s>, depth: i32) -> JsResult<String> {
    let mut o = Options::defaults(cx)?;
    o.set(DEPTH, Local::int32(depth));
    o.finish();
    inspect_with(cx, v, &o)
}

/// The text of an uncaught error: no function of the program makes it (`afterInspector` of `lib/internal/errors.js`).
pub(crate) fn inspect_fatal<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    let mut o = Options::defaults(cx)?;
    let depth = o.get(DEPTH).as_number().unwrap_or(f64::INFINITY);
    o.set(DEPTH, Local::number(depth.max(5.0)));
    o.set(CUSTOM_INSPECT, Local::boolean(false));
    o.finish();
    inspect_with(cx, v, &o)
}

/// [`inspect`] as a `JsString`, preserving any lone surrogates from custom inspect results,
/// tags, constructor names or symbols.
pub(crate) fn inspect_js<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    depth: i32,
) -> JsResult<Local<'s, JsString>> {
    let mut o = Options::defaults(cx)?;
    o.set(DEPTH, Local::int32(depth));
    o.finish();
    inspect_with_js(cx, v, &o)
}

/// `util.inspect(v, opts)` with the ctx `o`.
pub(crate) fn inspect_with<'s>(cx: &mut Cx<'s>, v: Local<'s>, o: &Options<'s>) -> JsResult<String> {
    let (out, raw_lone) = inspect_with_raw(cx, v, o)?;
    Ok(if raw_lone {
        decode_raw_lone_lossy(&out)
    } else {
        out
    })
}

/// [`inspect_with`] as a `JsString`, preserving lone surrogates.
pub(crate) fn inspect_with_js<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    o: &Options<'s>,
) -> JsResult<Local<'s, JsString>> {
    let (out, raw_lone) = inspect_with_raw(cx, v, o)?;
    raw_to_js_string(cx, &out, raw_lone)
}

fn inspect_with_raw<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    o: &Options<'s>,
) -> JsResult<(String, bool)> {
    let p = parse(cx, o)?;
    let colors = cx.to_boolean(o.get(COLORS));
    let stylize = if colors {
        let r = record(cx)?;
        Some(cx.get(r, "stylizeWithColor")?)
    } else {
        o.stylize
    };
    let roots = cx.scratch_list();
    let cap = match p.depth {
        Some(d) if d >= 0.0 && d < MAX_PATH as f64 => (d as usize).saturating_add(2),
        Some(d) if d < 0.0 => 2,
        _ => MAX_PATH,
    };
    for _ in 0..cap * 2 {
        roots.push(Local::undefined());
    }
    let budget: Vec<LevelLength> = Vec::new();
    let mut i = Inspector {
        roots: &roots,
        cap,
        path_len: 0,
        circular_len: 0,
        indentation: 0,
        current_depth: Some(0),
        nan: false,
        opts: o,
        p,
        stylize,
        colors,
        budget,
        typed_buffer: false,
        raw_lone: false,
    };
    let out = i.value(cx, v, 0)?;
    Ok((out, i.raw_lone))
}

/// `K.mods["ep9:inspect"]` if `node:util` made it, else `None` (nothing is made).
pub(crate) fn record_if_made<'s>(cx: &mut Cx<'s>) -> JsResult<Option<Local<'s, JsObject>>> {
    let k = keep::of_global(cx)?;
    Ok(keep::mods_get(cx, k, RECORD)?.and_then(|v| v.as_object()))
}

/// `K.mods["ep9:inspect"]`, made now if it is not there.
pub(crate) fn record<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let k = keep::of_global(cx)?;
    let r = super::get(cx, k, RECORD)?;
    match r.as_object() {
        Some(o) => Ok(o),
        None => Err(cx.throw_type_error("ep9_rt: the inspect record is not an object")),
    }
}

/// The built-in `name` (`NumberParseInt`, `NumberParseFloat`, `JSONStringify`, ...) captured
/// when `node/util/inspect_glue.rs` built `record.primordials` (RT-PRIMORDIALS).
pub(crate) fn primordial<'s>(cx: &mut Cx<'s>, name: &str) -> JsResult<Local<'s>> {
    let r = record(cx)?;
    let p = cx.get(r, "primordials")?;
    match p.as_object() {
        Some(o) => cx.get(o, name),
        None => Err(cx.throw_type_error("ep9_rt: the inspect record has no primordials")),
    }
}

/// The own enumerable string keys of `o` (`Object.keys`), as an array.
pub(super) fn own_enumerable_string_keys<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let all = cx.own_property_keys(o)?;
    let out = cx.new_array();
    let n = array_length(cx, all.into())?;
    let mut j = 0u64;
    for i in 0..n {
        let k = cx.get_index(all, i)?;
        if !k.is_string() {
            continue;
        }
        let key = cx.to_property_key(k)?;
        if cx
            .get_own_property(o, key)?
            .is_some_and(|d| d.enumerable == Some(true))
        {
            cx.set_index(out, j, k, true)?;
            j += 1;
        }
    }
    Ok(out.into())
}

fn array_length<'s>(cx: &mut Cx<'s>, a: Local<'s, JsObject>) -> JsResult<u64> {
    Ok(cx.get(a, "length")?.as_number().unwrap_or(0.0) as u64)
}

/// node's `strEscape`: single quotes, or double quotes if the text has a single quote, or
/// backticks if it has both; control characters as `\n`, `\t`, `\xNN`.
pub(crate) fn quote(s: &str) -> String {
    let q = if !s.contains('\'') {
        '\''
    } else if !s.contains('"') {
        '"'
    } else if !s.contains('`') && !s.contains("${") {
        '`'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(q);
    for c in s.chars() {
        match c {
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || (0x7f..=0x9f).contains(&(c as u32)) => {
                out.push_str(&format!("\\x{:02X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// A key as node prints it: an identifier as is, else quoted (`None`: quoted).
fn is_ident_key(k: &str) -> bool {
    let mut chars = k.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// node's `addNumericSeparator`: `_` between groups of 3 digits of an integer text.
fn add_numeric_separator(s: &str) -> String {
    let start = usize::from(s.starts_with('-'));
    let digits = s.chars().collect::<Vec<char>>();
    let mut i = digits.len();
    let mut result = String::new();
    while i >= start + 4 {
        let group: String = digits
            .get(i - 3..i)
            .map(|g| g.iter().collect::<String>())
            .unwrap_or_default();
        result = format!("_{group}{result}");
        i -= 3;
    }
    if i == digits.len() {
        return s.to_string();
    }
    let head: String = digits
        .get(..i)
        .map(|g| g.iter().collect::<String>())
        .unwrap_or_default();
    format!("{head}{result}")
}

/// node's `addNumericSeparatorEnd`: `_` after each group of 3 digits of a fraction text.
fn add_numeric_separator_end(s: &str) -> String {
    let digits = s.chars().collect::<Vec<char>>();
    let mut result = String::new();
    let mut i = 0;
    while i + 3 < digits.len() {
        let group: String = digits
            .get(i..i + 3)
            .map(|g| g.iter().collect::<String>())
            .unwrap_or_default();
        result.push_str(&group);
        result.push('_');
        i += 3;
    }
    if i == 0 {
        return s.to_string();
    }
    let tail: String = digits
        .get(i..)
        .map(|g| g.iter().collect::<String>())
        .unwrap_or_default();
    format!("{result}{tail}")
}

/// node's `formatNumber` text (no style): `-0`, and the numeric separator.
pub(crate) fn number_text<'s>(cx: &mut Cx<'s>, n: f64, separator: bool) -> JsResult<String> {
    if n == 0.0 && n.is_sign_negative() {
        return Ok("-0".to_string());
    }
    let s = cx.to_rust_string(Local::number(n))?;
    if !separator {
        return Ok(s);
    }
    if n.trunc() == n {
        if !n.is_finite() || s.contains('e') {
            return Ok(s);
        }
        return Ok(add_numeric_separator(&s));
    }
    if n.is_nan() || s.contains('e') {
        return Ok(s);
    }
    match s.split_once('.') {
        Some((int, frac)) => Ok(format!(
            "{}.{}",
            add_numeric_separator(int),
            add_numeric_separator_end(frac)
        )),
        None => Ok(s),
    }
}

/// node's `formatBigInt` text (no style).
pub(crate) fn bigint_text<'s>(cx: &mut Cx<'s>, v: Local<'s>, separator: bool) -> JsResult<String> {
    let s = cx.to_rust_string(v)?;
    Ok(if separator {
        format!("{}n", add_numeric_separator(&s))
    } else {
        format!("{s}n")
    })
}

/// The number of UTF-16 code units of `s`.
fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// The length of `s` as node counts it in `isBelowBreakLength`: UTF-16 units, with the color
/// codes (node's `removeColors`: `\x1b[Nm` and `\x1b[NNm`) taken out when colors are on.
#[cfg(test)]
fn visible_len(s: &str, colors: bool) -> usize {
    visible_len_capped(s, colors, usize::MAX)
}

/// [`visible_len`] that stops once the count is over `cap` (then the result is over `cap`
/// too), so a long entry is not counted to its end only to be compared with `breakLength`.
#[cfg(test)]
fn visible_len_capped(s: &str, colors: bool, cap: usize) -> usize {
    visible_len_capped_raw(s, colors, false, cap)
}

fn visible_len_capped_raw(s: &str, colors: bool, raw_lone: bool, cap: usize) -> usize {
    let b = s.as_bytes();
    let mut n = 0usize;
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        if colors && c == 0x1b && b.get(i + 1) == Some(&b'[') {
            let d1 = b.get(i + 2).is_some_and(u8::is_ascii_digit);
            let d2 = b.get(i + 3).is_some_and(u8::is_ascii_digit);
            if d1 && b.get(i + 3) == Some(&b'm') {
                i += 4;
                continue;
            }
            if d1 && d2 && b.get(i + 4) == Some(&b'm') {
                i += 5;
                continue;
            }
        }
        if raw_lone
            && c == 0xef
            && b.get(i + 1) == Some(&0xbf)
            && b.get(i + 2) == Some(&0xbf)
            && i + 7 <= b.len()
        {
            n += 1;
            i += 7;
            if n > cap {
                break;
            }
            continue;
        }
        // The lead byte of a UTF-8 sequence gives its size; 4 bytes are 2 UTF-16 units.
        let (size, units) = match c {
            0..=0x7f => (1, 1),
            0xf0.. => (4, 2),
            0xe0.. => (3, 1),
            _ => (2, 1),
        };
        n += units;
        i += size;
        if n > cap {
            break;
        }
    }
    n
}

/// The built-in constructor names of node's `builtInObjects` that `hasBuiltInToString` tests.
const BUILTIN_NAMES: &[&str] = &[
    "Object",
    "Function",
    "Array",
    "Number",
    "Boolean",
    "String",
    "Symbol",
    "Date",
    "Promise",
    "RegExp",
    "Error",
    "AggregateError",
    "EvalError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "TypeError",
    "URIError",
    "SuppressedError",
    "ArrayBuffer",
    "SharedArrayBuffer",
    "DataView",
    "Uint8Array",
    "Int8Array",
    "Uint16Array",
    "Int16Array",
    "Uint32Array",
    "Int32Array",
    "Float16Array",
    "Float32Array",
    "Float64Array",
    "Uint8ClampedArray",
    "BigUint64Array",
    "BigInt64Array",
    "BigInt",
    "Map",
    "Set",
    "WeakMap",
    "WeakSet",
    "WeakRef",
    "FinalizationRegistry",
    "Proxy",
    "Iterator",
    "DisposableStack",
    "AsyncDisposableStack",
];

/// What node's `getProxyDetails(o, false)` gives, down to the first target that is no proxy: `o`
/// itself if it is no proxy; `None` for a revoked one.
fn shown_target<'s>(cx: &mut Cx<'s>, mut o: Local<'s, JsObject>) -> Option<Local<'s, JsObject>> {
    while let Some((target, _)) = cx.proxy_parts(o) {
        o = target.as_object()?;
    }
    Some(o)
}

/// node's `hasBuiltInToString` (v24.22.1).
pub(crate) fn has_builtin_to_string<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    let Some(o) = shown_target(cx, o) else {
        return Ok(true);
    };
    let to_prim = sym_well_known(cx, "toPrimitive")?;
    let ts = cx.get(o, "toString")?;
    let mut check_to_string = true;
    let mut check_to_prim = true;
    if !ts.is_callable() {
        let tp = cx.get(o, to_prim)?;
        if !tp.is_callable() {
            return Ok(true);
        } else if cx.get_own_property(o, to_prim)?.is_some() {
            return Ok(false);
        }
        check_to_string = false;
    } else if cx.get_own_property(o, "toString")?.is_some() {
        return Ok(false);
    } else {
        let tp = cx.get(o, to_prim)?;
        if !tp.is_callable() {
            check_to_prim = false;
        } else if cx.get_own_property(o, to_prim)?.is_some() {
            return Ok(false);
        }
    }
    let mut p = o;
    for _ in 0..10_000 {
        match cx.get_prototype_of(p)?.as_object() {
            Some(next) => p = next,
            // node reads `null.constructor` here and throws; a chain that ends has no own
            // toString, so it is the built-in one.
            None => return Ok(true),
        }
        if (check_to_string && cx.get_own_property(p, "toString")?.is_some())
            || (check_to_prim && cx.get_own_property(p, to_prim)?.is_some())
        {
            break;
        }
    }
    let Some(d) = cx.get_own_property(p, "constructor")? else {
        return Ok(false);
    };
    let Some(f) = d
        .value
        .filter(Local::is_callable)
        .and_then(|v| v.as_object())
    else {
        return Ok(false);
    };
    let name = cx.get(f, "name")?;
    let name = cx.to_rust_string(name)?;
    Ok(BUILTIN_NAMES.contains(&name.as_str()))
}

/// A well-known symbol (`Symbol.<name>`) read from the global `Symbol` (node's primordials
/// hold them; a missing one is `undefined`).
pub(super) fn sym_well_known<'s>(
    cx: &mut Cx<'s>,
    name: &str,
) -> JsResult<Local<'s, ep9_vm::JsKey>> {
    let g = cx.intrinsic(IntrinsicId::Symbol);
    let s = cx.get(g, name)?;
    cx.to_property_key(s)
}

/// `Symbol.for("nodejs.util.inspect.custom")` as a key.
pub(super) fn custom_key<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, ep9_vm::JsKey>> {
    let s = cx.new_string("nodejs.util.inspect.custom")?;
    let sym = cx.symbol_for(s)?;
    cx.to_property_key(sym)
}

/// OrdinaryHasInstance with the prototype `proto`: `proto` is on the chain of `o`.
fn inherits<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    proto: Local<'s, JsObject>,
) -> JsResult<bool> {
    let mut p = o;
    for _ in 0..10_000 {
        match cx.get_prototype_of(p)?.as_object() {
            Some(next) => {
                if cx.is_strictly_equal(next, proto) {
                    return Ok(true);
                }
                p = next;
            }
            None => return Ok(false),
        }
    }
    Ok(false)
}

/// node's `isError`: a native error, or an object whose chain has this realm's
/// `Error.prototype` (`Error[Symbol.hasInstance]`, the ordinary one).
pub(crate) fn is_error_like<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    if cx.is_error(o) {
        return Ok(true);
    }
    if cx.is_proxy(o) {
        return Ok(false);
    }
    let proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
    inherits(cx, o, proto)
}

/// node's `getPrefix`.
fn prefix(ctor: Option<&str>, tag: &str, fallback: &str, size: &str) -> String {
    match ctor {
        None => {
            if !tag.is_empty() && fallback != tag {
                format!("[{fallback}{size}: null prototype] [{tag}] ")
            } else {
                format!("[{fallback}{size}: null prototype] ")
            }
        }
        Some(c) => {
            if tag.is_empty() {
                return format!("{c}{size} ");
            }
            // node v24: a tag `a.b.Name` with the constructor `Name` prints as the tag.
            let tail = match tag.rfind('.') {
                Some(dot) if dot >= 1 => &tag[dot + 1..],
                _ => tag,
            };
            if c == tail {
                format!("{tag}{size} ")
            } else {
                format!("{c}{size} [{tag}] ")
            }
        }
    }
}

impl<'s> Inspector<'_, 's> {
    /// Reads `s` preserving any lone surrogates and escaping literal `U+FFFF` with [`RAW_LONE`]
    /// marks. Fast-paths strings without `0xef` bytes (all ASCII and almost all valid UTF-8).
    fn read_raw_string(&mut self, cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<String> {
        let text = cx.to_rust_string(s)?;
        if !text.as_bytes().contains(&0xef)
            || (!text.contains('\u{fffd}') && !text.contains(RAW_LONE))
        {
            return Ok(text);
        }
        let flat = cx.flatten(s)?;
        let len = cx.string_len(s);
        let mut found = false;
        let mut out = String::with_capacity(text.len());
        let mut chunk: Vec<u16> = Vec::with_capacity(len.min(16_384) + 1);
        let mut pos = 0usize;
        while pos < len {
            if pos > 0 {
                cx.poll_interrupt_now()?;
            }
            let mut end = (pos + 16_384).min(len);
            if end < len
                && cx
                    .code_unit_at(flat, end - 1)
                    .is_some_and(|u| (0xD800..=0xDBFF).contains(&u))
                && cx
                    .code_unit_at(flat, end)
                    .is_some_and(|u| (0xDC00..=0xDFFF).contains(&u))
            {
                end += 1;
            }
            chunk.clear();
            cx.push_code_units(flat, pos, end, &mut chunk);
            for c in char::decode_utf16(chunk.iter().copied()) {
                match c {
                    Ok(RAW_LONE) => {
                        found = true;
                        out.push_str(RAW_LONE_ITSELF);
                    }
                    Ok(c) => out.push(c),
                    Err(e) => {
                        found = true;
                        out.push_str(&format!("{RAW_LONE}{:04x}", e.unpaired_surrogate()));
                    }
                }
            }
            pos = end;
        }
        if found {
            self.raw_lone = true;
            Ok(out)
        } else {
            Ok(text)
        }
    }

    fn read_raw_value(&mut self, cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
        let s = match v.as_string() {
            Some(s) => s,
            None => cx.to_string(v)?,
        };
        self.read_raw_string(cx, s)
    }

    /// Escapes literal `U+FFFF` in already-escaped text (e.g. quoted strings) so later
    /// [`RAW_LONE`] marks elsewhere in the same inspect output cannot collide with it.
    fn protect_raw(&mut self, s: String) -> String {
        if !s.as_bytes().contains(&0xef) || !s.contains(RAW_LONE) {
            return s;
        }
        self.raw_lone = true;
        s.replace(RAW_LONE, RAW_LONE_ITSELF)
    }

    /// node's `ctx.stylize(text, kind)`.
    fn style(&mut self, cx: &mut Cx<'s>, text: String, kind: &str) -> JsResult<String> {
        let Some(f) = self.stylize else {
            return Ok(text);
        };
        let t = raw_to_js_string(cx, &text, self.raw_lone)?;
        let k = cx.new_string(kind)?;
        let r = cx.call(f, Local::undefined(), &[t.into(), k.into()])?;
        self.read_raw_value(cx, r)
    }

    /// node's `getConstructorName`: the name of the first `constructor` on the chain that `o`
    /// is an instance of; `None` (null) when the chain has none and the first prototype is
    /// null; else `Name <proto name>`, `Name <Complex prototype>` or `Name <[proto text]>`.
    /// With `proto` (node's `protoProps`, showHidden), the user prototype properties are
    /// formatted into it (node's `addPrototypeProperties`).
    fn ctor_name(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        recurse: usize,
        proto: &mut Option<Vec<String>>,
    ) -> JsResult<Option<String>> {
        let mut obj = o;
        // node's `firstProto`: `None` while undefined, then the first prototype (null: None).
        let mut first: Option<Option<Local<'s, JsObject>>> = None;
        for _ in 0..MAX_PATH {
            if let Some(d) = cx.get_own_property(obj, "constructor")?
                && let Some(f) = d
                    .value
                    .filter(Local::is_callable)
                    .and_then(|f| f.as_object())
            {
                let name = cx.get(f, "name")?;
                let name = match name.as_string() {
                    Some(s) => Some(self.read_raw_string(cx, s)?).filter(|s| !s.is_empty()),
                    // node: `String(name)` of a name that is not a string (a symbol: skipped).
                    None if name.is_symbol() => None,
                    None => Some(self.read_raw_value(cx, name)?),
                };
                if let Some(name) = name {
                    // node: `isInstanceof(tmp, descriptor.value)` (a prototype object is not
                    // an instance of its constructor).
                    let fp = cx.get(f, "prototype")?;
                    let is_instance = match fp.as_object() {
                        Some(p) => inherits(cx, o, p)?,
                        None => false,
                    };
                    if is_instance {
                        let first_is_obj =
                            matches!(first, Some(Some(f)) if cx.is_strictly_equal(f, obj));
                        if let Some(out) = proto.as_mut()
                            && (!first_is_obj || !BUILTIN_NAMES.contains(&name.as_str()))
                        {
                            let start = first.flatten().unwrap_or(o);
                            self.add_proto_props(cx, o, start, recurse, out)?;
                        }
                        return Ok(Some(name));
                    }
                }
            }
            let next = cx.get_prototype_of(obj)?.as_object();
            if first.is_none() {
                first = Some(next);
            }
            match next {
                Some(p) => obj = p,
                None => break,
            }
        }
        let Some(Some(first)) = first else {
            return Ok(None);
        };
        let res = self.internal_constructor_name(cx, o)?;
        if self.depth_exceeded(recurse) {
            return Ok(Some(format!("{res} <Complex prototype>")));
        }
        match self.ctor_name(cx, first, recurse + 1, proto)? {
            Some(p) => Ok(Some(format!("{res} <{p}>"))),
            None => {
                // node: `inspect(firstProto, { ...ctx, customInspect: false, depth: -1 })`.
                let mut brief = *self.opts;
                brief.set(CUSTOM_INSPECT, Local::boolean(false));
                brief.set(DEPTH, Local::number(-1.0));
                brief.finish();
                let (text, has_raw) = inspect_with_raw(cx, first.into(), &brief)?;
                self.raw_lone |= has_raw;
                Ok(Some(format!("{res} <{text}>")))
            }
        }
    }

    /// node's `addPrototypeProperties`: the properties of up to three prototype layers from
    /// `obj` (not `constructor`, not a key of `main` or of a layer above, not a function
    /// value), formatted as keys of `main` (getters get `main` as `this`), faint with colors.
    /// It stops at a null prototype or at a layer whose `constructor` is a built-in.
    fn add_proto_props(
        &mut self,
        cx: &mut Cx<'s>,
        main: Local<'s, JsObject>,
        start: Local<'s, JsObject>,
        recurse: usize,
        out: &mut Vec<String>,
    ) -> JsResult<()> {
        let mut obj = start;
        // The key lists of the layers above (node's `keySet`).
        let mut above: [Option<Local<'s, JsObject>>; 2] = [None, None];
        for depth in 0..3 {
            if depth != 0 || cx.is_strictly_equal(main, obj) {
                let Some(next) = cx.get_prototype_of(obj)?.as_object() else {
                    return Ok(());
                };
                obj = next;
                if let Some(d) = cx.get_own_property(obj, "constructor")?
                    && let Some(f) = d
                        .value
                        .filter(Local::is_callable)
                        .and_then(|f| f.as_object())
                {
                    let name = cx.get(f, "name")?;
                    if let Some(n) = name.as_string() {
                        let n = cx.to_rust_string(n)?;
                        if BUILTIN_NAMES.contains(&n.as_str()) {
                            return Ok(());
                        }
                    }
                }
            }
            let keys = cx.own_property_keys(obj)?;
            let n = cx.get(keys, "length")?.as_number().unwrap_or(0.0) as u64;
            if self.path_len >= self.cap {
                return Ok(());
            }
            self.roots.set(self.path_len, main);
            self.path_len += 1;
            let r = self.proto_layer(cx, main, obj, keys.into(), n, &above, recurse, out);
            self.path_len -= 1;
            r?;
            if let Some(slot) = above.get_mut(depth) {
                *slot = Some(keys.into());
            }
        }
        Ok(())
    }

    /// One layer of [`Self::add_proto_props`].
    #[expect(clippy::too_many_arguments, reason = "the state of node's loop body")]
    fn proto_layer(
        &mut self,
        cx: &mut Cx<'s>,
        main: Local<'s, JsObject>,
        obj: Local<'s, JsObject>,
        keys: Local<'s, JsObject>,
        n: u64,
        above: &[Option<Local<'s, JsObject>>; 2],
        recurse: usize,
        out: &mut Vec<String>,
    ) -> JsResult<()> {
        for i in 0..n {
            let k = cx.get_index(keys, i)?;
            if k.as_string().is_some() && cx.to_rust_string(k)? == "constructor" {
                continue;
            }
            let key = cx.to_property_key(k)?;
            if cx.get_own_property(main, key)?.is_some() {
                continue;
            }
            let mut seen = false;
            for list in above.iter().flatten() {
                let m = cx.get(*list, "length")?.as_number().unwrap_or(0.0) as u64;
                for j in 0..m {
                    let other = cx.get_index(*list, j)?;
                    if cx.is_strictly_equal(other, k) {
                        seen = true;
                        break;
                    }
                }
            }
            if seen {
                continue;
            }
            let Some(d) = cx.get_own_property(obj, key)? else {
                continue;
            };
            if d.value.is_some_and(|v| v.is_callable()) {
                continue;
            }
            let text = self.property_of(cx, obj, k, recurse, Extras::Object, main)?;
            out.push(if self.colors {
                format!("\u{1b}[2m{text}\u{1b}[22m")
            } else {
                text
            });
        }
        Ok(())
    }

    /// node's `recurseTimes > ctx.depth && ctx.depth !== null` (false in a stack value: NaN).
    fn depth_exceeded(&self, recurse: usize) -> bool {
        !self.nan && self.p.depth.is_some_and(|d| (recurse as f64) > d)
    }

    /// node's `recurseTimes <= ctx.depth || ctx.depth === null` (in a stack value: only with
    /// no depth limit).
    fn depth_within(&self, recurse: usize) -> bool {
        self.p
            .depth
            .is_none_or(|d| !self.nan && (recurse as f64) <= d)
    }

    fn value(&mut self, cx: &mut Cx<'s>, v: Local<'s>, recurse: usize) -> JsResult<String> {
        match v.as_object() {
            Some(o) => self.object(cx, o, recurse),
            None if v.is_null() => self.style(cx, "null".to_string(), "null"),
            None => self.primitive(cx, v),
        }
    }

    /// node's `formatPrimitive`.
    fn primitive(&mut self, cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
        if let Some(s) = v.as_string() {
            let (text, lone) = text_with_lone(cx, s)?;
            return self.string(cx, &text, lone);
        }
        if let Some(n) = v.as_number() {
            let t = number_text(cx, n, self.p.numeric_separator)?;
            return self.style(cx, t, "number");
        }
        if let Some(s) = v.as_symbol() {
            let d = cx.descriptive_string(s)?;
            let t = self.read_raw_string(cx, d)?;
            return self.style(cx, t, "symbol");
        }
        if v.is_undefined() {
            return self.style(cx, "undefined".to_string(), "undefined");
        }
        if v.is_bool() {
            let t = cx.to_rust_string(v)?;
            return self.style(cx, t, "boolean");
        }
        if cx.type_of(v) == "bigint" {
            let t = bigint_text(cx, v, self.p.numeric_separator)?;
            return self.style(cx, t, "bigint");
        }
        self.read_raw_value(cx, v)
    }

    /// A string as `formatPrimitive` prints it: cut at `maxStringLength`, split at its line
    /// breaks when it is long, quoted.
    ///
    /// `lone`: `text` has marks ([`text_with_lone`]), each with 5 units in place of 1.
    fn string(&mut self, cx: &mut Cx<'s>, text: &str, lone: bool) -> JsResult<String> {
        let marks = if lone { text.matches(LONE).count() } else { 0 };
        let units = utf16_len(text) - 4 * marks;
        let mut trailer = String::new();
        let mut value = text.to_string();
        let mut len = units;
        let mut lone = lone;
        if (units as f64) > self.p.max_string {
            let keep = self.p.max_string.max(0.0) as usize;
            let remaining = units - keep.min(units);
            let (cut, half) = first_units(text, lone, keep);
            let mut cut = cut.to_string();
            if let Some(half) = half {
                // node's slice cuts a surrogate pair: a lone high surrogate.
                if !lone {
                    cut = cut.replace(LONE, LONE_ITSELF);
                }
                cut.push_str(&format!("{LONE}{half:x}"));
                lone = true;
            }
            value = cut;
            len = keep.min(units);
            trailer = format!(
                "... {remaining} more character{}",
                if remaining > 1 { "s" } else { "" }
            );
        }
        if self.p.compact != Compact::True
            && len > MIN_LINE_LENGTH
            && (len as f64) > self.p.break_length - self.indentation as f64 - 4.0
        {
            let mut parts: Vec<String> = Vec::new();
            let mut rest = value.as_str();
            while let Some(i) = rest.find('\n') {
                let (line, tail) = rest.split_at(i + 1);
                parts.push(line.to_string());
                rest = tail;
            }
            if !rest.is_empty() || parts.is_empty() {
                parts.push(rest.to_string());
            }
            let mut out: Vec<String> = Vec::with_capacity(parts.len());
            for part in parts {
                let q = self.protect_raw(escape_lone(quote(&part), lone));
                out.push(self.style(cx, q, "string")?);
            }
            let sep = format!(" +\n{}", " ".repeat(self.indentation + 2));
            return Ok(format!("{}{trailer}", out.join(&sep)));
        }
        let q = self.protect_raw(escape_lone(quote(&value), lone));
        Ok(format!("{}{trailer}", self.style(cx, q, "string")?))
    }

    fn object(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        recurse: usize,
    ) -> JsResult<String> {
        // Each level of the value comes here, up to `MAX_PATH` levels, and with no depth limit
        // that is more than a stack of 2 MiB holds.
        cx.check_native_stack()?;
        // node passes `typedArray` to `formatRaw` of this value only (not to the value that a
        // custom inspect function gives).
        let typed_buffer = std::mem::take(&mut self.typed_buffer);
        // A proxy is shown as its target (no trap runs); a custom inspect function gets the proxy.
        let context = o;
        let Some(o) = shown_target(cx, context) else {
            return self.style(cx, "<Revoked Proxy>".into(), "special");
        };
        if self.p.show_proxy
            && let Some(parts) = cx.proxy_parts(context)
        {
            return self.proxy(cx, o, parts, recurse);
        }
        if self.p.custom_inspect
            && let Some(s) = self.custom(cx, o, context, recurse)?
        {
            return Ok(s);
        }
        for i in 0..self.path_len {
            if cx.is_strictly_equal(self.roots.get(i), o) {
                let n = self.circular_index(cx, o);
                return self.style(cx, format!("[Circular *{n}]"), "special");
            }
        }
        self.typed_buffer = typed_buffer;
        self.raw(cx, o, recurse)
    }

    /// node's `formatProxy` (`showProxy`): the target and the handler of a proxy. `o` is an object
    /// for the error of a too long text.
    fn proxy(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        (target, handler): (Local<'s>, Local<'s>),
        recurse: usize,
    ) -> JsResult<String> {
        if self.depth_exceeded(recurse) {
            return self.style(cx, "Proxy [Array]".into(), "special");
        }
        let recurse = recurse + 1;
        self.indentation += 2;
        let mut output: Vec<String> = Vec::with_capacity(2);
        for part in [target, handler] {
            output.push(self.value(cx, part, recurse)?);
        }
        self.indentation -= 2;
        let braces = ("Proxy [".to_string(), "]".to_string());
        self.reduce(cx, o, output, "", &braces, Extras::Array, recurse)
    }

    /// node's custom inspect step of `formatValue`: `Some(text)` if `o` has a custom inspect
    /// function that gave another value than `context`: the proxy that `o` is the target of, else
    /// `o`.
    fn custom(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        context: Local<'s, JsObject>,
        recurse: usize,
    ) -> JsResult<Option<String>> {
        let key = custom_key(cx)?;
        let f = cx.get(o, key)?;
        if !f.is_callable() {
            return Ok(None);
        }
        let rec = record(cx)?;
        let util_inspect = cx.get(rec, "inspect")?;
        if cx.is_strictly_equal(f, util_inspect) {
            return Ok(None);
        }
        // node: `ObjectGetOwnPropertyDescriptor(value, 'constructor')?.value?.prototype !==
        // value` (the value of an own data property only: no getter runs).
        if let Some(d) = cx.get_own_property(o, "constructor")?
            && let Some(c) = d.value.filter(|c| !c.is_undefined_or_null())
        {
            let p = cx.get_v(c, "prototype")?;
            if cx.is_strictly_equal(p, o) {
                return Ok(None);
            }
        }
        let depth = match self.p.depth {
            None => Local::null(),
            Some(_) if self.nan => Local::number(f64::NAN),
            Some(d) => Local::number(d - recurse as f64),
        };
        let object_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
        let cross = cx.is_proxy(context) || !inherits(cx, context, object_proto)?;
        let options = self.user_options(cx, rec, cross)?;
        let ret = cx.call(f, context, &[depth, options.into(), util_inspect])?;
        if cx.is_strictly_equal(ret, context) {
            return Ok(None);
        }
        if let Some(s) = ret.as_string() {
            let t = self.read_raw_string(cx, s)?;
            let ind = format!("\n{}", " ".repeat(self.indentation));
            return Ok(Some(t.replace('\n', &ind)));
        }
        Ok(Some(self.value(cx, ret, recurse)?))
    }

    /// node's `getUserOptions(ctx, isCrossContext)`.
    fn user_options(
        &mut self,
        cx: &mut Cx<'s>,
        rec: Local<'s, JsObject>,
        cross: bool,
    ) -> JsResult<Local<'s, JsObject>> {
        let stylize = match self.stylize {
            Some(f) => f,
            None => cx.get(rec, "stylizeNoColor")?,
        };
        let ret = cx.new_object();
        cx.create_data_property_or_throw(ret, "stylize", stylize)?;
        for (i, name) in OPTION_NAMES.iter().enumerate() {
            let v = self.opts.get(i);
            cx.create_data_property_or_throw(ret, *name, v)?;
        }
        if let Some(user) = self.opts.user {
            copy_data_properties(cx, ret, user)?;
        }
        if cross {
            cx.set_prototype_of(ret, Local::null())?;
            let keys = cx.own_property_keys(ret)?;
            let n = array_length(cx, keys.into())?;
            for i in 0..n {
                let k = cx.get_index(keys, i)?;
                let key = cx.to_property_key(k)?;
                let v = cx.get(ret, key)?;
                if v.is_object() {
                    cx.delete(ret, key)?;
                }
            }
            let s = super::util::inspect_glue::make_cross_stylize(cx, stylize)?;
            cx.create_data_property_or_throw(ret, "stylize", s)?;
        }
        Ok(ret)
    }

    /// The number of the cycle target `o` (1 up), added if new.
    fn circular_index(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> usize {
        for i in 0..self.circular_len {
            if cx.is_strictly_equal(self.roots.get(self.cap + i), o) {
                return i + 1;
            }
        }
        if self.circular_len < self.cap {
            self.roots.set(self.cap + self.circular_len, o);
            self.circular_len += 1;
        }
        self.circular_len
    }

    /// The circular number of `o` if a cycle named it.
    fn circular_of(&self, cx: &Cx<'s>, o: Local<'s, JsObject>) -> Option<usize> {
        (0..self.circular_len)
            .find(|i| cx.is_strictly_equal(self.roots.get(self.cap + i), o))
            .map(|i| i + 1)
    }

    /// The own keys of `o` that node prints (node's `getKeys`): the enumerable ones (all with
    /// `showHidden`), strings (array indices left out if `skip_index`), then symbols. The key
    /// values stay in the key array `keys` of the caller.
    fn keys(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        skip_index: bool,
    ) -> JsResult<(Local<'s, JsObject>, Vec<u32>)> {
        let all = cx.own_property_keys(o)?;
        let n = cx.get(all, "length")?.as_number().unwrap_or(0.0) as u32;
        let mut picked: Vec<u32> = Vec::new();
        for i in 0..n {
            let k = cx.get_index(all, u64::from(i))?;
            if skip_index && let Some(s) = k.as_string() {
                let t = cx.to_rust_string(s)?;
                if t.parse::<u32>()
                    .is_ok_and(|n| n.to_string() == t && n != u32::MAX)
                {
                    continue;
                }
            }
            let key = cx.to_property_key(k)?;
            if self.p.show_hidden {
                picked.push(i);
                continue;
            }
            let shown = match cx.get_own_property(o, key) {
                Ok(d) => d.is_some_and(|d| d.enumerable == Some(true)),
                // (the binding of a module that has no value yet; each export is enumerable)
                Err(t) if is_namespace_like(cx, o)? => {
                    cx.catch_exception(t)?;
                    true
                }
                Err(t) => return Err(t),
            };
            if shown {
                picked.push(i);
            }
        }
        Ok((all.into(), picked))
    }

    /// The key text of the own property `k` of `o` (node's `formatProperty` name part).
    fn key_name(&mut self, cx: &mut Cx<'s>, k: Local<'s>, enumerable: bool) -> JsResult<String> {
        let name = match k.as_symbol() {
            Some(s) => {
                let d = cx.descriptive_string(s)?;
                let (t, lone) = text_with_lone(cx, d)?;
                let t = self.protect_raw(escape_lone(escape_key_symbol(&t), lone));
                self.style(cx, t, "symbol")?
            }
            None => {
                let (t, lone) = match k.as_string() {
                    Some(s) => text_with_lone(cx, s)?,
                    None => (cx.to_rust_string(k)?, false),
                };
                if is_ident_key(&t) {
                    if t == "__proto__" {
                        "['__proto__']".to_string()
                    } else {
                        let t = self.protect_raw(t);
                        self.style(cx, t, "name")?
                    }
                } else {
                    let q = self.protect_raw(escape_lone(quote(&t), lone));
                    self.style(cx, q, "string")?
                }
            }
        };
        Ok(if enumerable {
            name
        } else {
            format!("[{name}]")
        })
    }

    /// `key: value` of the own property `k` of `o` (node's `formatProperty`).
    fn property(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        k: Local<'s>,
        recurse: usize,
        extras: Extras,
    ) -> JsResult<String> {
        self.property_of(cx, o, k, recurse, extras, o)
    }

    /// [`Self::property`] with node's `original`: the `this` of a getter that the `getters`
    /// option calls (the inspected object, for a prototype property).
    fn property_of(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        k: Local<'s>,
        recurse: usize,
        extras: Extras,
        original: Local<'s, JsObject>,
    ) -> JsResult<String> {
        let key = cx.to_property_key(k)?;
        let enumerable = cx
            .get_own_property(o, key)?
            .is_none_or(|d| d.enumerable != Some(false));
        let diff = if self.p.compact != Compact::True || extras != Extras::Object {
            2
        } else {
            3
        };
        let shown = self.slot_text(cx, o, key, recurse, diff, original)?;
        let name = self.key_name(cx, k, enumerable)?;
        let extra = if diff == 3
            && self.p.break_length
                < visible_len_capped_raw(&shown, self.colors, self.raw_lone, usize::MAX) as f64
        {
            format!("\n{}", " ".repeat(self.indentation + 3))
        } else {
            " ".to_string()
        };
        Ok(format!("{name}:{extra}{shown}"))
    }

    /// The text of the own property `key` of `o`: its value, `[Getter]`, `[Setter]` or
    /// `[Getter/Setter]` (with the value when the `getters` option asks for it).
    fn slot_text(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        key: Local<'s, ep9_vm::JsKey>,
        recurse: usize,
        diff: usize,
        original: Local<'s, JsObject>,
    ) -> JsResult<String> {
        let d = cx.get_own_property(o, key)?;
        let Some(d) = d else {
            return self.style(cx, "undefined".to_string(), "undefined");
        };
        let get = d.get.filter(|g| !g.is_undefined());
        let set = d.set.filter(|s| !s.is_undefined());
        if let Some(v) = d.value
            && d.get.is_none()
        {
            self.indentation += diff;
            let s = self.value(cx, v, recurse);
            self.indentation -= diff;
            return s;
        }
        if let Some(g) = get {
            let label = if set.is_some() {
                "Getter/Setter"
            } else {
                "Getter"
            };
            let call = match self.p.getters {
                Getters::All => true,
                Getters::Get => set.is_none(),
                Getters::Set => set.is_some(),
                Getters::Off => false,
            };
            if !call {
                return self.style(cx, format!("[{label}]"), "special");
            }
            self.indentation += 2;
            let r = self.getter_text(cx, g, original, label, recurse);
            self.indentation -= 2;
            return r;
        }
        if set.is_some() {
            return self.style(cx, "[Setter]".to_string(), "special");
        }
        self.style(cx, "undefined".to_string(), "undefined")
    }

    /// node's `getters` form: `[Getter: 1]`, `[Getter] { a: 1 }`, `[Getter: <Inspection threw
    /// (...)>]`. As node, one try holds the getter call and the format of its value, so a
    /// throw of either gives the `<Inspection threw (...)>` form.
    fn getter_text(
        &mut self,
        cx: &mut Cx<'s>,
        g: Local<'s>,
        o: Local<'s, JsObject>,
        label: &str,
        recurse: usize,
    ) -> JsResult<String> {
        match self.getter_value(cx, g, o, label, recurse) {
            Ok(s) => Ok(s),
            Err(t) => {
                let e = cx.catch_exception(t)?;
                let s = self.value(cx, e, recurse)?;
                let open = self.style(cx, format!("[{label}:"), "special")?;
                let close = self.style(cx, "]".to_string(), "special")?;
                Ok(format!("{open} <Inspection threw ({s})>{close}"))
            }
        }
    }

    /// The try part of [`Self::getter_text`] (node's order of the `stylize` calls).
    fn getter_value(
        &mut self,
        cx: &mut Cx<'s>,
        g: Local<'s>,
        o: Local<'s, JsObject>,
        label: &str,
        recurse: usize,
    ) -> JsResult<String> {
        let v = cx.call(g, o, &[])?;
        if v.is_null() {
            let open = self.style(cx, format!("[{label}:"), "special")?;
            let n = self.style(cx, "null".to_string(), "null")?;
            let close = self.style(cx, "]".to_string(), "special")?;
            return Ok(format!("{open} {n}{close}"));
        }
        if v.is_object() {
            let head = self.style(cx, format!("[{label}]"), "special")?;
            let body = self.value(cx, v, recurse)?;
            return Ok(format!("{head} {body}"));
        }
        let p = self.primitive(cx, v)?;
        let open = self.style(cx, format!("[{label}:"), "special")?;
        let close = self.style(cx, "]".to_string(), "special")?;
        Ok(format!("{open} {p}{close}"))
    }

    /// node's `formatArray`: the elements up to `maxArrayLength` entries; from the first hole
    /// on, node's `formatSpecialArray` ([`Self::sparse_items`]).
    fn array_items(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        len: u64,
        recurse: usize,
        out: &mut Vec<String>,
    ) -> JsResult<()> {
        let max = self.p.max_array.max(0.0);
        let shown = if (len as f64) < max { len } else { max as u64 };
        for i in 0..shown {
            let key = cx.to_property_key(Local::number(i as f64))?;
            if cx.get_own_property(o, key)?.is_none() {
                return self.sparse_items(cx, o, len, shown, i, recurse, out);
            }
            let s = self.slot_text(cx, o, key, recurse, 2, o)?;
            out.push(s);
        }
        if len > shown {
            out.push(more_items(len - shown));
        }
        Ok(())
    }

    /// node's `formatSpecialArray` from the hole at `index`: the own index keys that node's
    /// `ObjectKeys` lists, in order, each run of holes as one `<n empty items>` entry, up to
    /// `shown` entries in all; then the holes at the end, or `... n more items`.
    #[expect(
        clippy::too_many_arguments,
        reason = "node's formatSpecialArray inputs"
    )]
    fn sparse_items(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        len: u64,
        shown: u64,
        mut index: u64,
        recurse: usize,
        out: &mut Vec<String>,
    ) -> JsResult<()> {
        let mut list: Option<KeyWalk<'s>> = None;
        while (out.len() as u64) < shown {
            let Some(next) = next_index_key(cx, o, index, len, &mut list)? else {
                break;
            };
            if next != index {
                let n = next - index;
                let t = format!("<{n} empty item{}>", if n > 1 { "s" } else { "" });
                out.push(self.style(cx, t, "undefined")?);
                index = next;
                if out.len() as u64 == shown {
                    break;
                }
            }
            let key = cx.to_property_key(Local::number(index as f64))?;
            let s = self.slot_text(cx, o, key, recurse, 2, o)?;
            out.push(s);
            index += 1;
        }
        let rest = len.saturating_sub(index);
        if out.len() as u64 != shown {
            if rest > 0 {
                let t = format!("<{rest} empty item{}>", if rest > 1 { "s" } else { "" });
                out.push(self.style(cx, t, "undefined")?);
            }
        } else if rest > 0 {
            out.push(more_items(rest));
        }
        Ok(())
    }

    /// node's `Symbol.toStringTag` read of `formatRaw`: a string tag that is not an own
    /// enumerable property (with `showHidden`: not an own property), else empty.
    fn tag(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<String> {
        let key = sym_well_known(cx, "toStringTag")?;
        let t = match cx.get(o, key) {
            Ok(t) => t,
            Err(e) => {
                cx.catch_exception(e)?;
                return Ok(String::new());
            }
        };
        let Some(s) = t.as_string() else {
            return Ok(String::new());
        };
        let s = self.read_raw_string(cx, s)?;
        if s.is_empty() {
            return Ok(s);
        }
        let own = cx.get_own_property(o, key)?;
        let hide = match own {
            Some(d) => self.p.show_hidden || d.enumerable == Some(true),
            None => false,
        };
        Ok(if hide { String::new() } else { s })
    }

    #[expect(clippy::too_many_lines, reason = "node's formatRaw is one function")]
    fn raw(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>, recurse: usize) -> JsResult<String> {
        let typed_buffer = std::mem::take(&mut self.typed_buffer);
        let wants_proto = self.p.show_hidden && self.depth_within(recurse);
        let mut proto: Option<Vec<String>> = wants_proto.then(Vec::new);
        let ctor = self.ctor_name(cx, o, recurse, &mut proto)?;
        // node resets an empty `protoProps` to undefined: empty here means none.
        let proto = proto.unwrap_or_default();
        let tag = self.tag(cx, o)?;
        let class = cx.object_class(o);
        let is_array = cx.is_array(o);
        let typed = cx.typed_array_element(o).is_some();
        let (keys, mut picked) = self.keys(cx, o, is_array || typed)?;
        let c = ctor.as_deref();
        let mut base = String::new();
        let mut extras = Extras::Object;
        let braces: (String, String);
        let kind;
        if is_array {
            let len = cx.get(o, "length")?.as_number().unwrap_or(0.0) as u64;
            let p = if c != Some("Array") || !tag.is_empty() {
                prefix(c, &tag, "Array", &format!("({len})"))
            } else {
                String::new()
            };
            braces = (format!("{p}["), "]".to_string());
            if len == 0 && (picked.is_empty() && proto.is_empty()) {
                return Ok(format!("{}]", braces.0));
            }
            extras = Extras::Array;
            kind = Kind::Array(len);
        } else if typed {
            let len = cx.typed_array_length(o)?.unwrap_or(0);
            let fallback = if c.is_none() {
                typed_name(cx.typed_array_element(o).unwrap_or(1))
            } else {
                ""
            };
            braces = (
                format!("{}[", prefix(c, &tag, fallback, &format!("({len})"))),
                "]".to_string(),
            );
            if len == 0 && picked.is_empty() && !self.p.show_hidden {
                return Ok(format!("{}]", braces.0));
            }
            extras = Extras::Array;
            kind = Kind::Typed(len, self.p.show_hidden);
        } else if matches!(class, Some(ObjectClass::Map | ObjectClass::Set)) {
            let cl = class.unwrap_or(ObjectClass::Map);
            let size = cx.collection_size(o, cl)? as u64;
            let fallback = if cl == ObjectClass::Map { "Map" } else { "Set" };
            let p = prefix(c, &tag, fallback, &format!("({size})"));
            if size == 0 && (picked.is_empty() && proto.is_empty()) {
                return Ok(format!("{p}{{}}"));
            }
            braces = (format!("{p}{{"), "}".to_string());
            kind = if cl == ObjectClass::Map {
                Kind::Map
            } else {
                Kind::Set
            };
        } else if let Some((part, _)) = cx.collection_iterator_rest(o) {
            // node's `getIteratorBraces`, and its `formatMapIterator` for pairs.
            let name = match class {
                Some(ObjectClass::MapIterator) => "Map Iterator",
                _ => "Set Iterator",
            };
            let mut open = match tag.as_str() {
                t if t == name => format!("[{name}] {{"),
                "" => format!("[{name}] {{"),
                t => format!("[{t}] [{name}] {{"),
            };
            if part == IteratorPart::Entry
                && let Some(head) = open.strip_suffix(" Iterator] {")
            {
                open = format!("{head} Entries] {{");
            }
            braces = (open, "}".to_string());
            kind = Kind::Rest;
        } else {
            let mut open = "{".to_string();
            kind = if o.is_callable() {
                base = self.function_base(cx, o, c, &tag)?;
                if picked.is_empty() && proto.is_empty() {
                    return self.style(cx, base, "special");
                }
                Kind::Plain
            } else if c == Some("Object") {
                // (an arguments object has names that are not shown; most objects have none)
                let hides =
                    self.p.show_hidden || cx.array_length(keys) != Some(picked.len() as u64);
                if hides && is_arguments_like(cx, o)? {
                    open = "[Arguments] {".to_string();
                } else if !tag.is_empty() {
                    open = format!("{}{{", prefix(c, &tag, "Object", ""));
                }
                if picked.is_empty() && proto.is_empty() {
                    return Ok(format!("{open}}}"));
                }
                Kind::Plain
            } else if class == Some(ObjectClass::RegExp) {
                let src = cx.get(o, "source")?;
                let src = self.read_raw_value(cx, src)?;
                let flags = cx.get(o, "flags")?;
                let flags = self.read_raw_value(cx, flags)?;
                base = format!("/{src}/{flags}");
                let p = prefix(c, &tag, "RegExp", "");
                if p != "RegExp " {
                    base = format!("{p}{base}");
                }
                if (picked.is_empty() && proto.is_empty()) || self.depth_exceeded(recurse) {
                    return self.style(cx, base, "regexp");
                }
                Kind::Plain
            } else if class == Some(ObjectClass::Date) {
                base = self.date_text(cx, o)?;
                let p = prefix(c, &tag, "Date", "");
                if p != "Date " {
                    base = format!("{p}{base}");
                }
                if picked.is_empty() && proto.is_empty() {
                    return self.style(cx, base, "date");
                }
                Kind::Plain
            } else if is_error_like(cx, o)? {
                base = self.error_text(cx, o, c, &tag, keys, &mut picked)?;
                if picked.is_empty() && proto.is_empty() {
                    return Ok(base);
                }
                Kind::Error
            } else if cx.is_array_buffer(o) || cx.is_shared_array_buffer(o) {
                let f = if cx.is_shared_array_buffer(o) {
                    "SharedArrayBuffer"
                } else {
                    "ArrayBuffer"
                };
                let p = prefix(c, &tag, f, "");
                if typed_buffer && picked.is_empty() && proto.is_empty() {
                    let n = cx.get(o, "byteLength")?;
                    let n = number_text(cx, n.as_number().unwrap_or(0.0), false)?;
                    let n = self.style(cx, n, "number")?;
                    return Ok(format!("{p}{{ [byteLength]: {n} }}"));
                }
                open = format!("{p}{{");
                Kind::Buffer(!typed_buffer)
            } else if cx.is_data_view(o) {
                open = format!("{}{{", prefix(c, &tag, "DataView", ""));
                Kind::DataView
            } else if class == Some(ObjectClass::Promise) {
                open = format!("{}{{", prefix(c, &tag, "Promise", ""));
                Kind::Promise
            } else if matches!(class, Some(ObjectClass::WeakMap | ObjectClass::WeakSet)) {
                let f = if class == Some(ObjectClass::WeakMap) {
                    "WeakMap"
                } else {
                    "WeakSet"
                };
                open = format!("{}{{", prefix(c, &tag, f, ""));
                Kind::Weak
            } else if c.is_none() && is_namespace_like(cx, o)? {
                open = format!("{}{{", prefix(c, &tag, "Module", ""));
                Kind::Module
            } else if let Some((ty, text)) = self.boxed(cx, o)? {
                base = self.boxed_base(cx, o, ty, &text, c, &tag, &mut picked)?;
                if picked.is_empty() && proto.is_empty() {
                    return Ok(base);
                }
                Kind::Plain
            } else if let Some(href) = self.href(cx, o, recurse)? {
                base = self.read_raw_value(cx, href)?;
                if picked.is_empty() && proto.is_empty() {
                    return Ok(base);
                }
                Kind::Plain
            } else if let Some(s) = cx.slots(o, ObjectClass::External) {
                // (node shows the address; the number that ep9 has for it is as good for telling two apart)
                let id = s.get(0).as_number().unwrap_or(0.0) as u64;
                return self.style(cx, format!("[External: {id:x}]"), "special");
            } else {
                let p = self.ctx_style(cx, o, c, &tag)?;
                if picked.is_empty() && proto.is_empty() {
                    return Ok(format!("{p}{{}}"));
                }
                open = format!("{p}{{");
                Kind::Plain
            };
            braces = (open, "}".to_string());
        }
        if self.depth_exceeded(recurse) {
            let style = match kind {
                Kind::Array(_) => prefix(c, &tag, "Array", ""),
                _ => self.ctx_style(cx, o, c, &tag)?,
            };
            let mut name = style.trim_end().to_string();
            if c.is_some() {
                name = format!("[{name}]");
            }
            return self.style(cx, name, "special");
        }
        if self.path_len >= self.cap {
            let name = match c {
                Some(c) => format!("[{c}]"),
                None => "[Object: null prototype]".to_string(),
            };
            return self.style(cx, name, "special");
        }
        let recurse = recurse + 1;
        self.roots.set(self.path_len, o);
        self.path_len += 1;
        self.current_depth = (!self.nan).then_some(recurse);
        let r = self.entries(cx, o, kind, keys, &picked, recurse, extras);
        self.path_len -= 1;
        let mut output = r?;
        output.extend(proto);
        let mut braces = braces;
        if let Some(n) = self.circular_of(cx, o) {
            let reference = self.style(cx, format!("<ref *{n}>"), "special")?;
            if self.p.compact != Compact::True {
                base = if base.is_empty() {
                    reference
                } else {
                    format!("{reference} {base}")
                };
            } else {
                braces.0 = format!("{reference} {}", braces.0);
            }
        }
        if self.p.sorted != 0 {
            let n_keys = picked.len();
            if extras == Extras::Object {
                self.sort(cx, &mut output, 0)?;
            } else if n_keys > 1 {
                let start = output.len().saturating_sub(n_keys);
                self.sort(cx, &mut output, start)?;
            }
        }
        let res = self.reduce(cx, o, output, &base, &braces, extras, recurse)?;
        self.spend(raw_utf16_len(&res, self.raw_lone));
        Ok(res)
    }

    /// node's budget check: when the text made at one indentation is over 2 ** 27 UTF-16
    /// units, `ctx.depth` becomes -1 so the rest prints at the minimum (a huge object does not
    /// make a huge string).
    fn spend(&mut self, len: usize) {
        let level = self.indentation;
        let total = match self.budget.iter_mut().find(|(l, _)| *l == level) {
            Some((_, b)) => {
                *b += len;
                *b
            }
            None => {
                self.budget.push((level, len));
                len
            }
        };
        if total > 1 << 27 {
            self.p.depth = Some(-1.0);
        }
    }

    /// node's `ctx.sorted`: the entries from `start` on, in the default order or by the
    /// comparator (called as `Array.prototype.sort` calls it).
    fn sort(&mut self, cx: &mut Cx<'s>, output: &mut [String], start: usize) -> JsResult<()> {
        let Some(part) = output.get_mut(start..) else {
            return Ok(());
        };
        if self.p.sorted == 1 {
            let cmp: fn(&str, &str) -> core::cmp::Ordering = if self.raw_lone {
                cmp_raw_utf16
            } else {
                cmp_utf16
            };
            part.sort_by(|a, b| cmp(a, b));
            return Ok(());
        }
        let arr = cx.new_array();
        for (i, s) in part.iter().enumerate() {
            let v = raw_to_js_string(cx, s, self.raw_lone)?;
            cx.set_index(arr, i as u64, v, true)?;
        }
        // node's `ArrayPrototypeSort` (captured by node/util/inspect_glue.rs, RT-PRIMORDIALS).
        let sort = primordial(cx, "ArrayPrototypeSort")?;
        let cmp = self.opts.get(SORTED);
        cx.call(sort, arr, &[cmp])?;
        for (i, s) in part.iter_mut().enumerate() {
            let v = cx.get_index(arr, i as u64)?;
            *s = self.read_raw_value(cx, v)?;
        }
        Ok(())
    }

    /// node's `isURL` and what it shows then. (The first read is node's too: it tells nearly each other object apart.)
    fn href(
        &self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        recurse: usize,
    ) -> JsResult<Option<Local<'s>>> {
        let href = cx.get(o, "href")?;
        if !href.is_string() || self.depth_exceeded(recurse) || !is_url(cx, o)? {
            return Ok(None);
        }
        cx.get(o, "href").map(Some)
    }

    /// node's `getBoxedBase`: `[Number: 1]`, `[String: 'a']` (its index keys are not shown).
    #[expect(clippy::too_many_arguments, reason = "node's getBoxedBase inputs")]
    fn boxed_base(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        ty: &str,
        inner: &str,
        ctor: Option<&str>,
        tag: &str,
        picked: &mut Vec<u32>,
    ) -> JsResult<String> {
        let (fallback, style) = match ty {
            "number" => ("Number", "number"),
            "string" => ("String", "string"),
            "boolean" => ("Boolean", "boolean"),
            "bigint" => ("BigInt", "bigint"),
            _ => ("Symbol", "symbol"),
        };
        if ty == "string" {
            // node: the index keys of a String object are its characters; they are not shown.
            let len = cx.get(o, "length")?.as_number().unwrap_or(0.0) as u64;
            let all = cx.own_property_keys(o)?;
            let mut keep: Vec<u32> = Vec::new();
            for at in picked.iter() {
                let k = cx.get_index(all, u64::from(*at))?;
                if let Some(s) = k.as_string() {
                    let t = cx.to_rust_string(s)?;
                    if t.parse::<u64>()
                        .is_ok_and(|n| n < len && n.to_string() == t)
                    {
                        continue;
                    }
                }
                keep.push(*at);
            }
            *picked = keep;
        }
        let mut base = format!("[{fallback}");
        if Some(fallback) != ctor {
            match ctor {
                None => base.push_str(" (null prototype)"),
                Some(c) => base.push_str(&format!(" ({c})")),
            }
        }
        base.push_str(&format!(": {inner}]"));
        if !tag.is_empty() && Some(tag) != ctor {
            base.push_str(&format!(" [{tag}]"));
        }
        if !picked.is_empty() || self.stylize.is_none() {
            return Ok(base);
        }
        self.style(cx, base, style)
    }

    /// node's `formatError` (in part): the stack (or `[Name: message]`), with node's
    /// `improveStack` head, the stack lines indented at the current level, and the keys
    /// `stack`, `message` and `name` taken out when the stack has them; an own `cause` and an
    /// own array `errors` are added. When node's `getStackString` throws, node's
    /// `ObjectPrototypeToString(err)` (`[object Error]`) with the keys as they are.
    fn error_text(
        &mut self,
        cx: &mut Cx<'s>,
        e: Local<'s, JsObject>,
        ctor: Option<&str>,
        tag: &str,
        keys: Local<'s, JsObject>,
        picked: &mut Vec<u32>,
    ) -> JsResult<String> {
        let stack = match self.stack_string(cx, e) {
            Ok(s) => s,
            Err(t) => {
                cx.catch_exception(t)?;
                let f = primordial(cx, "ObjectPrototypeToString")?;
                let s = cx.call(f, e, &[])?;
                return self.read_raw_value(cx, s);
            }
        };
        let message = match cx.get(e, "message") {
            Ok(m) => Some(m),
            Err(t) => {
                cx.catch_exception(t)?;
                None
            }
        };
        let name = match cx.get(e, "name") {
            Ok(m) => Some(m),
            Err(t) => {
                cx.catch_exception(t)?;
                None
            }
        };
        let mut cached_msg_hit: Option<Option<(usize, usize)>> = None;
        if !self.p.show_hidden && !picked.is_empty() {
            let stack_units = raw_utf16_len(&stack, self.raw_lone);
            let mut keep: Vec<u32> = Vec::with_capacity(picked.len());
            for at in picked.iter() {
                let k = cx.get_index(keys, u64::from(*at))?;
                let t = match k.as_string() {
                    Some(s) => cx.to_rust_string(s)?,
                    None => {
                        keep.push(*at);
                        continue;
                    }
                };
                let drop = match t.as_str() {
                    "stack" => true,
                    "message" | "name" => {
                        let is_msg = t == "message";
                        let v = if is_msg { message } else { name };
                        match v {
                            None => false,
                            Some(v) => match v.as_string() {
                                Some(s) if cx.string_len(s) > stack_units => {
                                    if is_msg {
                                        cached_msg_hit = Some(None);
                                    }
                                    false
                                }
                                Some(s) => {
                                    let needle = self.read_raw_string(cx, s)?;
                                    let hit = raw_find_units_cx(cx, &stack, &needle)?;
                                    if is_msg {
                                        cached_msg_hit = Some(hit);
                                    }
                                    hit.is_some()
                                }
                                None => true,
                            },
                        }
                    }
                    _ => false,
                };
                if !drop {
                    keep.push(*at);
                }
            }
            *picked = keep;
        }
        // node: an own `cause` and an own array `errors` are shown (as `[cause]`, `[errors]`
        // when not enumerable).
        if cx.get_own_property(e, "cause")?.is_some() {
            self.push_key(cx, keys, picked, "cause")?;
        }
        match cx.get(e, "errors") {
            Ok(v) if cx.is_array(v) => {
                if cx.get_own_property(e, "errors")?.is_some() {
                    self.push_key(cx, keys, picked, "errors")?;
                }
            }
            Ok(_) => {}
            Err(t) => {
                cx.catch_exception(t)?;
            }
        }
        let name_text = match name {
            Some(n) if !n.is_undefined_or_null() => self.read_raw_value(cx, n)?,
            _ => "Error".to_string(),
        };
        let (mut stack, stack_unchanged) = match improve_stack_opt(&stack, ctor, &name_text, tag) {
            Some(improved) => (improved, false),
            None => (stack, true),
        };
        // node: `(message && stack.indexOf(message)) || -1`, past the message when found.
        let pos = if stack_unchanged
            && let Some(hit) = cached_msg_hit
            && message.is_some_and(|m| m.is_string() && cx.to_boolean(m))
        {
            hit.filter(|(u, _)| *u > 0).map(|(_, end)| end).unwrap_or(0)
        } else {
            let stack_units = raw_utf16_len(&stack, self.raw_lone);
            let msg = match message {
                Some(m) if cx.to_boolean(m) => {
                    let m_s = match m.as_string() {
                        Some(s) => s,
                        None => cx.to_string(m)?,
                    };
                    if cx.string_len(m_s) > stack_units {
                        None
                    } else {
                        Some(self.read_raw_string(cx, m_s)?)
                    }
                }
                _ => None,
            };
            match msg.as_deref() {
                Some(m) => raw_find_units_cx(cx, &stack, m)?
                    .filter(|(u, _)| *u > 0)
                    .map(|(_, end)| end)
                    .unwrap_or(0),
                None => 0,
            }
        };
        let frames = stack.get(pos..).and_then(|s| s.find("\n    at"));
        if frames.is_none() {
            stack = format!("[{stack}]");
        }
        if self.indentation != 0 {
            let ind = format!("\n{}", " ".repeat(self.indentation));
            stack = stack.replace('\n', &ind);
        }
        Ok(stack)
    }

    /// node's `getStackString`: the `stack` of `e` (a read that throws counts as none) when it
    /// is a string; for another truthy value, `Error.prototype.toString` of `e`, a line break,
    /// 4 spaces and the value ([`Self::stack_value`]); else `Error.prototype.toString` of `e`.
    fn stack_string(&mut self, cx: &mut Cx<'s>, e: Local<'s, JsObject>) -> JsResult<String> {
        let stack = match cx.get(e, "stack") {
            Ok(s) => s,
            Err(t) => {
                cx.catch_exception(t)?;
                Local::undefined()
            }
        };
        if !cx.to_boolean(stack) {
            return self.error_to_string(cx, e);
        }
        if let Some(s) = stack.as_string() {
            return self.read_raw_string(cx, s);
        }
        let r = self.stack_value(cx, e, stack)?;
        let head = self.error_to_string(cx, e)?;
        Ok(format!("{head}\n    {r}"))
    }

    /// The stack value `v` of the error `e` as node's `getStackString` formats it: `e` on the
    /// path (a cycle back to it prints `[Circular *n]`), 4 more spaces of indentation and node's
    /// `recurseTimes` undefined (see [`Inspector::nan`]). With no depth limit, the path can
    /// pass this call's list: the value gets a list of `MAX_PATH` slots (as `depth: null`),
    /// with the path and the cycle targets copied in, and the new cycle targets copied back.
    fn stack_value(
        &mut self,
        cx: &mut Cx<'s>,
        e: Local<'s, JsObject>,
        v: Local<'s>,
    ) -> JsResult<String> {
        if self.cap >= MAX_PATH {
            return self.stack_value_here(cx, e, v);
        }
        let roots = cx.scratch_list();
        for _ in 0..MAX_PATH * 2 {
            roots.push(Local::undefined());
        }
        for i in 0..self.path_len {
            roots.set(i, self.roots.get(i));
        }
        for i in 0..self.circular_len {
            roots.set(MAX_PATH + i, self.roots.get(self.cap + i));
        }
        let mut inner = Inspector {
            roots: &roots,
            cap: MAX_PATH,
            path_len: self.path_len,
            circular_len: self.circular_len,
            indentation: self.indentation,
            current_depth: self.current_depth,
            nan: self.nan,
            opts: self.opts,
            p: self.p,
            stylize: self.stylize,
            colors: self.colors,
            budget: std::mem::take(&mut self.budget),
            typed_buffer: false,
            raw_lone: self.raw_lone,
        };
        let r = inner.stack_value_here(cx, e, v);
        let n = inner.circular_len.min(self.cap);
        for i in self.circular_len..n {
            self.roots.set(self.cap + i, roots.get(MAX_PATH + i));
        }
        self.circular_len = n;
        self.budget = std::mem::take(&mut inner.budget);
        self.p.depth = inner.p.depth;
        self.current_depth = inner.current_depth;
        self.raw_lone |= inner.raw_lone;
        r
    }

    /// [`Self::stack_value`] on this inspector's list.
    fn stack_value_here(
        &mut self,
        cx: &mut Cx<'s>,
        e: Local<'s, JsObject>,
        v: Local<'s>,
    ) -> JsResult<String> {
        if self.path_len >= self.cap {
            // ep9's path limit (`MAX_PATH` objects; node goes on until its stack overflows).
            return self.style(cx, "[Object]".to_string(), "special");
        }
        self.roots.set(self.path_len, e);
        self.path_len += 1;
        let nan = std::mem::replace(&mut self.nan, true);
        self.indentation += 4;
        let r = self.value(cx, v, 0);
        self.indentation -= 4;
        self.nan = nan;
        self.path_len -= 1;
        r
    }

    /// Adds the own key `name` (an index into `keys`) to `picked` if it is not there.
    fn push_key(
        &mut self,
        cx: &mut Cx<'s>,
        keys: Local<'s, JsObject>,
        picked: &mut Vec<u32>,
        name: &str,
    ) -> JsResult<()> {
        let n = array_length(cx, keys)? as u32;
        for i in 0..n {
            let k = cx.get_index(keys, u64::from(i))?;
            if let Some(s) = k.as_string()
                && cx.to_rust_string(s)? == name
            {
                if !picked.contains(&i) {
                    picked.push(i);
                }
                return Ok(());
            }
        }
        Ok(())
    }

    /// node's `formatArrayBuffer`: `[Uint8Contents]: <01 02 ...>` (the first `maxArrayLength`
    /// bytes in hex) or `(detached)`.
    fn buffer_contents(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<String> {
        if cx.is_detached_buffer(o) {
            return self.style(cx, "(detached)".to_string(), "special");
        }
        let len = cx.array_buffer_byte_length(o)?;
        let max = self.p.max_array;
        let shown = if (len as f64) < max {
            len
        } else {
            max.max(0.0) as u64
        };
        let mut text = String::with_capacity(shown as usize * 3);
        for i in 0..shown {
            // Element row 1 is Uint8.
            let b = cx.get_value_from_buffer(o, i, 1, true)?;
            let b = b.as_number().unwrap_or(0.0) as u8;
            if i > 0 {
                text.push(' ');
            }
            text.push_str(&format!("{b:02x}"));
        }
        let remaining = len as f64 - max;
        if remaining > 0.0 {
            let plural = if remaining > 1.0 { "s" } else { "" };
            text.push_str(&format!(" ... {remaining} more byte{plural}"));
        }
        let label = self.style(cx, "[Uint8Contents]".to_string(), "special")?;
        Ok(format!("{label}: <{text}>"))
    }

    /// node's `formatExtraProperties`: `[key]: value` of `o[key]` (when the read or the format
    /// throws, of `o.buffer[key]`), `typed` as node's `typedArray` argument.
    fn extra_property(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        key: &str,
        recurse: usize,
        typed: bool,
    ) -> JsResult<String> {
        let first = match cx.get(o, key) {
            Ok(v) => self.extra_value(cx, v, recurse, typed),
            Err(t) => Err(t),
        };
        let str = match first {
            Ok(s) => s,
            Err(t) => {
                cx.catch_exception(t)?;
                let buffer = cx.get(o, "buffer")?;
                let v = match buffer.as_object() {
                    Some(b) => cx.get(b, key)?,
                    None => {
                        let b = cx.to_object(buffer)?;
                        cx.get(b, key)?
                    }
                };
                self.extra_value(cx, v, recurse, typed)?
            }
        };
        let name = self.style(cx, format!("[{key}]"), "string")?;
        Ok(format!("{name}: {str}"))
    }

    /// The value part of [`Self::extra_property`] (two more spaces of indentation).
    fn extra_value(
        &mut self,
        cx: &mut Cx<'s>,
        v: Local<'s>,
        recurse: usize,
        typed: bool,
    ) -> JsResult<String> {
        self.indentation += 2;
        self.typed_buffer = typed;
        let r = self.value(cx, v, recurse);
        self.typed_buffer = false;
        self.indentation -= 2;
        r
    }

    /// node's formatter output for `kind` (the items, the bytes, the extra keys), then the own
    /// keys `picked` of `keys`.
    #[expect(clippy::too_many_arguments, reason = "node's formatter inputs")]
    fn entries(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        kind: Kind,
        keys: Local<'s, JsObject>,
        picked: &[u32],
        recurse: usize,
        extras: Extras,
    ) -> JsResult<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        match kind {
            Kind::Array(len) => self.array_items(cx, o, len, recurse, &mut out)?,
            Kind::Typed(len, _) => {
                let max = self.p.max_array.max(0.0);
                let shown = if (len as f64) < max { len } else { max as u64 };
                for i in 0..shown {
                    let v = cx.get_index(o, i)?;
                    let s = self.primitive(cx, v)?;
                    out.push(s);
                }
                if len > shown {
                    let rest = len - shown;
                    out.push(format!(
                        "... {rest} more item{}",
                        if rest > 1 { "s" } else { "" }
                    ));
                }
            }
            Kind::Map | Kind::Set => {
                let class = if matches!(kind, Kind::Map) {
                    ObjectClass::Map
                } else {
                    ObjectClass::Set
                };
                let size = cx.collection_size(o, class)? as u64;
                let max = self.p.max_array.max(0.0);
                let shown = if (size as f64) < max {
                    size
                } else {
                    max as u64
                };
                let mut cur = cx.collection_cursor(o, class)?;
                self.indentation += 2;
                let mut n = 0u64;
                while let Some((key, value)) = cx.collection_next(&mut cur) {
                    if n >= shown {
                        break;
                    }
                    let ks = self.value(cx, key, recurse)?;
                    if class == ObjectClass::Map {
                        let vs = self.value(cx, value, recurse)?;
                        out.push(format!("{ks} => {vs}"));
                    } else {
                        out.push(ks);
                    }
                    n += 1;
                }
                self.indentation -= 2;
                let rest = size - shown;
                if rest > 0 {
                    out.push(format!(
                        "... {rest} more item{}",
                        if rest > 1 { "s" } else { "" }
                    ));
                }
            }
            Kind::Rest => self.rest_of_iterator(cx, o, recurse, &mut out)?,
            Kind::Promise => match cx.promise_state(o)? {
                PromiseState::Pending => out.push(self.style(cx, "<pending>".into(), "special")?),
                state => {
                    let v = cx.promise_result(o)?;
                    self.indentation += 2;
                    let s = self.value(cx, v, recurse);
                    self.indentation -= 2;
                    let s = s?;
                    out.push(if state == PromiseState::Rejected {
                        let r = self.style(cx, "<rejected>".into(), "special")?;
                        format!("{r} {s}")
                    } else {
                        s
                    });
                }
            },
            Kind::Weak => out.push(self.style(cx, "<items unknown>".into(), "special")?),
            Kind::Buffer(true) => {
                let s = self.buffer_contents(cx, o)?;
                out.push(s);
            }
            Kind::Plain | Kind::Module | Kind::Error | Kind::Buffer(false) | Kind::DataView => {}
        }
        let (extra, typed): (&[&str], bool) = match kind {
            Kind::Typed(_, true) => (
                &[
                    "BYTES_PER_ELEMENT",
                    "length",
                    "byteLength",
                    "byteOffset",
                    "buffer",
                ],
                true,
            ),
            Kind::Buffer(contents) => (&["byteLength"], !contents),
            Kind::DataView => (&["byteLength", "byteOffset", "buffer"], false),
            _ => (&[], false),
        };
        for key in extra {
            let s = self.extra_property(cx, o, key, recurse, typed)?;
            out.push(s);
        }
        for at in picked {
            let k = cx.get_index(keys, u64::from(*at))?;
            if matches!(kind, Kind::Module) {
                // (node's `formatNamespaceObject`)
                let key = cx.to_property_key(k)?;
                if let Err(t) = cx.get_own_property(o, key) {
                    cx.catch_exception(t)?;
                    let name = self.key_name(cx, k, true)?;
                    let text = self.style(cx, "<uninitialized>".to_string(), "special")?;
                    out.push(format!("{name}: {text}"));
                    continue;
                }
            }
            let s = self.property(cx, o, k, recurse, extras)?;
            out.push(s);
        }
        Ok(out)
    }

    /// node's `formatMapIterator` and `formatSetIterInner`: the iterator does not move.
    fn rest_of_iterator(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        recurse: usize,
        out: &mut Vec<String>,
    ) -> JsResult<()> {
        let Some((part, Some(mut cursor))) = cx.collection_iterator_rest(o) else {
            return Ok(());
        };
        let most = self.p.max_array.max(0.0);
        let mut rest = 0u64;
        self.indentation += 2;
        while let Some((key, value)) = cx.collection_next(&mut cursor) {
            if out.len() as f64 >= most {
                rest += 1;
                continue;
            }
            let text = match part {
                IteratorPart::Key => self.value(cx, key, recurse)?,
                IteratorPart::Item => self.value(cx, value, recurse)?,
                IteratorPart::Entry => {
                    let both: Vec<String> = vec![
                        self.value(cx, key, recurse)?,
                        self.value(cx, value, recurse)?,
                    ];
                    let braces = ("[".to_string(), "]".to_string());
                    self.reduce(cx, o, both, "", &braces, Extras::Array, recurse)?
                }
            };
            out.push(text);
        }
        self.indentation -= 2;
        if rest > 0 {
            let s = if rest > 1 { "s" } else { "" };
            out.push(format!("... {rest} more item{s}"));
        }
        Ok(())
    }

    /// node's `reduceToSingleString`.
    #[expect(
        clippy::too_many_arguments,
        reason = "node's reduceToSingleString inputs"
    )]
    fn reduce(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        output: Vec<String>,
        base: &str,
        braces: &(String, String),
        extras: Extras,
        recurse: usize,
    ) -> JsResult<String> {
        let base_sp = if base.is_empty() {
            String::new()
        } else {
            format!("{base} ")
        };
        if self.p.compact != Compact::True {
            let mut output = output;
            if let Compact::Num(c) = self.p.compact
                && c >= 1.0
            {
                let entries = output.len();
                if extras == Extras::Array && entries > 6 {
                    output = self.group(cx, o, output)?;
                }
                // node: `ctx.currentDepth - recurseTimes < ctx.compact` (false when NaN).
                let near = self
                    .current_depth
                    .is_some_and(|d| (d as f64) - (recurse as f64) < c);
                if near && entries == output.len() {
                    let start = output.len()
                        + self.indentation
                        + raw_utf16_len(&braces.0, self.raw_lone)
                        + raw_utf16_len(base, self.raw_lone)
                        + 10;
                    if self.below_break_length(&output, start, base) {
                        let joined = output.join(", ");
                        if !joined.contains('\n') {
                            return Ok(format!("{base_sp}{} {joined} {}", braces.0, braces.1));
                        }
                    }
                }
            }
            let ind = format!("\n{}", " ".repeat(self.indentation));
            let sep = format!(",{ind}  ");
            return Ok(format!(
                "{base_sp}{}{ind}  {}{ind}{}",
                braces.0,
                output.join(&sep),
                braces.1
            ));
        }
        if self.below_break_length(&output, 0, base) {
            let b = if base.is_empty() {
                String::new()
            } else {
                format!(" {base}")
            };
            return Ok(format!(
                "{}{b} {} {}",
                braces.0,
                output.join(", "),
                braces.1
            ));
        }
        let ind = " ".repeat(self.indentation);
        let ln = if base.is_empty() && raw_utf16_len(&braces.0, self.raw_lone) == 1 {
            " ".to_string()
        } else {
            let b = if base.is_empty() {
                String::new()
            } else {
                format!(" {base}")
            };
            format!("{b}\n{ind}  ")
        };
        Ok(format!(
            "{}{ln}{} {}",
            braces.0,
            output.join(&format!(",\n{ind}  ")),
            braces.1
        ))
    }

    /// node's `isBelowBreakLength`.
    fn below_break_length(&self, output: &[String], start: usize, base: &str) -> bool {
        let bl = self.p.break_length;
        if bl == f64::INFINITY {
            if !base.is_empty() && base.contains('\n') {
                return false;
            }
            return !output.iter().any(|s| s.contains('\n'));
        }
        let mut total = output.len() + start;
        if (total + output.len()) as f64 > bl {
            return false;
        }
        for e in output {
            let room = bl - total as f64;
            let cap = if room >= 1e15 {
                usize::MAX
            } else {
                room as usize
            };
            total += visible_len_capped_raw(e, self.colors, self.raw_lone, cap);
            if total as f64 > bl {
                return false;
            }
        }
        base.is_empty() || !base.contains('\n')
    }

    /// node's `groupArrayElements`: more than 6 short items go into columns.
    fn group(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        output: Vec<String>,
    ) -> JsResult<Vec<String>> {
        let mut total = 0usize;
        let mut max_len = 0usize;
        // node: `ctx.maxArrayLength < output.length` keeps the last entry out of the grid (the
        // "... more items" entry, or with no cut the last extra key, as node does).
        let more = self.p.max_array < output.len() as f64;
        let out_len = if more { output.len() - 1 } else { output.len() };
        let sep_space = 2usize;
        let data_len: Vec<usize> = output
            .iter()
            .take(out_len)
            .map(|s| visible_len_capped_raw(s, self.colors, self.raw_lone, usize::MAX))
            .collect::<Vec<usize>>();
        for len in &data_len {
            total += len + sep_space;
            max_len = max_len.max(*len);
        }
        let actual_max = max_len + sep_space;
        let bl = self.p.break_length;
        if ((actual_max * 3 + self.indentation) as f64) < bl
            && (total as f64 / actual_max as f64 > 5.0 || max_len <= 6)
        {
            let approx_char_heights = 2.5f64;
            let average_bias = (actual_max as f64 - total as f64 / output.len() as f64).sqrt();
            let biased_max = (actual_max as f64 - 3.0 - average_bias).max(1.0);
            let columns = ((approx_char_heights * biased_max * out_len as f64).sqrt() / biased_max)
                .round()
                .min(((bl - self.indentation as f64) / actual_max as f64).floor())
                .min(match self.p.compact {
                    Compact::Num(c) => c * 4.0,
                    _ => f64::NAN,
                })
                .min(15.0);
            let columns = if columns.is_nan() {
                0
            } else {
                columns as usize
            };
            if columns <= 1 {
                return Ok(output);
            }
            let mut max_line: Vec<usize> = Vec::with_capacity(columns);
            for i in 0..columns {
                let mut line = 0usize;
                let mut j = i;
                while j < out_len {
                    line = line.max(data_len.get(j).copied().unwrap_or(0));
                    j += columns;
                }
                max_line.push(line + sep_space);
            }
            // Numbers and bigints go to the right; any other item puts all to the left.
            let mut pad_start = true;
            for i in 0..output.len() {
                let v = cx.get_index(o, i as u64)?;
                let t = cx.type_of(v);
                if t != "number" && t != "bigint" {
                    pad_start = false;
                    break;
                }
            }
            let mut tmp: Vec<String> = Vec::new();
            let mut i = 0;
            while i < out_len {
                let max = (i + columns).min(out_len);
                let mut line = String::new();
                // node pads `${output[j]}, ` to `maxLineLength[j - i] + output[j].length -
                // dataLen[j]` units, so the fill is `maxLineLength[j - i] - 2 - dataLen[j]`
                // spaces, with no unit of `output[j]` itself (bytes, chars, colors) in it.
                let fill = |col: usize, j: usize| {
                    let w = max_line.get(col).copied().unwrap_or(0);
                    w.saturating_sub(sep_space + data_len.get(j).copied().unwrap_or(0))
                };
                for j in i..max - 1 {
                    let cell = format!("{}, ", output.get(j).map_or("", String::as_str));
                    line.push_str(&pad(&cell, fill(j - i, j), pad_start));
                }
                let last = output.get(max - 1).map_or("", String::as_str);
                if pad_start {
                    line.push_str(&pad(last, fill(max - 1 - i, max - 1), true));
                } else {
                    line.push_str(last);
                }
                tmp.push(line);
                i += columns;
            }
            if more && let Some(last) = output.last() {
                tmp.push(last.clone());
            }
            return Ok(tmp);
        }
        Ok(output)
    }
}

/// node's `remainingText`: `... n more item(s)`.
fn more_items(n: u64) -> String {
    format!("... {n} more item{}", if n > 1 { "s" } else { "" })
}

/// Indices probed one by one before [`next_index_key`] reads the own key list.
const PROBE: u64 = 64;

/// The own key list of an array that [`next_index_key`] walks: the keys, their count and the
/// next position.
type KeyWalk<'s> = (Local<'s, JsObject>, u64, u64);

/// The first index `j` in `from..len` that is an own enumerable property of `o` (a key of
/// node's `ObjectKeys`), else `None`. A short run of holes is probed index by index; past
/// `PROBE` holes, the own key list (made once, in `list`) is walked in order, as node walks
/// `ObjectKeys`: a key that is not an index ends the walk.
fn next_index_key<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    from: u64,
    len: u64,
    list: &mut Option<KeyWalk<'s>>,
) -> JsResult<Option<u64>> {
    if list.is_none() {
        let stop = len.min(from.saturating_add(PROBE));
        for j in from..stop {
            let key = cx.to_property_key(Local::number(j as f64))?;
            if cx
                .get_own_property(o, key)?
                .is_some_and(|d| d.enumerable == Some(true))
            {
                return Ok(Some(j));
            }
        }
        if stop >= len {
            return Ok(None);
        }
        let keys = cx.own_property_keys(o)?;
        let n = array_length(cx, keys.into())?;
        *list = Some((keys.into(), n, 0));
    }
    let Some((keys, n, at)) = list.as_mut() else {
        return Ok(None);
    };
    while *at < *n {
        let k = cx.get_index(*keys, *at)?;
        *at += 1;
        let Some(s) = k.as_string() else {
            return Ok(None);
        };
        let t = cx.to_rust_string(s)?;
        // node's `numberRegExp` (/^(0|[1-9][0-9]*)$/) and its 2 ** 32 - 2 limit.
        let canonical = t == "0"
            || (t.starts_with(|c: char| ('1'..='9').contains(&c))
                && t.bytes().all(|b| b.is_ascii_digit()));
        let Some(j) = t
            .parse::<u64>()
            .ok()
            .filter(|j| canonical && *j <= 4_294_967_294)
        else {
            return Ok(None);
        };
        if j < from {
            continue;
        }
        if j >= len {
            return Ok(None);
        }
        let key = cx.to_property_key(k)?;
        if cx
            .get_own_property(o, key)?
            .is_some_and(|d| d.enumerable == Some(true))
        {
            return Ok(Some(j));
        }
    }
    Ok(None)
}

/// `s` with `fill` spaces at the start or the end.
fn pad(s: &str, fill: usize, start: bool) -> String {
    let fill = " ".repeat(fill);
    if start {
        format!("{fill}{s}")
    } else {
        format!("{s}{fill}")
    }
}

/// The mark of a lone surrogate in the text of a string: 4 hex digits follow, its code unit. A program
/// can have this character in its strings too: in a text with marks it is [`LONE_ITSELF`].
const LONE: char = '\u{fffe}';

/// The mark for the character [`LONE`] of the program.
const LONE_ITSELF: &str = "\u{fffe}fffe";

/// The text of `s`, and whether it has marks: it has one for each lone surrogate, and if there is one,
/// then also for each [`LONE`] of the program.
fn text_with_lone<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<(String, bool)> {
    let text = cx.to_rust_string(s)?;
    if !text.contains('\u{fffd}') {
        return Ok((text, false));
    }
    let flat = cx.flatten(s)?;
    let units = (0..).map_while(|i| cx.code_unit_at(flat, i));
    let mut lone = false;
    let mut out = String::with_capacity(text.len());
    for c in char::decode_utf16(units) {
        match c {
            Ok(LONE) => out.push_str(LONE_ITSELF),
            Ok(c) => out.push(c),
            Err(e) => {
                lone = true;
                out.push_str(&format!("{LONE}{:x}", e.unpaired_surrogate()));
            }
        }
    }
    Ok(if lone { (out, true) } else { (text, false) })
}

/// The first `keep` UTF-16 units of `text` (`lone`: it has marks, and one is 1 unit). The number: the
/// high surrogate of a character whose half is the last of them.
fn first_units(text: &str, lone: bool, keep: usize) -> (&str, Option<u16>) {
    let (mut n, mut chars) = (0, text.char_indices());
    while let Some((at, c)) = chars.next() {
        let before = text.get(..at).unwrap_or_default();
        if n == keep {
            return (before, None);
        }
        let mut pair = [0; 2];
        if let [high, _] = c.encode_utf16(&mut pair)
            && n + 1 == keep
        {
            return (before, Some(*high));
        }
        n += c.len_utf16();
        if lone && c == LONE {
            chars.nth(3); // the digits of the mark
        }
    }
    (text, None)
}

/// node prints a lone surrogate as `\uXXXX` (lower-case hex): writes the escape for each mark in
/// `s`, if it has them (`lone`).
fn escape_lone(s: String, lone: bool) -> String {
    if !lone {
        return s;
    }
    let mut out = String::with_capacity(s.len());
    for (i, part) in s.split(LONE).enumerate() {
        match part.strip_prefix("fffe") {
            _ if i == 0 => out.push_str(part),
            Some(rest) => {
                out.push(LONE);
                out.push_str(rest);
            }
            None => {
                out.push_str("\\u");
                out.push_str(part);
            }
        }
    }
    out
}

/// node's escape of a symbol key's text (`strEscapeSequencesReplacer` with `escapeFn`).
fn escape_key_symbol(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let n = c as u32;
        match c {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            _ if n < 0x20 || (0x7f..=0x9f).contains(&n) => out.push_str(&format!("\\x{n:02X}")),
            _ => out.push(c),
        }
    }
    out
}

/// The TypedArray name of a Table 71 row.
pub(crate) fn typed_name(row: u8) -> &'static str {
    match row {
        0 => "Int8Array",
        1 => "Uint8Array",
        2 => "Uint8ClampedArray",
        3 => "Int16Array",
        4 => "Uint16Array",
        5 => "Int32Array",
        6 => "Uint32Array",
        7 => "BigInt64Array",
        8 => "BigUint64Array",
        9 => "Float16Array",
        10 => "Float32Array",
        _ => "Float64Array",
    }
}

impl<'s> Inspector<'_, 's> {
    /// node's `getCtxStyle`: with no constructor, the fallback is V8's GetConstructorName
    /// (`internal_constructor_name`), `Object` when it equals the tag.
    fn ctx_style(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        ctor: Option<&str>,
        tag: &str,
    ) -> JsResult<String> {
        if ctor.is_some() {
            return Ok(prefix(ctor, tag, "", ""));
        }
        let mut fallback = self.internal_constructor_name(cx, o)?;
        if fallback == tag {
            fallback = "Object".to_string();
        }
        Ok(prefix(ctor, tag, &fallback, ""))
    }

    /// V8's JSReceiver::GetConstructorName for an object with no constructor on its chain: an own
    /// `@@toStringTag` data property that is a string on the chain (no getter runs), a
    /// `constructor` data property of a prototype (a function whose name is not empty or
    /// `Object`), else the class name (`Array`, `Function`, `Object`).
    fn internal_constructor_name(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
    ) -> JsResult<String> {
        let tag_key = sym_well_known(cx, "toStringTag")?;
        let mut p = o;
        for _ in 0..1000 {
            if cx.is_proxy(p) {
                break;
            }
            if let Some(d) = cx.get_own_property(p, tag_key)?
                && let Some(s) = d.value.and_then(|v| v.as_string())
            {
                return self.read_raw_string(cx, s);
            }
            if !cx.is_strictly_equal(p, o)
                && let Some(d) = cx.get_own_property(p, "constructor")?
                && let Some(f) = d
                    .value
                    .filter(Local::is_callable)
                    .and_then(|v| v.as_object())
            {
                let name = cx.get(f, "name")?;
                if let Some(s) = name.as_string() {
                    let s = self.read_raw_string(cx, s)?;
                    if !s.is_empty() && s != "Object" {
                        return Ok(s);
                    }
                }
            }
            match cx.get_prototype_of(p)?.as_object() {
                Some(next) => p = next,
                None => break,
            }
        }
        Ok(if cx.is_array(o) {
            "Array"
        } else if o.is_callable() {
            "Function"
        } else {
            "Object"
        }
        .to_string())
    }
}

/// Sentinel prefix for a raw UTF-16 lone surrogate carried through Rust `String` output until
/// conversion back to a `JsString`: `RAW_LONE` + 4 lowercase hex digits (`RAW_LONE_ITSELF` for a
/// literal `U+FFFF`).
const RAW_LONE: char = '\u{ffff}';
const RAW_LONE_ITSELF: &str = "\u{ffff}ffff";

fn raw_utf16_len(s: &str, raw_lone: bool) -> usize {
    let n = utf16_len(s);
    if raw_lone {
        n.saturating_sub(4 * s.matches(RAW_LONE).count())
    } else {
        n
    }
}

#[inline(never)]
fn poll_opt(cx: &mut Option<&mut Cx<'_>>) -> JsResult<()> {
    if let Some(cx) = cx.as_deref_mut() {
        cx.poll_interrupt_now()?;
    }
    Ok(())
}

/// Streams decoded UTF-16 code units from a `RAW_LONE`-encoded string along with the valid UTF-8
/// end byte offset of each unit's source representation, without allocating a haystack buffer.
/// Polls interrupts every 4,096 source chars when `cx` is `Some` and stops early when `visit`
/// returns `true`.
#[inline(never)]
fn for_each_raw_unit(
    s: &str,
    cx: &mut Option<&mut Cx<'_>>,
    visit: &mut dyn FnMut(u16, usize) -> bool,
) -> JsResult<()> {
    let mut chars = s.char_indices();
    let mut step = 0usize;
    while let Some((start, c)) = chars.next() {
        step += 1;
        if step & 0xfff == 0 {
            poll_opt(cx)?;
        }
        if c == RAW_LONE {
            let after_mark = start + RAW_LONE.len_utf8();
            if let Some(hex) = s.get(after_mark..after_mark + 4)
                && hex.is_ascii()
                && let Ok(u) = u16::from_str_radix(hex, 16)
            {
                let end = after_mark + 4;
                for _ in 0..4 {
                    chars.next();
                }
                if visit(u, end) {
                    return Ok(());
                }
                continue;
            }
        }
        let end = start + c.len_utf8();
        let mut buf = [0u16; 2];
        for u in c.encode_utf16(&mut buf).iter().copied() {
            if visit(u, end) {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Decodes up to `max_units` UTF-16 units from `s`, returning `Ok(None)` immediately if `s`
/// contains more than `max_units` decoded UTF-16 units (avoids scanning or allocating for needles
/// that cannot fit in the haystack).
fn decode_raw_needle_bounded(
    s: &str,
    max_units: usize,
    cx: &mut Option<&mut Cx<'_>>,
) -> JsResult<Option<Vec<u16>>> {
    let mut out: Vec<u16> = Vec::with_capacity(s.len().min(max_units));
    let mut too_long = false;
    for_each_raw_unit(s, cx, &mut |u, _| {
        if out.len() >= max_units {
            too_long = true;
            return true;
        }
        out.push(u);
        false
    })?;
    if too_long { Ok(None) } else { Ok(Some(out)) }
}

/// Parses a 7-byte `RAW_LONE` escape at byte 0 of `s`, returning the decoded `u16` code unit.
fn parse_raw_escape_at(s: &str) -> Option<u16> {
    let rest = s.strip_prefix(RAW_LONE)?;
    let hex = rest.get(..4)?;
    if !hex.is_ascii() {
        return None;
    }
    u16::from_str_radix(hex, 16).ok()
}

/// Strips a leading lone low surrogate (`0xDC00..=0xDFFF`) and/or trailing lone high surrogate
/// (`0xD800..=0xDBFF`) from a `RAW_LONE`-encoded needle.
fn strip_boundary_surrogates(needle: &str) -> (Option<u16>, &str, Option<u16>) {
    let mut core = needle;
    let lead_lo = parse_raw_escape_at(core)
        .filter(|&u| (0xDC00..=0xDFFF).contains(&u))
        .inspect(|_| {
            if let Some(rest) = core.get(7..) {
                core = rest;
            }
        });
    let trail_hi = core
        .len()
        .checked_sub(7)
        .and_then(|pos| core.get(pos..))
        .and_then(parse_raw_escape_at)
        .filter(|&u| (0xD800..=0xDBFF).contains(&u))
        .inspect(|_| {
            if let Some(head) = core.get(..core.len().saturating_sub(7)) {
                core = head;
            }
        });
    (lead_lo, core, trail_hi)
}

/// True if `haystack` contains any 4-byte UTF-8 supplementary character whose low surrogate equals
/// `lead_lo` or whose high surrogate equals `trail_hi`. Zero allocation.
fn has_matching_pair_boundary(haystack: &str, lead_lo: Option<u16>, trail_hi: Option<u16>) -> bool {
    if lead_lo.is_none() && trail_hi.is_none() {
        return false;
    }
    if !haystack.as_bytes().iter().any(|&b| b >= 0xF0) {
        return false;
    }
    let mut buf = [0u16; 2];
    for c in haystack.chars() {
        if c as u32 >= 0x10000 {
            let pair = c.encode_utf16(&mut buf);
            if let (Some(hi), Some(&ph)) = (trail_hi, pair.first())
                && hi == ph
            {
                return true;
            }
            if let (Some(lo), Some(&pl)) = (lead_lo, pair.get(1))
                && lo == pl
            {
                return true;
            }
        }
    }
    false
}

/// If byte offset `p` in `s` lies inside the 4-hex-digit payload of a `RAW_LONE` escape
/// (`\u{ffff}xxxx`, where `\u{ffff}` is 3 UTF-8 bytes `[0xEF, 0xBF, 0xBF]`), returns the byte
/// offset immediately after that 7-byte escape (`mark + 7`).
fn raw_escape_end(s: &str, p: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    for d in 0..4usize {
        let Some(mark) = p.checked_sub(3 + d) else {
            continue;
        };
        if bytes.get(mark..mark + 3) == Some(&[0xEF, 0xBF, 0xBF])
            && let Some(hex) = s.get(mark + 3..mark + 7)
            && hex.is_ascii()
            && hex.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(mark + 7);
        }
    }
    None
}

/// Checks whether `haystack` contains `needle` as decoded UTF-16 code units, never matching inside
/// `RAW_LONE` hex payloads. Zero overhead when neither string contains `RAW_LONE`.
fn raw_contains(haystack: &str, needle: &str) -> bool {
    if !haystack.contains(RAW_LONE) && !needle.contains(RAW_LONE) {
        return haystack.contains(needle);
    }
    raw_find_units(None, haystack, needle)
        .ok()
        .flatten()
        .is_some()
}

/// Interrupt-aware linear-time streaming decoded UTF-16 search for `error_text`.
fn raw_find_units_cx<'s>(
    cx: &mut Cx<'s>,
    haystack: &str,
    needle: &str,
) -> JsResult<Option<(usize, usize)>> {
    raw_find_units(Some(cx), haystack, needle)
}

/// Finds the first decoded UTF-16 match of `needle` in `haystack` in O(|haystack| + |needle|)
/// linear time, returning `(utf16_start_unit, raw_end_byte)` where `raw_end_byte` is a valid
/// UTF-8 boundary in `haystack` at or immediately after the matched units.
///
/// - When no 4-byte supplementary character in `haystack` collides with a boundary lone surrogate
///   of `needle` (and `needle` does not begin with hex digits immediately before a `RAW_LONE`
///   mark), every UTF-16 match corresponds bijectively to an exact UTF-8 match outside `RAW_LONE`
///   hex payloads: Rust's O(1)-space Two-Way `str::find` runs with zero heap allocation (and an
///   ASCII/BMP haystack without `RAW_LONE` rejects any `RAW_LONE` needle in O(1) memory).
/// - Otherwise rejects needles longer than the haystack before allocating, and runs streaming KMP
///   with `u32` failure links and zero haystack allocation.
#[inline(never)]
fn raw_find_units(
    mut cx: Option<&mut Cx<'_>>,
    haystack: &str,
    needle: &str,
) -> JsResult<Option<(usize, usize)>> {
    if needle.is_empty() {
        return Ok(Some((0, 0)));
    }
    let hay_has_mark = haystack.contains(RAW_LONE);
    let needle_has_mark = needle.contains(RAW_LONE);
    if !hay_has_mark && !needle_has_mark {
        let Some(p) = haystack.find(needle) else {
            return Ok(None);
        };
        let unit_pos = haystack.get(..p).map_or(0, utf16_len);
        return Ok(Some((unit_pos, p + needle.len())));
    }
    let (lead_lo, core, trail_hi) = if needle_has_mark {
        strip_boundary_surrogates(needle)
    } else {
        (None, needle, None)
    };
    let pair_collision = has_matching_pair_boundary(haystack, lead_lo, trail_hi);
    // If haystack has no RAW_LONE marks, a needle with RAW_LONE can match ONLY via a boundary
    // lone surrogate colliding with a 4-byte supplementary char (and with no interior RAW_LONE).
    if !hay_has_mark && needle_has_mark && (!pair_collision || core.contains(RAW_LONE)) {
        return Ok(None);
    }
    if !pair_collision {
        // Bijective zero-allocation Two-Way search skipping 4-hex-digit escape payloads.
        // When `needle` has no `RAW_LONE`, matches starting inside escape payloads cannot overlap
        // the next escape, so skipping stays strictly O(|haystack| + |needle|) with zero allocs.
        // When `needle` also has `RAW_LONE`, hitting an escape payload breaks immediately into
        // the single-pass streaming KMP below so overlapping periodic escapes stay O(|h| + |n|).
        let mut from = 0usize;
        let mut skips = 0usize;
        let mut hit_marked_escape = false;
        while let Some(slice) = haystack.get(from..) {
            let Some(rel) = slice.find(needle) else {
                return Ok(None);
            };
            let p = from + rel;
            let Some(after_esc) = raw_escape_end(haystack, p) else {
                let unit_pos = haystack.get(..p).map_or(0, |pre| raw_utf16_len(pre, true));
                return Ok(Some((unit_pos, p + needle.len())));
            };
            if needle_has_mark {
                hit_marked_escape = true;
                break;
            }
            skips += 1;
            if skips & 0xff == 0 {
                poll_opt(&mut cx)?;
            }
            from = after_esc;
        }
        if !hit_marked_escape {
            return Ok(None);
        }
    }
    let h_len = raw_utf16_len(haystack, true);
    let Some(n) = decode_raw_needle_bounded(needle, h_len, &mut cx)? else {
        return Ok(None);
    };
    let Some(&first) = n.first() else {
        return Ok(Some((0, 0)));
    };
    if n.len() == 1 {
        let mut found: Option<(usize, usize)> = None;
        let mut idx = 0usize;
        for_each_raw_unit(haystack, &mut cx, &mut |hu, end| {
            if hu == first {
                found = Some((idx, end));
                return true;
            }
            idx += 1;
            false
        })?;
        return Ok(found);
    }
    // KMP failure table over `n` (`u32` links, bounded by `h_len`; zero haystack allocation).
    let mut lps: Vec<u32> = vec![0u32; n.len()];
    let mut k = 0usize;
    let mut i = 1usize;
    while i < n.len() {
        if i & 0xfff == 0 {
            poll_opt(&mut cx)?;
        }
        let Some(&ni) = n.get(i) else {
            return Ok(None);
        };
        while k > 0 && n.get(k) != Some(&ni) {
            k = lps.get(k - 1).map_or(0, |&v| v as usize);
        }
        if n.get(k) == Some(&ni) {
            k += 1;
            if let Some(slot) = lps.get_mut(i)
                && let Ok(v) = u32::try_from(k)
            {
                *slot = v;
            }
        }
        i += 1;
    }
    // Streaming KMP scan directly over `haystack` (O(|haystack|) time, O(1) extra memory).
    let mut found: Option<(usize, usize)> = None;
    let mut idx = 0usize;
    let mut j = 0usize;
    for_each_raw_unit(haystack, &mut cx, &mut |hu, end| {
        while j > 0 && n.get(j) != Some(&hu) {
            j = lps.get(j - 1).map_or(0, |&v| v as usize);
        }
        if n.get(j) == Some(&hu) {
            j += 1;
            if j == n.len() {
                found = Some((idx + 1 - n.len(), end));
                return true;
            }
        }
        idx += 1;
        false
    })?;
    Ok(found)
}

fn raw_to_js_string<'s>(cx: &mut Cx<'s>, s: &str, raw_lone: bool) -> JsResult<Local<'s, JsString>> {
    if !raw_lone {
        return cx.new_string(s);
    }
    let mut units: Vec<u16> = Vec::with_capacity(s.len());
    for_each_raw_unit(s, &mut Some(&mut *cx), &mut |u, _| {
        units.push(u);
        false
    })?;
    cx.new_string_utf16(&units)
}

fn decode_raw_lone_lossy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, part) in s.split(RAW_LONE).enumerate() {
        if i == 0 {
            out.push_str(part);
            continue;
        }
        if let Some(rest) = part.strip_prefix("ffff") {
            out.push(RAW_LONE);
            out.push_str(rest);
        } else if let Some(rest) = part.get(4..) {
            out.push('\u{fffd}');
            out.push_str(rest);
        } else {
            out.push(RAW_LONE);
            out.push_str(part);
        }
    }
    out
}

/// Out-of-line UTF-16 comparators so `Inspector::sort` compiles a single `sort_by` instantiation.
/// Both skip any shared ASCII prefix byte-by-byte before falling back to UTF-16 iteration.
#[inline(never)]
fn cmp_utf16(a: &str, b: &str) -> core::cmp::Ordering {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let mut i = 0;
    while let (Some(&x), Some(&y)) = (ab.get(i), bb.get(i)) {
        if x >= 0x80 || y >= 0x80 {
            break;
        }
        if x != y {
            return x.cmp(&y);
        }
        i += 1;
    }
    a.get(i..)
        .unwrap_or_default()
        .encode_utf16()
        .cmp(b.get(i..).unwrap_or_default().encode_utf16())
}

#[inline(never)]
fn cmp_raw_utf16(a: &str, b: &str) -> core::cmp::Ordering {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let mut i = 0;
    while let (Some(&x), Some(&y)) = (ab.get(i), bb.get(i)) {
        if x >= 0x80 || y >= 0x80 {
            break;
        }
        if x != y {
            return x.cmp(&y);
        }
        i += 1;
    }
    DecodedRawUtf16::new(a.get(i..).unwrap_or_default())
        .cmp(DecodedRawUtf16::new(b.get(i..).unwrap_or_default()))
}

/// Lazy zero-allocation UTF-16 unit iterator over a [`RAW_LONE`]-encoded string, so sorted
/// comparisons stop at the first differing UTF-16 code unit without allocating.
struct DecodedRawUtf16<'a> {
    rest: &'a str,
    pending: Option<u16>,
}

impl<'a> DecodedRawUtf16<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            rest: s,
            pending: None,
        }
    }
}

impl Iterator for DecodedRawUtf16<'_> {
    type Item = u16;

    fn next(&mut self) -> Option<u16> {
        if let Some(low) = self.pending.take() {
            return Some(low);
        }
        if let Some(&b) = self.rest.as_bytes().first()
            && b < 0x80
        {
            self.rest = self.rest.get(1..).unwrap_or_default();
            return Some(u16::from(b));
        }
        let mut chars = self.rest.chars();
        let c = chars.next()?;
        self.rest = chars.as_str();
        if c == RAW_LONE
            && let Some(hex) = self.rest.get(..4)
            && let Ok(code) = u16::from_str_radix(hex, 16)
        {
            self.rest = self.rest.get(4..).unwrap_or_default();
            return Some(code);
        }
        let mut buf = [0u16; 2];
        let units = c.encode_utf16(&mut buf);
        if let Some(&low) = units.get(1) {
            self.pending = Some(low);
        }
        units.first().copied()
    }
}

impl<'s> Inspector<'_, 's> {
    /// The type and inner text of a boxed primitive (`Number`, `String`, `Boolean`, `BigInt`,
    /// `Symbol` object), or `None`.
    fn boxed(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
    ) -> JsResult<Option<(&'static str, String)>> {
        if let Some(p) = cx.primitive_data(o) {
            if let Some(s) = p.as_string() {
                let (t, lone) = text_with_lone(cx, s)?;
                return Ok(Some((
                    "string",
                    self.protect_raw(escape_lone(quote(&t), lone)),
                )));
            }
            if let Some(n) = p.as_number() {
                return Ok(Some(("number", number_text(cx, n, false)?)));
            }
            if p.is_bool() {
                return Ok(Some(("boolean", cx.to_rust_string(p)?)));
            }
            if cx.type_of(p) == "bigint" {
                return Ok(Some(("bigint", bigint_text(cx, p, false)?)));
            }
            return Ok(None);
        }
        if is_symbol_object(cx, o)? {
            let s = cx.this_primitive_value(o, PrimitiveType::Symbol)?;
            if let Some(s) = s.as_symbol() {
                let d = cx.descriptive_string(s)?;
                return Ok(Some(("symbol", self.read_raw_string(cx, d)?)));
            }
        }
        Ok(None)
    }

    /// node's `getFunctionBase`: `[Function: f]`, `[AsyncFunction: f]`, `[class A extends B]`.
    fn function_base(
        &mut self,
        cx: &mut Cx<'s>,
        f: Local<'s, JsObject>,
        ctor: Option<&str>,
        tag: &str,
    ) -> JsResult<String> {
        let name = cx.get(f, "name")?;
        let name = match name.as_string() {
            Some(s) => self.read_raw_string(cx, s)?,
            None => String::new(),
        };
        let src = match cx.function_source_text(f)? {
            Some(s) => cx.to_rust_string(s)?,
            None => String::new(),
        };
        if src.starts_with("class") && src.ends_with('}') {
            let mut base = if name.is_empty() {
                "[class (anonymous)".to_string()
            } else {
                format!("[class {name}")
            };
            if let Some(c) = ctor
                && c != "Function"
            {
                base.push_str(&format!(" [{c}]"));
            }
            if !tag.is_empty() && ctor != Some(tag) {
                base.push_str(&format!(" [{tag}]"));
            }
            if ctor.is_some() {
                if let Some(p) = cx.get_prototype_of(f)?.as_object() {
                    let sup = cx.get(p, "name")?;
                    if let Some(s) = sup.as_string() {
                        let s = self.read_raw_string(cx, s)?;
                        if !s.is_empty() {
                            base.push_str(&format!(" extends {s}"));
                        }
                    }
                }
            } else {
                base.push_str(" extends [null prototype]");
            }
            base.push(']');
            return Ok(base);
        }
        let kind = function_kind(&src);
        let mut ty = String::new();
        if kind.is_async {
            ty.push_str("Async");
        }
        if kind.is_generator {
            ty.push_str("Generator");
        }
        ty.push_str("Function");
        let mut base = format!("[{ty}");
        if ctor.is_none() {
            base.push_str(" (null prototype)");
        }
        if name.is_empty() {
            base.push_str(" (anonymous)");
        } else {
            base.push_str(&format!(": {name}"));
        }
        base.push(']');
        if let Some(c) = ctor
            && c != ty
        {
            base.push_str(&format!(" {c}"));
        }
        if !tag.is_empty() && ctor != Some(tag) {
            base.push_str(&format!(" [{tag}]"));
        }
        Ok(base)
    }

    /// `Error.prototype.toString` of `e` (node's `ErrorPrototypeToString`).
    fn error_to_string(&mut self, cx: &mut Cx<'s>, e: Local<'s, JsObject>) -> JsResult<String> {
        let name = cx.get(e, "name")?;
        let name = if name.is_undefined() {
            "Error".to_string()
        } else {
            self.read_raw_value(cx, name)?
        };
        let msg = cx.get(e, "message")?;
        let msg = if msg.is_undefined() {
            String::new()
        } else {
            self.read_raw_value(cx, msg)?
        };
        Ok(if name.is_empty() {
            msg
        } else if msg.is_empty() {
            name
        } else {
            format!("{name}: {msg}")
        })
    }

    /// A date as `toISOString()`, or `Date.prototype.toString` (`Invalid Date`).
    fn date_text(&mut self, cx: &mut Cx<'s>, d: Local<'s, JsObject>) -> JsResult<String> {
        let f = cx.get(d, "getTime")?;
        let t = if f.is_callable() {
            cx.call(f, d, &[])?.as_number().unwrap_or(f64::NAN)
        } else {
            f64::NAN
        };
        if t.is_nan() {
            return Ok("Invalid Date".to_string());
        }
        let iso = cx.get(d, "toISOString")?;
        let s = cx.call(iso, d, &[])?;
        self.read_raw_value(cx, s)
    }
}

/// True if `o` is a Symbol object (it has a `[[SymbolData]]` slot).
pub(crate) fn is_symbol_object<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    match cx.this_primitive_value(o, PrimitiveType::Symbol) {
        Ok(_) => Ok(true),
        Err(t) => {
            cx.catch_exception(t)?;
            Ok(false)
        }
    }
}

/// What [`Inspector::entries`] lists before the own keys.
#[derive(Clone, Copy)]
enum Kind {
    Array(u64),
    /// A TypedArray of the length; `true`: showHidden (node's extra keys and `typedArray`).
    Typed(u64, bool),
    /// An ArrayBuffer or SharedArrayBuffer; `true`: its bytes (`[Uint8Contents]`), `false`:
    /// the buffer of a TypedArray (node's `typedArray` argument).
    Buffer(bool),
    DataView,
    Map,
    Set,
    /// What the iterator of a Map or Set has left.
    Rest,
    Promise,
    Weak,
    Error,
    /// The namespace object of a module.
    Module,
    Plain,
}

/// The kind of a function from the head of its source text (`Function.prototype.toString`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FunctionKind {
    pub(crate) is_async: bool,
    pub(crate) is_generator: bool,
}

/// The kind of the function whose source text is `src`: `async` and `*` at its head (an
/// `async function`, an `async` arrow, an `async` or `*` method, a `function*`). A method named
/// `async` (`async() {}`) is not async: the text after its parameters is not `=>`. A host
/// function's text (`function f() { [native code] }`) is neither.
pub(crate) fn function_kind(src: &str) -> FunctionKind {
    let b = src.as_bytes();
    let mut i = skip_trivia(b, 0);
    let mut kind = FunctionKind::default();
    if word_at(b, i, "async") {
        let after = skip_trivia(b, i + 5);
        match b.get(after) {
            // `async => x`: an arrow with the parameter `async`.
            Some(b'=') if b.get(after + 1) == Some(&b'>') => return kind,
            Some(b'(') => {
                // `async (a) => x` (an async arrow) or `async(a) {}` (a method named async).
                let Some(close) = matching_paren(b, after) else {
                    return kind;
                };
                let next = skip_trivia(b, close + 1);
                if b.get(next) == Some(&b'=') && b.get(next + 1) == Some(&b'>') {
                    kind.is_async = true;
                }
                return kind;
            }
            // `async` alone: a method or a name; `async:` cannot be a function head.
            None | Some(b'{' | b':' | b',' | b')' | b';') => return kind,
            _ => {}
        }
        kind.is_async = true;
        i = after;
    }
    if word_at(b, i, "function") {
        i = skip_trivia(b, i + 8);
    }
    if b.get(i) == Some(&b'*') {
        kind.is_generator = true;
    }
    kind
}

/// True if `word` is at `i` and no identifier character follows it.
fn word_at(b: &[u8], i: usize, word: &str) -> bool {
    let w = word.as_bytes();
    b.get(i..i + w.len()) == Some(w)
        && !b
            .get(i + w.len())
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'$' || *c >= 0x80)
}

/// The index of the first byte at or after `i` that is not white space or a comment.
fn skip_trivia(b: &[u8], mut i: usize) -> usize {
    loop {
        match b.get(i) {
            Some(c) if c.is_ascii_whitespace() => i += 1,
            Some(0xc2) if b.get(i + 1) == Some(&0xa0) => i += 2,
            Some(0xe2)
                if b.get(i + 1) == Some(&0x80) && matches!(b.get(i + 2), Some(0xa8 | 0xa9)) =>
            {
                i += 3;
            }
            Some(0xef) if b.get(i + 1) == Some(&0xbb) && b.get(i + 2) == Some(&0xbf) => i += 3,
            Some(b'/') if b.get(i + 1) == Some(&b'/') => {
                while let Some(c) = b.get(i) {
                    if *c == b'\n' || *c == b'\r' {
                        break;
                    }
                    i += 1;
                }
            }
            Some(b'/') if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < b.len() && !(b.get(i) == Some(&b'*') && b.get(i + 1) == Some(&b'/')) {
                    i += 1;
                }
                i += 2;
            }
            _ => return i,
        }
    }
}

/// The index of the `)` that closes the `(` at `open`, past strings, templates, comments and
/// regular expressions (a `/` after a value is a division).
fn matching_paren(b: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    // True when the last token was a value (an identifier, a number, `)` or `]`).
    let mut after_value = false;
    while let Some(&c) = b.get(i) {
        match c {
            b'(' | b'[' | b'{' => {
                depth += 1;
                after_value = false;
                i += 1;
            }
            b')' | b']' | b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 && c == b')' {
                    return Some(i);
                }
                after_value = c != b'}';
                i += 1;
            }
            b'\'' | b'"' => {
                i = skip_quoted(b, i, c)?;
                after_value = true;
            }
            b'`' => {
                i = skip_template(b, i)?;
                after_value = true;
            }
            b'/' if matches!(b.get(i + 1), Some(b'/' | b'*')) => i = skip_trivia(b, i),
            b'/' if !after_value => {
                i = skip_regexp(b, i)?;
                after_value = true;
            }
            c if c.is_ascii_whitespace() => i += 1,
            c if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80 => {
                after_value = true;
                i += 1;
            }
            _ => {
                after_value = false;
                i += 1;
            }
        }
    }
    None
}

/// Past the string literal that starts at `i` with the quote `q`.
fn skip_quoted(b: &[u8], i: usize, q: u8) -> Option<usize> {
    let mut j = i + 1;
    loop {
        match b.get(j)? {
            b'\\' => j += 2,
            c if *c == q => return Some(j + 1),
            _ => j += 1,
        }
    }
}

/// Past the template literal that starts at `i` (with its `${ }` parts).
fn skip_template(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    loop {
        match b.get(j)? {
            b'\\' => j += 2,
            b'`' => return Some(j + 1),
            b'$' if b.get(j + 1) == Some(&b'{') => {
                // The expression part: find its `}` as `matching_paren` finds a `)`.
                let mut depth = 0usize;
                j += 1;
                loop {
                    match b.get(j)? {
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        b'\'' | b'"' => {
                            let q = *b.get(j)?;
                            j = skip_quoted(b, j, q)? - 1;
                        }
                        b'`' => j = skip_template(b, j)? - 1,
                        _ => {}
                    }
                    j += 1;
                }
                j += 1;
            }
            _ => j += 1,
        }
    }
}

/// Past the regular expression literal that starts at `i`.
fn skip_regexp(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    let mut class = false;
    loop {
        match b.get(j)? {
            b'\\' => j += 2,
            b'[' => {
                class = true;
                j += 1;
            }
            b']' => {
                class = false;
                j += 1;
            }
            b'/' if !class => {
                j += 1;
                while b.get(j).is_some_and(u8::is_ascii_alphabetic) {
                    j += 1;
                }
                return Some(j);
            }
            b'\n' => return None,
            _ => j += 1,
        }
    }
}

/// node's `improveStack`: the head of a "normal" error's stack names the constructor (and
/// the tag) when they differ from the name: `DOMException [AbortError]: m`.
fn improve_stack_opt(stack: &str, ctor: Option<&str>, name: &str, tag: &str) -> Option<String> {
    let mut skip_bytes = name.len();
    let starts = stack.starts_with(name);
    let next = stack.get(name.len()..).and_then(|s| s.chars().next());
    if ctor.is_none()
        || (name.ends_with("Error")
            && starts
            && (stack.len() == name.len() || next == Some(':') || next == Some('\n')))
    {
        let mut fallback = "Error".to_string();
        if ctor.is_none() {
            let head = null_proto_error_name(stack);
            skip_bytes = head.len();
            fallback = if head.is_empty() {
                "Error".to_string()
            } else {
                head
            };
        }
        let p = prefix(ctor, tag, &fallback, "");
        let p = p.get(..p.len().saturating_sub(1)).unwrap_or_default();
        if name != p {
            let rest = stack.get(skip_bytes..).unwrap_or_default();
            if raw_contains(p, name) {
                if skip_bytes == 0 {
                    return Some(format!("{p}: {stack}"));
                }
                return Some(format!("{p}{rest}"));
            }
            return Some(format!("{p} [{name}]{rest}"));
        }
    }
    None
}

#[cfg(test)]
fn improve_stack(stack: &str, ctor: Option<&str>, name: &str, tag: &str) -> String {
    improve_stack_opt(stack, ctor, name, tag).unwrap_or_else(|| stack.to_string())
}

/// The name at the head of a null-prototype error's stack (node's 2 regexps of
/// `improveStack`), or empty.
fn null_proto_error_name(stack: &str) -> String {
    // /^([A-Z][a-z_ A-Z0-9[\]()-]+)(?::|\n\s+at)/
    let mut chars = stack.char_indices();
    if let Some((_, c)) = chars.next()
        && c.is_ascii_uppercase()
    {
        let mut end = c.len_utf8();
        for (i, c) in chars {
            if c.is_ascii_alphanumeric() || " _[]()-".contains(c) {
                end = i + c.len_utf8();
            } else {
                break;
            }
        }
        // Backtrack: the name must be followed by ':' or a line break and spaces and `at`.
        let mut e = end;
        while e > 1 {
            let head = stack.get(..e).unwrap_or_default();
            let rest = stack.get(e..).unwrap_or_default();
            if rest.starts_with(':') {
                return head.to_string();
            }
            if let Some(r) = rest.strip_prefix('\n')
                && r.trim_start().starts_with("at")
                && r.starts_with(char::is_whitespace)
            {
                return head.to_string();
            }
            e -= 1;
            while e > 0 && !stack.is_char_boundary(e) {
                e -= 1;
            }
        }
    }
    // /^([a-z_A-Z0-9-]*Error)$/
    if stack.ends_with("Error")
        && stack
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return stack.to_string();
    }
    String::new()
}

/// CopyDataProperties(`to`, `from`) (the spread `{ ...from }`): the own enumerable keys.
pub(crate) fn copy_data_properties<'s>(
    cx: &mut Cx<'s>,
    to: Local<'s, JsObject>,
    from: Local<'s, JsObject>,
) -> JsResult<()> {
    let keys = cx.own_property_keys(from)?;
    let n = array_length(cx, keys.into())?;
    for i in 0..n {
        let k = cx.get_index(keys, i)?;
        let key = cx.to_property_key(k)?;
        if cx
            .get_own_property(from, key)?
            .is_some_and(|d| d.enumerable == Some(true))
        {
            let v = cx.get(from, key)?;
            cx.create_data_property_or_throw(to, key, v)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn function_kinds_from_the_source_head() {
        let k = |a: bool, g: bool| FunctionKind {
            is_async: a,
            is_generator: g,
        };
        let cases = [
            ("function f() {}", k(false, false)),
            ("function* g() {}", k(false, true)),
            ("function /* c */ * g() {}", k(false, true)),
            ("async function f() {}", k(true, false)),
            ("async /* c */ function f() {}", k(true, false)),
            ("async function* h() {}", k(true, true)),
            ("async () => 1", k(true, false)),
            ("async (a = /\\)/, b = ')') => a", k(true, false)),
            ("async (a = `${'('}`) => a", k(true, false)),
            ("async x => x", k(true, false)),
            ("async => 1", k(false, false)),
            ("async m(){}", k(true, false)),
            ("async *ag(){}", k(true, true)),
            ("async ['c' + 1](){}", k(true, false)),
            ("async(){}", k(false, false)),
            ("async (a, b) { return a / b; }", k(false, false)),
            ("*g(){}", k(false, true)),
            ("get x(){ return 1; }", k(false, false)),
            ("asyncFn() {}", k(false, false)),
            ("(a) => a", k(false, false)),
            ("function max() { [native code] }", k(false, false)),
            ("", k(false, false)),
        ];
        for (src, want) in cases {
            assert_eq!(function_kind(src), want, "{src}");
        }
    }

    #[test]
    fn numeric_separators_as_node() {
        assert_eq!(add_numeric_separator("1234567"), "1_234_567");
        assert_eq!(add_numeric_separator("-1234"), "-1_234");
        assert_eq!(add_numeric_separator("123"), "123");
        assert_eq!(add_numeric_separator("-123"), "-123");
        assert_eq!(add_numeric_separator_end("1234567"), "123_456_7");
        assert_eq!(add_numeric_separator_end("123"), "123");
    }

    #[test]
    fn improve_stack_names_the_constructor() {
        let s = improve_stack(
            "AbortError: m\n    at x",
            Some("DOMException"),
            "AbortError",
            "",
        );
        assert_eq!(s, "DOMException [AbortError]: m\n    at x");
        let s = improve_stack("Error: m", Some("Error"), "Error", "");
        assert_eq!(s, "Error: m");
        let s = improve_stack("TypeError: m", Some("Foo"), "TypeError", "");
        assert_eq!(s, "Foo [TypeError]: m");
        let s = improve_stack("FooError: m", Some("FooError"), "FooError", "");
        assert_eq!(s, "FooError: m");
        let s = improve_stack("Error: m", None, "Error", "");
        assert_eq!(s, "[Error: null prototype]: m");
        // Not a "normal" error: kept.
        let s = improve_stack("weird", Some("Foo"), "Error", "");
        assert_eq!(s, "weird");
    }

    #[test]
    fn colors_come_off_for_lengths() {
        assert_eq!(visible_len("\u{1b}[33m12\u{1b}[39m", true), 2);
        assert_eq!(visible_len("\u{1b}[33m12\u{1b}[39m", false), 12);
        assert_eq!(visible_len("\u{1b}[1m\u{1b}[123m", true), 6);
        assert_eq!(visible_len("é😀x", false), 4);
        assert_eq!(visible_len_capped("abcdef", false, 2), 3);
    }

    #[test]
    fn prefix_is_node_get_prefix() {
        assert_eq!(prefix(Some("Foo"), "", "", ""), "Foo ");
        assert_eq!(prefix(Some("Foo"), "ns.Foo", "", ""), "ns.Foo ");
        assert_eq!(prefix(Some("Foo"), "Bar", "", ""), "Foo [Bar] ");
        // A dot at index 0 does not count.
        assert_eq!(prefix(Some("Foo"), ".Foo", "", ""), "Foo [.Foo] ");
        assert_eq!(prefix(Some("Map"), "Map", "", "(2)"), "Map(2) ");
        assert_eq!(prefix(None, "", "Object", ""), "[Object: null prototype] ");
        assert_eq!(
            prefix(None, "T", "Object", ""),
            "[Object: null prototype] [T] "
        );
        assert_eq!(
            prefix(None, "Array", "Array", "(1)"),
            "[Array(1): null prototype] "
        );
    }

    #[test]
    fn marks_are_one_unit() {
        // "a", a lone surrogate, "b", U+FFFE, a pair.
        let text = "a\u{fffe}d800b\u{fffe}fffe\u{1f600}";
        let cut = |keep| first_units(text, true, keep);
        assert_eq!(cut(0), ("", None));
        assert_eq!(cut(2), ("a\u{fffe}d800", None));
        assert_eq!(cut(4), ("a\u{fffe}d800b\u{fffe}fffe", None));
        assert_eq!(cut(5), ("a\u{fffe}d800b\u{fffe}fffe", Some(0xd83d)));
        assert_eq!(cut(6), (text, None));
        // With no mark U+FFFE is a character as any other.
        assert_eq!(first_units("\u{fffe}abcde", false, 2), ("\u{fffe}a", None));
        let shown = "a\\ud800b\u{fffe}\u{1f600}";
        assert_eq!(escape_lone(text.into(), true), shown);
        assert_eq!(escape_lone("\\ufffe".into(), true), "\\ufffe");
        assert_eq!(escape_lone("\u{fffe}d800".into(), false), "\u{fffe}d800");
    }

    #[test]
    fn quote_picks_node_quotes() {
        assert_eq!(quote("a"), "'a'");
        assert_eq!(quote("a'b"), "\"a'b\"");
        assert_eq!(quote("a'b\""), "`a'b\"`");
        assert_eq!(quote("a'b\"`"), "'a\\'b\"`'");
        assert_eq!(quote("\n\u{b}\u{7f}"), "'\\n\\x0B\\x7F'");
    }
}

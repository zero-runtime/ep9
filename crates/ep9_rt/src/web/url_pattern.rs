//! Research 38 phase U6c (route URL-U6-PATTERN): the global `URLPattern`, on the URLPattern port
//! of `ep9_url` (ada-url v4.1.1) with ep9's own RegExp engine as its regex provider.
//!
//! The host functions are a port of node v24.22.1's `src/node_url_pattern.cc` (MIT:
//! `THIRD-PARTY-LICENSE`, the "Node.js" entry): the argument forms of `New`, `Exec` and `Test`
//! with their 4 error codes, `URLPatternInit::FromJsObject` and `ToJsObject`, the result objects
//! of `URLPatternResult::ToJSValue`, and the regex provider `URLPatternRegexProvider` (research 38
//! section 7: decisions 1 and 3, the flags `vs`, or `vis` with `ignoreCase`, read in node v24.22.1
//! as in v26.14.0). `lib/url_pattern.js` is the class shape (its file comment).
//!
//! ```text
//!  new URLPattern(a, b, c) ─► n.make(regexps, argc, a, b, c)
//!      node's New: the init or the string, the base, the options (node's error codes)
//!      ─► ep9_url UrlPattern::new(Engine) ─► Engine::create ─► Cx::regexp_create(null, source,
//!         "vs" | "vis") ─► regexps[i] = the RegExp (i is the Regex handle of ep9_url)
//!      ─► Patterns (the slab of the thread, in Shared) keeps UrlPattern<Stored> ─► id
//!  p.exec(a, b) / p.test(a, b) ─► n.exec / n.test(id, regexps, argc, a, b)
//!      node's Exec / Test ─► UrlPattern::exec / test(Engine) ─► Engine::search / is_match ─►
//!         Cx::regexp_exec(regexps[i], input, 0) ─► the captures
//!      ─► the result object (null prototype; node's key order) | null | bool
//!  the 8 getters, hasRegExpGroups ─► n.get(id, 0..8)
//!  FinalizationRegistry (lib/url_pattern.js) ─► n.free(id) once the instance is collected
//! ```
//!
//! **State (research 38 section 7, decision 4).** HH-8, the host data slot of an object, is not
//! built (it is on the hook list of ADR H40, and `ep9_vm` has no API for it), so the second form
//! of decision 4 holds: the pattern lives in [`Patterns`], a slab in the runtime's [`Shared`]
//! (Rust data by id, rule G-8, as the units of `node:vm`), and the instance keeps the slab id and
//! the JS array of its RegExp objects in private fields. Rust keeps no JS value: the regex handle
//! of a stored pattern is an index into that array, and each call gets the array from the JS
//! (H40 rules 3 and 4). A slab entry goes when the registry's callback runs, after a GC has
//! collected the instance (research 38 RK-13; route URLPATTERN-HOSTDATA moves the state to HH-8),
//! or at once when the constructor throws after `n.make` (its catch calls `n.free`). A private
//! field on the global object keeps the registry, so it lives as long as the runtime (a dead
//! registry runs no callback).
//!
//! **The provider type.** [`Engine`] holds the `&mut Cx` of one call, so a pattern made with it
//! cannot be stored. The slab holds `UrlPattern<Stored>`: [`Stored`] has the same regex handles
//! (a `u32`) and no engine; `UrlPattern::with_provider` moves a pattern to it, and its `exec` and
//! `test` take an `Engine` of the call (any provider of the same handles).
//!
//! **Errors.** The 4 codes of node's binding, each a `TypeError` with its own `code` property:
//! `ERR_CONSTRUCT_CALL_REQUIRED` (in `lib/url_pattern.js`), `ERR_INVALID_ARG_TYPE`,
//! `ERR_INVALID_URL_PATTERN` (a pattern that ada refuses, a regex that the engine refuses too:
//! node's `RegExp::New` failure is a failed construct) and `ERR_OPERATION_FAILED` (ada's error in
//! `exec` or `test`: an init input with a base URL). An error of the engine in a match (a
//! termination, or a throw of the RegExp engine) passes out as it is: ada v4.1.1 #1309 (the K7
//! line of `crates/ep9_url/PORT.md`), node's pending V8 exception.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::borrow::Cow;
use std::convert::Infallible;

use ep9_url::pattern::{
    RegexProvider, UrlPattern, UrlPatternComponentResult, UrlPatternError, UrlPatternInit,
    UrlPatternInput, UrlPatternOptions, UrlPatternResult, UrlPatternResultInput,
};
use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, JsObject, JsResult, JsStr, JsString, Local, PropertyDescriptor,
    Throw,
};

use crate::keep;
use crate::node::{object_of, run_lib, shared, throw_code};
use crate::state::Shared;

/// The host functions of `lib/url_pattern.js`: name, `length`, function.
const TABLE: [(&str, u32, HostFn); 5] = [
    ("make", 5, host_make),
    ("exec", 5, host_exec),
    ("test", 5, host_test),
    ("get", 2, host_get),
    ("free", 1, host_free),
];

/// The keys of a URLPatternInit that node reads, in its order (`URLPatternInit::FromJsObject`;
/// `ToJsObject` writes them in the same order).
const INIT_KEYS: [&str; 9] = [
    "baseURL", "hash", "hostname", "password", "pathname", "port", "protocol", "search", "username",
];

// ---- the slab (research 38 section 7, decision 4) ----------------------------------------

/// The URLPatterns of a runtime, by id: the slab of research 38 section 7, decision 4 (HH-8 is
/// not built). Rust data only (rule G-8): a regex is an index into the RegExp array that the
/// instance keeps. An id is free again once the instance's registry callback ran.
#[derive(Default)]
pub(crate) struct Patterns {
    slots: Vec<Option<UrlPattern<Stored>>>,
    free: Vec<u32>,
}

impl Patterns {
    /// Keeps `p`; its id (a free one first), or `None` past `u32` ids.
    fn add(&mut self, p: UrlPattern<Stored>) -> Option<u32> {
        if let Some(id) = self.free.pop()
            && let Some(slot) = self.slots.get_mut(id as usize)
        {
            *slot = Some(p);
            return Some(id);
        }
        let id = u32::try_from(self.slots.len()).ok()?;
        self.slots.push(Some(p));
        Some(id)
    }

    fn get(&self, id: u32) -> Option<&UrlPattern<Stored>> {
        self.slots.get(id as usize)?.as_ref()
    }

    fn remove(&mut self, id: u32) {
        if let Some(slot) = self.slots.get_mut(id as usize)
            && slot.take().is_some()
        {
            self.free.push(id);
        }
    }

    /// The number of live patterns (tests).
    #[cfg(test)]
    pub(crate) fn live(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }
}

// ---- the regex providers (research 38 section 7, decisions 1 to 3) -----------------------

/// The provider type of a stored pattern: the regex handles of [`Engine`] with no engine. Its
/// methods never run (a stored pattern runs with an [`Engine`] of the call); they answer as an
/// engine that refuses every regex.
pub(crate) struct Stored;

impl RegexProvider for Stored {
    type Regex = u32;
    type Error = Infallible;

    fn create(&mut self, _: &str, _: bool) -> Result<Option<u32>, Infallible> {
        Ok(None)
    }

    fn search(&mut self, _: &str, _: &u32) -> Result<Option<Vec<Option<String>>>, Infallible> {
        Ok(None)
    }

    fn is_match(&mut self, _: &str, _: &u32) -> Result<bool, Infallible> {
        Ok(false)
    }
}

/// ep9's RegExp engine as the regex provider of one call (node's `URLPatternRegexProvider`): a
/// regex is the index of its RegExp object in `regexps`, the array of the instance. The RegExp
/// objects have a null prototype and never reach user code (decision 3), so no property of
/// `RegExp.prototype` takes part (node's `RegExp::Exec` reads `exec`).
struct Engine<'a, 's> {
    cx: &'a mut Cx<'s>,
    regexps: Local<'s, JsObject>,
    /// The index of the next RegExp: a constructor starts at 0 (a new empty array); a match
    /// makes no regex.
    next: u32,
}

impl<'s> Engine<'_, 's> {
    /// The RegExp object of handle `re`.
    fn regexp(&mut self, re: u32) -> JsResult<Local<'s>> {
        self.cx.get_index(self.regexps, u64::from(re))
    }

    /// The first match of the RegExp of `re` in `input` from code unit 0 (ada's sources are
    /// anchored, `^...$`; V8's `Exec` of a RegExp with no `g` or `y` flag starts at 0 too).
    fn exec(&mut self, input: &str, re: u32) -> JsResult<Option<ep9_vm::MatchRecord>> {
        let r = self.regexp(re)?;
        let s = self.cx.new_string(input)?;
        self.cx.regexp_exec(r, s, 0)
    }
}

impl RegexProvider for Engine<'_, '_> {
    type Regex = u32;
    type Error = Throw;

    /// node's `create_instance`: `RegExp::New(pattern, flags)` with `v` and `s`, and `i` for
    /// `ignore_case`. A regex that the engine refuses (a SyntaxError, or any other throw) is
    /// `None`, as node's empty result: the constructor then throws `ERR_INVALID_URL_PATTERN`.
    /// A termination passes out.
    fn create(&mut self, pattern: &str, ignore_case: bool) -> Result<Option<u32>, Throw> {
        let cx = &mut *self.cx;
        let source = cx.new_string(pattern)?;
        let flags = cx.new_string(if ignore_case { "vis" } else { "vs" })?;
        let re = match cx.regexp_create(Local::null(), source, flags) {
            Ok(re) => re,
            Err(t) => {
                cx.catch_exception(t)?;
                return Ok(None);
            }
        };
        let i = self.next;
        cx.create_data_property_index_or_throw(self.regexps, u64::from(i), re)?;
        self.next = i.saturating_add(1);
        Ok(Some(i))
    }

    /// node's `regex_search`: the captures 1.. of the match (`None` for one that took no part),
    /// or `None` for no match. A capture is a span of UTF-16 code units of `input`.
    fn search(&mut self, input: &str, re: &u32) -> Result<Option<Vec<Option<String>>>, Throw> {
        let Some(m) = self.exec(input, *re)? else {
            return Ok(None);
        };
        let n = m.group_count();
        let mut out: Vec<Option<String>> = Vec::with_capacity(n);
        if input.is_ascii() {
            // 1 byte = 1 code unit.
            for i in 1..=n {
                out.push(
                    m.get(i)
                        .and_then(|(a, b)| input.get(a..b))
                        .map(str::to_owned),
                );
            }
        } else {
            let units = input.encode_utf16().collect::<Vec<u16>>();
            for i in 1..=n {
                out.push(
                    m.get(i)
                        .and_then(|(a, b)| units.get(a..b))
                        .map(String::from_utf16_lossy),
                );
            }
        }
        Ok(Some(out))
    }

    /// node's `regex_match`: whether the RegExp matches.
    fn is_match(&mut self, input: &str, re: &u32) -> Result<bool, Throw> {
        Ok(self.exec(input, *re)?.is_some())
    }
}

// ---- install ------------------------------------------------------------------------------

/// Runs `lib/url_pattern.js` with its host functions, puts its 2 entries in the record of
/// `lib/url.js` (`K.mods["ep9:url"]`: `URLPattern`, which `node:url` exports, and
/// `isURLPattern`, the brand check of the structuredClone refusal) and defines the global
/// `URLPattern` (node's data property: writable, not enumerable, configurable). After
/// `url::install` (the record is there).
pub(super) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let n = object_of(cx, &TABLE, k.into())?;
    let f = run_lib(
        cx,
        "node:internal/url_pattern",
        include_str!("lib/url_pattern.js"),
    )?;
    let mine = cx.call(f, Local::undefined(), &[n.into()])?;
    let Some(mine) = mine.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: lib/url_pattern.js gave no record"));
    };
    let Some(record) = keep::mods_get(cx, k, super::url::RECORD)?.and_then(|r| r.as_object())
    else {
        return Err(cx.throw_type_error("ep9_rt: the keep table entry ep9:url is broken"));
    };
    for name in ["URLPattern", "isURLPattern"] {
        let v = cx.get(mine, name)?;
        cx.create_data_property_or_throw(record, name, v)?;
    }
    let class = cx.get(mine, "URLPattern")?;
    let g = cx.global();
    cx.define_property_or_throw(
        g,
        "URLPattern",
        PropertyDescriptor::data(class, true, false, true),
    )
}

// ---- the argument forms (node's New, Exec, Test) ------------------------------------------

/// A string input or an init (node's `ada::url_pattern_input`), owned.
enum Input {
    String(Vec<u8>),
    Init(UrlPatternInit),
}

impl Input {
    fn as_input(&self) -> UrlPatternInput<'_> {
        match self {
            Input::String(s) => UrlPatternInput::String(s),
            Input::Init(i) => UrlPatternInput::Init(i),
        }
    }
}

/// node's `ERR_INVALID_ARG_TYPE` of this binding: a TypeError with node's text and no code in
/// the message (`THROW_ERR_INVALID_ARG_TYPE(env, text)`).
fn invalid_arg(cx: &mut Cx<'_>, message: &str) -> Throw {
    throw_code(cx, ErrorKind::TypeError, message, "ERR_INVALID_ARG_TYPE")
}

/// The UTF-8 bytes of `s` (node's `Utf8Value` and `BufferValue`: a lone surrogate becomes
/// U+FFFD).
fn utf8<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Vec<u8>> {
    let flat = cx.flatten(s)?;
    let mut out: Vec<u8> = Vec::new();
    match cx.json_units(flat) {
        JsStr::Latin1(b) if b.is_ascii() => out.extend_from_slice(b),
        JsStr::Latin1(b) => ep9_url::transcode::latin1_to_utf8(b, &mut out),
        JsStr::Utf16(u) => ep9_url::transcode::utf16_to_utf8_lossy(u, &mut out),
    }
    Ok(out)
}

/// node's `URLPatternInit::FromJsObject`: `Get` of the 9 keys in node's order; a string value
/// is kept, any other value is not (a getter's throw passes out).
fn init_from_object<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<UrlPatternInit> {
    let mut init = UrlPatternInit::default();
    for key in INIT_KEYS {
        let v = cx.get(o, key)?;
        let Some(s) = v.as_string() else { continue };
        let bytes = Some(utf8(cx, s)?);
        match key {
            "baseURL" => init.base_url = bytes,
            "hash" => init.hash = bytes,
            "hostname" => init.hostname = bytes,
            "password" => init.password = bytes,
            "pathname" => init.pathname = bytes,
            "port" => init.port = bytes,
            "protocol" => init.protocol = bytes,
            "search" => init.search = bytes,
            _ => init.username = bytes,
        }
    }
    Ok(init)
}

/// node's `URLPatternOptions::FromJsObject`: `Get(o, "ignoreCase")`, then ToBoolean.
fn options_from_object<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<UrlPatternOptions> {
    let v = cx.get(o, "ignoreCase")?;
    Ok(UrlPatternOptions {
        ignore_case: cx.to_boolean(v),
    })
}

/// The argument count that `lib/url_pattern.js` passes (`arguments.length`).
fn count_arg(cx: &mut Cx<'_>, args: &Args<'_>, i: usize) -> JsResult<usize> {
    match args.get(i).as_number() {
        Some(c) if c >= 0.0 && c.fract() == 0.0 && c <= f64::from(u32::MAX) => Ok(c as usize),
        _ => Err(cx.throw_type_error("ep9_rt: URLPattern got no argument count")),
    }
}

/// The slab id that `lib/url_pattern.js` passes.
fn id_arg(cx: &mut Cx<'_>, args: &Args<'_>, i: usize) -> JsResult<u32> {
    match args.get(i).as_number() {
        Some(c) if c >= 0.0 && c.fract() == 0.0 && c <= f64::from(u32::MAX) => Ok(c as u32),
        _ => Err(cx.throw_type_error("ep9_rt: URLPattern got no pattern id")),
    }
}

/// The RegExp array that `lib/url_pattern.js` passes.
fn regexps_arg<'s>(cx: &mut Cx<'s>, args: &Args<'s>, i: usize) -> JsResult<Local<'s, JsObject>> {
    match args.get(i).as_object() {
        Some(o) => Ok(o),
        None => Err(cx.throw_type_error("ep9_rt: URLPattern got no RegExp array")),
    }
}

/// The input of `exec` and `test` (node's `Exec` and `Test`): none, null or undefined is an
/// empty init; a string; an object read as an init.
fn match_input<'s>(cx: &mut Cx<'s>, argc: usize, v: Local<'s>) -> JsResult<Input> {
    if argc == 0 || v.is_undefined_or_null() {
        return Ok(Input::Init(UrlPatternInit::default()));
    }
    if let Some(s) = v.as_string() {
        return Ok(Input::String(utf8(cx, s)?));
    }
    if let Some(o) = v.as_object() {
        return Ok(Input::Init(init_from_object(cx, o)?));
    }
    Err(invalid_arg(
        cx,
        "URLPattern input needs to be a string or an object",
    ))
}

/// The base URL of `exec` and `test`: given and not undefined: null is `"null"`, a string is
/// its UTF-8; any other value is `ERR_INVALID_ARG_TYPE`.
fn match_base<'s>(cx: &mut Cx<'s>, argc: usize, v: Local<'s>) -> JsResult<Option<Vec<u8>>> {
    if argc <= 1 || v.is_undefined() {
        return Ok(None);
    }
    if v.is_null() {
        return Ok(Some(b"null".to_vec()));
    }
    match v.as_string() {
        Some(s) => Ok(Some(utf8(cx, s)?)),
        None => Err(invalid_arg(cx, "baseURL must be a string")),
    }
}

// ---- the host functions -------------------------------------------------------------------

/// `n.make(regexps, argc, a, b, c)`: node's `URLPattern::New` after its construct check (in
/// `lib/url_pattern.js`). The argument forms, in node's order:
///
/// | Arguments | Read as |
/// |---|---|
/// | none | an empty init |
/// | `a`: null or undefined | an empty init |
/// | `a`: a string, an object, other | the pattern string, an init (`Get` of 9 keys), `ERR_INVALID_ARG_TYPE` |
/// | 3 or more: `b` | a string: the base; null: `"null"`; undefined: `"undefined"`; other: `ERR_INVALID_ARG_TYPE` |
/// | 3 or more: `c` | null or undefined: no options; an object: `ignoreCase`; other: `ERR_INVALID_ARG_TYPE` |
/// | 2: `b` | a string: the base; null or undefined: no options; an object: `ignoreCase`; other: `ERR_INVALID_ARG_TYPE` |
///
/// Then `UrlPattern::new` with the engine: a refusal is `ERR_INVALID_URL_PATTERN`; the pattern
/// goes to the slab, and its id comes back.
fn host_make<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let regexps = regexps_arg(cx, &args, 0)?;
    let argc = count_arg(cx, &args, 1)?;
    let (a, b, c) = (args.get(2), args.get(3), args.get(4));
    let mut base: Option<Vec<u8>> = None;
    let mut options: Option<UrlPatternOptions> = None;
    let input = if argc == 0 || a.is_undefined_or_null() {
        Input::Init(UrlPatternInit::default())
    } else if let Some(s) = a.as_string() {
        Input::String(utf8(cx, s)?)
    } else if let Some(o) = a.as_object() {
        Input::Init(init_from_object(cx, o)?)
    } else {
        return Err(invalid_arg(cx, "Input must be an object or a string"));
    };
    if argc >= 3 {
        base = Some(if let Some(s) = b.as_string() {
            utf8(cx, s)?
        } else if b.is_null() {
            b"null".to_vec()
        } else if b.is_undefined() {
            b"undefined".to_vec()
        } else {
            return Err(invalid_arg(cx, "second argument must be a string"));
        });
        if !c.is_undefined_or_null() {
            let Some(o) = c.as_object() else {
                return Err(invalid_arg(cx, "options must be an object"));
            };
            options = Some(options_from_object(cx, o)?);
        }
    } else if argc == 2 {
        if let Some(s) = b.as_string() {
            base = Some(utf8(cx, s)?);
        } else if b.is_undefined_or_null() {
            // node: the second overload with its default options.
        } else if let Some(o) = b.as_object() {
            options = Some(options_from_object(cx, o)?);
        } else {
            return Err(invalid_arg(
                cx,
                "second argument must be a string or object",
            ));
        }
    }
    let made = {
        let mut engine = Engine {
            cx: &mut *cx,
            regexps,
            next: 0,
        };
        UrlPattern::new(
            &mut engine,
            input.as_input(),
            base.as_deref(),
            options.as_ref(),
        )
    };
    let pattern = match made {
        Ok(p) => p.with_provider::<Stored>(),
        Err(UrlPatternError::Type) => {
            return Err(throw_code(
                cx,
                ErrorKind::TypeError,
                "Failed to construct URLPattern",
                "ERR_INVALID_URL_PATTERN",
            ));
        }
        Err(UrlPatternError::Regex(t)) => return Err(t),
    };
    let shared = shared(cx)?;
    let Some(id) = patterns_mut(&shared, |p| p.add(pattern)).flatten() else {
        return Err(cx.throw_range_error("ep9_rt: too many URLPattern objects"));
    };
    Ok(Local::number(f64::from(id)))
}

/// Runs `f` on the slab (`None` if a caller holds it: no host function here calls another).
fn patterns_mut<T>(shared: &Shared, f: impl FnOnce(&mut Patterns) -> T) -> Option<T> {
    shared.patterns.try_borrow_mut().ok().map(|mut p| f(&mut p))
}

/// The ids of a call: a `TypeError` for an id with no pattern (`lib/url_pattern.js` passes the
/// id of a live instance only).
fn no_pattern(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("ep9_rt: no URLPattern with this id")
}

/// `n.exec(id, regexps, argc, a, b)` and `n.test(...)`: node's `URLPattern::Exec` and `Test`.
/// The input and the base (node's forms: [`match_input`], [`match_base`]), then
/// `UrlPattern::exec` or `test` with the engine. ada's error is `ERR_OPERATION_FAILED`; an
/// error of the engine passes out.
fn exec_or_test<'s>(cx: &mut Cx<'s>, args: &Args<'s>, test: bool) -> JsResult<Local<'s>> {
    let id = id_arg(cx, args, 0)?;
    let regexps = regexps_arg(cx, args, 1)?;
    let argc = count_arg(cx, args, 2)?;
    let input = match_input(cx, argc, args.get(3))?;
    let base = match_base(cx, argc, args.get(4))?;
    let shared = shared(cx)?;
    let Ok(patterns) = shared.patterns.try_borrow() else {
        return Err(no_pattern(cx));
    };
    let Some(p) = patterns.get(id) else {
        drop(patterns);
        return Err(no_pattern(cx));
    };
    let mut engine = Engine {
        cx: &mut *cx,
        regexps,
        next: 0,
    };
    if test {
        let r = p.test(&mut engine, input.as_input(), base.as_deref());
        drop(patterns);
        return match r {
            Ok(ok) => Ok(Local::boolean(ok)),
            Err(e) => Err(match_error(cx, e, "Failed to test URLPattern")),
        };
    }
    let r = p.exec(&mut engine, input.as_input(), base.as_deref());
    drop(patterns);
    match r {
        Ok(Some(r)) => result_object(cx, &r),
        Ok(None) => Ok(Local::null()),
        Err(e) => Err(match_error(cx, e, "Failed to exec URLPattern")),
    }
}

/// The error of a match: ada's is node's `ERR_OPERATION_FAILED` with `message`; the engine's
/// passes out.
fn match_error(cx: &mut Cx<'_>, e: UrlPatternError<Throw>, message: &str) -> Throw {
    match e {
        UrlPatternError::Type => {
            throw_code(cx, ErrorKind::TypeError, message, "ERR_OPERATION_FAILED")
        }
        UrlPatternError::Regex(t) => t,
    }
}

fn host_exec<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    exec_or_test(cx, &args, false)
}

fn host_test<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    exec_or_test(cx, &args, true)
}

/// `n.get(id, which)`: the getter `which` of the pattern: 0 to 7 the component pattern strings
/// (protocol, username, password, hostname, port, pathname, search, hash), 8
/// `hasRegExpGroups`.
fn host_get<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let id = id_arg(cx, &args, 0)?;
    let which = id_arg(cx, &args, 1)?;
    let shared = shared(cx)?;
    let value = match shared.patterns.try_borrow() {
        Ok(patterns) => patterns.get(id).map(|p| match which {
            0 => Ok(p.get_protocol().to_vec()),
            1 => Ok(p.get_username().to_vec()),
            2 => Ok(p.get_password().to_vec()),
            3 => Ok(p.get_hostname().to_vec()),
            4 => Ok(p.get_port().to_vec()),
            5 => Ok(p.get_pathname().to_vec()),
            6 => Ok(p.get_search().to_vec()),
            7 => Ok(p.get_hash().to_vec()),
            _ => Err(p.has_regexp_groups()),
        }),
        Err(_) => None,
    };
    match value {
        Some(Ok(bytes)) => Ok(string_of(cx, &bytes)?.into()),
        Some(Err(groups)) => Ok(Local::boolean(groups)),
        None => Err(no_pattern(cx)),
    }
}

/// `n.free(id)`: the registry callback of a collected instance, and the catch of a constructor
/// that throws after `n.make`: the slab entry goes.
fn host_free<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let id = id_arg(cx, &args, 0)?;
    let shared = shared(cx)?;
    if patterns_mut(&shared, |p| p.remove(id)).is_none() {
        return Err(no_pattern(cx));
    }
    Ok(Local::undefined())
}

// ---- the result objects (node's ToJSValue, ToJSObject, ToJsObject) ------------------------

/// A JS string of UTF-8 bytes (ada's output is UTF-8; a bad byte would become U+FFFD).
fn string_of<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> JsResult<Local<'s, JsString>> {
    let text: Cow<'_, str> = String::from_utf8_lossy(bytes);
    cx.new_string(&text)
}

/// The array index of a group name (`"0"`, `"1"`, ...: the names of the groups with no name),
/// or `None`: such a key is an element, as V8's `Object::New` makes it.
fn index_key(name: &[u8]) -> Option<u64> {
    if name.is_empty() || name.len() > 10 || (name.len() > 1 && name.first() == Some(&b'0')) {
        return None;
    }
    let mut v: u64 = 0;
    for &c in name {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v * 10 + u64::from(c - b'0');
    }
    (v < u64::from(u32::MAX)).then_some(v)
}

/// node's `URLPatternResult::ToJSValue`: an object with a null prototype and the keys `hash`,
/// `hostname`, `inputs`, `password`, `pathname`, `port`, `protocol`, `search`, `username`, in
/// that order (node's dictionary template).
fn result_object<'s>(cx: &mut Cx<'s>, r: &UrlPatternResult) -> JsResult<Local<'s>> {
    let o = cx.new_object_with_proto(Local::null());
    let parts: [(&str, Option<&UrlPatternComponentResult>); 9] = [
        ("hash", Some(&r.hash)),
        ("hostname", Some(&r.hostname)),
        ("inputs", None),
        ("password", Some(&r.password)),
        ("pathname", Some(&r.pathname)),
        ("port", Some(&r.port)),
        ("protocol", Some(&r.protocol)),
        ("search", Some(&r.search)),
        ("username", Some(&r.username)),
    ];
    for (key, part) in parts {
        let v = match part {
            Some(c) => component_object(cx, c)?,
            None => inputs_array(cx, &r.inputs)?,
        };
        cx.create_data_property_or_throw(o, key, v)?;
    }
    Ok(o.into())
}

/// node's `URLPatternComponentResult::ToJSObject`: `{ groups, input }`; `groups` is an object
/// whose prototype is a new `{}` (node's `Object::New(isolate, Object::New(isolate), ...)`),
/// with each group name and its value (undefined for a group that took no part). The keys are in
/// the order of the group names (node's `unordered_map` gives its own order).
fn component_object<'s>(cx: &mut Cx<'s>, c: &UrlPatternComponentResult) -> JsResult<Local<'s>> {
    let proto = cx.new_object();
    let groups = cx.new_object_with_proto(proto);
    for (name, value) in &c.groups {
        let v: Local<'s> = match value {
            Some(bytes) => string_of(cx, bytes)?.into(),
            None => Local::undefined(),
        };
        match index_key(name) {
            Some(i) => cx.create_data_property_index_or_throw(groups, i, v)?,
            None => {
                let key = String::from_utf8_lossy(name);
                cx.create_data_property_or_throw(groups, &*key, v)?;
            }
        }
    }
    let input = string_of(cx, &c.input)?;
    let o = cx.new_object();
    cx.create_data_property_or_throw(o, "groups", groups)?;
    cx.create_data_property_or_throw(o, "input", input)?;
    Ok(o.into())
}

/// The `inputs` array: each a string, or an init object (node's `URLPatternInit::ToJsObject`:
/// an ordinary object with the keys that have a value, in [`INIT_KEYS`] order).
fn inputs_array<'s>(cx: &mut Cx<'s>, inputs: &[UrlPatternResultInput]) -> JsResult<Local<'s>> {
    let a = cx.new_array();
    for (i, input) in inputs.iter().enumerate() {
        let v: Local<'s> = match input {
            UrlPatternResultInput::String(s) => string_of(cx, s)?.into(),
            UrlPatternResultInput::Init(init) => {
                let o = cx.new_object();
                let values = [
                    &init.base_url,
                    &init.hash,
                    &init.hostname,
                    &init.password,
                    &init.pathname,
                    &init.port,
                    &init.protocol,
                    &init.search,
                    &init.username,
                ];
                for (key, value) in INIT_KEYS.into_iter().zip(values) {
                    if let Some(bytes) = value {
                        let s = string_of(cx, bytes)?;
                        cx.create_data_property_or_throw(o, key, s)?;
                    }
                }
                o.into()
            }
        };
        cx.create_data_property_index_or_throw(a, i as u64, v)?;
    }
    Ok(a.into())
}

#[cfg(test)]
mod tests;

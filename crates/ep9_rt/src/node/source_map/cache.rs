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
// Ported for ep9 from Node.js lib/internal/source_map/source_map_cache.js and
// lib/internal/source_map/prepare_stack_trace.js (v24.22.1).

//! The source maps of the running program: `process.setSourceMapsEnabled(true)`, `module.setSourceMapsSupport(..)`,
//! `ep9 run --enable-source-maps`, `module.findSourceMap(..)` and the text of `error.stack`.
//!
//! ```text
//!  a file is loaded, eval(..) or new Function(..) ran        (only while the maps are on: else one test of a flag)
//!    its last comment `//# sourceMappingURL=x` ─► an entry: the URL of the code, `x`, the lengths of the lines
//!  error.stack, findSourceMap(name) ─► the entry of the name ─► reads and parses the map once ─► a SourceMap
//!    the frame `f (dist/a.js:1:99)` ─► `f (/src/a.ts:12:3)`
//! ```
//!
//! | What | Where |
//! |---|---|
//! | the entries: texts and numbers | [`SourceMaps`], of the runtime |
//! | the SourceMap objects, and a WeakRef to the object of each CommonJS module | the record in `K.mods` |
//!
//! A map lives as long as its module, as in node: with the object of a CommonJS module its entry goes too. The code
//! of `eval` has no object, so the last entry of each `sourceURL` stays.
//!
//! Not as in node: a `sourceMappingURL` comment of a file is found by its text and not by the scanner of the
//! language. A text that looks like one in a string has a quote behind it, and is none ([`comment_url`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use ep9_vm::{Cx, IntrinsicId, JsObject, JsResult, JsStr, Local, SourceLocation, StackFrame};

use super::super::buffer::codec::encode;
use super::super::buffer::{Enc, find_bytes_rev};
use super::super::util::width;
use super::super::{path as node_path, path_win32};
use super::{ENTRY, Field, SourceMapRows, field, fields_of_ours, row_values};
use crate::keep;
use crate::module::{file_url, file_url_path, url_path};
use crate::state::Shared;

/// The record in `K.mods`: a list.
const RECORD: &str = "ep9:source-maps";
/// Its places: the class, the object of `getSourceMapsSupport()`, then two objects whose keys are the numbers of the
/// entries: the SourceMaps, and the WeakRefs of the modules.
const CLASS: usize = 0;
const SUPPORT: usize = 1;
const MAPS: usize = 2;
const MODULES: usize = 3;

/// What is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Support {
    pub(crate) enabled: bool,
    pub(crate) node_modules: bool,
    pub(crate) generated_code: bool,
}

impl Support {
    /// `process.setSourceMapsEnabled(on)` and the flag.
    pub(crate) fn all(on: bool) -> Support {
        Support {
            enabled: on,
            node_modules: on,
            generated_code: on,
        }
    }
}

/// The code that a source map belongs to.
struct MapEntry {
    /// Its key in the record.
    id: u32,
    /// The URL of the code, and what its comment names.
    file: String,
    map_url: String,
    line_lengths: Vec<u32>,
    /// The map does not parse, or is not there.
    is_bad: Cell<bool>,
}

type MapEntries = HashMap<String, Rc<MapEntry>>;

/// The maps of a runtime. No JS value.
#[derive(Default)]
pub(crate) struct SourceMaps {
    /// `--enable-source-maps` was given: `util.getCallSites` asks for this, and not for `support`.
    pub(crate) by_flag: bool,
    support: Cell<Support>,
    last_id: Cell<u32>,
    modules: RefCell<MapEntries>,
    generated: RefCell<MapEntries>,
    /// The entries that are gone, and still have values in the record.
    gone: RefCell<Vec<u32>>,
    /// So many modules make the next look for those that are gone.
    look_at: Cell<usize>,
    /// The place of the error that ends the program, in the source of its file.
    pub(crate) error_at: RefCell<Option<SourceLocation>>,
}

impl SourceMaps {
    pub(crate) fn new(on: bool) -> SourceMaps {
        let state = SourceMaps {
            by_flag: on,
            ..SourceMaps::default()
        };
        state.support.set(Support::all(on));
        state
    }

    #[inline]
    pub(crate) fn is_on(&self) -> bool {
        self.support.get().enabled
    }

    /// Whether a cell is borrowed now (`state.rs`, `nothing_held`).
    #[cfg(debug_assertions)]
    pub(crate) fn is_held(&self) -> bool {
        self.modules.try_borrow_mut().is_err()
            || self.generated.try_borrow_mut().is_err()
            || self.gone.try_borrow_mut().is_err()
            || self.error_at.try_borrow_mut().is_err()
    }

    fn new_entry(&self, file: String, map_url: &str, text: &str) -> Rc<MapEntry> {
        let id = self.last_id.get() + 1;
        self.last_id.set(id);
        Rc::new(MapEntry {
            id,
            file,
            map_url: map_url.to_owned(),
            line_lengths: line_lengths(text),
            is_bad: Cell::new(false),
        })
    }

    fn keep(&self, entries: &RefCell<MapEntries>, key: String, entry: Rc<MapEntry>) {
        // (an entry with a `sourceURL` has two keys: it goes with the last one)
        if let Some(old) = entries.borrow_mut().insert(key, entry)
            && Rc::strong_count(&old) == 1
        {
            self.gone.borrow_mut().push(old.id);
        }
    }

    /// The text `source` of the module `name` (a path or a URL) is loaded, while the maps are on. Gives the number of
    /// its entry, if the text names a map.
    #[cold]
    pub(crate) fn loaded(&self, name: &str, source: &str) -> Option<u32> {
        let map_url = comment_url(source, MAP_URL)?;
        let file = normal_name(name)?;
        if !self.support.get().node_modules && is_under_node_modules(&file) {
            return None;
        }
        let entry = self.new_entry(file.clone(), map_url, source);
        let id = entry.id;
        if let Some(url) = comment_url(source, CODE_URL).and_then(normal_name)
            && url != file
        {
            self.keep(&self.modules, url, Rc::clone(&entry));
        }
        self.keep(&self.modules, file, entry);
        Some(id)
    }
}

// ---- the comments ------------------------------------------------------------------------------------------------

const MAP_URL: &str = "sourceMappingURL=";
const CODE_URL: &str = "sourceURL=";

/// `sourceURL` and `sourceMapURL` of a `vm.Script`.
pub(in crate::node) fn urls(source: &str) -> [Option<&str>; 2] {
    // (the end of both names: a text with none of them is searched once)
    match last_at(source, "URL=") {
        Some(_) => [CODE_URL, MAP_URL].map(|name| comment_url(source, name)),
        None => [None; 2],
    }
}

/// The value of the last comment `//# name=x` of a file (V8's rules: one space, and nothing behind the value). The last
/// one counts, also if it has no good value: then there is none.
///
/// This looks at the text only, not at the tokens. So a hit with a quote or a `${` is taken for a part of a string, and
/// one with no good value has to be alone on its line.
fn comment_url<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let mut end = text.len();
    while let Some(at) = last_at(text.get(..end)?, name) {
        end = at;
        let head = text.get(..at)?;
        let Some(before) = ["//# ", "//@ ", "//#\t", "//@\t"]
            .iter()
            .find_map(|mark| head.strip_suffix(mark))
        else {
            continue;
        };
        match comment_value(text.get(at + name.len()..)?) {
            Some("") if starts_line(before) => return None,
            Some("") | None => {}
            url => return url,
        }
    }
    None
}

/// `text.rfind(name)`, 16 bytes at a time: each `vm.Script` and each file with the maps on asks this.
fn last_at(text: &str, name: &str) -> Option<usize> {
    find_bytes_rev(text.as_bytes(), name.as_bytes())
}

fn is_line_end(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn is_space(c: char) -> bool {
    c.is_whitespace() && !is_line_end(c)
}

/// Only spaces are between the start of its line and the end of `before`.
fn starts_line(before: &str) -> bool {
    let before = before.trim_end_matches(is_space);
    before.chars().next_back().is_none_or(is_line_end)
}

/// The value at the start of `rest`: empty if something else than spaces is behind it in its line, none if it looks
/// like a part of a string. It reads up to the first character that is no part of a value, so a text with many of these
/// names on one line takes no longer.
fn comment_value(rest: &str) -> Option<&str> {
    let is_quote = |c: char| matches!(c, '"' | '\'' | '`');
    let rest = rest.trim_start_matches(is_space);
    let end = rest
        .find(|c: char| c.is_whitespace() || is_quote(c))
        .unwrap_or(rest.len());
    let (value, behind) = rest.split_at_checked(end)?;
    if behind.starts_with(is_quote) || value.contains("${") {
        return None;
    }
    let next = behind.trim_start_matches(is_space).chars().next();
    Some(if next.is_none_or(is_line_end) {
        value
    } else {
        ""
    })
}

/// The last match of node's `/\/[*/]#\s+name=([^\s]+)/g` in the text of `eval`.
fn generated_url<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let mut end = text.len();
    while let Some(at) = last_at(text.get(..end)?, name) {
        end = at;
        let head = text.get(..at)?;
        let before = head.trim_end();
        let is_comment =
            before.len() < head.len() && (before.ends_with("//#") || before.ends_with("/*#"));
        if is_comment {
            let rest = text.get(at + name.len()..)?;
            let value = rest.split(char::is_whitespace).next().unwrap_or_default();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// `lineLengths(content)`: the lines in UTF-16 units. Only a `\n` ends a line; with U+2028 or U+2029 in the text they
/// do too.
fn line_lengths(text: &str) -> Vec<u32> {
    if text.is_ascii() {
        return text.split('\n').map(|line| line.len() as u32).collect();
    }
    text.split(['\n', '\u{2028}', '\u{2029}'])
        .map(|line| line.chars().map(char::len_utf16).sum::<usize>() as u32)
        .collect()
}

// ---- names and URLs ----------------------------------------------------------------------------------------------

/// `/^(?:.*)[\\/]node_modules[\\/]/`
fn is_under_node_modules(name: &str) -> bool {
    name.match_indices("node_modules").any(|(at, dir)| {
        let is_end = |b: Option<&u8>| matches!(b, Some(b'/' | b'\\'));
        let bytes = name.as_bytes();
        at > 0 && is_end(bytes.get(at - 1)) && is_end(bytes.get(at + dir.len()))
    })
}

/// `/^\w+:\/\//`
fn has_protocol(name: &str) -> bool {
    name.split_once("://").is_some_and(|(scheme, _)| {
        !scheme.is_empty()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

fn is_absolute(path: &str) -> bool {
    match cfg!(windows) {
        true => path_win32::is_absolute(path),
        false => path.starts_with('/'),
    }
}

/// `pathToFileURL(path).href` of an absolute path. On Windows `/a.js` is on the drive of the current folder.
fn href_of_path(path: &str) -> Option<String> {
    if cfg!(windows) {
        let full = std::path::absolute(path).ok()?;
        return file_url(full.to_str()?, true);
    }
    file_url(path, false)
}

/// `normalizeReferrerURL(name)`: the URL of a path, or the URL as it is; none for any other name.
fn normal_name(name: &str) -> Option<String> {
    if is_absolute(name) {
        return href_of_path(name);
    }
    let is_url = name.starts_with("file://") || ep9_url::parse(name.as_bytes(), None).is_ok();
    is_url.then(|| name.to_owned())
}

/// The URL under which [`SourceMaps`] has the code that a frame or a program calls `name`.
fn key_of(cx: &mut Cx<'_>, shared: &Shared, name: &str) -> JsResult<Option<String>> {
    if has_protocol(name) {
        return Ok(Some(name.to_owned()));
    }
    if is_absolute(name) {
        return Ok(href_of_path(name));
    }
    let names = [name.to_owned()];
    let path = match cfg!(windows) {
        true => node_path::with_cwd(cx, |cwd| path_win32::resolve(&names, cwd))?,
        false => node_path::resolve_str(&names, &shared.proc.cwd.display().to_string()),
    };
    Ok(href_of_path(&path))
}

/// The path of a `file:` URL, for a line of a stack; any other name as it is.
fn shown_name(name: &str) -> Option<String> {
    match name.strip_prefix("file:") {
        Some(rest) if rest.starts_with("//") => {
            Some(file_url_path(rest).ok()?.display().to_string())
        }
        _ => Some(name.to_owned()),
    }
}

// ---- the record --------------------------------------------------------------------------------------------------

fn record<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    if let Some(list) = keep::mods_get(cx, k, RECORD)?.and_then(|v| v.as_object()) {
        return Ok(list);
    }
    let none = Local::undefined();
    let [maps, modules] = [0; 2].map(|_| cx.new_object_with_proto(Local::null()).into());
    let list: Local<'s, JsObject> = cx.new_record(&[none, none, maps, modules]).into();
    keep::mods_set(cx, k, RECORD, list.into())?;
    Ok(list)
}

fn part<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, i: usize) -> JsResult<Local<'s>> {
    let list = record(cx, k)?;
    cx.get_index(list, i as u64)
}

/// The class `SourceMap`: one for the runtime.
pub(in crate::node) fn class<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let class = part(cx, k, CLASS)?;
    if !class.is_undefined() {
        return Ok(class);
    }
    let class = super::class(cx)?.into();
    let list = record(cx, k)?;
    cx.create_data_property_index_or_throw(list, CLASS as u64, class)?;
    Ok(class)
}

/// `getSourceMapsSupport()`: a frozen object, the same one until the next change.
pub(in crate::node) fn support<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let given = part(cx, k, SUPPORT)?;
    if !given.is_undefined() {
        return Ok(given);
    }
    let on = crate::state::current().map_or_else(Support::default, |s| s.source_maps.support.get());
    let o = cx.new_object_with_proto(Local::null());
    for (name, v) in [
        ("enabled", on.enabled),
        ("nodeModules", on.node_modules),
        ("generatedCode", on.generated_code),
    ] {
        let fixed = ep9_vm::PropertyDescriptor::data(Local::boolean(v), false, true, false);
        cx.define_property_or_throw(o, name, fixed)?;
    }
    cx.prevent_extensions(o)?;
    let list = record(cx, k)?;
    cx.create_data_property_index_or_throw(list, SUPPORT as u64, o)?;
    Ok(o.into())
}

/// `setSourceMapsSupport(enabled, options)` behind its checks.
pub(in crate::node) fn set_support<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    support: Support,
) -> JsResult<()> {
    if let Some(shared) = crate::state::current() {
        shared.source_maps.support.set(support);
    }
    let list = record(cx, k)?;
    cx.create_data_property_index_or_throw(list, SUPPORT as u64, Local::undefined())
}

/// The CommonJS module `module` with the text `source` starts: its entry lives as long as the object.
#[cold]
pub(crate) fn loaded_module<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    shared: &Shared,
    module: Local<'s, JsObject>,
    [name, source]: [&str; 2],
) -> JsResult<()> {
    let state = &shared.source_maps;
    let Some(id) = state.loaded(name, source) else {
        return Ok(());
    };
    let proto = cx.intrinsic(IntrinsicId::WeakRefPrototype);
    let weak = cx.new_weak_ref(proto, module);
    let modules = part(cx, k, MODULES)?;
    if let Some(modules) = modules.as_object() {
        cx.create_data_property_index_or_throw(modules, id.into(), weak)?;
    }
    let count = state.modules.borrow().len();
    if count >= state.look_at.get().max(256) {
        let ids: Vec<(String, u32)> = {
            let modules = state.modules.borrow();
            modules.iter().map(|(k, e)| (k.clone(), e.id)).collect()
        };
        for (key, id) in ids {
            if !is_there(cx, k, id)? {
                state.modules.borrow_mut().remove(&key);
                state.gone.borrow_mut().push(id);
            }
        }
        state.look_at.set(2 * state.modules.borrow().len());
    }
    drop_gone(cx, k, state)
}

/// Whether the module of the entry `id` is still there. An ES module has no WeakRef and always is.
fn is_there<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, id: u32) -> JsResult<bool> {
    let modules = part(cx, k, MODULES)?;
    let weak = match modules.as_object() {
        Some(modules) => cx.get_index(modules, id.into())?,
        None => return Ok(true),
    };
    if weak.is_undefined() {
        return Ok(true);
    }
    Ok(!cx.weak_ref_deref(weak)?.is_undefined())
}

/// Takes the values of the entries that are gone out of the record.
fn drop_gone<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, state: &SourceMaps) -> JsResult<()> {
    if state.gone.borrow().is_empty() {
        return Ok(());
    }
    for id in state.gone.take() {
        for place in [MAPS, MODULES] {
            if let Some(o) = part(cx, k, place)?.as_object() {
                let key = cx.to_property_key(Local::number(id.into()))?;
                cx.delete(o, key)?;
            }
        }
    }
    Ok(())
}

/// The text of `eval(body)`, or the body of a new function: the hook of the runtime for code from strings.
#[cold]
pub(crate) fn generated(cx: &mut Cx<'_>, shared: &Shared, body: &str) -> JsResult<()> {
    let state = &shared.source_maps;
    let (Some(url), Some(map_url)) = (generated_url(body, CODE_URL), generated_url(body, MAP_URL))
    else {
        return Ok(());
    };
    let Some(file) = key_of(cx, shared, url)?.as_deref().and_then(normal_name) else {
        return Ok(());
    };
    if state.support.get().node_modules || !is_under_node_modules(&file) {
        let entry = state.new_entry(file.clone(), map_url, body);
        state.keep(&state.generated, file, entry);
    }
    Ok(())
}

// ---- the maps ----------------------------------------------------------------------------------------------------

/// `findSourceMap(name)`: a SourceMap, or undefined. No error comes out of it.
pub(in crate::node) fn find<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    shared: &Shared,
    name: &str,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let state = &shared.source_maps;
    if name.starts_with("node:")
        || (state.modules.borrow().is_empty() && state.generated.borrow().is_empty())
        || (!state.support.get().node_modules && is_under_node_modules(name))
    {
        return Ok(none);
    }
    let Some(key) = key_of(cx, shared, name)? else {
        return Ok(none);
    };
    let of_module = state.modules.borrow().get(&key).cloned();
    let mut entry = None;
    if let Some(found) = of_module {
        if is_there(cx, k, found.id)? {
            entry = Some(found);
        } else {
            state.modules.borrow_mut().remove(&key);
            // (its WeakRef stays for the other key: with none the entry would count as one of an ES module)
            if Rc::strong_count(&found) == 1 {
                state.gone.borrow_mut().push(found.id);
            }
        }
    }
    drop_gone(cx, k, state)?;
    let entry = entry.or_else(|| state.generated.borrow().get(&key).cloned());
    let Some(entry) = entry.filter(|e| !e.is_bad.get()) else {
        return Ok(none);
    };
    let Some(maps) = part(cx, k, MAPS)?.as_object() else {
        return Ok(none);
    };
    let made = cx.get_index(maps, entry.id.into())?;
    if !made.is_undefined() {
        return Ok(made);
    }
    match new_map(cx, k, &entry) {
        Ok(Some(map)) => {
            cx.create_data_property_index_or_throw(maps, entry.id.into(), map)?;
            Ok(map)
        }
        Ok(None) => {
            entry.is_bad.set(true);
            Ok(none)
        }
        Err(t) => {
            cx.catch_exception(t)?;
            entry.is_bad.set(true);
            Ok(none)
        }
    }
}

/// Reads the map of `entry` (`dataFromUrl`) and makes its object. `None` or a throw: there is no good one.
fn new_map<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    entry: &MapEntry,
) -> JsResult<Option<Local<'s>>> {
    let Some((text, base)) = map_text(entry) else {
        return Ok(None);
    };
    let parse = keep::json_parse(cx, k)?;
    let text = cx.new_string(&text)?;
    let data = cx.call(parse, Local::undefined(), &[text.into()])?;
    let Some(data) = data.as_object() else {
        return Ok(None);
    };
    if !absolute_sources(cx, data, &base)? {
        return Ok(None);
    }
    let lengths = cx.new_array();
    let count = entry.line_lengths.len() as u64;
    for (i, n) in (0u64..).zip(&entry.line_lengths) {
        cx.put_element(lengths, i, Local::number(f64::from(*n)), count)?;
    }
    let options = cx.new_object();
    cx.create_data_property_or_throw(options, "lineLengths", lengths)?;
    let class = class(cx, k)?;
    let map = cx.construct(class, &[data.into(), options.into()], class)?;
    Ok(Some(map.into()))
}

/// The JSON text of a map, and the URL that its sources are relative to.
fn map_text(entry: &MapEntry) -> Option<(String, ep9_url::Url)> {
    let base = ep9_url::parse(entry.file.as_bytes(), None);
    let url = match entry.map_url.strip_prefix("data:") {
        // (the usual form, which needs no parse of its many bytes)
        Some(data) if data.bytes().all(|b| b.is_ascii_graphic()) => {
            let data = data.split(['?', '#']).next().unwrap_or_default();
            return Some((text_of_data(data)?, base.ok()?));
        }
        _ => ep9_url::parse(entry.map_url.as_bytes(), None),
    };
    if let Ok(url) = url {
        if url.protocol() != "data:" {
            return None;
        }
        return Some((text_of_data(url.pathname())?, base.ok()?));
    }
    let url = ep9_url::parse(entry.map_url.as_bytes(), base.ok().as_ref()).ok()?;
    if url.protocol() != "file:" {
        return None;
    }
    let path = url_path(&url).ok()?;
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    Some((text, url))
}

/// `sourceMapFromDataUrl`: the text of `application/json;charset=utf-8;base64,xxx`.
fn text_of_data(url: &str) -> Option<String> {
    let mut parts = url.split(',');
    let (format, data) = (parts.next()?, parts.next()?);
    let mut words = format.split(';');
    let kind = words.next()?;
    if kind != "application/json" {
        return None;
    }
    if words.next_back().unwrap_or(kind) != "base64" {
        return Some(data.to_owned());
    }
    if !data.is_ascii() {
        return None;
    }
    let bytes = encode(JsStr::Latin1(data.as_bytes()), Enc::Base64, data.len());
    Some(
        String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
    )
}

/// `sourcesToAbsolute(baseURL, data)`; false for a map with no list of sources, which node does not take.
fn absolute_sources<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsObject>,
    base: &ep9_url::Url,
) -> JsResult<bool> {
    let sources = cx.get(data, "sources")?;
    let Some(sources) = sources.as_array() else {
        return Ok(false);
    };
    let root = cx.get(data, "sourceRoot")?;
    let root = match cx.to_boolean(root) {
        true => cx.to_rust_string(root)?,
        false => String::new(),
    };
    let count = cx.array_length(sources).unwrap_or(0);
    let list = cx.new_array();
    for i in 0..count {
        cx.poll_interrupt()?;
        let source = cx.get_index(sources, i)?;
        let source = format!("{root}{}", cx.to_rust_string(source)?);
        let url = match is_absolute(&source) {
            true => href_of_path(&source),
            false => ep9_url::parse(source.as_bytes(), Some(base))
                .ok()
                .map(|url| url.href().to_owned()),
        };
        let Some(url) = url else {
            return Ok(false);
        };
        let url = cx.new_string(&url)?;
        cx.put_element(list, i, url.into(), count)?;
    }
    cx.set(data, "sources", list, true)?;
    let empty = cx.new_string("")?;
    cx.set(data, "sourceRoot", empty, true)?;
    Ok(true)
}

/// What `findEntry(line - 1, column - 1)` gives for a place from 1 on: the values of [`ENTRY`]. Runs no code of the
/// program.
fn entry_at<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    map: Local<'s>,
    [line, column]: [f64; 2],
) -> JsResult<[Local<'s>; ENTRY.len()]> {
    let none = [Local::undefined(); ENTRY.len()];
    let class = class(cx, k)?;
    let Some(list) = fields_of_ours(cx, class, map)? else {
        return Ok(none);
    };
    let rows = SourceMapRows::of(cx, list)?;
    let found = match rows.count {
        Some(_) => {
            let row = rows.find(cx, line, column)?;
            row.map(|row| row_values(cx, rows.values, &row))
        }
        None => rows.find_values(cx, Local::number(line), Local::number(column))?,
    };
    Ok(found.unwrap_or(none))
}

// ---- the text of a stack -------------------------------------------------------------------------------------------

/// The file of the frame before and its map, so the frames of one file ask once.
pub(in crate::node) struct LastMap<'s> {
    file: String,
    map: Local<'s>,
}

impl LastMap<'_> {
    pub(in crate::node) fn new() -> Self {
        LastMap {
            file: String::new(),
            map: Local::undefined(),
        }
    }
}

/// `callSite.getFileName() ?? callSite.getEvalOrigin()`: the origin of eval code with a `sourceURL` is that URL.
fn file_of<'s>(cx: &Cx<'s>, f: &StackFrame<'s>) -> Option<String> {
    f.file_name(cx)
        .or_else(|| f.script_name_or_url(cx).or_else(|| f.eval_origin(cx)))
}

/// The lines of `count` frames, each with a line end in front.
pub(in crate::node) fn stack_lines<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    shared: &Shared,
    (frames, count): (Local<'s, JsObject>, u32),
) -> JsResult<String> {
    let mut out = String::new();
    let mut last = LastMap::new();
    for i in 0..count {
        cx.poll_interrupt()?;
        let Some(f) = cx.stack_frame(frames, i) else {
            break;
        };
        out.push_str("\n    at ");
        let next = cx.stack_frame(frames, i + 1);
        out.push_str(&frame_text(cx, k, shared, (&f, next.as_ref()), &mut last)?);
    }
    Ok(out)
}

/// The text of the frame `f`, called by `caller`, with the place in the source of its file.
pub(in crate::node) fn frame_text<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    shared: &Shared,
    (f, caller): (&StackFrame<'s>, Option<&StackFrame<'s>>),
    last: &mut LastMap<'s>,
) -> JsResult<String> {
    if let Some(file) = file_of(cx, f) {
        if last.file != file {
            last.map = find(cx, k, shared, &file)?;
            last.file = file;
        }
        if !last.map.is_undefined()
            && let Some(text) = mapped_text(cx, k, last.map, f, caller)?
        {
            return Ok(text);
        }
    }
    Ok(f.text(cx))
}

/// `serializeJSStackFrame(sm, callSite, callerCallSite)`; `None`: the map has no source for the place.
fn mapped_text<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    map: Local<'s>,
    f: &StackFrame<'s>,
    caller: Option<&StackFrame<'s>>,
) -> JsResult<Option<String>> {
    let place = zero_based(f.line_column(cx));
    let [_, _, source, line, column, _] = entry_at(cx, k, map, place)?;
    let (Some(line), Some(column)) = (line.as_number(), column.as_number()) else {
        return Ok(None);
    };
    if source.is_undefined() {
        return Ok(None);
    }
    let source = cx.to_rust_string(source)?;
    let Some(source) = shown_name(&source) else {
        return Ok(None);
    };
    let mut out = String::new();
    if f.is_async() {
        out.push_str("async ");
    } else if f.is_constructor() {
        out.push_str("new ");
    }
    if let Some(kind) = f.type_name().filter(|t| t != "global") {
        out.push_str(&kind);
        out.push('.');
    }
    let name = match original_name(cx, k, map, f, caller)? {
        Some(name) => Some(name),
        None => f.function_name().or_else(|| f.method_name(cx)),
    };
    out.push_str(
        name.as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or("<anonymous>"),
    );
    out.push_str(&format!(" ({source}:{}:{})", line + 1.0, column + 1.0));
    Ok(Some(out))
}

fn zero_based(place: Option<(u32, u32)>) -> [f64; 2] {
    // (node: `null - 1`)
    let (line, column) = place.unwrap_or((0, 0));
    [line, column].map(|n| f64::from(n) - 1.0)
}

/// `getOriginalSymbolName`: the name that the map has for the start of the function, else the one for the call.
fn original_name<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    map: Local<'s>,
    f: &StackFrame<'s>,
    caller: Option<&StackFrame<'s>>,
) -> JsResult<Option<String>> {
    let text = |cx: &mut Cx<'s>, name: Local<'s>| match cx.to_boolean(name) {
        true => cx.to_rust_string(name).map(Some),
        false => Ok(None),
    };
    let start = zero_based(f.start_line_column(cx));
    let [.., name] = entry_at(cx, k, map, start)?;
    if let Some(name) = text(cx, name)? {
        return Ok(Some(name));
    }
    match caller {
        Some(caller) if caller.file_name(cx) == f.file_name(cx) => {
            let place = zero_based(caller.line_column(cx));
            let [.., name] = entry_at(cx, k, map, place)?;
            text(cx, name)
        }
        _ => Ok(None),
    }
}

/// `reconstructCallSite(callSite)` of `util.getCallSites`: the place in the source.
pub(in crate::node) fn call_site<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    shared: &Shared,
    f: &StackFrame<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let Some(file) = f.file_name(cx) else {
        return Ok(None);
    };
    let map = find(cx, k, shared, &file)?;
    if map.is_undefined() {
        return Ok(None);
    }
    let place = zero_based(f.line_column(cx));
    let [_, _, source, line, column, name] = entry_at(cx, k, map, place)?;
    let (Some(line), Some(column)) = (line.as_number(), column.as_number()) else {
        return Ok(None);
    };
    if !cx.to_boolean(source) {
        return Ok(None);
    }
    let name = match cx.to_boolean(name) {
        true => name,
        false => cx
            .new_string(&f.function_name().unwrap_or_default())?
            .into(),
    };
    let column = Local::number(column + 1.0);
    let site = cx.new_object_with_proto(Local::null());
    for (key, v) in [
        ("functionName", name),
        ("scriptName", source),
        ("lineNumber", Local::number(line + 1.0)),
        ("column", column),
        ("columnNumber", column),
    ] {
        cx.create_data_property_or_throw(site, key, v)?;
    }
    Ok(Some(site))
}

// ---- the line of an error ------------------------------------------------------------------------------------------

/// The place of the uncaught error `e` in the source of its file: for the head of the report, and node's lines with
/// the text of the source.
pub(in crate::node) fn error_place<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    shared: &Shared,
    (frames, count): (Local<'s, JsObject>, u32),
) -> JsResult<Option<(SourceLocation, String)>> {
    let first = (0..count)
        .map_while(|i| cx.stack_frame(frames, i))
        .find(|f| f.line_column(cx).is_some());
    let Some(f) = first else {
        return Ok(None);
    };
    let Some(file) = file_of(cx, &f) else {
        return Ok(None);
    };
    let map = find(cx, k, shared, &file)?;
    if map.is_undefined() {
        return Ok(None);
    }
    let place = zero_based(f.line_column(cx));
    let [_, _, source, line, column, _] = entry_at(cx, k, map, place)?;
    let (Some(source), Some(line), Some(column)) =
        (source.as_string(), line.as_number(), column.as_number())
    else {
        return Ok(None);
    };
    let source = cx.to_rust_string(source)?;
    let Some(text) = source_line(cx, k, map, &source, line as usize)? else {
        return Ok(None);
    };
    let Some(file) = shown_name(&source) else {
        return Ok(None);
    };
    let mut marks = String::new();
    let mut units = 0.0;
    for c in text.chars() {
        // (up to the character at the column, whose place has the mark)
        if units >= column {
            break;
        }
        units += c.len_utf16() as f64;
        match c {
            '\t' => marks.push('\t'),
            c => marks.extend(std::iter::repeat_n(' ', width::of_single(c.into()))),
        }
    }
    let shown = format!("{file}:{}\n{text}\n{marks}^", line + 1.0);
    let at = SourceLocation {
        file,
        line: line as u32 + 1,
        column: column as u32 + 1,
    };
    Ok(Some((at, shown)))
}

/// `getSourceLine(sourceMap, source, line)`: line `line` (from 0) of the source, from the map or from its file.
/// `None` for no line and for an empty one.
fn source_line<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    map: Local<'s>,
    source: &str,
    line: usize,
) -> JsResult<Option<String>> {
    let class = class(cx, k)?;
    let Some(list) = fields_of_ours(cx, class, map)? else {
        return Ok(None);
    };
    let Some(payload) = field(cx, list, Field::Payload).as_object() else {
        return Ok(None);
    };
    let sources = cx.get(payload, "sources")?;
    let contents = cx.get(payload, "sourcesContent")?;
    let mut text = None;
    if let (Some(sources), Some(contents)) = (sources.as_array(), contents.as_array()) {
        for i in 0..cx.array_length(sources).unwrap_or(0) {
            cx.poll_interrupt()?;
            let name = cx.get_index(sources, i)?;
            if name.is_string() && cx.to_rust_string(name)? == source {
                let content = cx.get_index(contents, i)?;
                if cx.to_boolean(content) {
                    text = Some(cx.to_rust_string(content)?);
                }
                break;
            }
        }
    }
    if text.is_none() && source.starts_with("file://") {
        text = shown_name(source)
            .and_then(|path| std::fs::read(path).ok())
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    }
    let line = text.as_deref().and_then(|t| t.split('\n').nth(line));
    let line = line.map(|l| l.strip_suffix('\r').unwrap_or(l));
    Ok(line.filter(|l| !l.is_empty()).map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_comment_of_a_file_counts() {
        let map = |text| comment_url(text, MAP_URL);
        assert_eq!(map("a;\n//# sourceMappingURL=a.map\n"), Some("a.map"));
        assert_eq!(map("a;\n//@ sourceMappingURL=a.map"), Some("a.map"));
        assert_eq!(
            map("//# sourceMappingURL=a.map\n//# sourceMappingURL=b.map  \nx"),
            Some("b.map")
        );
        assert_eq!(map("// sourceMappingURL=a.map"), None);
        assert_eq!(map("//#sourceMappingURL=a.map"), None);
        assert_eq!(map("//# sourceMappingURL=a.map x"), None);
        assert_eq!(map("//# sourceMappingURL= a.map\t\r\n"), Some("a.map"));
        // The last comment counts, also a bad one.
        let last = |line: &str| {
            let text = format!("//# sourceMappingURL=a.map\n{line}\n");
            comment_url(&text, MAP_URL).map(str::to_owned)
        };
        for bad in ["", " ", "b c", "b\u{a0}c"] {
            assert_eq!(last(&format!(" //# sourceMappingURL={bad}")), None, "{bad}");
        }
        assert_eq!(
            last("//# sourceMappingURL=b\u{a0}\u{c}").as_deref(),
            Some("b")
        );
        for none in [
            " * //# sourceMappingURL=b c",
            "s = '//# sourceMappingURL=' + b",
            "//# sourceMappingURL",
        ] {
            assert_eq!(last(none).as_deref(), Some("a.map"), "{none}");
        }
        assert_eq!(map("/*# sourceMappingURL=a.map */"), None);
        assert_eq!(map("const s = '//# sourceMappingURL=' + x"), None);
        assert_eq!(map("`//# sourceMappingURL=${x}`"), None);
        assert_eq!(
            map("//# sourceMappingURL=a.map\ns = '//# sourceMappingURL=';"),
            Some("a.map")
        );
        assert_eq!(comment_url("//# sourceURL=x.js", CODE_URL), Some("x.js"));
    }

    #[test]
    fn the_last_comment_of_eval_code_counts() {
        let map = |text| generated_url(text, MAP_URL);
        assert_eq!(map("/*# sourceMappingURL=a.map */"), Some("a.map"));
        assert_eq!(map("//#  \n sourceMappingURL=a.map"), Some("a.map"));
        assert_eq!(map("//#sourceMappingURL=a.map"), None);
        assert_eq!(map("//# sourceMappingURL= a.map"), None);
    }

    /// (the first form of the search read the line to its end for each name: 160 seconds for this text)
    #[test]
    fn a_line_with_many_names_is_read_once() {
        let text = "//# sourceMappingURL=x' //# sourceURL=y' ".repeat(60_000);
        let start = std::time::Instant::now();
        assert_eq!(comment_url(&text, MAP_URL), None);
        assert_eq!(comment_url(&text, CODE_URL), None);
        assert!(generated_url(&text, MAP_URL).is_some());
        let text = "sourceMappingURL=x".repeat(60_000);
        assert_eq!(generated_url(&text, MAP_URL), None);
        assert!(start.elapsed().as_secs() < 10);
    }

    #[test]
    fn lines_have_the_lengths_of_node() {
        assert_eq!(line_lengths("ab\nc\r\n"), [2, 2, 0]);
        assert_eq!(line_lengths("\u{e9}\u{1f600}\n\u{2028}x"), [3, 0, 1]);
        assert_eq!(line_lengths(""), [0]);
    }

    #[test]
    fn names() {
        assert!(is_under_node_modules("/a/node_modules/b"));
        assert!(!is_under_node_modules("/a/node_modulesx/b"));
        assert!(!is_under_node_modules("node_modules/b"));
        assert!(has_protocol("file:///a"));
        assert!(!has_protocol("/a://b"));
        assert_eq!(normal_name("a.js"), None);
        assert_eq!(normal_name("x:y").as_deref(), Some("x:y"));
    }

    #[test]
    fn the_text_of_a_data_url() {
        assert_eq!(
            text_of_data("application/json;charset=utf-8;base64,e30=").as_deref(),
            Some("{}")
        );
        assert_eq!(text_of_data("application/json,{}").as_deref(), Some("{}"));
        assert_eq!(text_of_data("text/plain,{}"), None);
        assert_eq!(text_of_data("application/json"), None);
    }
}

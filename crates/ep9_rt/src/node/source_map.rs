// This file is a modified version of:
// https://cs.chromium.org/chromium/src/v8/tools/SourceMap.js?rcl=dd10454c1d
// from the V8 codebase, by way of Node.js lib/internal/source_map/source_map.js (v24.22.1).

// Copyright 2013 the V8 project authors. All rights reserved.
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are
// met:
//
//     * Redistributions of source code must retain the above copyright
//       notice, this list of conditions and the following disclaimer.
//     * Redistributions in binary form must reproduce the above
//       copyright notice, this list of conditions and the following
//       disclaimer in the documentation and/or other materials provided
//       with the distribution.
//     * Neither the name of Google Inc. nor the names of its
//       contributors may be used to endorse or promote products derived
//       from this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
// "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
// LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
// A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
// OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
// SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
// LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
// DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
// THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
// (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
// OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

// This is a copy from blink dev tools, see:
// http://src.chromium.org/viewvc/blink/trunk/Source/devtools/front_end/SourceMap.js
// revision: 153407

/*
 * Copyright (C) 2012 Google Inc. All rights reserved.
 *
 * Redistribution and use in source and binary forms, with or without
 * modification, are permitted provided that the following conditions are
 * met:
 *
 *     * Redistributions of source code must retain the above copyright
 * notice, this list of conditions and the following disclaimer.
 *     * Redistributions in binary form must reproduce the above
 * copyright notice, this list of conditions and the following disclaimer
 * in the documentation and/or other materials provided with the
 * distribution.
 *     * Neither the name of Google Inc. nor the names of its
 * contributors may be used to endorse or promote products derived from
 * this software without specific prior written permission.
 *
 * THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
 * "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
 * LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
 * A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
 * OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
 * SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
 * LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
 * DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
 * THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
 * (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
 * OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
 */

//! The class `SourceMap` of `node:module`, all in Rust.
//!
//! ```text
//!  new SourceMap(payload, { lineLengths })
//!    a copy of `payload` ─► each map: its sources, then its text `mappings` ─► the rows, by line and column
//!    the object has one private field, a list ([`Field`]):
//!      payload      the copy
//!      rows         an ArrayBuffer: 6 numbers for each mapping ([`Row`]), or an Array of node's own form
//!      values       the sources and the names that the rows point at
//!      lineLengths
//!  findEntry(line, column)    a binary search
//!  findOrigin(line, column)   calls `this.findEntry`, as node does
//! ```
//!
//! | Rows | When |
//! |---|---|
//! | numbers (48 bytes for a mapping; node's Array has about 110) | `mappings` is a string, and the offsets of each section are numbers |
//! | node's form, an Array for each mapping | one map has other values: node adds to them and compares them as JS does, which can run code. Each step is the one of node then |
//!
//! No code of the program runs while a text is read. The names and the sources are read with `[[Get]]`, as often
//! and in the order as in node, so a getter or a proxy sees the same.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

pub(crate) mod cache;

use std::cmp::Ordering;

use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsArray, JsFunction, JsKey, JsObject, JsResult, JsStr, Local,
    Throw, ToPrimitiveHint,
};

use super::buffer::check::host_of;
use super::crypto::calls::{closure, read, type_error};
use super::crypto::data::Data;
use super::errors::validate;

const FILE: &str = "node:internal/source_map/source_map";

/// The items of the record of the class.
#[derive(Clone, Copy)]
enum Item {
    /// The private name of the field of a SourceMap.
    Name,
    /// `slice` and `sort` of `Array.prototype` as they were before any program, and node's
    /// `compareSourceMapEntry`.
    Slice,
    Sort,
    Compare,
    /// Model objects: what `findEntry` and `findOrigin` give.
    LikeEntry,
    LikeOrigin,
}

const ITEMS: usize = Item::LikeOrigin as usize + 1;

impl From<Item> for u64 {
    fn from(item: Item) -> u64 {
        item as u64
    }
}

/// The places of the list in the private field.
#[derive(Clone, Copy)]
enum Field {
    Payload = 0,
    Rows,
    /// The count of the rows of numbers, or undefined: `Rows` has node's form.
    Count,
    Values,
    LineLengths,
}

const ENTRY: [&str; 6] = [
    "generatedLine",
    "generatedColumn",
    "originalSource",
    "originalLine",
    "originalColumn",
    "name",
];
const ORIGIN: [&str; 4] = ["name", "fileName", "lineNumber", "columnNumber"];

fn table(t: &mut HostTable) {
    t.file(FILE);
    t.class("SourceMap", 1, construct);
    t.getter("payload", payload);
    t.getter("lineLengths", line_lengths);
    t.method("findEntry", 2, find_entry);
    t.method("findOrigin", 2, find_origin);
}

/// Makes the class.
fn class<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsFunction>> {
    let data = Data::new::<ITEMS>(cx);
    let name = cx.new_private_name("#mappings");
    data.put(cx, Item::Name, name.value())?;
    for (item, name) in [(Item::Slice, "slice"), (Item::Sort, "sort")] {
        if let Some(f) = host_of(IntrinsicId::ArrayPrototype, name) {
            let f = closure(cx, f, name, 0, Local::undefined());
            data.put(cx, item, f)?;
        }
    }
    let compare = closure(cx, compare_entries, "", 2, Local::undefined());
    data.put(cx, Item::Compare, compare)?;
    let entry = model(cx, ENTRY);
    data.put(cx, Item::LikeEntry, entry)?;
    let origin = model(cx, ORIGIN);
    data.put(cx, Item::LikeOrigin, origin)?;
    cx.new_host_class(table, data.value(), None)
}

fn model<'s, const N: usize>(cx: &mut Cx<'s>, names: [&str; N]) -> Local<'s, JsObject> {
    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let fields = names.map(|name| (cx.key(name), Local::undefined()));
    cx.new_template(proto, &fields)
}

/// A plain object with `names` and `values`: a copy of the model `like`.
fn object_like<'s, const N: usize>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    like: Item,
    names: [&str; N],
    values: [Local<'s>; N],
) -> JsResult<Local<'s>> {
    let like = data.object(cx, like)?;
    if let Some(o) = cx.new_object_from(like, &values) {
        return Ok(o.into());
    }
    let o = cx.new_object();
    for (name, v) in names.into_iter().zip(values) {
        cx.create_data_property_or_throw(o, name, v)?;
    }
    Ok(o.into())
}

// ---- the class -------------------------------------------------------------------------------------

/// The list of `this`, or the TypeError of the private name `name` of node.
fn fields<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
    name: &str,
) -> JsResult<Local<'s, JsArray>> {
    let key = data.key(cx, Item::Name)?;
    match cx.private_get(this, key).and_then(|list| list.as_array()) {
        Some(list) => Ok(list),
        None => Err(type_error(
            cx,
            &format!(
                "Cannot read private member {name} from an object whose class did not declare it"
            ),
        )),
    }
}

/// [`fields`] for a map that [`cache`] made; `class` is its class.
fn fields_of_ours<'s>(
    cx: &mut Cx<'s>,
    class: Local<'s>,
    map: Local<'s>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let Some(class) = class.as_function() else {
        return Ok(None);
    };
    let Some(data) = Data::from(cx.closure_data(class)) else {
        return Ok(None);
    };
    let key = data.key(cx, Item::Name)?;
    Ok(cx.private_get(map, key).and_then(|list| list.as_array()))
}

fn field<'s>(cx: &Cx<'s>, fields: Local<'s, JsArray>, field: Field) -> Local<'s> {
    let v = cx.dense_element(fields, field as u64);
    v.unwrap_or(Local::undefined())
}

/// `constructor(payload, { lineLengths } = { __proto__: null })`
fn construct<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        let text = "Class constructor SourceMap cannot be invoked without 'new'";
        return Err(type_error(cx, text));
    };
    let data = Data::of(cx, &args)?;
    let proto = cx.get_prototype_from_constructor(target, IntrinsicId::ObjectPrototype)?;
    let options = args.get(1);
    let line_lengths = if options.is_undefined() {
        options
    } else if options.is_null() {
        let text = "Cannot destructure property 'lineLengths' of \
                    '(intermediate value)(intermediate value)(intermediate value)' as it is null.";
        return Err(type_error(cx, text));
    } else {
        read(cx, options, "lineLengths")?
    };
    let payload = clone_payload(cx, data, args.get(0))?;
    let mut parsed = ParsedMappings {
        rows: RowBuf::new(),
        entries: None,
        values: cx.new_array(),
        count: 0,
        seen: cx.new_object(),
        contents: cx.new_object(),
    };
    parse_payload(cx, payload, &mut parsed)?;
    let rows = parsed.finish(cx, data)?;
    let mut lengths = Local::undefined();
    if cx.is_array_or_throw(line_lengths)? {
        let n = read(cx, line_lengths, "length")?;
        if cx.to_boolean(n) {
            lengths = line_lengths;
        }
    }
    let list = cx.new_record(&[
        payload.into(),
        rows.0,
        rows.1,
        parsed.values.into(),
        lengths,
    ]);
    let name = data.key(cx, Item::Name)?;
    Ok(cx.new_private_object(proto, name, list).into())
}

/// `get payload() { return cloneSourceMapV3(this.#payload); }`
fn payload<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let list = fields(cx, data, this, "#payload")?;
    let payload = field(cx, list, Field::Payload);
    Ok(clone_payload(cx, data, payload)?.into())
}

/// `get lineLengths()`: a copy of the Array that the constructor got, as it is now.
fn line_lengths<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let list = fields(cx, data, this, "#lineLengths")?;
    let lengths = field(cx, list, Field::LineLengths);
    match lengths.is_undefined() {
        true => Ok(lengths),
        false => cx.call(data.item(cx, Item::Slice), lengths, &[]),
    }
}

/// `N` elements of an Array that only ep9 has, from `from` on.
pub(super) fn items<'s, const N: usize>(cx: &Cx<'s>, list: Local<'s>, from: u64) -> [Local<'s>; N] {
    std::array::from_fn(|i| item(cx, list, from + i as u64))
}

#[inline(never)]
fn item<'s>(cx: &Cx<'s>, list: Local<'s>, i: u64) -> Local<'s> {
    let v = list.as_array().and_then(|list| cx.dense_element(list, i));
    v.unwrap_or(Local::undefined())
}

/// `cloneSourceMapV3`: a copy of the own enumerable properties, and of each Array in them.
fn clone_payload<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    payload: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    validate::object(cx, payload, "payload".into(), 0)?;
    let source = cx.to_object(payload)?;
    let copy = spread(cx, source)?;
    // (the copy has data properties only, and no code of the program sees it)
    let (few, n) = few_fields(cx, copy);
    if let Some(n) = n {
        for (key, v) in few.into_iter().take(n) {
            copy_array(cx, data, copy, key, v)?;
        }
        return Ok(copy);
    }
    let keys = cx.own_property_keys(copy)?;
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        cx.poll_interrupt()?;
        let key = cx.get_index(keys, i)?;
        if !key.is_symbol() {
            let key = cx.to_property_key(key)?;
            let v = cx.get(copy, key)?;
            copy_array(cx, data, copy, key, v)?;
        }
    }
    Ok(copy)
}

/// `if (ArrayIsArray(v)) copy[key] = ArrayPrototypeSlice(v);`
fn copy_array<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    copy: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
    v: Local<'s>,
) -> JsResult<()> {
    if v.is_object() && cx.is_array_or_throw(v)? {
        let v = cx.call(data.item(cx, Item::Slice), v, &[])?;
        cx.put(copy, key, v)?;
    }
    Ok(())
}

/// The keys and values of an object with a few properties, all of them data.
type FewFields<'s> = [(Local<'s, JsKey>, Local<'s>); 12];

/// The enumerable properties of `o` and their count; `None` if `o` is no such object.
fn few_fields<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> (FewFields<'s>, Option<usize>) {
    let mut out = [(cx.key("version"), Local::undefined()); 12];
    let n = cx.own_enumerable_fields(o, &mut out);
    (out, n)
}

/// CreateDataPropertyOrThrow(o, key, v).
#[inline(never)]
fn create<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
    v: Local<'s>,
) -> JsResult<()> {
    cx.create_data_property_or_throw(o, key, v)
}

/// `{ ...source }` (CopyDataProperties, sec-copydataproperties).
pub(super) fn spread<'s>(
    cx: &mut Cx<'s>,
    source: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let copy = cx.new_object();
    let (few, n) = few_fields(cx, source);
    if let Some(n) = n {
        for (key, v) in few.into_iter().take(n) {
            create(cx, copy, key, v)?;
        }
        return Ok(copy);
    }
    let keys = cx.own_property_keys(source)?;
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        cx.poll_interrupt()?;
        let key = cx.get_index(keys, i)?;
        let key = cx.to_property_key(key)?;
        let own = cx.get_own_property(source, key)?;
        if own.is_some_and(|d| d.enumerable == Some(true)) {
            let v = cx.get(source, key)?;
            create(cx, copy, key, v)?;
        }
    }
    Ok(copy)
}

// ---- the maps --------------------------------------------------------------------------------------

/// One mapping: line and column of the code; the place of its source in the values; line and column of the
/// source; the place of its name in the values. [`NOTHING`] (`NaN`, outside the finite decoded VLQ integers)
/// as the place of the source: the mapping has only the first two (node: an Array of 2). [`UNDEFINED`] as a
/// place: the value is undefined.
type Row = [f64; 6];

const NOTHING: f64 = f64::NAN;
const UNDEFINED: f64 = -1.0;
const ROW: u64 = size_of::<Row>() as u64;
/// Rows buffered per chunk while scanning a `mappings` string (48 KiB fixed cap).
const STAGE_ROWS: usize = 1024;
/// Rows per buffered chunk in bottom-up merge sort (12 KiB per scratch buffer).
const MERGE_CHUNK: usize = 256;
/// Rows scanned, copied, or merged between immediate interrupt polls (`poll_interrupt_now`).
const POLL_ROWS: usize = 4096;

/// Whether a row is a 2-field mapping (line and column only, no source/original/name fields).
fn is_short(row: &Row) -> bool {
    row_source(row).is_nan()
}

fn alloc_failed<'s>(cx: &mut Cx<'s>) -> Throw {
    cx.throw_range_error("Array buffer allocation failed")
}

fn try_vec<'s, T>(cx: &mut Cx<'s>, cap: usize) -> JsResult<Vec<T>> {
    let mut v: Vec<T> = Vec::new();
    if v.try_reserve_exact(cap).is_err() {
        return Err(alloc_failed(cx));
    }
    Ok(v)
}

fn row_bytes(rows: usize) -> Option<u64> {
    rows.checked_mul(size_of::<Row>())
        .and_then(|n| u64::try_from(n).ok())
}

fn write_rows(rows: &[Row], dst: &mut [u8]) {
    for (row, chunk) in rows
        .iter()
        .zip(dst.as_chunks_mut::<{ size_of::<Row>() }>().0)
    {
        for (n, bytes) in row
            .iter()
            .zip(chunk.as_chunks_mut::<{ size_of::<f64>() }>().0)
        {
            *bytes = n.to_le_bytes();
        }
    }
}

fn read_rows(src: &[u8], out: &mut Vec<Row>) {
    out.clear();
    for chunk in src.as_chunks().0 {
        out.push(row_of_bytes(chunk));
    }
}

/// Rows stored in a VM `ArrayBuffer` so memory stays bounded by the isolate's heap limit.
struct RowBuf<'s> {
    buffer: Option<Local<'s, JsObject>>,
    len: usize,
    cap: usize,
}

impl<'s> RowBuf<'s> {
    fn new() -> Self {
        Self {
            buffer: None,
            len: 0,
            cap: 0,
        }
    }

    fn reserve(&mut self, cx: &mut Cx<'s>, need: usize, exact: bool) -> JsResult<()> {
        if need <= self.cap {
            return Ok(());
        }
        let new_cap = if exact && self.buffer.is_none() {
            need
        } else {
            self.cap.saturating_mul(2).max(need).max(64)
        };
        let Some(byte_len) = row_bytes(new_cap) else {
            return Err(alloc_failed(cx));
        };
        if new_cap >= POLL_ROWS {
            cx.poll_interrupt_now()?;
        }
        let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
        let new_buf = cx.allocate_array_buffer(proto, byte_len, None)?;
        if let Some(old_buf) = self.buffer {
            if self.len > 0 {
                let mut since_poll = 0usize;
                copy_rows_polled(cx, new_buf, old_buf, 0, 0, self.len, &mut since_poll)?;
            }
            cx.detach_array_buffer(old_buf, Local::undefined())?;
        }
        self.buffer = Some(new_buf);
        self.cap = new_cap;
        Ok(())
    }

    fn push_slice(&mut self, cx: &mut Cx<'s>, rows: &[Row], exact: bool) -> JsResult<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let Some(new_len) = self.len.checked_add(rows.len()) else {
            return Err(alloc_failed(cx));
        };
        self.reserve(cx, new_len, exact)?;
        let Some(buffer) = self.buffer else {
            return Ok(());
        };
        let Some(offset) = row_bytes(self.len) else {
            return Err(alloc_failed(cx));
        };
        let Some(count) = row_bytes(rows.len()) else {
            return Err(alloc_failed(cx));
        };
        cx.fill_buffer_bytes(buffer, offset, count, |dst| write_rows(rows, dst))?;
        self.len = new_len;
        Ok(())
    }

    fn take(&mut self) -> (Option<Local<'s, JsObject>>, usize, usize) {
        let out = (self.buffer.take(), self.len, self.cap);
        self.len = 0;
        self.cap = 0;
        out
    }
}

/// What the maps gave so far.
struct ParsedMappings<'s> {
    /// While every map had a text and numbers.
    rows: RowBuf<'s>,
    /// node's `#mappings`, from the first other map on: all rows went into it.
    entries: Option<Local<'s, JsArray>>,
    /// The sources and the names, `count` of them.
    values: Local<'s, JsArray>,
    count: u64,
    /// node's `#sources` and `#sourceContentByURL`, kept for the whole constructor across sections.
    seen: Local<'s, JsObject>,
    contents: Local<'s, JsObject>,
}

impl<'s> ParsedMappings<'s> {
    /// Adds a source or a name, and gives its place.
    fn keep(&mut self, cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
        cx.put_element(self.values, self.count, v, 16)?;
        self.count += 1;
        Ok((self.count - 1) as f64)
    }

    /// node's form of the rows so far.
    fn entries(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsArray>> {
        if let Some(entries) = self.entries {
            return Ok(entries);
        }
        let entries = cx.new_array();
        let (buffer, len, _) = self.rows.take();
        if let Some(buffer) = buffer {
            let mut chunk = try_vec::<Row>(cx, MERGE_CHUNK)?;
            let mut at = 0usize;
            while at < len {
                let n = (len - at).min(MERGE_CHUNK);
                let offset = (at as u64) * ROW;
                let count = (n as u64) * ROW;
                cx.fill_buffer_bytes(buffer, offset, count, |bytes| read_rows(bytes, &mut chunk))?;
                for (j, row) in chunk.iter().enumerate() {
                    let i = (at + j) as u64;
                    if (i & (POLL_ROWS as u64 - 1)) == 0 {
                        cx.poll_interrupt_now()?;
                    }
                    let entry = row_values(cx, self.values, row);
                    let used = if is_short(row) { 2 } else { 6 };
                    let entry = cx.create_array_from_list(entry.get(..used).unwrap_or(&entry))?;
                    cx.put_element(entries, i, entry.into(), 16)?;
                }
                at += n;
            }
            cx.detach_array_buffer(buffer, Local::undefined())?;
        }
        self.entries = Some(entries);
        Ok(entries)
    }

    /// Sorts the rows by line and column (`compareSourceMapEntry`; equal ones keep their order) and gives the
    /// fields [`Field::Rows`] and [`Field::Count`].
    fn finish(&mut self, cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<(Local<'s>, Local<'s>)> {
        if self.entries.is_none()
            && let Some(buffer) = self.rows.buffer
        {
            let (has_nan, is_sorted) = scan_rows(cx, buffer, self.rows.len)?;
            if has_nan {
                // (what the sort of the engine does with a compare that says NaN)
                self.entries(cx)?;
            } else {
                let (buffer, len, _) = self.rows.take();
                if let Some(mut buffer) = buffer {
                    if !is_sorted {
                        buffer = sorted_buffer(cx, buffer, len)?;
                    }
                    let used = (len as u64) * ROW;
                    if cx.array_buffer_byte_length(buffer)? > used {
                        cx.poll_interrupt_now()?;
                        let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
                        match cx.allocate_array_buffer(proto, used, None) {
                            Ok(exact) => {
                                let mut since_poll = 0usize;
                                copy_rows_polled(cx, exact, buffer, 0, 0, len, &mut since_poll)?;
                                cx.detach_array_buffer(buffer, Local::undefined())?;
                                buffer = exact;
                            }
                            Err(e) => {
                                cx.catch_exception(e)?;
                            }
                        }
                    }
                    cx.poll_interrupt_now()?;
                    return Ok((buffer.into(), Local::number(len as f64)));
                }
            }
        }
        if let Some(entries) = self.entries {
            let (sort, compare) = (data.item(cx, Item::Sort), data.item(cx, Item::Compare));
            cx.call(sort, entries, &[compare])?;
            return Ok((entries.into(), Local::undefined()));
        }
        let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
        let buffer = cx.allocate_array_buffer(proto, 0, None)?;
        Ok((buffer.into(), Local::number(0.0)))
    }
}

fn row_order([l1, c1, ..]: &Row, [l2, c2, ..]: &Row) -> Ordering {
    let lines = l1.partial_cmp(l2).unwrap_or(Ordering::Equal);
    lines.then(c1.partial_cmp(c2).unwrap_or(Ordering::Equal))
}

/// Scans `len` rows in `buffer` in bounded chunks: returns `(has_nan, is_sorted)`.
fn scan_rows<'s>(
    cx: &mut Cx<'s>,
    buffer: Local<'s, JsObject>,
    len: usize,
) -> JsResult<(bool, bool)> {
    let mut prev: Option<Row> = None;
    let mut is_sorted = true;
    let mut at = 0usize;
    while at < len {
        if at > 0 {
            cx.poll_interrupt_now()?;
        }
        let n = (len - at).min(POLL_ROWS);
        let offset = (at as u64) * ROW;
        let count = (n as u64) * ROW;
        let has_nan = cx.fill_buffer_bytes(buffer, offset, count, |bytes| {
            for chunk in bytes.as_chunks().0 {
                let row = row_of_bytes(chunk);
                let [line, column, ..] = row;
                if (line + column).is_nan() {
                    return true;
                }
                if is_sorted
                    && let Some(p) = prev
                    && row_order(&p, &row).is_gt()
                {
                    is_sorted = false;
                }
                prev = Some(row);
            }
            false
        })?;
        if has_nan {
            return Ok((true, false));
        }
        at += n;
    }
    Ok((false, is_sorted))
}

/// Stable bottom-up merge sort of a small `<= MERGE_CHUNK` scratch block in place.
fn sort_block(rows: &mut Vec<Row>, out: &mut Vec<Row>) {
    if rows.is_sorted_by(|a, b| row_order(a, b).is_le()) {
        return;
    }
    let mut width = 1;
    while width < rows.len() {
        out.clear();
        for pair in rows.chunks(2 * width) {
            let (mut left, mut right) = pair.split_at(width.min(pair.len()));
            while let ([a, after_a @ ..], [b, after_b @ ..]) = (left, right) {
                if row_order(b, a).is_lt() {
                    out.push(*b);
                    right = after_b;
                } else {
                    out.push(*a);
                    left = after_a;
                }
            }
            out.extend_from_slice(left);
            out.extend_from_slice(right);
        }
        std::mem::swap(rows, out);
        width *= 2;
    }
}

fn copy_rows_polled<'s>(
    cx: &mut Cx<'s>,
    dst: Local<'s, JsObject>,
    src: Local<'s, JsObject>,
    mut to: usize,
    mut from: usize,
    mut count: usize,
    since_poll: &mut usize,
) -> JsResult<()> {
    while count > 0 {
        let n = count.min(POLL_ROWS);
        cx.copy_buffer_bytes(
            dst,
            (to as u64) * ROW,
            src,
            (from as u64) * ROW,
            (n as u64) * ROW,
        )?;
        to += n;
        from += n;
        count -= n;
        *since_poll += n;
        if *since_poll >= POLL_ROWS {
            *since_poll = 0;
            cx.poll_interrupt_now()?;
        }
    }
    Ok(())
}

fn flush_rows<'s>(
    cx: &mut Cx<'s>,
    dst: Local<'s, JsObject>,
    wi: &mut usize,
    obuf: &mut Vec<Row>,
    since_poll: &mut usize,
) -> JsResult<()> {
    if obuf.is_empty() {
        return Ok(());
    }
    let n = obuf.len();
    cx.fill_buffer_bytes(dst, (*wi as u64) * ROW, (n as u64) * ROW, |bytes| {
        write_rows(obuf, bytes);
    })?;
    *wi += n;
    obuf.clear();
    *since_poll += n;
    if *since_poll >= POLL_ROWS {
        *since_poll = 0;
        cx.poll_interrupt_now()?;
    }
    Ok(())
}

fn refill_rows<'s>(
    cx: &mut Cx<'s>,
    src: Local<'s, JsObject>,
    cursor: &mut usize,
    end: usize,
    buf: &mut Vec<Row>,
    pos: &mut usize,
) -> JsResult<()> {
    let n = (end - *cursor).min(MERGE_CHUNK);
    cx.fill_buffer_bytes(src, (*cursor as u64) * ROW, (n as u64) * ROW, |bytes| {
        read_rows(bytes, buf);
    })?;
    *cursor += n;
    *pos = 0;
    Ok(())
}

fn merge_runs<'s>(
    cx: &mut Cx<'s>,
    src: Local<'s, JsObject>,
    dst: Local<'s, JsObject>,
    [start, mid, end]: [usize; 3],
    [lbuf, rbuf, obuf]: [&mut Vec<Row>; 3],
    since_poll: &mut usize,
) -> JsResult<()> {
    let (mut li, mut ri, mut wi) = (start, mid, start);
    let (mut lp, mut rp) = (0usize, 0usize);
    lbuf.clear();
    rbuf.clear();
    obuf.clear();
    loop {
        if lp == lbuf.len() {
            if li == mid {
                break;
            }
            refill_rows(cx, src, &mut li, mid, lbuf, &mut lp)?;
        }
        if rp == rbuf.len() {
            if ri == end {
                break;
            }
            refill_rows(cx, src, &mut ri, end, rbuf, &mut rp)?;
        }
        while let (Some(a), Some(b)) = (lbuf.get(lp), rbuf.get(rp)) {
            if row_order(b, a).is_lt() {
                obuf.push(*b);
                rp += 1;
            } else {
                obuf.push(*a);
                lp += 1;
            }
            if obuf.len() == MERGE_CHUNK {
                flush_rows(cx, dst, &mut wi, obuf, since_poll)?;
            }
        }
    }
    flush_rows(cx, dst, &mut wi, obuf, since_poll)?;
    if let Some(tail) = lbuf.get(lp..)
        && !tail.is_empty()
    {
        let n = tail.len();
        cx.fill_buffer_bytes(dst, (wi as u64) * ROW, (n as u64) * ROW, |bytes| {
            write_rows(tail, bytes);
        })?;
        wi += n;
        *since_poll += n;
    }
    if li < mid {
        copy_rows_polled(cx, dst, src, wi, li, mid - li, since_poll)?;
        wi += mid - li;
    }
    if let Some(tail) = rbuf.get(rp..)
        && !tail.is_empty()
    {
        let n = tail.len();
        cx.fill_buffer_bytes(dst, (wi as u64) * ROW, (n as u64) * ROW, |bytes| {
            write_rows(tail, bytes);
        })?;
        wi += n;
        *since_poll += n;
    }
    if ri < end {
        copy_rows_polled(cx, dst, src, wi, ri, end - ri, since_poll)?;
    }
    Ok(())
}

/// Stable merge sort of `len` rows in a VM `ArrayBuffer`: uses fixed 36 KiB Rust scratch and a VM `ArrayBuffer`
/// auxiliary store (bounded by the isolate heap limit), polling interrupts every [`POLL_ROWS`] rows.
fn sorted_buffer<'s>(
    cx: &mut Cx<'s>,
    buffer: Local<'s, JsObject>,
    len: usize,
) -> JsResult<Local<'s, JsObject>> {
    if len <= 1 {
        return Ok(buffer);
    }
    let mut lbuf = try_vec::<Row>(cx, MERGE_CHUNK)?;
    let mut rbuf = try_vec::<Row>(cx, MERGE_CHUNK)?;
    let mut obuf = try_vec::<Row>(cx, MERGE_CHUNK)?;
    let mut start = 0usize;
    while start < len {
        if start > 0 && (start & (POLL_ROWS - 1)) == 0 {
            cx.poll_interrupt_now()?;
        }
        let n = (len - start).min(MERGE_CHUNK);
        let off = (start as u64) * ROW;
        let cnt = (n as u64) * ROW;
        cx.fill_buffer_bytes(buffer, off, cnt, |bytes| read_rows(bytes, &mut lbuf))?;
        sort_block(&mut lbuf, &mut obuf);
        cx.fill_buffer_bytes(buffer, off, cnt, |bytes| write_rows(&lbuf, bytes))?;
        start += n;
    }
    if len <= MERGE_CHUNK {
        return Ok(buffer);
    }
    let Some(byte_len) = row_bytes(len) else {
        return Err(alloc_failed(cx));
    };
    let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let mut src = buffer;
    let mut dst = cx.allocate_array_buffer(proto, byte_len, None)?;
    let mut width = MERGE_CHUNK;
    let mut since_poll = 0usize;
    while width < len {
        let mut start = 0usize;
        while start < len {
            let mid = (start + width).min(len);
            let end = (start + 2 * width).min(len);
            if mid == end {
                copy_rows_polled(cx, dst, src, start, start, end - start, &mut since_poll)?;
            } else {
                merge_runs(
                    cx,
                    src,
                    dst,
                    [start, mid, end],
                    [&mut lbuf, &mut rbuf, &mut obuf],
                    &mut since_poll,
                )?;
            }
            start = end;
        }
        std::mem::swap(&mut src, &mut dst);
        width *= 2;
    }
    cx.detach_array_buffer(dst, Local::undefined())?;
    Ok(src)
}

/// A row from the ArrayBuffer.
fn row_of_bytes(bytes: &[u8; size_of::<Row>()]) -> Row {
    let mut row = [0.0; 6];
    for (n, bytes) in row.iter_mut().zip(bytes.as_chunks().0) {
        *n = f64::from_le_bytes(*bytes);
    }
    row
}

fn row_source(row: &Row) -> f64 {
    let [_, _, source, ..] = row;
    *source
}

/// The 6 values of a row.
fn row_values<'s>(cx: &Cx<'s>, values: Local<'s, JsArray>, row: &Row) -> [Local<'s>; 6] {
    let [line, column, source, source_line, source_column, name] = *row;
    let undefined = Local::undefined();
    if source.is_nan() {
        let (line, column) = (Local::number(line), Local::number(column));
        return [line, column, undefined, undefined, undefined, undefined];
    }
    let value = |place: f64| {
        let v = (place >= 0.0).then(|| cx.dense_element(values, place as u64));
        v.flatten().unwrap_or(undefined)
    };
    [
        Local::number(line),
        Local::number(column),
        value(source),
        Local::number(source_line),
        Local::number(source_column),
        value(name),
    ]
}

/// `#parseMappingPayload`, up to the sort.
fn parse_payload<'s>(
    cx: &mut Cx<'s>,
    payload: Local<'s, JsObject>,
    parsed: &mut ParsedMappings<'s>,
) -> JsResult<()> {
    let sections = read(cx, payload.into(), "sections")?;
    if !cx.to_boolean(sections) {
        let zero = Local::int32(0);
        return parse_map(cx, payload.into(), zero, zero, parsed);
    }
    let sections = read(cx, payload.into(), "sections")?;
    let mut i = 0;
    while is_below_length(cx, i, sections)? {
        let section = element(cx, sections, i as f64)?;
        let map = read(cx, section, "map")?;
        let offset = read(cx, section, "offset")?;
        let line = read(cx, offset, "line")?;
        let offset = read(cx, section, "offset")?;
        let column = read(cx, offset, "column")?;
        parse_map(cx, map, line, column, parsed)?;
        i += 1;
    }
    Ok(())
}

/// `i < list.length`, with the step of a loop that a program can make endless.
fn is_below_length<'s>(cx: &mut Cx<'s>, i: u64, list: Local<'s>) -> JsResult<bool> {
    cx.poll_interrupt()?;
    let length = read(cx, list, "length")?;
    is_less(cx, Local::number(i as f64), length)
}

/// `list[i]` for a whole number `i`.
fn element<'s>(cx: &mut Cx<'s>, list: Local<'s>, i: f64) -> JsResult<Local<'s>> {
    if let Some(list) = list.as_object().filter(|_| i >= 0.0) {
        return match cx.dense_element(list, i as u64) {
            Some(v) => Ok(v),
            None => cx.get_index(list, i as u64),
        };
    }
    let key = cx.to_property_key(Local::number(i))?;
    cx.get_v(list, key)
}

/// `#parseMap(map, lineNumber, columnNumber)`
fn parse_map<'s>(
    cx: &mut Cx<'s>,
    map: Local<'s>,
    line: Local<'s>,
    column: Local<'s>,
    parsed: &mut ParsedMappings<'s>,
) -> JsResult<()> {
    let first = parsed.count;
    // node's `originalToCanonicalURLMap` (per map), `#sources` and `#sourceContentByURL` (per SourceMap).
    let urls = cx.new_object();
    let mut i = 0;
    loop {
        let sources = read(cx, map, "sources")?;
        if !is_below_length(cx, i, sources)? {
            break;
        }
        let sources = read(cx, map, "sources")?;
        let url = element(cx, sources, i as f64)?;
        put_key(cx, urls, url, url)?;
        parsed.keep(cx, url)?;
        put_key(cx, parsed.seen, url, Local::boolean(true))?;
        let list = read(cx, map, "sourcesContent")?;
        if !list.is_undefined_or_null() {
            let content = element(cx, list, i as f64)?;
            if cx.to_boolean(content) {
                let list = read(cx, map, "sourcesContent")?;
                let content = element(cx, list, i as f64)?;
                put_key(cx, parsed.contents, url, content)?;
            }
        }
        i += 1;
    }
    let sources = first..parsed.count;
    let mappings = read(cx, map, "mappings")?;
    if parsed.entries.is_none()
        && let (Some(text), Some(line), Some(column)) =
            (mappings.as_string(), line.as_number(), column.as_number())
    {
        let text = cx.flatten(text)?;
        let mut cursor = MapCursor {
            at: 0,
            n: [line, column, 0.0, 0.0, 0.0, 0.0],
            state: MapState::Between,
        };
        let mut stage: Vec<Row> = Vec::new();
        // (a code unit past Latin-1 is no separator and the digit 0, as the byte 0xFF)
        let mut wide: Vec<u8> = Vec::new();
        loop {
            stage.clear();
            let more = match cx.json_units(text) {
                JsStr::Latin1(bytes) => cursor.read_some(bytes, 0, &mut stage),
                JsStr::Utf16(units) => {
                    let start = cursor.at;
                    let end = start.saturating_add(CHUNK_BYTES + 1).min(units.len());
                    wide.clear();
                    let mut ok = Ok(());
                    if let Some(slice) = units.get(start..end) {
                        if wide.try_reserve(slice.len()).is_err() {
                            ok = Err(());
                        } else {
                            wide.extend(slice.iter().map(|&c| u8::try_from(c).unwrap_or(0xFF)));
                        }
                    }
                    ok.and_then(|()| cursor.read_some(&wide, start, &mut stage))
                }
            }
            .map_err(|()| alloc_failed(cx))?;
            for at in &mut stage {
                if !is_short(at) {
                    let [line, column, source, source_line, source_column, name] = *at;
                    let source = place_of(source, &sources);
                    let name = name_of(cx, map, name)?;
                    let name = if name.is_undefined() {
                        UNDEFINED
                    } else {
                        parsed.keep(cx, name)?
                    };
                    *at = [line, column, source, source_line, source_column, name];
                }
            }
            let exact = !more && parsed.rows.len == 0;
            parsed.rows.push_slice(cx, &stage, exact)?;
            if !more {
                break;
            }
            cx.poll_interrupt_now()?;
        }
        return Ok(());
    }
    parse_values(cx, map, mappings, [line, column], &sources, parsed)
}

/// The place in the values of source `i` of a map whose sources stand at `sources`.
fn place_of(i: f64, sources: &std::ops::Range<u64>) -> f64 {
    let place = sources.start as f64 + i;
    match i >= 0.0 && place < sources.end as f64 {
        true => place,
        false => UNDEFINED,
    }
}

/// `map.names?.[i]`, or undefined for a mapping with no name (NaN).
fn name_of<'s>(cx: &mut Cx<'s>, map: Local<'s>, i: f64) -> JsResult<Local<'s>> {
    if i.is_nan() {
        return Ok(Local::undefined());
    }
    cx.poll_interrupt()?;
    let names = read(cx, map, "names")?;
    match names.is_undefined_or_null() {
        true => Ok(Local::undefined()),
        false => element(cx, names, i),
    }
}

/// `o[url] = v` in exact JS order (ToPropertyKey, then `[[Set]]`).
fn put_key<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    url: Local<'s>,
    v: Local<'s>,
) -> JsResult<()> {
    let key = cx.to_property_key(url)?;
    cx.put(o, key, v)
}

// ---- the text of the mappings ----------------------------------------------------------------------

/// The value of each byte as a digit of base 64; 0 for any other byte, as `undefined & 31` in node.
const DIGITS: [u8; 256] = {
    let digits = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = [0; 256];
    let mut i = 0;
    #[allow(clippy::indexing_slicing)]
    while i < digits.len() {
        out[digits[i] as usize] = i as u8;
        i += 1;
    }
    out
};

/// The value of the code unit `c`, or of the end of the text.
fn digit(c: Option<u16>) -> i32 {
    let c = c.and_then(|c| u8::try_from(c).ok());
    let digit = c.and_then(|c| DIGITS.get(usize::from(c)));
    digit.map_or(0, |&digit| i32::from(digit))
}

/// `isSeparator`
fn is_separator(c: Option<u16>) -> bool {
    c == Some(u16::from(b',')) || c == Some(u16::from(b';'))
}

/// Finishes a VLQ sum (ToUint32, then sign bit).
fn finish_vlq(result: f64) -> f64 {
    // (ToUint32: the sum is a whole number, below 2^61 for the longest string)
    let bits = result as i64 as u32;
    let value = bits >> 1;
    match bits & 1 {
        0 => f64::from(value),
        _ => f64::from((value as i32).wrapping_neg() | i32::MIN),
    }
}

/// `decodeVLQ`, with the digits that `next` gives.
fn decode_vlq(mut next: impl FnMut() -> JsResult<i32>) -> JsResult<f64> {
    // (the sum is a double, as in JS)
    let (mut result, mut shift) = (0.0, 0_u32);
    loop {
        let digit = next()?;
        result += f64::from((digit & 31) << (shift & 31));
        shift = shift.wrapping_add(5);
        if digit & 32 == 0 {
            break;
        }
    }
    Ok(finish_vlq(result))
}

/// The code unit at `at` of a Latin-1 slice that starts at code unit `base`.
fn unit(text: &[u8], at: usize, base: usize) -> Option<u16> {
    at.checked_sub(base)
        .and_then(|i| text.get(i))
        .map(|&c| u16::from(c))
}

fn push_stage_row(out: &mut Vec<Row>, row: Row) -> Result<(), ()> {
    if out.len() == out.capacity() {
        let grow = out
            .capacity()
            .max(16)
            .min(STAGE_ROWS.saturating_sub(out.len()));
        out.try_reserve(grow.max(1)).map_err(|_| ())?;
    }
    out.push(row);
    Ok(())
}

/// Input code units scanned before yielding back to `cx.poll_interrupt_now()`.
const CHUNK_BYTES: usize = 16_384;

/// Where [`MapCursor`] paused between chunks.
#[derive(Clone, Copy)]
enum MapState {
    /// Start of a segment: check for `,`, `;`, end of text, or field 0.
    Between,
    /// Consuming a run of `;` characters before checking for end of text.
    Semicolons,
    /// Decoding VLQ field `field` (0=col, 1=source, 2=source_line, 3=source_col, 4=name).
    Vlq { field: u8, result: f64, shift: u32 },
}

/// The loop over the text of a map.
struct MapCursor {
    at: usize,
    /// Line, column, source, line and column of the source, name: the sums so far.
    n: Row,
    state: MapState,
}

impl MapCursor {
    /// Reads up to [`CHUNK_BYTES`] input code units (or [`STAGE_ROWS`] rows) into `out`: for a source and a name
    /// its number in the map, or NaN for no name (and [`NOTHING`] for a 2-field mapping). False at the end of the text.
    fn read_some(&mut self, text: &[u8], base: usize, out: &mut Vec<Row>) -> Result<bool, ()> {
        let limit = self.at.saturating_add(CHUNK_BYTES);
        let mut at = self.at;
        let [
            mut line,
            mut column,
            mut source,
            mut source_line,
            mut source_column,
            mut name,
        ] = self.n;
        let mut state = self.state;
        let more = loop {
            if at >= limit || out.len() >= STAGE_ROWS {
                break Ok(true);
            }
            match state {
                MapState::Between => {
                    if unit(text, at, base) == Some(u16::from(b',')) {
                        at += 1;
                        state = MapState::Vlq {
                            field: 0,
                            result: 0.0,
                            shift: 0,
                        };
                    } else {
                        state = MapState::Semicolons;
                    }
                }
                MapState::Semicolons => {
                    while unit(text, at, base) == Some(u16::from(b';')) {
                        if at >= limit {
                            break;
                        }
                        line += 1.0;
                        column = 0.0;
                        at += 1;
                    }
                    if at >= limit {
                        break Ok(true);
                    }
                    if unit(text, at, base).is_none() {
                        state = MapState::Between;
                        break Ok(false);
                    }
                    state = MapState::Vlq {
                        field: 0,
                        result: 0.0,
                        shift: 0,
                    };
                }
                MapState::Vlq {
                    field,
                    mut result,
                    mut shift,
                } => {
                    let mut finished = false;
                    while at < limit {
                        let c = unit(text, at, base);
                        at += 1;
                        let d = digit(c);
                        result += f64::from((d & 31) << (shift & 31));
                        shift = shift.wrapping_add(5);
                        if d & 32 == 0 {
                            finished = true;
                            break;
                        }
                    }
                    if !finished {
                        state = MapState::Vlq {
                            field,
                            result,
                            shift,
                        };
                        break Ok(true);
                    }
                    let delta = finish_vlq(result);
                    match field {
                        0 => {
                            column += delta;
                            if is_separator(unit(text, at, base)) {
                                if push_stage_row(out, [line, column, NOTHING, 0.0, 0.0, 0.0])
                                    .is_err()
                                {
                                    break Err(());
                                }
                                state = MapState::Between;
                            } else {
                                state = MapState::Vlq {
                                    field: 1,
                                    result: 0.0,
                                    shift: 0,
                                };
                            }
                        }
                        1 => {
                            source += delta;
                            state = MapState::Vlq {
                                field: 2,
                                result: 0.0,
                                shift: 0,
                            };
                        }
                        2 => {
                            source_line += delta;
                            state = MapState::Vlq {
                                field: 3,
                                result: 0.0,
                                shift: 0,
                            };
                        }
                        3 => {
                            source_column += delta;
                            if is_separator(unit(text, at, base)) {
                                if push_stage_row(
                                    out,
                                    [line, column, source, source_line, source_column, f64::NAN],
                                )
                                .is_err()
                                {
                                    break Err(());
                                }
                                state = MapState::Between;
                            } else {
                                state = MapState::Vlq {
                                    field: 4,
                                    result: 0.0,
                                    shift: 0,
                                };
                            }
                        }
                        _ => {
                            name += delta;
                            if push_stage_row(
                                out,
                                [line, column, source, source_line, source_column, name],
                            )
                            .is_err()
                            {
                                break Err(());
                            }
                            state = MapState::Between;
                        }
                    }
                }
            }
        };
        self.at = at;
        self.n = [line, column, source, source_line, source_column, name];
        self.state = state;
        more
    }
}

// ---- maps with other values ------------------------------------------------------------------------

/// node's `StringCharIterator` on any value: each look converts it to a string.
struct ValueText<'s> {
    text: Local<'s>,
    at: usize,
}

impl<'s> ValueText<'s> {
    fn peek(&self, cx: &mut Cx<'s>) -> JsResult<Option<u16>> {
        if self.text.is_undefined_or_null() {
            let text = "String.prototype.charAt called on null or undefined";
            return Err(type_error(cx, text));
        }
        let text = cx.to_string(self.text)?;
        let text = cx.flatten(text)?;
        Ok(cx.code_unit_at(text, self.at))
    }

    fn next(&mut self, cx: &mut Cx<'s>) -> JsResult<Option<u16>> {
        let c = self.peek(cx)?;
        self.at += 1;
        Ok(c)
    }

    fn has_next(&self, cx: &mut Cx<'s>) -> JsResult<bool> {
        is_below_length(cx, self.at as u64, self.text)
    }

    fn vlq(&mut self, cx: &mut Cx<'s>) -> JsResult<f64> {
        decode_vlq(|| {
            cx.poll_interrupt()?;
            Ok(digit(self.next(cx)?))
        })
    }
}

/// The second half of `#parseMap` for a text that is no string or an offset that is no number, step by step.
fn parse_values<'s>(
    cx: &mut Cx<'s>,
    map: Local<'s>,
    mappings: Local<'s>,
    [mut line, mut column]: [Local<'s>; 2],
    sources: &std::ops::Range<u64>,
    parsed: &mut ParsedMappings<'s>,
) -> JsResult<()> {
    let entries = parsed.entries(cx)?;
    let mut text = ValueText {
        text: mappings,
        at: 0,
    };
    let [comma, semicolon] = b",;".map(|c| Some(u16::from(c)));
    let (mut source, mut source_line, mut source_column, mut name) = (0.0, 0.0, 0.0, 0.0);
    loop {
        cx.poll_interrupt()?;
        if text.peek(cx)? == comma {
            text.next(cx)?;
        } else {
            while text.peek(cx)? == semicolon {
                cx.poll_interrupt()?;
                line = plus(cx, line, 1.0)?;
                column = Local::int32(0);
                text.next(cx)?;
            }
            if !text.has_next(cx)? {
                return Ok(());
            }
        }
        let step = text.vlq(cx)?;
        column = plus(cx, column, step)?;
        let mut entry = [Local::undefined(); 6];
        let mut used = 2;
        if !is_separator_here(cx, &text)? {
            source += text.vlq(cx)?;
            source_line += text.vlq(cx)?;
            source_column += text.vlq(cx)?;
            let mut named = Local::undefined();
            if !is_separator_here(cx, &text)? {
                name += text.vlq(cx)?;
                named = name_of(cx, map, name)?;
            }
            let row = [
                0.0,
                0.0,
                place_of(source, sources),
                source_line,
                source_column,
                UNDEFINED,
            ];
            entry = row_values(cx, parsed.values, &row);
            let [.., last] = &mut entry;
            *last = named;
            used = 6;
        }
        let [first, second, ..] = &mut entry;
        (*first, *second) = (line, column);
        let entry = cx.create_array_from_list(entry.get(..used).unwrap_or(&entry))?;
        let n = cx.array_length(entries).unwrap_or(0);
        cx.put_element(entries, n, entry.into(), 16)?;
    }
}

/// `isSeparator(stringCharIterator.peek())`
fn is_separator_here<'s>(cx: &mut Cx<'s>, text: &ValueText<'s>) -> JsResult<bool> {
    Ok(is_separator(text.peek(cx)?))
}

/// `a + n`
fn plus<'s>(cx: &mut Cx<'s>, a: Local<'s>, n: f64) -> JsResult<Local<'s>> {
    if let Some(a) = a.as_number() {
        return Ok(Local::number(a + n));
    }
    let a = cx.to_primitive(a, ToPrimitiveHint::Default)?;
    if let Some(a) = a.as_string() {
        let n = cx.to_string(Local::number(n))?;
        return Ok(cx.string_concat(a, n)?.into());
    }
    Ok(Local::number(numeric(cx, a)? + n))
}

/// The number of one side of `a + b` and `a - b` whose other side is a number.
fn numeric<'s>(cx: &mut Cx<'s>, a: Local<'s>) -> JsResult<f64> {
    let a = cx.to_numeric(a)?;
    match a.as_number() {
        Some(n) => Ok(n),
        None => {
            let text = "Cannot mix BigInt and other types, use explicit conversions";
            Err(type_error(cx, text))
        }
    }
}

/// `a - b` as a number: a BigInt is an error in each place that asks (two of them too: the sort of the entries
/// converts the result to a number).
fn minus<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<f64> {
    if let (Some(a), Some(b)) = (a.as_number(), b.as_number()) {
        return Ok(a - b);
    }
    let (a, b) = (cx.to_numeric(a)?, cx.to_numeric(b)?);
    if cx.is_bigint(a) && cx.is_bigint(b) {
        return Err(type_error(cx, "Cannot convert a BigInt value to a number"));
    }
    Ok(numeric(cx, a)? - numeric(cx, b)?)
}

/// `a < b` (IsLessThan, sec-islessthan).
fn is_less<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<bool> {
    if let (Some(a), Some(b)) = (a.as_number(), b.as_number()) {
        return Ok(a < b);
    }
    let a = cx.to_primitive(a, ToPrimitiveHint::Number)?;
    let b = cx.to_primitive(b, ToPrimitiveHint::Number)?;
    if let (Some(a), Some(b)) = (a.as_string(), b.as_string()) {
        return Ok(cx.string_order(a, b) == Ordering::Less);
    }
    let a = side_of_less(cx, a, b)?;
    let b = side_of_less(cx, b, a.unwrap_or(Local::undefined()))?;
    let (Some(a), Some(b)) = (a, b) else {
        return Ok(false);
    };
    match (a.as_number(), b.as_number()) {
        (Some(a), Some(b)) => Ok(a < b),
        (None, None) => Ok(compare_bigints(cx, a, b)?.is_lt()),
        (None, Some(b)) => bigint_less_number(cx, a, b),
        (Some(a), None) => number_less_bigint(cx, a, b),
    }
}

fn compare_hex(a: &[u8], b: &[u8]) -> Ordering {
    let (a_neg, a) = match a.strip_prefix(b"-") {
        Some(d) => (true, d),
        None => (false, a),
    };
    let (b_neg, b) = match b.strip_prefix(b"-") {
        Some(d) => (true, d),
        None => (false, b),
    };
    match (a_neg, b_neg) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
        (true, true) => b.len().cmp(&a.len()).then_with(|| b.cmp(a)),
    }
}

/// Exact order of two BigInt values.
fn compare_bigints<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<Ordering> {
    if let (Some(a), Some(b)) = (cx.bigint_to_i128(a), cx.bigint_to_i128(b)) {
        return Ok(a.cmp(&b));
    }
    let a = cx.bigint_to_string(a, 16)?;
    let b = cx.bigint_to_string(b, 16)?;
    let a = cx.flatten(a)?;
    let b = cx.flatten(b)?;
    let (JsStr::Latin1(a_bytes), JsStr::Latin1(b_bytes)) = (cx.json_units(a), cx.json_units(b))
    else {
        let (a, b) = (cx.to_rust_string(a)?, cx.to_rust_string(b)?);
        return Ok(compare_hex(a.as_bytes(), b.as_bytes()));
    };
    Ok(compare_hex(a_bytes, b_bytes))
}

/// Exact `a < b` for BigInt `a` and Number `b`.
fn bigint_less_number<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: f64) -> JsResult<bool> {
    if b.is_nan() || b == f64::NEG_INFINITY {
        return Ok(false);
    }
    if b == f64::INFINITY {
        return Ok(true);
    }
    let floor = b.floor();
    let limit = cx.number_to_bigint(floor)?;
    let order = compare_bigints(cx, a, limit)?;
    Ok(if floor == b {
        order.is_lt()
    } else {
        order.is_le()
    })
}

/// Exact `a < b` for Number `a` and BigInt `b`.
fn number_less_bigint<'s>(cx: &mut Cx<'s>, a: f64, b: Local<'s>) -> JsResult<bool> {
    if a.is_nan() || a == f64::INFINITY {
        return Ok(false);
    }
    if a == f64::NEG_INFINITY {
        return Ok(true);
    }
    let floor = a.floor();
    let limit = cx.number_to_bigint(floor)?;
    Ok(compare_bigints(cx, limit, b)?.is_lt())
}

/// The Number or the BigInt of the primitive `v` beside `other`; `None`: a string that is no BigInt beside one.
fn side_of_less<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    other: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    if v.is_string() && cx.is_bigint(other) {
        return match cx.to_bigint(v) {
            Ok(v) => Ok(Some(v)),
            Err(t) => {
                let err = cx.catch_exception(t)?;
                let proto = cx.intrinsic(IntrinsicId::SyntaxErrorPrototype);
                if let Some(o) = err.as_object()
                    && cx.get_prototype_of(o)?.is_same_bits(&proto)
                {
                    return Ok(None);
                }
                Err(cx.throw(err))
            }
        };
    }
    cx.to_numeric(v).map(Some)
}

/// `compareSourceMapEntry`
fn compare_entries<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (a, b) = (args.get(0), args.get(1));
    let (line1, column1) = (element(cx, a, 0.0)?, element(cx, a, 1.0)?);
    let (line2, column2) = (element(cx, b, 0.0)?, element(cx, b, 1.0)?);
    let order = match cx.is_strictly_equal(line1, line2) {
        false => minus(cx, line1, line2)?,
        true => minus(cx, column1, column2)?,
    };
    Ok(Local::number(order))
}

// ---- the search ------------------------------------------------------------------------------------

/// The rows of a SourceMap.
#[derive(Clone, Copy)]
struct SourceMapRows<'s> {
    rows: Local<'s, JsObject>,
    /// `None`: node's form.
    count: Option<u64>,
    values: Local<'s, JsArray>,
}

impl<'s> SourceMapRows<'s> {
    fn of(cx: &mut Cx<'s>, list: Local<'s, JsArray>) -> JsResult<SourceMapRows<'s>> {
        let rows = field(cx, list, Field::Rows).as_object();
        let values = field(cx, list, Field::Values).as_array();
        let count = field(cx, list, Field::Count).as_number();
        match (rows, values) {
            (Some(rows), Some(values)) => Ok(SourceMapRows {
                rows,
                count: count.map(|n| n as u64),
                values,
            }),
            _ => Err(type_error(cx, "ep9_rt: a SourceMap with no rows")),
        }
    }

    /// The last row that is not behind (`line`, `column`), by numbers: runs no code of the program.
    fn find(self, cx: &mut Cx<'s>, line: f64, column: f64) -> JsResult<Option<Row>> {
        let count = self.count.unwrap_or(0);
        cx.fill_buffer_bytes(self.rows, 0, count * ROW, |bytes| {
            let rows = bytes.as_chunks().0;
            let row = |i: usize| rows.get(i).map(row_of_bytes);
            let is_behind = |[l, c, ..]: &Row| line < *l || (line == *l && column < *c);
            let (mut first, mut count) = (0, count as usize);
            while count > 1 {
                let step = count >> 1;
                if row(first + step).as_ref().is_none_or(is_behind) {
                    count = step;
                } else {
                    first += step;
                    count -= step;
                }
            }
            row(first).filter(|row| first != 0 || !is_behind(row))
        })
    }

    /// Row `i` as node's Array.
    fn entry(self, cx: &mut Cx<'s>, i: u64) -> JsResult<Option<[Local<'s>; 6]>> {
        let Some(count) = self.count else {
            let Some(entry) = cx.dense_element(self.rows, i) else {
                return Ok(None);
            };
            return Ok(Some(items(cx, entry, 0)));
        };
        if i >= count {
            return Ok(None);
        }
        let row = cx.fill_buffer_bytes(self.rows, i * ROW, ROW, |bytes| {
            bytes.as_chunks().0.first().map(row_of_bytes)
        })?;
        Ok(row.map(|row| row_values(cx, self.values, &row)))
    }

    /// The same search with the compares of JS, for any values.
    fn find_values(
        self,
        cx: &mut Cx<'s>,
        line: Local<'s>,
        column: Local<'s>,
    ) -> JsResult<Option<[Local<'s>; 6]>> {
        let is_behind = |cx: &mut Cx<'s>, entry: &[Local<'s>; 6]| -> JsResult<bool> {
            let [l, c, ..] = *entry;
            Ok(is_less(cx, line, l)? || (cx.is_strictly_equal(line, l) && is_less(cx, column, c)?))
        };
        let length = cx.array_length(self.rows).unwrap_or(0);
        let (mut first, mut count) = (0, self.count.unwrap_or(length));
        while count > 1 {
            let step = count >> 1;
            let Some(entry) = self.entry(cx, first + step)? else {
                return Ok(None);
            };
            if is_behind(cx, &entry)? {
                count = step;
            } else {
                first += step;
                count -= step;
            }
        }
        match self.entry(cx, first)? {
            Some(entry) if first == 0 && is_behind(cx, &entry)? => Ok(None),
            entry => Ok(entry),
        }
    }
}

/// `findEntry(lineOffset, columnOffset)`
fn find_entry<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let list = fields(cx, data, this, "#mappings")?;
    let rows = SourceMapRows::of(cx, list)?;
    let (line, column) = (args.get(0), args.get(1));
    let entry = if let (Some(_), Some(line), Some(column)) =
        (rows.count, line.as_number(), column.as_number())
    {
        let row = rows.find(cx, line, column)?;
        row.map(|row| row_values(cx, rows.values, &row))
    } else {
        rows.find_values(cx, line, column)?
    };
    match entry {
        Some(entry) => object_like(cx, data, Item::LikeEntry, ENTRY, entry),
        None => Ok(cx.new_object().into()),
    }
}

/// `findOrigin(lineNumber, columnNumber)`
fn find_origin<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let (line, column) = (args.get(0), args.get(1));
    let find = read(cx, this, "findEntry")?;
    let before = |cx: &mut Cx<'s>, v| Ok(numeric(cx, v)? - 1.0);
    let (line_offset, column_offset) = (before(cx, line)?, before(cx, column)?);
    // The function of this class and numbers: the row says it all, and no code of the program runs.
    if cx.runs_host(find, find_entry)
        && let (Some(line), Some(column)) = (line.as_number(), column.as_number())
    {
        let key = data.key(cx, Item::Name)?;
        if let Some(list) = cx.private_get(this, key).and_then(|list| list.as_array()) {
            let rows = SourceMapRows::of(cx, list)?;
            if rows.count.is_some()
                && let Some(row) = rows.find(cx, line_offset, column_offset)?
            {
                let [_, _, source, .., name] = row_values(cx, rows.values, &row);
                let [row_line, row_column, _, source_line, source_column, _] = row;
                if !source.is_undefined() {
                    let line = source_line + (line - row_line);
                    let column = source_column + (column - row_column);
                    let values = [name, source, Local::number(line), Local::number(column)];
                    return object_like(cx, data, Item::LikeOrigin, ORIGIN, values);
                }
            }
        }
    }
    if !find.is_callable() {
        return Err(type_error(cx, "this.findEntry is not a function"));
    }
    let offsets = [Local::number(line_offset), Local::number(column_offset)];
    let range = cx.call(find, this, &offsets)?;
    let [
        generated_line,
        generated_column,
        source,
        source_line,
        source_column,
        name,
    ] = ENTRY;
    for needed in [
        source,
        source_line,
        source_column,
        generated_line,
        generated_column,
    ] {
        if read(cx, range, needed)?.is_undefined() {
            return Ok(cx.new_object().into());
        }
    }
    let from = read(cx, range, generated_line)?;
    let line_offset = minus(cx, line, from)?;
    let from = read(cx, range, generated_column)?;
    let column_offset = minus(cx, column, from)?;
    let name = read(cx, range, name)?;
    let source = read(cx, range, source)?;
    let line = read(cx, range, source_line)?;
    let line = plus(cx, line, line_offset)?;
    let column = read(cx, range, source_column)?;
    let column = plus(cx, column, column_offset)?;
    let values = [name, source, line, column];
    object_like(cx, data, Item::LikeOrigin, ORIGIN, values)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex, PoisonError};

    use ep9_vm::TerminateHandle;

    use super::*;
    use crate::{ClockKind, Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

    fn rows(text: &str) -> Vec<Row> {
        let mut cursor = MapCursor {
            at: 0,
            n: [0.0; 6],
            state: MapState::Between,
        };
        let mut all: Vec<Row> = Vec::new();
        let mut stage: Vec<Row> = Vec::new();
        loop {
            stage.clear();
            let more = cursor.read_some(text.as_bytes(), 0, &mut stage);
            all.extend_from_slice(&stage);
            if more != Ok(true) {
                break;
            }
        }
        all
    }

    fn vlq(text: &str) -> f64 {
        let mut digits = text.bytes().map(|c| digit(Some(c.into())));
        decode_vlq(|| Ok(digits.next().unwrap_or(0))).unwrap_or(f64::NAN)
    }

    #[test]
    fn a_number_is_read_as_in_node() {
        let list = [
            ("A", 0.0),
            ("C", 1.0),
            ("D", -1.0),
            ("gB", 16.0),
            ("hB", -16.0),
            // (-0: only the sign bit)
            ("B", -2_147_483_648.0),
            // The digits after bit 30 wrap around.
            ("gggggggD", 12.0),
        ];
        for (text, n) in list {
            assert_eq!(vlq(text), n, "{text}");
        }
    }

    #[test]
    fn a_text_gives_its_rows() {
        let got = rows("AAAAA,C,CACAC;;CACAC");
        assert_eq!(got.len(), 4);
        assert_eq!(got.first(), Some(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]));
        // (one field: NOTHING is NaN)
        assert!(got.get(1).is_some_and(|r| {
            let [line, col, ..] = *r;
            line == 0.0 && col == 1.0 && is_short(r)
        }));
        assert_eq!(got.get(2), Some(&[0.0, 2.0, 0.0, 1.0, 0.0, 1.0]));
        assert_eq!(got.get(3), Some(&[2.0, 1.0, 0.0, 2.0, 0.0, 2.0]));
        // Decoded source index -2 must stay a full 6-field row, never colliding with NOTHING.
        let neg2 = rows("AFCEA");
        assert_eq!(neg2.as_slice(), &[[0.0, 0.0, -2.0, 1.0, 2.0, 0.0]]);
        assert!(neg2.first().is_some_and(|r| !is_short(r)));
        assert!(rows("AAAA").iter().all(|[.., name]| *name == 0.0));
        assert!(rows("AAAA,").iter().take(1).all(|[.., name]| name.is_nan()));
        assert!(rows(";;;").is_empty());
    }

    #[test]
    fn a_long_text_comes_in_parts() {
        assert_eq!(rows(&"AAAA;".repeat(10_000)).len(), 10_000);
        // Huge semicolon-only and single-VLQ inputs yield every CHUNK_BYTES.
        let semis = ";".repeat(CHUNK_BYTES * 3 + 5);
        let mut cursor = MapCursor {
            at: 0,
            n: [0.0; 6],
            state: MapState::Between,
        };
        let mut out: Vec<Row> = Vec::new();
        let mut chunks = 0;
        while cursor.read_some(semis.as_bytes(), 0, &mut out) == Ok(true) {
            chunks += 1;
            out.clear();
        }
        assert_eq!(chunks, 3);
        assert!(out.is_empty());
        let [line, ..] = cursor.n;
        assert_eq!(line, (CHUNK_BYTES * 3 + 5) as f64);

        let long_vlq = format!("{}C", "g".repeat(CHUNK_BYTES * 2 + 7));
        let mut cursor = MapCursor {
            at: 0,
            n: [0.0; 6],
            state: MapState::Between,
        };
        let mut out: Vec<Row> = Vec::new();
        let mut chunks = 0;
        while cursor.read_some(long_vlq.as_bytes(), 0, &mut out) == Ok(true) {
            chunks += 1;
        }
        assert_eq!(chunks, 2);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out.first().map(|r| {
                let [_, col, ..] = *r;
                col
            }),
            Some(vlq(&long_vlq))
        );
    }

    /// Constructing a dense or unsorted `SourceMap` whose row storage exceeds `max_heap_bytes`
    /// throws a catchable `RangeError` instead of aborting on OOM, and memory recovers afterward.
    #[test]
    fn source_map_respects_heap_limit() {
        let code = "const { SourceMap } = require('node:module');\n\
            const out = [];\n\
            const dense = 'A,'.repeat(600000);\n\
            for (let i = 0; i < 2; i++) {\n\
              try {\n\
                new SourceMap({ sources: ['a'], mappings: dense });\n\
                out.push('no-throw-dense');\n\
              } catch (e) {\n\
                out.push(e.name);\n\
              }\n\
            }\n\
            // Unsorted two-section map (260k rows = ~12.5 MiB; sort aux needs another ~12.5 MiB -> >24 MiB limit).\n\
            const half = 'A;'.repeat(130000);\n\
            try {\n\
              new SourceMap({ sections: [\n\
                { offset: { line: 200000, column: 0 }, map: { sources: ['a'], mappings: half } },\n\
                { offset: { line: 0, column: 0 }, map: { sources: ['b'], mappings: half } },\n\
              ] });\n\
              out.push('no-throw-sort');\n\
            } catch (e) {\n\
              out.push(e.name);\n\
            }\n\
            const ok = new SourceMap({ sources: ['a.js'], mappings: 'AAAA' });\n\
            out.push(ok.findEntry(0, 0).originalSource);\n\
            print(out.join('|'));\n";
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let mut opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_string(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&buf)),
            clock: ClockKind::Test,
            ..RuntimeOptions::default()
        };
        opts.heap.max_heap_bytes = 24 << 20;
        let status = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let mut rt = Runtime::new(opts).ok()?;
                Some(rt.run_main())
            })
            .ok()
            .and_then(|t| t.join().ok())
            .flatten();
        let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        assert_eq!(status, Some(0), "{out}");
        assert_eq!(out, "RangeError|RangeError|RangeError|a.js\n");
    }

    thread_local! {
        static STOP: RefCell<Option<TerminateHandle>> = const { RefCell::new(None) };
    }

    fn stop<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        _args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        cx.poll_interrupt_now()?;
        STOP.with_borrow(|s| {
            if let Some(handle) = s.as_ref() {
                handle.terminate();
            }
        });
        Ok(Local::undefined())
    }

    /// Termination triggered right behind a fresh interrupt budget still interrupts a single
    /// `new SourceMap(...)` mid-scan (semicolons, long VLQ, UTF-16) and mid-merge-sort.
    #[test]
    fn source_map_terminates_mid_constructor() {
        let cases = [
            (
                "semicolons",
                "const m = ';'.repeat(1 << 20);\n\
                 new SourceMap({ sources: [], get mappings() { __stop(); return m; } });",
            ),
            (
                "long vlq",
                "const m = 'g'.repeat(1 << 20) + 'A';\n\
                 new SourceMap({ sources: [], get mappings() { __stop(); return m; } });",
            ),
            (
                "utf16",
                "const m = '\\u4e00' + ';'.repeat(1 << 20);\n\
                 new SourceMap({ sources: [], get mappings() { __stop(); return m; } });",
            ),
            (
                "merge sort",
                "const a = 'AAAAA;'.repeat(1500);\n\
                 let hits = 0;\n\
                 new SourceMap({ sections: [\n\
                   { offset: { line: 5000, column: 0 }, map: { sources: ['a'], mappings: a } },\n\
                   { offset: { line: 0, column: 0 }, map: { sources: ['b'], mappings: a, names: { get 0() { if (++hits === 1500) __stop(); return 'n'; } } } },\n\
                 ] });",
            ),
        ];
        for (label, body) in cases {
            let code = format!(
                "const {{ SourceMap }} = require('node:module');\n{body}\nprint('reached');\n"
            );
            let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
            let opts = RuntimeOptions {
                entry: Entry::Eval {
                    code,
                    kind: EntryKind::Auto,
                },
                stdio: Stdio::Capture(Arc::clone(&buf)),
                clock: ClockKind::Test,
                ..RuntimeOptions::default()
            };
            let status = std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn(move || {
                    let mut rt = Runtime::new(opts).ok()?;
                    STOP.set(Some(rt.isolate().terminate_handle()));
                    rt.isolate().register_host_function("__stop", 0, stop);
                    let rc = rt.run_main();
                    STOP.set(None);
                    Some(rc)
                })
                .ok()
                .and_then(|t| t.join().ok())
                .flatten();
            let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
                .into_owned();
            assert_ne!(status, Some(0), "{label}: expected termination, got {out}");
            assert!(
                !out.contains("reached"),
                "{label}: constructor did not stop: {out}"
            );
        }
    }

    /// Multi-pass `sorted_buffer` (above `MERGE_CHUNK`) preserves stability for duplicate `(line, col)` keys.
    #[test]
    fn sorted_buffer_preserves_order_for_equal_keys() {
        let code = "const { SourceMap } = require('node:module');\n\
            const half = 'AAAAA;'.repeat(600);\n\
            const sm = new SourceMap({ sections: [\n\
              { offset: { line: 0, column: 0 }, map: { sources: ['first'], names: ['n0'], mappings: half } },\n\
              { offset: { line: 0, column: 0 }, map: { sources: ['second'], names: ['n1'], mappings: half } },\n\
            ] });\n\
            const e0 = sm.findEntry(0, 0);\n\
            const e599 = sm.findEntry(599, 0);\n\
            print([e0.originalSource, e0.name, e599.originalSource, e599.name].join('|'));\n";
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_string(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&buf)),
            clock: ClockKind::Test,
            ..RuntimeOptions::default()
        };
        let status = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let mut rt = Runtime::new(opts).ok()?;
                Some(rt.run_main())
            })
            .ok()
            .and_then(|t| t.join().ok())
            .flatten();
        let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        assert_eq!(status, Some(0), "{out}");
        assert_eq!(out, "second|n1|second|n1\n");
    }
}

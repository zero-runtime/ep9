//! The serializer: a value to the bytes of the V8 wire format, version 15. The steps follow
//! V8's `ValueSerializer` (`src/objects/value-serializer.cc`, BSD-3-Clause:
//! THIRD-PARTY-LICENSE, "V8"): the order of the reads (so getters run in V8's order), the ids,
//! the tags and their bytes. The host form of a DOMException is ep9's own.
//!
//! ```text
//!  value(v)   primitive ─► its tag
//!             object ─► a view not seen yet: its buffer first
//!                    ─► seen ─► `^` id   else id = next_id++ (before the checks, as V8)
//!                    ─► callable / Proxy / the global ─► DataCloneError
//!                    ─► by kind: Date RegExp Map Set buffer view wrapper Error array object
//!                    ─► a URL, a URLSearchParams or a URLPattern (web::is_uncloneable), a
//!                       MessageEvent, what markAsUncloneable marked ─► DataCloneError
//!                    ─► a DOMException: `\` 1 and its index in the host list
//!                    ─► a MessagePort of the transfer list: `\` 2 and its index in the list
//!  host_data()  after the value (and after the detach of the transferred buffers): for each
//!               DOMException of the host list, its name, message and stack (node's Finish)
//! ```

use ep9_vm::{
    Cx, IntrinsicId, JsKey, JsObject, JsResult, JsStr, JsString, Local, ObjectClass, PrimitiveType,
    SharedBlockRef, Throw, WellKnownSymbol,
};

use super::{
    DETACHED, HOST_DOMEXCEPTION, HOST_KEY, HOST_NET, HOST_PORT, HOST_SHARED, MAX_DEPTH,
    TRANSFER_NEEDED, UNSUPPORTED_TYPE, VERSION, Wire, cannot_clone, data_clone_error, describe,
    domexception,
};
use crate::node::crypto::native::{self, SharedKey};
use crate::node::event_target::data::Data;
use crate::node::net::{self, ClonedNet};
use crate::node::perf_hooks::{self, Histogram};
use crate::node::tls;
use crate::node::v8::serdes;
use crate::node::worker_threads::{self, Brands};
use crate::web;

/// The view tag of each element type (a Table 71 row: Int8 .. Float64).
pub(crate) const VIEW_TAGS: [u8; 12] = *b"bBCwWdDqQhfF";

/// The element size of each element type (a Table 71 row).
pub(crate) const ELEMENT_SIZES: [u64; 12] = [1, 1, 1, 2, 2, 4, 4, 8, 8, 2, 4, 8];

/// The view tag of a DataView.
pub(crate) const DATA_VIEW_TAG: u8 = b'?';

/// So many objects of a value are found by a look at each: a key of a Map gets an identity hash, which
/// is a new property, and most values have few objects.
const FIRST: usize = 8;

/// One serialization. Lives on the native stack (its Locals stay visible to the GC).
pub(crate) struct Writer<'s> {
    k: Local<'s, JsObject>,
    out: Vec<u8>,
    /// The objects with the ids 0 to [`FIRST`] - 1.
    first: [Local<'s>; FIRST],
    /// Map: object -> id (a Number), for the later ones. Made at the first of them.
    ids: Option<Local<'s, JsObject>>,
    next_id: u32,
    /// Map: transferred ArrayBuffer -> its index in the transfer list.
    transfer: Option<Local<'s, JsObject>>,
    /// Map: transferred port -> its index among the ports of the list.
    ports: Option<Local<'s, JsObject>>,
    /// Read at the first object that can have a mark of node:worker_threads.
    brands: Option<Brands<'s>>,
    /// Read at the first object with a private element.
    url_brands: Option<web::Brands<'s>>,
    sabs: Vec<SharedBlockRef>,
    keys: Vec<SharedKey>,
    shared: Vec<Histogram>,
    nets: Vec<ClonedNet>,
    depth: u32,
    /// Cached DOMException record once made (never caches `None`, since a getter can make one).
    dom_data: Option<Data<'s>>,
    /// A JS array of the DOMExceptions met (made at the first one), and their count.
    hosts: Option<Local<'s, JsObject>>,
    host_count: u64,
    /// The value goes to another process (`channel.rs`).
    channel: bool,
    /// The writer is that of a `v8.Serializer`.
    v8: Option<serdes::SerHost<'s>>,
    /// How many bytes that serializer had before `out`.
    base: usize,
}

impl<'s> Writer<'s> {
    pub(crate) fn new(k: Local<'s, JsObject>) -> Writer<'s> {
        let out: Vec<u8> = Vec::new();
        let sabs: Vec<SharedBlockRef> = Vec::new();
        let shared: Vec<Histogram> = Vec::new();
        Writer {
            k,
            out,
            first: [Local::undefined(); FIRST],
            ids: None,
            next_id: 0,
            transfer: None,
            ports: None,
            brands: None,
            url_brands: None,
            sabs,
            keys: <Vec<SharedKey>>::new(),
            shared,
            nets: <Vec<ClonedNet>>::new(),
            depth: 0,
            dom_data: None,
            hosts: None,
            host_count: 0,
            channel: false,
            v8: None,
            base: 0,
        }
    }

    /// The writer of a message to another process; its first 4 bytes are free.
    pub(super) fn for_channel(k: Local<'s, JsObject>) -> Writer<'s> {
        let mut w = Writer::new(k);
        w.channel = true;
        w.out.extend([0; 4]);
        w
    }

    /// The tag of a host object, its kind, and the numbers and bytes of it.
    pub(super) fn host(&mut self, kind: u64) {
        self.out.push(b'\\');
        self.varint(kind);
    }

    pub(super) fn number_of(&mut self, n: u64) {
        self.varint(n);
    }

    pub(super) fn raw(&mut self, bytes: &[u8]) {
        self.out.extend_from_slice(bytes);
    }

    /// The writer of a `v8.Serializer`: an object that is no value of V8 goes to its methods.
    pub(crate) fn for_v8(k: Local<'s, JsObject>, v8: serdes::SerHost<'s>) -> Writer<'s> {
        let mut w = Writer::new(k);
        w.v8 = Some(v8);
        w
    }

    /// The ids that a serializer keeps between two values, and its transfer map.
    pub(crate) fn resume(&mut self, kept: serdes::SerState<'s>) {
        self.ids = kept.ids;
        self.next_id = kept.next_id;
        self.base = kept.len;
        self.transfer = kept.transfer;
        self.first = [Local::undefined(); FIRST];
    }

    /// The bytes and the ids so far, for the methods of the serializer. The bytes leave the writer.
    pub(crate) fn pause(&mut self, cx: &mut Cx<'s>) -> JsResult<(Vec<u8>, serdes::SerState<'s>)> {
        for (id, o) in self.first.into_iter().enumerate() {
            if o.is_undefined() {
                continue;
            }
            let ids = *self
                .ids
                .get_or_insert_with(|| cx.new_collection(Local::null(), ObjectClass::Map));
            cx.collection_set(ids, ObjectClass::Map, o, Local::number(id as f64))?;
        }
        let bytes = std::mem::take(&mut self.out);
        let kept = serdes::SerState {
            ids: self.ids,
            next_id: self.next_id,
            len: self.base + bytes.len(),
            transfer: self.transfer,
        };
        Ok((bytes, kept))
    }

    /// A tag, a number or bytes of a serializer.
    pub(crate) fn host_tag(&mut self) {
        self.out.push(b'\\');
    }

    pub(crate) fn bytes(&mut self) -> &mut Vec<u8> {
        &mut self.out
    }

    /// The error of a value that cannot be cloned.
    fn refuse(&mut self, cx: &mut Cx<'s>, text: &str) -> Throw {
        match self.v8 {
            Some(v8) => v8.clone_error(cx, text),
            None if self.channel => cx.throw_error(ep9_vm::ErrorKind::Error, text),
            None => data_clone_error(cx, self.k, text),
        }
    }

    /// The transfer maps of node's transfer list: ArrayBuffer -> index, port -> index.
    pub(crate) fn set_transfer(
        &mut self,
        buffers: Local<'s, JsObject>,
        ports: Option<Local<'s, JsObject>>,
    ) {
        self.transfer = Some(buffers);
        self.ports = ports;
    }

    /// `FF 0F`: the version tag and the version.
    pub(crate) fn header(&mut self) {
        self.out.push(0xFF);
        self.varint(u64::from(VERSION));
    }

    /// True if any host objects (`DOMException`) were written and need [`Writer::host_data`].
    #[inline(always)]
    pub(crate) fn has_hosts(&self) -> bool {
        self.host_count > 0
    }

    /// node's `SerializerDelegate::Finish` for its host objects: the data of each DOMException
    /// that the value names (the name, the message and the `stack` read now), in the order met;
    /// a stack that names another DOMException adds it to the list. node calls it after the
    /// transferred buffers are detached, so a `stack` getter runs after the detach.
    #[cold]
    #[inline(never)]
    pub(crate) fn host_data(&mut self, cx: &mut Cx<'s>) -> JsResult<()> {
        let mut i: u64 = 0;
        while i < self.host_count {
            let Some(hosts) = self.hosts else {
                break;
            };
            let e = cx.get_index(hosts, i)?;
            let d = match self.dom_data {
                Some(d) => d,
                None => {
                    let d = domexception::data_of(cx, self.k)?;
                    self.dom_data = Some(d);
                    d
                }
            };
            let Some((name, message)) = domexception::read_fields(cx, d, e)? else {
                return Err(cx.throw_type_error("ep9_rt: dataOf gave no object"));
            };
            let stack = cx.get_v(e, "stack")?;
            let name = cx.to_string(name)?;
            let message = cx.to_string(message)?;
            self.string(cx, name)?;
            self.string(cx, message)?;
            self.value(cx, stack)?;
            i += 1;
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> Wire {
        Wire {
            bytes: self.out,
            sabs: self.sabs,
            hosts: self.host_count > 0 || !self.keys.is_empty() || !self.nets.is_empty(),
            keys: self.keys,
            shared: self.shared,
            nets: self.nets,
        }
    }

    // ---- bytes -----------------------------------------------------------------------------

    pub(crate) fn varint(&mut self, mut n: u64) {
        loop {
            let b = (n & 0x7F) as u8;
            n >>= 7;
            if n == 0 {
                self.out.push(b);
                return;
            }
            self.out.push(b | 0x80);
        }
    }

    fn zigzag(&mut self, n: i32) {
        self.varint(u64::from(((n << 1) ^ (n >> 31)) as u32));
    }

    fn double(&mut self, d: f64) {
        self.out.extend_from_slice(&d.to_le_bytes());
    }

    fn number(&mut self, n: f64) {
        if is_int32(n) {
            self.out.push(b'I');
            self.zigzag(n as i32);
        } else {
            self.out.push(b'N');
            self.double(n);
        }
    }

    /// `WriteString`: one-byte (`"`) if every unit is below 0x100, else two-byte (`c`), after a
    /// `\0` pad when the units would start at an odd offset.
    fn string(&mut self, cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<()> {
        let flat = cx.flatten(s)?;
        match cx.json_units(flat) {
            JsStr::Latin1(text) => {
                self.out.push(b'"');
                self.varint(text.len() as u64);
                self.out.extend_from_slice(text);
            }
            JsStr::Utf16(text) => self.units(text),
        }
        Ok(())
    }

    fn units(&mut self, units: &[u16]) {
        if units.iter().all(|&u| u < 0x100) {
            self.out.push(b'"');
            self.varint(units.len() as u64);
            self.out.extend(units.iter().map(|&u| u as u8));
            return;
        }
        let byte_len = units.len() as u64 * 2;
        if (self.base + self.out.len() + 1 + varint_len(byte_len)) & 1 == 1 {
            self.out.push(0);
        }
        self.out.push(b'c');
        self.varint(byte_len);
        for &u in units {
            self.out.extend_from_slice(&u.to_le_bytes());
        }
    }

    /// `WriteBigIntContents`: the bitfield (sign | byte length << 1), then the 64-bit digits,
    /// least significant first.
    fn bigint(&mut self, cx: &mut Cx<'s>, b: Local<'s>) -> JsResult<()> {
        let hex = cx.bigint_to_string(b, 16)?;
        let hex = cx.to_rust_string(hex)?;
        let (negative, hex) = match hex.strip_prefix('-') {
            Some(h) => (true, h),
            None => (false, hex.as_str()),
        };
        let mut digits: Vec<u64> = Vec::new();
        if hex != "0" {
            let mut end = hex.len();
            while end > 0 {
                let start = end.saturating_sub(16);
                let d = hex
                    .get(start..end)
                    .and_then(|c| u64::from_str_radix(c, 16).ok())
                    .unwrap_or(0);
                digits.push(d);
                end = start;
            }
        }
        let bitfield = u64::from(negative) | ((digits.len() as u64 * 8) << 1);
        self.varint(bitfield);
        for d in digits {
            self.out.extend_from_slice(&d.to_le_bytes());
        }
        Ok(())
    }

    // ---- values ----------------------------------------------------------------------------

    /// `WriteObject`.
    pub(crate) fn value(&mut self, cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<()> {
        if v.is_undefined() {
            self.out.push(b'_');
        } else if v.is_null() {
            self.out.push(b'0');
        } else if let Some(b) = v.as_bool() {
            self.out.push(if b { b'T' } else { b'F' });
        } else if let Some(n) = v.as_number() {
            self.number(n);
        } else if let Some(s) = v.as_string() {
            self.string(cx, s)?;
        } else if cx.is_bigint(v) {
            self.out.push(b'Z');
            self.bigint(cx, v)?;
        } else if let Some(o) = v.as_object() {
            self.receiver(cx, o)?;
        } else {
            return Err(self.cannot_clone(cx, v));
        }
        Ok(())
    }

    fn cannot_clone(&mut self, cx: &mut Cx<'s>, v: Local<'s>) -> Throw {
        match describe(cx, v) {
            Ok(d) => self.refuse(cx, &cannot_clone(&d)),
            Err(t) => t,
        }
    }

    fn id_of(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<Option<u32>> {
        if let Some(id) = self.first.iter().position(|v| v.is_same_bits(&o)) {
            return Ok(Some(id as u32));
        }
        let Some(ids) = self.ids else {
            return Ok(None);
        };
        Ok(cx
            .collection_get(ids, ObjectClass::Map, o)?
            .and_then(|n| n.as_number())
            .map(|n| n as u32))
    }

    /// `WriteJSReceiver` (with the view step of `WriteObject` before it).
    fn receiver(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<()> {
        let element = cx.typed_array_element(o);
        let data_view = cx.is_data_view(o);
        let apart = self.channel || self.v8.is_some_and(|v8| v8.views);
        if (element.is_some() || data_view) && !apart && self.id_of(cx, o)?.is_none() {
            // A view's buffer goes first, before the view gets its id.
            let buffer = if element.is_some() {
                cx.typed_array_buffer(o)?
            } else {
                cx.data_view_buffer(o)?
            };
            self.receiver(cx, buffer)?;
        }
        if let Some(id) = self.id_of(cx, o)? {
            self.out.push(b'^');
            self.varint(u64::from(id));
            return Ok(());
        }
        let id = self.next_id;
        self.next_id += 1;
        match self.first.get_mut(id as usize) {
            Some(place) => *place = o.into(),
            None => {
                let ids = *self
                    .ids
                    .get_or_insert_with(|| cx.new_collection(Local::null(), ObjectClass::Map));
                cx.collection_set(ids, ObjectClass::Map, o, Local::number(f64::from(id)))?;
            }
        }
        let global = cx.global();
        let o = crate::node::process::clone_form(cx, o)?;
        if cx.is_callable(o)
            || cx.is_proxy(o)
            || o.is_same_bits(&global)
            || crate::keep::is_main_global(cx, o)?
        {
            return Err(self.cannot_clone(cx, o.into()));
        }
        cx.check_native_stack()?;
        if self.depth >= MAX_DEPTH {
            return Err(cx.throw_range_error("Maximum call stack size exceeded"));
        }
        cx.poll_interrupt()?;
        self.depth += 1;
        let r = self.receiver_body(cx, o, element, data_view);
        self.depth -= 1;
        r
    }

    fn receiver_body(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        element: Option<u8>,
        data_view: bool,
    ) -> JsResult<()> {
        if cx.is_array_buffer(o) || cx.is_shared_array_buffer(o) {
            return self.array_buffer(cx, o);
        }
        if self.channel && (element.is_some() || data_view) {
            return self.channel_view(cx, self.k, o, element);
        }
        if let Some(v8) = self.v8
            && v8.views
            && (element.is_some() || data_view)
        {
            return v8.host_object(cx, self, o, element);
        }
        if let Some(e) = element {
            return self.view(cx, o, Some(e));
        }
        if data_view {
            return self.view(cx, o, None);
        }
        match cx.object_class(o) {
            Some(ObjectClass::Date) => {
                let t = cx.slot(o, ObjectClass::Date, 0)?;
                self.out.push(b'D');
                self.double(t.as_number().unwrap_or(f64::NAN));
                return Ok(());
            }
            Some(ObjectClass::RegExp) => return self.regexp(cx, o),
            Some(ObjectClass::Map) => return self.collection(cx, o, ObjectClass::Map),
            Some(ObjectClass::Set) => return self.collection(cx, o, ObjectClass::Set),
            // Every other kind with internal slots: WeakMap, Promise, iterators, Intl, ...
            Some(_) => return Err(self.cannot_clone(cx, o.into())),
            None => {}
        }
        if let Some(p) = cx.primitive_data(o) {
            return self.wrapper(cx, p);
        }
        if self.is_symbol_wrapper(cx, o)? {
            return Err(self.cannot_clone(cx, o.into()));
        }
        if cx.is_array(o) {
            return self.array(cx, o);
        }
        // node marks a URL and a URLSearchParams as not cloneable (markTransferMode): V8 asks its
        // delegate (IsHostObject) for a plain object and an error, and node's WriteHostObject refuses
        // one with the mark (a URLPattern: a BaseObject with no clone step, refused the same way).
        // Each of these classes has a private element, so most objects need no look at the records.
        let private = cx.may_have_private(o);
        if (private || Brands::any_object()) && self.port_or_refuse(cx, o, private)? {
            return Ok(());
        }
        if cx.is_error(o) {
            if !self.channel && self.v8.is_none() && self.is_dom_exception(cx, o)? {
                return self.dom_exception(cx, o);
            }
            return self.error(cx, o);
        }
        self.plain_object(cx, o)
    }

    /// Writes the port `o` (true), or refuses an object with a mark. `private`: `o` has a private element.
    #[inline(never)]
    fn port_or_refuse(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        private: bool,
    ) -> JsResult<bool> {
        let brands = Brands::read(cx, self.k, self.brands)?;
        self.brands = Some(brands);
        if let Some(id) = brands.port(cx, o) {
            match self.v8 {
                Some(v8) => v8.host_object(cx, self, o, None)?,
                None if self.channel => self.channel_other(cx, o)?,
                None => self.port(cx, o, id)?,
            }
            return Ok(true);
        }
        if self.channel {
            return Ok(false);
        }
        // (`v8.serialize` asks `_writeHostObject` for an object of node's library that is C++ in node; the marks
        // are for the messages between threads)
        let is_context = private && tls::is_native_context(cx, self.k, o)?;
        if let Some(v8) = self.v8 {
            let is_host = is_context || private && native::shared_key(cx, o.into())?.is_some();
            if is_host {
                v8.host_object(cx, self, o, None)?;
            }
            return Ok(is_host);
        }
        if is_context {
            return Err(self.refuse(cx, UNSUPPORTED_TYPE));
        }
        if private && let Some(key) = native::shared_key(cx, o.into())? {
            if matches!(key, SharedKey::Cert(_)) && brands.is_uncloneable(cx, o)? {
                return Err(data_clone_error(cx, self.k, UNSUPPORTED_TYPE));
            }
            self.out.push(b'\\');
            self.varint(u64::from(HOST_KEY));
            self.varint(self.keys.len() as u64);
            self.keys.push(key);
            return Ok(true);
        }
        if brands.is_uncloneable(cx, o)?
            || private
                && (web::is_uncloneable(cx, &mut self.url_brands, o)?
                    || web::is_fetch_uncloneable(cx, o)?)
        {
            return Err(self.refuse(cx, UNSUPPORTED_TYPE));
        }
        match perf_hooks::to_wire(cx, self.k, o, private)? {
            perf_hooks::OnWire::Other => {}
            perf_hooks::OnWire::Refused => return Err(self.refuse(cx, UNSUPPORTED_TYPE)),
            perf_hooks::OnWire::Histogram(h) => {
                self.out.push(b'\\');
                self.varint(u64::from(HOST_SHARED));
                self.varint(self.shared.len() as u64);
                self.shared.push(h);
                return Ok(true);
            }
        }
        if let Some(net_obj) = net::to_wire(cx, self.k, o, private)? {
            self.out.push(b'\\');
            self.varint(u64::from(HOST_NET));
            self.varint(self.nets.len() as u64);
            self.nets.push(net_obj);
            return Ok(true);
        }
        Ok(false)
    }

    /// `WriteJSObject`. A function of its own: with the caller's frame gone (its last step is this call)
    /// a deep value needs about 240 bytes of stack for each level.
    #[inline(never)]
    fn plain_object(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<()> {
        self.out.push(b'o');
        let n = match self.fields(cx, o)? {
            Some(n) => n,
            None => self.properties(cx, o, false)?,
        };
        self.out.push(b'{');
        self.varint(u64::from(n));
        Ok(())
    }

    /// A Symbol wrapper (`Object(Symbol())`): `primitive_data` gives no Symbol, so the test is
    /// its prototype, then thisSymbolValue. A Symbol wrapper whose prototype was changed is
    /// not found (route W6-HOOKS: a wrapper read for symbols).
    fn is_symbol_wrapper(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
        let proto = cx.get_prototype_of(o)?;
        let symbol_proto = cx.intrinsic(IntrinsicId::SymbolPrototype);
        if !proto.is_same_bits(&symbol_proto) {
            return Ok(false);
        }
        match cx.this_primitive_value(o, PrimitiveType::Symbol) {
            Ok(_) => Ok(true),
            Err(t) => cx.catch_exception(t).map(|_| false),
        }
    }

    /// `WriteJSPrimitiveWrapper`.
    fn wrapper(&mut self, cx: &mut Cx<'s>, p: Local<'s>) -> JsResult<()> {
        if let Some(b) = p.as_bool() {
            self.out.push(if b { b'y' } else { b'x' });
        } else if let Some(n) = p.as_number() {
            self.out.push(b'n');
            self.double(n);
        } else if let Some(s) = p.as_string() {
            self.out.push(b's');
            self.string(cx, s)?;
        } else {
            self.out.push(b'z');
            self.bigint(cx, p)?;
        }
        Ok(())
    }

    /// `WriteJSRegExp`: the source as V8 keeps it (escaped) and the flag bits.
    fn regexp(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<()> {
        let source = cx.slot(o, ObjectClass::RegExp, 0)?;
        let flags = cx.slot(o, ObjectClass::RegExp, 1)?;
        let mut units: Vec<u16> = Vec::new();
        if let Some(s) = source.as_string() {
            let flat = cx.flatten(s)?;
            let len = cx.string_len(flat);
            cx.push_code_units(flat, 0, len, &mut units);
        }
        let flags = match flags.as_string() {
            Some(f) => cx.to_rust_string(f)?,
            None => String::new(),
        };
        self.out.push(b'R');
        self.units(&escape_source(&units));
        self.varint(u64::from(flag_bits(&flags)));
        Ok(())
    }

    /// `WriteJSMap` and `WriteJSSet`: the entries are copied first (a getter can change the
    /// collection), then written.
    fn collection(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        class: ObjectClass,
    ) -> JsResult<()> {
        let map = class == ObjectClass::Map;
        let copy = cx.new_array();
        let mut n: u64 = 0;
        let mut c = cx.collection_cursor(o, class)?;
        while let Some((key, value)) = cx.collection_next(&mut c) {
            cx.create_data_property_index_or_throw(copy, n, key)?;
            n += 1;
            if map {
                cx.create_data_property_index_or_throw(copy, n, value)?;
                n += 1;
            }
        }
        self.out.push(if map { b';' } else { b'\'' });
        for i in 0..n {
            let v = cx.get_index(copy, i)?;
            self.value(cx, v)?;
        }
        self.out.push(if map { b':' } else { b',' });
        self.varint(n);
        Ok(())
    }

    /// `WriteJSArrayBuffer`.
    fn array_buffer(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<()> {
        if let Some(v8) = self.v8
            && cx.is_shared_array_buffer(o)
        {
            let id = match v8.shared_id(cx, o)? {
                Some(id) => id,
                None => return Err(self.cannot_clone(cx, o.into())),
            };
            self.out.push(b'u');
            self.varint(u64::from(id));
            return Ok(());
        }
        if cx.is_shared_array_buffer(o) {
            if self.channel {
                return Err(self.cannot_clone(cx, o.into()));
            }
            let block = cx.shared_array_buffer_block(o)?;
            self.out.push(b'u');
            self.varint(self.sabs.len() as u64);
            self.sabs.push(block);
            return Ok(());
        }
        if let Some(t) = self.transfer
            && let Some(i) = cx.collection_get(t, ObjectClass::Map, o)?
        {
            self.out.push(b't');
            self.varint(i.as_number().map_or(0, |n| n as u64));
            return Ok(());
        }
        if cx.is_detached_buffer(o) {
            return Err(self.refuse(cx, DETACHED));
        }
        let len = cx.array_buffer_byte_length(o)?;
        let max = cx.array_buffer_max_byte_length(o)?;
        if len > u64::from(u32::MAX) || max.is_some_and(|m| m > u64::from(u32::MAX)) {
            return Err(self.cannot_clone(cx, o.into()));
        }
        match max {
            Some(m) => {
                self.out.push(b'~');
                self.varint(len);
                self.varint(m);
            }
            None => {
                self.out.push(b'B');
                self.varint(len);
            }
        }
        cx.read_buffer_bytes(o, 0, len, &mut self.out)
    }

    /// `WriteJSArrayBufferView` (the buffer was written before): the view tag, the byte offset
    /// and length, the flags (bit 0 length-tracking, bit 1 on a resizable ArrayBuffer).
    fn view(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        element: Option<u8>,
    ) -> JsResult<()> {
        let (tag, buffer, offset, length, tracking) = match element {
            Some(e) => {
                let Some(n) = cx.typed_array_length(o)? else {
                    return Err(self.cannot_clone(cx, o.into()));
                };
                let size = ELEMENT_SIZES.get(usize::from(e)).copied().unwrap_or(1);
                let tag = VIEW_TAGS.get(usize::from(e)).copied().unwrap_or(b'B');
                let buffer = cx.typed_array_buffer(o)?;
                let offset = cx.typed_array_byte_offset(o)?;
                let tracking = cx.typed_array_fixed_length(o)?.is_none();
                (tag, buffer, offset, n * size, tracking)
            }
            None => {
                let (Some(offset), Some(length)) =
                    (cx.data_view_byte_offset(o)?, cx.data_view_byte_length(o)?)
                else {
                    return Err(self.cannot_clone(cx, o.into()));
                };
                let buffer = cx.data_view_buffer(o)?;
                // Slot 2 is [[ByteLength]]: the int32 -1 for auto (length-tracking).
                let raw = cx.slot(o, ObjectClass::DataView, 2)?;
                let tracking = raw.as_number() == Some(-1.0);
                (DATA_VIEW_TAG, buffer, offset, length, tracking)
            }
        };
        let on_rab = !cx.is_shared_array_buffer(buffer)
            && cx.array_buffer_max_byte_length(buffer)?.is_some();
        self.out.push(b'V');
        self.out.push(tag);
        self.varint(offset);
        // V8 writes its raw byte length field: 0 for a length-tracking view.
        self.varint(if tracking { 0 } else { length });
        self.varint(u64::from(tracking) | (u64::from(on_rab) << 1));
        Ok(())
    }

    /// `o` is a DOMException (checks its private `#name` field; reads no property). No
    /// DOMException exists before the module is made, so the module is not made here.
    #[cold]
    #[inline(never)]
    fn is_dom_exception(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
        let d = match self.dom_data {
            Some(d) => d,
            None => match domexception::data_if_made(cx, self.k)? {
                Some(d) => {
                    self.dom_data = Some(d);
                    d
                }
                None => return Ok(false),
            },
        };
        Ok(domexception::is_dom_exception(cx, d, o.into()))
    }

    /// ep9's host form of a DOMException: `\`, kind 1, then its index in the host list (node
    /// writes its own host index). Its data comes after the value: `host_data`.
    #[cold]
    #[inline(never)]
    fn dom_exception(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<()> {
        let hosts = match self.hosts {
            Some(h) => h,
            None => {
                let h = cx.new_array();
                self.hosts = Some(h.into());
                h.into()
            }
        };
        cx.create_data_property_index_or_throw(hosts, self.host_count, o)?;
        self.out.push(b'\\');
        self.varint(u64::from(HOST_DOMEXCEPTION));
        self.varint(self.host_count);
        self.host_count += 1;
        Ok(())
    }

    /// A MessagePort (`WriteHostObject`): kind 2 and its index in the transfer list.
    fn port(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>, id: u32) -> JsResult<()> {
        if !worker_threads::is_open(cx, id)? {
            return Err(self.refuse(cx, UNSUPPORTED_TYPE));
        }
        let index = match self.ports {
            Some(ports) => cx.collection_get(ports, ObjectClass::Map, o)?,
            None => None,
        };
        let Some(index) = index.and_then(|i| i.as_number()) else {
            return Err(self.refuse(cx, TRANSFER_NEEDED));
        };
        self.out.push(b'\\');
        self.varint(u64::from(HOST_PORT));
        self.varint(index as u64);
        Ok(())
    }

    /// `WriteJSError`: the own `message` and `cause` descriptors first, then `name` (one of the
    /// 6 native kinds, else Error), the message, `stack` if a string, the cause.
    fn error(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<()> {
        let message = cx.get_own_property(o, "message")?;
        let cause = cx.get_own_property(o, "cause")?;
        self.out.push(b'r');
        let name = cx.get(o, "name")?;
        let name = cx.to_string(name)?;
        let name = cx.to_rust_string(name)?;
        let kind = match name.as_str() {
            "EvalError" => Some(b'E'),
            "RangeError" => Some(b'R'),
            "ReferenceError" => Some(b'F'),
            "SyntaxError" => Some(b'S'),
            "TypeError" => Some(b'T'),
            "URIError" => Some(b'U'),
            _ => None,
        };
        if let Some(k) = kind {
            self.out.push(k);
        }
        if let Some(d) = message
            && d.is_data()
        {
            let m = cx.to_string(d.value.unwrap_or_else(Local::undefined))?;
            self.out.push(b'm');
            self.string(cx, m)?;
        }
        let stack = cx.get(o, "stack")?;
        if let Some(s) = stack.as_string() {
            self.out.push(b's');
            self.string(cx, s)?;
        }
        if let Some(d) = cause
            && d.is_data()
        {
            self.out.push(b'c');
            self.value(cx, d.value.unwrap_or_else(Local::undefined))?;
        }
        self.out.push(b'.');
        Ok(())
    }

    /// `WriteJSArray`.
    fn array(&mut self, cx: &mut Cx<'s>, a: Local<'s, JsObject>) -> JsResult<()> {
        let length = super::array_len(cx, a)?;
        let Some(as_doubles) = self.packed(cx, a, length)? else {
            return self.any_array(cx, a, length);
        };
        self.out.push(b'A');
        self.varint(length);
        let mut at = 0;
        while let Some(v) = self.elements(cx, a, length, as_doubles, &mut at)? {
            self.receiver(cx, v)?;
        }
        self.array_end(cx, a, length)
    }

    /// The other properties of a dense array, and its end.
    fn array_end(&mut self, cx: &mut Cx<'s>, a: Local<'s, JsObject>, length: u64) -> JsResult<()> {
        let n = self.properties(cx, a, true)?;
        self.out.push(b'$');
        self.varint(u64::from(n));
        self.varint(length);
        Ok(())
    }

    /// `WriteJSArray`: dense (`A`) when V8 would have packed fast elements (no hole, every
    /// element a data property that is writable, enumerable and configurable, extensible), else
    /// sparse (`a`). V8 keeps an element with any other attributes in dictionary elements, and
    /// the sparse form writes only the enumerable keys. A dense array of Numbers with one that
    /// is not an int32 is V8's double kind: every element is written as `N`.
    #[inline(never)]
    fn any_array(&mut self, cx: &mut Cx<'s>, a: Local<'s, JsObject>, length: u64) -> JsResult<()> {
        let keys = cx.own_property_keys(a)?;
        let mut indices: u64 = 0;
        let mut data = true;
        let mut numbers = true;
        let mut doubles = false;
        let key_count = super::array_len(cx, keys.into())?;
        for i in 0..key_count.min(length) {
            let key = cx.get_index(keys, i)?;
            let Some(key) = key.as_string() else { break };
            if index_of(cx, key)? != Some(i) {
                break;
            }
            indices += 1;
            match cx.get_own_property(a, key)? {
                Some(d)
                    if d.is_data()
                        && d.writable == Some(true)
                        && d.enumerable == Some(true)
                        && d.configurable == Some(true) =>
                {
                    let v = d.value.unwrap_or_else(Local::undefined);
                    match v.as_number() {
                        Some(n) => doubles |= !is_int32(n),
                        None => numbers = false,
                    }
                }
                _ => data = false,
            }
        }
        let dense = indices == length && data && cx.is_extensible(a)?;
        if !dense {
            self.out.push(b'a');
            self.varint(length);
            let n = self.properties(cx, a, false)?;
            self.out.push(b'@');
            self.varint(u64::from(n));
            self.varint(length);
            return Ok(());
        }
        self.out.push(b'A');
        self.varint(length);
        let as_doubles = numbers && doubles;
        for i in 0..length {
            // The element as it is now (a getter of an earlier element can change the array).
            let key = cx.get_index(keys, i)?;
            let desc = match key.as_string() {
                Some(k) => cx.get_own_property(a, k)?,
                None => None,
            };
            let Some(d) = desc else {
                self.out.push(b'-');
                continue;
            };
            let v = self.read_desc(cx, a, d)?;
            self.element(cx, v, as_doubles)?;
        }
        self.array_end(cx, a, length)
    }

    /// The fast form of the test of [`Writer::any_array`], in one pass and with no key: `Some` if each
    /// index of `a` below `length` is an own element, with true for V8's double kind. An extensible Array
    /// whose elements are a dense store has them with the default attributes (any other one moves the
    /// elements into a dictionary, and a frozen or sealed Array is not extensible).
    #[inline(never)]
    fn packed(
        &mut self,
        cx: &mut Cx<'s>,
        a: Local<'s, JsObject>,
        length: u64,
    ) -> JsResult<Option<bool>> {
        if length == 0 || !cx.is_extensible(a)? || cx.dense_count(a) < length {
            return Ok(None);
        }
        let (mut numbers, mut doubles) = (true, false);
        let mut see = |v: Local<'s>| match v.as_number() {
            Some(n) => doubles |= !is_int32(n),
            None => numbers = false,
        };
        let mut items = [Local::undefined(); ITEMS];
        let mut at: u64 = 0;
        while at < length {
            let n = cx.dense_items(a, at, &mut items);
            items.iter().take(n).for_each(|&v| see(v));
            at += n as u64;
            if n == 0 {
                // An Array of doubles, or a hole.
                let Some(v) = cx.dense_element(a, at) else {
                    return Ok(None);
                };
                see(v);
                at += 1;
            }
        }
        Ok(Some(numbers && doubles))
    }

    /// Writes the elements of an Array for [`Writer::array`] from index `at` on, up to the first one that
    /// is an object: the caller writes that one, so the list of this function is not on the native stack
    /// for each level of a deep value. `None`: that was the last one. Each element is read as it is now:
    /// code that ran in an object before it can have changed the Array.
    #[inline(never)]
    fn elements(
        &mut self,
        cx: &mut Cx<'s>,
        a: Local<'s, JsObject>,
        length: u64,
        as_doubles: bool,
        at: &mut u64,
    ) -> JsResult<Option<Local<'s, JsObject>>> {
        let mut items = [Local::undefined(); ITEMS];
        // Behind an object there is often another one: a look at one element first.
        let mut look = 1;
        while *at < length {
            let room = items.get_mut(..look).unwrap_or_default();
            let n = cx.dense_items(a, *at, room) as u64;
            look = ITEMS;
            let end = (*at + n).min(length);
            for &v in items.iter().take((end - *at) as usize) {
                *at += 1;
                if let Some(o) = v.as_object() {
                    return Ok(Some(o));
                }
                self.element(cx, v, as_doubles)?;
            }
            if n > 0 {
                continue;
            }
            // An Array of doubles, or one that has changed.
            let i = *at;
            *at += 1;
            let v = match cx.dense_element(a, i) {
                Some(v) => v,
                None => {
                    let key = cx.to_property_key(Local::number(i as f64))?;
                    let Some(d) = cx.get_own_property(a, key)? else {
                        self.out.push(b'-');
                        continue;
                    };
                    self.read_desc(cx, a, d)?
                }
            };
            if let Some(o) = v.as_object() {
                return Ok(Some(o));
            }
            self.element(cx, v, as_doubles)?;
        }
        Ok(None)
    }

    /// One element; `as_doubles`: a Number of an array of V8's double kind.
    fn element(&mut self, cx: &mut Cx<'s>, v: Local<'s>, as_doubles: bool) -> JsResult<()> {
        match v.as_number() {
            Some(n) if as_doubles => {
                self.out.push(b'N');
                self.double(n);
                Ok(())
            }
            _ => self.value(cx, v),
        }
    }

    /// The value of a property from its descriptor: a getter runs with `o` as this.
    fn read_desc(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        d: ep9_vm::PropertyDescriptor<'s>,
    ) -> JsResult<Local<'s>> {
        if d.is_accessor() {
            return match d.get {
                Some(g) if cx.is_callable(g) => cx.call(g, o, &[]),
                _ => Ok(Local::undefined()),
            };
        }
        Ok(d.value.unwrap_or_else(Local::undefined))
    }

    /// `WriteJSObjectPropertiesSlow` on the own enumerable string keys (taken before any getter
    /// runs): each key that is still an own property, then its value. An array index key is
    /// written as a Number. `skip_indices`: the keys of a dense array after its elements.
    #[inline(never)]
    fn properties(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        skip_indices: bool,
    ) -> JsResult<u32> {
        if skip_indices && cx.has_no_names(o) {
            return Ok(0);
        }
        let keys = cx.own_property_keys(o)?;
        let count = super::array_len(cx, keys.into())?;
        let mut take: Vec<bool> = Vec::with_capacity(count as usize);
        for i in 0..count {
            let key = cx.get_index(keys, i)?;
            let t = match key.as_string() {
                Some(k) if !(skip_indices && index_of(cx, k)?.is_some()) => cx
                    .get_own_property(o, k)?
                    .is_some_and(|d| d.enumerable == Some(true)),
                _ => false,
            };
            take.push(t);
        }
        let mut written: u32 = 0;
        for (i, t) in take.into_iter().enumerate() {
            if !t {
                continue;
            }
            let key = cx.get_index(keys, i as u64)?;
            let Some(key) = key.as_string() else { continue };
            // A getter can delete a later key: then it is not written.
            let Some(d) = cx.get_own_property(o, key)? else {
                continue;
            };
            let v = self.read_desc(cx, o, d)?;
            match index_of(cx, key)? {
                Some(i) => self.number(i as f64),
                None => self.string(cx, key)?,
            }
            self.value(cx, v)?;
            written += 1;
        }
        Ok(written)
    }

    /// [`Writer::properties`] of an object with few keys, all of them names of data properties
    /// ([`Cx::own_enumerable_fields`]): `None` for any other one.
    fn fields(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<Option<u32>> {
        let Some(mut walk) = self.first_fields(cx, o)? else {
            return Ok(None);
        };
        while let Some(v) = walk.object.take() {
            self.receiver(cx, v)?;
            walk.written += 1;
            if walk.at < walk.count {
                self.next_fields(cx, o, &mut walk)?;
            }
        }
        Ok(Some(walk.written))
    }

    /// The fields up to the first one whose value is an object, and the keys behind that one.
    #[inline(never)]
    fn first_fields(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
    ) -> JsResult<Option<Fields<'s>>> {
        let mut fields = no_fields(cx);
        let Some(count) = cx.own_enumerable_fields(o, &mut fields) else {
            return Ok(None);
        };
        let mut walk = Fields {
            object: None,
            keys: None,
            at: 0,
            count: count as u32,
            written: 0,
        };
        // (no code runs in here)
        for &(key, value) in fields.iter().take(count) {
            let Some(name) = key.as_string() else {
                continue;
            };
            self.string(cx, name)?;
            walk.at += 1;
            if let Some(v) = value.as_object() {
                walk.object = Some(v);
                break;
            }
            self.value(cx, value)?;
            walk.written += 1;
        }
        if walk.at < walk.count {
            let keys = fields.map(|(key, _)| key.value());
            let keys = cx.create_array_from_list(keys.get(..count).unwrap_or_default())?;
            walk.keys = Some(keys.into());
        }
        Ok(Some(walk))
    }

    /// The next fields up to an object. The code of a getter in the last object can have changed `o`: a
    /// field counts if it is still in its place, and any other key takes the steps.
    #[inline(never)]
    fn next_fields(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        walk: &mut Fields<'s>,
    ) -> JsResult<()> {
        let Some(keys) = walk.keys else {
            return Ok(());
        };
        let mut fields = no_fields(cx);
        let mut count = cx.own_enumerable_fields(o, &mut fields).unwrap_or(0);
        while walk.at < walk.count {
            let key = cx.get_index(keys, u64::from(walk.at))?;
            let field = fields.get(..count).and_then(|f| f.get(walk.at as usize));
            walk.at += 1;
            let Some(name) = key.as_string() else {
                continue;
            };
            let value = match field {
                Some((k, value)) if k.is_same_bits(&key) => *value,
                _ => {
                    let Some(d) = cx.get_own_property(o, name)? else {
                        continue;
                    };
                    if d.is_accessor() {
                        // Its code can change the values that were read before.
                        count = 0;
                    }
                    self.read_desc(cx, o, d)?
                }
            };
            self.string(cx, name)?;
            if let Some(v) = value.as_object() {
                walk.object = Some(v);
                return Ok(());
            }
            self.value(cx, value)?;
            walk.written += 1;
        }
        Ok(())
    }
}

/// A walk over the fields of an object ([`Writer::fields`]). It stops at each value that is an object:
/// the lists of fields are not on the native stack while that one is written, so a deep value needs
/// little stack for each level.
struct Fields<'s> {
    /// The object to write now.
    object: Option<Local<'s, JsObject>>,
    /// A JS array of all keys, made if there is one behind an object: the keys are those from before any
    /// code ran.
    keys: Option<Local<'s, JsObject>>,
    /// The next key, and the number of keys.
    at: u32,
    count: u32,
    written: u32,
}

fn no_fields<'s>(cx: &Cx<'s>) -> [(Local<'s, JsKey>, Local<'s>); FIELDS] {
    let no_key = cx.well_known_symbol(WellKnownSymbol::ITERATOR).into();
    [(no_key, Local::undefined()); FIELDS]
}

/// The most keys of an object that [`Writer::fields`] takes, and how many elements of an Array are read
/// in one step.
const FIELDS: usize = 16;
const ITEMS: usize = 32;

/// `n` is an int32 that is not -0.
fn is_int32(n: f64) -> bool {
    f64::from(n as i32) == n && !(n == 0.0 && n.is_sign_negative())
}

/// The number of bytes of the varint of `n`.
fn varint_len(mut n: u64) -> usize {
    let mut len = 1;
    while n >= 0x80 {
        n >>= 7;
        len += 1;
    }
    len
}

/// The array index of the key `s` (a canonical integer below 2^32 - 1), or `None`.
pub(crate) fn index_of<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Option<u64>> {
    let len = cx.string_len(s);
    if len == 0 || len > 10 {
        return Ok(None);
    }
    let flat = cx.flatten(s)?;
    let mut n: u64 = 0;
    for i in 0..len {
        let Some(u) = cx.code_unit_at(flat, i) else {
            return Ok(None);
        };
        if !(u16::from(b'0')..=u16::from(b'9')).contains(&u)
            || (i == 0 && u == u16::from(b'0') && len > 1)
        {
            return Ok(None);
        }
        n = n * 10 + u64::from(u - u16::from(b'0'));
    }
    Ok((n < u64::from(u32::MAX)).then_some(n))
}

/// The flag bits of V8's `JSRegExp::Flags` from a flags string.
pub(crate) fn flag_bits(flags: &str) -> u32 {
    flags
        .bytes()
        .map(|c| match c {
            b'g' => 1,
            b'i' => 2,
            b'm' => 4,
            b'y' => 8,
            b'u' => 16,
            b's' => 32,
            b'l' => 64,
            b'd' => 128,
            b'v' => 256,
            _ => 0,
        })
        .fold(0, |a, b| a | b)
}

/// V8's `WriteEscapedRegExpSource` (src/regexp/regexp.cc): `/` outside a class becomes `\/`, a line
/// terminator becomes `\n`, `\r`, ` ` or ` ` (a backslash before one is dropped),
/// and the empty source is `(?:)`.
pub(crate) fn escape_source(src: &[u16]) -> Vec<u16> {
    if src.is_empty() {
        return "(?:)".encode_utf16().collect::<Vec<u16>>();
    }
    let escape = |u: u16| -> Option<&'static str> {
        match u {
            0x0A => Some("\\n"),
            0x0D => Some("\\r"),
            0x2028 => Some("\\u2028"),
            0x2029 => Some("\\u2029"),
            _ => None,
        }
    };
    let mut out: Vec<u16> = Vec::with_capacity(src.len() + 2);
    let mut class = false;
    let mut s = 0;
    while let Some(&c) = src.get(s) {
        if c == u16::from(b'\\') {
            match src.get(s + 1) {
                Some(&next) if escape(next).is_some() => {
                    // This backslash is dropped: the line terminator gets its own escape.
                    s += 1;
                    continue;
                }
                Some(&next) => {
                    out.push(c);
                    out.push(next);
                    s += 2;
                    continue;
                }
                None => {
                    out.push(c);
                    break;
                }
            }
        }
        if c == u16::from(b'/') && !class {
            out.push(u16::from(b'\\'));
        } else if c == u16::from(b'[') {
            class = true;
        } else if c == u16::from(b']') {
            class = false;
        } else if let Some(e) = escape(c) {
            out.extend(e.encode_utf16());
            s += 1;
            continue;
        }
        out.push(c);
        s += 1;
    }
    out
}

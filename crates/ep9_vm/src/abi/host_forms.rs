//! Host forms for the runtime crate `ep9_rt` (H20 part 2; H40 hook HH-10, "host fast forms"):
//! entry points that do in one call what a host function did with one call per property or per 8
//! bytes. Each gives what the calls that it stands for give; none runs JS.
//!
//! ```text
//! Cx::own_data_fields     the own keys and values of a plain object, or None: then the caller
//!                         takes the steps ([[OwnPropertyKeys]], then a [[Get]] per key)
//! Cx::dense_items         a run of elements of an Array, up to the first hole: then the caller
//!                         takes the steps (a [[Get]] per index)
//! Cx::read_buffer_bytes   a run of bytes of a buffer, to the end of a Vec
//! Cx::write_buffer_bytes  a run of bytes into a buffer
//! Cx::new_string_latin1   a string of bytes that need no check
//! Cx::new_private_name    a private name (`#x`) for the 3 below
//! Cx::private_name        the private name of an object that a class of the host's own JS made
//! Cx::private_get         o.#x, or None: then the caller has the step for a wrong receiver
//! Cx::own_enumerable_fields  the enumerable own data fields of a plain object, in one step
//! Cx::has_no_names        true: the own keys of an Array are its indices and `length`, of a TypedArray its indices
//! Cx::may_have_private    false: the object has no private element, so it is of no class with a brand
//! Cx::new_private_object  the object that the constructor of a class with the field #x makes
//! Cx::new_object_like     the same from another object of the class, for less
//! Cx::new_record, Cx::set_dense_item   an Array as the state of such an object: made, written
//! Cx::new_builtin_constructor   a class of the host whose constructor is a host function
//! Cx::new_host_function         a function of the host that `new` takes too, as an ordinary function
//! Cx::as_key              a Value that is a property key already
//! Cx::find_key            an interned string among each second element of an Array
//! Cx::memo_get, Cx::memo_put   a small table in an Array: a key to what the host made of it
//! Cx::reads_undefined     whether a [[Get]] gives undefined and runs no code
//! Cx::known_instance      `instanceof`, or None when it could run code
//! Cx::own_is              whether an own property is still the function that the host gave it
//! Cx::own_is_as           the same, and whether it is still the same kind: a value or a getter
//! Cx::prototype_changes   whether what the host saw on a prototype chain is still true
//! Cx::clear_dead_stack    no old word on the native stack holds what the host is done with
//! ```
//!
//! The private forms let a host function test the brand of its receiver, and make an object with that
//! brand, with no call into JS: the class in the host's JS and the host function share the name.

use core::cell::RefCell;

use ep9_value::JsResult;

use super::{Cx, HostFn, JsArray, JsFunction, JsKey, JsObject, JsString, Local, dense, ready};
use crate::accessor;
use crate::array_buffer::{self as ab, Fail};
use crate::elements::{self, Storage};
use crate::frame::{HOLE, NULL};
use crate::function_info::FunctionInfo;
use crate::ic::private;
use crate::object::{self, attr, elems, obj};
use crate::runtime::Atom;
use crate::{call, key, kinds, props, shape, string, symbol};

/// The sizes of a heap in bytes ([`Cx::heap_sizes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeapSizes {
    pub committed: usize,
    /// The part of `committed` in large objects.
    pub large: usize,
    pub used: usize,
    pub external: usize,
    pub limit: usize,
}

/// The index of the place of the string `key` in the table `memo` ([`Cx::memo_put`]).
#[inline]
fn memo_place(memo: u64, key: u64) -> Option<u64> {
    let places = object::array_len(memo) / 2;
    (places.is_power_of_two() && kinds::is_string(key))
        .then(|| 2 * u64::from(string::hash(key) & (places - 1)))
}

/// The FunctionInfos of [`Cx::new_builtin_constructor`] (`Runtime::host_classes`) or of
/// [`Cx::new_host_function`] (`Runtime::host_functions`): one per behaviour, name and length, boxed so
/// function cells can point at them; never freed while the isolate lives. The host has a few of them, so
/// a list is enough.
#[derive(Default)]
#[allow(clippy::vec_box)] // The address of an info must stay when the list grows.
pub(crate) struct HostClasses(RefCell<Vec<Box<FunctionInfo>>>);

impl HostClasses {
    /// The FunctionInfo of the host constructor `behaviour` with `name` and `length`, made on first use.
    fn info(&self, behaviour: HostFn, name: &str, length: u32) -> *const FunctionInfo {
        let mut all = self.0.borrow_mut();
        let same = |fi: &FunctionInfo| {
            fi.host.is_some_and(|f| core::ptr::fn_addr_eq(f, behaviour))
                && fi.name == name
                && fi.length == length
        };
        let i = all.iter().position(|fi| same(fi)).unwrap_or_else(|| {
            all.push(Box::new(FunctionInfo::host(behaviour, name, length, true)));
            all.len() - 1
        });
        &raw const *all[i]
    }

    /// The source text of the function of `fi` if [`Cx::new_builtin_constructor`] made it: the one of a
    /// class, so code that tests the text for `class` takes it for one.
    pub(super) fn text(&self, fi: &FunctionInfo) -> Option<String> {
        let is_class = self.0.borrow().iter().any(|c| core::ptr::eq(&**c, fi));
        is_class.then(|| format!("class {} {{ [native code] }}", fi.name))
    }
}

impl<'s> Cx<'s> {
    /// The own properties of `o`, if they are all string keys of data properties: `Some(n)`, and
    /// `out[..n]` holds each key with its value, in the order of `[[OwnPropertyKeys]]`. So
    /// `[[OwnPropertyKeys]]` and a `[[Get]]` of each key give the same and run no code. Attributes
    /// do not count: a key that is not enumerable is in the list. A private name is no property.
    /// `None` says nothing: the caller takes the steps. Not a GC point.
    ///
    /// | Guard | Why |
    /// |---|---|
    /// | kind OBJECT | no exotic own property and no trap (a proxy, an Array, a String wrapper, a function) |
    /// | no elements cell | no array-index key: a fast shape never holds one, so the keys of the shape are all keys, in order |
    /// | a fast shape | its descriptors are the keys in property order |
    /// | no symbol, no accessor, no HOLE | a symbol has its own place in the order; a getter, and a lazy global (HOLE), run code |
    /// | at most `out.len()` keys | |
    ///
    /// A human fast path (`Cx::set_human_fast_paths`): `None` when they are off.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let o = cx.new_object();
    ///     cx.set(o, "b", Local::int32(1), true)?;
    ///     cx.set(o, "a", Local::int32(2), true)?;
    ///     let mut out = [(cx.key("x"), Local::undefined()); 4];
    ///     assert_eq!(cx.own_data_fields(o, &mut out), Some(2));
    ///     assert_eq!(out[0].1.as_int32(), Some(1));
    ///     assert!(out[1].0.is_same_bits(&cx.key("a")));
    ///     cx.set(o, "0", Local::int32(3), true)?;
    ///     assert_eq!(cx.own_data_fields(o, &mut out), None);
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn own_data_fields(
        &self,
        o: impl Into<Local<'s, JsObject>>,
        out: &mut [(Local<'s, JsKey>, Local<'s>)],
    ) -> Option<usize> {
        let o = o.into().bits();
        if kinds::cell_kind(o) != kinds::OBJECT.get()
            || object::has_elements_cell(o)
            || !call::human_fast_paths(self.rt())
        {
            return None;
        }
        let s = shape::shape_of(o);
        if shape::is_dictionary(s) {
            return None;
        }
        let mut n = 0;
        for i in 0..shape::count(s) {
            let k = shape::key_at(s, i);
            if symbol::is_private_key(k) {
                continue;
            }
            let d = shape::details_at(s, i);
            if !kinds::is_string(k) || d.attrs() & attr::ACCESSOR != 0 {
                return None;
            }
            let v = props::field_get(o, s, usize::from(d.field()));
            if v == HOLE {
                return None;
            }
            *out.get_mut(n)? = (Self::local(k), Self::local(v));
            n += 1;
        }
        Some(n)
    }

    /// [`Cx::own_data_fields`] without the keys that are not enumerable: what `Object.entries(o)` lists,
    /// with no code run. The room of `out` counts for all keys. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local, PropertyDescriptor};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let o = cx.new_object();
    ///     for (key, n) in [("a", 1.0), ("b", 2.0), ("c", 3.0)] {
    ///         let d = PropertyDescriptor::data(Local::number(n), true, key != "b", true);
    ///         cx.define_property_or_throw(o, key, d)?;
    ///     }
    ///     let mut out = [(cx.key("x"), Local::undefined()); 3];
    ///     assert_eq!(cx.own_enumerable_fields(o, &mut out), Some(2));
    ///     assert!(out[1].0.is_same_bits(&cx.key("c")) && out[1].1.as_int32() == Some(3));
    ///     assert_eq!(cx.own_enumerable_fields(o, &mut out[..2]), None);
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn own_enumerable_fields(
        &self,
        o: impl Into<Local<'s, JsObject>>,
        out: &mut [(Local<'s, JsKey>, Local<'s>)],
    ) -> Option<usize> {
        let o = o.into();
        let all = self.own_data_fields(o, out)?;
        // A fast shape, and its keys but the private names are those of `out`, in order.
        let s = shape::shape_of(o.bits());
        let (mut from, mut n) = (0, 0);
        for i in 0..shape::count(s) {
            if symbol::is_private_key(shape::key_at(s, i)) {
                continue;
            }
            if shape::details_at(s, i).attrs() & attr::ENUMERABLE != 0 {
                out[n] = out[from];
                n += 1;
            }
            from += 1;
        }
        debug_assert_eq!(from, all);
        Some(n)
    }

    /// True if the own keys of the Array `a` are its indices and `length`, or those of the TypedArray `a` its
    /// indices, so a walk over its names has nothing to do. False says nothing, and for any other Value. Not a
    /// GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (a, o) = (cx.create_array_from_list(&[Local::int32(1)])?, cx.new_object());
    ///     assert!(cx.has_no_names(a) && !cx.has_no_names(o));
    ///     cx.create_data_property(a, "name", Local::int32(1))?;
    ///     assert!(!cx.has_no_names(a));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn has_no_names(&self, a: impl Into<Local<'s>>) -> bool {
        let a = a.into().bits();
        if !kinds::is_array(a) && !kinds::is_view(a) {
            return false;
        }
        let s = shape::shape_of(a);
        !shape::is_dictionary(s)
            && (0..shape::count(s)).all(|i| symbol::is_private_key(shape::key_at(s, i)))
    }

    /// Copies the elements of the Array `a` from index `from` on to `out`, up to the first index
    /// that is no own element (a hole, the end of the Array), and gives their count: a `[[Get]]` of
    /// each of those indices gives the same and runs no code. 0 for any other Value, and for an
    /// Array of doubles or with a dictionary of elements. Not a GC point.
    ///
    /// A human fast path (`Cx::set_human_fast_paths`): 0 when they are off.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let a = cx.create_array_from_list(&[Local::int32(1), Local::int32(2)])?;
    ///     cx.set(a, "3", Local::int32(4), true)?;
    ///     let mut out = [Local::undefined(); 8];
    ///     assert_eq!(cx.dense_items(a, 0, &mut out), 2);
    ///     assert_eq!(out[1].as_int32(), Some(2));
    ///     assert_eq!(cx.dense_items(a, 3, &mut out), 1);
    ///     assert_eq!(cx.dense_items(a, 4, &mut out), 0);
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn dense_items(&self, a: impl Into<Local<'s>>, from: u64, out: &mut [Local<'s>]) -> usize {
        let a = a.into().bits();
        if !kinds::is_array(a)
            || !object::has_elements_cell(a)
            || !call::human_fast_paths(self.rt())
            || elements::storage(elements::kind_of(a)) != Some(Storage::Values)
        {
            return 0;
        }
        let cell = object::cell(object::rd(object::cell(a), obj::ELEMENTS));
        let end = object::array_len(a).min(object::rd_i32(cell, elems::CAPACITY) as u32) as usize;
        let from = usize::try_from(from).unwrap_or(usize::MAX);
        let count = end.saturating_sub(from).min(out.len());
        if count == 0 {
            return 0;
        }
        // SAFETY: the cell is live (crate invariant), and `from + count` is at most `end`, which is
        // at most its capacity: these are Value slots of the cell.
        let words = unsafe { cell.slots(elems::DATA + 8 * from, count) };
        let mut n = 0;
        for (slot, word) in out.iter_mut().zip(words) {
            if word.bits() == HOLE {
                break;
            }
            *slot = Self::local(word.bits());
            n += 1;
        }
        n
    }

    /// A new string with one code unit for each of `bytes`: their Latin-1 text. A RangeError past the
    /// string length limit.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let s = cx.new_string_latin1(b"caf\xe9")?;
    ///     let same = cx.new_string("caf\u{e9}")?;
    ///     assert!(cx.is_strictly_equal(s, same));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn new_string_latin1(&mut self, bytes: &[u8]) -> JsResult<Local<'s, JsString>> {
        if bytes.len() > string::MAX_STRING_LENGTH {
            return Err(self.throw_range_error("Invalid string length"));
        }
        Ok(Self::local(string::new_string_latin1(self.rt(), bytes)))
    }

    /// The bytes of memory that the heap has from the system, and the bytes outside of it that its cells
    /// keep alive (the ArrayBuffers): `process.memoryUsage()`. The heap does not count its live bytes
    /// between two collections, so there is no third number.
    pub fn heap_bytes(&mut self) -> (usize, usize) {
        let heap = &self.rt().heap;
        (heap.stats().committed_bytes, heap.external_bytes())
    }

    /// The sizes of the heap in bytes: what it has from the system (and the part of it in large objects), an upper
    /// bound of what its cells use, the memory outside of it that they keep alive, and its limit
    /// (`v8.getHeapStatistics()`).
    pub fn heap_sizes(&mut self) -> HeapSizes {
        let heap = &self.rt().heap;
        let (committed, small) = heap.committed_and_small_bytes();
        HeapSizes {
            committed,
            large: committed.saturating_sub(small),
            used: heap.used_bytes(),
            external: heap.external_bytes(),
            limit: heap.most_bytes(),
        }
    }

    /// Appends `count` bytes of `buffer` (an ArrayBuffer or a SharedArrayBuffer) from byte `from`
    /// on to `out`: GetValueFromBuffer (sec-getvaluefrombuffer) of each byte with order unordered,
    /// in one copy. A TypeError if `buffer` is not a buffer or is detached; a RangeError if the
    /// range is past its byte length. An error appends nothing. A `count` of 0 is no read, so no
    /// error, for a detached buffer too.
    pub fn read_buffer_bytes(
        &mut self,
        buffer: impl Into<Local<'s>>,
        from: u64,
        count: u64,
        out: &mut Vec<u8>,
    ) -> JsResult<()> {
        let r = ab::read_bytes(self.rt(), buffer.into().bits(), from, count, out);
        self.bytes_result(r)
    }

    /// Writes `bytes` to `buffer` (an ArrayBuffer or a SharedArrayBuffer) from byte `to` on:
    /// SetValueInBuffer (sec-setvalueinbuffer) of each byte with order unordered, in one copy. The
    /// errors of [`Cx::read_buffer_bytes`]; an error writes nothing.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let proto = cx.new_object();
    ///     let b = cx.allocate_array_buffer(proto, 8, None)?;
    ///     cx.write_buffer_bytes(b, 2, &[1, 2, 3])?;
    ///     let mut out = vec![9];
    ///     cx.read_buffer_bytes(b, 1, 5, &mut out)?;
    ///     assert_eq!(out, [9, 0, 1, 2, 3, 0]);
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn write_buffer_bytes(
        &mut self,
        buffer: impl Into<Local<'s>>,
        to: u64,
        bytes: &[u8],
    ) -> JsResult<()> {
        let r = ab::write_bytes(self.rt(), buffer.into().bits(), to, bytes);
        self.bytes_result(r)
    }

    /// Gives `f` the `count` bytes of the ArrayBuffer `buffer` from byte `to` on, to write into: a
    /// read of the system puts the bytes of a file in their place, with no copy. `f` has no `Cx`, so
    /// no JS and no collection runs in it. The errors of [`Cx::read_buffer_bytes`], and a TypeError
    /// for a SharedArrayBuffer (another thread may use its bytes): then `f` does not run. A `count`
    /// of 0 gives `f` no bytes and looks at no buffer.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let proto = cx.new_object();
    ///     let b = cx.allocate_array_buffer(proto, 8, None)?;
    ///     let n = cx.fill_buffer_bytes(b, 2, 3, |bytes| {
    ///         bytes.copy_from_slice(&[1, 2, 3]);
    ///         bytes.len()
    ///     })?;
    ///     let mut out = Vec::new();
    ///     cx.read_buffer_bytes(b, 0, 8, &mut out)?;
    ///     assert_eq!((n, &out[..]), (3, &[0, 0, 1, 2, 3, 0, 0, 0][..]));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn fill_buffer_bytes<R>(
        &mut self,
        buffer: impl Into<Local<'s>>,
        to: u64,
        count: u64,
        f: impl FnOnce(&mut [u8]) -> R,
    ) -> JsResult<R> {
        let r = ab::fill_bytes(self.rt(), buffer.into().bits(), to, count, f);
        self.bytes_result(r)
    }

    /// A new private name (sec-newprivatename) with the description `description`: a key that no JS
    /// code can write or list. GC point.
    pub fn new_private_name(&mut self, description: &str) -> Local<'s, JsKey> {
        let description = self.key(description);
        Self::local(symbol::new_private(self.rt(), description.bits()))
    }

    /// The private name of the one private element of the plain object `o`, or `None` when it has
    /// none, or more than one. The host's JS makes an instance of its class for this, once.
    /// (A program that finds the instance can make it a key of a Map: the identity hash that it gets
    /// then is no private element.) Not a GC point.
    pub fn private_name(&self, o: impl Into<Local<'s, JsObject>>) -> Option<Local<'s, JsKey>> {
        let o = o.into().bits();
        let s = shape::shape_of(o);
        if kinds::cell_kind(o) != kinds::OBJECT.get() || shape::is_dictionary(s) {
            return None;
        }
        let hash = symbol::identity_hash_key(self.rt());
        let mut names = (0..shape::count(s))
            .map(|i| shape::key_at(s, i))
            .filter(|&k| symbol::is_private_key(k) && k != hash);
        let name = names.next()?;
        names.next().is_none().then(|| Self::local(name))
    }

    /// False if `o` has no private element: then `#x in o` is false for each class, and the caller
    /// needs no brand check. True if it has one, and for an object with a dictionary of properties.
    /// (The identity hash of a key of a Map is not one, but it is kept in the same way.) Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local, ObjectClass};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let o = cx.new_object();
    ///     cx.create_data_property(o, "a", Local::number(1.0))?;
    ///     let name = cx.new_private_name("#x");
    ///     let branded = cx.new_private_object(o, name, Local::undefined());
    ///     // (a key of a Map gets an identity hash)
    ///     let map = cx.new_collection(Local::null(), ObjectClass::Map);
    ///     cx.collection_set(map, ObjectClass::Map, o, o)?;
    ///     assert!(!cx.may_have_private(o) && cx.may_have_private(branded));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn may_have_private(&self, o: impl Into<Local<'s, JsObject>>) -> bool {
        let s = shape::shape_of(o.into().bits());
        let hash = symbol::identity_hash_key(self.rt());
        let private = |k: u64| symbol::is_private_key(k) && k != hash;
        shape::is_dictionary(s) || (0..shape::count(s)).any(|i| private(shape::key_at(s, i)))
    }

    /// `o.#x` for the private name `name` of a field: the value, or `None` when `o` (any value) has
    /// no such field; PrivateGet (sec-privateget) throws a TypeError there. No JS runs: a proxy has
    /// its own private elements. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (name, proto) = (cx.new_private_name("#x"), cx.new_object());
    ///     assert!(cx.private_get(proto, name).is_none());
    ///     let o = cx.new_private_object(proto, name, Local::int32(1));
    ///     assert_eq!(cx.private_get(o, name).and_then(|v| v.as_int32()), Some(1));
    ///     assert!(cx.private_name(o).is_some_and(|n| n.is_same_bits(&name)));
    ///     assert!(cx.private_get(Local::int32(1), name).is_none());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn private_get(
        &self,
        o: impl Into<Local<'s>>,
        name: Local<'s, JsKey>,
    ) -> Option<Local<'s>> {
        let (rt, o, k) = (self.rt(), o.into().bits(), name.bits());
        if !kinds::is_object(o) || !symbol::is_private_key(k) {
            return None;
        }
        if let Some(v) = private::load(rt, o, k) {
            return Some(Self::local(v));
        }
        let (v, _) = props::own_get(o, k)?;
        private::fill_load(rt, o, k, private::Access::Load);
        Some(Self::local(v))
    }

    /// A new object with the prototype `proto` and the private field `name` with the value `v`: what
    /// `new C` gives for `class C { #x; constructor(v) { this.#x = v; } }`. GC point.
    pub fn new_private_object(
        &mut self,
        proto: impl Into<Local<'s, JsObject>>,
        name: Local<'s, JsKey>,
        v: impl Into<Local<'s>>,
    ) -> Local<'s, JsObject> {
        let (rt, proto, k, v) = (self.rt(), proto.into().bits(), name.bits(), v.into().bits());
        assert!(symbol::is_private_key(k), "not a private name");
        // GC points from here on: `proto`, `o`, `k` and `v` live in Rust locals (CSS).
        let o = object::new_object_with_capacity(rt, proto, 1);
        if !private::define(rt, o, k, v) {
            let from = shape::shape_of(o);
            props::own_add(rt, o, k, v, attr::WRITABLE);
            private::fill_define(rt, o, k, from);
        }
        Self::local(o)
    }

    /// [`Cx::new_private_object`] with the prototype and the private name of `like`, an object of
    /// that function that has no other property; `None` for any other object. GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (name, proto) = (cx.new_private_name("#x"), cx.new_object());
    ///     let like = cx.new_private_object(proto, name, Local::null());
    ///     let o = cx.new_object_like(like, Local::int32(1)).unwrap();
    ///     assert_eq!(cx.private_get(o, name).and_then(|v| v.as_int32()), Some(1));
    ///     assert!(cx.get_prototype_of(o)?.is_same_bits(&proto));
    ///     assert!(cx.new_object_like(proto, Local::null()).is_none());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn new_object_like(
        &mut self,
        like: impl Into<Local<'s, JsObject>>,
        v: impl Into<Local<'s>>,
    ) -> Option<Local<'s, JsObject>> {
        let (rt, like, v) = (self.rt(), like.into().bits(), v.into().bits());
        let s = shape::shape_of(like);
        if kinds::cell_kind(like) != kinds::OBJECT.get()
            || shape::is_dictionary(s)
            || shape::flags(s) & shape::flag::UNIQUE != 0
            || shape::count(s) != 1
            || shape::capacity(s) == 0
            || !shape::is_extensible(s)
            || !symbol::is_private_key(shape::key_at(s, 0))
        {
            return None;
        }
        // GC point: `s` and `v` live in Rust locals (CSS).
        let o = object::alloc_from_shape(rt, kinds::OBJECT, s)
            .to_value()
            .to_bits();
        props::field_init(rt, o, s, 0, v);
        Some(Self::local(o))
    }

    /// CreateArrayFromList (sec-createarrayfromlist) for an Array that holds the state of an object of
    /// the host: any Value fits in each element later, so [`Cx::set_dense_item`] takes it. GC point.
    pub fn new_record(&mut self, items: &[Local<'s>]) -> Local<'s, JsArray> {
        let words = items.iter().map(|v| v.bits());
        let kind = elements::kind::PACKED_ELEMENTS;
        // GC points: the items live in the caller's frame (CSS).
        Self::local(dense::new_array_of(
            self.rt(),
            kind,
            items.len() as u32,
            words,
        ))
    }

    /// Writes `v` to the element `i` of the Array `a` when the element is there and any Value fits: a
    /// `[[DefineOwnProperty]]` or a `[[Set]]` does the same then, and runs no code. False, and nothing
    /// changed, for another index, Array or object. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let a = cx.new_record(&[Local::int32(1), Local::null()]);
    ///     assert!(cx.set_dense_item(a, 1, a) && !cx.set_dense_item(a, 2, a));
    ///     assert!(cx.get_index(a, 1)?.is_same_bits(&a));
    ///     assert_eq!(cx.array_length(a), Some(2));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn set_dense_item(
        &mut self,
        a: impl Into<Local<'s>>,
        i: u64,
        v: impl Into<Local<'s>>,
    ) -> bool {
        let (rt, a, v) = (self.rt(), a.into().bits(), v.into().bits());
        if !kinds::is_array(a)
            || !object::has_elements_cell(a)
            || !call::human_fast_paths(rt)
            || elements::kind_of(a) != elements::kind::PACKED_ELEMENTS
            || !shape::is_extensible(shape::shape_of(a))
            || shape::is_prototype_object(a)
        {
            return false;
        }
        let cell = object::cell(object::rd(object::cell(a), obj::ELEMENTS));
        let end = object::array_len(a).min(object::rd_i32(cell, elems::CAPACITY) as u32);
        if i >= u64::from(end) {
            return false;
        }
        let at = elems::DATA + 8 * i as usize;
        if object::rd(cell, at) == HOLE {
            return false;
        }
        object::wr(&rt.heap, cell, at, v);
        true
    }

    /// A new constructor whose `[[Call]]` and `[[Construct]]` run `behaviour`, with `data` as
    /// [`Cx::new_builtin_closure`] and the properties `length`, `name` and `prototype` of a class
    /// (`prototype` is the object `proto`, with no attribute). `behaviour` gets new.target, which is
    /// undefined for a call, and makes the object itself. Its source text is `class name { [native
    /// code] }`. GC point.
    ///
    /// ```
    /// # use ep9_vm::{Args, Cx, Isolate, IsolateConfig, JsResult, Local};
    /// fn make<'s>(
    ///     cx: &mut Cx<'s>,
    ///     _this: Local<'s>,
    ///     args: Args<'s>,
    ///     new_target: Local<'s>,
    /// ) -> JsResult<Local<'s>> {
    ///     assert!(new_target.is_same_bits(&args.callee()));
    ///     let proto = cx.closure_data(args.callee());
    ///     Ok(cx.new_object_with_proto(proto).into())
    /// }
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let proto = cx.new_object();
    ///     let c = cx.new_builtin_constructor(make, "C", 0, proto, proto);
    ///     let o = cx.construct(c, &[], c)?;
    ///     assert!(cx.get_prototype_of(o)?.is_same_bits(&proto));
    ///     assert!(cx.get(c, "prototype")?.is_same_bits(&proto));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn new_builtin_constructor(
        &mut self,
        behaviour: HostFn,
        name: &str,
        length: u32,
        data: impl Into<Local<'s>>,
        proto: impl Into<Local<'s, JsObject>>,
    ) -> Local<'s, JsFunction> {
        let (rt, data, proto) = (self.rt(), data.into().bits(), proto.into().bits());
        let info = rt.host_classes.info(behaviour, name, length);
        // GC points: `data`, `proto` and `f` live in Rust locals (CSS).
        let f = object::new_function(rt, info, data);
        props::own_add(rt, f, rt.atom(Atom::Prototype), proto, 0);
        Self::local(f)
    }

    /// A new function whose `[[Call]]` and `[[Construct]]` run `behaviour`, with `data` as
    /// [`Cx::new_builtin_closure`]. As a function expression without a name it has `length` 0, the
    /// name `""` ([`Cx::set_function_name`] gives another) and an own `prototype`, an object that is
    /// made at its first use. `behaviour` gets new.target, which is undefined for a call, and makes the
    /// object itself. GC point.
    ///
    /// ```
    /// # use ep9_vm::{Args, Cx, IntrinsicId, Isolate, IsolateConfig, JsResult, Local};
    /// fn make<'s>(
    ///     cx: &mut Cx<'s>,
    ///     _this: Local<'s>,
    ///     args: Args<'s>,
    ///     new_target: Local<'s>,
    /// ) -> JsResult<Local<'s>> {
    ///     match new_target.as_object() {
    ///         Some(t) => {
    ///             let o = cx.ordinary_create_from_constructor(t, IntrinsicId::ObjectPrototype)?;
    ///             Ok(o.into())
    ///         }
    ///         None => Ok(cx.closure_data(args.callee())),
    ///     }
    /// }
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let f = cx.new_host_function(make, Local::int32(7));
    ///     assert_eq!(cx.call(f, Local::undefined(), &[])?.as_int32(), Some(7));
    ///     let o = cx.construct(f, &[], f)?;
    ///     let proto = cx.get(f, "prototype")?;
    ///     assert!(cx.get_prototype_of(o)?.is_same_bits(&proto));
    ///     assert!(cx.get(o, "constructor")?.is_same_bits(&f));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn new_host_function(
        &mut self,
        behaviour: HostFn,
        data: impl Into<Local<'s>>,
    ) -> Local<'s, JsFunction> {
        let (rt, data) = (self.rt(), data.into().bits());
        let info = rt.host_functions.info(behaviour, "", 0);
        // GC point: `data` lives in a Rust local (CSS).
        Self::local(object::new_function(rt, info, data))
    }

    /// Zeroes the free part of the native stack below the caller, as far as the frames of a call of the
    /// host go (`ep9_platform::stack_clear`). The GC reads that stack conservatively, so a word that an
    /// ended call left in a hole of a later frame keeps its cell alive. A host that is done with a large
    /// value calls this before the next call into JS. About 520 instructions on aarch64 and 910 on
    /// x86-64. Not a GC point.
    // In line: a frame of its own would hide the words right below the caller.
    #[inline(always)]
    pub fn clear_dead_stack(&self) {
        // SAFETY: `native_limit` lies above the low end of the stack of this thread (`isolate.rs`
        // `native_margin`), and the isolate stays on its thread.
        unsafe { ep9_platform::clear_dead_stack(self.cx.native_limit) };
    }

    /// `v` as a property key when it is one already: a string that is interned, or a symbol (also a
    /// private name). `None` for any other Value. Not a GC point.
    pub fn as_key(&self, v: Local<'s>) -> Option<Local<'s, JsKey>> {
        let v = v.bits();
        let is_key = kinds::is_symbol(v) || kinds::is_string(v) && string::is_atom(v);
        is_key.then(|| Self::local(v))
    }

    /// The first index i of `from`, `from` + 2, … of the Array `a` whose element is `key`:
    /// `Some(None)` when no such element is. `None` when an element before it is no interned string (it
    /// can have the text of `key`), or `a` is long or not dense: the caller compares the texts. Not a
    /// GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (a, b, c) = (cx.key("a"), cx.key("b"), cx.key("c"));
    ///     let list = cx.new_record(&[a.value(), c.value(), b.value(), Local::null()]);
    ///     assert_eq!(cx.find_key(list, 0, b), Some(Some(2)));
    ///     assert_eq!(cx.find_key(list, 0, c), Some(None));
    ///     assert_eq!(cx.find_key(list, 1, b), None);
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn find_key(
        &self,
        a: impl Into<Local<'s>>,
        from: u64,
        key: Local<'s, JsKey>,
    ) -> Option<Option<u64>> {
        /// A longer Array has a walk with an interrupt poll in the caller.
        const LONG: u32 = 256;
        let (a, key) = (a.into().bits(), key.bits());
        if !kinds::is_array(a)
            || !call::human_fast_paths(self.rt())
            || elements::kind_of(a) != elements::kind::PACKED_ELEMENTS
        {
            return None;
        }
        let end = object::array_len(a);
        if end > LONG {
            return None;
        }
        if from >= u64::from(end) {
            return Some(None);
        }
        // Packed and not empty, so it has a cell with `end` elements at least.
        let cell = object::cell(object::rd(object::cell(a), obj::ELEMENTS));
        for i in (from as usize..end as usize).step_by(2) {
            let v = object::rd(cell, elems::DATA + 8 * i);
            if v == key {
                return Some(Some(i as u64));
            }
            if !kinds::is_string(v) || !string::is_atom(v) {
                return None;
            }
        }
        Some(None)
    }

    /// What [`Cx::memo_put`] put in the table `memo` for `key`, if it is still there. Not a GC point.
    pub fn memo_get(&self, memo: Local<'s, JsArray>, key: Local<'s, JsKey>) -> Option<Local<'s>> {
        let (memo, key) = (memo.bits(), key.bits());
        // A table with a hole or of doubles only is none of `memo_put`: it has no places.
        if elements::kind_of(memo) != elements::kind::PACKED_ELEMENTS {
            return None;
        }
        let at = memo_place(memo, key)? as usize;
        // Packed, and `at + 1` is below its length: the cell has both elements.
        let cell = object::cell(object::rd(object::cell(memo), obj::ELEMENTS));
        (object::rd(cell, elems::DATA + 8 * at) == key)
            .then(|| Self::local(object::rd(cell, elems::DATA + 8 * at + 8)))
    }

    /// Puts `v` for `key` (an interned string) in the table `memo`: an Array of [`Cx::new_record`] with
    /// 2 elements for each of its places, and a power of 2 of these. A key has one place, by its hash,
    /// and takes it from the one before it. The table keeps the key and `v` alive. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let memo = cx.new_record(&[Local::undefined(); 2]);
    ///     let (a, b) = (cx.key("a"), cx.key("b"));
    ///     cx.memo_put(memo, a, Local::int32(1));
    ///     assert_eq!(cx.memo_get(memo, a).and_then(|v| v.as_int32()), Some(1));
    ///     assert!(cx.memo_get(memo, b).is_none());
    ///     cx.memo_put(memo, b, Local::int32(2));
    ///     assert!(cx.memo_get(memo, a).is_none());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn memo_put(
        &mut self,
        memo: Local<'s, JsArray>,
        key: Local<'s, JsKey>,
        v: impl Into<Local<'s>>,
    ) {
        if let Some(at) = memo_place(memo.bits(), key.bits())
            && self.set_dense_item(memo, at + 1, v)
        {
            self.set_dense_item(memo, at, key.value());
        }
    }

    /// Whether a `[[Get]]` of `key` (a string that is no array index, or a symbol) from `o` gives
    /// undefined and runs no code: `o` and each object of its prototype chain is a plain object, or
    /// (for a symbol key only) the wrapper of a primitive, as %String.prototype% is, and none has the
    /// key. False says nothing. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{IntrinsicId, Isolate, IsolateConfig, Local, WellKnownSymbol};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let p = cx.intrinsic(IntrinsicId::StringPrototype);
    ///     let sym = cx.well_known_symbol(WellKnownSymbol::ASYNC_ITERATOR);
    ///     assert!(cx.reads_undefined(p, sym.into()));
    ///     assert!(!cx.reads_undefined(p, cx.well_known_symbol(WellKnownSymbol::ITERATOR).into()));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn reads_undefined(
        &self,
        o: impl Into<Local<'s, JsObject>>,
        key: Local<'s, JsKey>,
    ) -> bool {
        let (rt, mut o, key) = (self.rt(), o.into().bits(), key.bits());
        let how = key::probe(key);
        // A String wrapper has a `length` that is in no shape.
        let symbol = kinds::is_symbol(key);
        while o != NULL {
            let kind = kinds::cell_kind(o);
            let plain =
                kind == kinds::OBJECT.get() || symbol && kind == kinds::PRIMITIVE_WRAPPER.get();
            if !plain || props::own_get_with(rt, o, key, how).is_some() {
                return false;
            }
            o = object::proto_of(o);
        }
        true
    }

    /// `v instanceof class` (§13.10.2), if it runs no code: `class` is a function whose own `prototype` is an
    /// object and whose `Symbol.hasInstance` is that of `Function.prototype`, and there is no proxy and no long
    /// chain above `v`. `None` says nothing: the caller takes the steps. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let proto = cx.new_object();
    ///     let class = cx.new_builtin_constructor(|_, this, _, _| Ok(this), "C", 0, proto, proto);
    ///     let (one, other) = (cx.new_object_with_proto(proto), cx.new_object());
    ///     assert_eq!(cx.known_instance(one, class), Some(true));
    ///     assert_eq!(cx.known_instance(other, class), Some(false));
    ///     assert_eq!(cx.known_instance(Local::null(), class), Some(false));
    ///     assert_eq!(cx.known_instance(one, other), None);
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline]
    pub fn known_instance(
        &self,
        v: impl Into<Local<'s>>,
        class: impl Into<Local<'s>>,
    ) -> Option<bool> {
        let class = class.into().bits();
        if !kinds::is_function(class) || !call::human_fast_paths(self.rt()) {
            return None;
        }
        crate::instance_ic::known(self.rt(), v.into().bits(), class)
    }

    /// Whether `o` (no proxy) has the own property `key` with the function `f` as its value, or as
    /// its getter. Runs no code. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{IntrinsicId, Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let p = cx.intrinsic(IntrinsicId::ArrayPrototype);
    ///     let (values, keys) = (cx.key("values"), cx.key("keys"));
    ///     let f = cx.get(p, values)?;
    ///     assert!(cx.own_is(p, values, f) && !cx.own_is(p, keys, f));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn own_is(
        &self,
        o: impl Into<Local<'s, JsObject>>,
        key: Local<'s, JsKey>,
        f: impl Into<Local<'s>>,
    ) -> bool {
        let (o, key, f) = (o.into().bits(), key.bits(), f.into().bits());
        match props::own_get_with(self.rt(), o, key, key::probe(key)) {
            Some((pair, attrs)) if attrs & attr::ACCESSOR != 0 => accessor::getter(pair) == f,
            Some((v, _)) => v == f,
            None => false,
        }
    }

    /// [`Cx::own_is`] for one kind of property: with `getter`, `o` has the accessor `key` with the getter
    /// `f`; else the data property `key` with the value `f`. A fast path that stands for a read asks this
    /// one: a read of an accessor calls `f`, and a read of a data property gives it. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{IntrinsicId, Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let p = cx.intrinsic(IntrinsicId::ArrayPrototype);
    ///     let values = cx.key("values");
    ///     let f = cx.get(p, values)?;
    ///     assert!(cx.own_is_as(p, values, f, false) && !cx.own_is_as(p, values, f, true));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn own_is_as(
        &self,
        o: impl Into<Local<'s, JsObject>>,
        key: Local<'s, JsKey>,
        f: impl Into<Local<'s>>,
        getter: bool,
    ) -> bool {
        let (o, key, f) = (o.into().bits(), key.bits(), f.into().bits());
        match props::own_get_with(self.rt(), o, key, key::probe(key)) {
            Some((pair, attrs)) if attrs & attr::ACCESSOR != 0 => {
                getter && accessor::getter(pair) == f
            }
            Some((v, _)) => !getter && v == f,
            None => false,
        }
    }

    /// How often an object that is a prototype was changed so far: a property that it got, lost or that was
    /// defined again (a new getter too), another prototype, a freeze. A write of a value does not count. Between
    /// two equal answers no such change happened, so what a host function saw on a prototype chain is still true,
    /// and one compare is the whole check. `None`, which is equal to no answer: too many changes to count, or the
    /// human fast paths are off ([`Cx::set_human_fast_paths`]). Runs no code. Not a GC point.
    ///
    /// An object is a prototype from the first object below it on. The prototype of a primitive value can have none
    /// (`String.prototype`): make one ([`Cx::new_object_with_proto`]) before the first answer that is kept.
    ///
    /// ```
    /// # use ep9_vm::{IntrinsicId, Isolate, IsolateConfig, Local, PropertyDescriptor};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (p, o) = (cx.intrinsic(IntrinsicId::ObjectPrototype), cx.new_object());
    ///     let seen = cx.prototype_changes();
    ///     cx.set(o, "x", Local::int32(1), true)?;
    ///     assert!(seen.is_some() && cx.prototype_changes() == seen);
    ///     cx.set(p, "x", Local::int32(1), true)?;
    ///     let now = cx.prototype_changes();
    ///     assert!(now != seen);
    ///     cx.set(p, "x", Local::int32(2), true)?;
    ///     assert!(cx.prototype_changes() == now);
    ///     cx.define_property_or_throw(p, "x", PropertyDescriptor::data(o.into(), false, false, true))?;
    ///     assert!(cx.prototype_changes() != now);
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline]
    pub fn prototype_changes(&self) -> Option<u32> {
        let n = self.rt().shapes.proto_epoch.get();
        (n != shape::EPOCH_SATURATED && call::human_fast_paths(self.rt())).then_some(n)
    }

    /// Whether each read of `length`, `byteLength`, `byteOffset` and `buffer` of each of the TypedArrays `all` runs the
    /// getter of the engine: the steps of a host function that has such reads can take the values of the view itself.
    /// One of `all` can also be the prototype object of a TypedArray. False with any other value. The answer is kept
    /// until a prototype changes.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let list = cx.new_array();
    ///     assert!(!cx.have_plain_view_members([list.into()]));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline(always)]
    pub fn have_plain_view_members<const N: usize>(&mut self, all: [Local<'s>; N]) -> bool {
        const { assert!(N > 0) };
        let (all, rt) = (all.map(|o| o.bits()), self.rt());
        // Views of one shape are one question.
        if all.iter().all(|o| kinds::is_view(*o)) {
            let s = shape::shape_of(all[0]);
            if all.iter().all(|o| shape::shape_of(*o) == s) && ready::is_plain_view_shape(rt, s) {
                return true;
            }
        } else if N == 1 {
            return ready::plain_views(rt, all[0]);
        }
        ready::are_plain_views(rt, &all)
    }

    /// IsLooselyEqual (§7.2.15): `a == b`. May run JS (`ToPrimitive` on an object against a primitive)
    /// and throw. GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let one_str = cx.new_string("1")?;
    ///     assert!(cx.is_loosely_equal(Local::int32(1), one_str)?);
    ///     assert!(cx.is_loosely_equal(Local::null(), Local::undefined())?);
    ///     assert!(!cx.is_loosely_equal(Local::number(f64::NAN), Local::number(f64::NAN))?);
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    #[inline]
    pub fn is_loosely_equal(
        &mut self,
        a: impl Into<Local<'s>>,
        b: impl Into<Local<'s>>,
    ) -> JsResult<bool> {
        crate::conv::loose_equals(self.cx, a.into().bits(), b.into().bits())
    }

    /// The pending error of a byte copy (ABI rule R4).
    fn bytes_result<T>(&mut self, r: Result<T, Fail>) -> JsResult<T> {
        r.map_err(|f| match f {
            Fail::Type(m) => self.throw_type_error(m),
            Fail::Range(m) => self.throw_range_error(m),
            Fail::RangeOf(m) => self.throw_range_error(&m),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::UNDEFINED;
    use crate::object::attr;
    use crate::tests::{config, isolate, on_big_stack};
    use crate::{Dispatch, Isolate, PropertyDescriptor};

    /// Runs `f` in a fresh isolate, plain and with a collection before every allocation.
    fn with_cx(f: fn(&mut Cx<'_>, &crate::runtime::Runtime)) {
        for stress in [false, true] {
            on_big_stack(move || {
                let mut iso = isolate(config(Dispatch::DEFAULT, stress));
                {
                    let iso: &mut Isolate = &mut iso;
                    let mut cx = Cx::new(&mut iso.cx);
                    f(&mut cx, &iso.rt);
                }
                iso.collect_garbage();
                iso.verify_heap().unwrap();
            });
        }
    }

    /// "key=value" of each field that `own_data_fields` gives with room for `ROOM` fields.
    fn fields<'s, const ROOM: usize>(
        cx: &mut Cx<'s>,
        o: impl Into<Local<'s, JsObject>>,
    ) -> Option<Vec<String>> {
        let mut out = [(cx.key(""), Local::undefined()); ROOM];
        let n = cx.own_data_fields(o, &mut out)?;
        let text = |cx: &mut Cx<'s>, (k, v): (Local<'s, JsKey>, Local<'s>)| {
            let k = cx.to_rust_string(k.value()).unwrap();
            format!("{k}={}", cx.display(v))
        };
        Some(out[..n].iter().map(|&f| text(cx, f)).collect())
    }

    /// The keys are those of `[[OwnPropertyKeys]]`, in order, with the values; a private name is
    /// not one, a key that is not enumerable is one.
    #[test]
    fn own_data_fields_gives_the_keys_in_order() {
        with_cx(|cx, rt| {
            let o = cx.new_object();
            assert_eq!(fields::<0>(cx, o), Some(vec![]));
            cx.set(o, "b", Local::int32(1), true).unwrap();
            let x = cx.new_string("x").unwrap();
            cx.set(o, "a", x, true).unwrap();
            let hidden = PropertyDescriptor::data(Local::null(), true, false, true);
            cx.define_property_or_throw(o, "h", hidden).unwrap();
            let private = symbol::new_private(rt, UNDEFINED);
            props::own_add(rt, o.bits(), private, crate::conv::num(5.0), attr::DEFAULT);
            // More fields than the object cell has slots for.
            for i in 0..20 {
                cx.set(o, format!("k{i}").as_str(), Local::int32(i), true)
                    .unwrap();
            }
            let got = fields::<23>(cx, o).expect("a plain object");
            assert_eq!(got[..4], ["b=1", "a=x", "h=null", "k0=0"]);
            assert_eq!((got.len(), got[22].as_str()), (23, "k19=19"));
            assert_eq!(fields::<22>(cx, o), None, "one key more than the room");
            let bare = cx.new_object_with_proto(Local::null());
            cx.set(bare, "p", o, true).unwrap();
            assert_eq!(fields::<4>(cx, bare), Some(vec!["p=object".to_string()]));
        });
    }

    /// `{ a: 1 }`
    fn plain<'s>(cx: &mut Cx<'s>) -> Local<'s, JsObject> {
        let o = cx.new_object();
        cx.set(o, "a", Local::int32(1), true).unwrap();
        o
    }

    /// Each guard: the function says nothing for an object whose steps could run code, or whose
    /// keys are not all in its shape.
    #[test]
    fn own_data_fields_declines() {
        with_cx(|cx, _rt| {
            let o = plain(cx);
            assert!(fields::<4>(cx, o).is_some());
            cx.set_human_fast_paths(false);
            assert_eq!(fields::<4>(cx, o), None, "the switch is off");
            cx.set_human_fast_paths(true);
            // An index key.
            cx.set(o, "7", Local::int32(1), true).unwrap();
            assert_eq!(fields::<4>(cx, o), None, "an index key");
            // A symbol key.
            let o = plain(cx);
            let sym = cx.new_symbol(Local::undefined()).unwrap();
            cx.set(o, sym, Local::int32(2), true).unwrap();
            assert_eq!(fields::<4>(cx, o), None, "a symbol key");
            // An accessor.
            let o = plain(cx);
            let get = PropertyDescriptor {
                get: Some(Local::undefined()),
                enumerable: Some(true),
                ..PropertyDescriptor::default()
            };
            cx.define_property_or_throw(o, "g", get).unwrap();
            assert_eq!(fields::<4>(cx, o), None, "an accessor");
            // A dictionary of properties.
            let o = plain(cx);
            for i in 0..2000 {
                cx.set(o, format!("d{i}").as_str(), Local::int32(i), true)
                    .unwrap();
            }
            for i in 0..2000 {
                cx.delete_property_or_throw(o, format!("d{i}").as_str())
                    .unwrap();
            }
            assert!(shape::is_dictionary(shape::shape_of(o.bits())));
            assert_eq!(fields::<4>(cx, o), None, "a dictionary");
            // Other kinds of objects.
            let a = cx.create_array_from_list(&[]).unwrap();
            assert_eq!(fields::<4>(cx, a), None, "an Array");
            let target = plain(cx);
            let handler = cx.new_object();
            let proxy = cx.proxy_create(target, handler).unwrap();
            assert_eq!(fields::<4>(cx, proxy), None, "a proxy");
        });
    }

    /// The run of at most 4 elements that `dense_items` gives.
    fn items<'s>(cx: &Cx<'s>, a: Local<'s>, from: u64) -> Vec<String> {
        let mut out = [Local::undefined(); 4];
        let n = cx.dense_items(a, from, &mut out);
        out[..n].iter().map(|v| cx.display(*v)).collect::<Vec<_>>()
    }

    /// `dense_items` stops at a hole and at the end, and gives nothing for a store that is no run
    /// of Values.
    #[test]
    fn dense_items_gives_a_run() {
        with_cx(|cx, _rt| {
            let x = cx.new_string("x").unwrap();
            let list: [Local<'_>; 5] = [
                x.into(),
                Local::int32(1),
                Local::null(),
                Local::int32(3),
                Local::int32(4),
            ];
            let a = cx.create_array_from_list(&list).unwrap();
            assert_eq!(items(cx, a.into(), 0), ["x", "1", "null", "3"]);
            assert_eq!(items(cx, a.into(), 3), ["3", "4"]);
            assert!(items(cx, a.into(), 5).is_empty());
            assert!(items(cx, a.into(), u64::MAX).is_empty());
            // A hole, and a store with more room than the length.
            cx.set_index(a, 7, Local::int32(7), true).unwrap();
            assert_eq!(items(cx, a.into(), 3), ["3", "4"]);
            assert!(items(cx, a.into(), 5).is_empty());
            assert_eq!(items(cx, a.into(), 7), ["7"]);
            cx.set(a, "length", Local::int32(4), true).unwrap();
            assert_eq!(items(cx, a.into(), 3), ["3"]);
            cx.set_human_fast_paths(false);
            assert!(items(cx, a.into(), 0).is_empty(), "the switch is off");
            cx.set_human_fast_paths(true);
            // An empty Array, a dictionary of elements, other Values.
            let empty = cx.new_array();
            assert!(items(cx, empty.into(), 0).is_empty());
            cx.set_index(empty, 4_000_000_000, Local::int32(1), true)
                .unwrap();
            assert!(items(cx, empty.into(), 4_000_000_000).is_empty());
            let o = cx.new_object();
            cx.set_index(o, 0, Local::int32(1), true).unwrap();
            assert!(items(cx, o.into(), 0).is_empty());
            assert!(items(cx, Local::undefined(), 0).is_empty());
            // A store of doubles holds no Values.
            let d = cx
                .create_array_from_list(&[Local::number(0.5), Local::number(1.5)])
                .unwrap();
            let kind = elements::kind_of(d.bits());
            assert_eq!(elements::storage(kind), Some(Storage::Doubles));
            assert!(items(cx, d.into(), 0).is_empty());
        });
    }

    /// The byte runs on the 4 kinds of buffers: what `get_value_from_buffer` reads, the ranges, a
    /// detached buffer, and no change on an error.
    #[test]
    fn the_byte_runs_of_a_buffer() {
        with_cx(|cx, rt| {
            let p = cx.new_object();
            let buffers = [
                cx.allocate_array_buffer(p, 9, None).unwrap(),
                cx.allocate_array_buffer(p, 9, Some(16)).unwrap(),
                cx.allocate_shared_array_buffer(p, 9, None).unwrap(),
                cx.allocate_shared_array_buffer(p, 9, Some(16)).unwrap(),
            ];
            let failed = |r: JsResult<()>| {
                assert!(r.is_err());
                rt.take_pending();
            };
            for b in buffers {
                cx.write_buffer_bytes(b, 1, &[1, 2, 3, 4, 5, 6, 7]).unwrap();
                cx.write_buffer_bytes(b, 9, &[]).unwrap();
                let mut out = vec![42];
                cx.read_buffer_bytes(b, 0, 9, &mut out).unwrap();
                assert_eq!(out, [42, 0, 1, 2, 3, 4, 5, 6, 7, 0]);
                cx.read_buffer_bytes(b, 9, 0, &mut out).unwrap();
                assert_eq!(out.len(), 10);
                for i in 0..9u64 {
                    let v = cx.get_value_from_buffer(b, i, 1, true).unwrap();
                    assert_eq!(v.as_number(), Some(f64::from(out[1 + i as usize])));
                }
                failed(cx.write_buffer_bytes(b, 8, &[9, 9]));
                failed(cx.write_buffer_bytes(b, u64::MAX, &[9]));
                failed(cx.read_buffer_bytes(b, 8, 2, &mut out));
                failed(cx.read_buffer_bytes(b, 1, u64::MAX, &mut out));
                assert_eq!(out.len(), 10, "an error appends nothing");
                let last = cx.get_value_from_buffer(b, 8, 1, true).unwrap();
                assert_eq!(last.as_number(), Some(0.0), "an error writes nothing");
            }
            cx.detach_array_buffer(buffers[0], Local::undefined())
                .unwrap();
            failed(cx.read_buffer_bytes(buffers[0], 0, 1, &mut Vec::new()));
            failed(cx.write_buffer_bytes(buffers[0], 0, &[1]));
            failed(cx.read_buffer_bytes(p, 0, 1, &mut Vec::new()));
            // No byte: no access, as a loop over the bytes.
            cx.read_buffer_bytes(buffers[0], 0, 0, &mut Vec::new())
                .unwrap();
            cx.write_buffer_bytes(buffers[0], 0, &[]).unwrap();
        });
    }

    /// The private forms on objects with one name, 2 names and none, and on values that are no object.
    #[test]
    fn the_private_forms() {
        with_cx(|cx, _rt| {
            let (a, b) = (cx.new_private_name("#s"), cx.new_private_name("#s"));
            let proto = plain(cx);
            assert!(cx.private_name(proto).is_none(), "no private element");
            for i in 0..20 {
                // The first object fills the cache, the others hit it.
                let o = cx.new_private_object(proto, a, Local::int32(i));
                assert_eq!(cx.private_get(o, a).and_then(|v| v.as_int32()), Some(i));
                assert!(cx.private_get(o, b).is_none(), "a name with the same text");
                assert!(cx.private_name(o).is_some_and(|n| n.is_same_bits(&a)));
                assert!(cx.get_prototype_of(o).unwrap().is_same_bits(&proto));
                assert_eq!(fields::<0>(cx, o), Some(vec![]), "no key that JS code sees");
                assert!(cx.private_get(proto, a).is_none(), "the prototype has none");
                let other = cx.new_private_object(proto, b, o);
                assert!(cx.private_get(other, b).is_some_and(|v| v.is_same_bits(&o)));
                assert!(cx.private_get(other, a).is_none());
                // (a key of a Map gets an identity hash, which is kept as a private element)
                let map = cx.new_collection(Local::null(), crate::ObjectClass::Map);
                cx.collection_set(map, crate::ObjectClass::Map, o, o)
                    .unwrap();
                assert!(cx.private_name(o).is_some_and(|n| n.is_same_bits(&a)));
                assert_eq!(cx.private_get(o, a).and_then(|v| v.as_int32()), Some(i));
                // A key that JS code adds later, and an object that is frozen.
                cx.set(o, "x", Local::int32(-1), true).unwrap();
                cx.prevent_extensions(o).unwrap();
                assert_eq!(cx.private_get(o, a).and_then(|v| v.as_int32()), Some(i));
            }
            // A proxy does not show the elements of its target, and no trap runs.
            let o = cx.new_private_object(proto, a, Local::null());
            let handler = cx.new_object();
            let proxy = cx.proxy_create(o, handler).unwrap();
            assert!(cx.private_get(o, a).is_some() && cx.private_get(proxy, a).is_none());
            // A key that is no private name, and values that are no object.
            let key = cx.key("a");
            assert!(cx.private_get(proto, key).is_none());
            let text = cx.new_string("a new text of no key").unwrap();
            for (v, is_key) in [
                (key.value(), true),
                (a.value(), true),
                (text.into(), false),
                (Local::int32(1), false),
                (proto.into(), false),
            ] {
                let got = cx.as_key(v);
                assert_eq!(got.is_some_and(|k| k.is_same_bits(&v)), is_key);
            }
            for v in [
                Local::undefined(),
                Local::null(),
                Local::int32(1),
                a.value(),
            ] {
                assert!(cx.private_get(v, a).is_none());
            }
        });
    }

    /// `new_object_like` takes only an object that `new_private_object` made and nothing changed.
    #[test]
    fn an_object_like_another() {
        with_cx(|cx, _rt| {
            let name = cx.new_private_name("#s");
            let proto = plain(cx);
            let like = cx.new_private_object(proto, name, Local::int32(-1));
            for i in 0..20 {
                let v = cx.new_string(&format!("text {i}")).unwrap();
                let o = cx.new_object_like(like, v).unwrap();
                assert!(
                    cx.private_get(o, name)
                        .is_some_and(|got| got.is_same_bits(&v))
                );
                assert!(cx.get_prototype_of(o).unwrap().is_same_bits(&proto));
                // A change of one of them is not seen in the others.
                cx.set(o, "x", v, true).unwrap();
                assert!(cx.new_object_like(o, v).is_none(), "2 properties");
                assert_eq!(
                    cx.private_get(like, name).and_then(|v| v.as_int32()),
                    Some(-1)
                );
            }
            let fixed = cx.new_object_like(like, Local::null()).unwrap();
            cx.prevent_extensions(fixed).unwrap();
            assert!(cx.new_object_like(fixed, Local::null()).is_none());
            let list = cx.new_array();
            for no in [proto, list.into(), cx.new_object()] {
                assert!(cx.new_object_like(no, Local::null()).is_none());
            }
        });
    }

    /// `set_dense_item` writes only an element that is there, of an Array of any Value.
    #[test]
    fn set_dense_item_declines() {
        with_cx(|cx, _rt| {
            let (one, text) = (Local::int32(1), cx.new_string("t").unwrap());
            let a = cx.new_record(&[one, Local::null()]);
            assert!(cx.set_dense_item(a, 0, text) && cx.set_dense_item(a, 1, a));
            assert!(cx.get_index(a, 0).unwrap().is_same_bits(&text));
            assert!(!cx.set_dense_item(a, 2, one) && !cx.set_dense_item(a, u64::MAX, one));
            // Numbers only, a hole, no elements, no Array, frozen.
            let numbers = cx.create_array_from_list(&[one]).unwrap();
            assert!(!cx.set_dense_item(numbers, 0, text));
            assert_eq!(cx.get_index(numbers, 0).unwrap().as_int32(), Some(1));
            let holes = cx.new_record(&[text.into(), text.into(), text.into()]);
            cx.delete_index(holes, 1, true).unwrap();
            assert!(!cx.set_dense_item(holes, 1, one) && !cx.set_dense_item(holes, 0, one));
            let (empty, object) = (cx.new_record(&[]), cx.new_object());
            assert!(!cx.set_dense_item(empty, 0, one) && !cx.set_dense_item(object, 0, one));
            assert!(!cx.set_dense_item(Local::null(), 0, one));
            cx.prevent_extensions(a).unwrap();
            assert!(!cx.set_dense_item(a, 0, one));
            assert_eq!(cx.array_length(a), Some(2));
        });
    }

    /// `find_key` finds only among interned strings, and says so when it cannot tell.
    #[test]
    fn find_key_and_its_ways_out() {
        with_cx(|cx, _rt| {
            let (a, b, x) = (cx.key("a"), cx.key("b"), cx.key("x"));
            let v = Local::int32(7);
            let list = cx.new_record(&[a.value(), v, b.value(), v, a.value(), v]);
            assert_eq!(cx.find_key(list, 0, a), Some(Some(0)));
            assert_eq!(cx.find_key(list, 2, a), Some(Some(4)));
            assert_eq!(cx.find_key(list, 6, a), Some(None));
            assert_eq!(cx.find_key(list, 0, x), Some(None));
            // A string that is not interned comes before the key, or after it.
            let text = cx.new_string("some text that no key has").unwrap();
            let other = cx.new_record(&[a.value(), v, text.into(), v, b.value(), v]);
            assert_eq!(cx.find_key(other, 0, a), Some(Some(0)));
            assert_eq!(cx.find_key(other, 0, b), None);
            assert_eq!(cx.find_key(other, 1, b), None, "a number");
            // Too long, with a hole, empty, no Array.
            let long = cx.new_record(&[a.value(); 258]);
            assert_eq!(cx.find_key(long, 0, a), None);
            cx.delete_index(list, 2, true).unwrap();
            assert_eq!(cx.find_key(list, 0, a), None);
            let empty = cx.new_record(&[]);
            assert_eq!(cx.find_key(empty, 0, a), Some(None));
            assert_eq!(cx.find_key(v, 0, a), None);
        });
    }

    /// A key of the table is found by its own cell only, and a table of another size takes nothing.
    #[test]
    fn a_memo_has_one_place_for_a_key() {
        with_cx(|cx, _rt| {
            let memo = cx.new_record(&[Local::undefined(); 16]);
            let keys: [Local<'_, JsKey>; 40] =
                core::array::from_fn(|i| cx.key(&format!("key {i}")));
            for (i, &key) in keys.iter().enumerate() {
                assert!(cx.memo_get(memo, key).is_none());
                cx.memo_put(memo, key, Local::int32(i as i32));
                let got = cx.memo_get(memo, key).and_then(|v| v.as_int32());
                assert_eq!(got, Some(i as i32));
            }
            let kept = keys.iter().filter(|&&k| cx.memo_get(memo, k).is_some());
            assert!((1..=8).contains(&kept.count()));
            let symbol = cx.new_private_name("#s");
            for size in [0, 2, 6] {
                let memo = cx.new_record(&[Local::undefined(); 6][..size]);
                cx.memo_put(memo, symbol, Local::null());
                assert!(cx.memo_get(memo, symbol).is_none());
                cx.memo_put(memo, keys[0], Local::null());
                assert_eq!(cx.memo_get(memo, keys[0]).is_some(), size == 2, "{size}");
            }
        });
    }

    /// A host constructor: a call, `new`, a subclass, and its own keys.
    #[test]
    fn a_host_constructor() {
        /// Gives new.target of a call, or an object with the prototype of new.target.
        fn make<'s>(
            cx: &mut Cx<'s>,
            _this: Local<'s>,
            args: crate::Args<'s>,
            new_target: Local<'s>,
        ) -> JsResult<Local<'s>> {
            assert!(cx.closure_data(args.callee()).is_null());
            let Some(target) = new_target.as_object() else {
                return Ok(new_target);
            };
            let proto = cx.get(target, "prototype")?.as_object().unwrap();
            Ok(cx.new_object_with_proto(proto).into())
        }
        with_cx(|cx, _rt| {
            let (p, q) = (plain(cx), plain(cx));
            let c = cx.new_builtin_constructor(make, "C", 2, Local::null(), p);
            let d = cx.new_builtin_constructor(make, "D", 2, Local::null(), q);
            assert!(cx.is_constructor(c));
            assert!(cx.call(c, Local::undefined(), &[]).unwrap().is_undefined());
            for (f, target, proto) in [(c, c, p), (c, d, q), (d, d, q)] {
                let o = cx.construct(f, &[], target).unwrap();
                assert!(cx.get_prototype_of(o).unwrap().is_same_bits(&proto));
            }
            let keys = cx.own_property_keys(c).unwrap();
            let keys = (0..3)
                .map(|i| {
                    let key = cx.get_index(keys, i).unwrap();
                    cx.to_rust_string(key).unwrap()
                })
                .collect::<Vec<String>>();
            assert_eq!(keys, ["length", "name", "prototype"]);
            let name = cx.get(d, "name").unwrap();
            assert_eq!(cx.to_rust_string(name).unwrap(), "D");
            // Its text is one of a class; another host function has none.
            let text = cx.function_source_text(d).unwrap().unwrap();
            assert_eq!(
                cx.to_rust_string(text).unwrap(),
                "class D { [native code] }"
            );
            let f = cx.new_builtin_closure(make, "D", 2, Local::null());
            assert!(cx.function_source_text(f).unwrap().is_none());
            // `prototype` cannot change, as the one of a class.
            assert!(cx.set(c, "prototype", q, true).is_err());
        });
    }

    /// Each isolate has its own FunctionInfos (H22), one for each behaviour, name and length.
    #[test]
    fn the_infos_of_the_host_constructors_belong_to_the_isolate() {
        fn make<'s>(
            _cx: &mut Cx<'s>,
            _this: Local<'s>,
            _args: crate::Args<'s>,
            new_target: Local<'s>,
        ) -> JsResult<Local<'s>> {
            Ok(new_target)
        }
        let infos = |iso: &mut crate::Isolate| {
            iso.with_cx(|cx| {
                let p = plain(cx);
                Ok(
                    [("C", 1), ("C", 1), ("C", 2), ("D", 1)].map(|(name, length)| {
                        let f = cx.new_builtin_constructor(make, name, length, Local::null(), p);
                        core::ptr::from_ref(object::function_info(f.bits())).addr()
                    }),
                )
            })
            .unwrap()
        };
        let [mut a, mut b] =
            [0; 2].map(|_| crate::Isolate::new(crate::IsolateConfig::default()).unwrap());
        let first = infos(&mut a);
        assert_eq!(first[0], first[1]);
        assert!(first[0] != first[2] && first[0] != first[3] && first[2] != first[3]);
        assert_eq!(infos(&mut a), first);
        // Both isolates are alive, so no address is the same by chance.
        assert!(infos(&mut b).iter().all(|info| !first.contains(info)));
    }

    /// The old words right below a host function are gone after `clear_dead_stack`. (The exact range, and
    /// the limit: `ep9_platform/tests/stack_clear.rs`.)
    #[test]
    #[cfg(all(not(miri), any(target_arch = "aarch64", target_arch = "x86_64")))]
    fn clear_dead_stack_leaves_no_old_word() {
        use core::hint::black_box;

        /// A word that names no cell and that no other code writes.
        const DIRT: usize = 0x5AA5_C33C_0FF0_9669;

        #[inline(never)]
        fn paint() {
            let mut words = [DIRT; 896];
            black_box(&mut words);
        }

        /// The painted words in the 4 KiB below this function.
        #[inline(never)]
        fn painted() -> usize {
            // No register or stack slot of this function holds the pattern itself.
            const KEY: usize = 0x1111_1111_1111_1111;
            let (key, high) = (black_box(KEY), ep9_platform::stack_pointer());
            let mut n = 0;
            for i in 1..=512 {
                // SAFETY: a word of the stack of this thread, which `paint` wrote.
                let word = unsafe { ep9_platform::load_word(high - 8 * i) };
                n += usize::from(word ^ key == DIRT ^ KEY);
            }
            n
        }

        with_cx(|cx, _rt| {
            paint();
            assert!(painted() > 0, "the control finds no old word");
            paint();
            cx.clear_dead_stack();
            assert_eq!(painted(), 0);
        });
    }

    /// `own_is` for a value, a getter, another function, and a key that only the prototype has.
    #[test]
    fn own_is_looks_at_the_own_property() {
        with_cx(|cx, _rt| {
            let nop: HostFn = |_, _, _, _| Ok(Local::undefined());
            let f = cx.new_builtin_closure(nop, "f", 0, Local::undefined());
            let g = cx.new_builtin_closure(nop, "g", 0, Local::undefined());
            let (a, b, x) = (cx.key("m"), cx.key("n"), cx.key("x"));
            let o = plain(cx);
            cx.set(o, a, f, true).unwrap();
            let get = PropertyDescriptor {
                get: Some(f.into()),
                ..PropertyDescriptor::default()
            };
            cx.define_property_or_throw(o, b, get).unwrap();
            assert!(cx.own_is(o, a, f) && cx.own_is(o, b, f));
            assert!(cx.own_is_as(o, a, f, false) && !cx.own_is_as(o, a, f, true));
            assert!(cx.own_is_as(o, b, f, true) && !cx.own_is_as(o, b, f, false));
            assert!(!cx.own_is_as(o, a, g, false) && !cx.own_is_as(o, b, g, true));
            assert!(!cx.own_is_as(o, x, f, false) && !cx.own_is_as(o, x, f, true));
            assert!(!cx.own_is(o, a, g) && !cx.own_is(o, b, g) && !cx.own_is(o, x, f));
            let child = cx.new_object_with_proto(o);
            assert!(!cx.own_is(child, a, f) && !cx.own_is_as(child, a, f, false));
            cx.set(o, a, g, true).unwrap();
            assert!(!cx.own_is(o, a, f));
        });
    }

    /// `reads_undefined` is true only when the whole chain is plain and has no such key.
    #[test]
    fn reads_undefined_looks_at_the_chain() {
        with_cx(|cx, _rt| {
            let (a, x) = (cx.key("a"), cx.key("x"));
            let sym = cx.new_symbol(Local::undefined()).unwrap();
            let base = plain(cx);
            let o = cx.new_object_with_proto(base);
            assert!(cx.reads_undefined(o, x) && !cx.reads_undefined(o, a));
            assert!(cx.reads_undefined(o, sym.into()));
            let get = PropertyDescriptor {
                get: Some(Local::undefined()),
                ..PropertyDescriptor::default()
            };
            cx.define_property_or_throw(base, "x", get).unwrap();
            assert!(!cx.reads_undefined(o, x), "an accessor");
            let bare = cx.new_object_with_proto(Local::null());
            assert!(cx.reads_undefined(bare, x));
            // Objects whose [[Get]] has steps of its own.
            let handler = cx.new_object();
            let proxy = cx.proxy_create(bare, handler).unwrap();
            let above = cx.new_object_with_proto(proxy);
            assert!(!cx.reads_undefined(proxy, x) && !cx.reads_undefined(above, x));
            let list = cx.new_array();
            assert!(!cx.reads_undefined(list, x));
            // The `length` of a String wrapper is not in its shape.
            let text = cx.new_string("abc").unwrap();
            let text = cx.to_object(text).unwrap();
            let length = cx.key("length");
            assert!(!cx.reads_undefined(text, length));
            assert!(cx.reads_undefined(text, sym.into()));
        });
    }

    /// The indices of a TypedArray are no names; a property and a dictionary of properties are.
    #[test]
    fn has_no_names_of_a_typed_array() {
        with_cx(|cx, _rt| {
            let b = cx.allocate_array_buffer(Local::null(), 8, None).unwrap();
            for element in 0..crate::kinds::VIEW_KINDS {
                let v = cx.new_typed_array(Local::null(), element, b, 0, None);
                let v = v.unwrap();
                assert!(cx.has_no_names(v));
                cx.set(v, "x", Local::int32(1), true).unwrap();
                assert!(!cx.has_no_names(v));
                assert!(cx.delete(v, "x").unwrap());
                for i in 0..200 {
                    let key = format!("k{i}");
                    cx.set(v, key.as_str(), Local::int32(i), true).unwrap();
                }
                assert!(cx.delete(v, "k7").unwrap() && !cx.has_no_names(v));
            }
            let view = cx.new_data_view(Local::null(), b, 0, None).unwrap();
            assert!(!cx.has_no_names(view) && !cx.has_no_names(b));
        });
    }

    /// `prototype_changes` counts each change that can give a `[[Get]]` or a `[[Set]]` another way, also of a
    /// prototype in dictionary mode, and nothing that another object or a plain write does.
    #[test]
    fn prototype_changes_counts_each_change() {
        with_cx(|cx, rt| {
            let (a, x) = (cx.key("a"), cx.key("x"));
            let base = plain(cx);
            let o = cx.new_object_with_proto(base);
            let one = Local::int32(1);
            let mut last = cx.prototype_changes();
            let mut step = |cx: &mut Cx<'_>, changes: bool, what: &str| {
                let now = cx.prototype_changes();
                assert!(now.is_some(), "{what}");
                assert_eq!(now != last, changes, "{what}");
                last = now;
            };
            cx.set(o, x, one, true).unwrap();
            step(cx, false, "a property of another object");
            cx.set(base, a, one, true).unwrap();
            step(cx, false, "a value");
            for round in ["fast", "dictionary"] {
                cx.set(base, x, one, true).unwrap();
                step(cx, true, round);
                let get = |f| PropertyDescriptor {
                    get: Some(f),
                    configurable: Some(true),
                    ..PropertyDescriptor::default()
                };
                let nop: HostFn = |_, _, _, _| Ok(Local::undefined());
                let f = cx.new_builtin_closure(nop, "f", 0, Local::undefined());
                cx.define_property_or_throw(base, x, get(Local::undefined()))
                    .unwrap();
                step(cx, true, "an accessor");
                cx.define_property_or_throw(base, x, get(f.into())).unwrap();
                step(cx, true, "another getter");
                cx.define_property_or_throw(
                    base,
                    x,
                    PropertyDescriptor::data(one, false, false, true),
                )
                .unwrap();
                step(cx, true, "read only");
                // (the first delete of a key that is not the last one gives the next round its dictionary)
                assert!(cx.delete(base, x).unwrap());
                step(cx, true, "a delete");
                for i in 0..200 {
                    cx.set(base, format!("k{i}").as_str(), one, true).unwrap();
                }
                assert!(cx.delete(base, "k7").unwrap());
                step(cx, true, "many keys");
            }
            let above = cx.new_object();
            assert!(cx.set_prototype_of(base, above).unwrap());
            step(cx, true, "another prototype");
            cx.set(above, x, one, true).unwrap();
            step(cx, true, "a property of the new one");
            assert!(cx.prevent_extensions(base).unwrap());
            step(cx, true, "not extensible");
            let n = rt.shapes.proto_epoch.replace(shape::EPOCH_SATURATED);
            assert_eq!(cx.prototype_changes(), None, "the count is full");
            rt.shapes.proto_epoch.set(n);
        });
    }

    /// `is_loosely_equal` matches §7.2.15 across numbers, strings, booleans, nullish, BigInts,
    /// symbols and ToPrimitive objects.
    #[test]
    fn is_loosely_equal_follows_abstract_equality() {
        with_cx(|cx, _rt| {
            let one_s = cx.new_string("1").unwrap();
            let zero_s = cx.new_string("").unwrap();
            let big1 = cx.bigint_from_i128(1).unwrap();
            let sym = cx.new_symbol(Local::undefined()).unwrap();
            assert!(cx.is_loosely_equal(Local::int32(1), one_s).unwrap());
            assert!(cx.is_loosely_equal(Local::int32(0), zero_s).unwrap());
            assert!(cx.is_loosely_equal(Local::boolean(true), one_s).unwrap());
            assert!(
                cx.is_loosely_equal(Local::null(), Local::undefined())
                    .unwrap()
            );
            assert!(
                cx.is_loosely_equal(Local::number(-0.0), Local::number(0.0))
                    .unwrap()
            );
            assert!(cx.is_loosely_equal(big1, Local::int32(1)).unwrap());
            assert!(cx.is_loosely_equal(big1, one_s).unwrap());
            assert!(!cx.is_loosely_equal(Local::null(), Local::int32(0)).unwrap());
            assert!(
                !cx.is_loosely_equal(Local::number(f64::NAN), Local::number(f64::NAN))
                    .unwrap()
            );
            assert!(!cx.is_loosely_equal(sym, one_s).unwrap());
            assert!(cx.is_loosely_equal(sym, sym).unwrap());
        });
    }
}

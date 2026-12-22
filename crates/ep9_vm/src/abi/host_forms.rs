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
//! ```

use ep9_value::JsResult;

use super::{Cx, JsKey, JsObject, Local};
use crate::array_buffer::{self as ab, Fail};
use crate::elements::{self, Storage};
use crate::frame::HOLE;
use crate::object::{self, attr, elems, obj};
use crate::{call, kinds, props, shape, symbol};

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

    /// The pending error of a byte copy (ABI rule R4).
    fn bytes_result(&mut self, r: Result<(), Fail>) -> JsResult<()> {
        r.map_err(|f| match f {
            Fail::Type(m) => self.throw_type_error(m),
            Fail::Range(m) => self.throw_range_error(m),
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
}

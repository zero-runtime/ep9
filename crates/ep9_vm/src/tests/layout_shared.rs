//! The layout facts of the T1 shared routines (the block at the end of `layout.rs`) on live cells:
//! the shape and descriptor facts that `shape.rs` has as private constants, the field store, the
//! in-object fields of a function, the string flags, and the sets of representations. A routine of `ep9_baseline` reads each cell with these numbers.

use super::ic::int;
use super::support::print;
use super::{config, isolate, on_big_stack};
use crate::frame::{NULL, UNDEFINED, int32_of};
use crate::object::{self, attr, cell, rd, rd_i32};
use crate::runtime::{Root, Runtime};
use crate::shape::{self, rep};
use crate::{Dispatch, Value, atoms, field_rep, kinds, layout, props, proxy, string};

/// Defines a property of `o` for each value: `name` and its number.
fn fill(rt: &Runtime, o: u64, name: &str, values: &[u64]) {
    for (i, &v) in values.iter().enumerate() {
        let key = atoms::intern_str(rt, &format!("{name}{i}"));
        props::own_define(rt, o, key, v, attr::DEFAULT);
    }
}

/// The value of field `i` of `o`, read with the exported offsets: in the cell from `first` on, or
/// in the field store past the in-object capacity.
fn field(o: u64, first: u32, i: usize) -> u64 {
    let counts = rd_i32(cell(shape::shape_of(o)), layout::SHAPE_COUNTS as usize) as u32;
    let capacity =
        counts >> layout::SHAPE_CAPACITY_SHIFT & ((1 << layout::SHAPE_CAPACITY_BITS) - 1);
    if let Some(i) = i.checked_sub(capacity as usize) {
        let store = cell(rd(cell(o), layout::OBJECT_SLOTS as usize));
        assert!((i as i32) < rd_i32(store, layout::SLOTS_CAPACITY as usize));
        rd(store, layout::SLOTS_DATA as usize + 8 * i)
    } else {
        rd(cell(o), first as usize + 8 * i)
    }
}

#[test]
fn the_shape_facts_hold_on_live_cells() {
    on_big_stack(|| {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        iso.register_host_function("host", 1, print);
        let rt = &*iso.rt;
        let proto = rt.root(Root::ObjectPrototype);
        let half = Value::double(0.5).to_bits();
        let text = atoms::intern_str(rt, "text");
        // The representation of the last field, with 1 to 24 fields: in the cell and out of line.
        // Few counts: the empty shape has room for 64 transitions.
        for n in [1, 2, 4, 5, 8, 9, 24] {
            // Other names for each value: shapes with the same names have 1 representation.
            for (name, last, want) in [
                ("i", int(7), rep::INT32),
                ("d", half, rep::DOUBLE),
                ("t", text, rep::HEAP),
                ("n", NULL, rep::HEAP),
            ] {
                let name = &format!("{name}{n}_");
                let o = object::new_object(rt, proto);
                let mut values = vec![int(1); n - 1];
                values.push(last);
                fill(rt, o, name, &values);
                let s = shape::shape_of(o);
                let word = |off: u32| rd(cell(s), off as usize);
                let count = int32_of(word(layout::SHAPE_COUNTS)) as u32 & layout::SHAPE_COUNT_MASK;
                assert_eq!(count as usize, n);
                assert_eq!(count as usize, shape::count(s));
                assert_eq!(word(layout::SHAPE_PROTO), proto);
                assert_eq!(word(layout::SHAPE_PROTO), shape::proto(s));
                let descriptors = cell(word(layout::SHAPE_DESCRIPTORS));
                let at =
                    layout::DESCRIPTORS_DETAILS + ((count - 1) << layout::DESCRIPTOR_SIZE_LOG2);
                let details = rd_i32(descriptors, at as usize);
                let r = details >> layout::DETAILS_REP_SHIFT & 7;
                assert_eq!((r, r), (shape::last_field_rep(s), want), "{n} fields");
                for (i, &v) in values.iter().enumerate() {
                    assert_eq!(field(o, layout::OBJECT_FIELDS, i), v, "field {i} of {n}");
                }
            }
        }
        // A function: its in-object fields come after its fixed words.
        let f = props::own_get(rt.root(Root::GlobalObject), atoms::intern_str(rt, "host"));
        let f = f.expect("the host function").0;
        assert!(object::is_function(f));
        fill(rt, f, "k", &[int(1), half, text, NULL, UNDEFINED, int(6)]);
        let s = shape::shape_of(f);
        assert!(shape::count(s) > usize::from(shape::capacity(s)));
        for i in 0..shape::count(s) {
            let want = props::own_get(f, shape::key_at(s, i)).expect("a field").0;
            assert_eq!(field(f, layout::FUNCTION_FIELDS, i), want, "field {i}");
        }
    });
}

#[test]
fn the_sets_of_representations_are_the_ones_of_the_store() {
    for r in [rep::NONE, rep::INT32, rep::DOUBLE, rep::HEAP, rep::ANY] {
        for (set, v) in [
            (layout::REPS_INT32, int(3)),
            (layout::REPS_NUMBER, Value::double(0.5).to_bits()),
            (layout::REPS_NUMBER, Value::double(f64::NAN).to_bits()),
            (layout::REPS_HEAP, NULL),
            (layout::REPS_HEAP, Value::TRUE.to_bits()),
        ] {
            assert_eq!(set >> r & 1 == 1, field_rep::fits(r, v), "{r} {v:#x}");
        }
    }
}

#[test]
fn the_string_and_proxy_facts_hold_on_live_cells() {
    on_big_stack(|| {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        let rt = &*iso.rt;
        // SAFETY: each `v` is a live string of `iso`, which runs nothing here; word 0 is in it.
        let header = |v: u64| unsafe { (v as *const u64).read() };
        let flags = |v: u64| header(v) >> (8 * layout::FLAGS_BYTE) & 0xffff;
        let atom = atoms::intern_str(rt, "an atom");
        let plain = string::new_latin1_with(rt, 7, |b| b.copy_from_slice(b"an atom"));
        assert_ne!(atom, plain);
        assert_eq!(flags(atom) >> layout::FLAG_ATOM_BIT & 1, 1);
        assert_eq!(flags(plain) >> layout::FLAG_ATOM_BIT & 1, 0);
        let r = iso.with_cx(|cx| {
            let (o, h) = (cx.new_object(), cx.new_object());
            let p = proxy::proxy_create(cx.inner(), o.bits(), h.bits()).expect("a proxy");
            assert_eq!(kinds::cell_kind(p), layout::KIND_PROXY);
            Ok(())
        });
        assert!(r.is_ok());
    });
}

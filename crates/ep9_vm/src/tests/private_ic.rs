//! Tests of the cache of private names (E8 PRIVATE-NAME-IC; `ic/private.rs`: the private
//! operations of the megamorphic stub cache). The functions are hand-built keyed sites, as in
//! `tests::class_fields`: `get(o, k)`, `set(o, k, v)`, `def(o, k, v)` (DefineKeyedOwnProperty,
//! flags 0x02), `defName` (flags 0x03) and `has(o, k)`; each returns the accumulator after its
//! keyed op. `getWide` and so on are the same functions with a `Wide` keyed op. The JS-level
//! tests are in `crates/ep9_builtins/tests/private_ic.rs`.
//!
//! Each test runs under every dispatch expansion, with and without GC stress, with eager
//! feedback, and with a time guard. A result must hold in every run; a hit, a miss, a fill or an
//! entry is checked without GC stress only ([`P::did`], [`P::entry`]: every collection empties
//! the table).

use std::hint::black_box;
use std::sync::mpsc::channel;
use std::time::Duration;

use ep9_bytecode::{
    FeedbackSlotKind, FunctionBuilder, FunctionCode, FunctionId, Opcode, OperandScale, VerifiedUnit,
};
use ep9_heap::GlobalHandle;

use super::ic::{
    ADD, MASK, T, below_a_pad, collect_after_a_pad, int, key, method, object_prototype,
};
use super::{Asm, config, meta, unit};
use crate::feedback::{self, fv};
use crate::frame::{FALSE, TRUE, UNDEFINED};
use crate::ic::private::{Access, counts, name_case, own_name_hit};
use crate::ic::{self, smi};
use crate::object::{self, attr};
use crate::profile::keyed;
use crate::props;
use crate::runtime::{Runtime, val};
use crate::shape;
use crate::stub_cache::{self, Op, PrivateOp};
use crate::symbol;
use crate::{Dispatch, ExecOptions, Feedback, Isolate, Value, property, proxy};

/// The globals of [`program`], in function id order (id 0 is the script).
const FNS: [&str; 9] = [
    "get", "set", "def", "has", "defName", "getWide", "setWide", "defWide", "hasWide",
];

/// The function `name` and the feedback slot of its keyed op.
fn function(name: &str) -> (FunctionCode, u32) {
    let (op, wide) = match name.strip_suffix("Wide") {
        Some(op) => (op, true),
        None => (name, false),
    };
    let params = if matches!(op, "get" | "has") { 2 } else { 3 };
    let mut b = FunctionBuilder::new(meta(name, params, 0, 0, 0));
    let (o, k) = (b.parameter(0), b.parameter(1));
    if wide {
        // A slot index past 255 needs a Wide operand.
        for _ in 0..256 {
            b.feedback_slot(FeedbackSlotKind::LoadKeyed);
        }
    }
    let s = b.feedback_slot(match op {
        "get" => FeedbackSlotKind::LoadKeyed,
        "set" => FeedbackSlotKind::StoreKeyed,
        "has" => FeedbackSlotKind::HasKeyed,
        _ => FeedbackSlotKind::DefineKeyedOwn,
    });
    match op {
        "get" => b.ldar(k).get_keyed_property(o, s),
        "has" => b.ldar(o).test_in(k, s),
        _ => {
            let v = b.parameter(2);
            match op {
                "set" => b.ldar(v).set_keyed_property(o, k, s),
                "def" => b.ldar(v).define_keyed_own_property(o, k, 0x02, s),
                _ => b.ldar(v).define_keyed_own_property(o, k, 0x03, s),
            }
        }
    };
    b.return_();
    (b.finish().unwrap(), s.index() as u32)
}

fn program() -> VerifiedUnit {
    let mut s = Asm::script(0);
    for (i, name) in FNS.iter().enumerate() {
        let k = s.b.function_constant(FunctionId(i as u32 + 1));
        s.b.create_closure(k, s.closure, 0);
        s.sta_global(name);
    }
    s.b.lda_undefined().return_();
    let mut fns = vec![s.finish()];
    fns.extend(FNS.iter().map(|name| function(name).0));
    unit("", fns)
}

/// An isolate that ran [`program`].
struct P {
    t: T,
    stress: bool,
    /// The cells of [`P::keep`].
    kept: Vec<GlobalHandle>,
}

/// What an access did: (hits, misses, fills).
type Did = (u64, u64, u64);
/// Not an access to a private name.
const NONE: Did = (0, 0, 0);
const HIT: Did = (1, 0, 0);
const MISS: Did = (0, 1, 0);
const FILL: Did = (0, 1, 1);

type Res = Result<u64, String>;

impl P {
    fn rt(&self) -> &Runtime {
        self.t.rt()
    }

    /// Roots `v` up to the end of the test: for a cell that only a `Vec` names (the conservative
    /// scan reads the stack, not the Rust heap).
    fn keep(&mut self, v: u64) -> u64 {
        self.kept.push(self.t.keep(v));
        v
    }

    fn call(&mut self, f: &str, args: &[u64]) -> Res {
        let f = self.t.iso.global_raw(f).unwrap();
        let args: Vec<Value> = args.iter().map(|&a| val(a)).collect();
        self.t
            .iso
            .call_raw(f, Value::UNDEFINED, &args)
            .map(|v| v.to_bits())
            .map_err(|e| e.message)
    }

    /// Runs `f(args)`, which must give `want`; without GC stress the access must do `did`.
    #[track_caller]
    fn did(&mut self, f: &str, args: &[u64], want: Res, did: Did) {
        let access = match f.trim_end_matches("Wide") {
            "get" => Access::Load,
            "set" => Access::Store,
            "has" => Access::Has,
            _ => Access::Define,
        };
        let (h, m, n) = counts::of(access);
        assert_eq!(self.call(f, args), want, "{f}");
        let (h1, m1, n1) = counts::of(access);
        if !self.stress {
            assert_eq!((h1 - h, m1 - m, n1 - n), did, "{f}: (hit, miss, fill)");
        }
    }

    #[track_caller]
    fn get(&mut self, o: u64, k: u64, want: u64, did: Did) {
        self.did("get", &[o, k], Ok(want), did);
    }

    #[track_caller]
    fn set(&mut self, o: u64, k: u64, v: u64, did: Did) {
        self.did("set", &[o, k, v], Ok(v), did);
        assert_eq!(props::own_get(o, k), Some((v, attr::WRITABLE)));
    }

    #[track_caller]
    fn def(&mut self, o: u64, k: u64, v: u64, did: Did) {
        self.did("def", &[o, k, v], Ok(v), did);
        assert_eq!(props::own_get(o, k), Some((v, attr::WRITABLE)));
        shape::check(self.rt(), shape::shape_of(o)).unwrap();
    }

    #[track_caller]
    fn has(&mut self, o: u64, k: u64, want: bool, did: Did) {
        self.did("has", &[o, k], Ok(if want { TRUE } else { FALSE }), did);
    }

    #[track_caller]
    fn throws(&mut self, f: &str, args: &[u64], text: &str) {
        self.did(f, args, Err(format!("TypeError: {text}")), MISS);
    }

    /// A new private name with the description `text`.
    fn name(&self, text: &str) -> u64 {
        symbol::new_private(self.rt(), key(self.rt(), text))
    }

    /// A new plain object with `pads` public properties `p0`, `p1`, ...
    fn object(&self, pads: usize) -> u64 {
        let o = object::new_plain_object(self.rt());
        for i in 0..pads {
            let name = key(self.rt(), &format!("p{i}"));
            props::own_define(self.rt(), o, name, int(i as i32), attr::DEFAULT);
        }
        o
    }

    /// The number of properties a plain object holds in place.
    fn in_place(&self) -> usize {
        usize::from(shape::capacity(shape::shape_of(self.object(0))))
    }

    /// The entry for (`op`, the shape `s`, `k`), or `None` under GC stress.
    fn entry(&self, op: PrivateOp, s: u64, k: u64) -> Option<u64> {
        stub_cache::peek_private(self.rt(), op, s as u32, k).filter(|_| !self.stress)
    }

    /// The handler kind of the entry of that operation for the shape of `o` ([`ic::smi`], or
    /// [`ADD`]); `None`: no entry. Not for a run under GC stress.
    fn kind(&self, op: PrivateOp, o: u64, k: u64) -> Option<i32> {
        assert!(!self.stress);
        self.entry(op, shape::shape_of(o), k)
            .map(|h| ic::describe_handler(h).0)
    }

    /// The handler kind of the `Name` entry (primary or victim) for the shape of `o` and the atom `k`
    /// ([`ic::describe_handler`]).
    fn kind_of(&self, o: u64, k: u64) -> Option<i32> {
        stub_cache::peek_private(self.rt(), PrivateOp::Name, shape::shape_of(o) as u32, k)
            .map(|h| ic::describe_handler(h).0)
    }

    /// No operation has an entry for the shape `s` and `k` (also under GC stress).
    #[track_caller]
    fn no_entry(&self, s: u64, k: u64) {
        for op in [PrivateOp::Load, PrivateOp::Store, PrivateOp::Define] {
            let h = stub_cache::peek_private(self.rt(), op, s as u32, k);
            assert_eq!(h, None, "{op:?}");
        }
    }
}

/// Runs `test` under every dispatch expansion, with and without GC stress, with eager feedback,
/// each on its own thread with a big stack. Panics if a run does not end in 120 s (300 s under
/// GC stress).
fn each(test: fn(&mut P)) {
    each_with(ExecOptions::default().feedback_mode(), test);
}

/// [`each`] with the type-feedback mode `feedback`.
fn each_with(feedback: Feedback, test: fn(&mut P)) {
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let (tx, rx) = channel();
            let t = std::thread::Builder::new()
                .stack_size(512 << 20)
                .spawn(move || {
                    let mut c = config(d, stress);
                    c.feedback_threshold = 0;
                    c.heap.verify_after_gc = true;
                    c.heap.record_conservative_roots = true;
                    let options = ExecOptions::default().feedback(feedback);
                    let mut iso = Isolate::new_with(c, options).unwrap();
                    iso.with_cx_checkpoint(|cx| {
                        cx.run_script(program(), "private_ic.js").map(|_| ())
                    })
                    .unwrap();
                    let mut p = P {
                        t: T { iso },
                        stress,
                        kept: Vec::new(),
                    };
                    test(&mut p);
                    let kept = std::mem::take(&mut p.kept);
                    p.t.release_all(kept);
                    p.t.collect();
                    let _ = tx.send(());
                })
                .unwrap();
            let seconds = if stress { 300 } else { 120 };
            let got = rx.recv_timeout(Duration::from_secs(seconds));
            if got == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                panic!("{} stress={stress}: no end in {seconds} s", d.name());
            }
            if let Err(e) = t.join() {
                eprintln!("{} stress={stress}:", d.name());
                std::panic::resume_unwind(e);
            }
        }
    }
}

const READ: &str = "Cannot read private member #x from an object whose class did not declare it";
const WRITE: &str = "Cannot write private member #x to an object whose class did not declare it";
const TWICE: &str = "Cannot initialize #x twice on the same object";
const FIXED: &str = "Cannot define private field #x on a non-extensible object";

/// U1: the first get of a name on a shape fills an entry, the next ones hit it: a field in the
/// object and a field in the SLOTS cell.
#[test]
fn a_private_get_fills_then_hits() {
    each(|p| {
        let k = p.name("#x");
        for (pads, kind) in [
            (0, smi::FIELD_IN_OBJECT),
            (p.in_place() + 2, smi::FIELD_OUT_OF_LINE),
        ] {
            let (o, q) = (p.object(pads), p.object(pads));
            p.def(o, k, int(5), FILL);
            p.def(q, k, int(6), HIT);
            if !p.stress {
                assert_eq!(p.kind(PrivateOp::Load, o, k), None);
            }
            p.get(o, k, int(5), FILL);
            if !p.stress {
                assert_eq!(p.kind(PrivateOp::Load, o, k), Some(kind));
            }
            p.get(o, k, int(5), HIT);
            p.get(q, k, int(6), HIT);
        }
    });
}

/// U2: a store case is made when the field is no longer const (the first store after the add
/// clears the bit) and checks the representation: a value that does not fit misses, the own
/// operation widens the field, and the new case takes both.
#[test]
fn a_private_set_checks_the_representation() {
    each(|p| {
        for pads in [0, p.in_place() + 2] {
            let k = p.name("#x");
            let o = p.object(pads);
            p.def(o, k, int(1), FILL);
            let (d, text) = (Value::number(1.5).to_bits(), key(p.rt(), "text"));
            p.set(o, k, int(2), FILL);
            p.set(o, k, int(3), HIT);
            // An int32 field takes a double, then a double field an int32, then a string.
            p.set(o, k, d, FILL);
            p.set(o, k, d, HIT);
            p.set(o, k, int(4), HIT);
            p.set(o, k, text, FILL);
            for v in [text, int(5), d, UNDEFINED, o] {
                p.set(o, k, v, HIT);
                assert_eq!(p.call("get", &[o, k]), Ok(v));
            }
        }
    });
}

/// U3: an add hits the transition that the first add of that name to that shape took: the same
/// shape as the own operation gives. A value that does not fit the new field misses and is right.
/// An add with no room in the SLOTS cell misses; the runtime call grows it (counted as a hit).
#[test]
fn a_private_define_hits_the_add_transition() {
    each(|p| {
        let (k, k2) = (p.name("#x"), p.name("#y"));
        let first = p.object(1);
        let from = shape::shape_of(first);
        p.def(first, k, int(0), FILL);
        let to = shape::shape_of(first);
        if !p.stress {
            let h = p.entry(PrivateOp::Define, from, k).expect("an entry");
            let (kind, chain, target, _) = ic::describe_handler(h);
            assert_eq!((kind, chain, target), (ADD, UNDEFINED, to));
        }
        for i in 1..5 {
            let o = p.object(1);
            p.def(o, k, int(i), HIT);
            assert_eq!(shape::shape_of(o), to);
        }
        // The own operation gives the same shape.
        stub_cache::flush_for_test(p.rt());
        let o = p.object(1);
        p.def(o, k, int(9), FILL);
        assert_eq!(shape::shape_of(o), to);
        // A double does not fit the int32 field: the own operation widens it.
        let d = Value::number(0.5).to_bits();
        let (o, q) = (p.object(1), p.object(1));
        p.def(o, k, d, FILL);
        p.def(q, k, d, HIT);
        assert_eq!((shape::shape_of(o), shape::shape_of(q)), (to, to));
        // The object is full: the first add past it makes the SLOTS cell (U15), and the next one
        // has room in that cell.
        let n = p.in_place();
        let full = [p.object(n), p.object(n), p.object(n)];
        for (i, &o) in full.iter().enumerate() {
            let did = if i == 0 { FILL } else { HIT };
            p.def(o, k, int(i as i32), did);
            p.def(o, k2, int(10 + i as i32), did);
            assert_eq!(shape::shape_of(o), shape::shape_of(full[0]));
        }
        for (i, &o) in full.iter().enumerate() {
            assert_eq!(p.call("get", &[o, k]), Ok(int(i as i32)));
            assert_eq!(p.call("get", &[o, k2]), Ok(int(10 + i as i32)));
        }
        assert_eq!(shape::count(shape::shape_of(full[0])), n + 2);
    });
}

/// U15: an add with no room in the SLOTS cell takes its case too. The cold body misses, and the
/// runtime call grows the cell as the own operation does (`ic::grow_add`), so each object after the
/// first one hits and makes no ADD cell: an object that is full in place, and an Array, which holds
/// no named property in place. A value that does not fit the new field grows nothing that way.
#[test]
fn an_add_with_no_room_grows_the_slots_cell_and_hits() {
    use super::ic::grow_adds as grown;
    /// The capacity of the SLOTS cell of `o` (0 if it has none).
    fn room(o: u64) -> i32 {
        match object::rd(object::cell(o), object::obj::SLOTS) {
            UNDEFINED => 0,
            s => object::rd_i32(object::cell(s), shape::slf::CAPACITY),
        }
    }
    each(|p| {
        for array in [false, true] {
            let make = |p: &mut P| {
                let o = if array {
                    object::new_array(p.rt(), 2)
                } else {
                    p.object(p.in_place())
                };
                p.keep(o)
            };
            let objs = [0; 4].map(|_| make(p));
            let ks = [0; 9].map(|_| {
                let k = p.name("#x");
                p.keep(k)
            });
            let all = grown();
            for (j, &k) in ks.iter().enumerate() {
                let old = room(objs[0]);
                for (i, &o) in objs.iter().enumerate() {
                    let before = grown();
                    let did = if i == 0 { FILL } else { HIT };
                    p.def(o, k, int((10 * j + i) as i32), did);
                    // The own add of the first object gives the capacity and the shape.
                    assert_eq!(room(o), room(objs[0]));
                    assert_eq!(shape::shape_of(o), shape::shape_of(objs[0]));
                    if !p.stress {
                        let grew = i > 0 && room(o) > old;
                        assert_eq!(grown() - before, u32::from(grew), "field {j}, object {i}");
                    }
                }
            }
            // Each collection empties the table, but an entry lives up to the next add: some of
            // the adds grow through a case under GC stress too (a collection in the growth).
            assert!(grown() > all, "no add grew through a case");
            for (i, &o) in objs.iter().enumerate() {
                for (j, &k) in ks.iter().enumerate() {
                    let v = int((10 * j + i) as i32);
                    assert_eq!(props::own_get(o, k), Some((v, attr::WRITABLE)));
                }
            }
            // A double does not fit the int32 field of the case: the own operation widens the
            // field and grows the cell. The new case takes a double, with the growth.
            let k = p.name("#y");
            let [a, b, c] = [0; 3].map(|_| make(p));
            let d = Value::number(0.5).to_bits();
            p.def(a, k, int(1), FILL);
            let before = grown();
            p.def(b, k, d, FILL);
            assert_eq!(grown(), before, "a value that does not fit");
            p.def(c, k, d, HIT);
            assert!(p.stress || grown() == before + 1);
            assert_eq!(room(b), room(c));
        }
    });
}

/// U4: a second add and a missing name throw as before, on a site that just hit, and fill
/// nothing.
#[test]
fn a_wrong_access_throws_and_fills_nothing() {
    each(|p| {
        let k = p.name("#x");
        let (o, other) = (p.object(0), p.object(1));
        p.def(o, k, int(1), FILL);
        p.set(o, k, int(1), FILL);
        p.get(o, k, int(1), FILL);
        for _ in 0..3 {
            p.get(o, k, int(1), HIT);
            p.throws("def", &[o, k, int(2)], TWICE);
            p.throws("get", &[other, k], READ);
            p.throws("set", &[other, k, int(2)], WRITE);
            for v in [int(1), UNDEFINED, key(p.rt(), "s"), p.name("#z")] {
                assert!(p.call("get", &[v, k]).is_err());
                assert!(p.call("set", &[v, k, int(1)]).is_err());
                assert!(p.call("def", &[v, k, int(1)]).is_err());
                assert!(p.call("has", &[v, k]).is_err());
            }
        }
        assert_eq!(p.entry(PrivateOp::Define, shape::shape_of(o), k), None);
        p.no_entry(shape::shape_of(other), k);
        p.no_entry(0, k);
        assert_eq!(props::own_get(o, k), Some((int(1), attr::WRITABLE)));
    });
}

/// U5: `#x in o` hits for a present name, through the entry of a load; an absent name is never
/// cached.
#[test]
fn a_private_in_caches_a_present_name_only() {
    each(|p| {
        let k = p.name("#x");
        let (o, other) = (p.object(0), p.object(1));
        p.def(o, k, int(1), FILL);
        p.has(o, k, true, FILL);
        p.has(o, k, true, HIT);
        p.get(o, k, int(1), HIT);
        for _ in 0..3 {
            p.has(other, k, false, MISS);
            p.throws(
                "has",
                &[int(1), k],
                "Cannot use 'in' operator to search for '#x' in 1",
            );
        }
        p.no_entry(shape::shape_of(other), k);
    });
}

/// U6: the private symbol is part of the key. Two names with one description on one object (two
/// evaluations of one class) and one name on two shapes: each site gives each its own value.
#[test]
fn the_symbol_is_part_of_the_key() {
    each(|p| {
        let (a, b) = (p.name("#x"), p.name("#x"));
        let (o, q) = (p.object(0), p.object(2));
        for (i, &o) in [o, q].iter().enumerate() {
            let i = i as i32;
            p.def(o, a, int(10 + i), FILL);
            p.has(o, b, false, MISS);
            p.throws("get", &[o, b], READ);
            p.def(o, b, int(20 + i), FILL);
        }
        for turn in 0..3 {
            let want = if turn == 0 { FILL } else { HIT };
            for (i, &o) in [o, q].iter().enumerate() {
                let i = i as i32 + 100 * turn;
                let j = if turn == 0 { i } else { i - 100 };
                p.get(o, a, int(10 + j), want);
                p.get(o, b, int(20 + j), want);
                p.set(o, a, int(10 + i), want);
                p.set(o, b, int(20 + i), want);
            }
        }
    });
}

/// U7: every GC empties the private entries; the next access is right and fills again.
#[test]
fn every_gc_empties_the_private_entries() {
    each(|p| {
        let k = p.name("#x");
        let (o, q) = (p.object(0), p.object(0));
        let from = shape::shape_of(o);
        p.def(o, k, int(1), FILL);
        p.set(o, k, int(2), FILL);
        p.get(o, k, int(2), FILL);
        p.t.collect();
        assert_eq!(p.rt().stub_cache.len(), 0);
        p.no_entry(shape::shape_of(o), k);
        p.no_entry(from, k);
        p.get(o, k, int(2), FILL);
        p.set(o, k, int(3), FILL);
        p.def(q, k, int(4), FILL);
        p.get(q, k, int(4), HIT);
        p.get(o, k, int(3), HIT);
    });
}

/// Makes entries of each operation for a shape that no other object has. Returns the masked
/// addresses of the symbol, the object, its shape and the ADD cell, and a weak handle of each.
#[inline(never)]
fn made_private_entries(p: &mut P) -> ([usize; 4], [ep9_heap::WeakHandle; 4]) {
    let k = p.name("#lone");
    let o = p.object(0);
    let lone = key(p.rt(), "lone");
    props::own_define(p.rt(), o, lone, int(0), attr::DEFAULT);
    let from = shape::shape_of(o);
    p.def(o, k, int(1), FILL);
    p.set(o, k, int(2), FILL);
    p.get(o, k, int(2), FILL);
    let add = p.entry(PrivateOp::Define, from, k).expect("a define entry");
    let cells = [k, o, shape::shape_of(o), add];
    (
        cells.map(|c| black_box(c as usize) ^ MASK),
        cells.map(|c| p.rt().heap.new_weak(val(c))),
    )
}

/// U8: an entry keeps nothing alive: the symbol, the object, the shape and the ADD cell die.
#[test]
fn a_private_entry_keeps_nothing_alive() {
    each(|p| {
        if p.stress {
            return; // one collection after `made_private_entries` is the check
        }
        let ((dead, weak), pad_low) = below_a_pad(|| made_private_entries(p));
        collect_after_a_pad(&mut p.t, pad_low, &dead);
        assert_eq!(p.rt().stub_cache.len(), 0);
        for (i, h) in weak.into_iter().enumerate() {
            assert!(p.rt().heap.weak(h).is_none(), "cell {i} is alive");
            p.rt().heap.drop_weak(h);
        }
    });
}

/// U9: receivers and adds that have no case: a proxy and a dictionary-mode object (no entry at
/// all); a prototype-mode object, a FUNCTION and an add that names a function (no define
/// entry). The results are right each time.
#[test]
fn receivers_and_adds_with_no_case() {
    each(|p| {
        let k = p.name("#x");
        let (target, handler) = (p.object(0), p.object(0));
        let px = proxy::proxy_create(&mut p.t.iso.cx, target, handler).unwrap();
        let dict = p.object(3);
        let p0 = key(p.rt(), "p0");
        assert!(props::own_delete(p.rt(), dict, p0).is_some());
        props::to_dictionary(p.rt(), dict);
        assert!(shape::is_dictionary(shape::shape_of(dict)));
        for o in [px, dict] {
            let from = shape::shape_of(o);
            p.def(o, k, int(1), MISS);
            for i in 0..3 {
                p.set(o, k, int(i), MISS);
                p.get(o, k, int(i), MISS);
                p.has(o, k, true, MISS);
            }
            p.no_entry(from, k);
            p.no_entry(shape::shape_of(o), k);
        }
        p.has(target, k, false, MISS);
        // A prototype, and a function.
        let proto = p.object(1);
        let child = object::new_object(p.rt(), proto);
        assert!(shape::is_prototype_object(proto));
        let f = method(p.rt(), "f");
        for o in [proto, f] {
            let from = shape::shape_of(o);
            p.def(o, k, int(1), MISS);
            assert_eq!(p.entry(PrivateOp::Define, from, k), None);
            p.get(o, k, int(1), FILL);
            p.get(o, k, int(1), HIT);
            // The next add gives the object another shape.
            let k2 = p.name("#y");
            p.def(o, k2, int(2), MISS);
            p.get(o, k, int(1), FILL);
            p.get(o, k2, int(2), FILL);
        }
        p.throws("get", &[child, k], READ);
        // SetFunctionName (flags 0x03) takes no case and makes none, also where the same add with
        // flags 0x02 has one, which hits just before.
        let first = p.object(2);
        let from = shape::shape_of(first);
        p.def(first, k, int(0), FILL);
        for i in 0..3 {
            let (o, q) = (p.object(2), p.object(2));
            p.def(q, k, int(i), HIT);
            let h = p.entry(PrivateOp::Define, from, k);
            p.did("defName", &[o, k, int(i)], Ok(int(i)), MISS);
            assert_eq!(p.entry(PrivateOp::Define, from, k), h);
            assert_eq!(shape::shape_of(o), shape::shape_of(q));
            p.get(o, k, int(i), if i == 0 { FILL } else { HIT });
        }
    });
}

/// U10: a private operation and a named one never answer each other, also for one ShapeId and
/// one name word. The entries of one region that share both indices are in two slots at most, so
/// a probe finds its own entry or none.
#[test]
fn private_and_named_operations_have_their_own_entries() {
    each(|p| {
        let (o, w) = (p.object(0), p.name("#x"));
        let id = shape::shape_of(o) as u32;
        let rt = p.rt();
        stub_cache::flush_for_test(rt);
        let named = |op| stub_cache::peek(rt, op, id, w);
        let private = |op| stub_cache::peek_private(rt, op, id, w);
        stub_cache::insert_rt(rt, Op::Load, id, w, int(1));
        assert_eq!(private(PrivateOp::Load), None);
        stub_cache::insert_private(rt, PrivateOp::Load, id, w, int(4));
        for _ in 0..3 {
            // Each find swaps its entry into the primary one.
            assert_eq!(stub_cache::probe_full(rt, Op::Load, id, w), Some(int(1)));
            let found = stub_cache::find_private(rt, PrivateOp::Load, id, w);
            assert_eq!(found, Some(int(4)));
        }
        let mut last = [None, None];
        for turn in 0..3 {
            for (code, named_op, private_op) in [
                (2, Some(Op::Store), None),
                (5, None, Some(PrivateOp::Store)),
                (3, Some(Op::Define), None),
                (6, None, Some(PrivateOp::Define)),
            ] {
                let h = int(100 * turn + code);
                match (named_op, private_op) {
                    (Some(op), _) => stub_cache::insert_rt(rt, op, id, w, h),
                    (_, Some(op)) => stub_cache::insert_private(rt, op, id, w, h),
                    _ => unreachable!(),
                }
                last = [last[1], Some(h)];
                let all = [
                    (2, named(Op::Store)),
                    (3, named(Op::Define)),
                    (5, private(PrivateOp::Store)),
                    (6, private(PrivateOp::Define)),
                ];
                let mut found = 0;
                for (c, got) in all {
                    let Some(h) = got else { continue };
                    found += 1;
                    assert!(
                        last.contains(&Some(h)),
                        "operation {c} gives an old handler"
                    );
                    assert_eq!(crate::frame::int32_of(h) % 100, c);
                }
                assert_eq!(found, last.iter().flatten().count());
            }
        }
        // The load entries are in the other region.
        assert_eq!(named(Op::Load), Some(int(1)));
        assert_eq!(private(PrivateOp::Load), Some(int(4)));
        // The handlers are no real ones.
        stub_cache::flush_for_test(rt);
        assert_eq!(rt.stub_cache.len(), 0);
    });
}

/// U11: a non-extensible object takes no private element, also with an entry for the shape it
/// had before; its present elements still read and write. Those of a locked fast shape have entries,
/// those of a dictionary (an Array) none.
#[test]
fn a_non_extensible_object_throws_as_before() {
    each(|p| {
        let k = p.name("#x");
        for array in [false, true] {
            let [sibling, o, late] = [0; 3].map(|_| {
                if array {
                    object::new_array(p.rt(), 2)
                } else {
                    p.object(1)
                }
            });
            p.def(sibling, k, int(0), FILL);
            // The first named property of an Array makes its SLOTS cell (U15).
            p.def(o, k, int(1), HIT);
            assert!(property::prevent_extensions(p.rt(), late));
            assert!(property::prevent_extensions(p.rt(), o));
            for i in 0..3 {
                p.throws("def", &[late, k, int(1)], FIXED);
                p.has(late, k, false, MISS);
                p.throws("def", &[o, k, int(1)], TWICE);
                let how = match (array, i) {
                    (true, _) => MISS,
                    (_, 0) => FILL,
                    _ => HIT,
                };
                p.set(o, k, int(i), how);
                p.get(o, k, int(i), how);
            }
            if array {
                p.no_entry(shape::shape_of(o), k);
            }
            p.no_entry(shape::shape_of(late), k);
        }
    });
}

/// One seeded run of [`the_cached_path_and_the_own_path_agree`]: `steps` random accesses on 16
/// new objects with the names `ks` and the values `vs`; `flush`: the cache is emptied before
/// each step. The result of each step, and the objects.
fn random_run(p: &mut P, ks: &[u64], vs: &[u64], steps: u32, flush: bool) -> (Vec<Res>, Vec<u64>) {
    let proto = object_prototype(p.rt());
    let objs: Vec<u64> = (0..16)
        .map(|i| {
            let o = match i % 8 {
                0 | 1 => p.object(0),
                2 | 6 => p.object(1),
                3 => p.object(p.in_place()),
                4 => object::new_array(p.rt(), 2),
                5 => method(p.rt(), "f"),
                _ => object::new_object(p.rt(), proto),
            };
            p.keep(o);
            if i % 8 == 6 {
                object::new_object(p.rt(), o);
                assert!(shape::is_prototype_object(o));
            }
            o
        })
        .collect();
    let mut x = 0x9E37_79B9_u32;
    let mut out = Vec::new();
    for step in 0..steps {
        if step == steps / 2 {
            let p0 = key(p.rt(), "p0");
            props::own_define(p.rt(), objs[7], p0, int(1), attr::DEFAULT);
            assert!(props::own_delete(p.rt(), objs[3], p0).is_some());
            assert!(property::prevent_extensions(p.rt(), objs[8]));
        }
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let (o, k) = (objs[(x & 15) as usize], ks[(x >> 4) as usize % ks.len()]);
        let v = vs[(x >> 12) as usize % vs.len()];
        if flush {
            stub_cache::flush_for_test(p.rt());
        }
        out.push(match (x >> 20) & 7 {
            0..=2 => p.call("get", &[o, k]),
            3 | 4 => p.call("set", &[o, k, v]),
            5 | 6 => p.call("def", &[o, k, v]),
            _ => p.call("has", &[o, k]),
        });
    }
    (out, objs)
}

/// U12: a seeded run with the cache, and the same run with an empty cache before each step:
/// equal results, equal elements and equal shapes.
#[test]
fn the_cached_path_and_the_own_path_agree() {
    each(|p| {
        let steps = if p.stress { 150 } else { 2000 };
        let ks: Vec<u64> = (0..6)
            .map(|i| {
                let k = p.name(&format!("#k{i}"));
                p.keep(k)
            })
            .collect();
        let text = key(p.rt(), "text");
        p.keep(text);
        let vs = [int(1), int(-7), Value::number(2.5).to_bits(), text, TRUE];
        let hits =
            || [Access::Load, Access::Store, Access::Define, Access::Has].map(|a| counts::of(a).0);
        let h0 = hits();
        let (cached, a) = random_run(p, &ks, &vs, steps, false);
        let h1 = hits();
        let (own, b) = random_run(p, &ks, &vs, steps, true);
        let h2 = hits();
        assert_eq!(h1, h2, "a hit on an empty cache");
        if !p.stress {
            for i in 0..4 {
                assert!(h1[i] > h0[i], "access {i} never hit");
            }
        }
        for (i, (c, w)) in cached.iter().zip(&own).enumerate() {
            assert_eq!(c, w, "step {i}");
        }
        for (i, (&x, &y)) in a.iter().zip(&b).enumerate() {
            let (s, t) = (shape::shape_of(x), shape::shape_of(y));
            let shared = |s| !shape::is_dictionary(s) && shape::flags(s) & shape::flag::UNIQUE == 0;
            assert_eq!((shared(s), shape::count(s)), (shared(t), shape::count(t)));
            assert!(s == t || !shared(s), "object {i}: 2 shapes");
            shape::check(p.rt(), s).unwrap();
            for &k in &ks {
                assert_eq!(props::own_get(x, k), props::own_get(y, k), "object {i}");
            }
        }
    });
}

/// The hits of the fast and cold bodies on this thread; every other hit is one of a runtime call.
fn probes() -> u64 {
    counts::PROBES.with(|c| c.get()) + fast()
}

/// The hits of the `GetKeyedProperty` fast body on this thread.
fn fast() -> u64 {
    counts::FAST.with(|c| c.get())
}

/// U13: with an entry in the primary table, each keyed body gives the result with no runtime
/// call, also in a `Wide` form. A case in the victim entry is for the runtime call, which moves it
/// to the primary one. Other keys on the same receiver take the generic operation.
#[test]
fn the_keyed_cold_bodies_hit_with_no_runtime_call() {
    for name in &FNS[5..] {
        let code = function(name).0;
        let ldar = Opcode::Ldar.info().size(OperandScale::Single);
        assert_eq!(code.bytecode()[0], Opcode::Ldar as u8);
        assert_eq!(code.bytecode()[ldar], Opcode::Wide as u8, "{name}");
    }
    each(|p| {
        for wide in ["", "Wide"] {
            let k = p.name("#x");
            let (o, q) = (p.object(1), p.object(1));
            p.def(o, k, int(1), FILL);
            p.set(o, k, int(2), FILL);
            p.get(o, k, int(2), FILL);
            let n = probes();
            for (i, (op, args, want)) in [
                ("def", &[q, k, int(7)][..], int(7)),
                ("set", &[q, k, int(8)], int(8)),
                ("get", &[q, k], int(8)),
                ("has", &[q, k], TRUE),
            ]
            .into_iter()
            .enumerate()
            {
                p.did(&format!("{op}{wide}"), args, Ok(want), HIT);
                assert!(p.stress || probes() == n + i as u64 + 1, "{op}{wide}");
            }
            // Another case takes the primary entry of the load.
            let id = shape::shape_of(q) as u32;
            stub_cache::insert_rt(p.rt(), Op::Load, id, k, int(0));
            let (get, n) = (format!("get{wide}"), probes());
            p.did(&get, &[q, k], Ok(int(8)), HIT);
            assert!(p.stress || probes() == n, "a victim entry in a cold body");
            p.did(&get, &[q, k], Ok(int(8)), HIT);
            assert!(p.stress || probes() == n + 1, "the swap");
            // A public name and a public symbol.
            let n = probes();
            let (p0, sym) = (key(p.rt(), "p0"), symbol::new_symbol(p.rt(), UNDEFINED));
            // An own public name has a load case too, from the walk (U17).
            p.did(&get, &[q, p0], Ok(int(0)), FILL);
            p.did(&get, &[q, sym], Ok(UNDEFINED), NONE);
            p.did(&format!("set{wide}"), &[q, sym, int(3)], Ok(int(3)), NONE);
            p.did(&format!("has{wide}"), &[q, sym], Ok(TRUE), NONE);
            // An own public symbol has a load case too, from the walk (U16).
            p.did(&get, &[q, sym], Ok(int(3)), FILL);
            assert_eq!(probes(), n);
        }
    });
}

/// The keyed profile bits of a private site whose accesses all hit in its cold body: the bits
/// are cleared after the fills, and each hit must give `want` again.
fn profile_bits(p: &mut P, want: u32) {
    let k = p.name("#x");
    let (o, q) = (p.object(1), p.object(1));
    p.def(o, k, int(1), FILL);
    p.set(o, k, int(2), FILL);
    p.get(o, k, int(2), FILL);
    p.has(o, k, true, HIT);
    for (op, args) in [
        ("def", &[q, k, int(7)][..]),
        ("set", &[q, k, int(8)]),
        ("get", &[q, k]),
        ("has", &[q, k]),
    ] {
        let i = FNS.iter().position(|&f| f == op).unwrap();
        let (v, slot) = (p.t.vector(i), function(op).1);
        let off = fv::SLOTS + fv::SLOT_SIZE * slot as usize + fv::VALUE;
        // An int32 is not a cell: no barrier (E1).
        object::init(object::cell(v), off, int(0));
        let n = probes();
        assert!(p.call(op, args).is_ok());
        assert!(p.stress || probes() == n + 1, "{op}: no hit");
        let bits = feedback::value(p.t.vector(i), slot);
        assert!(val(bits).is_int32());
        assert_eq!(bits as u32, want, "{op}");
        assert_eq!(feedback::key(p.t.vector(i), slot), UNDEFINED, "{op}");
    }
}

/// U14: a hit in a cold body records the same keyed bits as the generic operation (the record
/// runs before the probe), and leaves the key half alone; an `ics_only` table records nothing.
#[test]
fn a_cold_body_hit_keeps_the_keyed_profile_bits() {
    each_with(Feedback::FULL, |p| {
        profile_bits(p, keyed::SYMBOL | keyed::OBJECT);
    });
    each_with(Feedback::ICS_ONLY, |p| profile_bits(p, 0));
}

/// U15: `GetKeyedProperty` answers a private name in its fast body when the primary entry has the
/// case and the site has nothing new to record: always in an isolate with no type feedback, else
/// from the second access of a kind of receiver on. A name that the object does not have, a value
/// that is no object, a symbol with no case and an empty cache take the cold body.
#[test]
fn the_fast_body_loads_a_private_name() {
    for mode in [Feedback::FULL, Feedback::ICS_ONLY] {
        each_with(mode, |p| {
            let records = crate::exec::records(p.rt());
            let k = p.name("#x");
            let (o, q) = (p.object(1), p.object(1));
            let a = object::new_array(p.rt(), 0);
            for x in [o, q, a] {
                p.def(x, k, int(4), if x == q { HIT } else { FILL });
            }
            // Fills the cases of both shapes from another site, so `get` has no record yet.
            for x in [o, a] {
                p.did("getWide", &[x, k], Ok(int(4)), FILL);
            }
            for (x, hit) in [
                (o, !records),
                (o, true),
                (q, true),
                (a, !records),
                (a, true),
                (q, true),
            ] {
                let n = fast();
                p.get(x, k, int(4), HIT);
                assert!(
                    p.stress || fast() == n + u64::from(hit),
                    "records {records}"
                );
            }
            let n = fast();
            let other = p.name("#y");
            let sym = symbol::new_symbol(p.rt(), UNDEFINED);
            assert!(p.call("get", &[q, other]).is_err());
            assert!(p.call("get", &[int(1), k]).is_err());
            assert_eq!(p.call("get", &[q, sym]), Ok(UNDEFINED));
            stub_cache::flush_for_test(p.rt());
            assert_eq!(p.call("get", &[q, k]), Ok(int(4)));
            assert_eq!(fast(), n);
            // A public symbol: an own data property has a case, an accessor and a deleted
            // property (another shape) have none.
            p.did("set", &[q, sym, int(6)], Ok(int(6)), NONE);
            p.did("get", &[q, sym], Ok(int(6)), FILL);
            p.did("get", &[q, sym], Ok(int(6)), HIT);
            assert!(p.stress || fast() == n + 1);
            props::own_delete(p.rt(), q, sym);
            p.did("get", &[q, sym], Ok(UNDEFINED), NONE);
            assert!(p.stress || fast() == n + 1);
        });
    }
}

/// U16: a public symbol key has a case only as an own data property of a fast shape. On the
/// prototype, missing, as an accessor or in a dictionary it has none, and the load asks no cache
/// again after the fast body. A field with the hole (a lazy key) is no hit.
#[test]
fn a_public_symbol_has_a_case_only_as_an_own_data_property() {
    use crate::frame::HOLE;
    use crate::ic::private::symbol_hit;
    for mode in [Feedback::FULL, Feedback::ICS_ONLY] {
        each_with(mode, |p| {
            let sym = symbol::new_symbol(p.rt(), UNDEFINED);
            let with = |p: &P, v: u64, a: i32| {
                let o = p.object(2);
                props::own_define(p.rt(), o, sym, v, a);
                o
            };
            let proto = with(p, int(1), attr::DEFAULT);
            let below = object::new_object(p.rt(), proto);
            let pair = crate::accessor::new_pair(p.rt(), UNDEFINED, UNDEFINED);
            let accessor = with(p, pair, attr::ACCESSOR | attr::CONFIGURABLE);
            let dictionary = with(p, int(2), attr::DEFAULT);
            props::own_delete(p.rt(), dictionary, key(p.rt(), "p0"));
            props::to_dictionary(p.rt(), dictionary);
            assert!(shape::is_dictionary(shape::shape_of(dictionary)));
            for (x, want) in [
                (below, int(1)),
                (p.object(3), UNDEFINED),
                (accessor, UNDEFINED),
                (dictionary, int(2)),
            ] {
                for f in ["get", "get", "getWide"] {
                    p.did(f, &[x, sym], Ok(want), NONE);
                }
                p.no_entry(shape::shape_of(x), sym);
                assert_eq!(symbol_hit(p.rt(), x, sym), None);
            }
            let (o, q) = (
                with(p, int(3), attr::DEFAULT),
                with(p, int(4), attr::DEFAULT),
            );
            let hole = with(p, HOLE, attr::DEFAULT);
            assert_eq!(shape::shape_of(o), shape::shape_of(hole));
            p.did("get", &[o, sym], Ok(int(3)), FILL);
            p.did("get", &[q, sym], Ok(int(4)), HIT);
            // A `Wide` site has no fast body: it walks, and it does not fill the case again.
            p.did("getWide", &[q, sym], Ok(int(4)), NONE);
            assert!(p.stress || symbol_hit(p.rt(), q, sym) == Some(int(4)));
            assert_eq!(symbol_hit(p.rt(), hole, sym), None);
            black_box([o, q, hole, below, proto]);
        });
    }
}

/// U17: an atom key as an own data property of a fast shape has a case with an operation of its own: a
/// private name or a symbol never finds it. As an accessor, in a dictionary, and as an exotic own
/// property (`length` and an element of an Array) it has none; on the prototype and missing it waits for
/// its turn (U18). A field with the hole is no hit. A delete or an accessor gives the object another
/// shape. A name takes an entry in use only when it is its turn.
#[test]
fn an_atom_key_has_a_case_as_an_own_data_property() {
    use crate::frame::HOLE;
    for mode in [Feedback::FULL, Feedback::ICS_ONLY] {
        each_with(mode, |p| {
            stub_cache::TURNS.set(Some(false));
            let name = key(p.rt(), "a_name");
            let with = |p: &P, v: u64, a: i32| {
                let o = p.object(2);
                props::own_define(p.rt(), o, name, v, a);
                o
            };
            let proto = with(p, int(1), attr::DEFAULT);
            let below = object::new_object(p.rt(), proto);
            let pair = crate::accessor::new_pair(p.rt(), UNDEFINED, UNDEFINED);
            let accessor = with(p, pair, attr::ACCESSOR | attr::CONFIGURABLE);
            let dictionary = with(p, int(2), attr::DEFAULT);
            props::to_dictionary(p.rt(), dictionary);
            props::own_delete(p.rt(), dictionary, key(p.rt(), "p0"));
            let array = object::new_array(p.rt(), 0);
            assert!(object::array_set(p.rt(), array, 0, int(5)));
            let (length, zero) = (key(p.rt(), "length"), key(p.rt(), "0"));
            for (x, k, want) in [
                (below, name, int(1)),
                (p.object(3), name, UNDEFINED),
                (accessor, name, UNDEFINED),
                (dictionary, name, int(2)),
                (array, length, int(1)),
                (array, zero, int(5)),
                (array, name, UNDEFINED),
                (int(7), name, UNDEFINED),
            ] {
                for f in ["get", "get", "getWide"] {
                    p.did(f, &[x, k], Ok(want), NONE);
                }
                if crate::kinds::is_object(x) {
                    assert_eq!(name_case(p.rt(), x, k), UNDEFINED);
                }
            }
            let (o, q) = (
                with(p, int(3), attr::DEFAULT),
                with(p, int(4), attr::DEFAULT),
            );
            let hole = with(p, HOLE, attr::DEFAULT);
            assert_eq!(shape::shape_of(o), shape::shape_of(hole));
            p.did("get", &[o, name], Ok(int(3)), FILL);
            p.did("get", &[q, name], Ok(int(4)), HIT);
            p.did("getWide", &[q, name], Ok(int(4)), HIT);
            let h = name_case(p.rt(), hole, name);
            assert_eq!(own_name_hit(hole, name, h), None);
            let id = shape::shape_of(o) as u32;
            assert_eq!(
                stub_cache::probe_private(p.rt(), PrivateOp::Load, id, name),
                None
            );
            // Another case takes the primary entry: this one is in the victim entry then, which T1 text
            // reads. In T0 it takes its entry back when it is its turn.
            stub_cache::insert_rt(p.rt(), Op::Load, id, name, int(0));
            assert_eq!(name_case(p.rt(), o, name), UNDEFINED);
            p.did("get", &[o, name], Ok(int(3)), MISS);
            assert_eq!(name_case(p.rt(), o, name), UNDEFINED);
            assert_eq!(p.kind_of(o, name), Some(smi::FIELD_IN_OBJECT));
            stub_cache::TURNS.set(Some(true));
            p.did("get", &[o, name], Ok(int(3)), FILL);
            p.did("get", &[o, name], Ok(int(3)), HIT);
            stub_cache::TURNS.set(Some(false));
            props::own_delete(p.rt(), q, name);
            p.did("get", &[q, name], Ok(UNDEFINED), NONE);
            stub_cache::flush_for_test(p.rt());
            p.did("get", &[o, name], Ok(int(3)), FILL);
            stub_cache::TURNS.set(None);
            black_box([o, q, hole, below, proto, array]);
        });
    }
}

/// U18: an atom key that the prototype chain has as a data property, or that no object of it has, gets
/// the case of a named load, under the same guard: each change of the chain ends the case, and a new
/// value of the property does not. No case for an accessor or a dictionary on the chain, for a name that
/// an exotic own property may have, and for an index.
#[test]
fn an_atom_key_has_a_case_on_the_prototype_chain() {
    use crate::ic::hk;
    for mode in [Feedback::FULL, Feedback::ICS_ONLY] {
        each_with(mode, |p| {
            stub_cache::TURNS.set(Some(true));
            let (name, none) = (key(p.rt(), "a_name"), key(p.rt(), "no_name"));
            let add = |p: &P, o: u64, k: u64, v: u64| {
                props::own_define(p.rt(), o, k, v, attr::DEFAULT);
            };
            // Far enough for a field out of line in the holder too.
            for pads in [1, p.in_place() + 2] {
                let top = p.object(pads);
                add(p, top, name, int(1));
                let middle = object::new_object(p.rt(), top);
                let (o, q) = (
                    object::new_object(p.rt(), middle),
                    object::new_object(p.rt(), middle),
                );
                for (k, v, kind) in [
                    (name, int(1), 0x100 | hk::PROTO_LOAD),
                    (none, UNDEFINED, 0x100 | hk::MISSING),
                ] {
                    p.did("get", &[o, k], Ok(v), FILL);
                    assert!(p.stress || p.kind_of(o, k) == Some(kind));
                    for f in ["get", "getWide"] {
                        p.did(f, &[o, k], Ok(v), HIT);
                        p.did(f, &[q, k], Ok(v), HIT);
                    }
                    let h = name_case(p.rt(), o, k);
                    assert_eq!(own_name_hit(o, k, h), None);
                }
                // A new value: the case reads the holder.
                assert!(props::own_replace(p.rt(), top, name, int(2)));
                p.did("get", &[o, name], Ok(int(2)), HIT);
                // A property that hides it, on the way and on the object.
                add(p, middle, name, int(3));
                p.did("get", &[o, name], Ok(int(3)), FILL);
                add(p, o, name, int(4));
                p.did("get", &[o, name], Ok(int(4)), FILL);
                p.did("get", &[q, name], Ok(int(3)), HIT);
                // The missing name comes to be, and goes.
                p.did("get", &[q, none], Ok(UNDEFINED), FILL);
                add(p, top, none, int(5));
                p.did("get", &[q, none], Ok(int(5)), FILL);
                props::own_delete(p.rt(), top, none);
                // (The top is a dictionary now, so what lies behind it has a guard as before.)
                assert_eq!(p.call("get", &[q, none]), Ok(UNDEFINED));
                assert_eq!(p.call("get", &[q, name]), Ok(int(3)));
                black_box([top, middle, o, q]);
            }
            // Its case is in the victim entry: T0 makes a new one.
            let o = object::new_object(p.rt(), object_prototype(p.rt()));
            p.did("get", &[o, none], Ok(UNDEFINED), FILL);
            let id = shape::shape_of(o) as u32;
            stub_cache::insert_rt(p.rt(), Op::Load, id, none, int(0));
            assert_eq!(name_case(p.rt(), o, none), UNDEFINED);
            assert!(p.stress || p.kind_of(o, none) == Some(0x100 | hk::MISSING));
            p.did("get", &[o, none], Ok(UNDEFINED), FILL);
            p.did("get", &[o, none], Ok(UNDEFINED), HIT);
            // No case.
            let getter = p.object(1);
            let pair = crate::accessor::new_pair(p.rt(), UNDEFINED, UNDEFINED);
            props::own_define(
                p.rt(),
                getter,
                name,
                pair,
                attr::ACCESSOR | attr::CONFIGURABLE,
            );
            let table = p.object(2);
            add(p, table, name, int(6));
            props::to_dictionary(p.rt(), table);
            props::own_delete(p.rt(), table, key(p.rt(), "p0"));
            let array = object::new_array(p.rt(), 0);
            for (x, k, want) in [
                (object::new_object(p.rt(), getter), name, UNDEFINED),
                (object::new_object(p.rt(), table), name, int(6)),
                (table, none, UNDEFINED),
                (array, key(p.rt(), "length"), int(0)),
                (array, key(p.rt(), "0"), UNDEFINED),
                (p.object(1), key(p.rt(), "7"), UNDEFINED),
            ] {
                for f in ["get", "getWide"] {
                    p.did(f, &[x, k], Ok(want), NONE);
                    assert_eq!(name_case(p.rt(), x, k), UNDEFINED);
                }
            }
            stub_cache::TURNS.set(None);
            black_box([o, getter, table, array]);
        });
    }
}

/// U19: which misses write a case. An own name takes an empty entry at once. A missing name comes about 1
/// time in 32, in an order that gives each name of a loop its turn, also with 32 names.
#[test]
fn a_miss_writes_a_case_only_in_its_turn() {
    each_with(Feedback::FULL, |p| {
        let o = p.object(3);
        p.did("get", &[o, key(p.rt(), "p1")], Ok(int(1)), FILL);
        if p.stress {
            return;
        }
        let names: Vec<u64> = (0..32)
            .map(|i| {
                let k = key(p.rt(), &format!("none{i}"));
                p.keep(k)
            })
            .collect();
        let (_, _, before) = counts::of(Access::Load);
        for _ in 0..400 {
            for &k in &names {
                assert_eq!(p.call("get", &[o, k]), Ok(UNDEFINED));
            }
        }
        assert!(names.iter().all(|&k| p.kind_of(o, k).is_some()));
        // Each name that has its case misses no more, but for 2 names in 1 entry.
        let fills = counts::of(Access::Load).2 - before;
        assert!((32..96).contains(&fills), "{fills}");
        // The misses alone: the table is emptied before each load. The turns come to other names each
        // round.
        let (mut fills, mut turns) = (0, 0u32);
        for i in 0..4096 {
            stub_cache::flush_for_test(p.rt());
            assert_eq!(p.call("get", &[o, names[i % 32]]), Ok(UNDEFINED));
            let filled = u32::from(p.kind_of(o, names[i % 32]).is_some());
            fills += filled;
            turns |= filled << (i % 32);
        }
        assert!((90..170).contains(&fills), "{fills}");
        assert!(turns.count_ones() > 20, "{turns:#x}");
    });
}

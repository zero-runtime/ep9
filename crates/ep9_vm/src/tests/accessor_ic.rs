//! Tests of the accessor ICs (`ic.rs` IC_HANDLER kinds 9 GETTER, 10 SETTER) and the
//! dictionary-holder handler (11 PROTO_DICT_LOAD) (M6-P1 ACCIC; the H17 "Accessor ICs" part and
//! the H17 Dictionary v1 holder part; plan v11 V11-D17): own and inherited getters and setters,
//! a replaced pair, a holder that turns dictionary, a validity-cell pop, GC with a cached weak
//! holder, the cold hits through `super`, and a store that calls the setter every time after a
//! GETTER case is warm (MODES-CHECK-w24 MC-w24-8) under every preset this build runs.
//!
//! The harness is `tests::ic` (`T`, one site per function, every dispatch expansion, with and
//! without GC stress, eager feedback). Getters and setters are host functions that count their
//! calls ([`calls`]); [`ic::COLD_HITS`] counts the cold hits, so a test can tell a cached case
//! from the generic path.

use core::cell::Cell;
use std::hint::black_box;

use ep9_bytecode::{
    FeedbackSlotKind, FunctionBuilder, FunctionCode, FunctionFlags, FunctionId, ScopeId, ScopeKind,
    VariableMode,
};

use super::ic::{
    MASK, SLOT, Site, T, below_a_pad, collect_after_a_pad, each, int, key, object_prototype,
    object_with, own,
};
use super::{Asm, meta, unit, unit_with_scopes};
use crate::accessor;
use crate::call;
use crate::feedback;
use crate::frame::UNDEFINED;
use crate::ic::{self, KEY_STRING, State, hk, smi};
use crate::object::{self, attr};
use crate::props;
use crate::realm;
use crate::runtime::{Root, Runtime};
use crate::shape;
use crate::symbol;
use crate::validity;
use crate::{Args, Cx, ExecOptions, Feedback, HostFn, Isolate, IsolateConfig, JsResult, Local};

/// The kinds [`ic::describe_handler`] gives for these IC_HANDLER cells.
const GETTER: i32 = hk::GETTER | 0x100;
const SETTER: i32 = hk::SETTER | 0x100;
const PROTO_DICT_LOAD: i32 = hk::PROTO_DICT_LOAD | 0x100;
const PROTO_LOAD: i32 = hk::PROTO_LOAD | 0x100;
const MISSING: i32 = hk::MISSING | 0x100;

// ---- host accessors that count their calls ------------------------------------------------------

thread_local! {
    /// Calls of [`get_this`], [`get_two`] and [`set_record`].
    static CALLS: [Cell<u32>; 3] = const { [const { Cell::new(0) }; 3] };
}

fn bump(i: usize) {
    CALLS.with(|c| c[i].set(c[i].get() + 1));
}

/// The calls of [`get_this`] (0), [`get_two`] (1) and [`set_record`] (2).
fn calls() -> [u32; 3] {
    CALLS.with(|c| [c[0].get(), c[1].get(), c[2].get()])
}

/// The cold hits so far ([`ic::cold_load`], [`ic::cold_setter`]).
fn cold() -> u32 {
    ic::COLD_HITS.with(Cell::get)
}

/// The getter cases so far that the handler of the load found itself (`ic::setter::getter_front`).
fn in_handler() -> u32 {
    ic::setter::GETTER_FRONT.with(Cell::get)
}

/// Clears the call and hit counters.
fn reset() {
    CALLS.with(|c| c.iter().for_each(|x| x.set(0)));
    ic::COLD_HITS.with(|c| c.set(0));
    ic::setter::GETTER_FRONT.with(|c| c.set(0));
}

/// A getter: `return this`.
fn get_this<'s>(_: &mut Cx<'s>, this: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    bump(0);
    Ok(this)
}

/// A getter: `return 2`.
fn get_two<'s>(_: &mut Cx<'s>, _: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    bump(1);
    Ok(Local::int32(2))
}

/// A setter: the globals `seenThis` and `seenArg` get its receiver and its argument.
fn set_record<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    bump(2);
    let g = cx.global();
    cx.set(g, "seenThis", this, true)?;
    cx.set(g, "seenArg", args.get(0), true)?;
    Ok(Local::undefined())
}

fn host(rt: &Runtime, f: HostFn, name: &str) -> u64 {
    realm::new_host_function(rt, f, name, 0, false)
}

/// Defines (or redefines) the accessor `name` {get, set, enumerable, configurable} of `o`
/// with a new pair. GC point: `get` and `set` live in Rust locals.
fn define_accessor(rt: &Runtime, o: u64, name: &str, get: u64, set: u64) {
    let pair = accessor::new_pair(rt, get, set);
    let a = attr::ACCESSOR | attr::ENUMERABLE | attr::CONFIGURABLE;
    props::own_define(rt, o, key(rt, name), pair, a);
}

/// The globals the setter wrote: (`seenThis`, `seenArg`).
fn seen(t: &T) -> (u64, u64) {
    let g = |n| t.iso.global_raw(n).expect("a setter ran").to_bits();
    (g("seenThis"), g("seenArg"))
}

fn shape_of(o: u64) -> u64 {
    shape::shape_of(o)
}

// ---- getters -----------------------------------------------------------------------------------

#[test]
fn an_own_getter_is_a_getter_case_that_reads_each_receivers_pair() {
    each(|c| {
        let mut t = T::new(c, &[Site::Get("x")]);
        reset();
        let p = object_prototype(t.rt());
        let (ga, gb) = (host(t.rt(), get_this, "ga"), host(t.rt(), get_two, "gb"));
        // Two objects of one shape with two pairs (`shape::add` reuses the transition).
        let a = object::new_object(t.rt(), p);
        define_accessor(t.rt(), a, "x", ga, UNDEFINED);
        let b = object::new_object(t.rt(), p);
        define_accessor(t.rt(), b, "x", gb, UNDEFINED);
        let s = shape_of(a);
        assert_eq!(shape_of(b), s);
        // The miss runs the generic load and records an own GETTER case.
        assert_eq!(t.ok(0, a, UNDEFINED), a);
        assert_eq!(cold(), 0);
        let (kind, chain, holder, loc) = t.describe(0, s).unwrap();
        assert_eq!((kind, chain, holder), (GETTER, int(0), UNDEFINED));
        assert_eq!(loc & smi::KIND_MASK, smi::FIELD_IN_OBJECT);
        // Cold hits: each receiver's own pair, with the receiver as `this`.
        for _ in 0..3 {
            assert_eq!(t.ok(0, a, UNDEFINED), a);
            assert_eq!(t.ok(0, b, UNDEFINED), int(2));
        }
        assert_eq!((cold(), in_handler()), (6, 6));
        assert_eq!(calls(), [4, 3, 0]);
        assert_eq!(t.state(0), State::Monomorphic);
        // A pair with no getter gives undefined and calls nothing.
        let set = host(t.rt(), set_record, "s");
        let d = object::new_object(t.rt(), p);
        define_accessor(t.rt(), d, "x", UNDEFINED, set);
        assert_eq!(shape_of(d), s);
        assert_eq!(t.ok(0, d, UNDEFINED), UNDEFINED);
        assert_eq!(cold(), 7);
        assert_eq!(calls(), [4, 3, 0]);
        // A data `x` in another shape is a second case; the GETTER case stays.
        let e = object_with(t.rt(), p, &[("x", int(5))]);
        assert_eq!(t.ok(0, e, UNDEFINED), int(5));
        assert_eq!(t.ok(0, e, UNDEFINED), int(5));
        assert_eq!(t.state(0), State::Polymorphic(2));
        assert_eq!(t.kind(0, s), Some(GETTER));
        assert_eq!(t.ok(0, b, UNDEFINED), int(2));
        // The entry of the polymorphic slot is found in the handler too.
        assert_eq!((cold(), in_handler()), (8, 8));
        t.collect();
        assert_eq!(t.ok(0, a, UNDEFINED), a);
    });
}

#[test]
fn an_inherited_getter_keeps_the_holder_and_the_chains_cell() {
    each(|c| {
        let mut t = T::new(c, &[Site::Get("x")]);
        reset();
        let op = object_prototype(t.rt());
        let ga = host(t.rt(), get_this, "ga");
        let h = object_with(t.rt(), op, &[("pad", int(0))]);
        define_accessor(t.rt(), h, "x", ga, UNDEFINED);
        let o = object_with(t.rt(), h, &[("a", int(1))]);
        let o2 = object_with(t.rt(), h, &[("a", int(2))]);
        assert_eq!(shape_of(o), shape_of(o2));
        assert_eq!(t.ok(0, o, UNDEFINED), o);
        let (kind, chain, holder, loc) = t.describe(0, shape_of(o)).unwrap();
        assert_eq!((kind, holder), (GETTER, h));
        assert!(validity::is_valid(chain));
        assert_eq!(loc & smi::KIND_MASK, smi::FIELD_IN_OBJECT);
        // The getter gets each receiver, not the holder.
        assert_eq!(t.ok(0, o2, UNDEFINED), o2);
        assert_eq!(t.ok(0, o, UNDEFINED), o);
        assert_eq!((cold(), calls()[0]), (2, 3));
        // A GC keeps the case: the holder is alive (the receivers' chain), so +24 still names it.
        t.collect();
        assert_eq!(t.describe(0, shape_of(o)).unwrap().2, h);
        assert_eq!(t.ok(0, o, UNDEFINED), o);
        assert_eq!((cold(), calls()[0]), (3, 4));
        // A value store elsewhere on the chain is no change: the case still hits.
        props::own_replace(t.rt(), h, key(t.rt(), "pad"), int(9));
        assert_eq!(t.ok(0, o, UNDEFINED), o);
        assert_eq!(cold(), 4);
    });
}

#[test]
fn a_string_receiver_calls_an_inherited_getter_of_string_prototype() {
    each(|c| {
        let mut t = T::new(c, &[Site::Get("icLen2")]);
        reset();
        let sp = t.rt().root(Root::StringPrototype);
        let ga = host(t.rt(), get_this, "ga");
        define_accessor(t.rt(), sp, "icLen2", ga, UNDEFINED);
        let s = crate::string::new_string(t.rt(), "abc");
        assert_eq!(t.ok(0, s, UNDEFINED), s);
        assert_eq!(t.kind(0, KEY_STRING), Some(GETTER));
        assert_eq!(t.ok(0, s, UNDEFINED), s);
        assert_eq!((cold(), calls()[0]), (1, 2));
        // A symbol has ShapeId 0 too: it takes the generic path (Symbol.prototype has no
        // `icLen2`).
        let sym = crate::symbol::new_symbol(t.rt(), UNDEFINED);
        assert_eq!(t.ok(0, sym, UNDEFINED), UNDEFINED);
        assert_eq!(cold(), 1);
    });
}

// ---- setters -----------------------------------------------------------------------------------

#[test]
fn own_and_inherited_setters_are_setter_cases_that_call_the_setter() {
    each(|c| {
        let mut t = T::new(c, &[Site::Set("x", false), Site::Set("y", true)]);
        reset();
        let op = object_prototype(t.rt());
        let set = host(t.rt(), set_record, "set");
        // Own: `x` on the receiver.
        let a = object::new_object(t.rt(), op);
        define_accessor(t.rt(), a, "x", UNDEFINED, set);
        t.ok(0, a, int(7));
        assert_eq!(seen(&t), (a, int(7)));
        let (kind, chain, holder, _) = t.describe(0, shape_of(a)).unwrap();
        assert_eq!((kind, chain, holder), (SETTER, int(0), UNDEFINED));
        t.ok(0, a, int(8));
        assert_eq!(seen(&t), (a, int(8)));
        assert_eq!((cold(), calls()[2]), (1, 2));
        // The store calls the setter and adds nothing: the receiver keeps its shape.
        assert_eq!(props::own_count(a), 1);
        // Inherited (strict site): `y` on the holder.
        let h = object_with(t.rt(), op, &[("pad", int(0))]);
        define_accessor(t.rt(), h, "y", UNDEFINED, set);
        let o = object_with(t.rt(), h, &[("b", int(1))]);
        t.ok(1, o, int(10));
        assert_eq!(seen(&t), (o, int(10)));
        let (kind, chain, holder, _) = t.describe(1, shape_of(o)).unwrap();
        assert_eq!((kind, holder), (SETTER, h));
        assert!(validity::is_valid(chain));
        t.ok(1, o, int(11));
        assert_eq!(seen(&t), (o, int(11)));
        assert_eq!((cold(), calls()[2]), (2, 4));
        assert_eq!(own(t.rt(), o, "y"), None);
    });
}

#[test]
fn a_setter_case_with_no_setter_takes_the_generic_store() {
    each(|c| {
        let mut t = T::new(c, &[Site::Set("x", false), Site::Set("x", true)]);
        reset();
        let op = object_prototype(t.rt());
        let ga = host(t.rt(), get_two, "ga");
        let o = object::new_object(t.rt(), op);
        define_accessor(t.rt(), o, "x", ga, UNDEFINED);
        // Sloppy: the store fails quietly, every time; strict: a TypeError, every time.
        // A store that throws records nothing, so only the sloppy site has a case.
        for _ in 0..3 {
            t.ok(0, o, int(1));
            t.throws(1, o, int(1), "TypeError");
        }
        assert_eq!(t.kind(0, shape_of(o)), Some(SETTER));
        assert_eq!(t.kind(1, shape_of(o)), None);
        // The cold body knew the case: it ran the generic store and made no new handler.
        let h = t.handler(0, shape_of(o));
        t.ok(0, o, int(1));
        assert_eq!(t.handler(0, shape_of(o)), h);
        assert_eq!(cold(), 3);
        assert_eq!(calls(), [0, 0, 0]);
        assert_eq!(own(t.rt(), o, "x").map(accessor::is_pair), Some(true));
    });
}

// ---- MC-w24-8: a store to an accessor calls the setter every time ------------------------------

/// The function `f<i>` of [`preset_program`]: `return a.x` (`store` false) or `a.x = b`
/// (sloppy). `f2` returns undefined after it, so no code reads the value of its store.
fn site_function(i: usize, store: bool) -> FunctionCode {
    let mut m = meta(&format!("f{i}"), 2, 0, 0, 0);
    m.flags = FunctionFlags::SIMPLE_PARAMETERS;
    let mut b = FunctionBuilder::new(m);
    let (a, x) = (b.parameter(0), b.parameter(1));
    let kind = if store {
        FeedbackSlotKind::StoreNamed
    } else {
        FeedbackSlotKind::LoadNamed
    };
    let s = b.feedback_slot(kind);
    assert_eq!(s.index(), SLOT as usize);
    let k = b.string_constant("x");
    if store {
        b.ldar(x).set_named_property(a, k, s);
    } else {
        b.get_named_property(a, k, s);
    }
    if i == 2 {
        b.lda_undefined();
    }
    b.return_();
    b.finish().unwrap()
}

/// The script of `tests::ic` for the sites `f0`: `return a.x`, `f1`: `a.x = b`, run in an
/// isolate with the options `exec`.
fn preset_t(c: IsolateConfig, exec: ExecOptions) -> T {
    let mut s = Asm::script(0);
    for i in 0..2 {
        let k = s.b.function_constant(FunctionId(i as u32 + 1));
        s.b.create_closure(k, s.closure, 0);
        s.sta_global(&format!("f{i}"));
    }
    s.b.lda_undefined().return_();
    let fns = vec![s.finish(), site_function(0, false), site_function(1, true)];
    let mut iso = Isolate::new_with(c, exec).unwrap();
    iso.with_cx_checkpoint(|cx| cx.run_script(unit("", fns), "accessor_ic.js").map(|_| ()))
        .unwrap();
    T { iso }
}

/// MODES-CHECK-w24 MC-w24-8 (V8 64b57c27d1 "Do not use cached accessor properties for
/// stores"): after a load site warmed a GETTER case of `x`, every store to `x` calls the
/// setter, with the receiver and the stored value, under the JIT preset (when the build has
/// it) and the jitless preset with either feedback mode. The two sites keep their own kinds.
#[test]
fn a_store_calls_the_setter_every_time_after_a_getter_case_is_warm() {
    let mut presets = vec![
        ExecOptions::jitless(),
        ExecOptions::jitless().feedback(Feedback::FULL),
    ];
    if cfg!(feature = "jit") {
        presets.push(ExecOptions::jit());
    }
    for exec in presets {
        for &d in crate::Dispatch::ALL {
            for stress in [false, true] {
                super::on_big_stack(move || {
                    let mut c = super::config(d, stress);
                    c.feedback_threshold = 0;
                    c.heap.verify_after_gc = true;
                    store_after_warm_getter(preset_t(c, exec));
                });
            }
        }
    }
}

fn store_after_warm_getter(mut t: T) {
    reset();
    let op = object_prototype(t.rt());
    let (ga, set) = (host(t.rt(), get_two, "ga"), host(t.rt(), set_record, "set"));
    // An own pair on `a`, an inherited one for `o` (holder `h`).
    let a = object::new_object(t.rt(), op);
    define_accessor(t.rt(), a, "x", ga, set);
    let h = object_with(t.rt(), op, &[("pad", int(0))]);
    define_accessor(t.rt(), h, "x", ga, set);
    let o = object_with(t.rt(), h, &[("b", int(0))]);
    // Warm the load site: GETTER cases for both shapes.
    for _ in 0..4 {
        assert_eq!(t.ok(0, a, UNDEFINED), int(2));
        assert_eq!(t.ok(0, o, UNDEFINED), int(2));
    }
    assert_eq!(t.kind(0, shape_of(a)), Some(GETTER));
    assert_eq!(t.kind(0, shape_of(o)), Some(GETTER));
    let gets = calls()[1];
    assert_eq!(gets, 8);
    // Stores, with loads between them: the setter runs at every store and sees its value.
    for i in 0..6 {
        for &r in &[a, o] {
            t.ok(1, r, int(100 + i));
            assert_eq!(seen(&t), (r, int(100 + i)));
            assert_eq!(t.ok(0, r, UNDEFINED), int(2));
        }
    }
    assert_eq!(calls(), [0, gets + 12, 12]);
    assert_eq!(t.kind(1, shape_of(a)), Some(SETTER));
    assert_eq!(t.kind(1, shape_of(o)), Some(SETTER));
    assert_eq!(t.kind(0, shape_of(a)), Some(GETTER));
    // No store wrote a value into the receiver or the holder.
    assert_eq!(own(t.rt(), a, "x").map(accessor::is_pair), Some(true));
    assert_eq!(own(t.rt(), h, "x").map(accessor::is_pair), Some(true));
    assert_eq!(own(t.rt(), o, "x"), None);
    t.collect();
}

// ---- changes: a replaced pair, a holder that turns dictionary, a validity-cell pop ---------------

#[test]
fn a_replaced_pair_is_read_at_the_next_hit() {
    each(|c| {
        let mut t = T::new(c, &[Site::Get("x"), Site::Get("y")]);
        reset();
        let op = object_prototype(t.rt());
        let (ga, gb) = (host(t.rt(), get_this, "ga"), host(t.rt(), get_two, "gb"));
        // Own: a redefine keeps the shape and stores a new pair in the field.
        let a = object::new_object(t.rt(), op);
        define_accessor(t.rt(), a, "x", ga, UNDEFINED);
        assert_eq!(t.ok(0, a, UNDEFINED), a);
        let s = shape_of(a);
        let h0 = t.handler(0, s);
        define_accessor(t.rt(), a, "x", gb, UNDEFINED);
        assert_eq!(shape_of(a), s);
        assert_eq!(t.ok(0, a, UNDEFINED), int(2));
        assert_eq!(
            t.handler(0, s),
            h0,
            "the same case: the pair is read from the receiver"
        );
        assert_eq!((cold(), calls()), (1, [1, 1, 0]));
        // Inherited: a new pair on a prototype is a change (the epoch rule): the cell pops,
        // the miss calls the new getter and records a new case.
        let h = object_with(t.rt(), op, &[("pad", int(0))]);
        define_accessor(t.rt(), h, "y", ga, UNDEFINED);
        let o = object_with(t.rt(), h, &[("b", int(0))]);
        assert_eq!(t.ok(1, o, UNDEFINED), o);
        let old = t.describe(1, shape_of(o)).unwrap().1;
        define_accessor(t.rt(), h, "y", gb, UNDEFINED);
        assert!(!validity::is_valid(old));
        assert_eq!(t.ok(1, o, UNDEFINED), int(2));
        let (kind, cell, holder, _) = t.describe(1, shape_of(o)).unwrap();
        assert_eq!((kind, holder), (GETTER, h));
        assert!(validity::is_valid(cell) && cell != old);
        assert_eq!(t.ok(1, o, UNDEFINED), int(2));
        assert_eq!((cold(), calls()), (2, [2, 3, 0]));
    });
}

#[test]
fn a_holder_that_turns_dictionary_pops_the_cell() {
    each(|c| {
        let mut t = T::new(c, &[Site::Get("x"), Site::Get("z")]);
        reset();
        let op = object_prototype(t.rt());
        let ga = host(t.rt(), get_this, "ga");
        // An accessor holder: GETTER, then SLOW once the holder is a dictionary (a
        // dictionary-mode holder's accessor has no case in v1).
        let h = object_with(t.rt(), op, &[("pad", int(0))]);
        define_accessor(t.rt(), h, "x", ga, UNDEFINED);
        let o = object_with(t.rt(), h, &[("b", int(0))]);
        assert_eq!(t.ok(0, o, UNDEFINED), o);
        let cell = t.describe(0, shape_of(o)).unwrap().1;
        props::to_dictionary(t.rt(), h);
        assert!(!validity::is_valid(cell));
        assert_eq!(t.ok(0, o, UNDEFINED), o);
        assert_eq!(t.kind(0, shape_of(o)), Some(smi::SLOW));
        assert_eq!(t.ok(0, o, UNDEFINED), o);
        assert_eq!((cold(), calls()[0]), (0, 3));
        // A data holder: PROTO_LOAD, then PROTO_DICT_LOAD once it is a dictionary.
        let d = object_with(t.rt(), op, &[("z", int(5)), ("pad", int(0))]);
        let q = object_with(t.rt(), d, &[("b", int(0))]);
        assert_eq!(t.ok(1, q, UNDEFINED), int(5));
        assert_eq!(t.kind(1, shape_of(q)), Some(PROTO_LOAD));
        props::to_dictionary(t.rt(), d);
        assert!(shape::is_dictionary(shape_of(d)));
        assert_eq!(t.ok(1, q, UNDEFINED), int(5));
        let (kind, chain, holder, loc) = t.describe(1, shape_of(q)).unwrap();
        assert_eq!((kind, holder, loc), (PROTO_DICT_LOAD, d, 0));
        assert!(validity::is_valid(chain));
        assert_eq!(t.ok(1, q, UNDEFINED), int(5));
        assert_eq!(cold(), 1);
    });
}

#[test]
fn a_dictionary_holder_case_reads_the_entry_at_each_hit() {
    each(|c| {
        let mut t = T::new(c, &[Site::Get("z")]);
        reset();
        let op = object_prototype(t.rt());
        // A holder with more properties than a fast shape keeps in place: a dictionary.
        let d = object_with(t.rt(), op, &[("z", int(1)), ("w", int(0))]);
        props::to_dictionary(t.rt(), d);
        let mid = object_with(t.rt(), d, &[("m", int(0))]);
        let q = object_with(t.rt(), mid, &[("b", int(0))]);
        assert_eq!(t.ok(0, q, UNDEFINED), int(1));
        assert_eq!(t.kind(0, shape_of(q)), Some(PROTO_DICT_LOAD));
        // A value store in the holder is no change: the hit reads the new value.
        props::own_replace(t.rt(), d, key(t.rt(), "z"), int(2));
        assert_eq!(t.ok(0, q, UNDEFINED), int(2));
        assert_eq!(cold(), 1);
        // A delete in the dictionary pops the cell: the load reads undefined (a MISSING case).
        props::own_delete(t.rt(), d, key(t.rt(), "z"));
        assert_eq!(t.ok(0, q, UNDEFINED), UNDEFINED);
        assert_eq!(t.kind(0, shape_of(q)), Some(MISSING));
        // Back, as an accessor of the dictionary: no case (SLOW), the getter runs.
        let ga = host(t.rt(), get_this, "ga");
        define_accessor(t.rt(), d, "z", ga, UNDEFINED);
        assert_eq!(t.ok(0, q, UNDEFINED), q);
        assert_eq!(t.kind(0, shape_of(q)), Some(smi::SLOW));
        assert_eq!(t.ok(0, q, UNDEFINED), q);
        assert_eq!((cold(), calls()[0]), (1, 2));
        // A receiver in dictionary mode stays SLOW (H16 K12).
        let r = object_with(t.rt(), d, &[("e", int(0)), ("f", int(0))]);
        props::to_dictionary(t.rt(), r);
        define_accessor(t.rt(), r, "z", ga, UNDEFINED);
        assert_eq!(t.ok(0, r, UNDEFINED), r);
        assert_eq!(t.kind(0, shape_of(r)), Some(smi::SLOW));
    });
}

#[test]
fn a_change_on_the_chain_pops_the_cell_of_an_inherited_getter() {
    each(|c| {
        let mut t = T::new(c, &[Site::Get("x")]);
        reset();
        let op = object_prototype(t.rt());
        let ga = host(t.rt(), get_this, "ga");
        let h = object_with(t.rt(), op, &[("pad", int(0))]);
        define_accessor(t.rt(), h, "x", ga, UNDEFINED);
        let mid = object_with(t.rt(), h, &[("m", int(0))]);
        let o = object_with(t.rt(), mid, &[("b", int(0))]);
        assert_eq!(t.ok(0, o, UNDEFINED), o);
        assert_eq!(t.ok(0, o, UNDEFINED), o);
        let cell = t.describe(0, shape_of(o)).unwrap().1;
        assert_eq!((cold(), calls()[0]), (1, 2));
        // A data `x` on the prototype between: the cell pops, the load reads the data.
        props::own_define(t.rt(), mid, key(t.rt(), "x"), int(9), attr::DEFAULT);
        assert!(!validity::is_valid(cell));
        assert_eq!(t.ok(0, o, UNDEFINED), int(9));
        assert_eq!(t.kind(0, shape_of(o)), Some(PROTO_LOAD));
        assert_eq!(t.ok(0, o, UNDEFINED), int(9));
        assert_eq!((cold(), calls()[0]), (1, 2));
        // The data `x` deleted: the cell pops again and the getter answers again.
        assert!(props::own_delete(t.rt(), mid, key(t.rt(), "x")).is_some());
        assert_eq!(t.ok(0, o, UNDEFINED), o);
        assert_eq!(t.kind(0, shape_of(o)), Some(GETTER));
        assert_eq!(calls()[0], 3);
    });
}

// ---- super ---------------------------------------------------------------------------------------

#[test]
fn a_super_load_calls_the_getter_with_the_receiver() {
    each(|c| {
        let mut t = T::new(c, &[Site::Super("x")]);
        reset();
        let op = object_prototype(t.rt());
        let ga = host(t.rt(), get_this, "ga");
        // `super.x` from the home object `home` (its prototype `start` has the accessor).
        let start = object_with(t.rt(), op, &[("pad", int(0))]);
        define_accessor(t.rt(), start, "x", ga, UNDEFINED);
        let home = object::new_object(t.rt(), start);
        let receiver = object_with(t.rt(), op, &[("r", int(0))]);
        for _ in 0..3 {
            assert_eq!(t.ok(0, home, receiver), receiver);
        }
        let (kind, chain, ..) = t.describe(0, shape_of(start)).unwrap();
        assert_eq!((kind, chain), (GETTER, int(0)));
        assert_eq!((cold(), calls()[0]), (2, 3));
        // The op list (`ic_ops::Op::CallGetter` docs; M6-P1 Claude review R4): the guard and
        // the pair are on the lookup start (`Val::Receiver` at 0x22), and the getter got the
        // site's `this` (`receiver` above), not `start`.
        use crate::ic_ops::{Holder, Loc, Op, Operation, Ref, Val, cases, ops_of};
        let cs = cases(t.vector(0), 0, Operation::LoadNamed);
        let ops = ops_of(&cs[0], Operation::LoadNamed);
        assert!(
            matches!(
                ops.as_slice(),
                [
                    Op::GuardShape(Val::Receiver, Ref::CaseKey),
                    Op::CallGetter(Holder::Receiver, Loc(_))
                ]
            ),
            "{ops:?}"
        );
    });
}

// ---- GC: the holder is weak ----------------------------------------------------------------------

/// Builds `o → h → Object.prototype` with an accessor `x` on `h` and loads `o.x` through `f0`
/// twice (a miss, then a cold hit). Nothing but the IC holds `o`, `h` or `o`'s shape after the
/// call. Run it [`below_a_pad`]. Returns the masked addresses of `o` and `h`.
#[inline(never)]
fn made_an_inherited_getter_case(t: &mut T) -> [usize; 2] {
    let op = object_prototype(t.rt());
    let ga = host(t.rt(), get_two, "ga");
    let h = object_with(t.rt(), op, &[("pad", int(0))]);
    define_accessor(t.rt(), h, "x", ga, UNDEFINED);
    let o = object_with(t.rt(), h, &[("b", int(0))]);
    assert_eq!(t.ok(0, o, UNDEFINED), int(2));
    assert_eq!(t.ok(0, o, UNDEFINED), int(2));
    let (kind, _, holder, _) = t.describe(0, shape_of(o)).unwrap();
    assert_eq!((kind, holder), (GETTER, h));
    [o, h].map(|x| black_box(x as usize) ^ MASK)
}

#[test]
fn a_cached_holder_is_weak() {
    each(|c| {
        let mut t = T::new(c, &[Site::Get("x")]);
        reset();
        let (dead, pad_low) = below_a_pad(|| made_an_inherited_getter_case(&mut t));
        collect_after_a_pad(&mut t, pad_low, &dead);
        assert_eq!((cold(), calls()[1]), (1, 2));
        // The case key (the receiver's shape) died; the handler (the strong value half) lives
        // on, and its holder reads undefined: the IC kept the holder alive through nothing.
        assert_eq!(t.state(0), State::Uninitialized);
        let handler = crate::feedback::value(t.vector(0), SLOT);
        let (kind, _, holder, _) = ic::describe_handler(handler);
        assert_eq!((kind, holder), (GETTER, UNDEFINED));
        // The site works on.
        let op = object_prototype(t.rt());
        let ga = host(t.rt(), get_this, "ga");
        let h2 = object_with(t.rt(), op, &[("pad2", int(0))]);
        define_accessor(t.rt(), h2, "x", ga, UNDEFINED);
        let o2 = object_with(t.rt(), h2, &[("b", int(0))]);
        assert_eq!(t.ok(0, o2, UNDEFINED), o2);
        assert_eq!(t.ok(0, o2, UNDEFINED), o2);
        assert_eq!(cold(), 2);
        t.collect();
    });
}

// ---- no stub cache entries (v1) ----------------------------------------------------------------

#[test]
fn megamorphic_accessor_sites_put_nothing_in_the_stub_cache() {
    each(|c| {
        let mut t = T::new(c, &[Site::Get("x")]);
        reset();
        let op = object_prototype(t.rt());
        let ga = host(t.rt(), get_two, "ga");
        let pads = ["a", "b", "c", "d", "e", "f"];
        let objs: Vec<u64> = pads
            .iter()
            .map(|&p| {
                let o = object_with(t.rt(), op, &[(p, int(0))]);
                define_accessor(t.rt(), o, "x", ga, UNDEFINED);
                o
            })
            .collect();
        let kept = t.keep_all(&objs);
        for &o in &objs {
            assert_eq!(t.ok(0, o, UNDEFINED), int(2));
        }
        assert_eq!(t.state(0), State::Megamorphic);
        // The sixth shape's miss computed a GETTER case for the megamorphic entry; it is not
        // in the stub cache, so every load runs the getter through the generic path.
        let last = objs[5];
        let id = shape_of(last) as u32;
        let x = key(t.rt(), "x");
        assert_eq!(
            crate::stub_cache::probe(t.rt(), crate::stub_cache::Op::Load, id, x),
            None
        );
        assert_eq!(t.ok(0, last, UNDEFINED), int(2));
        assert_eq!(cold(), 0);
        assert_eq!(calls()[1], 7);
        t.release_all(kept);
    });
}

/// A megamorphic site keeps no accessor or dictionary-holder case, so its miss path makes no
/// IC_HANDLER cell either: after the warm-up, more inherited-getter loads, inherited-setter
/// stores and dictionary-holder loads allocate nothing (M6-P1 Claude review R1, Codex
/// cx-accic-1: each one made a 40-byte cell that was garbage at once).
#[test]
fn megamorphic_accessor_and_dictionary_holder_misses_allocate_nothing() {
    each(|c| {
        let sites = [Site::Get("x"), Site::Set("x", false), Site::Get("z")];
        let mut t = T::new(c, &sites);
        reset();
        let op = object_prototype(t.rt());
        let ga = host(t.rt(), get_two, "ga");
        let set = host(t.rt(), set_record, "s");
        let h = object_with(t.rt(), op, &[("pad", int(0))]);
        define_accessor(t.rt(), h, "x", ga, set);
        let d = object_with(t.rt(), op, &[("z", int(1)), ("w", int(0))]);
        props::to_dictionary(t.rt(), d);
        // Six shapes on each holder; each object is rooted when it is made (GC stress).
        let (mut on_h, mut on_d, mut kept) = (vec![], vec![], vec![]);
        for p in ["a", "b", "c", "d", "e", "f"] {
            for (proto, to) in [(h, &mut on_h), (d, &mut on_d)] {
                let o = object_with(t.rt(), proto, &[(p, int(0))]);
                kept.push(t.keep(o));
                to.push(o);
            }
        }
        let round = |t: &mut T| {
            for (&o, &q) in on_h.iter().zip(&on_d) {
                assert_eq!(t.ok(0, o, UNDEFINED), int(2));
                t.ok(1, o, int(3));
                assert_eq!(t.ok(2, q, UNDEFINED), int(1));
            }
        };
        round(&mut t);
        assert_eq!(
            [t.state(0), t.state(1), t.state(2)],
            [State::Megamorphic; 3]
        );
        let before = t.rt().heap.stats().allocated_bytes;
        for _ in 0..4 {
            round(&mut t);
        }
        assert_eq!(t.rt().heap.stats().allocated_bytes - before, 0);
        assert_eq!(calls()[1..], [30, 30]);
        t.release_all(kept);
    });
}

// ---- the op lists of these cases ----------------------------------------------------------------

/// `ic_ops::ops_of` reads the cases ACCIC records (CBC need 7; H16 GETTER, SETTER row): an own
/// GETTER is GuardShape, CallGetter on the receiver's pair; an inherited one adds
/// GuardProtoValidity and reads the holder's pair; a SETTER case of a 0x24 store is GuardShape,
/// CallSetter on the receiver's pair.
#[test]
fn ops_of_reads_the_getter_and_setter_cases() {
    use crate::ic_ops::{Holder, Loc, Op, Operation, Proto, Ref, Val, cases, ops_of};
    each(|c| {
        let mut t = T::new(c, &[Site::Get("x"), Site::Get("x"), Site::Set("x", false)]);
        let p = object_prototype(t.rt());
        let ga = host(t.rt(), get_this, "ga");
        // Site 0: an own getter.
        let a = object::new_object(t.rt(), p);
        // Case keys are weak: root each receiver until its op list is read (tests/ic.rs
        // `keep_all`; a release frame may drop a local at its last use).
        let mut kept = vec![t.keep(a)];
        define_accessor(t.rt(), a, "x", ga, UNDEFINED);
        t.ok(0, a, UNDEFINED);
        assert_eq!(t.kind(0, shape_of(a)), Some(GETTER));
        // Site 1: a getter on the prototype holder `h`.
        let h = object_with(t.rt(), p, &[("pad", int(0))]);
        define_accessor(t.rt(), h, "x", ga, UNDEFINED);
        let o = object_with(t.rt(), h, &[("a", int(1))]);
        kept.push(t.keep(o));
        t.ok(1, o, UNDEFINED);
        assert_eq!(t.kind(1, shape_of(o)), Some(GETTER));
        // Site 2: an own setter.
        let set = host(t.rt(), set_record, "s");
        let d = object::new_object(t.rt(), p);
        kept.push(t.keep(d));
        define_accessor(t.rt(), d, "x", UNDEFINED, set);
        t.ok(2, d, int(3));
        assert_eq!(t.kind(2, shape_of(d)), Some(SETTER));
        let lists = |t: &T, i: usize, op| {
            let cs = cases(t.vector(i), 0, op);
            cs.iter()
                .map(|k| ops_of(k, op).as_slice().to_vec())
                .collect::<Vec<_>>()
        };
        let shape = Op::GuardShape(Val::Receiver, Ref::CaseKey);
        let chain = Op::GuardProtoValidity(Proto::OfShape(Ref::CaseKey));
        let own = lists(&t, 0, Operation::LoadNamed);
        assert!(
            matches!(own[0].as_slice(), [s, Op::CallGetter(Holder::Receiver, Loc(_))] if *s == shape),
            "{own:?}"
        );
        let inh = lists(&t, 1, Operation::LoadNamed);
        assert!(
            matches!(
                inh[0].as_slice(),
                [s, c, Op::CallGetter(Holder::Ref(Ref::HandlerRef), Loc(_))]
                    if *s == shape && *c == chain
            ),
            "{inh:?}"
        );
        let st = lists(&t, 2, Operation::StoreNamed);
        assert!(
            matches!(st[0].as_slice(), [s, Op::CallSetter(Holder::Receiver, Loc(_))] if *s == shape),
            "{st:?}"
        );
        t.release_all(kept);
    });
}

/// M10 LEVER-12 NAMED-MISS: a getter on the prototype chain at a megamorphic site. The stub
/// cache has no entry for it, so the probe in the `GetNamedProperty` fast body misses and
/// every load calls the getter, with its receiver as `this`; a new getter is seen at once.
#[test]
fn an_inherited_getter_at_a_megamorphic_site_runs_on_every_load() {
    each(|c| {
        let mut t = T::new(c, &[Site::Get("x")]);
        reset();
        let op = object_prototype(t.rt());
        let (ga, gb) = (host(t.rt(), get_this, "ga"), host(t.rt(), get_two, "gb"));
        let holder = object_with(t.rt(), op, &[("h", int(0))]);
        let kept_h = t.keep(holder);
        define_accessor(t.rt(), holder, "x", ga, UNDEFINED);
        // Each receiver is rooted as it is made (GC stress: the conservative scan does not see
        // a `Vec`'s buffer; Codex nm-r1 F3).
        let (mut objs, mut kept) = (vec![], vec![]);
        for p in ["a", "b", "c", "d", "e", "f"] {
            let o = object_with(t.rt(), holder, &[(p, int(0))]);
            kept.push(t.keep(o));
            objs.push(o);
        }
        // A collection: the receivers live on through their handles only.
        t.collect();
        for &o in &objs {
            assert_eq!(t.ok(0, o, UNDEFINED), o);
        }
        assert_eq!(t.state(0), State::Megamorphic);
        let fast = ic::FAST_PROBE_HITS.with(Cell::get);
        for _ in 0..3 {
            for &o in &objs {
                assert_eq!(t.ok(0, o, UNDEFINED), o);
            }
        }
        assert_eq!(calls()[0], 6 + 18);
        assert_eq!(ic::FAST_PROBE_HITS.with(Cell::get), fast);
        let x = key(t.rt(), "x");
        let id = shape_of(objs[5]) as u32;
        assert_eq!(
            crate::stub_cache::probe(t.rt(), crate::stub_cache::Op::Load, id, x),
            None
        );
        // A new pair on the holder: the next load calls the new getter.
        define_accessor(t.rt(), holder, "x", gb, UNDEFINED);
        assert_eq!(t.ok(0, objs[5], UNDEFINED), int(2));
        assert_eq!(calls()[1], 1);
        t.release(kept_h);
        t.release_all(kept);
    });
}

/// M10-P2 LEVER-12 NAMED-STORE-MEGA: own and inherited setters at megamorphic 0x24 sites
/// (sloppy and strict) and an inherited setter at a megamorphic 0x25 site. The stub cache has
/// no entry for a setter case, so the probe in the store fast bodies never stores
/// (`FAST_STORE_HITS` does not move): every 0x24 store calls the setter with its receiver and
/// its argument, and a new setter is seen at once; every 0x25 store makes an own data property
/// and calls no setter (CreateDataProperty does not read the chain).
#[test]
fn setters_at_megamorphic_store_sites_run_on_every_store() {
    each(|c| {
        let sites = [
            Site::Set("x", false),
            Site::Set("x", true),
            Site::Define("x"),
        ];
        let mut t = T::new(c, &sites);
        reset();
        let op = object_prototype(t.rt());
        let set = host(t.rt(), set_record, "set");
        let holder = object_with(t.rt(), op, &[("h", int(0))]);
        let kept_h = t.keep(holder);
        define_accessor(t.rt(), holder, "x", UNDEFINED, set);
        // Each receiver is rooted as it is made (GC stress). Six inherit the setter; six have
        // an own one.
        let (mut inh, mut owned, mut kept) = (vec![], vec![], vec![]);
        for p in ["a", "b", "c", "d", "e", "f"] {
            let o = object_with(t.rt(), holder, &[(p, int(0))]);
            kept.push(t.keep(o));
            inh.push(o);
            let q = object_with(t.rt(), op, &[(p, int(0)), ("z", int(0))]);
            kept.push(t.keep(q));
            define_accessor(t.rt(), q, "x", UNDEFINED, set);
            owned.push(q);
        }
        for i in [0, 1] {
            for &o in inh.iter().chain(&owned) {
                t.ok(i, o, int(1));
            }
            assert_eq!(t.state(i), State::Megamorphic);
        }
        assert_eq!(calls()[2], 24);
        let fast = ic::FAST_STORE_HITS.with(Cell::get);
        for j in 0..3 {
            for i in [0, 1] {
                for &o in inh.iter().chain(&owned) {
                    let v = int(10 * j + i as i32);
                    t.ok(i, o, v);
                    assert_eq!(seen(&t), (o, v));
                }
            }
        }
        assert_eq!(calls()[2], 24 + 72);
        assert!(
            inh.iter().all(|&o| own(t.rt(), o, "x").is_none()),
            "no own `x` added"
        );
        let x = key(t.rt(), "x");
        let id = shape_of(inh[5]) as u32;
        assert_eq!(
            crate::stub_cache::probe(t.rt(), crate::stub_cache::Op::Store, id, x),
            None
        );
        // A new pair on the holder: the next store calls the new setter (here: none, so a
        // sloppy store is ignored and a strict one throws).
        define_accessor(t.rt(), holder, "x", UNDEFINED, UNDEFINED);
        t.ok(0, inh[5], int(7));
        t.throws(1, inh[5], int(7), "TypeError");
        assert_eq!(calls()[2], 24 + 72);
        // 0x25 with an inherited setter: an own data `x`, no setter call. The site is
        // megamorphic after six shapes; the stores after that make a new shape each.
        let calls_before = calls()[2];
        let (mut defs, mut kept_d) = (vec![], vec![]);
        for p in ["a", "b", "c", "d", "e", "f", "g"] {
            let o = object_with(t.rt(), holder, &[(p, int(0)), ("d", int(0))]);
            kept_d.push(t.keep(o));
            defs.push(o);
        }
        for (k, &o) in defs.iter().enumerate() {
            t.ok(2, o, int(k as i32));
            assert_eq!(own(t.rt(), o, "x"), Some(int(k as i32)));
        }
        assert_eq!(t.state(2), State::Megamorphic);
        assert_eq!(calls()[2], calls_before);
        assert_eq!(ic::FAST_STORE_HITS.with(Cell::get), fast);
        t.release_all(kept_d);
        t.release(kept_h);
        t.release_all(kept);
    });
}

// ---- a getter that only reads a field, and the short call (GETTER-DIRECT, GETTER-CALL) ----------

/// The getters and the setter of [`getters_t`], as globals: `return this.y`, `return this.#p` (the
/// name is in slot 0 of the context), `return this`, a setter with an empty body, and `return this.y =
/// arguments.length` for a getter or a setter, and a getter that returns a register that nobody wrote.
/// The first two have the bytecode that the frontend makes
/// (`ep9_builtins/tests/getter_direct.rs` checks it).
const BODIES: [&str; 6] = ["named", "keyed", "plain", "setter", "counted", "unset"];

fn body(name: &str) -> FunctionCode {
    let mut b = FunctionBuilder::new(meta(name, u32::from(name == "setter"), 0, 0, 0));
    let this = b.receiver();
    match name {
        "named" => {
            let (s, k) = (
                b.feedback_slot(FeedbackSlotKind::LoadNamed),
                b.string_constant("y"),
            );
            b.get_named_property(this, k, s);
        }
        "keyed" => {
            let s = b.feedback_slot(FeedbackSlotKind::LoadKeyed);
            b.lda_current_context_slot(0).get_keyed_property(this, s);
        }
        "plain" => _ = b.ldar(this),
        "unset" => {
            let r = b.new_register();
            b.ldar(r);
        }
        "counted" => {
            let (get, set) = (
                b.feedback_slot(FeedbackSlotKind::LoadNamed),
                b.feedback_slot(FeedbackSlotKind::StoreNamed),
            );
            let (length, y) = (b.string_constant("length"), b.string_constant("y"));
            let arguments = b.new_register();
            b.create_unmapped_arguments().star(arguments);
            b.get_named_property(arguments, length, get);
            b.set_named_property(this, y, set);
        }
        _ => _ = b.lda_undefined(),
    }
    b.return_();
    b.finish().unwrap()
}

/// The sites of [`getters_t`].
const SITES: [&str; 3] = ["f0", "f1", "f2"];

/// `f0`: `return a.x`, `f1`: `return a.x = b`, `f2`: `a.x = b`, and [`BODIES`]. All closures are made in one block context,
/// whose slot 0 is the private name of `keyed` ([`private_name`] puts it there).
fn getters_t(c: IsolateConfig, exec: ExecOptions) -> T {
    let mut iso = Isolate::new_with(c, exec).unwrap();
    iso.with_cx_checkpoint(|cx| cx.run_script(getters_unit(), "getters.js").map(|_| ()))
        .unwrap();
    T { iso }
}

/// The script of [`getters_t`].
fn getters_unit() -> ep9_bytecode::VerifiedUnit {
    let mut s = Asm::script(0);
    let ctx = s.b.new_register();
    let scope = s.b.scope_constant(ScopeId(0));
    s.b.create_block_context(scope).push_context(ctx);
    let names = SITES.iter().chain(&BODIES);
    for (i, name) in names.enumerate() {
        let k = s.b.function_constant(FunctionId(i as u32 + 1));
        s.b.create_closure(k, s.closure, 0);
        s.sta_global(name);
    }
    s.b.pop_context(ctx).lda_undefined().return_();
    let mut fns = vec![s.finish()];
    fns.extend((0..SITES.len()).map(|i| site_function(i, i > 0)));
    fns.extend(BODIES.iter().map(|name| body(name)));
    let scopes = vec![(ScopeKind::Block, None, vec![("#p", VariableMode::Const)])];
    unit_with_scopes("", scopes, fns)
}

/// A new private name in slot 0 of the context of the function `keyed`. GC point.
fn private_name(t: &T, keyed: u64) -> u64 {
    let p = symbol::new_private(t.rt(), key(t.rt(), "#p"));
    let c = object::rd(object::cell(keyed), object::fun::CONTEXT);
    assert!(object::context_set(t.rt(), c, 0, p));
    p
}

/// The getters that `accessor::direct_read` answered, and the accessors with a frame that needs no
/// general call, since the last call: one in the loop of the site (`slow::access`), or one of
/// `call::call_accessor` (a call from Rust).
fn direct_and_short() -> (u32, u32) {
    (
        accessor::DIRECT_READS.with(|c| c.replace(0)),
        call::SHORT_CALLS.with(|c| c.replace(0)) + pushed(),
    )
}

/// The accessor frames that a site pushed in its own loop (`slow::access`) since the last call.
fn pushed() -> u32 {
    crate::interp::slow::access::PUSHED.with(|c| c.replace(0))
}

/// Runs `test` with and without type feedback, under every dispatch expansion, with and without GC
/// stress, with eager feedback.
fn each_mode(test: fn(T, bool)) {
    for feedback in [Feedback::ICS_ONLY, Feedback::FULL] {
        for &d in crate::Dispatch::ALL {
            for stress in [false, true] {
                super::on_big_stack(move || {
                    let mut c = super::config(d, stress);
                    c.feedback_threshold = 0;
                    c.heap.verify_after_gc = true;
                    let exec = ExecOptions::jitless().feedback(feedback);
                    test(getters_t(c, exec), stress);
                });
            }
        }
    }
}

/// A warm getter of the two forms is no call, any other warm getter and setter is the short call.
/// Under GC stress only the values count: each collection empties the stub cache.
#[test]
fn a_getter_that_only_reads_a_field_is_not_called() {
    each_mode(|mut t, stress| {
        let f = |t: &T, name: &str| t.iso.global_raw(name).unwrap().to_bits();
        let [named, keyed, plain, setter, ..] = BODIES.map(|n| f(&t, n));
        let p = private_name(&t, keyed);
        let op = object_prototype(t.rt());
        // One shape, so one case of each site serves all three.
        let make = |t: &T, get: u64| {
            let o = object_with(t.rt(), op, &[("y", int(7))]);
            props::own_define(t.rt(), o, p, int(9), attr::WRITABLE);
            define_accessor(t.rt(), o, "x", get, setter);
            o
        };
        let all = [
            (make(&t, named), int(7)),
            (make(&t, keyed), int(9)),
            (make(&t, plain), 0),
        ];
        let kept = t.keep_all(&all.map(|(o, _)| o));
        let load = |t: &mut T, i: usize| {
            let (o, want) = all[i];
            assert_eq!(t.ok(0, o, UNDEFINED), if i == 2 { o } else { want }, "{i}");
            let n = direct_and_short();
            // Under GC stress: only that the load gave the right value.
            if stress { None } else { Some(n) }
        };
        // The first call of a getter makes its vector: the general call. Then its cache has the case.
        for i in 0..3 {
            assert_eq!(load(&mut t, i), (!stress).then_some((0, 0)), "cold {i}");
        }
        for _ in 0..4 {
            for (i, want) in [(1, 0), (1, 0), (0, 1)].into_iter().enumerate() {
                assert_eq!(load(&mut t, i), (!stress).then_some(want), "warm {i}");
            }
        }
        // A keyed site with no record of this access: with type feedback the getter runs and records.
        let v = feedback::vector(object::function_info(keyed)).unwrap();
        let bits = feedback::value(v, 0);
        // An int32 is not a cell: no barrier (E1).
        object::init(
            object::cell(v),
            feedback::fv::SLOTS + feedback::fv::VALUE,
            int(0),
        );
        let records = crate::exec::records(t.rt());
        let want = if records { (0, 1) } else { (1, 0) };
        assert_eq!(load(&mut t, 1), (!stress).then_some(want), "no record");
        assert_eq!(feedback::value(v, 0), bits, "the record is there again");
        assert_eq!(load(&mut t, 1), (!stress).then_some((1, 0)));
        // The setter: the first call makes its vector.
        for i in 0..4 {
            t.ok(1, all[2].0, int(i));
            assert_eq!(direct_and_short(), (0, u32::from(i > 0)), "setter {i}");
        }
        t.release_all(kept);
    });
}

/// Under the feedback mode `window` a getter `return this.#p` runs for the record of its keyed load only while it
/// has the mark (with code: at all times). A refused one is no call, and its site stays with no record.
#[test]
fn a_direct_read_waits_for_a_record_only_while_its_getter_records() {
    static NONE: crate::tier::TierHooks = crate::tier::TierHooks {
        on_hot: |_, _, _| {},
        on_osr: |_, _, _| 0,
        on_invalidate: |_, _| {},
    };
    let exec = ExecOptions::jit()
        .tier_hooks(&NONE, crate::tier::TierStart::Sampled)
        .feedback(Feedback::WINDOW);
    if !exec.preset().available() {
        return;
    }
    for &d in crate::Dispatch::ALL {
        super::on_big_stack(move || {
            let mut c = super::config(d, false);
            c.feedback_threshold = 0;
            let mut t = getters_t(c, exec);
            let keyed = t.iso.global_raw("keyed").unwrap().to_bits();
            let p = private_name(&t, keyed);
            let o = object_with(t.rt(), object_prototype(t.rt()), &[]);
            props::own_define(t.rt(), o, p, int(9), attr::WRITABLE);
            define_accessor(t.rt(), o, "x", keyed, UNDEFINED);
            let kept = t.keep(o);
            // The vector of the getter, and the case of the site.
            for _ in 0..3 {
                assert_eq!(t.ok(0, o, UNDEFINED), int(9), "{}", d.name());
            }
            let fi = object::function_info(keyed);
            let v = feedback::vector(fi).expect("a vector");
            // With code, and refused.
            for (word, records) in [(1 << 24, true), (2 << 24, false)] {
                crate::tier::set_word(t.rt(), fi, word);
                // An int32 is not a cell: no barrier (E1).
                object::init(
                    object::cell(v),
                    feedback::fv::SLOTS + feedback::fv::VALUE,
                    int(0),
                );
                direct_and_short();
                // The getter runs once, for the record; then the read needs no call.
                for want in [if records { (0, 1) } else { (1, 0) }, (1, 0)] {
                    assert_eq!(t.ok(0, o, UNDEFINED), int(9), "{} {word:#x}", d.name());
                    assert_eq!(direct_and_short(), want, "{} {word:#x}", d.name());
                }
                assert_eq!(
                    feedback::value(v, 0) != int(0),
                    records,
                    "{} {word:#x}",
                    d.name()
                );
            }
            t.release(kept);
        });
    }
}

/// What `call::call_accessor` leaves to the general call: no vector, a primitive receiver, a due
/// interrupt poll, a host function. The result is the same.
#[test]
fn the_short_call_takes_only_the_usual_accessor() {
    each_mode(|mut t, _| {
        let plain = t.iso.global_raw("plain").unwrap().to_bits();
        let ga = host(t.rt(), get_this, "ga");
        let o = object_with(t.rt(), object_prototype(t.rt()), &[("y", int(7))]);
        direct_and_short();
        let call = |t: &mut T, f: u64, this: u64| {
            let r = call::call_accessor(&mut t.iso.cx, f, this, None);
            assert_ne!(r, 0, "no exception");
            (r, direct_and_short().1)
        };
        assert_eq!(call(&mut t, plain, o), (o, 0), "no vector");
        assert_eq!(call(&mut t, plain, o), (o, 1), "the usual one");
        // Sloppy code gets a wrapper of a primitive.
        let (r, n) = call(&mut t, plain, int(5));
        assert!(object::is_object(r) && n == 0, "a primitive receiver");
        t.iso.cx.budget = 0;
        assert_eq!(call(&mut t, plain, o), (o, 0), "a due poll");
        assert!(t.iso.cx.budget > 0, "the poll ran");
        assert_eq!(call(&mut t, ga, o), (o, 0), "a host function");
        assert_eq!(call(&mut t, plain, o), (o, 1));
    });
}

/// What the front of a named load answers (`ic::front`) before the miss path: a getter, a stored
/// property of a dictionary-mode receiver or holder, or `[[Get]]` for a case that says so.
#[test]
fn the_front_of_a_named_load_reads_the_case() {
    each(|c| {
        let mut t = T::new(c, &[Site::Get("length")]);
        let op = object_prototype(t.rt());
        let ga = host(t.rt(), get_two, "ga");
        let x = key(t.rt(), "length");
        let own_getter = object_with(t.rt(), op, &[]);
        define_accessor(t.rt(), own_getter, "length", ga, UNDEFINED);
        let dictionary = object_with(t.rt(), op, &[("a", int(0)), ("length", int(3))]);
        props::own_delete(t.rt(), dictionary, key(t.rt(), "a"));
        props::to_dictionary(t.rt(), dictionary);
        assert!(shape::is_dictionary(shape_of(dictionary)));
        let wrapper = {
            let s = crate::string::new_string(t.rt(), "four");
            crate::conv::to_object(&mut t.iso.cx, s).unwrap()
        };
        let below = object::new_object(t.rt(), dictionary);
        let data = object_with(t.rt(), op, &[("length", int(1))]);
        let text = crate::string::new_string(t.rt(), "text");
        let ask = |t: &T, o: u64| {
            let units = t.rt().units.borrow();
            match ic::front(t.rt(), &units.last().unwrap().infos[1], o, SLOT, x) {
                None => "miss",
                Some(ic::Front::Getter(g)) if g == ga => "getter",
                Some(ic::Front::Getter(_)) => "another getter",
                Some(ic::Front::Dictionary) => "dictionary",
                Some(ic::Front::Holder(h)) if h == dictionary => "holder",
                Some(ic::Front::Holder(_)) => "another holder",
                Some(ic::Front::Generic) => "generic",
            }
        };
        for (o, want, value) in [
            (own_getter, "getter", int(2)),
            (dictionary, "dictionary", int(3)),
            (below, "holder", int(3)),
            (wrapper, "generic", int(4)),
            (data, "miss", int(1)),
            (text, "miss", int(4)),
        ] {
            assert_eq!(ask(&t, o), "miss", "no case yet");
            for _ in 0..3 {
                assert_eq!(t.ok(0, o, UNDEFINED), value, "{want}");
                assert_eq!(ask(&t, o), want);
            }
        }
        // A change of the holder pops the case.
        props::own_delete(t.rt(), dictionary, x);
        assert_eq!(ask(&t, below), "miss");
        assert_eq!(t.ok(0, below, UNDEFINED), UNDEFINED);
        black_box([own_getter, dictionary, below, wrapper, data, text]);
    });
}

// ---- the frame of an accessor in the loop of its site (`interp/slow/access.rs`) -----------------

/// Which accessors get a frame of the loop of their site, and that every other way gives the same
/// result: the first calls of a function (up to the one that makes its vector), the last budget unit, a
/// full VM stack, a function of another realm.
#[test]
fn an_accessor_runs_in_a_frame_of_the_loop_of_its_site() {
    each_mode(|mut t, stress| {
        if stress {
            // Each collection empties the stub cache; `accessor-frames.js` of ep9_cli has GC stress.
            return;
        }
        let [plain, setter] =
            [BODIES[2], BODIES[3]].map(|n| t.iso.global_raw(n).unwrap().to_bits());
        let op = object_prototype(t.rt());
        let make = |t: &T, get: u64| {
            let o = object_with(t.rt(), op, &[]);
            define_accessor(t.rt(), o, "x", get, setter);
            o
        };
        // One shape, so one case of a site serves both.
        let (first, o) = (make(&t, setter), make(&t, plain));
        let kept = t.keep_all(&[first, o]);
        for _ in 0..2 {
            assert_eq!(t.ok(0, first, UNDEFINED), UNDEFINED);
            assert_eq!(
                t.ok(1, first, int(1)),
                int(1),
                "the value of a store is the stored one"
            );
            assert_eq!(t.ok(2, first, int(1)), UNDEFINED);
        }
        direct_and_short();
        // The function of the getter has no vector: call 5 makes it.
        t.iso.cx.feedback_threshold = 5;
        let pushes = (0..7).map(|_| {
            assert_eq!(t.ok(0, o, UNDEFINED), o);
            pushed()
        });
        assert_eq!(pushes.collect::<Vec<_>>(), [1, 1, 1, 1, 0, 1, 1]);
        assert!(feedback::vector(object::function_info(plain)).is_some());
        // The call of the site takes 1 unit. The last unit goes to the call from Rust.
        for (budget, want) in [(1, 0), (2, 0), (3, 1), (10, 1)] {
            t.iso.cx.budget = budget;
            assert_eq!(t.ok(0, o, UNDEFINED), o);
            assert_eq!(pushed(), want, "a load with {budget} units");
            t.iso.cx.budget = budget;
            assert_eq!(t.ok(2, o, int(9)), UNDEFINED);
            assert_eq!(pushed(), want, "a store with {budget} units");
            // The next instruction reads the value of the store: the call from Rust.
            t.iso.cx.budget = budget;
            assert_eq!(t.ok(1, o, int(9)), int(9));
            assert_eq!(pushed(), 0, "the value of a store with {budget} units");
        }
        // Every size of the stack: the frame fits, or the RangeError comes.
        let (limit, base) = (t.iso.cx.stack_limit, t.iso.rt.stack().base());
        for (site, value) in [(0, o), (2, UNDEFINED)] {
            let mut fits = 0;
            for room in 0..64 {
                t.iso.cx.stack_limit = base.wrapping_add(room);
                t.iso.cx.budget = 100;
                match t.call(site, o, int(3)) {
                    Ok(v) => {
                        assert_eq!((v, pushed()), (value, 1));
                        fits += 1;
                    }
                    Err(e) => {
                        assert_eq!(e.constructor.as_deref(), Some("RangeError"));
                        assert_eq!((pushed(), fits), (0, 0), "room {room}");
                    }
                }
            }
            assert!(0 < fits && fits < 64, "both ways ran: {fits}");
        }
        t.iso.cx.stack_limit = limit;
        // A function of another realm.
        let other = t.iso.with_cx_checkpoint(|cx| {
            let g = cx.create_realm()?;
            let f = cx.with_realm(g, |cx| {
                Ok(cx.new_builtin_closure(get_two, "f", 0, Local::undefined()))
            })?;
            Ok(object::function_realm(f.bits()))
        });
        let (own, other) = (object::function_realm(plain), other.unwrap());
        assert_ne!(own, other);
        for (realm, want) in [(other, 0), (own, 1)] {
            object::wr(&t.rt().heap, object::cell(plain), object::fun::REALM, realm);
            pushed();
            assert_eq!(t.ok(0, o, UNDEFINED), o);
            assert_eq!(pushed(), want);
        }
        t.release_all(kept);
    });
}

/// The frames that `interp::access_short` pushed since the last call.
fn short() -> u32 {
    crate::interp::access_short::SHORT.with(|c| c.replace(0))
}

/// The short path of an accessor (`interp::access_short`): the usual getter and setter take it, and each
/// other way (one case for each condition of the path) gives the same result as the match loop, which has
/// no such path.
#[test]
fn the_short_path_of_an_accessor_and_each_way_out_of_it() {
    // The short frame needs as much room on the VM stack as the frame of the general way: every expansion
    // gives the same two numbers.
    static ROOM: std::sync::OnceLock<[u32; 2]> = std::sync::OnceLock::new();
    for feedback in [Feedback::ICS_ONLY, Feedback::FULL] {
        for &d in crate::Dispatch::ALL {
            super::on_big_stack(move || {
                let mut c = super::config(d, false);
                c.feedback_threshold = 0;
                c.heap.verify_after_gc = true;
                let exec = ExecOptions::jitless().feedback(feedback);
                let has = super::call_short::has_paths(d);
                let room = each_way_out(getters_t(c, exec), has, d.name());
                assert_eq!(*ROOM.get_or_init(|| room), room, "{}", d.name());
            });
        }
    }
}

/// A getter that only reads a field, where the field is an accessor: no cache gives a value, so each of the 2
/// getters gets its frame from the short path. A register that nobody wrote is undefined in such a frame.
#[test]
fn a_getter_that_reads_a_getter_gets_its_frame_at_once() {
    for &d in crate::Dispatch::ALL {
        super::on_big_stack(move || {
            let mut c = super::config(d, false);
            c.feedback_threshold = 0;
            let mut t = getters_t(c, ExecOptions::jitless().feedback(Feedback::FULL));
            let [named, _, plain, _, _, unset] =
                BODIES.map(|n| t.iso.global_raw(n).unwrap().to_bits());
            let make = |t: &T, get: u64, y: u64| {
                let o = object_with(t.rt(), object_prototype(t.rt()), &[]);
                define_accessor(t.rt(), o, "x", get, UNDEFINED);
                define_accessor(t.rt(), o, "y", y, UNDEFINED);
                o
            };
            let (nested, empty) = (make(&t, named, plain), make(&t, unset, unset));
            let kept = t.keep_all(&[nested, empty]);
            let frames = u32::from(super::call_short::has_paths(d));
            for i in 0..4 {
                for (o, want, n) in [(nested, nested, 2), (empty, UNDEFINED, 1)] {
                    // Old words where the frames come: the registers of a getter begin as undefined.
                    let base = t.iso.rt.stack().base();
                    for slot in 0..64 {
                        // SAFETY: no frame is live between two calls, and the stack is larger.
                        unsafe { *base.add(slot) = int(77) };
                    }
                    short();
                    assert_eq!(t.ok(0, o, UNDEFINED), want, "{}", d.name());
                    if i == 3 {
                        assert_eq!(short(), n * frames, "{}", d.name());
                    }
                }
            }
            t.release_all(kept);
        });
    }
}

/// Gives, for the load and the store, how many sizes of the VM stack the frame of the accessor fits.
fn each_way_out(mut t: T, has: bool, label: &str) -> [u32; 2] {
    let taken = |yes: bool| u32::from(yes && has);
    let [named, _, plain, setter, counted, _] =
        BODIES.map(|n| t.iso.global_raw(n).unwrap().to_bits());
    let op = object_prototype(t.rt());
    let make = |t: &T, get: u64, set: u64| {
        let o = object_with(t.rt(), op, &[("y", int(7))]);
        define_accessor(t.rt(), o, "x", get, set);
        o
    };
    // One shape, so one case of a site serves them all.
    let usual = make(&t, plain, setter);
    let field = make(&t, named, setter);
    let none = make(&t, UNDEFINED, UNDEFINED);
    let native = {
        let g = host(t.rt(), get_this, "ga");
        make(&t, g, UNDEFINED)
    };
    let parameter = make(&t, setter, UNDEFINED);
    let count = make(&t, counted, counted);
    let kept = t.keep_all(&[usual, field, none, native, parameter, count]);
    let load = |t: &mut T, o: u64, want: u64, yes: bool, what: &str| {
        short();
        assert_eq!(t.ok(0, o, UNDEFINED), want, "{label}: {what}");
        assert_eq!(short(), taken(yes), "{label}: {what}");
    };
    let store = |t: &mut T, site: usize, o: u64, want: u64, yes: bool, what: &str| {
        short();
        assert_eq!(t.ok(site, o, int(5)), want, "{label}: {what}");
        assert_eq!(short(), taken(yes), "{label}: {what}");
    };
    // The first call of each function makes its vector, and the first run of a site its case.
    for _ in 0..3 {
        for o in [usual, field, native, parameter, count] {
            t.ok(0, o, UNDEFINED);
        }
        t.ok(1, usual, int(1));
        t.ok(2, usual, int(1));
    }
    load(&mut t, usual, usual, true, "the usual getter");
    store(&mut t, 2, usual, UNDEFINED, true, "the usual setter");
    store(
        &mut t,
        1,
        usual,
        int(5),
        false,
        "the next instruction reads the value",
    );
    direct_and_short();
    load(
        &mut t,
        field,
        int(7),
        false,
        "a getter that only reads a field",
    );
    assert_eq!(direct_and_short(), (1, 0), "{label}: read, not called");
    load(&mut t, none, UNDEFINED, false, "no getter");
    store(&mut t, 2, none, UNDEFINED, false, "no setter");
    load(&mut t, native, native, false, "a host function");
    load(
        &mut t,
        parameter,
        UNDEFINED,
        false,
        "more parameters than arguments",
    );

    // The number of arguments that the frame holds.
    load(&mut t, count, int(0), true, "the arguments of a getter");
    assert_eq!(own(t.rt(), count, "y"), Some(int(0)), "{label}");
    store(
        &mut t,
        2,
        count,
        UNDEFINED,
        true,
        "the arguments of a setter",
    );
    assert_eq!(own(t.rt(), count, "y"), Some(int(1)), "{label}");

    // The call of the site takes 1 unit; the last unit goes to the call from Rust.
    for (budget, yes) in [(1, false), (2, false), (3, true)] {
        t.iso.cx.budget = budget;
        load(
            &mut t,
            usual,
            usual,
            yes,
            "a load near the end of the budget",
        );
        t.iso.cx.budget = budget;
        store(
            &mut t,
            2,
            usual,
            UNDEFINED,
            yes,
            "a store near the end of the budget",
        );
    }

    // Every size of the stack: the short frame, or the RangeError of the general way.
    let (limit, base) = (t.iso.cx.stack_limit, t.iso.rt.stack().base());
    let all_fits = [(0, usual), (2, UNDEFINED)].map(|(site, value)| {
        let mut fits = 0;
        for room in 0..64 {
            t.iso.cx.stack_limit = base.wrapping_add(room);
            t.iso.cx.budget = 100;
            short();
            match t.call(site, usual, int(3)) {
                Ok(v) => {
                    assert_eq!((v, short()), (value, taken(true)), "{label}: room {room}");
                    fits += 1;
                }
                Err(e) => {
                    assert_eq!(e.constructor.as_deref(), Some("RangeError"));
                    assert_eq!((short(), fits), (0, 0), "{label}: room {room}");
                }
            }
        }
        assert!(0 < fits && fits < 64, "{label}: both ways ran: {fits}");
        fits
    });
    t.iso.cx.stack_limit = limit;

    // An accessor of another realm.
    let own = object::function_realm(plain);
    let other = t.iso.with_cx_checkpoint(|cx| {
        let g = cx.create_realm()?;
        let f = cx.with_realm(g, |cx| {
            Ok(cx.new_builtin_closure(get_two, "f", 0, Local::undefined()))
        })?;
        Ok(object::function_realm(f.bits()))
    });
    for (realm, yes) in [(other.unwrap(), false), (own, true)] {
        object::wr(&t.rt().heap, object::cell(plain), object::fun::REALM, realm);
        load(&mut t, usual, usual, yes, "the realm of the getter");
    }

    // A primitive receiver has a case too: sloppy code gets a wrapper.
    let sp = t.rt().root(Root::StringPrototype);
    define_accessor(t.rt(), sp, "x", plain, UNDEFINED);
    let text = crate::string::new_string(t.rt(), "abc");
    for _ in 0..3 {
        short();
        let r = t.ok(0, text, UNDEFINED);
        assert!(object::is_object(r), "{label}: a string receiver");
        assert_eq!(short(), 0, "{label}: a string receiver");
    }

    // A receiver in dictionary mode has no case: the entry of its table has the pair. Its accessors get a
    // frame of the loop too, from the general path.
    let table = object_with(t.rt(), op, &[("gone", int(0)), ("y", int(7))]);
    define_accessor(t.rt(), table, "x", plain, setter);
    props::to_dictionary(t.rt(), table);
    let gone = key(t.rt(), "gone");
    props::own_delete(t.rt(), table, gone);
    let kept_table = t.keep_all(&[table]);
    for _ in 0..3 {
        t.ok(0, table, UNDEFINED);
        t.ok(2, table, int(1));
    }
    pushed();
    load(&mut t, table, table, false, "a getter of a dictionary");
    assert_eq!(pushed(), 1, "{label}: a frame of the loop");
    store(
        &mut t,
        2,
        table,
        UNDEFINED,
        false,
        "a setter of a dictionary",
    );
    assert_eq!(pushed(), 1, "{label}: a frame of the loop");
    store(
        &mut t,
        1,
        table,
        int(5),
        false,
        "the value of that store is read",
    );
    assert_eq!(pushed(), 0, "{label}: the call from Rust");
    define_accessor(t.rt(), table, "x", named, setter);
    load(
        &mut t,
        table,
        int(7),
        false,
        "a field getter of a dictionary",
    );
    // No cache has a case for the shape of a dictionary, so the field is not read in place.
    assert_eq!(pushed(), 1, "{label}: a frame of the loop");
    t.release_all(kept_table);

    // An inherited pair: a replaced pair is read at the next access, and a changed chain pops the case.
    let holder = make(&t, plain, setter);
    let below = object::new_object(t.rt(), holder);
    let kept_below = t.keep_all(&[holder, below]);
    for _ in 0..3 {
        t.ok(0, below, UNDEFINED);
    }
    load(&mut t, below, below, true, "an inherited getter");
    define_accessor(t.rt(), holder, "x", named, setter);
    load(&mut t, below, int(7), false, "a replaced pair");
    define_accessor(t.rt(), holder, "x", plain, setter);
    let x = key(t.rt(), "x");
    props::own_delete(t.rt(), holder, x);
    load(&mut t, below, UNDEFINED, false, "no pair on the chain");
    t.release_all(kept_below);
    t.release_all(kept);
    all_fits
}

/// The closures and the context of a script that runs once are made in the handlers
/// (`closure_site.rs`), with no feedback vector.
#[test]
fn closures_and_contexts_are_made_in_the_handler() {
    each(|mut c| {
        c.feedback_threshold = 100;
        crate::interp::slow::CLOSURES_DIRECT.with(|n| n.set(0));
        crate::closure_site::CONTEXTS.with(|n| n.set(0));
        let t = getters_t(c, ExecOptions::jitless());
        let made = (
            crate::interp::slow::CLOSURES_DIRECT.with(Cell::get),
            crate::closure_site::CONTEXTS.with(Cell::get),
        );
        assert_eq!(made, ((SITES.len() + BODIES.len()) as u32, 1));
        let f = |n: &str| t.iso.global_raw(n).unwrap().to_bits();
        let scope = object::function_context(f("f0"));
        for (i, name) in SITES.iter().chain(&BODIES).enumerate() {
            let f = f(name);
            assert_eq!(object::function_context(f), scope, "one block context");
            assert_eq!(object::function_info(f).function_id, i as u32 + 1);
            assert_eq!(object::function_realm(f), t.iso.cx.realm);
            let own = |key: &str| own(t.rt(), f, key);
            assert_eq!(own("name"), Some(key(t.rt(), name)));
            let length = object::function_info(f).length;
            assert_eq!(own("length"), Some(int(length as i32)));
        }
    });
}

/// The kept shape of a function belongs to one realm: the closures of each realm have the prototype of
/// their own realm, when two realms run the same code in turn.
#[test]
fn a_closure_has_the_function_prototype_of_its_realm() {
    each(|c| {
        let mut t = getters_t(c, ExecOptions::jitless());
        let made = t.iso.with_cx_checkpoint(|cx| {
            let g2 = cx.create_realm()?;
            let mut protos = Vec::new();
            for turn in 0..4 {
                let g = if turn % 2 == 0 { g2 } else { cx.global() };
                let (f, want) = cx.with_realm(g, |cx| {
                    cx.run_script(getters_unit(), "again.js")?;
                    let f = cx.get(g, "f0")?;
                    let want = cx
                        .inner()
                        .rt()
                        .root(crate::runtime::Root::FunctionPrototype);
                    Ok((object::proto_of(f.bits()), want))
                })?;
                assert_eq!(f, want, "turn {turn}");
                protos.push(f);
            }
            Ok(protos)
        });
        let made = made.unwrap();
        assert_eq!((made[0], made[1]), (made[2], made[3]));
        assert_ne!(made[0], made[1]);
    });
}

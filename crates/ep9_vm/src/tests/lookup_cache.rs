//! Tests of the lookup cache (`lookup_cache.rs`): how many walks, probes and searches a unit makes,
//! what empties the table, and a chain of contexts that no compiler makes. The JS-level tests are in
//! `crates/ep9_builtins/tests/lookup_cache.rs`. A debug build compares each hit with a new walk.

use ep9_bytecode::{
    FeedbackSlotKind, FunctionId, Register, ScopeFlags, ScopeId, ScopeKind, UnitBuilder,
    UnitString, VariableMode, VerifiedUnit,
};

use super::{Asm, config, isolate, on_big_stack, opts, take_output};
use crate::Dispatch;
use crate::lookup_cache::{PROBES, SEARCHES, WALKS};

/// `acc = name` through `LdaLookupSlot`, `times` times, then `print(acc)`.
fn lookup(s: &mut Asm, name: &str, times: usize) {
    let k = s.b.string_constant(name);
    for _ in 0..times {
        s.b.lda_lookup_slot(k);
    }
    s.print_acc();
}

/// A unit of the script `s` with scope 0, a function scope with sloppy evals (slot 0 for the
/// `.eval_ext` object, slot 1 `k`), and scope 1, a With scope in it.
fn unit(s: Asm) -> VerifiedUnit {
    let mut u = UnitBuilder::new("", opts());
    let ext = UnitString::new(ep9_bytecode::EVAL_EXT_BINDING);
    u.add_scope(
        ScopeKind::Function,
        ScopeFlags::NEEDS_CONTEXT | ScopeFlags::CALLS_SLOPPY_EVAL,
        None,
        vec![
            (ext, VariableMode::Var),
            (UnitString::new("k"), VariableMode::Var),
        ],
    );
    u.add_scope(
        ScopeKind::With,
        ScopeFlags::NEEDS_CONTEXT,
        Some(ScopeId(0)),
        vec![],
    );
    u.set_function(FunctionId(0), s.finish());
    u.finish().unwrap()
}

/// The start of the scripts here: the global `g` is 7, and the context of scope 0 has `k` = 4.
fn start() -> (Asm, Register) {
    let mut s = Asm::script(0);
    let ctx = s.b.new_register();
    s.b.lda_smi(7);
    s.sta_global("g");
    let scope = s.b.scope_constant(ScopeId(0));
    s.b.create_function_context(scope, 2).push_context(ctx);
    s.b.lda_smi(4).sta_current_context_slot(1);
    (s, ctx)
}

/// Runs the unit of `make`: the output, [walks, probes of the table, searches for the place of a
/// global], and the entries before and after a GC. Each lookup by name is 1 probe, whatever it finds.
fn run(make: fn() -> VerifiedUnit) -> (Vec<String>, [u32; 3], [usize; 2]) {
    on_big_stack(move || {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        take_output();
        let counts = [&WALKS, &PROBES, &SEARCHES];
        counts.iter().for_each(|n| n.set(0));
        iso.with_cx_checkpoint(|cx| cx.run_script(make(), "test.js").map(|_| ()))
            .expect("no exception");
        let before = iso.rt.lookup_cache.len();
        iso.collect_garbage();
        iso.verify_heap().unwrap();
        (
            take_output(),
            counts.map(|n| n.get()),
            [before, iso.rt.lookup_cache.len()],
        )
    })
}

/// One walk for each name, whatever finds it: a slot or the global object. A GC empties the table.
#[test]
fn a_name_is_walked_for_once() {
    let r = run(|| {
        let (mut s, _) = start();
        lookup(&mut s, "k", 5);
        lookup(&mut s, "g", 5);
        lookup(&mut s, "k", 5);
        s.b.lda_undefined().return_();
        unit(s)
    });
    let out = ["4", "7", "4"].map(String::from).to_vec();
    assert_eq!(r, (out, [2, 15, 1], [2, 0]));
}

/// While the `.eval_ext` object has the name, each lookup walks; before and after it, none does.
#[test]
fn an_eval_var_on_the_way_makes_each_lookup_walk() {
    let r = run(|| {
        let (mut s, _) = start();
        let ext = s.b.new_register();
        lookup(&mut s, "g", 3); // 1 walk
        s.b.create_empty_object_literal().star(ext);
        s.b.ldar(ext).sta_current_context_slot(0);
        lookup(&mut s, "g", 3); // none: the object is there, and it has no `g`
        s.b.lda_smi(9);
        s.set_named(ext, "g");
        lookup(&mut s, "g", 3); // 3 walks
        s.b.lda_undefined().sta_current_context_slot(0);
        lookup(&mut s, "g", 3); // none
        s.b.lda_undefined().return_();
        unit(s)
    });
    let out = ["7", "7", "9", "7"].map(String::from).to_vec();
    assert_eq!(r, (out, [4, 12, 1], [1, 0]));
}

/// That a global has no place is kept too: the next search comes when the global object has another
/// shape.
#[test]
fn a_missing_global_is_searched_for_once_per_shape() {
    let r = run(|| {
        let (mut s, _) = start();
        let slot = s.b.feedback_slot(FeedbackSlotKind::TypeOf);
        let k = s.b.string_constant("later");
        for other in ["one", "two"] {
            for _ in 0..3 {
                s.b.lda_lookup_slot_inside_typeof(k).type_of(slot);
            }
            s.print_acc();
            s.b.lda_smi(5);
            s.sta_global(other);
        }
        s.b.lda_smi(8);
        s.sta_global("later");
        lookup(&mut s, "later", 3);
        s.b.lda_undefined().return_();
        unit(s)
    });
    let out = ["undefined", "undefined", "8"].map(String::from).to_vec();
    assert_eq!(r, (out, [1, 9, 3], [1, 0]));
}

/// A walk that asks a `with` object is not kept, and it costs 1 probe: for a read, a store, and a
/// global behind the object.
#[test]
fn a_with_object_is_asked_each_time() {
    let r = run(|| {
        let (mut s, _) = start();
        let (o, wctx) = (s.b.new_register(), s.b.new_register());
        s.b.create_empty_object_literal().star(o);
        let scope = s.b.scope_constant(ScopeId(1));
        s.b.create_with_context(o, scope).push_context(wctx);
        lookup(&mut s, "k", 2);
        lookup(&mut s, "g", 2);
        s.b.lda_smi(1);
        s.set_named(o, "k");
        lookup(&mut s, "k", 2);
        let k = s.b.string_constant("k");
        s.b.lda_smi(3).sta_lookup_slot(k, 0).sta_lookup_slot(k, 1);
        lookup(&mut s, "k", 1);
        s.b.lda_undefined().return_();
        unit(s)
    });
    let out = ["4", "7", "1", "3"].map(String::from).to_vec();
    assert_eq!(r, (out, [9, 9, 0], [0, 0]));
}

/// 2 contexts of one scope with other contexts around them: only a unit built by hand has that. The
/// slot that the first walk found is not there the second time, so the table does not answer.
#[test]
fn a_slot_is_taken_from_a_context_of_its_scope_only() {
    let r = run(|| {
        let (mut s, ctx) = start();
        let (o, wctx) = (s.b.new_register(), s.b.new_register());
        s.b.create_empty_object_literal().star(o);
        let scope = s.b.scope_constant(ScopeId(1));
        s.b.create_with_context(o, scope).push_context(wctx);
        // An implicit name does not ask the object, so this walk is kept.
        let this = s.b.string_constant("this");
        s.b.lda_lookup_slot(this).lda_lookup_slot(this);
        s.b.pop_context(ctx);
        s.b.create_with_context(o, scope).push_context(wctx);
        s.b.lda_lookup_slot(this).lda_lookup_slot(this);
        lookup(&mut s, "g", 1);
        s.b.lda_undefined().return_();
        let mut u = UnitBuilder::new("", opts());
        u.add_scope(
            ScopeKind::Function,
            ScopeFlags::NEEDS_CONTEXT,
            None,
            vec![
                (UnitString::new("this"), VariableMode::Var),
                (UnitString::new("k"), VariableMode::Var),
            ],
        );
        u.add_scope(
            ScopeKind::With,
            ScopeFlags::NEEDS_CONTEXT,
            Some(ScopeId(0)),
            vec![],
        );
        u.set_function(FunctionId(0), s.finish());
        u.finish().unwrap()
    });
    // 1 for each chain, and 1 for `g`.
    assert_eq!((r.0, r.1), (vec!["7".to_string()], [3, 5, 0]));
}

//! Entry 32 `access_site` (`t1_call.rs`, `native.rs`), the getter or the setter of a case that form T text
//! found, against entry 24 `access_push`, which reads the site itself. Each test runs with the Rust part of the
//! entry (entry 28 `access_frame`, which no text calls), with the call of a site, and with the text of such a call (`layout::access_text`).
//!
//! | Test | It shows |
//! |---|---|
//! | `t1_access_frame_is_the_frame_of_entry_24` | getters and setters with 0 to 2 parameters, sloppy and strict, with form T code and in T0, own ones and those of a prototype: each word but the pc of the callee is the word of entry 24; the result, the budget, the offset slot and `Cx::out_fp` too; 1 slot too few |
//! | `t1_access_frame_leaves_the_rest_to_entry_24` | each way out: no case, a case that does not hold any more, a case of another kind, a host function, no accessor, another realm, a class constructor, a full stack, a poll, the last budget unit: the result is that of entry 24 |
//! | `t1_access_frame_samples_the_last_unit` | the call with the last budget unit offers the accessor to the tier manager, once |
//! | `t1_access_frame_wraps_a_primitive_receiver` | a string as the receiver, whose accessor is one of `String.prototype`: a sloppy accessor gets an object, a strict one the string |
//! | `t1_access_frame_gives_no_getter_of_a_string_to_a_symbol` | the case of a string for a symbol and a BigInt, which have the same ShapeId: it is not taken |
//! | `t1_access_frame_takes_no_case_that_is_over` | a case that was right once |
//! | `t1_access_frame_and_a_megamorphic_site_find_one_getter` | the case of the site, and entry 24 with the cache of the names above (`shape_cache/above.rs`): the same getter, also after the prototype got another one |
//! | `t1_access_frame_reads_a_field_with_no_call` | a getter that only reads a field gives its value and takes no budget unit |
//! | `t1_access_frame_has_room_above_the_last_frame` | the text writes 2 words above the registers before an entry tests the stack: the VM stack has them past its end |

use ep9_bytecode::{
    FunctionBuilder, FunctionFlags, FunctionId, FunctionKind, Opcode, VerifiedUnit,
};

use super::t1_frame::{MARK, QUIET, WORDS, global, state, top, word_at};
use super::t1_lean::guarded_for;
use super::t1_site::{set_limit, with_texts};
use super::{Asm, config, meta, unit};
use crate::dispatch::DispatchKind;
use crate::error::FrameRef;
use crate::frame::{HOLE, UNDEFINED, VmStack, int32_bits, native_of, slot};
use crate::interp::{Cx, EXIT_STUB};
use crate::layout::{self, NativeCx, RtFn1, RtFn3};
use crate::native::install_code_form;
use crate::object::{function_context, function_info};
use crate::tier::{CodeForm, TierHooks, TierStart};
use crate::{
    Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, JsObject, Local, PropertyDescriptor,
};

/// The accessors: the name, strict, the formals, the registers.
const ACCESSORS: [(&str, bool, u32, u32); 6] = [
    ("s0", false, 0, 0),
    ("s1", false, 1, 1),
    ("s2", false, 2, 6),
    ("t0", true, 0, 5),
    ("t1", true, 1, 9),
    ("t2", true, 2, 2),
];

/// [`ACCESSORS`] (each gives its receiver), `field` (`return this.y`), the class constructor `C`, and
/// `caller` with a load, a fused load and a store of `x` of its register 0.
fn program() -> VerifiedUnit {
    let mut fns = Vec::new();
    for (name, strict, formals, registers) in ACCESSORS {
        let mut m = meta(name, formals, 0, 0, 0);
        if strict {
            m.flags = FunctionFlags::STRICT | FunctionFlags::SIMPLE_PARAMETERS;
        }
        let mut f = FunctionBuilder::new(m);
        for _ in 0..registers {
            f.new_register();
        }
        f.ldar(f.receiver()).return_();
        fns.push((name, f.finish().expect("a function")));
    }
    let mut m = meta("field", 0, 0, 0, 0);
    m.flags = FunctionFlags::STRICT | FunctionFlags::SIMPLE_PARAMETERS;
    let mut f = Asm::new(m);
    let (this, y) = (f.b.receiver(), f.b.string_constant("y"));
    f.b.get_named_property(this, y, f.named).return_();
    fns.push(("field", f.finish()));
    let mut m = meta("C", 0, 0, 0, 0);
    m.kind = FunctionKind::ClassConstructor;
    m.flags = FunctionFlags::STRICT | FunctionFlags::SIMPLE_PARAMETERS;
    let mut c = Asm::new(m);
    c.b.lda_undefined().return_();
    fns.push(("C", c.finish()));
    let mut a = Asm::new(meta("caller", 0, 0, 0, 0));
    let (o, dst) = (a.f, a.b.new_register());
    let x = a.b.string_constant("x");
    let star = a.b.feedback_slot(ep9_bytecode::FeedbackSlotKind::LoadNamed);
    a.b.lda_undefined().star(o).star(dst);
    a.b.get_named_property(o, x, a.named);
    a.b.get_named_property_star(o, x, star, dst);
    a.b.set_named_property(o, x, a.set_named);
    a.b.return_();
    fns.push(("caller", a.finish()));
    let mut sc = Asm::script(0);
    for (k, (name, _)) in fns.iter().enumerate() {
        let c = sc.b.function_constant(FunctionId(k as u32 + 1));
        sc.b.create_closure(c, sc.closure, 0);
        sc.sta_global(name);
    }
    sc.b.lda_undefined().return_();
    let mut all = vec![sc.finish()];
    all.extend(fns.into_iter().map(|(_, f)| f));
    unit("", all)
}

/// A named access of `caller`.
#[derive(Clone, Copy, Debug)]
struct Site {
    off: u32,
    op: Opcode,
    object: isize,
    slot: u32,
    /// The words of the slot before the first access.
    fresh: [u64; 2],
}

/// An isolate with [`program`] and a live frame of `caller`, and its 3 accesses.
fn setup() -> (Isolate, *mut u64, Vec<Site>) {
    setup_with(ExecOptions::jitless())
}

fn setup_with(exec: ExecOptions) -> (Isolate, *mut u64, Vec<Site>) {
    let c = IsolateConfig {
        feedback_threshold: 0,
        ..config(Dispatch::DEFAULT, false)
    };
    let mut iso = Isolate::new_with(c, exec.feedback(Feedback::FULL)).unwrap();
    iso.register_host_function("host", 1, super::print);
    iso.with_cx_checkpoint(|cx| cx.run_script(program(), "t1a.js").map(|_| ()))
        .unwrap();
    super::t1_site::more_realms(&mut iso);
    let names = ACCESSORS.map(|a| a.0);
    for name in names.into_iter().chain(["field", "C", "caller"]) {
        crate::feedback::ensure(&iso.rt, 0, function_info(global(&iso, name)));
    }
    let f = global(&iso, "caller");
    let fi = function_info(f);
    let cx = &mut iso.cx;
    let base = cx.rt().stack().base();
    // SAFETY: the stack is empty, and no argument is read.
    let fp = unsafe {
        crate::call::push_frame(
            base,
            cx.stack_limit,
            fi,
            f,
            UNDEFINED,
            0,
            |_| UNDEFINED,
            core::ptr::null_mut(),
            EXIT_STUB.as_ptr(),
            function_context(f),
            UNDEFINED,
        )
    }
    .expect("the frame fits");
    // Published: a run from Rust pushes its frames above it.
    cx.rt().stack().set_fp(fp);
    // SAFETY: the code of a bytecode FunctionInfo is `code_len` bytes of verified bytecode.
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let v = crate::feedback::vector(fi).expect("a vector");
    let sites = ep9_bytecode::Instructions::new(code)
        .map(|i| i.expect("verified code"))
        .filter(|i| {
            use Opcode as O;
            matches!(
                i.opcode,
                O::GetNamedProperty | O::GetNamedPropertyStar | O::SetNamedProperty
            )
        })
        .map(|i| Site {
            off: i.offset,
            op: i.opcode,
            object: i.operand(0) as isize,
            slot: i.operand(2) as u32,
            fresh: slot_words(v, i.operand(2) as u32),
        })
        .collect::<Vec<_>>();
    assert_eq!(sites.len(), 3);
    (iso, fp, sites)
}

/// Gives the bytecode function `f` form T code: a fake range.
fn give_code(iso: &Isolate, f: u64, at: usize) {
    let at = super::t1_site::code(at);
    // SAFETY: the tests do not call `f` while it has the fake range.
    unsafe {
        install_code_form(
            &iso.rt,
            function_info(f),
            DispatchKind::Baseline,
            CodeForm::Threaded,
            at..at + 1,
        )
    }
    .unwrap();
}

/// An object with the accessor `x` and `y` = 7. `get` and `set` are the names of 2 global functions (empty: none).
/// The accessor is its own one, or one of its prototype. It is also the global `name`.
fn object(iso: &mut Isolate, name: &str, get: &str, set: &str, own: bool) -> u64 {
    iso.with_cx(|cx| {
        let global = cx.global();
        let mut half = |name: &str| match name {
            "" => Ok(None),
            name => cx.get(global, name).map(Some),
        };
        let desc = PropertyDescriptor {
            get: half(get)?,
            set: half(set)?,
            enumerable: Some(true),
            configurable: Some(true),
            ..PropertyDescriptor::default()
        };
        let holder = cx.new_object();
        assert!(cx.define_own_property(holder, "x", desc)?);
        let o = if own {
            holder
        } else {
            cx.new_object_with_proto(holder)
        };
        cx.create_data_property(o, "y", Local::number(7.0))?;
        cx.create_data_property(global, name, o)?;
        Ok(o.bits())
    })
    .unwrap()
}

/// The vector of `caller`.
fn vector(fp: *mut u64) -> u64 {
    crate::feedback::vector(FrameRef(fp).info()).expect("a vector")
}

fn slot_words(v: u64, i: u32) -> [u64; 2] {
    [crate::feedback::key(v, i), crate::feedback::value(v, i)]
}

/// Puts `words` into the slot of `s`.
fn put(iso: &Isolate, fp: *mut u64, s: &Site, words: [u64; 2]) {
    crate::feedback::set_slot(&iso.rt, vector(fp), s.slot, words[0], words[1]);
}

/// The case in `words` for `o`, as the text finds it: the handler of the one entry, or undefined.
fn case_in(words: [u64; 2], o: u64) -> u64 {
    if words[0] as u32 == crate::shape::shape_of(o) as u32 {
        words[1]
    } else {
        UNDEFINED
    }
}

/// Marks the words of [`State`], writes the 2 words of the text, and puts `o` in the register of the site.
fn prepare(cx: &mut Cx, fp: *mut u64, s: &Site, o: u64, acc: u64, budget: i64) {
    // SAFETY: the first words above the top frame `fp`, and a register of it.
    unsafe {
        for i in 0..WORDS {
            *top(fp).wrapping_add(i) = MARK;
        }
        *top(fp).wrapping_add(layout::ACCESS_SLOTS - 1) = acc;
        *fp.offset(s.object) = o;
        *fp.offset(slot::BYTECODE_OFFSET) = int32_bits(0);
    }
    cx.budget = budget;
    cx.out_fp = core::ptr::null_mut();
    cx.out_pc = core::ptr::null();
    cx.tier.out_acc = MARK;
}

/// Entry 24.
fn access_push(cx: &mut Cx, fp: *mut u64, s: &Site, acc: u64) -> u64 {
    let cx = core::ptr::from_mut(cx).cast::<NativeCx>();
    // SAFETY: a live Cx, whose inline table holds an `RtFn1` there, the live top frame `fp`, and the
    // offset of an access in its code.
    unsafe {
        let at = layout::CX_RT_INLINE + layout::RT_ACCESS_PUSH;
        cx.cast::<u8>().add(at).cast::<RtFn1>().read()(cx, fp, s.off, acc)
    }
}

thread_local! {
    /// True: [`access_frame`] is the call of a site (`t1_site.rs`), and false: entry 28, its Rust part.
    static SITE: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    /// The last access of a site pushed its frame with no Rust.
    static FAST: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

/// Runs `f` with entry 28 (the Rust part of entry 32), with entry 32, and with the text of a site.
fn each_way(f: impl Fn()) {
    SITE.with(|s| s.set(false));
    f();
    SITE.with(|s| s.set(true));
    super::t1_site::each_way(f);
    SITE.with(|s| s.set(false));
}

fn of_site() -> bool {
    SITE.with(|s| s.get())
}

/// The access of entry 32 with the case `h`: what its Rust part `native::rt_access_frame` leaves, also when
/// a site makes the access.
fn access_frame(cx: &mut Cx, fp: *mut u64, s: &Site, acc: u64, h: u64, o: u64) -> u64 {
    if !of_site() {
        let cx = core::ptr::from_mut(cx).cast::<NativeCx>();
        // SAFETY: as in `access_push`, with an `RtFn3`; `h` is the case of the slot for `o`, or undefined.
        return unsafe {
            let at = layout::CX_RT_INLINE + layout::RT_ACCESS_FRAME;
            cx.cast::<u8>().add(at).cast::<RtFn3>().read()(cx, fp, s.off, acc, h, o)
        };
    }
    let (r, fast) = super::t1_site::access(cx, fp, s.off, is_store(s), acc, [h, o]);
    FAST.with(|f| f.set(fast));
    if r != 0 {
        return r;
    }
    if cx.rt().pending() != 0 {
        // The site has found the handler of the throw.
        (cx.out_fp, cx.out_pc) = (core::ptr::null_mut(), core::ptr::null());
        cx.tier.out_acc = 0;
        return 0;
    }
    assert!(cx.out_fp > fp, "a frame, or a result");
    // SAFETY: a header slot of the new frame.
    unsafe { *cx.out_fp.offset(slot::RETURN_PC) = native_of(core::ptr::null::<u8>()) };
    let fi = FrameRef(cx.out_fp).info();
    if fi.slot.form() == crate::dispatch::FORM_THREADED {
        cx.out_pc = core::ptr::with_exposed_provenance(fi.slot.entry());
        return layout::ACCESS_ENTERED;
    }
    cx.tier.out_acc = layout::ACCESS_PUSHED;
    0
}

/// The words of the slot of `s` after an access of `o`, which entry 24 makes from Rust.
fn record(iso: &mut Isolate, fp: *mut u64, s: &Site, o: u64) -> [u64; 2] {
    put(iso, fp, s, s.fresh);
    prepare(&mut iso.cx, fp, s, o, int32_bits(3), QUIET);
    access_push(&mut iso.cx, fp, s, int32_bits(3));
    iso.cx.rt().stack().set_fp(fp);
    slot_words(vector(fp), s.slot)
}

fn is_store(s: &Site) -> bool {
    s.op == Opcode::SetNamedProperty
}

#[test]
fn t1_access_frame_is_the_frame_of_entry_24() {
    guarded_for(60, || {
        each_way(|| {
            frames_equal(false);
            frames_equal(true);
        });
    });
}

fn frames_equal(code: bool) {
    let (mut iso, fp, sites) = setup();
    // The cases first, while the accessors run in T0. (No GC comes before their use.)
    let mut cases = Vec::new();
    for (i, (name, ..)) in ACCESSORS.into_iter().enumerate() {
        for own in [true, false] {
            let o = object(&mut iso, &format!("{name}{own}"), name, name, own);
            for s in &sites {
                let words = record(&mut iso, fp, s, o);
                assert_ne!(case_in(words, o), UNDEFINED, "{name} own {own} {s:?}");
                cases.push((name, own, o, *s, words));
            }
        }
        if code {
            give_code(&iso, global(&iso, name), i);
        }
    }
    assert_eq!(cases.len(), 6 * 2 * 3);
    for (name, own, o, s, words) in cases {
        let h = case_in(words, o);
        let what = format!("{name} own {own} code {code} {:?}", s.op);
        let fi = function_info(global(&iso, name));
        let acc = int32_bits(if is_store(&s) { 41 } else { 5 });
        put(&iso, fp, &s, words);
        let cx = &mut iso.cx;
        prepare(cx, fp, &s, o, acc, QUIET);
        assert_eq!(access_push(cx, fp, &s, acc), 0, "{what}");
        assert_eq!(cx.tier.out_acc, layout::ACCESS_PUSHED, "{what}");
        let mut want = state(cx, fp);
        if is_store(&s) {
            assert_eq!(want.words[0], acc, "{what}: the kept value");
        }
        prepare(cx, fp, &s, o, acc, QUIET);
        let entered = if code { layout::ACCESS_ENTERED } else { 0 };
        cx.tier.out_acc = 0;
        assert_eq!(access_frame(cx, fp, &s, acc, h, o), entered, "{what}");
        assert!(code || cx.tier.out_acc == layout::ACCESS_PUSHED, "{what}");
        if of_site() {
            // The text makes each frame with no missing argument.
            let direct = with_texts() && fi.parameter_count <= u32::from(is_store(&s));
            assert_eq!(FAST.with(|f| f.get()), direct, "{what}");
        }
        let got = state(cx, fp);
        // A GC reads each slot up to the end of the new frame, so the access writes each one.
        let written = &got.words[..word_at(cx, fp, 0)];
        assert!(!written.contains(&MARK), "{what}: a slot that nobody wrote");
        assert_eq!(got.budget, QUIET - 1, "{what}");
        assert_eq!(got.offset, int32_bits(s.off as i32), "{what}");
        let pc = if code {
            fi.slot.entry()
        } else {
            fi.code.addr()
        };
        assert_eq!(got.out_pc, pc, "{what}");
        want.out_pc = pc;
        // The fill of the registers may write undefined to the 4 slots past the frame.
        let end = word_at(cx, fp, fi.register_count as isize);
        for (g, w) in got.words[end..].iter().zip(&mut want.words[end..]).take(4) {
            assert!([MARK, UNDEFINED].contains(g), "{what}: past the frame");
            *w = *g;
        }
        assert_eq!(got, want, "{what}");
        // A stack that ends 4 slots past the frame has room for the fill.
        let (limit, last) = (cx.stack_limit, top(fp).wrapping_add(end));
        set_limit(cx, last.wrapping_add(4));
        prepare(cx, fp, &s, o, acc, QUIET);
        assert_eq!(
            access_frame(cx, fp, &s, acc, h, o),
            entered,
            "{what}: it fits"
        );
        // One that ends with the frame has room for the frame of entry 24 alone, which T0 would push too.
        set_limit(cx, last);
        prepare(cx, fp, &s, o, acc, QUIET);
        let r = access_frame(cx, fp, &s, acc, h, o);
        let full = fi.parameter_count == u32::from(is_store(&s));
        assert_eq!(
            r,
            if full && !of_site() { 0 } else { entered },
            "{what}: no room for the fill"
        );
        if full && !of_site() {
            assert_eq!(cx.tier.out_acc, layout::ACCESS_PUSHED, "{what}");
        }
        assert_eq!(state(cx, fp).words[..end], want.words[..end], "{what}");
        set_limit(cx, limit);
    }
}

/// The result of an entry: its value and what the text reads of it.
fn outcome(cx: &Cx, fp: *mut u64, r: u64) -> (u64, u64, i64, usize, usize) {
    let out = if r == 0 {
        (cx.tier.out_acc, cx.out_fp.addr(), cx.out_pc.addr())
    } else {
        (0, 0, 0)
    };
    // SAFETY: a header slot of the live frame `fp`.
    let offset = unsafe { *fp.offset(slot::BYTECODE_OFFSET) };
    (r, out.0 ^ offset, cx.budget, out.1, out.2)
}

#[test]
fn t1_access_frame_leaves_the_rest_to_entry_24() {
    guarded_for(60, || {
        each_way(|| {
            the_rest(false);
            the_rest(true);
        });
    });
}

fn the_rest(realms: bool) {
    let (mut iso, fp, sites) = setup();
    let other = iso
        .with_cx(|cx| {
            if !realms {
                let here = cx.global();
                return cx.get(here, "t1").map(|v| v.bits());
            }
            let b = cx.create_realm()?;
            cx.with_realm(b, |cx| cx.run_script(program(), "t1a-other.js").map(|_| ()))?;
            let here = cx.global();
            let f = cx.get(b, "t1")?;
            cx.create_data_property(here, "other", f)?;
            cx.get(here, "other").map(|v| v.bits())
        })
        .unwrap();
    crate::feedback::ensure(&iso.rt, 0, function_info(other));
    let field = |iso: &mut Isolate, name: &str| {
        iso.with_cx(|cx| {
            let (g, o) = (cx.global(), cx.new_object());
            cx.create_data_property(o, "z", Local::number(1.0))?;
            cx.create_data_property(o, "x", Local::number(2.0))?;
            cx.create_data_property(g, name, o)?;
            Ok(o.bits())
        })
        .unwrap()
    };
    // (what, the receiver, the budget, with its case)
    let plain = object(&mut iso, "o1", "t0", "t1", false);
    let cases = [
        ("no case", plain, QUIET, false),
        ("the case", plain, QUIET, true),
        ("the last unit but 1", plain, 2, true),
        ("the last unit", plain, 1, true),
        ("a poll", plain, 0, true),
        ("a negative budget", plain, -3, true),
        ("a field", field(&mut iso, "o2"), QUIET, true),
        (
            "a host function",
            object(&mut iso, "o3", "host", "host", false),
            QUIET,
            true,
        ),
        (
            "no accessor",
            object(&mut iso, "o4", "", "", true),
            QUIET,
            true,
        ),
        (
            "another realm",
            object(
                &mut iso,
                "o5",
                if realms { "other" } else { "t1" },
                "t0",
                true,
            ),
            QUIET,
            true,
        ),
        (
            "a class",
            object(&mut iso, "o6", "C", "C", true),
            QUIET,
            true,
        ),
    ];
    for (what, o, budget, with_case) in cases {
        for s in &sites {
            let what = format!("{what} {:?}", s.op);
            let acc = int32_bits(if is_store(s) { 41 } else { 5 });
            let words = record(&mut iso, fp, s, o);
            let h = if with_case {
                case_in(words, o)
            } else {
                UNDEFINED
            };
            let run = |iso: &mut Isolate, new: bool| {
                put(iso, fp, s, words);
                let cx = &mut iso.cx;
                prepare(cx, fp, s, o, acc, budget);
                let r = if new {
                    access_frame(cx, fp, s, acc, h, o)
                } else {
                    access_push(cx, fp, s, acc)
                };
                let pending = cx.rt().take_pending();
                cx.rt().stack().set_fp(fp);
                if new && ![0, layout::ACCESS_ENTERED].contains(&r) && !of_site() {
                    // Entry 28 keeps the word of the text, here the value of a store, and puts the result after it.
                    assert_eq!(state(cx, fp).words[..2], [acc, r], "{what}");
                }
                (r, pending != 0)
            };
            let (want, threw) = run(&mut iso, false);
            let out = outcome(&iso.cx, fp, want);
            let (got, throws) = run(&mut iso, true);
            assert_eq!(throws, threw, "{what}");
            if threw {
                assert_eq!((got, want), (0, 0), "{what}");
                continue;
            }
            let (mut now, mut out) = (outcome(&iso.cx, fp, got), out);
            if budget <= 0 {
                // Each poll gives another budget (`profile::budget_after_poll`).
                (now.2, out.2) = (0, 0);
            }
            assert_eq!(
                now,
                out,
                "{what} site {} texts {} fast {}",
                of_site(),
                with_texts(),
                FAST.with(|f| f.get())
            );
        }
    }
}

/// A frame that `access_frame` makes says nothing to the tier manager, so the call with the last budget unit
/// is one for entry 24: else an accessor that only T1 text calls would get no sample.
#[test]
fn t1_access_frame_samples_the_last_unit() {
    // The function ids of the samples.
    thread_local!(static SEEN: core::cell::RefCell<Vec<u32>> = const { core::cell::RefCell::new(Vec::new()) });
    static COUNT: TierHooks = TierHooks {
        on_hot: |_, f, _| SEEN.with_borrow_mut(|s| s.push(f.function_id())),
        on_osr: |_, _, _| 0,
        on_invalidate: |_, _| {},
    };
    guarded_for(60, || {
        each_way(|| {
            if !crate::Preset::JIT.available() {
                return;
            }
            let exec = ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled);
            let (mut iso, fp, sites) = setup_with(exec);
            let o = object(&mut iso, "o", "t0", "t1", false);
            let words = sites.iter().map(|s| record(&mut iso, fp, s, o));
            let words = words.collect::<Vec<_>>();
            for (at, name) in ["t0", "t1"].into_iter().enumerate() {
                give_code(&iso, global(&iso, name), at);
            }
            for (s, words) in sites.iter().zip(words) {
                let acc = int32_bits(9);
                put(&iso, fp, s, words);
                let name = if is_store(s) { "t1" } else { "t0" };
                let accessor = function_info(global(&iso, name)).function_id;
                for budget in [3, 2, 1] {
                    for new in [false, true] {
                        let cx = &mut iso.cx;
                        prepare(cx, fp, s, o, acc, budget);
                        SEEN.take();
                        if new {
                            access_frame(cx, fp, s, acc, case_in(words, o), o);
                        } else {
                            access_push(cx, fp, s, acc);
                        }
                        let what = format!("{:?} budget {budget} new {new}", s.op);
                        assert_eq!(cx.budget, budget - 1, "{what}");
                        let want: &[u32] = if budget == 1 { &[accessor] } else { &[] };
                        assert_eq!(SEEN.take(), want, "{what}");
                        cx.rt().stack().set_fp(fp);
                    }
                }
            }
        });
    });
}

/// A load from a string has the cases of `String.prototype`, so the text comes with one. The frame of a
/// sloppy getter has no bare string as its receiver: the call of `[[Get]]` wraps it. (A store has no case
/// for a string.)
#[test]
fn t1_access_frame_wraps_a_primitive_receiver() {
    guarded_for(60, || {
        each_way(|| {
            let (mut iso, fp, sites) = setup();
            // The accessors return their receiver.
            for (get, set, strict) in [("s0", "s1", false), ("t0", "t1", true)] {
                let text = iso
                    .with_cx(|cx| {
                        let g = cx.global();
                        let desc = PropertyDescriptor {
                            get: Some(cx.get(g, get)?),
                            set: Some(cx.get(g, set)?),
                            enumerable: Some(false),
                            configurable: Some(true),
                            ..PropertyDescriptor::default()
                        };
                        let text = cx.new_string("a text")?;
                        let proto = cx.intrinsic(crate::IntrinsicId::StringPrototype);
                        assert!(cx.define_own_property(proto, "x", desc)?);
                        cx.create_data_property(g, "text", text)?;
                        Ok(text.bits())
                    })
                    .unwrap();
                for s in &sites {
                    let what = format!("strict {strict} {:?}", s.op);
                    let words = record(&mut iso, fp, s, text);
                    let known = words[0] == crate::ic::KEY_STRING;
                    assert_ne!(known, is_store(s), "{what}: {words:x?}");
                    let h = if known { words[1] } else { UNDEFINED };
                    let acc = int32_bits(41);
                    put(&iso, fp, s, words);
                    let cx = &mut iso.cx;
                    prepare(cx, fp, s, text, acc, QUIET);
                    let r = access_frame(cx, fp, s, acc, h, text);
                    if is_store(s) {
                        assert_eq!(r, acc, "{what}");
                    } else if strict {
                        assert_eq!(r, text, "{what}");
                    } else {
                        let kind = crate::kinds::PRIMITIVE_WRAPPER.get();
                        assert!(crate::kinds::is_object(r), "{what}: {r:#x}");
                        assert_eq!(crate::kinds::cell_kind(r), kind, "{what}");
                    }
                    cx.rt().stack().set_fp(fp);
                }
            }
        });
    });
}

/// A symbol and a BigInt have the ShapeId of a string, so the text comes with the case of a site that has seen
/// strings: they do not get the getter of `String.prototype`, but what entry 24 gives.
#[test]
fn t1_access_frame_gives_no_getter_of_a_string_to_a_symbol() {
    guarded_for(60, || {
        each_way(|| {
            let (mut iso, fp, sites) = setup();
            let [text, symbol, big] = iso
                .with_cx(|cx| {
                    let g = cx.global();
                    let desc = PropertyDescriptor {
                        get: Some(cx.get(g, "t0")?),
                        configurable: Some(true),
                        ..PropertyDescriptor::default()
                    };
                    let proto = cx.intrinsic(crate::IntrinsicId::StringPrototype);
                    assert!(cx.define_own_property(proto, "x", desc)?);
                    let values = [
                        cx.new_string("a text")?.into(),
                        cx.new_symbol(Local::undefined())?.into(),
                        cx.bigint_from_i128(7)?,
                    ];
                    for (name, v) in ["text", "symbol", "big"].into_iter().zip(values) {
                        cx.create_data_property(g, name, v)?;
                    }
                    Ok(values.map(|v: Local| v.bits()))
                })
                .unwrap();
            for s in sites.iter().filter(|s| !is_store(s)) {
                let words = record(&mut iso, fp, s, text);
                assert_eq!(words[0], crate::ic::KEY_STRING, "{s:?}");
                for o in [text, symbol, big] {
                    let run = |iso: &mut Isolate, new: bool| {
                        put(iso, fp, s, words);
                        let cx = &mut iso.cx;
                        prepare(cx, fp, s, o, UNDEFINED, QUIET);
                        let r = if new {
                            access_frame(cx, fp, s, UNDEFINED, words[1], o)
                        } else {
                            access_push(cx, fp, s, UNDEFINED)
                        };
                        let threw = cx.rt().take_pending() != 0;
                        cx.rt().stack().set_fp(fp);
                        (outcome(cx, fp, r), threw)
                    };
                    let (want, got) = (run(&mut iso, false), run(&mut iso, true));
                    assert_eq!((got.0.0, got.1), (want.0.0, want.1), "{s:?} {o:#x}");
                    assert_eq!(got.0.0 == text, o == text, "{s:?} {o:#x}");
                    assert!(got.0.0 != 0 || got.1 || got == want, "{s:?} {o:#x}");
                }
            }
        });
    });
}

/// A case that was right once: the prototype has another accessor, or none.
#[test]
fn t1_access_frame_takes_no_case_that_is_over() {
    guarded_for(60, || {
        each_way(|| {
            let (mut iso, fp, sites) = setup();
            for s in &sites {
                let o = object(&mut iso, "o", "t0", "t1", false);
                let h = case_in(record(&mut iso, fp, s, o), o);
                let acc = int32_bits(4);
                prepare(&mut iso.cx, fp, s, o, acc, QUIET);
                assert_eq!(access_frame(&mut iso.cx, fp, s, acc, h, o), 0);
                assert_eq!(iso.cx.tier.out_acc, layout::ACCESS_PUSHED);
                // The prototype loses the accessor.
                iso.with_cx(|cx| {
                    let (g, key) = (cx.global(), "o");
                    let o = cx.get(g, key)?;
                    let proto =
                        cx.get_prototype_of(o.downcast::<JsObject>().expect("an object"))?;
                    assert!(cx.delete(proto.downcast::<JsObject>().expect("an object"), "x")?);
                    Ok(())
                })
                .unwrap();
                let r = {
                    prepare(&mut iso.cx, fp, s, o, acc, QUIET);
                    access_frame(&mut iso.cx, fp, s, acc, h, o)
                };
                assert_eq!(r, if is_store(s) { acc } else { UNDEFINED }, "{s:?}");
            }
        });
    });
}

/// Two ways to the getter of a prototype: entry 32 has the case of the site, and entry 24 asks
/// `slow::property::load_front`, which at a megamorphic site knows it from the cache of the names above. Both
/// push the frame of the same function, also when the prototype has another getter than at the time of the case.
#[test]
fn t1_access_frame_and_a_megamorphic_site_find_one_getter() {
    guarded_for(60, || {
        each_way(|| {
            let (mut iso, fp, sites) = setup();
            let mega = [HOLE, crate::ic::MEGA];
            for s in sites.iter().filter(|s| !is_store(s)) {
                let o = object(&mut iso, "o", "t0", "t1", false);
                let words = record(&mut iso, fp, s, o);
                let h = case_in(words, o);
                assert_ne!(h, UNDEFINED, "{s:?}");
                // The callee of the frame that an entry pushed; `None`: the miss path ran the getter.
                let run = |iso: &mut Isolate, words: [u64; 2], new: bool| {
                    put(iso, fp, s, words);
                    let cx = &mut iso.cx;
                    prepare(cx, fp, s, o, UNDEFINED, QUIET);
                    let r = if new {
                        access_frame(cx, fp, s, UNDEFINED, h, o)
                    } else {
                        access_push(cx, fp, s, UNDEFINED)
                    };
                    assert!(r == o || (r == 0 && cx.tier.out_acc == layout::ACCESS_PUSHED));
                    // SAFETY: after 0 with that mark `Cx::out_fp` is the frame that the entry made.
                    let f = (r == 0).then(|| unsafe { *cx.out_fp.offset(slot::CALLEE) });
                    cx.rt().stack().set_fp(fp);
                    f
                };
                for name in ["t0", "s0"] {
                    let want = Some(global(&iso, name));
                    if name == "s0" {
                        iso.with_cx(|cx| {
                            let g = cx.global();
                            let o = cx.get(g, "o")?.downcast::<JsObject>().expect("an object");
                            let proto = cx.get_prototype_of(o)?;
                            let desc = PropertyDescriptor {
                                get: Some(cx.get(g, name)?),
                                ..PropertyDescriptor::default()
                            };
                            let proto = proto.downcast::<JsObject>().expect("an object");
                            assert!(cx.define_own_property(proto, "x", desc)?);
                            Ok(())
                        })
                        .unwrap();
                    }
                    // The misses make the entry, at the second one at the latest.
                    let seen = [0; 4].map(|_| run(&mut iso, mega, false));
                    assert!(
                        seen.iter().all(|&f| f.is_none() || f == want),
                        "{name} {s:?}"
                    );
                    assert_eq!(seen[2..], [want, want], "{name} {s:?}");
                    assert_eq!(run(&mut iso, mega, true), want, "{name} {s:?}: the case");
                }
            }
        });
    });
}

#[test]
fn t1_access_frame_reads_a_field_with_no_call() {
    guarded_for(60, || {
        each_way(|| {
            let (mut iso, fp, sites) = setup();
            let o = object(&mut iso, "o", "field", "t1", false);
            for s in sites.iter().filter(|s| !is_store(s)) {
                let h = case_in(record(&mut iso, fp, s, o), o);
                assert_ne!(h, UNDEFINED);
                for budget in [QUIET, 1, 0] {
                    prepare(&mut iso.cx, fp, s, o, UNDEFINED, budget);
                    let reads = || crate::accessor::DIRECT_READS.with(|n| n.get());
                    let before = reads();
                    let r = access_frame(&mut iso.cx, fp, s, UNDEFINED, h, o);
                    assert_eq!(r, int32_bits(7), "{s:?} budget {budget}");
                    // The text reads the field itself.
                    let text = of_site() && with_texts();
                    assert_eq!(reads() == before, text, "{s:?} budget {budget}");
                    assert_eq!(iso.cx.budget, budget, "{s:?}");
                }
            }
        });
    });
}

/// The text looks for `return this.#name`, whose first instruction is also that of `return v` for a `v` of the
/// context: 3 bytes, which can be the last ones of their memory.
#[test]
fn t1_access_frame_reads_no_byte_after_the_code() {
    guarded_for(60, || {
        each_way(|| {
            let (mut iso, fp, sites) = setup();
            let o = object(&mut iso, "o", "s0", "t1", false);
            // 3 bytes at the end of a page. No access is possible to the next one.
            let page = ep9_platform::va::page_size();
            let size = ep9_platform::va::allocation_granularity().max(2 * page);
            let pages = ep9_platform::va::Reservation::reserve(size).unwrap();
            pages.commit(0, page).unwrap();
            let body = [Opcode::LdaCurrentContextSlot as u8, 0, Opcode::Return as u8];
            let code: *mut u8 =
                core::ptr::with_exposed_provenance_mut(pages.base() + page - body.len());
            let s = sites.iter().find(|s| !is_store(s)).unwrap();
            let h = case_in(record(&mut iso, fp, s, o), o);
            assert_ne!(h, UNDEFINED);
            let fi = function_info(global(&iso, "s0"));
            // SAFETY: the page is committed, and no other thread and no reference to the field is there. The
            // test does not run the function. It gets its code back.
            let saved = unsafe {
                code.copy_from_nonoverlapping(body.as_ptr(), body.len());
                let at = core::ptr::addr_of!(fi.code).cast_mut();
                at.replace(code)
            };
            prepare(&mut iso.cx, fp, s, o, UNDEFINED, QUIET);
            let r = access_frame(&mut iso.cx, fp, s, UNDEFINED, h, o);
            // SAFETY: as above.
            unsafe { core::ptr::addr_of!(fi.code).cast_mut().write(saved) };
            assert_eq!(r, 0, "the frame of the getter");
        });
    });
}

/// A frame can end at the end of the VM stack. The text of a site in it writes the words before it asks an
/// entry, and entry 24 writes the second one again.
#[test]
fn t1_access_frame_has_room_above_the_last_frame() {
    const { assert!(VmStack::SITE_ROOM >= layout::ACCESS_SLOTS) };
    let stack = VmStack::new(64);
    let end = stack.end();
    for k in 0..layout::ACCESS_SLOTS {
        // SAFETY: `VmStack::new` allocates `PAST_END` slots past `end`, zeroed. (Miri checks it.)
        let old = unsafe { end.add(k).replace(UNDEFINED) };
        assert_eq!(old, 0, "word {k}");
    }
}

/// Entry 32 (`access_frame` -> `rt_access_getter`) for host `short_getter` (`leaf::GETTER`) and
/// `short_getter_gc` (`leaf::GETTER_GC`): own and prototype accessors, allocating form, decline and
/// throwing fallback, cross-realm getter, setter-only pair, stack-limit edge, and `accessor_code`.
#[test]
fn t1_access_frame_runs_host_short_getters_and_gc_getters() {
    use crate::{Args, HostForm, HostTable, JsResult, Local};

    fn full_get<'s>(
        cx: &mut crate::Cx<'s>,
        this: Local<'s>,
        args: Args<'s>,
        _: Local<'s>,
    ) -> JsResult<Local<'s>> {
        if this.is_null() {
            return Err(cx.throw_type_error("null receiver"));
        }
        let tag = cx.get_v(cx.closure_data(args.callee()), "0")?;
        let y = cx.get_v(this, "y")?;
        if y.as_int32() == Some(99) {
            return Err(cx.throw_type_error("planned getter throw"));
        }
        let a = cx.to_string(tag)?;
        let b = cx.to_string(y)?;
        Ok(cx.string_concat(a, b)?.into())
    }

    thread_local! {
        static PURE_HITS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
        static ALLOC_HITS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
    }

    struct PureGet;
    impl HostForm for PureGet {
        fn answer<'s>(
            cx: &mut crate::Cx<'s>,
            this: Local<'s>,
            data: Local<'s>,
            _: Local<'s>,
        ) -> Option<Local<'s>> {
            PURE_HITS.with(|h| h.set(h.get() + 1));
            let y = cx.stored_prop(this, cx.as_key(cx.dense_element(data.as_object()?, 1)?)?)?;
            (y.as_int32() == Some(7)).then(|| cx.dense_element(data.as_object()?, 2))?
        }
    }

    struct AllocGet;
    impl HostForm for AllocGet {
        fn answer<'s>(
            cx: &mut crate::Cx<'s>,
            this: Local<'s>,
            data: Local<'s>,
            _: Local<'s>,
        ) -> Option<Local<'s>> {
            ALLOC_HITS.with(|h| h.set(h.get() + 1));
            let y = cx.stored_prop(this, cx.as_key(cx.dense_element(data.as_object()?, 1)?)?)?;
            let n = y.as_int32()?;
            if n != 7 {
                return None;
            }
            let tag = cx.dense_element(data.as_object()?, 0)?.as_string()?;
            let s = cx.new_string(&format!("{n}")).ok()?;
            cx.string_concat(tag, s).ok().map(Into::into)
        }
    }

    fn host_getters(t: &mut HostTable) {
        t.getter("pureG", full_get).short_getter::<PureGet>();
        t.getter("gcG", full_get).short_getter_gc::<AllocGet>();
    }

    guarded_for(60, || {
        each_way(|| {
            let (mut iso, fp, sites) = setup();
            let make_holder = |iso: &mut Isolate, label: &str| {
                iso.with_cx(|cx| {
                    let tag = cx.new_string(label)?;
                    let yk = cx.key("y").value();
                    let pre = cx.new_string(&format!("{label}7"))?;
                    let d = cx.new_record(&[tag.into(), yk, pre.into()]);
                    let h = cx.new_object();
                    cx.define_host_members(h, host_getters, d)?;
                    let pure_g = cx.get_own_property(h, "pureG")?.unwrap().get.unwrap();
                    let gc_g = cx.get_own_property(h, "gcG")?.unwrap().get.unwrap();
                    let g = cx.global();
                    let k_pure = format!("{label}_pure");
                    let k_gc = format!("{label}_gc");
                    cx.create_data_property(g, k_pure.as_str(), pure_g)?;
                    cx.create_data_property(g, k_gc.as_str(), gc_g)?;
                    Ok(())
                })
                .unwrap();
            };
            make_holder(&mut iso, "local");

            // Cross-realm `gcG` getter.
            iso.with_cx(|cx| {
                let other = cx.create_realm()?;
                let xgc = cx.with_realm(other, |cx| {
                    let tag = cx.new_string("other")?;
                    let yk = cx.key("y").value();
                    let pre = cx.new_string("other7")?;
                    let d = cx.new_record(&[tag.into(), yk, pre.into()]);
                    let h = cx.new_object();
                    cx.define_host_members(h, host_getters, d)?;
                    Ok(cx.get_own_property(h, "gcG")?.unwrap().get.unwrap())
                })?;
                let g = cx.global();
                cx.create_data_property(g, "other_gc", xgc)?;
                Ok(())
            })
            .unwrap();

            let o_pure = object(&mut iso, "hp", "local_pure", "", false);
            let o_gc = object(&mut iso, "hgc", "local_gc", "", false);
            let o_gc_own = object(&mut iso, "hgc_own", "local_gc", "", true);
            let o_other = object(&mut iso, "hother", "other_gc", "", false);
            let o_decline = object(&mut iso, "hdec", "local_gc", "", false);
            let o_throw = object(&mut iso, "hthr", "local_gc", "", false);
            iso.with_cx(|cx| {
                let g = cx.global();
                let d = cx.get(g, "hdec")?.as_object().unwrap();
                cx.put(d, "y", Local::int32(8))?;
                Ok(())
            })
            .unwrap();

            let load_sites: Vec<Site> = sites.into_iter().filter(|s| !is_store(s)).collect();
            for (label, o, expect_str, expect_throw, expect_pure, expect_alloc) in [
                ("pure hit", o_pure, Some("local7"), false, true, false),
                ("gc proto hit", o_gc, Some("local7"), false, false, true),
                ("gc own hit", o_gc_own, Some("local7"), false, false, true),
                (
                    "gc cross-realm",
                    o_other,
                    Some("other7"),
                    false,
                    false,
                    false,
                ),
                ("gc decline", o_decline, Some("local8"), false, false, true),
                ("gc throw", o_throw, None, true, false, true),
            ] {
                for s in &load_sites {
                    if expect_throw {
                        iso.with_cx(|cx| {
                            let t = cx.get(cx.global(), "hthr")?.as_object().unwrap();
                            cx.put(t, "y", Local::int32(7))
                        })
                        .unwrap();
                    }
                    let words = record(&mut iso, fp, s, o);
                    if expect_throw {
                        iso.with_cx(|cx| {
                            let t = cx.get(cx.global(), "hthr")?.as_object().unwrap();
                            cx.put(t, "y", Local::int32(99))
                        })
                        .unwrap();
                    }
                    let h = case_in(words, o);
                    assert_ne!(h, UNDEFINED, "{label} {s:?}");
                    for budget in [QUIET, 1, 0] {
                        let run = |iso: &mut Isolate, new: bool| {
                            put(iso, fp, s, words);
                            PURE_HITS.with(|c| c.set(0));
                            ALLOC_HITS.with(|c| c.set(0));
                            let cx = &mut iso.cx;
                            prepare(cx, fp, s, o, UNDEFINED, budget);
                            let r = if new {
                                access_frame(cx, fp, s, UNDEFINED, h, o)
                            } else {
                                access_push(cx, fp, s, UNDEFINED)
                            };
                            let pending = cx.rt().take_pending();
                            cx.rt().stack().set_fp(fp);
                            let ph = PURE_HITS.with(|c| c.get());
                            let ah = ALLOC_HITS.with(|c| c.get());
                            (r, pending != 0, ph, ah)
                        };
                        let (want_r, want_t, want_ph, want_ah) = run(&mut iso, false);
                        let (got_r, got_t, got_ph, got_ah) = run(&mut iso, true);
                        assert_eq!(
                            (got_r == 0, got_t),
                            (expect_throw, expect_throw),
                            "{label} {budget}"
                        );
                        assert_eq!(want_t, expect_throw, "{label} {budget} push");
                        assert_eq!(got_ph > 0, expect_pure, "{label} {budget} pure_hits");
                        assert_eq!(want_ph > 0, expect_pure, "{label} {budget} push pure_hits");
                        assert_eq!(got_ah > 0, expect_alloc, "{label} {budget} alloc_hits");
                        assert_eq!(
                            want_ah > 0,
                            expect_alloc,
                            "{label} {budget} push alloc_hits"
                        );
                        if let Some(expected) = expect_str {
                            let show = |iso: &mut Isolate, v: u64| {
                                iso.with_cx(|cx| {
                                    let v: Local<'_> = Local::from_bits(v);
                                    Ok(cx.display(v))
                                })
                                .unwrap()
                            };
                            assert_eq!(show(&mut iso, got_r), expected, "{label} {budget}");
                            assert_eq!(show(&mut iso, want_r), expected, "{label} {budget} push");
                        }
                    }
                }
            }
        });
    });
}

/// Global accessor loads (`slow::property::global_value`) must reuse `accessor::call_getter` so a
/// warmed field getter (`get() { return this.y }`) still takes its frame-free direct read even with
/// zero VM stack room for another frame, and setter-only global pairs return `undefined`.
#[test]
fn t1_access_frame_global_load_keeps_frame_free_field_getter() {
    guarded_for(60, || {
        let (mut iso, fp, _) = setup();
        let (gfield_key, gsetonly_key) = iso
            .with_cx(|cx| {
                let g = cx.global();
                let field_g = cx.get(g, "field")?;
                let s0 = cx.get(g, "s0")?;
                cx.put(g, "y", Local::int32(42))?;
                assert!(cx.define_own_property(
                    g,
                    "gfield",
                    PropertyDescriptor {
                        get: Some(field_g),
                        configurable: Some(true),
                        ..PropertyDescriptor::default()
                    },
                )?);
                assert!(cx.define_own_property(
                    g,
                    "gsetonly",
                    PropertyDescriptor {
                        set: Some(s0),
                        configurable: Some(true),
                        ..PropertyDescriptor::default()
                    },
                )?);
                // Warm `field` on `globalThis` so `accessor::direct_read` has its cached shape.
                for _ in 0..16 {
                    assert_eq!(cx.get(g, "gfield")?.as_int32(), Some(42));
                }
                Ok((cx.key("gfield").bits(), cx.key("gsetonly").bits()))
            })
            .unwrap();

        let cx = &mut iso.cx;
        let saved_limit = cx.stack_limit;
        cx.rt().stack().set_fp(fp);
        cx.budget = QUIET;
        // Zero room for pushing another VM frame: direct read must still succeed without throwing.
        cx.stack_limit = top(fp);
        let r = crate::interp::slow::property::global_value(cx, gfield_key, false);
        assert_eq!(r, int32_bits(42), "global field getter should not throw");
        assert_eq!(cx.rt().pending(), 0, "no pending exception");
        assert_eq!(cx.budget, QUIET, "frame-free direct read spends no budget");

        let r_set = crate::interp::slow::property::global_value(cx, gsetonly_key, false);
        assert_eq!(r_set, UNDEFINED, "setter-only global accessor is undefined");
        assert_eq!(cx.rt().pending(), 0);
        cx.stack_limit = saved_limit;

        // A TypedArray on `globalThis`'s prototype chain must short-circuit canonical numeric keys
        // (`-0`) via `[[HasProperty]]` without invoking an inherited prototype accessor.
        let neg_zero_key = iso
            .with_cx(|cx| {
                let g = cx.global();
                let ta_proto = cx.new_object();
                let getter = cx.get(g, "C")?; // ClassConstructor throws TypeError if called
                assert!(cx.define_own_property(
                    ta_proto,
                    "-0",
                    PropertyDescriptor {
                        get: Some(getter),
                        configurable: Some(true),
                        ..PropertyDescriptor::default()
                    },
                )?);
                let buf = crate::array_buffer::allocate(cx.rt(), crate::frame::NULL, 1, None)
                    .expect("ArrayBuffer");
                let ta_bits =
                    crate::typed_array::new_view(cx.rt(), ta_proto.bits(), 1, buf, 0, Some(1))
                        .expect("Uint8Array");
                let ta: Local<'_> = Local::from_bits(ta_bits);
                cx.set_prototype_of(g, ta)?;
                Ok(cx.key("-0").bits())
            })
            .unwrap();
        let cx = &mut iso.cx;
        cx.rt().stack().set_fp(fp);
        // `typeof -0` global load: TypedArray [[HasProperty]] is false -> undefined (getter not called).
        assert_eq!(
            crate::interp::slow::property::global_value(cx, neg_zero_key, true),
            UNDEFINED
        );
        assert_eq!(cx.rt().pending(), 0);
        // Plain global load: ReferenceError (not TypeError from calling `C`).
        assert_eq!(
            crate::interp::slow::property::global_value(cx, neg_zero_key, false),
            0
        );
        let err = cx.rt().take_pending();
        assert_ne!(err, 0);
        let err_name = iso
            .with_cx(|cx| {
                let v: Local<'_> = Local::from_bits(err);
                let name = cx.get_v(v, "name")?;
                Ok(cx.display(name))
            })
            .unwrap();
        assert_eq!(err_name, "ReferenceError");

        // `rt_load_global` must reject a truncated global-load opcode byte at the tail of a
        // function's bytecode instead of reading past `code_len`.
        let mut iso2 = Isolate::new(config(Dispatch::DEFAULT, false)).unwrap();
        for op in [Opcode::LdaGlobal, Opcode::LdaGlobalInsideTypeof] {
            let mut f = Asm::new(meta("trunc", 0, 0, 0, 0));
            f.b.lda_smi(i32::from(op as u8)).return_();
            let mut sc = Asm::script(0);
            let c = sc.b.function_constant(FunctionId(1));
            sc.b.create_closure(c, sc.closure, 0);
            sc.sta_global("trunc");
            sc.b.lda_undefined().return_();
            let u = unit("", vec![sc.finish(), f.finish()]);
            iso2.with_cx(|cx| cx.run_script(u, "trunc.js").map(|_| ()))
                .unwrap();
            let tf = global(&iso2, "trunc");
            let tfi = function_info(tf);
            // `[LdaSmi, op, Return]`: byte 1 matches `op` with only 2 bytes remaining (< 3).
            assert_eq!(tfi.code_len, 3);
            let cx: &mut Cx = &mut iso2.cx;
            let base = cx.rt().stack().base();
            // SAFETY: stack is empty; pushing a clean frame for the verified `trunc` function.
            let tfp = unsafe {
                crate::call::push_frame(
                    base,
                    cx.stack_limit,
                    tfi,
                    tf,
                    UNDEFINED,
                    0,
                    |_| UNDEFINED,
                    core::ptr::null_mut(),
                    EXIT_STUB.as_ptr(),
                    function_context(tf),
                    UNDEFINED,
                )
                .unwrap()
            };
            cx.rt().stack().set_fp(tfp);
            // SAFETY: `RuntimeTable::load_global` contract on the live top frame `tfp`.
            let r = unsafe {
                (crate::native::RUNTIME_TABLE.load_global)(
                    core::ptr::from_mut::<Cx>(cx).cast::<NativeCx>(),
                    tfp,
                    1,
                )
            };
            cx.rt().stack().set_fp(core::ptr::null_mut());
            assert_eq!(r, 0, "truncated {op:?} must throw");
            let err = cx.rt().take_pending();
            assert_ne!(err, 0);
            let msg = iso2
                .with_cx(|cx| {
                    let v: Local<'_> = Local::from_bits(err);
                    let m = cx.get_v(v, "message")?;
                    Ok(cx.display(m))
                })
                .unwrap();
            assert!(msg.contains("no global load at offset 1"), "got {msg}");
        }
    });
}

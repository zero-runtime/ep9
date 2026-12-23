//! LIST-FIT (car 3; the merge head: always on): the `new Array()` arm of
//! `interp/slow/call.rs` `host_construct` (`list_fit_arm`). With the arm on, an unprefixed
//! `Construct` of the builtin `Array` (under any name) with no argument and new.target = the
//! callee, in the current realm, gives a new empty Array with no host call; every other
//! construct, and every construct with the arm off or the human fast paths off, takes the base
//! steps. The arm's arrays are the base's arrays (the same shape, length, elements and
//! prototype), and at the VM and native stack limits the arm gives the base's result
//! (redesign D-11). A test turns the arm off on its thread with `natives::list_fit::ARM_OFF`
//! (the base steps), so it compares the arm with the base in one process.

use super::calls::RUN_HOST;
#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
use super::calls::{STACK_AT, run_below, stack_at};
use super::{Asm, config, isolate, on_big_stack, take_output, unit};
use crate::call::HOST_ENTRY_HITS;
use crate::natives::list_fit::{ARM_HITS, ARM_OFF};
use crate::object::{self, obj};
use crate::{Args, Cx, Dispatch, JsResult, Local, kinds, shape};
use ep9_bytecode::{RegisterList, VerifiedUnit};

/// The results `r0` .. `r9` of [`cases`].
const CASES: usize = 10;

/// The script of the cases; case k stores its result in the global `r<k>`:
///
/// | k | construct | arm |
/// |---|---|---|
/// | 0 | `new Array()` | yes |
/// | 1 | `new B()`, `B = Array` (the builtin under another name) | yes |
/// | 2 | `new Array(3)` | no: an argument |
/// | 3 | `new Array(1, 2)` | no: arguments |
/// | 4 | `Array()` (a call) | no: not a construct |
/// | 5 | `new Array()` with new.target `Object` (as `Reflect.construct(Array, [], Object)`) | no |
/// | 6 | `new Array()` with the callee in r150 (a `Wide` construct) | no: `do_call` |
/// | 7 | `new A2()`, `A2` = `Array` of a second realm | no: the realm |
/// | 8 | `new Object()` | no: another host constructor |
/// | 9 | `new Array()` 20 times in a loop (the last one) | yes, 20 |
fn cases() -> VerifiedUnit {
    let mut s = Asm::script(0);
    let l = s.b.new_register_list(2);
    let big = s.b.new_register_list(160);
    let i = s.b.new_register();
    let (f, call) = (s.f, s.call);
    let e = RegisterList::EMPTY;
    let one = RegisterList::new(l.get(0).local_index().unwrap(), 1);
    s.construct_global("Array", e).sta_global("r0");
    s.lda_global("Array").sta_global("B");
    s.construct_global("B", e).sta_global("r1");
    s.b.lda_smi(3).star(l.get(0));
    s.construct_global("Array", one).sta_global("r2");
    s.b.lda_smi(1).star(l.get(0)).lda_smi(2).star(l.get(1));
    s.construct_global("Array", l).sta_global("r3");
    s.lda_global("Array");
    s.b.star(f).call_undefined_receiver0(f, call);
    s.sta_global("r4");
    s.lda_global("Array");
    s.b.star(f);
    s.lda_global("Object");
    s.b.construct(f, e, 0, call);
    s.sta_global("r5");
    s.lda_global("Array");
    s.b.star(big.get(150)).construct(big.get(150), e, 0, call);
    s.sta_global("r6");
    s.construct_global("A2", e).sta_global("r7");
    s.construct_global("Object", e).sta_global("r8");
    s.b.lda_zero().star(i);
    let head = s.b.bound_label();
    let exit = s.b.new_label();
    s.b.lda_smi(20).test_less_than(i, s.cmp).jump_if_false(exit);
    s.construct_global("Array", e).sta_global("r9");
    s.b.ldar(i).inc(s.bin).star(i).jump_loop(head, 0, s.loop_);
    s.b.bind(exit);
    s.b.lda_undefined().return_();
    unit("", vec![s.finish()])
}

/// What a result is: an Array or not, its shape (so its prototype, kind and own keys), its
/// length, whether it has an elements cell (an Array), and its prototype.
type Facts = (bool, u64, u32, bool, u64);

fn facts(v: u64) -> Facts {
    let e = if kinds::is_array(v) {
        kinds::is_cell_bits(object::rd(object::cell(v), obj::ELEMENTS))
    } else {
        false
    };
    let len = if kinds::is_array(v) {
        object::array_len(v)
    } else {
        0
    };
    (
        kinds::is_array(v),
        shape::shape_of(v),
        len,
        e,
        object::proto_of(v),
    )
}

/// The runs of [`run_cases`]: per run, the facts of `r0` .. `r9` and the arm hits; then the
/// prototypes (the realm's %Array.prototype%, %Object.prototype%, the second realm's
/// %Array.prototype%).
type Runs = ([(Vec<Facts>, u64); 2], [u64; 3]);

/// One run of [`cases`] in one isolate of `d` (GC stress or not): the base run (arm off), then
/// the run with the arm on and the fast paths `on`, in the same isolate.
fn run_cases(d: Dispatch, stress: bool, on: bool) -> Runs {
    let _one = RUN_HOST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    on_big_stack(move || {
        let mut iso = isolate(config(d, stress));
        take_output();
        let r = iso.with_cx_checkpoint(|cx| {
            let g1 = cx.global();
            let g2 = cx.create_realm()?;
            let a2 = cx.get(g2, "Array")?;
            cx.set(g1, "A2", a2, true)?;
            let mut runs = Vec::new();
            for (arm, fast) in [(false, true), (true, on)] {
                // A sentinel in each result slot: a run that skips the store of a result
                // fails below, and no slot keeps the value of the run before.
                let g = cx.global();
                for k in 0..CASES {
                    cx.set(g, format!("r{k}").as_str(), Local::int32(-1), true)?;
                }
                ARM_OFF.set(!arm);
                cx.set_human_fast_paths(fast);
                ARM_HITS.with(|h| h.set(0));
                let r = cx.run_script(cases(), "list-fit.js");
                cx.set_human_fast_paths(true);
                r?;
                let g1 = cx.global();
                let mut v = Vec::new();
                for k in 0..CASES {
                    let x = cx.get(g1, format!("r{k}").as_str())?;
                    assert_ne!(
                        x.bits(),
                        Local::int32(-1).bits(),
                        "{} stress={stress} on={on} arm={arm}: r{k} was not stored",
                        d.name()
                    );
                    // Keep the base run's results alive and apart from the next run's.
                    cx.set(g1, format!("z{arm}r{k}").as_str(), x, true)?;
                    v.push(facts(x.bits()));
                }
                runs.push((v, ARM_HITS.with(|h| h.get())));
            }
            ARM_OFF.set(false);
            let a1 = cx.get(g1, "Array")?;
            let p1 = cx.get_v(a1, "prototype")?;
            let o1 = cx.get(g1, "Object")?;
            let po = cx.get_v(o1, "prototype")?;
            let a2 = cx.get(g2, "Array")?;
            let p2 = cx.get_v(a2, "prototype")?;
            let second = runs.pop().unwrap();
            let first = runs.pop().unwrap();
            Ok(([first, second], [p1.bits(), po.bits(), p2.bits()]))
        });
        assert_eq!(take_output(), Vec::<String>::new(), "{}", d.name());
        iso.collect_garbage();
        iso.verify_heap().unwrap();
        match r {
            Ok(r) => r,
            Err(e) => panic!("{} stress={stress} on={on}: uncaught {e}", d.name()),
        }
    })
}

/// The arm answers cases 0, 1 and 9 (22 constructs) with the arm on and the fast paths on, and
/// none with the fast paths off; the arm off answers none. Each result has the facts of the
/// base's result in the same isolate: the same shape, length, elements and prototype. The base
/// results are the spec results (the prototypes per case). Every dispatch expansion, with and
/// without GC stress.
#[test]
fn the_arm_answers_new_array_with_no_argument_only() {
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            for (on, hits) in [(true, 22), (false, 0)] {
                let label = format!("{} stress={stress} on={on}", d.name());
                let ([(base, base_hits), (arm, arm_hits)], [p1, po, p2]) = run_cases(d, stress, on);
                assert_eq!(base_hits, 0, "{label}: the arm ran with the arm off");
                assert_eq!(arm_hits, hits, "{label}");
                assert_eq!(arm, base, "{label}");
                for (k, x) in base.iter().enumerate() {
                    let proto = match k {
                        5 | 8 => po,
                        7 => p2,
                        _ => p1,
                    };
                    assert_eq!(x.4, proto, "{label}: r{k} prototype");
                    assert_eq!(x.0, k != 8, "{label}: r{k} is an Array");
                }
                let lens: Vec<u32> = base.iter().map(|x| x.2).collect();
                assert_eq!(lens, [0, 0, 3, 2, 0, 0, 0, 0, 0, 0], "{label}");
            }
        }
    }
}

/// The script `return new Array()`.
fn new_array() -> VerifiedUnit {
    let mut s = Asm::script(0);
    s.construct_global("Array", RegisterList::EMPTY);
    s.b.return_();
    unit("", vec![s.finish()])
}

/// The script `return stackAt()`: a host call at the place of the construct of
/// [`new_array`] (the probe of the native stack sweep).
#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
fn stack_at_call() -> VerifiedUnit {
    let mut s = Asm::script(0);
    let (f, call) = (s.f, s.call);
    s.lda_global("stackAt");
    s.b.star(f).call_undefined_receiver0(f, call);
    s.b.return_();
    unit("", vec![s.finish()])
}

/// One run of `make` on `iso` with the arm on or off (`arm`): (result, the constructs the arm
/// answered, the host constructs that reached `host_construct`).
fn once(
    iso: &mut crate::Isolate,
    make: fn() -> VerifiedUnit,
    arm: bool,
) -> (Result<String, String>, u64, u64) {
    ARM_OFF.set(!arm);
    ARM_HITS.with(|h| h.set(0));
    HOST_ENTRY_HITS.with(|h| h.set(0));
    let r = iso.with_cx_checkpoint(|cx| cx.run_script(make(), "a.js").map(|v| cx.display(v)));
    ARM_OFF.set(false);
    (
        r.map_err(|e| e.message),
        ARM_HITS.with(|h| h.get()),
        HOST_ENTRY_HITS.with(|h| h.get()),
    )
}

/// The counts of a stack sweep: the runs where the base answered, where the base threw at the
/// construct (it reached `host_construct` and threw the RangeError of the host call), where
/// the arm answered, and where the arm declined and the base answered.
#[derive(Debug, Default)]
struct Sweep {
    base_answered: u32,
    base_threw_at_the_construct: u32,
    arm_answered: u32,
    arm_declined: u32,
}

impl Sweep {
    /// Checks one point: the run with the arm on (`s`) has the result of the run with the arm
    /// off (`z`, the base); then counts it.
    fn count(
        &mut self,
        s: &(Result<String, String>, u64, u64),
        z: &(Result<String, String>, u64, u64),
        label: &str,
    ) {
        assert_eq!(s.0, z.0, "{label}: arm on {s:?}, arm off {z:?}");
        assert_eq!(z.1, 0, "{label}: the arm ran with the arm off");
        match (&z.0, z.2) {
            (Ok(_), 1) => {
                self.base_answered += 1;
                match (s.1, s.2) {
                    (1, 1) => self.arm_answered += 1,
                    (0, 1) => self.arm_declined += 1,
                    other => panic!("{label}: arm on {other:?}"),
                }
            }
            (Err(_), 1) => {
                assert_eq!((s.1, s.2), (0, 1), "{label}");
                self.base_threw_at_the_construct += 1;
            }
            // The entry of the script threw: no construct ran.
            (Err(_), 0) => assert_eq!((s.1, s.2), (0, 0), "{label}"),
            other => panic!("{label}: arm off {other:?}"),
        }
    }
}

/// D-11, the VM stack: with the VM stack limit at each slot from the stack base up,
/// `new Array()` gives the same result with the arm on and off: an empty Array, or the
/// RangeError of the base where the host frame does not fit. Both kinds occur, and the arm
/// answers wherever the base answers. Every dispatch expansion.
#[test]
fn the_arm_keeps_the_vm_stack_test_of_the_host_call() {
    for &d in Dispatch::ALL {
        let sweep = on_big_stack(move || {
            let mut iso = isolate(config(d, false));
            let saved = iso.cx.stack_limit;
            let base = iso.rt.stack().base();
            let mut sweep = Sweep::default();
            for k in 0..=96 {
                let label = format!("{} limit base + {k}", d.name());
                iso.cx.stack_limit = base.wrapping_add(k);
                let s = once(&mut iso, new_array, true);
                let z = once(&mut iso, new_array, false);
                iso.cx.stack_limit = saved;
                sweep.count(&s, &z, &label);
            }
            iso.collect_garbage();
            iso.verify_heap().unwrap();
            sweep
        });
        let label = format!("{}: {sweep:?}", d.name());
        assert!(sweep.base_threw_at_the_construct > 0, "{label}");
        assert_eq!(sweep.arm_answered, sweep.base_answered, "{label}");
        assert!(sweep.arm_answered > 0, "{label}");
        assert_eq!(sweep.arm_declined, 0, "{label}: a decline with room");
    }
}

/// D-11, the native stack: `new Array()` runs with the native stack pointer at each 16 bytes
/// of a window around the native limit (`run_below`), and gives the same result with the arm
/// on and off: an empty Array, or the RangeError of the base's native stack test. Both kinds
/// occur; the arm answers far from the limit and declines near it
/// (`call::HOST_ARM_NATIVE_SLACK`), where the base answers. The window: the stack pointer of a
/// host call at the same place (`stackAt()`) from `HOST_ARM_NATIVE_SLACK` + 24 KiB above the
/// limit to 4 KiB below it, and on (at most 64 KiB) until the construct throws. The two need other
/// amounts of native stack in a debug build: `new Array()` passes through `slow::call`, whose
/// frame is large at opt-level 0, and `stackAt()` does not. Every dispatch expansion.
#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
#[test]
fn the_arm_keeps_the_native_stack_test_of_the_host_call() {
    use crate::call::HOST_ARM_NATIVE_SLACK;
    for &d in Dispatch::ALL {
        let sweep = on_big_stack(move || {
            let mut iso = isolate(config(d, false));
            iso.register_host_function("stackAt", 0, stack_at);
            let limit = iso.rt.native_limit;
            let mut probe = None;
            run_below(0, &mut || {
                probe = Some(once(&mut iso, stack_at_call, false).0);
            });
            assert_eq!(probe, Some(Ok("0".to_string())), "{}", d.name());
            let at = STACK_AT.get();
            assert!(
                at > limit + (64 << 10),
                "{}: stack {at:#x}, limit {limit:#x}",
                d.name()
            );
            let n0 = at - limit;
            let mut sweep = Sweep::default();
            let mut n = n0 - HOST_ARM_NATIVE_SLACK - (24 << 10);
            while n <= n0 + (4 << 10)
                || (sweep.base_threw_at_the_construct == 0 && n <= n0 + (64 << 10))
            {
                let mut runs = None;
                run_below(n, &mut || {
                    let s = once(&mut iso, new_array, true);
                    let z = once(&mut iso, new_array, false);
                    runs = Some((s, z));
                });
                let (s, z) = runs.expect("the run");
                sweep.count(&s, &z, &format!("{} n0 {n0} n {n}", d.name()));
                n += 16;
            }
            iso.collect_garbage();
            iso.verify_heap().unwrap();
            sweep
        });
        let label = format!("{}: {sweep:?}", d.name());
        assert!(sweep.base_threw_at_the_construct > 0, "{label}");
        assert_eq!(
            sweep.arm_answered + sweep.arm_declined,
            sweep.base_answered,
            "{label}"
        );
        assert!(sweep.arm_answered > 0, "{label}");
        assert!(sweep.arm_declined > 0, "{label}");
    }
}

/// The seam's builtin test reads the host function, not the name or the realm: true for the
/// `Array` of each realm and for `Array` under another name, false for `Object` and for a
/// host function of a test.
#[test]
fn the_seam_test_is_the_array_builtin() {
    use crate::natives::list_fit::is_array_constructor;
    on_big_stack(|| {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        iso.register_host_function("zero", 0, zero);
        let hosts = iso
            .with_cx_checkpoint(|cx| {
                let g1 = cx.global();
                let g2 = cx.create_realm()?;
                let a = cx.get(g1, "Array")?;
                cx.set(g1, "B", a, true)?;
                let mut v = Vec::new();
                let names = [
                    (g1, "Array"),
                    (g2, "Array"),
                    (g1, "B"),
                    (g1, "Object"),
                    (g1, "zero"),
                ];
                for (g, name) in names {
                    let f = cx.get(g, name)?.bits();
                    let h = object::function_info(f).host.expect("a host function");
                    v.push(is_array_constructor(h));
                }
                Ok(v)
            })
            .unwrap();
        assert_eq!(hosts, [true, true, true, false, false]);
    });
}

/// `zero()`: a host function of a test; gives 0.
fn zero<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::int32(0))
}

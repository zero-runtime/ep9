//! The refusals of the translator (the T1 S4 design, section 4): each one is a function cause,
//! never an opcode. H38 R10: T1 compiles only a function with a feedback vector and makes none
//! (the translator has no vector to make: a request without one is refused before any code).

mod common;

use common::{CORPUS, request, unit};
use ep9_baseline::request::flags;
use ep9_baseline::{Arch, Control, DataReg, Refusal, translate};

fn first_function() -> ep9_bytecode::Function {
    let u = unit(CORPUS[0]);
    u.functions[1].clone()
}

#[test]
fn r10_a_function_without_a_vector_is_refused() {
    let f = first_function();
    for arch in [Arch::A64, Arch::X64] {
        let mut r = request(&f, arch, DataReg::Vector);
        assert!(translate(&r).is_ok(), "{arch:?}: the control compiles");
        r.has_vector = false;
        assert_eq!(translate(&r).err(), Some(Refusal::NoVector), "{arch:?}");
    }
}

#[test]
fn the_function_causes() {
    let f = first_function();
    let base = request(&f, Arch::A64, DataReg::Vector);
    // Unit text of a generator function: `ep9_vm` installs none (H14).
    for bits in [flags::GENERATOR, flags::ASYNC_GENERATOR] {
        let r = ep9_baseline::CompileRequest {
            flags: bits,
            data: DataReg::UnitRw { slot: 0 },
            ..base
        };
        let want = Some(Refusal::Generator);
        assert_eq!(translate(&r).err(), want, "flags {bits}");
    }
    // JIT text of a generator, an async function and a class constructor.
    for bits in [
        flags::GENERATOR,
        flags::ASYNC_GENERATOR,
        flags::ASYNC,
        flags::CLASS_CONSTRUCTOR,
    ] {
        let r = ep9_baseline::CompileRequest {
            flags: bits,
            ..base
        };
        assert!(translate(&r).is_ok(), "flags {bits} translates");
    }
    let r = ep9_baseline::CompileRequest {
        debug: true,
        ..base
    };
    assert_eq!(translate(&r).err(), Some(Refusal::Debug));
    // Form T is built (the CALL car): no control form is refused now.
    let r = ep9_baseline::CompileRequest {
        control: Control::Threaded,
        ..base
    };
    assert!(translate(&r).is_ok(), "form T translates");
}

/// The cause numbers are 1 to `LAST_CAUSE`, one per cause (0 is no refusal; `TierCx::refuse`
/// takes up to 63).
#[test]
fn the_cause_numbers() {
    let all = [
        Refusal::NoVector,
        Refusal::Generator,
        Refusal::ClassConstructor,
        Refusal::Debug,
        Refusal::ControlForm(Control::Threaded),
        Refusal::Bytecode(0),
        Refusal::Emit,
    ];
    let mut n: Vec<u8> = all.iter().map(|r| r.cause()).collect();
    n.sort_unstable();
    assert_eq!(n, (1..=Refusal::LAST_CAUSE).collect::<Vec<_>>());
}

/// Every function of the corpus compiles for both targets, both data forms and both control
/// forms: no opcode is refused (S4b compiles every opcode).
#[test]
fn no_opcode_is_refused() {
    for src in CORPUS {
        let u = unit(src);
        for (i, f) in u.functions.iter().enumerate() {
            for arch in [Arch::A64, Arch::X64] {
                for data in [DataReg::Vector, DataReg::UnitRw { slot: 3 }] {
                    for control in [Control::Nested, Control::Threaded] {
                        let r = ep9_baseline::CompileRequest {
                            control,
                            ..request(f, arch, data)
                        };
                        if let Err(e) = translate(&r) {
                            panic!("{src}: function {i} {arch:?} {data:?} {control:?}: {e:?}");
                        }
                    }
                }
            }
        }
    }
}

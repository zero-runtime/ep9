//! `CodeDesc::append`: many functions and the routines that they call in 1 unit text.
//!
//! | Test | It shows |
//! |---|---|
//! | `a_call_of_a_stub_reaches_the_routine_in_the_text` | 2 copies of a function behind 2 routines: each call goes to its routine, each branch stays in its copy, and the text has no relocation |
//! | `a_join_that_cannot_be_is_refused` | another architecture, a stub with no label; a `bl` with no record is refused as before |
#![cfg(feature = "aot")]

mod common;

use common::{TestUnit, a64, x64};
use ep9_masm::{
    Arch, Assembler, CodeDesc, EmitError, FinalizeError, Finding, Form, Label, Target,
    finalize_unit,
};

/// `call stub; je out; call stub'; out: ret` with the stubs of `calls`.
fn function(arch: Arch, calls: [u32; 2]) -> CodeDesc {
    let mut a = Assembler::new(arch);
    let out = a.new_label();
    let call = |a: &mut Assembler, id| match arch {
        Arch::A64 => a.a64(a64::BL, Form::A64Branch26, Target::Stub(id)).unwrap(),
        Arch::X64 => {
            let (bytes, at) = x64::CALL_REL32;
            a.x64(&bytes, at, Form::X64Rel32, Target::Stub(id)).unwrap()
        }
    };
    call(&mut a, calls[0]);
    match arch {
        Arch::A64 => a.a64(a64::B_EQ, Form::A64Branch19, Target::Local(out)),
        Arch::X64 => a.x64(
            &x64::JE_REL32.0,
            x64::JE_REL32.1,
            Form::X64Rel32,
            Target::Local(out),
        ),
    }
    .unwrap();
    call(&mut a, calls[1]);
    a.bind(out).unwrap();
    ret(&mut a, arch);
    a.finish().unwrap()
}

fn ret(a: &mut Assembler, arch: Arch) {
    match arch {
        Arch::A64 => a.put32(0xd65f_03c0),
        Arch::X64 => a.put(&[0xc3]),
    }
}

/// 2 routines, and their labels as the stubs 0 and 7.
fn routines(arch: Arch) -> (CodeDesc, Vec<Label>) {
    let mut a = Assembler::new(arch);
    ret(&mut a, arch);
    let second = a.offset();
    ret(&mut a, arch);
    let mut desc = a.finish().unwrap();
    let mut stubs = vec![Label(u32::MAX); 8];
    stubs[0] = desc.label_at(0);
    stubs[7] = desc.label_at(second);
    (desc, stubs)
}

/// The place that the branch at `at` goes to.
fn target(arch: Arch, text: &[u8], at: usize) -> usize {
    let word = |at: usize| i32::from_le_bytes(text[at..at + 4].try_into().unwrap());
    let to = |from: usize, by: i32| (from as i64 + i64::from(by)) as usize;
    match arch {
        Arch::A64 if word(at) as u32 >> 26 == 0b10_0101 => to(at, (word(at) << 6 >> 6) * 4),
        Arch::A64 => to(at, (word(at) << 8 >> 13) * 4),
        Arch::X64 if text[at] == 0xe8 => to(at + 5, word(at + 1)),
        Arch::X64 => to(at + 6, word(at + 2)),
    }
}

#[test]
fn a_call_of_a_stub_reaches_the_routine_in_the_text() {
    for arch in [Arch::A64, Arch::X64] {
        let (mut desc, stubs) = routines(arch);
        let second = desc.labels[stubs[7].0 as usize].unwrap() as usize;
        let one = function(arch, [7, 0]);
        let starts = [(); 2].map(|()| desc.append(&one, 16, &stubs).unwrap() as usize);
        assert!(starts[0] == 16 && starts[1].is_multiple_of(16) && starts[1] > 16);
        let code = finalize_unit(&desc, &TestUnit).expect("no relocation");
        let text = code.text();
        // The gap traps.
        let trap = if arch == Arch::A64 { 0 } else { 0xCC };
        assert!(
            text[second + one.text.len().min(4)..16]
                .iter()
                .all(|&b| b == trap)
        );
        let (branch, call) = match arch {
            Arch::A64 => (4, 8),
            Arch::X64 => (5, 11),
        };
        for start in starts {
            assert_eq!(target(arch, text, start), second, "{arch:?}");
            assert_eq!(target(arch, text, start + call), 0, "{arch:?}");
            let out = start + one.labels[0].unwrap() as usize;
            assert_eq!(target(arch, text, start + branch), out, "{arch:?}");
        }
    }
}

#[test]
fn a_join_that_cannot_be_is_refused() {
    let (mut a64, stubs) = routines(Arch::A64);
    let other = function(Arch::X64, [0, 0]);
    assert_eq!(
        a64.append(&other, 16, &stubs),
        Err(EmitError::WrongArch { at: 0 })
    );
    let one = function(Arch::A64, [0, 7]);
    assert_eq!(
        a64.append(&one, 16, &stubs[..7]),
        Err(EmitError::NoSuchLabel(Label(7)))
    );
    // A `bl` that nobody recorded, in a text that has recorded ones.
    let (mut desc, stubs) = routines(Arch::A64);
    desc.append(&one, 16, &stubs).unwrap();
    let at = desc.text.len() as u32;
    desc.text.extend_from_slice(&a64::BL.to_le_bytes());
    assert_eq!(
        finalize_unit(&desc, &TestUnit),
        Err(FinalizeError::TextRelocations(vec![Finding::DirectCall {
            at
        }]))
    );
}

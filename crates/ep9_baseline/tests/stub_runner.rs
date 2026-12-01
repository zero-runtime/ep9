//! I4 (H38 S2): the stub runner. Hand-written stubs, written with `ep9_masm::enc`, emitted by
//! the `Assembler`, finalized by `finalize_jit` at the address that the code space reserved,
//! published in the D6 order, and called through a fn pointer of the `NativeEntry` ABI form.
//!
//! | Test | S2 check (H38:131) |
//! |---|---|
//! | `a_stub_returns_a_constant` | a stub returns a value |
//! | `a_stub_calls_rust_through_the_isolate_register` | a stub calls Rust through the table register |
//! | `a_native_walk_passes_the_stub` | a native stack walk passes the stub |
//! | `the_stub_has_the_same_bytes_in_two_code_spaces` | R3 |
//! | `publish_adds_a_baseline_registry_entry_and_writes_the_slot_last` | the registry (kind Baseline) and the slot (D6) |
//!
//! "The jitdump file parses" is I2b (in `ep9_platform`, the S2 window; H38 R16), not here.
#![cfg(any(
    all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
    all(windows, target_arch = "x86_64")
))]

mod common;

use std::cell::RefCell;
use std::io;
use std::ops::Range;

use common::{NullSink, block, call, call_stub, chunk, const_stub, install, plus_one};
use ep9_baseline::{CodeSpace, KIND_BASELINE, PublishSink};
use ep9_vm::{CodeEntry, CodeRegistry, DispatchKind, DispatchSlot, RangeRegistry};

#[test]
fn a_stub_returns_a_constant() {
    let mut c = chunk();
    let mut space = CodeSpace::new(&mut c).expect("a code space");
    let (p, _) = install(&mut space, &const_stub(42), 0, &mut NullSink, "const42");
    // SAFETY: `p` is the published constant stub; it reads no argument.
    assert_eq!(unsafe { call(p.entry(), std::ptr::null(), 0) }, 42);
}

#[test]
fn a_stub_calls_rust_through_the_isolate_register() {
    let mut c = chunk();
    let mut space = CodeSpace::new(&mut c).expect("a code space");
    let (p, _) = install(&mut space, &call_stub(false), 0, &mut NullSink, "call");
    let b = block(plus_one as *const () as usize);
    for v in [0, 41, u64::MAX - 1] {
        // SAFETY: `p` is the published call stub; `b` holds the callee at the slot.
        assert_eq!(unsafe { call(p.entry(), b.as_ptr(), v) }, v + 1);
    }
}

thread_local! {
    /// The walk that `walk_callee` took on this thread.
    static WALK: RefCell<Option<Vec<usize>>> = const { RefCell::new(None) };
}

/// Guards against a walk that loops through a bad frame.
const MAX_FRAMES: usize = 1 << 16;

/// The callee of the walk test: walks the native stack, then returns `v + 1`.
#[cfg(target_arch = "aarch64")]
extern "C" fn walk_callee(v: u64) -> u64 {
    walk_here();
    v + 1
}
/// The callee of the walk test: walks the native stack, then returns `v + 1`.
#[cfg(target_arch = "x86_64")]
extern "sysv64" fn walk_callee(v: u64) -> u64 {
    walk_here();
    v + 1
}

#[inline(never)]
fn walk_here() {
    let ips = ep9_platform::unwind::native_return_addresses(MAX_FRAMES);
    WALK.with(|w| *w.borrow_mut() = Some(ips));
}

#[inline(never)]
fn baseline_walk() -> Vec<usize> {
    std::hint::black_box(ep9_platform::unwind::native_return_addresses(MAX_FRAMES))
}

/// Takes a walk from a plain Rust callee of this frame, then calls the stub, whose callee
/// walks. Both walks pass this frame, so the frames after it are the same in both (the check
/// of `ep9_platform` `unwind/mode.rs`, rewritten here).
#[inline(never)]
fn run(entry: usize, cx: *const u64) -> (Vec<usize>, Option<Vec<usize>>, u64) {
    let baseline = (std::hint::black_box(baseline_walk as fn() -> Vec<usize>))();
    WALK.with(|w| w.borrow_mut().take());
    // The stub is called from this frame, with no helper frame between (the walk compares
    // the frames after it with the baseline).
    // SAFETY: the caller passes a published call stub, which has the `StubFn` form.
    let f = unsafe { std::mem::transmute::<usize, common::StubFn>(entry) };
    // SAFETY: the stub reads the callee from the block `cx`, which the caller passes.
    let r = unsafe { std::hint::black_box(f)(cx, 5) };
    std::hint::black_box(r);
    let walk = WALK.with(|w| w.borrow_mut().take());
    (baseline, walk, r)
}

#[test]
fn a_native_walk_passes_the_stub() {
    let mut c = chunk();
    let mut space = CodeSpace::new(&mut c).expect("a code space");
    let stub = call_stub(false);
    let (p, _) = install(&mut space, &stub, 0, &mut NullSink, "walk");
    let b = block(walk_callee as *const () as usize);
    let (baseline, walk, r) = run(p.entry(), b.as_ptr());
    assert_eq!(r, 6);
    let walk = walk.expect("the callee walked");
    assert!(walk.len() < MAX_FRAMES && baseline.len() < MAX_FRAMES);
    let ret = p.entry() + stub.ret_off.expect("a call stub") as usize;
    let at = walk
        .iter()
        .position(|&ip| ip == ret)
        .unwrap_or_else(|| panic!("no frame returns into the stub at {ret:#x}: {walk:x?}"));
    // After the stub frame: the return into `run`, then the frames of `run`'s callers.
    let tail = walk.get(at + 2..).unwrap_or_default();
    assert!(
        !tail.is_empty(),
        "the walk stops at the stub frame (no unwind info found): {walk:x?}"
    );
    assert!(
        baseline.ends_with(tail) && baseline.len() > tail.len(),
        "the walk after the stub frame does not reach the caller's frames: walk {walk:x?}, \
         baseline {baseline:x?}"
    );
    let run_addr = run as fn(usize, *const u64) -> (Vec<usize>, Option<Vec<usize>>, u64) as usize;
    let next = walk[at + 1];
    assert!(
        next > run_addr && next - run_addr < 4096,
        "the frame after the stub must return into run ({run_addr:#x}), got {next:#x}"
    );
}

/// R3 (H38; the H34:101 form "the same bytes in two isolates"): the call stub published in 2
/// code spaces (2 chunks, 2 addresses) has the same text. The negative control: the same
/// stub plus a direct call to a stub gives 2 different texts, so the compare can fail.
#[test]
fn the_stub_has_the_same_bytes_in_two_code_spaces() {
    let (mut c1, mut c2) = (chunk(), chunk());
    let mut s1 = CodeSpace::new(&mut c1).expect("space 1");
    let mut s2 = CodeSpace::new(&mut c2).expect("space 2");
    assert_ne!(s1.base(), s2.base());
    let stub = call_stub(false);
    let (p1, t1) = install(&mut s1, &stub, 0, &mut NullSink, "call");
    let (p2, t2) = install(&mut s2, &stub, 0, &mut NullSink, "call");
    assert_ne!(p1.entry(), p2.entry());
    assert_eq!(t1, t2, "R3: the same text at 2 code addresses");
    // The bytes that run are the text.
    let read = |p: &ep9_baseline::Published| -> Vec<u8> {
        // SAFETY: the range is published code: committed and readable (RX) while the space
        // lives.
        unsafe { std::slice::from_raw_parts(p.entry() as *const u8, p.range().len()) }.to_vec()
    };
    assert_eq!(read(&p1), t1);
    assert_eq!(read(&p2), t2);
    let b = block(plus_one as *const () as usize);
    // SAFETY: both are the published call stub; `b` holds the callee.
    let (r1, r2) = unsafe {
        (
            call(p1.entry(), b.as_ptr(), 1),
            call(p2.entry(), b.as_ptr(), 1),
        )
    };
    assert_eq!((r1, r2), (2, 2));

    // Negative control: a direct call to a stub at a fixed address (in reach of both).
    // Finalized only, never run.
    let control = call_stub(true);
    let stub_addr = s1.base() as u64;
    let (_, n1) = install(&mut s1, &control, stub_addr, &mut NullSink, "control");
    let (_, n2) = install(&mut s2, &control, stub_addr, &mut NullSink, "control");
    assert_ne!(
        n1, n2,
        "the negative control: a pc-relative call out differs"
    );
}

/// Publishes into the real `ep9_vm` registry and slot, and checks the D6 order: the slot is
/// written after the registry entry exists.
struct VmSink<'a> {
    registry: &'a mut RangeRegistry,
    slot: &'a DispatchSlot,
    steps: Vec<&'static str>,
}

impl PublishSink for VmSink<'_> {
    fn registry(&mut self, code: Range<usize>, kind: u8) -> io::Result<()> {
        let kind = DispatchKind::from_u8(kind)
            .ok_or_else(|| io::Error::other(format!("bad kind byte {kind}")))?;
        self.registry
            .register(CodeEntry {
                kind,
                start: code.start,
                len: code.len(),
                function: 0x40,
            })
            .map_err(|e| io::Error::other(format!("{e:?}")))?;
        self.steps.push("registry");
        Ok(())
    }
    fn profiler(&mut self, _code: Range<usize>, _name: &str) -> io::Result<()> {
        self.steps.push("profiler");
        Ok(())
    }
    fn slot(&mut self, entry: usize) {
        assert!(
            self.registry.lookup(entry).is_some(),
            "the slot is written after the registry entry (D6)"
        );
        self.slot.install(DispatchKind::Baseline, entry);
        self.steps.push("slot");
    }
}

#[test]
fn publish_adds_a_baseline_registry_entry_and_writes_the_slot_last() {
    assert_eq!(KIND_BASELINE, DispatchKind::Baseline as u8);
    let mut c = chunk();
    let mut space = CodeSpace::new(&mut c).expect("a code space");
    let mut registry = RangeRegistry::new();
    let slot = DispatchSlot::empty();
    let mut sink = VmSink {
        registry: &mut registry,
        slot: &slot,
        steps: Vec::new(),
    };
    let (p, _) = install(&mut space, &const_stub(11), 0, &mut sink, "const11");
    assert_eq!(sink.steps, ["registry", "profiler", "slot"]);
    let r = p.range();
    let e = registry.lookup(r.start + 1).expect("a pc in the stub");
    assert_eq!(e.kind, DispatchKind::Baseline);
    assert_eq!(e.range(), r);
    assert_eq!(registry.lookup(r.end), None, "a pc after the stub");
    assert_eq!(slot.kind(), Some(DispatchKind::Baseline));
    assert_eq!(slot.entry(), p.entry());
    // A call through the slot runs the stub.
    // SAFETY: the slot holds the entry of the published constant stub.
    assert_eq!(unsafe { call(slot.entry(), std::ptr::null(), 0) }, 11);
}

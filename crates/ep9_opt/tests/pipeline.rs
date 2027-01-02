//! [`ep9_opt::compile`] from end to end: bytecode and facts in, code and deopt bytes out, for both CPUs
//! and both control forms. No code runs here (`whole.rs` runs it); every product is checked:
//!
//! ```text
//!  the same request again ──> the same bytes
//!  the allocation ──────────> regalloc::verify, also in release (TestControls::check_alloc)
//!  the deopt bytes ─────────> common/reader.rs: the rules of the VM reader ; each live register once
//!  the relocations ─────────> finalize_jit
//! ```
//!
//! ```text
//!  random_functions    200 seeds ; on CI (the variable `CI`) 20,000, in debug 1,000
//!  EP9_OPT_SEEDS=<n>   that many
//!  EP9_OPT_SEED=<n>    the first seed (0)
//! ```

mod common;

use std::collections::BTreeMap;
use std::time::Instant;

use common::check::{Trained, trained, trained_live};
use common::functions::{GOLDEN, KERNELS};
use common::props::{PROP_KERNELS, PROPS};
use common::random::{Rng, mix};
use common::*;
use ep9_masm::Arch;
use ep9_opt::product::Stats;
use ep9_opt::request::*;
use ep9_opt::{Product, cfg, compile};

const TARGETS: [(Arch, Control); 4] = [
    (Arch::A64, Control::Nested),
    (Arch::A64, Control::Threaded),
    (Arch::X64, Control::Nested),
    (Arch::X64, Control::Threaded),
];

/// What a request gives, after every check of the module docs. A refusal by [`Refusal::Verify`] or
/// [`Refusal::Emit`] is a defect of the crate, so it is no answer here.
fn checked(req: &CompileRequest<'_>, name: &dyn Fn() -> String) -> Result<Product, Refusal> {
    let req = CompileRequest {
        tests: TestControls {
            check_alloc: true,
            ..req.tests
        },
        ..*req
    };
    let first = compile(&req);
    let what = || {
        format!(
            "{}: {:?} {:?} {:?}",
            name(),
            req.arch,
            req.control,
            req.tests
        )
    };
    match (&first, compile(&req)) {
        (Ok(a), Ok(b)) => {
            let counts = |p: &Product| Stats {
                times: Default::default(),
                ..p.stats
            };
            assert!(a.desc == b.desc && a.deopt == b.deopt, "{}", what());
            assert!(a.unwind == b.unwind && a.osr == b.osr, "{}", what());
            assert_eq!(
                (a.exits, a.spills, counts(a)),
                (b.exits, b.spills, counts(&b)),
                "{}",
                what()
            );
            assert_eq!(text(&a.desc).len(), a.stats.text as usize, "{}", what());
            if let Err(e) = reader::check(&req, a) {
                panic!("{}: {e}", what());
            }
        }
        (Err(a), Err(b)) => {
            assert_eq!(*a, b, "{}", what());
            assert!(
                !matches!(a, Refusal::Verify(_) | Refusal::Emit),
                "{}: {a:?}",
                what()
            );
        }
        (a, _) => panic!("{}: {:?}, then not", what(), a.is_ok()),
    }
    first
}

/// Without the offset of a native word a function that needs it has no code.
fn code_or_no_feed(p: Result<Product, Refusal>, name: &dyn Fn() -> String) -> Option<Product> {
    match p {
        Ok(p) => Some(p),
        Err(Refusal::Missing(Part::NativeFeed)) if !native_feed() => None,
        Err(e) => panic!("{}: {e:?}", name()),
    }
}

/// Each golden function and each kernel: as it is, with each guard made to fail, with a leave at each
/// instruction, with each slot exited, and with poison.
#[test]
fn the_golden_functions() {
    let kernels = KERNELS.iter().map(|k| &k.1);
    let mut seen = [0; 2];
    for (src, function, train) in GOLDEN.iter().chain(kernels) {
        trained(src, *function, train, |t| every_way(t, 1, &mut seen));
    }
    enough(seen);
}

/// The same for the functions with named properties, by the live ids.
#[test]
fn the_property_functions() {
    let kernels = PROP_KERNELS.iter().map(|&(_, src, train)| (src, train));
    let mut seen = [0; 2];
    for (src, train) in PROPS.iter().map(|p| (p.0, p.1)).chain(kernels) {
        trained_live(src, 1, train, |t| every_way(t, 4, &mut seen));
    }
    enough(seen);
}

fn enough([products, no_feed]: [u32; 2]) {
    eprintln!("{products} products, {no_feed} functions that need the native word");
    assert!(products > 500, "{products}");
    assert_eq!(no_feed > 0, !native_feed());
}

/// Each guard, and each `stride`th instruction and slot. `seen`: the products, and the functions that need
/// the native word.
fn every_way(t: &Trained<'_>, stride: usize, seen: &mut [u32; 2]) {
    let name = || t.src.to_string();
    let mut all = |req: &CompileRequest<'_>| {
        let p = code_or_no_feed(checked(req, &name), &name);
        seen[usize::from(p.is_none())] += 1;
        p
    };
    for (arch, control) in TARGETS {
        let target = |req: &mut CompileRequest<'_>| {
            (req.arch, req.control) = (arch, control);
        };
        t.with(target, |req| {
            let guards = all(req).map_or(0, |p| p.exits);
            let cfg = cfg::build(req).expect("blocks");
            let off = TestControls::OFF;
            let fails = (0..guards).map(|k| TestControls {
                fail_guard: Some(k),
                ..off
            });
            let leaves = cfg.insns.iter().step_by(stride).map(|x| TestControls {
                leave_at: Some(x.offset),
                ..off
            });
            let poison = TestControls {
                poison: true,
                ..off
            };
            let lose_add = TestControls {
                lose_add: true,
                ..off
            };
            for tests in fails.chain(leaves).chain([poison, lose_add]) {
                all(&CompileRequest { tests, ..*req });
            }
            let slots: Vec<u32> = (0..req.slot_kinds.len() as u32).collect();
            for exited in slots.chunks(1).step_by(stride).chain([&slots[..]]) {
                all(&CompileRequest { exited, ..*req });
            }
        });
    }
}

/// The bytes of code for each instruction of bytecode. The plan allows 100 on aarch64 (section 6 of the
/// tier plan); the numbers here are for the loops that T2 is for, with all cold blocks and stubs.
#[test]
fn the_size_of_the_code() {
    let (mut code, mut insns) = ([0u32; 4], 0);
    eprintln!(
        "kernel    insns  bytecode | a64 N   a64 T   x64 N   x64 T | a64 N, bytes for 1 insn"
    );
    for (name, (src, function, train)) in KERNELS {
        trained(src, *function, train, |t| {
            let mut row = [0; 4];
            let mut counts = (0, 0);
            for (k, (arch, control)) in TARGETS.into_iter().enumerate() {
                let target = |req: &mut CompileRequest<'_>| {
                    (req.arch, req.control) = (arch, control);
                };
                t.with(target, |req| {
                    let count = cfg::build(req).expect("blocks").insns.len() as u32;
                    counts = (count, req.bytecode.len());
                    let name = || src.to_string();
                    let p = code_or_no_feed(checked(req, &name), &name);
                    row[k] = p.map_or(0, |p| p.stats.text);
                });
            }
            let (count, bytes) = counts;
            let [a, b, c, d] = row;
            let each = row[0] / count;
            eprintln!("{name:8} {count:6} {bytes:9} |{a:6} {b:7} {c:7} {d:7} | {each}");
            if row.iter().all(|&n| n > 0) {
                insns += count;
                code.iter_mut().zip(row).for_each(|(all, n)| *all += n);
            }
        });
    }
    if insns > 0 {
        let each = code.map(|n| n / insns);
        eprintln!("all: {code:?} bytes for {insns} instructions, {each:?} for each");
        assert!(each.iter().all(|&n| n <= 100), "{each:?}");
    }
    assert_eq!(insns > 0, native_feed());
}

/// The loops with named properties, without the live ids (the forms of S1: a load behind the IC cell, and
/// a step for each store and each global) and with them. The counts are those of the graph: what the
/// instructions ask for, what is left after `build`, and what is left at the end.
#[test]
fn the_property_kernels_in_numbers() {
    eprintln!(
        "kernel       insns | steps | a64 N   a64 T   x64 N   x64 T | shapes       chains     loads        | ns for 1 insn"
    );
    for &(name, src, train) in PROP_KERNELS {
        let row = |t: &Trained<'_>, what: &str| {
            let mut code = [0; 4];
            let (mut count, mut stats, mut built, mut best) = (0, None, None, u64::MAX);
            for (k, (arch, control)) in TARGETS.into_iter().enumerate() {
                let target = |req: &mut CompileRequest<'_>| {
                    (req.arch, req.control) = (arch, control);
                };
                t.with(target, |req| {
                    let cfg = cfg::build(req).expect("blocks");
                    count = cfg.insns.len() as u64;
                    let g = ep9_opt::build::build(req, &cfg).expect("a graph");
                    built = Some(Stats::of(&g, 0, 0).left);
                    let name = || src.to_string();
                    if let Some(p) = code_or_no_feed(checked(req, &name), &name) {
                        code[k] = p.stats.text;
                        stats = Some(p.stats);
                    }
                    for _ in 0..5 {
                        if let Ok(p) = compile(req) {
                            let t = p.stats.times;
                            best = best.min(t.build + t.pass + t.regalloc + t.lower);
                        }
                    }
                });
            }
            let Some(s) = stats else {
                eprintln!("{name:12} {count:5} | no code without the native word ({what})");
                return;
            };
            let b = built.expect("a graph");
            let three = |f: fn(&ep9_opt::ir::Asked) -> u32| {
                format!("{:3} {:3} {:3}", f(&s.asked), f(&b), f(&s.left))
            };
            let [a64n, a64t, x64n, x64t] = code;
            eprintln!(
                "{name:12} {count:5} | {:5} |{a64n:6} {a64t:7} {x64n:7} {x64t:7} | {} {} {} | {} ({what})",
                s.steps,
                three(|c| c.shapes),
                three(|c| c.chains),
                three(|c| c.loads),
                best / count,
            );
        };
        trained(src, 1, train, |t| row(t, "without ids"));
        trained_live(src, 1, train, |t| row(t, "with ids"));
    }
}

fn number(name: &str) -> Option<u64> {
    let text = std::env::var(name).ok()?;
    Some(text.parse().expect("a number"))
}

/// Random bytecode with random facts. Every request ends with a product or a reason that the caller can
/// use.
#[test]
fn random_functions() {
    let on_ci = if cfg!(debug_assertions) {
        1_000
    } else {
        20_000
    };
    let count = number("EP9_OPT_SEEDS").unwrap_or(if std::env::var_os("CI").is_some() {
        on_ci
    } else {
        200
    });
    let first = number("EP9_OPT_SEED").unwrap_or(0);
    let feed = native_feed();
    let start = Instant::now();
    // A long run found these: a phi of int32 that is `undefined`.
    let found = [14_252];
    let mut ends: BTreeMap<String, u32> = BTreeMap::new();
    let (mut bytes, mut insns, mut guards, mut slowest) = (0u64, 0u64, 0u64, 0);
    let (mut calls, mut taken) = (0, 0);
    for seed in (first..first + count).chain(found) {
        let made = code::function(seed);
        let inlinees = made.inlinees();
        let f = &made.unit.unit().functions[1];
        let mut rng = Rng(mix(seed ^ 0x5EED));
        let force = !rng.chance(10);
        let live = !rng.chance(15);
        // One control for each function, on every target.
        let mut tests = TestControls::OFF;
        match rng.below(6) {
            0 => tests.fail_guard = Some(rng.below(12) as u32),
            1 => tests.poison = true,
            2 => {
                let offsets = ep9_bytecode::Instructions::new(&f.bytecode);
                let offsets: Vec<u32> =
                    offsets.map(|x| x.expect("an instruction").offset).collect();
                tests.leave_at = Some(rng.pick(&offsets));
            }
            _ => {}
        }
        let mut seen = Vec::new();
        for (arch, control) in TARGETS {
            let req = CompileRequest {
                arch,
                control,
                force,
                tests,
                exited: &made.exited,
                live: live.then_some(&made.live),
                inlinees: &inlinees,
                signatures: &[],
                ..request(1, f, &made.facts)
            };
            let end = checked(&req, &|| format!("seed {seed}"));
            let name = match &end {
                Ok(p) => {
                    bytes += u64::from(p.stats.text);
                    insns += ep9_bytecode::Instructions::new(&f.bytecode).count() as u64;
                    guards += u64::from(p.exits);
                    taken += p.stats.asked.calls;
                    calls += p.stats.calls;
                    let t = p.stats.times;
                    slowest = slowest.max(t.build + t.pass + t.regalloc + t.lower);
                    "code".to_string()
                }
                Err(Refusal::Bytecode(at)) => {
                    assert!(!made.sane, "seed {seed}: refused at {at}");
                    "Bytecode".to_string()
                }
                Err(Refusal::NotWorth) if !force => "NotWorth".to_string(),
                Err(Refusal::Missing(Part::NativeFeed)) if !feed => "NativeFeed".to_string(),
                Err(e @ (Refusal::MappedArguments | Refusal::TooLarge)) => format!("{e:?}"),
                Err(e) => panic!("seed {seed}: {e:?}"),
            };
            *ends.entry(name.clone()).or_default() += 1;
            seen.push(name);
        }
        // The CPU does not change the answer. The form does while the offset is not there.
        assert_eq!(seen[..2], seen[2..], "seed {seed}");
    }
    let code = ends.get("code").copied().unwrap_or(0);
    eprintln!(
        "{count} functions from seed {first} in {:?}: {ends:?}, {} bytes for 1 instruction, {guards} guards, slowest compile {} us",
        start.elapsed(),
        bytes / insns.max(1),
        slowest / 1000,
    );
    eprintln!("{taken} calls are in the graphs, {calls} are left");
    assert!(taken > 0);
    // Most functions have code, or the test says nothing.
    let targets = if feed { 4 } else { 1 };
    assert!(u64::from(code) * 10 >= count * targets * if feed { 7 } else { 1 });
}

/// The copy of the reader has the numbers of the VM, and it refuses what the VM refuses.
#[test]
fn the_reader() {
    reader::the_numbers_of_the_vm();
    let one = |values: &[u8]| {
        let mut bytes = vec![1, 0, 0, 8, 4, 0, 0, 0, 0];
        bytes.extend(values);
        reader::read(&bytes)
    };
    assert_eq!(one(&[0]).expect("a record with no value").len(), 1);
    // The accumulator in x3, twice ; x31 ; a constant that is not there ; the stack at 4 ; form 4.
    let acc = [0x80, 3];
    assert!(one(&[1, 0x80, 3]).is_ok());
    for bad in [
        &[2, acc[0], acc[1], acc[0], acc[1]][..],
        &[1, 0x80, 31],
        &[1, 0x82, 0],
        &[1, 0x81, 4],
        &[1, 0xc0, 3],
        &[1, 0x84, 3],
        &[1, 0x80],
        &[0, 0],
    ] {
        assert!(one(bad).is_err(), "{bad:?}");
    }
}

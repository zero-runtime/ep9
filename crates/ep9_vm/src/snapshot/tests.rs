//! The snapshot of an isolate with the VM's own builtins (`ep9_builtins/tests/snapshot.rs` has the ones
//! with the whole table).

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::runtime::Runtime;
use crate::tests::rust_memory::{self, Field, Live, fill_stack, record, words_of};
use crate::{Atom, Isolate, IsolateConfig, atoms};

fn leaked() -> Snapshot {
    let sections = build_snapshot(None).unwrap().map(|s| &*Vec::leak(s));
    // SAFETY: the bytes that this build just made for this table.
    unsafe { Snapshot::new(sections, None) }
}

fn from(image: Snapshot) -> Isolate {
    let exec = crate::ExecOptions::default();
    let iso = Isolate::from_snapshot(IsolateConfig::default(), exec, Some(image)).unwrap();
    assert!(iso.started_from_snapshot());
    iso
}

#[test]
fn the_image_is_what_the_bootstrap_makes() {
    check_snapshot(leaked()).unwrap();
}

#[test]
fn two_builds_give_the_same_bytes() {
    assert!(build_snapshot(None).unwrap() == build_snapshot(None).unwrap());
}

/// Two processes start from the same bytes, and their tables have other hashes: the image holds no key.
/// (The parent runs this test in two children, each with a random key.)
#[test]
fn two_processes_have_other_hashes() {
    const CHILD: &str = "EP9_TEST_SNAPSHOT_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let image = leaked();
        let iso = from(image);
        let rt = &*iso.rt;
        let bytes: Vec<u64> = image
            .sections
            .iter()
            .flat_map(|s| s.as_chunks::<8>().0)
            .map(|w| u64::from_le_bytes(*w))
            .collect();
        println!("\nimage {} {:x}", bytes.len(), sum(&bytes));
        let names = [Atom::Length, Atom::Name, Atom::Prototype, Atom::Constructor];
        let hashes = names.map(|a| crate::string::hash(rt.atom(a)));
        println!("atoms {hashes:x?}");
        let symbols: Vec<u32> = (rt.symbols.words().map(|w| w.get()))
            .filter(|&w| kind::is_symbol(w))
            .map(symbol::hash)
            .collect();
        println!("symbols {symbols:x?}");
        return;
    }
    let child = || {
        let exe = std::env::current_exe().unwrap();
        let mut run = std::process::Command::new(exe);
        run.args(["--exact", "--nocapture"])
            .arg("snapshot::tests::two_processes_have_other_hashes")
            .env(CHILD, "1")
            .env_remove("EP9_HASH_SEED");
        let out = String::from_utf8(run.output().unwrap().stdout).unwrap();
        let line = |name: &str| {
            let found = out.lines().find(|l| l.starts_with(name));
            found
                .unwrap_or_else(|| panic!("no {name} in {out}"))
                .to_string()
        };
        ["image ", "atoms ", "symbols "].map(line)
    };
    let ([image, atoms, symbols], [image2, atoms2, symbols2]) = (child(), child());
    assert_eq!(image, image2);
    assert_ne!(atoms, atoms2);
    assert_ne!(symbols, symbols2);
}

/// FNV-1a over words.
fn sum(words: &[u64]) -> u64 {
    words.iter().fold(0xcbf2_9ce4_8422_2325, |h, w| {
        (h ^ w).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The hash words of a loaded isolate are those of the bootstrap in the same process, and so are all other
/// words of its cells, at the same offsets from the cage base.
#[test]
fn a_loaded_heap_is_the_heap_of_the_bootstrap() {
    let words = |iso: &Isolate| {
        let heap = &iso.rt.heap;
        // SAFETY: no JS code ran, and nothing here holds a cell.
        unsafe { heap.collect_roots_only() };
        let mut all = Vec::new();
        for (c, size) in heap.live_cells().unwrap() {
            // SAFETY: a live cell and its words.
            let k = unsafe { c.header() }.kind();
            for at in (0..size).step_by(8) {
                // SAFETY: as above.
                let w = unsafe { c.field::<u64>(at).read() };
                let w = match form(k, at.max(8)) {
                    Some(Word::Value) if at > 0 && w != 0 && kind::is_cell_bits(w) => {
                        w - heap.cage_base() as u64
                    }
                    Some(Word::ExternalRef) if at > 0 => 0,
                    _ => w,
                };
                all.push((c.addr() - heap.cage_base(), at, k, w));
            }
        }
        all
    };
    let config = IsolateConfig::default();
    let plain = Isolate::new_from(config, crate::ExecOptions::default(), None).unwrap();
    let loaded = from(leaked());
    let (a, b) = (words(&plain), words(&loaded));
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(&b) {
        // The transitions of a shape can stand at other slots: a search finds them by their order.
        if x.2 != kind::TRANSITIONS.get() {
            assert_eq!(x, y);
        }
    }
}

#[test]
fn a_start_that_used_credit_of_the_refits_gives_no_image() {
    let iso = new_isolate(None, None).expect("an isolate");
    assert!(write::write(&iso).is_ok());
    iso.rt
        .shape_cache
        .refits()
        .pay(crate::shape_cache::refits::Purse::Objects, 1);
    let e = write::write(&iso).expect_err("an image");
    assert!(e.contains("credit"), "{e}");
}

const CACHES: &[&str] = &[
    "stub_cache",
    "shape_cache",
    "for_in_cache",
    "lookup_cache",
    "first_shapes",
];

fn runtime_fields() -> Vec<Field> {
    // For the names in the message; a field that is not here is a place in `Runtime`.
    macro_rules! fields {
        ($($f:ident)*) => {
            [$({
                fn size<T>(_: impl Fn(&Runtime) -> &T) -> usize {
                    size_of::<T>()
                }
                let start = core::mem::offset_of!(Runtime, $f);
                (stringify!($f), start..start + size(|rt| &rt.$f))
            }),*]
        };
    }
    fields!(
        heap shared units infos construct_stub registry terminating templates shapes atoms symbols builtins jobs
        host_classes host_tables host_functions stub_cache shape_cache for_in_cache lookup_cache kept_objects regexp_programs
        exec deopt fuses call_window_jitter look_soon buffers tier_state first_shapes site_texts look stack_api host_roots handles debug
    )
    .into()
}

/// The state that an image does not hold: each word of the Rust memory of an isolate that changes between
/// `Isolate::runtime_of` and the end of the start holds the same in an isolate from an image and in one from
/// the bootstrap, or it is another one in each isolate (a seed, an address of the system). So this fails when
/// the start writes a new state into a type that `check_state` (write.rs) already lists, and the loader does
/// not make it. (Only the changed words: a value that was moved can hold old bytes of the stack in its padding.)
#[test]
fn the_state_outside_of_the_cells_is_that_of_the_bootstrap() {
    let fields = runtime_fields();
    // `words_of` leaves out the heap: it has its own tests (ep9_heap `tests/image.rs`), and `alloc_state`
    // refuses all but a simple one. (`ShapeCache::is_new` names the parts of that cache.)
    let caches = CACHES;

    // `far` changes the dispatch table on aarch64 (`t1_call::way_in`): for both ways to start.
    // SAFETY: no machine code runs in these isolates, so nothing jumps there.
    let jumps = unsafe { crate::tier::FarJumps::new(0x1000) };
    let usual = crate::ExecOptions::default();
    let far = usual.far_jumps(Some(Box::leak(Box::new(jumps))));

    let image = leaked();
    let start = |exec: crate::ExecOptions, (byte, snapshot)| {
        // What a value holds in its padding comes from the stack. It must not hide a small field beside it: so
        // it is 0 in the runtime, and it differs in each isolate in what the start moves there.
        fill_stack(0);
        let config = IsolateConfig::default();
        let mut live = Live::new();
        let rt = record(&mut live, || Isolate::runtime_of(&config, exec).unwrap());
        let before = words_of(&rt, None, &live, &fields, caches);
        fill_stack(byte);
        let iso = record(&mut live, || {
            let iso = Isolate::start(rt, config, exec, snapshot).unwrap();
            atoms::place_by_address(&iso.rt);
            iso
        });
        let after = words_of(&iso.rt, Some(&iso.cx), &live, &fields, caches);
        (iso, before, after)
    };
    type Words = BTreeMap<String, rust_memory::Word>;
    // The first isolate of a process fills tables of the process, and leaves other old words on the stack.
    drop(start(usual, (0, None)));
    let changed_bytes = |before: Option<&rust_memory::Word>, after: Option<&rust_memory::Word>| {
        let (Some(&rust_memory::Word::Bits(b)), Some(&rust_memory::Word::Bits(a))) =
            (before, after)
        else {
            return None;
        };
        let mut mask = 0u64;
        for shift in (0..64).step_by(8) {
            if ((b ^ a) >> shift) & 0xff != 0 {
                mask |= 0xff << shift;
            }
        }
        Some((a, mask))
    };
    for exec in [usual, far] {
        // All 4 live at one time, so an address of one is no address of another.
        let made =
            [(1, None), (2, Some(image)), (3, None), (4, Some(image))].map(|x| start(exec, x));
        let [(a_b, a), (x_b, x), (b_b, b), (y_b, y)] =
            made.each_ref().map(|(_, before, after)| (before, after));
        let changed = |(_, before, after): &(Isolate, Words, Words)| {
            let places = after.iter().filter(|(p, w)| before.get(*p) != Some(w));
            places.map(|(p, _)| p.clone()).collect::<BTreeSet<_>>()
        };
        let places: BTreeSet<String> = made[..2].iter().flat_map(changed).collect();
        assert!(places.len() > 300, "{} words changed", places.len());
        let differ: Vec<String> = places
            .iter()
            .filter(|&p| {
                // Only bytes that actually changed during `Isolate::start` belong to the
                // comparison: a 32-bit field like `ShapeState::proto_epoch` sits next to 4 bytes
                // of untouched struct padding inside the same 64-bit word.
                if let (Some((va, ma)), Some((vx, mx)), Some((vb, mb)), Some((vy, my))) = (
                    changed_bytes(a_b.get(p), a.get(p)),
                    changed_bytes(x_b.get(p), x.get(p)),
                    changed_bytes(b_b.get(p), b.get(p)),
                    changed_bytes(y_b.get(p), y.get(p)),
                ) {
                    let mask = ma | mx | mb | my;
                    (va & mask) == (vb & mask)
                        && (vx & mask) == (vy & mask)
                        && (va & mask) != (vx & mask)
                } else {
                    a.get(p) == b.get(p) && x.get(p) == y.get(p) && a.get(p) != x.get(p)
                }
            })
            .map(|p| format!("{p}: {:x?}, from the image {:x?}", a.get(p), x.get(p)))
            .collect();
        assert!(differ.is_empty(), "{:#?}", &differ[..differ.len().min(40)]);
    }
}

/// Passing `Some(&cx)` to `words_of` must not rename any allocation reachable from `Runtime`
/// (such as `shared.roots`, which `Cx` also reaches directly at `CX_ROOTS`).
#[test]
fn cx_does_not_rename_runtime_allocations() {
    let fields = runtime_fields();
    let config = IsolateConfig::default();
    let exec = crate::ExecOptions::default();
    let mut live = Live::new();
    let iso = record(&mut live, || {
        let rt = Isolate::runtime_of(&config, exec).unwrap();
        Isolate::start(rt, config, exec, None).unwrap()
    });
    let without_cx = words_of(&iso.rt, None, &live, &fields, CACHES);
    let with_cx = words_of(&iso.rt, Some(&iso.cx), &live, &fields, CACHES);
    for (place, word) in &without_cx {
        assert_eq!(
            with_cx.get(place),
            Some(word),
            "passing Cx changed or renamed Runtime-reachable word {place}"
        );
    }
    let roots_place = format!("Cx>+{:#x}", crate::layout::CX_ROOTS);
    let Some(rust_memory::Word::Rust(roots_name, _)) = with_cx.get(&roots_place) else {
        panic!(
            "expected {roots_place} to reference shared.roots, got {:?}",
            with_cx.get(&roots_place)
        );
    };
    assert!(
        !roots_name.starts_with("Cx>"),
        "shared.roots should keep its Runtime-rooted canonical name, got {roots_name}"
    );
    let roots_prefix = format!("{roots_name}>+");
    assert!(without_cx.keys().any(|k| k.starts_with(&roots_prefix)));
    assert!(with_cx.keys().any(|k| k.starts_with(&roots_prefix)));
    assert!(
        !with_cx
            .keys()
            .any(|k| k.starts_with(&format!("{roots_place}>+"))),
        "Cx must not claim shared.roots children under {roots_place}"
    );
}

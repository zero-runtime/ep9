//! The startup snapshot (`ep9_vm::Snapshot`) with the whole builtin table: an isolate that starts from
//! one holds what the bootstrap makes, a program and the GC see no difference, and an isolate that a
//! snapshot does not fit makes its realm itself.

mod common;

use std::sync::OnceLock;

use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, BuiltinTable, Cx, Isolate, IsolateConfig, JsResult, Local, SNAPSHOT_SECTIONS, Snapshot,
    build_snapshot, check_snapshot,
};

const TABLE: Option<&BuiltinTable> = Some(&ep9_builtins::TABLE);

/// The bytes that this process builds, once.
fn sections() -> [&'static [u8]; SNAPSHOT_SECTIONS] {
    static BUILT: OnceLock<[&'static [u8]; SNAPSHOT_SECTIONS]> = OnceLock::new();
    *BUILT.get_or_init(|| {
        let built = common::on_big_stack(|| build_snapshot(TABLE).expect("a snapshot"));
        built.map(|s| &*Vec::leak(s))
    })
}

fn image() -> Snapshot {
    // SAFETY: this build made the bytes for this table.
    unsafe { Snapshot::new(sections(), TABLE) }
}

fn print<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = cx.to_rust_string(args.get(0))?;
    OUT.with(|o| o.borrow_mut().push(text));
    Ok(Local::undefined())
}

thread_local! {
    static OUT: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn isolate(config: IsolateConfig, snapshot: Option<Snapshot>) -> Isolate {
    Isolate::from_snapshot(config, Default::default(), snapshot).expect("an isolate")
}

fn config(gc_stress: u32) -> IsolateConfig {
    IsolateConfig {
        heap: HeapConfig {
            gc_stress,
            verify_after_gc: gc_stress > 0,
            ..HeapConfig::default()
        },
        builtins: TABLE,
        ..IsolateConfig::default()
    }
}

/// What a program printed, and the counters of the heap after it: allocated bytes and collections.
#[derive(Debug, PartialEq)]
struct Seen {
    lines: Vec<String>,
    allocated: u64,
    collections: u64,
}

/// Runs `src` on an isolate with `snapshot`, on a thread of its own.
fn run(src: &'static str, snapshot: Option<Snapshot>, gc_stress: u32) -> Seen {
    common::on_big_stack(move || {
        let mut iso = isolate(config(gc_stress), snapshot);
        assert!(snapshot.is_none() || iso.started_from_snapshot());
        // The bootstrap leaves addresses of its dead cells on the stack, where the GC finds them.
        common::scrub_below();
        iso.register_host_function("print", 1, print);
        let unit = ep9_frontend::compile(
            src,
            ep9_frontend::SourceOpts::script(ep9_frontend::Strictness::Sloppy),
            ep9_frontend::CompileOptions::default(),
        )
        .expect("the program compiles");
        let r = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "test.js").map(|_| ()));
        r.unwrap_or_else(|e| panic!("{}", e.message));
        let stats = iso.gc_stats();
        let (allocated, collections) = (stats.allocated_bytes, stats.collections);
        iso.verify_heap().expect("a valid heap");
        Seen {
            lines: OUT.with(|o| core::mem::take(&mut *o.borrow_mut())),
            allocated,
            collections,
        }
    })
}

/// Prints every object that the global object reaches, in the order of a walk: its keys in their order,
/// their attributes and values, and its prototype. An object is the number of its first visit, so two
/// keys that hold one function show it.
const WALK: &str = r"
    const seen = new Map(), todo = [], lines = [];
    function name(v) {
        if (typeof v === 'symbol') return String(v);
        if (v === null || (typeof v !== 'object' && typeof v !== 'function'))
            return typeof v + ' ' + (Object.is(v, -0) ? '-0' : String(v));
        if (!seen.has(v)) { seen.set(v, seen.size); todo.push(v); }
        return '#' + seen.get(v);
    }
    const known = Reflect.ownKeys(globalThis).slice();
    name(globalThis);
    while (todo.length) {
        const o = todo.shift();
        if (o === seen || o === todo || o === lines || o === known) continue;
        let line = name(o) + ' ' + typeof o + ' < ' + name(Object.getPrototypeOf(o))
            + (Object.isExtensible(o) ? '' : ' fixed');
        for (const k of Reflect.ownKeys(o)) {
            const d = Reflect.getOwnPropertyDescriptor(o, k);
            line += ' | ' + String(k) + (d.writable ? ' w' : '') + (d.enumerable ? ' e' : '')
                + (d.configurable ? ' c ' : ' ')
                + ('value' in d ? name(d.value) : name(d.get) + ' ' + name(d.set));
        }
        lines.push(line);
    }
    for (const l of lines) print(l);
    print(Function.prototype.toString.call(Array.prototype.push));
    for (const k in globalThis) print('enumerable ' + k);
    print([][Symbol.iterator] === Array.prototype.values);
";

/// Programs that use the shapes, the symbols and the fuses that a snapshot fills.
const USE: &str = r"
    class A { #x = 1; static s = 2; get x() { return this.#x; } }
    class B extends A { y = 3; }
    const b = new B(), m = new Map([[b, 1], ['k', 2]]);
    print([b.x, b.y, A.s, m.get(b), m.get('k')].join());
    let sum = 0;
    for (const v of [1, 2, 3].map(x => x * 2)) sum += v;
    print(sum + ' ' + JSON.stringify({ a: [1, { b: 2 }], c: 'x' }) + ' ' + 'a-b-c'.split('-').length);
    try { null.x; } catch (e) { print(e.stack); }
    try { Array.prototype.push.call(null); } catch (e) { print(e instanceof TypeError, e.message); }
    Object.prototype[3] = 'p';
    print([, , , ,][3]);
    delete Object.prototype[3];
    Array.prototype.extra = 1;
    const keys = [];
    for (const k in [7]) keys.push(k);
    print(keys.join());
    const o = {};
    for (let i = 0; i < 100; i++) o['key' + i] = i;
    print(Object.keys(o).length + ' ' + o.key77);
    Promise.resolve(5).then(v => print('job ' + v));
    print(Symbol.for('q') === Symbol.for('q'), Symbol.iterator.toString());
    print(new Intl.NumberFormat('en-US').format(1234.5));
";

/// Enough cells for some collections.
const MANY: &str = r"
    let keep = [];
    for (let i = 0; i < 400000; i++) {
        const o = { i, s: 'v' + (i & 1023) };
        if (i % 50 === 0) keep.push(o);
    }
    print(keep.length);
";

#[test]
fn the_image_is_what_the_bootstrap_makes() {
    common::on_big_stack(|| check_snapshot(image()).unwrap());
}

#[test]
fn a_program_sees_no_difference() {
    for src in [WALK, USE, MANY] {
        // The same facts for the GC. Up to the first collection they are equal to the byte. After it, a free
        // line can differ in two runs of one kind too (an old word on the stack keeps a dead cell): mostly by
        // up to 4 KB, and by 12 to 200 KB in 1 of 100 runs on macOS. So one pair of 5 must be close. (An
        // image that moved the cells of the bootstrap made it 38 KB in each pair.)
        let mut apart = Vec::new();
        let close = (0..5).any(|_| {
            let (with, without) = (run(src, Some(image()), 0), run(src, None, 0));
            assert!(!with.lines.is_empty());
            for (a, b) in with.lines.iter().zip(&without.lines) {
                assert_eq!(a, b);
            }
            assert_eq!(with.lines.len(), without.lines.len());
            assert_eq!(with.collections, without.collections);
            apart.push(with.allocated.abs_diff(without.allocated));
            apart[apart.len() - 1] <= if with.collections == 0 { 0 } else { 16 << 10 }
        });
        assert!(close, "{apart:?} bytes apart");
    }
}

#[test]
fn the_long_program_collects() {
    assert!(run(MANY, Some(image()), 0).collections > 0);
}

#[test]
fn a_program_sees_no_difference_under_gc_stress() {
    let want = run(USE, None, 0).lines;
    assert_eq!(run(USE, Some(image()), 50).lines, want);
    let small = "print([1, 2].concat([3]).join() + typeof Map + Object.keys({ a: 1 }));";
    assert_eq!(run(small, Some(image()), 1).lines, ["1,2,3functiona"]);
}

/// A later realm of the isolate comes from the bootstrap, and has its own objects.
#[test]
fn a_second_realm_works() {
    common::on_big_stack(|| {
        let mut iso = isolate(config(0), Some(image()));
        let first = iso.with_cx(|cx| {
            let g = cx.global();
            cx.get(g, "Array").map(|_| ())
        });
        first.unwrap();
        let own = iso.create_realm(|cx, global| {
            let array = cx.get(global, "Array")?;
            cx.to_rust_string(array)
        });
        assert!(own.unwrap().contains("Array"));
        iso.collect_garbage();
        iso.verify_heap().unwrap();
    });
}

/// An isolate that the snapshot does not fit starts all the same.
#[test]
fn a_snapshot_that_does_not_fit_is_refused() {
    common::on_big_stack(|| {
        let refused = |what: &str, config: IsolateConfig, image: Snapshot| {
            let mut iso = isolate(config, Some(image));
            assert!(!iso.started_from_snapshot(), "{what}");
            let ok = iso.with_cx(|cx| {
                let g = cx.global();
                let nan = cx.get(g, "NaN")?;
                cx.to_rust_string(nan)
            });
            assert_eq!(ok.unwrap(), "NaN", "{what}");
        };
        refused(
            "another table",
            IsolateConfig {
                builtins: None,
                ..config(0)
            },
            image(),
        );
        let mut shapes = config(0);
        shapes.heap.shape_space_bytes = 64 << 20;
        refused("another shape region", shapes, image());
        // Cut sections, and one with a number changed that the loader compares.
        for i in 0..SNAPSHOT_SECTIONS {
            let mut cut = sections();
            if i == 1 || i == 3 {
                continue; // the loader does not read these two
            }
            cut[i] = &cut[i][..cut[i].len() - 8];
            // SAFETY: the loader refuses it before it reads a cell.
            let cut = unsafe { Snapshot::new(cut, TABLE) };
            refused("a cut section", config(0), cut);
        }
        let mut changed = sections();
        let mut refs = changed[4].to_vec();
        refs[0] ^= 1;
        changed[4] = Vec::leak(refs);
        // SAFETY: as above.
        let changed = unsafe { Snapshot::new(changed, TABLE) };
        refused("another module size", config(0), changed);
    });
}

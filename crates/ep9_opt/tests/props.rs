//! Named properties, globals and lengths with live ids: each function through the evaluator in every way
//! in which the graph can leave, and the ops of each graph in `golden/props.txt`. At the end, sites made by
//! hand ([`Site`]): what the small T0 has not.

mod common;

use std::sync::Arc;
use std::time::Instant;

use common::check::trained_live;
use common::props::{PROP_KERNELS, PROPS};
use common::*;
use ep9_bytecode::{FeedbackSlotKind, UnitString};
use ep9_facts::*;
use ep9_opt::ir::{Graph, Op};
use ep9_opt::product::Stats;
use ep9_opt::request::*;
use ep9_opt::{build, cfg, compile};

/// The ops of `g` that check, load, store or run in T0, in the order of the code.
fn ops(g: &Graph) -> String {
    let list: Vec<String> = g
        .order()
        .map(|n| g.node(n).op)
        .filter(|op| {
            op.is_effect()
                || matches!(
                    op,
                    Op::CheckShapes(_)
                        | Op::CheckValid { .. }
                        | Op::CheckString
                        | Op::CheckTag(_)
                        | Op::CheckNotHole
                        | Op::CheckArray { .. }
                        | Op::CheckShape { .. }
                        | Op::Realm(_)
                        | Op::LoadCases(_)
                        | Op::LoadField { .. }
                        | Op::LoadSlotsField { .. }
                        | Op::StringLength
                        | Op::ArrayLength
                )
        })
        .map(|op| op.text(&V).to_string())
        .collect();
    list.join(" ; ")
}

fn count(g: &Graph) -> String {
    let s = Stats::of(g, 0, 0);
    let (a, l) = (s.asked, s.left);
    format!(
        "shapes {} -> {}, chains {} -> {}, loads {} -> {}",
        a.shapes, l.shapes, a.chains, l.chains, a.loads, l.loads
    )
}

#[test]
fn the_functions() {
    let mut text = String::new();
    for (src, train, more) in PROPS {
        trained_live(src, 1, train, |t| {
            t.check(train);
            t.sample(more, 3);
            let g = t.graph().0;
            text += &format!(
                "// {src}\n// after {train:?}\n{}\n{}\n\n",
                ops(&g),
                count(&g)
            );
        });
    }
    golden("props.txt", &text);
}

#[test]
fn the_kernels() {
    for (name, src, train) in PROP_KERNELS {
        trained_live(src, 1, train, |t| {
            t.check(train);
            let g = t.graph().0;
            eprintln!("{name}: {}\n{g}", count(&g));
        });
    }
}

/// What a named site did, made by hand: the small T0 has no array with a property, and no function with
/// hundreds of shapes.
#[derive(Clone, Copy)]
struct Site {
    kind: ObjectKind,
    /// The ShapeId, and the new one of a site that adds the field.
    shape: u32,
    to: Option<u32>,
    field: u16,
    /// The kind of the handler of a field in the object, and what the fact says of the field.
    takes: i32,
    rep: FieldRep,
}

/// Shape `i` of the sites made by hand.
fn shape(i: usize) -> u32 {
    0x3_0000 + 128 * i as u32
}

impl Site {
    /// A field with any value of an ordinary object.
    fn own(i: usize, field: usize) -> Site {
        Site {
            kind: ObjectKind::Ordinary,
            shape: shape(i),
            to: None,
            field: field as u16,
            takes: LAYOUT.feedback.in_object,
            rep: FieldRep::Any,
        }
    }

    fn add(from: usize, to: usize, field: usize) -> Site {
        Site {
            to: Some(shape(to)),
            ..Site::own(from, field)
        }
    }

    /// The fact and the row for `slot`.
    fn case(self, slot: u32) -> (PropertyFacts, LiveCase) {
        let hint = FieldHint {
            rep: self.rep,
            constant: false,
        };
        let desc = |fields: u16| {
            let key = |i| KeyRef::String(UnitString::new(&format!("p{i}")));
            Arc::new(ShapeDesc {
                proto: ProtoRef::Unknown,
                kind: self.kind,
                elements: Some(ElementsKind::PackedInt32),
                flags: ShapeFlags::EXTENSIBLE,
                capacity: 4,
                fields: vec![hint; usize::from(fields)],
                keys: (0..fields).map(|i| (key(i), PropAttrs::WRITABLE)).collect(),
            })
        };
        let field = self.field;
        let (receiver, access, row) = match self.to {
            None => (desc(field + 1), Access::OwnField { field }, LiveAccess::Own),
            Some(to) => {
                let access = Access::AddField {
                    to: desc(field + 1),
                    field,
                };
                (desc(field), access, LiveAccess::Add { to, valid: None })
            }
        };
        let (kind, offset) = match field.checked_sub(4) {
            None => (self.takes, LAYOUT.object.fields + 8 * u32::from(field)),
            Some(k) => (self.takes + 1, LAYOUT.object.slots_data + 8 * u32::from(k)),
        };
        let facts = PropertyFacts {
            state: IcState::Monomorphic,
            cases: vec![PropertyCase { receiver, access }],
            values: TypeSet::EMPTY,
        };
        let row = LiveCase {
            slot,
            case: 0,
            shape_id: self.shape,
            handler: V.int32(kind | (offset << LAYOUT.feedback.shift) as i32),
            access: row,
        };
        (facts, row)
    }
}

/// Calls `f` with the request for the first function of `src`: its named sites are `sites`, in the order
/// of the code, and its numbers are int32.
fn by_hand<R>(src: &str, sites: &[Site], f: impl FnOnce(&CompileRequest<'_>) -> R) -> R {
    use FeedbackSlotKind as K;
    let unit = unit(src);
    let function = &unit.unit().functions[1];
    let (mut facts, mut live) = (no_facts(), LiveIds::default());
    let mut sites = sites.iter();
    for (slot, kind) in function.feedback_slots.iter().enumerate() {
        let slot = slot as u32;
        let mut named = || {
            let (facts, row) = sites.next().expect("a site").case(slot);
            live.cases.push(row);
            facts
        };
        let fact = match kind {
            K::LoadNamed => SlotFacts::LoadNamed(named()),
            K::StoreNamed => SlotFacts::StoreNamed(named()),
            K::BinaryOp => SlotFacts::BinaryOp(BinaryHint::INT32),
            K::CompareOp => SlotFacts::CompareOp(CompareHint::INT32),
            _ => continue,
        };
        facts.insert(1, slot, fact).expect("a good fact");
    }
    assert!(sites.next().is_none(), "{src}: a site too many");
    f(&CompileRequest {
        force: true,
        live: Some(&live),
        control: Control::Nested,
        ..request(1, function, &facts)
    })
}

/// How many nodes of the graph of `build` are `what`.
fn built(src: &str, sites: &[Site], what: fn(&Op) -> bool) -> usize {
    by_hand(src, sites, |req| {
        let cfg = cfg::build(req).expect("blocks");
        let g = build::build(req, &cfg).expect("a graph");
        g.order().filter(|&n| what(&g.node(n).op)).count()
    })
}

/// Rule L4: the slow arm of an element store gives an array another shape, and `AddField` needs the exact
/// one.
#[test]
fn only_an_ordinary_object_gets_a_field() {
    for (kind, typed) in [
        (ObjectKind::Ordinary, 1),
        (ObjectKind::Array, 0),
        (ObjectKind::Function, 0),
    ] {
        // Out of line: there a field has one place for every kind of object.
        let site = Site {
            kind,
            ..Site::add(1, 2, 5)
        };
        let count = built("function f(o, v) { o.p = v; }", &[site], |op| {
            matches!(op, Op::AddField { .. })
        });
        assert_eq!(count, typed, "{kind:?}");
    }
}

/// Rule L7: the handler of an added field against the representation in the fact.
#[test]
fn an_added_field_takes_what_the_fact_says() {
    use FieldRep::*;
    let f = &LAYOUT.feedback;
    for (takes, reps) in [
        (f.in_object, &[Any][..]),
        (f.store_int32, &[Any, Int32, Double]),
        (f.store_number, &[Any, Double]),
        (f.store_heap, &[Any, Heap]),
    ] {
        for rep in [Unset, Int32, Double, Heap, Any] {
            let site = Site {
                takes,
                rep,
                ..Site::add(1, 2, 0)
            };
            let count = built("function f(o, v) { o.p = v; }", &[site], |op| {
                matches!(op, Op::AddField { .. })
            });
            assert_eq!(count == 1, reps.contains(&rep), "kind {takes}, {rep:?}");
        }
    }
}

/// Rule K6 of `ir/keep.rs`: two ordinary objects with two shapes are two objects. An array can get the
/// other shape between the checks, so the load comes again.
#[test]
fn two_shapes_of_arrays_can_be_one_object() {
    for (kind, loads) in [(ObjectKind::Ordinary, 1), (ObjectKind::Array, 2)] {
        let sites = [1, 2, 1].map(|i| Site {
            kind,
            ..Site::own(i, 5)
        });
        let src = "function f(a, b) { var x = a.p; b.p = 1; return x + a.p; }";
        let count = built(src, &sites, |op| matches!(op, Op::LoadSlotsField { .. }));
        assert_eq!(count, loads, "{kind:?}");
    }
}

/// Long functions with hundreds of sites have code (rule H10 of `pass::hoist`): in one loop, and in loops in
/// each other.
#[test]
fn long_functions_have_code() {
    let sum = |n: usize, f: &dyn Fn(usize) -> String| (0..n).map(f).collect::<String>();
    let objects = 1000;
    // Fields of one object ; a field of an object of its own for each site ; an added field there.
    let fields: Vec<Site> = (0..400).map(|i| Site::own(objects, i)).collect();
    let pair = |i: usize, last: Site| [Site::own(objects, i), last];
    let own = |i: usize| pair(i, Site::own(2 * i, 1));
    let add = |i: usize| pair(i, Site::add(2 * i, 2 * i + 1, 1));
    let own: Vec<Site> = (0..300).flat_map(own).collect();
    let add: Vec<Site> = (0..240).flat_map(add).collect();
    for (what, body, sites) in [
        (
            "stores",
            sum(400, &|i| format!("o.p{i} = i; ")),
            &fields[..],
        ),
        (
            "loads",
            sum(300, &|i| format!("s = s + o.p{i} | 0; ")),
            &fields[..300],
        ),
        ("shapes", sum(300, &|i| format!("o.p{i}.q = i; ")), &own[..]),
        (
            "new fields",
            sum(240, &|i| format!("o.p{i}.q = i; ")),
            &add[..],
        ),
    ] {
        for loops in [1, 8] {
            let open = sum(loops, &|k| {
                format!("for (var i{k} = 0; i{k} < n; i{k}++) {{ ")
            });
            let close = "}".repeat(loops);
            let src =
                format!("function f(o, n) {{ var i = 1, s = 0; {open}{body}{close} return s; }}");
            by_hand(&src, sites, |req| {
                assert!(req.bytecode.len() <= MAX_BYTECODE);
                let start = Instant::now();
                match compile(req) {
                    Ok(_) => {}
                    // The values have their places before the code asks for the native word.
                    Err(Refusal::Missing(Part::NativeFeed)) if !native_feed() => {}
                    Err(e) => panic!("{what}, {loops} loops: {e:?}"),
                }
                let (bytes, time) = (req.bytecode.len(), start.elapsed());
                eprintln!("{what:10} {loops} loops, {bytes:5} bytes: {time:?}");
            });
        }
    }
}

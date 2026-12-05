//! The records of step 5 (H37 A1h; `src/records.rs`) on the project tests/records (its README
//! lists the files): the record keys (the tsrs -> NodeKind map) and the hints. The binary runs
//! once (tsrs keeps process-wide state); every test reads that run.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use ep9_hints::{DeclRef, Expect, Hints, NodeKind, Record, Repr, TsFlags, read};

const BIN: &str = env!("CARGO_BIN_EXE_ep9-typecheck");

fn project() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/records")
}

struct Run {
    hints: Hints,
    stats: String,
}

fn run() -> &'static Run {
    static RUN: OnceLock<Run> = OnceLock::new();
    RUN.get_or_init(|| {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("records");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out.ep9h");
        let stats = dir.join("stats.json");
        let o = Command::new(BIN)
            .current_dir(&dir)
            .args([
                project().to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
                "--stats",
                stats.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        // target es2022: useDefineForClassFields; no decorators.
        let expect = Expect {
            fact_schema_version: ep9_typecheck::FACT_SCHEMA_VERSION,
            ts_flags: TsFlags {
                use_define_for_class_fields: true,
                experimental_decorators: false,
                emit_decorator_metadata: false,
            },
        };
        let bytes = std::fs::read(&out).unwrap();
        Run {
            hints: read(&bytes, &expect).expect("ep9_hints::read accepts the output"),
            stats: std::fs::read_to_string(&stats).unwrap(),
        }
    })
}

/// One file of the run: its text, its index in the table and its records.
struct File {
    text: String,
    index: u32,
    records: &'static [Record],
}

fn file(name: &str) -> File {
    let h = &run().hints;
    let index = h
        .find_file(&format!("src/{name}"))
        .unwrap_or_else(|| panic!("src/{name} is not in the table"));
    let f = &h.files[index];
    let first = f.first_record as usize;
    File {
        text: std::fs::read_to_string(project().join("src").join(name)).unwrap(),
        index: u32::try_from(index).unwrap(),
        records: &h.records[first..first + f.record_count as usize],
    }
}

impl File {
    /// The byte offset of occurrence `nth` (from 0) of `needle`.
    fn at(&self, needle: &str, nth: usize) -> u32 {
        let (i, _) = self
            .text
            .match_indices(needle)
            .nth(nth)
            .unwrap_or_else(|| panic!("no {needle:?} #{nth} in the text"));
        u32::try_from(i).unwrap()
    }

    /// The records on the span start..end.
    fn on(&self, start: u32, end: u32) -> Vec<&Record> {
        self.records
            .iter()
            .filter(|r| (r.start, r.end) == (start, end))
            .collect()
    }

    /// The record of `kind` on start..start+len (it must exist).
    fn rec_at(&self, start: u32, len: usize, kind: NodeKind) -> &Record {
        let end = start + u32::try_from(len).unwrap();
        let near: Vec<_> = self
            .records
            .iter()
            .filter(|r| r.start <= end && r.end >= start)
            .map(|r| (r.start, r.end, r.kind))
            .collect();
        self.records
            .iter()
            .find(|r| (r.start, r.end, r.kind) == (start, end, kind))
            .unwrap_or_else(|| {
                panic!(
                    "no {kind:?} record on {start}..{end} ({:?}); near: {near:?}",
                    &self.text[start as usize..end as usize]
                )
            })
    }

    /// The record of `kind` on occurrence `nth` of `needle`.
    fn rec(&self, needle: &str, nth: usize, kind: NodeKind) -> &Record {
        self.rec_at(self.at(needle, nth), needle.len(), kind)
    }

    /// No record on start..start+len.
    fn none_at(&self, start: u32, len: usize) {
        let end = start + u32::try_from(len).unwrap();
        let on = self.on(start, end);
        assert!(
            on.is_empty(),
            "a record on {start}..{end} ({:?}): {on:?}",
            &self.text[start as usize..end as usize]
        );
    }

    /// No record on occurrence `nth` of `needle`.
    fn none(&self, needle: &str, nth: usize) {
        self.none_at(self.at(needle, nth), needle.len());
    }
}

#[test]
fn one_record_per_core_kind_at_a_value_position() {
    use NodeKind as K;
    let f = file("kinds.ts");
    for (needle, nth, kind) in [
        ("p.x", 0, K::StaticMemberExpression),
        ("p.x * p.x", 0, K::BinaryExpression),
        ("Math.sqrt(p.x * p.x + p.y * p.y)", 0, K::CallExpression),
        ("new Point(3, 4)", 0, K::NewExpression),
        ("3", 0, K::NumericLiteral),
        ("norm(pt)", 0, K::CallExpression),
        ("{ pt }", 0, K::ObjectExpression),
        ("[b, a]", 0, K::ArrayExpression),
        ("[a, b] = [b, a]", 0, K::AssignmentExpression),
        ("({ a, b } = { a: b, b: a })", 0, K::ParenthesizedExpression),
        ("{ a, b } = { a: b, b: a }", 0, K::AssignmentExpression),
        ("{ a: b, b: a }", 0, K::ObjectExpression),
        ("[a = 5] = [b]", 0, K::AssignmentExpression),
        ("[b]", 0, K::ArrayExpression),
        ("a > 0 && b > 0", 0, K::LogicalExpression),
        ("a > 0", 0, K::BinaryExpression),
        ("a += 1", 0, K::AssignmentExpression),
        ("a++", 0, K::UpdateExpression),
        ("--b", 0, K::UpdateExpression),
        ("typeof a", 0, K::UnaryExpression),
        ("a ? b : 0", 0, K::ConditionalExpression),
        ("`v${a}`", 0, K::TemplateLiteral),
        (
            "(v: number): number => v * 2",
            0,
            K::ArrowFunctionExpression,
        ),
        (
            "function (w: number): number {\n  return w;\n}",
            0,
            K::Function,
        ),
        ("(a as number)", 0, K::ParenthesizedExpression),
        ("a as number", 0, K::TSAsExpression),
        ("pt!", 0, K::TSNonNullExpression),
        ("pt!.x", 0, K::StaticMemberExpression),
        ("this.#tag", 0, K::PrivateFieldExpression),
        ("this.x = x", 0, K::AssignmentExpression),
        ("this", 0, K::ThisExpression),
        ("await Promise.resolve(a)", 0, K::AwaitExpression),
    ] {
        f.rec(needle, nth, kind);
    }
    // References: the receiver of `p.x`, a shorthand value, the targets of a destructuring
    // assignment, the local of an export specifier.
    f.rec_at(f.at("p.x", 0), 1, K::IdentifierReference);
    f.rec_at(f.at("{ pt }", 0) + 2, 2, K::IdentifierReference);
    f.rec_at(f.at("[a, b] =", 0) + 1, 1, K::IdentifierReference);
    f.rec_at(f.at("{ a, b } =", 0) + 2, 1, K::IdentifierReference);
    f.rec_at(f.at("a as renamed", 0), 1, K::IdentifierReference);
    f.rec_at(f.at("[a = 5]", 0) + 1, 1, K::IdentifierReference);
}

#[test]
fn no_record_on_a_name_a_type_or_a_destructuring_target() {
    let f = file("kinds.ts");
    // Declaration names, a property name, a label, an exported name.
    f.none("Point", 0);
    f.none("norm", 0);
    f.none_at(f.at("x: number;", 0), 1);
    f.none_at(f.at("{ a: b", 0) + 2, 1);
    f.none("label", 0);
    f.none("label", 1);
    f.none("renamed", 0);
    f.none_at(f.at("p.x", 0) + 2, 1);
    // A type annotation.
    f.none_at(f.at("v: number", 0) + 3, 6);
    // Destructuring targets and a default in one (oxc: assignment targets).
    f.none("[a, b]", 0);
    f.none("{ a, b }", 0);
    f.none("[a = 5]", 0);
    f.none("a = 5", 0);
}

#[test]
fn no_record_where_oxc_has_another_kind() {
    use NodeKind as K;
    let f = file("traps.ts");
    // import(x): oxc ImportExpression; its argument is a string literal.
    f.none("import(\"./kinds\")", 0);
    f.rec("\"./kinds\"", 0, K::StringLiteral);
    f.rec("\"./kinds\"", 1, K::StringLiteral);
    // `#x in o`: oxc PrivateInExpression; `o` is a reference.
    f.none("#x in o", 0);
    f.rec_at(f.at("#x in o", 0) + 6, 1, K::IdentifierReference);
    // A comma list: oxc SequenceExpression; its parts keep their records.
    f.none("i++, j++", 0);
    f.rec("i++", 0, K::UpdateExpression);
    f.rec("j++", 0, K::UpdateExpression);
    f.none("i = 0, j = 1", 0);
    f.rec("p ? p.x + s : s", 0, K::ConditionalExpression);
    f.rec("p.x + s", 0, K::BinaryExpression);
    f.none("first", 0);
}

#[test]
fn hints_of_member_call_and_new_records() {
    use NodeKind as K;
    let h = &run().hints;
    let f = file("kinds.ts");
    let at = |needle: &str| DeclRef {
        file: f.index,
        offset: f.at(needle, 0),
    };
    for name in ["kinds.ts", "traps.ts"] {
        let i = h.find_file(&format!("src/{name}")).unwrap();
        assert!(!h.files[i].has_type_errors, "{name} has type errors");
    }
    // One class, Point; its fields x, y and #tag have slots 0, 1 and 2.
    assert_eq!(h.classes.len(), 1, "{:?}", h.classes);
    let point = h.classes[0];
    assert_eq!(point.decl, at("export class Point"));
    assert!(point.slot_count >= 3 && point.field_count >= 3, "{point:?}");
    assert_eq!(
        h.class_fields(&point)[..3],
        [at("x: number;"), at("y: number;"), at("#tag = 0;")]
    );
    // Member kinds: the receiver class, and the slot of a field.
    let this_x = f.rec("this.x", 0, K::StaticMemberExpression);
    assert_eq!(
        (this_x.class, this_x.slot),
        (Some(0), Some(0)),
        "{this_x:?}"
    );
    assert_eq!(this_x.repr, Repr::Number);
    assert!(this_x.non_null, "{this_x:?}");
    let p_y = f.rec("p.y", 0, K::StaticMemberExpression);
    assert_eq!((p_y.class, p_y.slot), (Some(0), Some(1)), "{p_y:?}");
    // A private field has a slot too: the layout holds the tsrs symbol name of `#tag`.
    let tag = f.rec("this.#tag", 0, K::PrivateFieldExpression);
    assert_eq!((tag.class, tag.slot), (Some(0), Some(2)), "{tag:?}");
    let nn = f.rec("pt!.x", 0, K::StaticMemberExpression);
    assert_eq!((nn.class, nn.slot), (Some(0), Some(0)), "{nn:?}");
    // New and call: the call target declaration; a lib target has the dts/lib bit only.
    let new = f.rec("new Point(3, 4)", 0, K::NewExpression);
    assert_eq!(new.repr, Repr::ClassInstance);
    assert_eq!(new.class, Some(0));
    assert_eq!(new.call_target, Some(at("constructor(")), "{new:?}");
    let call = f.rec("norm(pt)", 0, K::CallExpression);
    assert_eq!(
        call.call_target,
        Some(at("export function norm")),
        "{call:?}"
    );
    assert_eq!(call.repr, Repr::Number);
    let sqrt = f.rec("Math.sqrt(p.x * p.x + p.y * p.y)", 0, K::CallExpression);
    assert_eq!((sqrt.call_target, sqrt.dts_lib), (None, true), "{sqrt:?}");
    // Values.
    let pt = f.rec_at(f.at("norm(pt)", 0) + 5, 2, K::IdentifierReference);
    assert_eq!(
        (pt.repr, pt.class),
        (Repr::ClassInstance, Some(0)),
        "{pt:?}"
    );
    assert_eq!(f.rec("typeof a", 0, K::UnaryExpression).repr, Repr::String);
    assert_eq!(
        f.rec("a > 0 && b > 0", 0, K::LogicalExpression).repr,
        Repr::Boolean
    );
    assert_eq!(
        f.rec(
            "(v: number): number => v * 2",
            0,
            K::ArrowFunctionExpression
        )
        .repr,
        Repr::Function
    );
}

#[test]
fn stats_json_names_every_file() {
    let s = &run().stats;
    assert!(s.starts_with("{\"tsrs\":\""), "{s}");
    for (name, errors) in [
        ("src/kinds.ts", false),
        ("src/stats.ts", true),
        ("src/traps.ts", false),
    ] {
        assert!(
            s.contains(&format!(
                "{{\"path\":\"{name}\",\"has_type_errors\":{errors},\"value_nodes\":"
            )),
            "{s}"
        );
    }
    assert_eq!(s.matches("\"panics\":0}").count(), 3, "{s}");
    assert_eq!(s.matches("\"merged\":0,").count(), 3, "{s}");
}

/// The count `key` on the stats JSON line of `path`.
fn stat(path: &str, key: &str) -> u64 {
    let s = &run().stats;
    let head = format!("{{\"path\":\"{path}\",");
    let line = s
        .lines()
        .find(|l| l.starts_with(&head))
        .unwrap_or_else(|| panic!("no stats line of {path}: {s}"));
    let (_, rest) = line
        .split_once(&format!("\"{key}\":"))
        .unwrap_or_else(|| panic!("no {key} in {line}"));
    rest.chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap_or_else(|_| panic!("{key} is not a number in {line}"))
}

/// The any share of SP-HintPrecision (H37 A1h item 5) counts each top type: src/stats.ts has
/// one value typed any, one typed unknown and one unresolved name (the error type). The R12
/// class-receiver base counts `pt.x` (an own class) and `plain.n`, not `Point.prototype` (a
/// static access), `Space.k` (a namespace) or `Tint.Red` (an enum).
#[test]
fn stats_count_the_any_share_and_the_r12_base() {
    let h = &run().hints;
    let i = h.find_file("src/stats.ts").unwrap();
    assert!(
        h.files[i].has_type_errors,
        "src/stats.ts has an unresolved name"
    );
    for (key, want) in [
        ("any", 1),
        ("unknown", 1),
        ("error", 1),
        ("dynamic_access", 2),
        ("own_class_receiver", 1),
    ] {
        assert_eq!(stat("src/stats.ts", key), want, "{key}: {}", run().stats);
    }
    assert!(stat("src/stats.ts", "value_nodes") >= 3, "{}", run().stats);
}

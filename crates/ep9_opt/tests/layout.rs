//! Each number of [`OptLayout`](ep9_opt::OptLayout) has a name in the VM. This test reads the text of
//! the VM source, so it needs no edge to the VM: a constant that goes away or gets another name fails
//! here, and not in a tier that reads a wrong offset.

mod common;

use ep9_opt::OptLayout;
use std::path::Path;

fn source(path: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(path);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn every_fact_has_a_source_in_the_vm() {
    let layout = source("ep9_vm/src/layout.rs");
    let flags = source("ep9_vm/src/function_info.rs");
    let value = source("ep9_value/src/value.rs");
    let mut seams = Vec::new();
    let mut count = 0;
    for (group, fields) in OptLayout::sources() {
        for (field, from) in fields {
            count += 1;
            let (file, name) = from.split_once("::").expect("a file and a name");
            let there = |text: &str, forms: &[String]| {
                forms.iter().any(|f| {
                    text.match_indices(f.as_str()).any(|(i, _)| {
                        !text[i + f.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
                    })
                })
            };
            let constant = [format!("pub const {name}")];
            let ok = match file {
                "layout" => there(&layout, &constant),
                "fi_flags" => there(&flags, &constant),
                "Value" => there(
                    &value,
                    &[
                        format!("pub const {name}"),
                        format!("pub const fn {name}"),
                        format!("pub fn {name}"),
                    ],
                ),
                "seam" => {
                    seams.push(name);
                    true
                }
                _ => false,
            };
            assert!(ok, "{group}.{field}: no {from} in the VM");
        }
    }
    assert!(count > 70, "{count} facts");
    // What the VM does not have yet: the seam of T2 adds it.
    assert_eq!(seams, ["RT_DEOPT_CODE", "BIGINT_LENGTH"]);
    // It has this one, under a name that no other crate can use.
    let bigint = source("ep9_vm/src/bigint.rs");
    assert!(
        bigint.contains(
            "/// u32: digit count (bits 0-30) and sign (bit 31).\n    pub const LEN: usize"
        )
    );
}

/// A native slot of the frame: the receiver, the parameters below it, the locals at the frame pointer.
#[test]
fn the_slots_of_the_frame() {
    use common::{LAYOUT, a, r};
    let f = &LAYOUT.frame;
    assert_eq!(f.slot(ep9_bytecode::Register::RECEIVER), -72);
    assert_eq!((f.slot(a(0)), f.slot(a(3))), (-80, -104));
    assert_eq!((f.slot(r(0)), f.slot(r(5))), (0, 40));
}

//! Every test file of this folder but those of `all_serial.rs`, as the modules of 1 test binary.
//!
//! Why: a release test binary is 1 fat-LTO link of the whole engine. The CI job "release tests"
//! made 59 of them, 1 for each file; with this file and `all_serial.rs` it makes 2 (CI-TIME).
//!
//! `Cargo.toml` gives both `test = false`, and each file stays a test target of its own. So
//! `cargo test -p ep9_builtins` runs each test once, in the binary of its file, and
//! `--test all` and `--test all_serial -- --test-threads=1` run each test once, in 2 binaries.
//! A new test file needs a line here or in `all_serial.rs`: the test below says which.
#![allow(clippy::duplicate_mod)] // each file says `mod common;`

#[path = "array_buffer.rs"]
mod array_buffer;
#[path = "array_from_async.rs"]
mod array_from_async;
#[path = "async_fn.rs"]
mod async_fn;
#[path = "async_gen.rs"]
mod async_gen;
#[path = "atomics.rs"]
mod atomics;
#[path = "base64.rs"]
mod base64;
#[path = "bigint.rs"]
mod bigint;
#[path = "boolean.rs"]
mod boolean;
#[path = "bound.rs"]
mod bound;
#[path = "class_fields.rs"]
mod class_fields;
#[path = "collections.rs"]
mod collections;
#[path = "date.rs"]
mod date;
#[path = "disposable.rs"]
mod disposable;
#[path = "facts_export.rs"]
mod facts_export;
#[path = "far_keys.rs"]
mod far_keys;
#[path = "function.rs"]
mod function;
#[path = "function_to_string.rs"]
mod function_to_string;
#[path = "generator.rs"]
mod generator;
#[path = "global.rs"]
mod global;
#[path = "intern_at_load.rs"]
mod intern_at_load;
#[path = "iterator.rs"]
mod iterator;
#[path = "json.rs"]
mod json;
#[path = "json_raw.rs"]
mod json_raw;
#[path = "lazy_namespace.rs"]
mod lazy_namespace;
#[path = "math.rs"]
mod math;
#[path = "module.rs"]
mod module;
#[path = "module_source.rs"]
mod module_source;
#[path = "number.rs"]
mod number;
#[path = "object.rs"]
mod object;
#[path = "presets_object_model.rs"]
mod presets_object_model;
#[path = "primitive_wrappers.rs"]
mod primitive_wrappers;
#[path = "proxy.rs"]
mod proxy;
#[path = "realm.rs"]
mod realm;
#[path = "realm_r5.rs"]
mod realm_r5;
#[path = "reference_order.rs"]
mod reference_order;
#[path = "reflect.rs"]
mod reflect;
#[path = "regexp.rs"]
mod regexp;
#[path = "spec_builtins2.rs"]
mod spec_builtins2;
#[path = "spec_builtins3.rs"]
mod spec_builtins3;
#[path = "spec_builtins4.rs"]
mod spec_builtins4;
#[path = "spec_builtins5.rs"]
mod spec_builtins5;
#[path = "string.rs"]
mod string;
#[path = "symbol.rs"]
mod symbol;
#[path = "table.rs"]
mod table;
#[path = "typed_array.rs"]
mod typed_array;
#[path = "typed_array_from_of.rs"]
mod typed_array_from_of;
#[path = "typed_array_hooks.rs"]
mod typed_array_hooks;
#[path = "typed_array_proto.rs"]
mod typed_array_proto;
#[path = "vm_small.rs"]
mod vm_small;
#[path = "weakref.rs"]
mod weakref;
#[path = "with_stmt.rs"]
mod with_stmt;

/// The test files that the text of `all.rs` or `all_serial.rs` names, one for each
/// `#[path = "x.rs"]` line. The line after it must say `mod x;`.
fn listed(list: &str) -> Vec<String> {
    let lines: Vec<&str> = list.lines().map(str::trim).collect();
    let mut names = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(name) = line
            .strip_prefix("#[path = \"")
            .and_then(|l| l.strip_suffix(".rs\"]"))
        else {
            continue;
        };
        assert_eq!(
            lines.get(i + 1).copied(),
            Some(format!("mod {name};").as_str()),
            "the line after the path of {name}.rs"
        );
        names.push(name.to_string());
    }
    names
}

/// What is wrong with the 2 lists (the texts of `all.rs` and `all_serial.rs`) for the test files
/// `files`: the name of each, and true when it calls `set_human_fast_paths`. Every file must be in
/// exactly 1 list, so the release job loses no test. A file that turns the human fast paths off
/// must be in `all_serial.rs`: the switch is process-wide (while 1 isolate has it off, no isolate
/// takes the forwarded call path; `ANY_OFF` in `crates/ep9_vm/src/call.rs`), so such a test must
/// not run next to a test that counts hits.
fn faults(all: &str, serial: &str, files: &[(String, bool)]) -> Vec<String> {
    let (all, serial) = (listed(all), listed(serial));
    let mut faults = Vec::new();
    for (file, switch) in files {
        let count = |list: &[String]| list.iter().filter(|n| *n == file).count();
        let (in_all, in_serial) = (count(&all), count(&serial));
        let want = if *switch { "all_serial.rs" } else { "all.rs" };
        if in_all + in_serial != 1 {
            faults.push(format!(
                "{file}.rs is {in_all} times in all.rs and {in_serial} times in all_serial.rs: \
                 want it once, in {want}"
            ));
        } else if *switch && in_serial == 0 {
            faults.push(format!(
                "{file}.rs calls set_human_fast_paths: move it to {want}"
            ));
        }
    }
    for name in all.iter().chain(&serial) {
        if !files.iter().any(|(file, _)| file == name) {
            faults.push(format!("{name}.rs is in a list, but there is no such file"));
        }
    }
    faults
}

#[test]
fn every_test_file_is_in_one_list() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if let Some(stem) = name.strip_suffix(".rs")
            && stem != "all"
            && stem != "all_serial"
        {
            let switch = read(&name).contains("set_human_fast_paths");
            files.push((stem.to_string(), switch));
        }
    }
    assert!(!files.is_empty());
    let faults = faults(&read("all.rs"), &read("all_serial.rs"), &files);
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// The check above finds each kind of fault.
#[test]
fn the_list_check_finds_each_fault() {
    let list = |names: &[&str]| -> String {
        names
            .iter()
            .map(|n| format!("#[path = \"{n}.rs\"]\nmod {n};\n"))
            .collect()
    };
    let files = [("a", false), ("b", false), ("s", true)].map(|(n, s)| (n.to_string(), s));
    let check = |all: &[&str], serial: &[&str]| faults(&list(all), &list(serial), &files);
    assert!(check(&["a", "b"], &["s"]).is_empty());
    // A file of the plain kind may run serially too.
    assert!(check(&["a"], &["b", "s"]).is_empty());
    for (all, serial, want) in [
        (&["a"][..], &["s"][..], "b.rs is 0 times in all.rs and 0"),
        (&["a", "b"], &["b", "s"], "b.rs is 1 times in all.rs and 1"),
        (&["a", "b", "b"], &["s"], "b.rs is 2 times in all.rs and 0"),
        (&["a", "b", "s"], &[], "s.rs calls set_human_fast_paths"),
        (&["a", "b", "c"], &["s"], "c.rs is in a list, but there is"),
    ] {
        let faults = check(all, serial);
        assert!(
            faults.len() == 1 && faults[0].starts_with(want),
            "want {want}, got {faults:?}"
        );
    }
}

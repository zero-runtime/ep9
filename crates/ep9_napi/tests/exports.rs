//! `exports.txt`, from which `ep9_cli/build.rs` makes the lists of the linker, names each function of
//! `src/abi` and nothing else. A name that is missing there would be missing in the program.

use std::collections::BTreeSet;
use std::path::Path;

#[test]
fn the_list_names_each_function() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |p: &Path| std::fs::read_to_string(p).expect("a file of the crate");
    let list = read(&root.join("exports.txt"));
    let names: Vec<&str> = list
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let mut functions = BTreeSet::new();
    let mut unmarked = Vec::new();
    for file in std::fs::read_dir(root.join("src/abi")).expect("src/abi") {
        let text = read(&file.expect("a file").path());
        let mut marked = false;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("pub unsafe extern \"C\" fn ") {
                let name = rest.split('(').next().unwrap_or(rest);
                functions.insert(name.to_string());
                if !marked {
                    unmarked.push(name.to_string());
                }
            }
            marked = line == "#[unsafe(no_mangle)]";
        }
    }
    assert_eq!(unmarked, Vec::<String>::new(), "no #[unsafe(no_mangle)]");
    assert_eq!(names.len(), 162);
    let names: BTreeSet<String> = names.into_iter().map(Into::into).collect();
    assert_eq!(names, functions);
}

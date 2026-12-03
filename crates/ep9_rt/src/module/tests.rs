//! T1.4: the resolver rules R1-R4 of stage 1 and their error texts, on files in a temp dir.

use std::path::{Path, PathBuf};

use super::*;

/// A new empty directory for one test (removed by [`Dir::drop`]).
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("ep9-rt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("a test directory");
        Dir(d)
    }

    /// Writes `rel` (with its parent dirs); gives its canonical path.
    fn file(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().expect("a parent")).expect("dirs");
        std::fs::write(&p, text).expect("a test file");
        std::fs::canonicalize(&p).expect("canonical")
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn name(p: &Path) -> String {
    p.display().to_string()
}

#[test]
fn r2_relative_and_absolute_paths_name_the_real_file() {
    let d = Dir::new("r2");
    let main = d.file("app/main.mjs", "");
    let a = d.file("app/a.mjs", "");
    let b = d.file("lib/b.js", "");
    let mut l = Loader::new(d.path().to_path_buf());
    assert_eq!(l.resolve(&name(&main), "./a.mjs"), Ok(name(&a)));
    assert_eq!(l.resolve(&name(&main), "../lib/b.js"), Ok(name(&b)));
    // The edges of the graph (Rust data only).
    let id = l.graph.id_of(&name(&main)).expect("main is a node");
    let edges = &l.graph.node(id).expect("node").edges;
    assert_eq!(edges.len(), 2);
    assert_eq!(edges[0].specifier, "./a.mjs");
    assert_eq!(edges[0].kind, Kind::Import);
    assert_eq!(Some(edges[0].target), l.graph.id_of(&name(&a)));
    assert_eq!(Some(edges[1].target), l.graph.id_of(&name(&b)));
    // `/` + the absolute path (on Windows an absolute path has a drive: file: URLs there).
    if cfg!(unix) {
        assert_eq!(l.resolve(&name(&main), &name(&b)), Ok(name(&b)));
    }
    // Two specifiers of one file give one name.
    assert_eq!(l.resolve(&name(&a), "./../app/./a.mjs"), Ok(name(&a)));
}

/// Codex r1 F4: the VM calls resolve on every `import()`, also of a cached module. A repeated
/// resolve keeps one edge; a new specifier still adds one.
#[test]
fn t14_repeated_resolve_keeps_one_edge() {
    let d = Dir::new("t14-edges");
    let main = d.file("main.mjs", "");
    let a = d.file("a.mjs", "");
    let b = d.file("b.js", "");
    let mut l = Loader::new(d.path().to_path_buf());
    for _ in 0..3 {
        assert_eq!(l.resolve(&name(&main), "./a.mjs"), Ok(name(&a)));
    }
    let id = l.graph.id_of(&name(&main)).expect("main is a node");
    assert_eq!(l.graph.node(id).expect("node").edges.len(), 1);
    assert_eq!(l.resolve(&name(&main), "./b.js"), Ok(name(&b)));
    assert_eq!(l.graph.node(id).expect("node").edges.len(), 2);
}

#[test]
fn r2_import_takes_the_exact_file() {
    let d = Dir::new("r2-exact");
    let main = d.file("main.mjs", "");
    d.file("a.mjs", "");
    d.file("dir/index.mjs", "");
    let mut l = Loader::new(d.path().to_path_buf());
    // No extension search.
    let e = l.resolve(&name(&main), "./a").expect_err("no file a");
    assert!(
        e.starts_with("Cannot find module '") && e.ends_with("[ERR_MODULE_NOT_FOUND]"),
        "{e}"
    );
    assert!(e.contains(&format!("imported from {}", name(&main))), "{e}");
    // No directory index.
    let e = l.resolve(&name(&main), "./dir").expect_err("a directory");
    assert!(
        e.starts_with("Directory import '") && e.ends_with("[ERR_UNSUPPORTED_DIR_IMPORT]"),
        "{e}"
    );
}

#[test]
fn r2_eval_code_and_scripts_resolve_from_their_directory() {
    let d = Dir::new("r2-base");
    let a = d.file("a.mjs", "");
    let sub = d.file("sub/b.mjs", "");
    let mut l = Loader::new(d.path().to_path_buf());
    // `[eval]`: the cwd of the runtime.
    assert_eq!(l.resolve(EVAL_NAME, "./a.mjs"), Ok(name(&a)));
    // A script named by a path relative to the cwd: its own directory.
    assert_eq!(l.resolve("sub/main.js", "./b.mjs"), Ok(name(&sub)));
    let id = l.graph.id_of("sub/main.js").expect("the script is a node");
    assert_eq!(l.graph.node(id).map(|n| n.format), Some(Format::Script));
}

#[test]
fn r2_a_bare_specifier_is_not_looked_up() {
    let d = Dir::new("r2-bare");
    let mut l = Loader::new(d.path().to_path_buf());
    assert_eq!(
        l.resolve(EVAL_NAME, "lodash"),
        Err(
            "Cannot find package 'lodash' imported from [eval] (ep9_rt stage 1 has no package lookup; use ./, ../, / or file:) [ERR_MODULE_NOT_FOUND]"
                .to_string()
        )
    );
    assert_eq!(
        l.resolve(EVAL_NAME, "https://example.com/x.mjs"),
        Err(
            "Only file: URLs and paths are supported; cannot import 'https://example.com/x.mjs' from [eval] [ERR_UNSUPPORTED_ESM_URL_SCHEME]"
                .to_string()
        )
    );
}

/// The `file:` URL of a canonical path, with spaces and `%` escaped.
fn url_of(p: &Path) -> String {
    let s = name(p)
        .replace('\\', "/")
        .replace('%', "%25")
        .replace(' ', "%20");
    // A Windows verbatim path (`//?/C:/..`) has no URL form; tests use the plain drive path.
    let s = s.strip_prefix("//?/").unwrap_or(&s).to_string();
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

#[test]
fn r3_a_file_url_is_its_path() {
    let d = Dir::new("r3");
    let main = d.file("main.mjs", "");
    let spaced = d.file("a b%c.mjs", "");
    let mut l = Loader::new(d.path().to_path_buf());
    let url = url_of(&spaced);
    assert!(url.contains("a%20b%25c.mjs"), "{url}");
    assert_eq!(l.resolve(&name(&main), &url), Ok(name(&spaced)));
    // The host `localhost`, a query and a fragment.
    if cfg!(unix) {
        let local = url.replacen("file://", "file://localhost", 1);
        assert_eq!(l.resolve(&name(&main), &local), Ok(name(&spaced)));
        assert_eq!(
            l.resolve(&name(&main), &format!("{url}?v=1#top")),
            Ok(name(&spaced))
        );
    }
    let mut err = |s: &str| l.resolve(EVAL_NAME, s).expect_err("a bad file URL");
    assert_eq!(
        err("file://host/x.mjs"),
        "File URL path must have no host other than localhost: file://host/x.mjs [ERR_INVALID_FILE_URL_PATH]"
    );
    assert_eq!(
        err("file:x.mjs"),
        "File URL path must be absolute: file:x.mjs [ERR_INVALID_FILE_URL_PATH]"
    );
    assert_eq!(
        err("file:///a%2Fb.mjs"),
        "File URL path has a bad escape: file:///a%2Fb.mjs [ERR_INVALID_FILE_URL_PATH]"
    );
    assert_eq!(
        err("file:///a%zz.mjs"),
        "File URL path has a bad escape: file:///a%zz.mjs [ERR_INVALID_FILE_URL_PATH]"
    );
}

#[test]
fn r1_builtin_ids_are_known_and_not_built_yet() {
    let d = Dir::new("r1");
    let mut l = Loader::new(d.path().to_path_buf());
    assert_eq!(l.resolve(EVAL_NAME, "node:fs"), Ok("node:fs".to_string()));
    assert_eq!(l.resolve(EVAL_NAME, "fs"), Ok("node:fs".to_string()));
    assert_eq!(
        l.resolve(EVAL_NAME, "node:fs/promises"),
        Ok("node:fs/promises".to_string())
    );
    assert_eq!(
        l.resolve(EVAL_NAME, "node:test"),
        Ok("node:test".to_string())
    );
    // `test` needs the prefix: bare, it is a package name.
    assert!(
        l.resolve(EVAL_NAME, "test")
            .is_err_and(|e| e.starts_with("Cannot find package 'test'"))
    );
    assert_eq!(
        l.resolve(EVAL_NAME, "node:nope"),
        Err("No such built-in module: node:nope [ERR_UNKNOWN_BUILTIN_MODULE]".to_string())
    );
    let hooks = Hooks::new(Rc::new(RefCell::new(l)));
    assert_eq!(
        hooks.load("node:fs"),
        Err(CompileFailure::Unsupported(
            "the built-in module node:fs (ep9_rt has node:* modules from stage 3)".to_string()
        ))
    );
    assert_eq!(
        hooks.text("node:fs", "text"),
        Err(
            "the built-in module node:fs has no source text [ERR_UNKNOWN_FILE_EXTENSION]"
                .to_string()
        )
    );
}

#[test]
fn r4_the_format_comes_from_the_extension() {
    for (file, import, entry) in [
        ("a.mjs", Format::Esm, Format::Esm),
        ("a.js", Format::Esm, Format::Script),
        ("a.cjs", Format::Cjs, Format::Script),
        ("a.json", Format::Json, Format::Script),
        ("a", Format::Esm, Format::Script),
    ] {
        assert_eq!(Format::of_import(Path::new(file)), import, "{file}");
        assert_eq!(Format::of_entry(Path::new(file)), entry, "{file}");
    }
    let d = Dir::new("r4");
    d.file("c.cjs", "module.exports = 1;");
    d.file("d.json", "{}");
    let m = d.file("m.mjs", "export const x = 1;");
    let hooks = Hooks::new(Rc::new(RefCell::new(Loader::new(d.path().to_path_buf()))));
    let cjs = hooks.resolve(EVAL_NAME, "./c.cjs").expect("c.cjs");
    assert!(
        matches!(hooks.load(&cjs), Err(CompileFailure::Unsupported(msg)) if msg.contains("CommonJS")),
        "a .cjs file is not loaded before stage 2"
    );
    let json = hooks.resolve(EVAL_NAME, "./d.json").expect("d.json");
    assert!(
        matches!(hooks.load(&json), Err(CompileFailure::Syntax(msg)) if msg.ends_with("[ERR_IMPORT_ATTRIBUTE_MISSING]")),
        "a plain import of JSON needs the attribute"
    );
    assert_eq!(hooks.text(&json, "json"), Ok("{}".to_string()));
    let esm = hooks.resolve(EVAL_NAME, "./m.mjs").expect("m.mjs");
    assert_eq!(esm, name(&m));
    assert!(hooks.load(&esm).is_ok());
}

#[test]
fn the_text_hook_drops_one_bom() {
    let d = Dir::new("bom");
    std::fs::write(d.path().join("two.txt"), b"\xef\xbb\xbf\xef\xbb\xbfx").expect("file");
    std::fs::write(d.path().join("bad.txt"), b"\xff").expect("file");
    let hooks = Hooks::new(Rc::new(RefCell::new(Loader::new(d.path().to_path_buf()))));
    let two = hooks.resolve(EVAL_NAME, "./two.txt").expect("two.txt");
    assert_eq!(hooks.text(&two, "text"), Ok("\u{feff}x".to_string()));
    let bad = hooks.resolve(EVAL_NAME, "./bad.txt").expect("bad.txt");
    assert_eq!(
        hooks.text(&bad, "text"),
        Err(format!("{bad}: the file is not valid UTF-8"))
    );
}

#[test]
fn the_boot_script_imports_the_entry_unit_once() {
    let d = Dir::new("boot");
    let main = d.file("main.mjs", "export {};");
    let unit = ep9_frontend::compile(
        "export const a = 1;",
        SourceOpts::module(),
        CompileOptions::default(),
    )
    .expect("compiles");
    let wrap = ep9_frontend::compile(
        &wrap_source(),
        SourceOpts::module(),
        CompileOptions::default(),
    )
    .expect("the wrapper compiles");
    let mut l = Loader::new(d.path().to_path_buf());
    l.set_entry(&name(&main), Some(main.clone()), unit.clone(), wrap.clone());
    let hooks = Hooks::new(Rc::new(RefCell::new(l)));
    // Codex r1 F3: boot -> the wrapper (no export) -> the entry, so the import() promise
    // resolves with the wrapper's empty namespace.
    assert_eq!(
        hooks.resolve(BOOT_NAME, WRAP_NAME),
        Ok(WRAP_NAME.to_string())
    );
    assert_eq!(hooks.load(WRAP_NAME), Ok(wrap.clone()));
    assert_eq!(hooks.resolve(WRAP_NAME, ENTRY_TOKEN), Ok(name(&main)));
    assert_eq!(hooks.load(&name(&main)), Ok(unit));
    // A second load of the name reads the file (the VM loads a name once per realm).
    assert!(hooks.load(&name(&main)).is_ok());
    // The boot name resolves nothing else.
    assert!(hooks.resolve(BOOT_NAME, "./other.mjs").is_err());
    // `[eval]` as a module entry.
    let unit = ep9_frontend::compile("1;", SourceOpts::module(), CompileOptions::default())
        .expect("compiles");
    let mut l = Loader::new(d.path().to_path_buf());
    l.set_entry(EVAL_NAME, None, unit.clone(), wrap);
    let hooks = Hooks::new(Rc::new(RefCell::new(l)));
    assert_eq!(
        hooks.resolve(BOOT_NAME, WRAP_NAME),
        Ok(WRAP_NAME.to_string())
    );
    assert_eq!(
        hooks.resolve(WRAP_NAME, ENTRY_TOKEN),
        Ok(EVAL_NAME.to_string())
    );
    assert_eq!(hooks.load(EVAL_NAME), Ok(unit));
    // The entry's own imports resolve from the cwd.
    assert_eq!(hooks.resolve(EVAL_NAME, "./main.mjs"), Ok(name(&main)));
}

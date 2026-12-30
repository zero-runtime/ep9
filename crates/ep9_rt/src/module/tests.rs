//! T1.4 and T2.x: the resolver rules R1-R11 (stage 1 and stage 2) and their error texts and
//! codes, on files in a temp dir; the CommonJS wrapper text.

use std::path::{Path, PathBuf};

use super::resolve::{NodeResolver, Resolved, file_url, plain_text};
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

    /// Writes `rel` (with its parent dirs); gives its canonical path (the resolver's form: no
    /// `\\?\` prefix on Windows).
    fn file(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().expect("a parent")).expect("dirs");
        std::fs::write(&p, text).expect("a test file");
        plain(std::fs::canonicalize(&p).expect("canonical"))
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

impl Loader {
    /// [`Loader::resolve`] with the text of the error.
    fn resolved(&mut self, referrer: &str, specifier: &str) -> Result<String, String> {
        self.resolve(referrer, specifier).map_err(|e| e.text())
    }
}

#[test]
fn r2_relative_and_absolute_paths_name_the_real_file() {
    let d = Dir::new("r2");
    let main = d.file("app/main.mjs", "");
    let a = d.file("app/a.mjs", "");
    let b = d.file("lib/b.js", "");
    let mut l = Loader::new(d.path().to_path_buf(), false);
    assert_eq!(l.resolved(&name(&main), "./a.mjs"), Ok(name(&a)));
    assert_eq!(l.resolved(&name(&main), "../lib/b.js"), Ok(name(&b)));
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
        assert_eq!(l.resolved(&name(&main), &name(&b)), Ok(name(&b)));
    }
    // Two specifiers of one file give one name.
    assert_eq!(l.resolved(&name(&a), "./../app/./a.mjs"), Ok(name(&a)));
}

/// Codex r1 F4: the VM calls resolve on every `import()`, also of a cached module. A repeated
/// resolve keeps one edge; a new specifier still adds one.
#[test]
fn t14_repeated_resolve_keeps_one_edge() {
    let d = Dir::new("t14-edges");
    let main = d.file("main.mjs", "");
    let a = d.file("a.mjs", "");
    let b = d.file("b.js", "");
    let mut l = Loader::new(d.path().to_path_buf(), false);
    for _ in 0..3 {
        assert_eq!(l.resolved(&name(&main), "./a.mjs"), Ok(name(&a)));
    }
    let id = l.graph.id_of(&name(&main)).expect("main is a node");
    assert_eq!(l.graph.node(id).expect("node").edges.len(), 1);
    assert_eq!(l.resolved(&name(&main), "./b.js"), Ok(name(&b)));
    assert_eq!(l.graph.node(id).expect("node").edges.len(), 2);
}

#[test]
fn r2_import_takes_the_exact_file() {
    let d = Dir::new("r2-exact");
    let main = d.file("main.mjs", "");
    d.file("a.mjs", "");
    d.file("dir/index.mjs", "");
    let mut l = Loader::new(d.path().to_path_buf(), false);
    // No extension search.
    let e = l.resolved(&name(&main), "./a").expect_err("no file a");
    assert!(
        e.starts_with("Cannot find module '") && e.ends_with("[ERR_MODULE_NOT_FOUND]"),
        "{e}"
    );
    assert!(e.contains(&format!("imported from {}", name(&main))), "{e}");
    // No directory index.
    let e = l.resolved(&name(&main), "./dir").expect_err("a directory");
    assert!(
        e.starts_with("Directory import '") && e.ends_with("[ERR_UNSUPPORTED_DIR_IMPORT]"),
        "{e}"
    );
    // Codex rt-s2 F4: a package.json `main` that names a file does not make a directory a
    // file (node: ERR_UNSUPPORTED_DIR_IMPORT); require still takes the main.
    d.file("withmain/package.json", r#"{ "main": "lib.js" }"#);
    let lib = d.file("withmain/lib.js", "");
    for spec in ["./withmain", "./withmain/"] {
        let e = l.resolved(&name(&main), spec).expect_err("a directory");
        assert!(e.ends_with("[ERR_UNSUPPORTED_DIR_IMPORT]"), "{spec}: {e}");
    }
    let from = l.eval_node();
    let id = l
        .require(from, "./withmain")
        .expect("require takes the main");
    assert_eq!(l.module(id).map(|m| m.0), Some(name(&lib)));
}

#[test]
fn r2_eval_code_and_scripts_resolve_from_their_directory() {
    let d = Dir::new("r2-base");
    let a = d.file("a.mjs", "");
    let sub = d.file("sub/b.mjs", "");
    let mut l = Loader::new(d.path().to_path_buf(), false);
    // `[eval]`: the cwd of the runtime.
    assert_eq!(l.resolved(EVAL_NAME, "./a.mjs"), Ok(name(&a)));
    // A script named by a path relative to the cwd: its own directory.
    assert_eq!(l.resolved("sub/main.js", "./b.mjs"), Ok(name(&sub)));
    let id = l.graph.id_of("sub/main.js").expect("the script is a node");
    assert_eq!(l.graph.node(id).map(|n| n.format), Some(Format::Script));
}

#[test]
fn r5_a_missing_package_and_a_url_scheme() {
    let d = Dir::new("r5-missing");
    let mut l = Loader::new(d.path().to_path_buf(), false);
    let eval = name(&d.path().join(EVAL_NAME));
    assert_eq!(
        l.resolved(EVAL_NAME, "lodash/fp"),
        Err(format!(
            "Cannot find package 'lodash' imported from {eval} [ERR_MODULE_NOT_FOUND]"
        ))
    );
    assert_eq!(
        l.resolved(EVAL_NAME, "@scope/pkg/sub"),
        Err(format!(
            "Cannot find package '@scope/pkg' imported from {eval} [ERR_MODULE_NOT_FOUND]"
        ))
    );
    assert_eq!(
        l.resolved(EVAL_NAME, "https://example.com/x.mjs"),
        Err(
            "Only URLs with a scheme in: file and data are supported by the default ESM loader. \
             Received protocol 'https:' [ERR_UNSUPPORTED_ESM_URL_SCHEME]"
                .to_string()
        )
    );
    // require: node's MODULE_NOT_FOUND text with the require stack.
    let from = l.eval_node();
    let e = l.require(from, "lodash").expect_err("no package");
    assert_eq!(e.code, "MODULE_NOT_FOUND");
    assert_eq!(
        e.message,
        format!("Cannot find module 'lodash'\nRequire stack:\n- {eval}")
    );
    assert_eq!(e.props, [("requireStack", Prop::List(vec![eval]))]);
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
    let mut l = Loader::new(d.path().to_path_buf(), false);
    let url = url_of(&spaced);
    assert!(url.contains("a%20b%25c.mjs"), "{url}");
    assert_eq!(l.resolved(&name(&main), &url), Ok(name(&spaced)));
    // The host `localhost`; with a query or a fragment it is another module, named by its URL.
    if cfg!(unix) {
        let local = url.replacen("file://", "file://localhost", 1);
        assert_eq!(l.resolved(&name(&main), &local), Ok(name(&spaced)));
        assert_eq!(
            l.resolved(&name(&main), &format!("{url}?v=1#top")),
            Ok(format!("{url}?v=1#top"))
        );
    }
    let mut err = |s: &str| l.resolve(EVAL_NAME, s).expect_err("a bad file URL").code;
    if cfg!(unix) {
        assert_eq!(err("file://host/x.mjs"), "ERR_INVALID_FILE_URL_HOST");
    }
    // The URL is absolute: `/x.mjs`, which has no drive on Windows.
    let want = match cfg!(windows) {
        true => "ERR_INVALID_FILE_URL_PATH",
        false => "ERR_MODULE_NOT_FOUND",
    };
    assert_eq!(err("file:x.mjs"), want);
    assert_eq!(err("file:///a%2Fb.mjs"), "ERR_INVALID_MODULE_SPECIFIER");
    assert_eq!(err("file:///a%zz.mjs"), "ERR_INVALID_FILE_URL_PATH");
}

#[test]
fn r1_builtin_ids_are_known_and_some_are_built() {
    let d = Dir::new("r1");
    let mut l = Loader::new(d.path().to_path_buf(), false);
    assert_eq!(l.resolved(EVAL_NAME, "node:fs"), Ok("node:fs".to_string()));
    assert_eq!(l.resolved(EVAL_NAME, "fs"), Ok("node:fs".to_string()));
    assert_eq!(
        l.resolved(EVAL_NAME, "node:fs/promises"),
        Ok("node:fs/promises".to_string())
    );
    assert_eq!(
        l.resolved(EVAL_NAME, "node:test"),
        Ok("node:test".to_string())
    );
    // `test` needs the prefix: bare, it is a package name.
    assert!(
        l.resolved(EVAL_NAME, "test")
            .is_err_and(|e| e.starts_with("Cannot find package 'test'"))
    );
    assert_eq!(
        l.resolved(EVAL_NAME, "node:nope"),
        Err("No such built-in module: node:nope [ERR_UNKNOWN_BUILTIN_MODULE]".to_string())
    );
    assert_eq!(l.resolved(EVAL_NAME, "dgram"), Ok("node:dgram".to_string()));
    let hooks = Hooks::new(Rc::new(RefCell::new(l)));
    // Stage 3: node:fs has a body (its facade module compiles); node:dgram has none yet.
    assert!(hooks.load("node:fs").is_ok());
    assert_eq!(
        hooks.load("node:dgram"),
        Err(CompileFailure::Internal(
            "the built-in module node:dgram (ep9_rt has no body for it yet) \
             [ERR_UNKNOWN_BUILTIN_MODULE]"
                .to_string()
        ))
    );
    assert_eq!(
        hooks.text("node:fs", "text"),
        Err(
            "Module \"node:fs\" is not of type \"text\" [ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE]"
                .to_string()
        )
    );
}

/// The format of the node that `specifier` names in `[eval]` (kind import).
fn format_of(l: &mut Loader, specifier: &str) -> Format {
    let name = l.resolved(EVAL_NAME, specifier).expect("resolves");
    let id = l.graph.id_of(&name).expect("a node");
    l.graph.node(id).expect("node").format
}

#[test]
fn r4_the_format_comes_from_the_extension_then_the_package_type() {
    let d = Dir::new("r4");
    d.file("a.mjs", "");
    d.file("a.cjs", "");
    d.file("a.js", "");
    d.file("a.json", "{}");
    d.file("a.txt", "");
    d.file("m/package.json", r#"{ "type": "module" }"#);
    d.file("m/a.js", "");
    d.file("m/a.cjs", "");
    d.file("m/deep/b.js", "");
    d.file("c/package.json", r#"{ "type": "commonjs" }"#);
    d.file("c/a.js", "");
    d.file("c/a.mjs", "");
    d.file("n/package.json", "{}");
    d.file("n/a.js", "");
    d.file("noext", "");
    let mut l = Loader::new(d.path().to_path_buf(), false);
    for (spec, want) in [
        ("./a.mjs", Format::Esm),
        ("./a.cjs", Format::Cjs),
        // No package.json, a package.json with no type, no extension: node's syntax detection
        // (stage 3) decides when the file is read.
        ("./a.js", Format::Detect),
        ("./n/a.js", Format::Detect),
        ("./noext", Format::Detect),
        ("./a.json", Format::Json),
        ("./a.txt", Format::Other),
        ("./m/a.js", Format::Esm),
        ("./m/a.cjs", Format::Cjs),
        // The nearest package.json is the scope.
        ("./m/deep/b.js", Format::Esm),
        ("./c/a.js", Format::Cjs),
        ("./c/a.mjs", Format::Esm),
    ] {
        assert_eq!(format_of(&mut l, spec), want, "{spec}");
    }
    // The entry rule is the same.
    for (rel, want) in [
        ("a.js", Format::Detect),
        ("a.mjs", Format::Esm),
        ("m/a.js", Format::Esm),
        ("m/deep/b.js", Format::Esm),
        ("c/a.js", Format::Cjs),
        ("a.json", Format::Json),
        ("a.txt", Format::Cjs),
    ] {
        let p = std::fs::canonicalize(d.path().join(rel)).expect("canonical");
        assert_eq!(l.entry_format(&p), Ok(want), "{rel}");
    }
}

#[test]
fn r4_loads_by_format() {
    let d = Dir::new("r4-load");
    d.file("c.cjs", "module.exports = 1;");
    d.file("d.json", "{}");
    let m = d.file("m.mjs", "export const x = 1;");
    let hooks = Hooks::new(Rc::new(RefCell::new(Loader::new(
        d.path().to_path_buf(),
        false,
    ))));
    // A CommonJS module under import: the module of `facade.rs`.
    let cjs = hooks.resolve(EVAL_NAME, "./c.cjs").expect("c.cjs");
    assert!(
        hooks.load(&cjs).is_ok(),
        "the facade of a .cjs file compiles"
    );
    let json = hooks.resolve(EVAL_NAME, "./d.json").expect("d.json");
    assert!(
        matches!(hooks.load(&json), Err(CompileFailure::Internal(msg)) if msg.ends_with("[ERR_IMPORT_ATTRIBUTE_MISSING]")),
        "a plain import of JSON needs the attribute"
    );
    assert_eq!(hooks.text(&json, "json"), Ok("{}".to_string()));
    let esm = hooks.resolve(EVAL_NAME, "./m.mjs").expect("m.mjs");
    assert_eq!(esm, name(&m));
    assert!(hooks.load(&esm).is_ok());
}

/// A module that takes only the default export of a built-in module gets a module that has only this one:
/// the other names of `node:process` would make every stream.
#[test]
fn a_default_import_of_a_builtin_asks_for_nothing_else() {
    let d = Dir::new("default-only");
    let hooks = Hooks::new(Rc::new(RefCell::new(Loader::new(
        d.path().to_path_buf(),
        false,
    ))));
    for (at, (text, want)) in (0..).zip([
        ("import p from 'process'; p;", "node:process?default"),
        (
            "import { default as p } from 'process';",
            "node:process?default",
        ),
        ("import p, { argv } from 'process';", "node:process"),
        (
            "import p from 'process'; import { argv } from 'process';",
            "node:process",
        ),
        ("import p, * as all from 'process';", "node:process"),
        ("import * as all from 'process';", "node:process"),
        (
            "import p from 'process'; export * from 'process';",
            "node:process",
        ),
        (
            "import p from 'process'; export { argv } from 'process';",
            "node:process",
        ),
        ("import 'process';", "node:process"),
        (
            "import p from 'node:process'; import { argv } from 'process';",
            "node:process",
        ),
    ]) {
        let file = name(&d.file(&format!("m{at}.mjs"), text));
        assert!(hooks.load(&file).is_ok(), "{text}");
        assert_eq!(
            hooks.resolve(&file, "process").as_deref(),
            Ok(want),
            "{text}"
        );
        assert!(hooks.load(want).is_ok(), "{want}");
        // An import() of the same module comes after its static imports: it gets all names.
        let later = hooks.resolve(&file, "process");
        assert_eq!(later.as_deref(), Ok("node:process"), "{text}");
    }
}

/// A package tree for the R5-R11 tests (node's rules, G; the e2e group `packages` checks the
/// same rules against node).
fn package_tree(d: &Dir) {
    // R9: main, then index.js.
    d.file(
        "node_modules/plain/package.json",
        r#"{ "main": "lib/main.js" }"#,
    );
    d.file("node_modules/plain/lib/main.js", "");
    d.file(
        "node_modules/noindex/package.json",
        r#"{ "name": "noindex" }"#,
    );
    d.file("node_modules/noindex/index.js", "");
    // R5: a scoped name and a subpath with no exports.
    d.file("node_modules/@s/p/package.json", r#"{ "main": "./m.js" }"#);
    d.file("node_modules/@s/p/m.js", "");
    d.file("node_modules/@s/p/extra.js", "");
    // R6: exports with conditions, a subpath map and a pattern.
    d.file(
        "node_modules/exp/package.json",
        r#"{ "name": "exp", "exports": {
            ".": { "import": "./esm.mjs", "require": "./cjs.cjs" },
            "./sub": "./lib/sub.js",
            "./feat/*": "./features/*.js",
            "./hidden/*": null
        } }"#,
    );
    d.file("node_modules/exp/esm.mjs", "");
    d.file("node_modules/exp/cjs.cjs", "");
    d.file("node_modules/exp/lib/sub.js", "");
    d.file("node_modules/exp/features/x.js", "");
    d.file("node_modules/exp/hidden/y.js", "");
    d.file("node_modules/exp/private.js", "");
    // R7 and R8: imports of the package, and the package by its own name.
    d.file(
        "node_modules/imp/package.json",
        r##"{ "name": "imp", "exports": "./main.js", "imports": { "#dep": "./internal/dep.js" } }"##,
    );
    d.file("node_modules/imp/main.js", "");
    d.file("node_modules/imp/internal/dep.js", "");
    // R5: the lookup walks up from the referrer's directory; a nested copy wins.
    d.file("node_modules/plain/node_modules/noindex/package.json", "{}");
    d.file("node_modules/plain/node_modules/noindex/index.js", "");
    // R10: the require search.
    d.file("app/x.js", "");
    d.file("app/data.json", "{}");
    d.file("app/dir/index.js", "");
    d.file("app/withmain/package.json", r#"{ "main": "start.js" }"#);
    d.file("app/withmain/start.js", "");
}

/// The canonical name of `rel` under `d` (the resolver's form).
fn at(d: &Dir, rel: &str) -> String {
    name(&plain(
        std::fs::canonicalize(d.path().join(rel)).expect("canonical"),
    ))
}

#[test]
fn r5_r9_packages_under_import() {
    let d = Dir::new("r5-import");
    package_tree(&d);
    let mut l = Loader::new(d.path().to_path_buf(), false);
    for (spec, rel) in [
        ("plain", "node_modules/plain/lib/main.js"),
        ("noindex", "node_modules/noindex/index.js"),
        ("@s/p", "node_modules/@s/p/m.js"),
        ("@s/p/extra.js", "node_modules/@s/p/extra.js"),
        ("exp", "node_modules/exp/esm.mjs"),
        ("exp/sub", "node_modules/exp/lib/sub.js"),
        ("exp/feat/x", "node_modules/exp/features/x.js"),
        ("imp", "node_modules/imp/main.js"),
    ] {
        assert_eq!(l.resolved(EVAL_NAME, spec), Ok(at(&d, rel)), "{spec}");
    }
    // R7 and R8 from a module of the package.
    let main = at(&d, "node_modules/imp/main.js");
    assert_eq!(
        l.resolved(&main, "#dep"),
        Ok(at(&d, "node_modules/imp/internal/dep.js"))
    );
    assert_eq!(l.resolved(&main, "imp"), Ok(main.clone()));
    // R5: from inside `plain`, its own nested `noindex`.
    let inner = at(&d, "node_modules/plain/lib/main.js");
    assert_eq!(
        l.resolved(&inner, "noindex"),
        Ok(at(&d, "node_modules/plain/node_modules/noindex/index.js"))
    );
    // R6: a subpath that exports does not name, and a null target.
    for spec in ["exp/private.js", "exp/hidden/y"] {
        let e = l.resolved(EVAL_NAME, spec).expect_err(spec);
        assert!(
            e.starts_with("Package subpath './") && e.ends_with("[ERR_PACKAGE_PATH_NOT_EXPORTED]"),
            "{spec}: {e}"
        );
        let eval = name(&d.path().join(EVAL_NAME));
        assert!(e.contains(&format!("imported from {eval}")), "{e}");
    }
    // R7: a # name that imports does not define.
    let e = l.resolved(&main, "#nope").expect_err("#nope");
    assert!(e.ends_with("[ERR_PACKAGE_IMPORT_NOT_DEFINED]"), "{e}");
}

#[test]
fn r5_r10_packages_and_files_under_require() {
    let d = Dir::new("r5-require");
    package_tree(&d);
    let mut l = Loader::new(d.path().to_path_buf(), false);
    let from = l.eval_node();
    let req = |l: &mut Loader, spec: &str| {
        l.require(from, spec)
            .map(|id| l.module(id).expect("a node").0)
    };
    for (spec, rel) in [
        ("plain", "node_modules/plain/lib/main.js"),
        ("exp", "node_modules/exp/cjs.cjs"),
        ("exp/sub", "node_modules/exp/lib/sub.js"),
        ("imp", "node_modules/imp/main.js"),
        // R10: the extension search and the directory rules.
        ("./app/x", "app/x.js"),
        ("./app/x.js", "app/x.js"),
        ("./app/data", "app/data.json"),
        ("./app/dir", "app/dir/index.js"),
        ("./app/withmain", "app/withmain/start.js"),
    ] {
        assert_eq!(req(&mut l, spec), Ok(at(&d, rel)), "{spec}");
    }
    let id = l.require(from, "./app/data").expect("data.json");
    assert_eq!(l.module(id).map(|m| m.2), Some(Format::Json));
    let e = req(&mut l, "exp/private.js").expect_err("not exported");
    assert_eq!(e.code, "ERR_PACKAGE_PATH_NOT_EXPORTED");
    assert!(!e.message.contains("imported from"), "{}", e.message);
    let e = req(&mut l, "./app/nope").expect_err("no file");
    assert_eq!(e.code, "MODULE_NOT_FOUND");
    // A built-in id: its own node.
    let id = l.require(from, "fs").expect("a built-in");
    assert_eq!(
        l.module(id),
        Some(("node:fs".to_string(), None, Format::Builtin))
    );
    let e = l.require(from, "node:nope").expect_err("unknown");
    assert_eq!(e.code, "ERR_UNKNOWN_BUILTIN_MODULE");
    // The edges carry the kind.
    let node = l.graph.node(from).expect("[eval]");
    assert!(node.edges.iter().all(|e| e.kind == Kind::Require));
}

#[test]
fn r11_a_bad_package_json_is_an_invalid_config() {
    let d = Dir::new("r11-config");
    d.file("node_modules/bad/package.json", "{ not json");
    d.file("node_modules/bad/index.js", "");
    let mut l = Loader::new(d.path().to_path_buf(), false);
    let e = l
        .resolved(EVAL_NAME, "bad")
        .expect_err("a bad package.json");
    assert!(e.ends_with("[ERR_INVALID_PACKAGE_CONFIG]"), "{e}");
}

#[test]
fn the_commonjs_wrapper_keeps_the_lines() {
    let w = cjs::wrap("a;\nb;");
    assert_eq!(w, format!("{}a;\nb;\n}})", cjs::WRAP_HEAD));
    // One BOM goes; a hashbang becomes a line comment of the same length.
    assert_eq!(
        cjs::wrap("\u{feff}#!/usr/bin/env node\nx;"),
        format!("{}///usr/bin/env node\nx;\n}})", cjs::WRAP_HEAD)
    );
    // A line comment at the end stays closed.
    assert!(cjs::compile("", "x = 1; // end", None).is_ok());
    // A top-level return is legal.
    assert!(cjs::compile("", "return;", None).is_ok());
    let head = u32::try_from(cjs::WRAP_HEAD.len()).expect("small");
    assert_eq!(cjs::source_column(1, head + 5), 5);
    assert_eq!(cjs::source_column(2, 5), 5);
}

#[test]
fn the_text_hook_drops_one_bom() {
    let d = Dir::new("bom");
    std::fs::write(d.path().join("two.txt"), b"\xef\xbb\xbf\xef\xbb\xbfx").expect("file");
    std::fs::write(d.path().join("bad.txt"), b"a\xffb").expect("file");
    let hooks = Hooks::new(Rc::new(RefCell::new(Loader::new(
        d.path().to_path_buf(),
        false,
    ))));
    let two = hooks.resolve(EVAL_NAME, "./two.txt").expect("two.txt");
    assert_eq!(hooks.text(&two, "text"), Ok("\u{feff}x".to_string()));
    // Bytes that are no UTF-8, as in node.
    let bad = hooks.resolve(EVAL_NAME, "./bad.txt").expect("bad.txt");
    assert_eq!(hooks.text(&bad, "text"), Ok("a\u{fffd}b".to_string()));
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
    let wrap = ep9_frontend::compile_typescript(
        wrap_source(false),
        Goal::Module,
        TsFlags::DEFAULT,
        CompileOptions::default(),
    )
    .expect("the wrapper compiles");
    let mut l = Loader::new(d.path().to_path_buf(), false);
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
    for serve in [false, true] {
        let from = format!("\"{ENTRY_TOKEN}\"");
        assert_eq!(wrap_source(serve).matches(&from).count(), 1);
    }
    assert_eq!(hooks.load(&name(&main)), Ok(unit));
    // A second load of the name reads the file (the VM loads a name once per realm).
    assert!(hooks.load(&name(&main)).is_ok());
    // The boot name resolves nothing else.
    assert!(hooks.resolve(BOOT_NAME, "./other.mjs").is_err());
    // `[eval]` as a module entry.
    let unit = ep9_frontend::compile("1;", SourceOpts::module(), CompileOptions::default())
        .expect("compiles");
    let mut l = Loader::new(d.path().to_path_buf(), false);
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

/// Codex rt-s2 F6: a miss is not kept. node loads a file that was written after a require of it
/// failed; the shared file cache of `oxc_resolver` kept the miss before the fix.
#[test]
fn a_file_written_after_a_miss_is_found() {
    let d = Dir::new("miss-then-file");
    let mut l = Loader::new(d.path().to_path_buf(), false);
    let from = l.eval_node();
    let e = l.require(from, "./gen.js").expect_err("no file yet");
    assert_eq!(e.code, "MODULE_NOT_FOUND");
    let e = l.require(from, "./gen").expect_err("no file yet");
    assert_eq!(e.code, "MODULE_NOT_FOUND");
    assert!(l.resolved(EVAL_NAME, "./gen.js").is_err());
    let gen_js = d.file("gen.js", "module.exports = 'gen';");
    for spec in ["./gen.js", "./gen"] {
        let id = l.require(from, spec).expect("the file is there now");
        assert_eq!(l.module(id).map(|m| m.0), Some(name(&gen_js)), "{spec}");
    }
    assert_eq!(l.resolved(EVAL_NAME, "./gen.js"), Ok(name(&gen_js)));
    // A package that is installed after a miss.
    assert!(l.require(from, "late").is_err());
    let late = d.file("node_modules/late/index.js", "");
    let id = l.require(from, "late").expect("installed now");
    assert_eq!(l.module(id).map(|m| m.0), Some(name(&late)));
}

/// Codex rt-s2 F3: a symbolic link takes the format of the file it names (node reads the format
/// at the real path): a `.cjs` link to an `.mjs` file is an ES module, under import, require
/// and as the entry, and its name is the real path.
#[cfg(unix)]
#[test]
fn a_link_takes_the_format_of_its_target() {
    let d = Dir::new("link-format");
    let t = d.file("real/t.mjs", "export const k = 1;");
    d.file("m/package.json", r#"{ "type": "module" }"#);
    let m = d.file("m/x.js", "");
    std::os::unix::fs::symlink(&t, d.path().join("link.cjs")).expect("a file link");
    // A link with the `.js` extension in a CommonJS scope to a file in a module scope.
    std::os::unix::fs::symlink(&m, d.path().join("link.js")).expect("a file link");
    let mut l = Loader::new(d.path().to_path_buf(), false);
    for (spec, real) in [("./link.cjs", &t), ("./link.js", &m)] {
        assert_eq!(l.resolved(EVAL_NAME, spec), Ok(name(real)), "{spec}");
        assert_eq!(format_of(&mut l, spec), Format::Esm, "{spec}");
    }
    let from = l.eval_node();
    let id = l.require(from, "./link.cjs").expect("resolves");
    assert_eq!(l.module(id), Some((name(&t), Some(t.clone()), Format::Esm)));
    let entry = std::path::absolute(d.path().join("link.cjs")).expect("absolute");
    assert_eq!(l.entry_format(&entry), Ok(Format::Esm));
}

/// Codex rt-s2 F2: the plain form of a Windows verbatim path (the form of
/// `std::fs::canonicalize` there). The rule runs on every target here; on other targets
/// `plain` keeps every path.
#[test]
fn plain_drops_the_windows_verbatim_prefix() {
    for (input, want) in [
        (r"\\?\C:\a\m.js", Some(r"C:\a\m.js")),
        (r"\\?\d:\", Some(r"d:\")),
        (r"\\?\UNC\srv\share\a\m.js", Some(r"\\srv\share\a\m.js")),
        // No plain form: a volume GUID path, a device path, a path with no prefix.
        (r"\\?\Volume{0}\a.js", None),
        (r"\\.\pipe\x", None),
        (r"C:\a\m.js", None),
        (r"\\srv\share\m.js", None),
        ("/a/m.js", None),
    ] {
        assert_eq!(plain_text(input, true).as_deref(), want, "{input}");
        assert_eq!(plain_text(input, false), None, "{input}");
    }
    if !cfg!(windows) {
        let p = PathBuf::from(r"\\?\C:\a\m.js");
        assert_eq!(plain(p.clone()), p);
    }
}

/// The `file:` URL of a module name (the unsettled top-level await warning): node's
/// `url.pathToFileURL` on both platforms (M: node 26.14.0 on all 127 ASCII bytes; the escape
/// set is the RFC 1738 one of node 24). Both rules run on every target.
#[test]
fn a_module_name_has_the_file_url_of_node() {
    for (path, windows, want) in [
        ("/a/never.mjs", false, Some("file:///a/never.mjs")),
        (
            "/a b/x%#?\"<>`{}^|[]~!$&'()*+,;=@:\u{e9}\\\t.mjs",
            false,
            Some(
                "file:///a%20b/x%25%23%3F%22%3C%3E%60%7B%7D%5E%7C%5B%5D%7E!$&'()*+,;=@:%C3%A9%5C%09.mjs",
            ),
        ),
        (
            r"C:\a b\never.mjs",
            true,
            Some("file:///C:/a%20b/never.mjs"),
        ),
        ("C:/a/never.mjs", true, Some("file:///C:/a/never.mjs")),
        (r"\\?\C:\a\never.mjs", true, Some("file:///C:/a/never.mjs")),
        (
            r"\\SRV\Share\a b.mjs",
            true,
            Some("file://srv/Share/a%20b.mjs"),
        ),
        (
            r"\\?\UNC\srv\share\a.mjs",
            true,
            Some("file://srv/share/a.mjs"),
        ),
        // No URL: not an absolute path of the platform.
        ("[eval1]", false, None),
        ("[eval1]", true, None),
        (r"C:\a\never.mjs", false, None),
        ("/a/never.mjs", true, None),
        (r"\\?\Volume{0}\a.mjs", true, None),
        (r"\\.\pipe\x", true, None),
    ] {
        assert_eq!(file_url(path, windows).as_deref(), want, "{path} {windows}");
    }
}

/// Codex rt-s2 F2 on Windows: a name from `require.resolve` (a canonical path) resolves again,
/// and so does the verbatim form of it (`oxc_resolver` reads its `?` as a query).
#[cfg(windows)]
#[test]
fn a_canonical_windows_path_resolves_again() {
    let d = Dir::new("win-plain");
    let m = d.file("m.js", "");
    let verbatim = std::fs::canonicalize(&m).expect("canonical");
    assert!(name(&verbatim).starts_with(r"\\?\"), "{}", name(&verbatim));
    assert!(!name(&m).starts_with(r"\\?\"), "{}", name(&m));
    let mut l = Loader::new(d.path().to_path_buf(), false);
    let from = l.eval_node();
    for spec in [name(&m), name(&verbatim)] {
        let id = l.require(from, &spec).expect("resolves");
        assert_eq!(l.module(id).map(|x| x.0), Some(name(&m)), "{spec}");
    }
    // No package.json: a `.js` file is `Detect` (node's syntax detection, stage 3), the same
    // rule as on other targets (`r4_the_format_comes_from_the_extension_then_the_package_type`).
    let e = std::path::absolute(&m).expect("absolute");
    assert_eq!(l.entry_format(&e), Ok(Format::Detect));
}

#[test]
fn a_create_require_anchor_takes_the_format_of_an_import() {
    // `module.createRequire(file)` makes a `Script` node for `file`; a later `import` of the
    // same file gives it the resolved format, so the syntax detection still runs (Codex rt-s3
    // F7: it stayed `Script` and was loaded as CommonJS).
    let d = Dir::new("anchor");
    let main = d.file("main.mjs", "");
    let dep = d.file("dep.js", "export const x = 1;\n");
    let mut l = Loader::new(d.path().to_path_buf(), false);
    let anchor = l.file_node(&dep);
    assert_eq!(l.graph.node(anchor).map(|n| n.format), Some(Format::Script));
    assert_eq!(l.resolved(&name(&main), "./dep.js"), Ok(name(&dep)));
    assert_eq!(l.graph.id_of(&name(&dep)), Some(anchor));
    assert_eq!(l.graph.node(anchor).map(|n| n.format), Some(Format::Detect));
    // A referrer script keeps its format: no import names it.
    let main_id = l.graph.id_of(&name(&main)).expect("main is a node");
    assert_eq!(
        l.graph.node(main_id).map(|n| n.format),
        Some(Format::Script)
    );
}

/// A resolver that found files before gives, for each specifier, what a new one finds by a search:
/// for plain names next door ([`NodeResolver::near`]), for each name that is more than that, and
/// after the files changed.
#[test]
fn a_file_next_door_is_the_one_that_a_search_finds() {
    let d = Dir::new("next-door");
    let main = d.file("app/main.mjs", "");
    for file in [
        "app/a.mjs",
        "app/b.js",
        "app/c.cjs",
        "app/d.json",
        "app/e",
        "app/f.ts",
        "app/g.wasm",
        "app/g.min.js",
        "app/index.js",
        "app/a b.mjs",
        "app/a%20b.mjs",
        "app/a.mjs.js",
        "app/\u{fc}.mjs",
        "app/sub/a.mjs",
        "app/sub/b.js",
        "app/sub/index.js",
        "lib/a.mjs",
        "lib/b.js",
        "lib/deep/er/a.mjs",
        "lib/deep/er/b.js",
        "a.mjs",
        "b.js",
    ] {
        d.file(file, "");
    }
    d.file("app/package.json", r#"{ "type": "module" }"#);
    d.file(
        "lib/package.json",
        r#"{ "type": "commonjs", "main": "a.mjs" }"#,
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink("a.mjs", d.path().join("app/link.mjs")).expect("a link");
        symlink("../lib", d.path().join("app/libs")).expect("a link");
        symlink("nothing.mjs", d.path().join("app/broken.mjs")).expect("a link");
    }
    let node = |path: &Path| ModuleNode {
        name: name(path),
        path: Some(path.to_path_buf()),
        format: Format::Esm,
        detected: false,
        edges: Vec::new(),
        places: Default::default(),
        loaded: false,
        known: Default::default(),
    };
    let specs = [
        "./a.mjs",
        "./b.js",
        "./c.cjs",
        "./d.json",
        "./e",
        "./f.ts",
        "./g.wasm",
        "./g.min.js",
        "./b",
        "./a",
        "./sub",
        "./sub/",
        "./sub/a.mjs",
        "./sub/b.js",
        "../a.mjs",
        "../b.js",
        "../lib/a.mjs",
        "../lib/b.js",
        "../lib",
        "../lib/deep/er/a.mjs",
        "../lib/deep/er/b.js",
        "../../a.mjs",
        "./../app/a.mjs",
        "./sub/../a.mjs",
        ".//a.mjs",
        "./a.mjs/",
        "./a.mjs?x=1",
        "./a.mjs#x",
        "./a b.mjs",
        "./a%20b.mjs",
        "./\u{fc}.mjs",
        "./A.mjs",
        "./SUB/a.mjs",
        "./a.mjs.",
        "./link.mjs",
        "./libs/a.mjs",
        "./libs/b.js",
        "./broken.mjs",
        "./no.mjs",
        ".",
        "..",
        "./",
        "../",
        "./...",
        "app/a.mjs",
        "a.mjs",
        "../app/../lib/b.js",
        "./a.mjs\0",
    ];
    let mut kept = NodeResolver::new(d.path().to_path_buf(), false);
    let short = std::cell::Cell::new(0);
    let same = |kept: &mut NodeResolver, spec: &str, kind: Kind, from: &ModuleNode| {
        let base = from
            .path
            .as_deref()
            .and_then(Path::parent)
            .expect("a folder");
        short.set(short.get() + usize::from(kept.near(base, spec, kind).is_some()));
        let want = NodeResolver::new(d.path().to_path_buf(), false).resolve(from, spec, kind);
        let got = kept.resolve(from, spec, kind);
        // Two equal paths can have two texts, and a program sees the text.
        let text = |r: &Result<Resolved, ResolveError>| r.as_ref().ok().map(|r| name(&r.path));
        assert_eq!(text(&got), text(&want), "{spec} {kind:?} from {base:?}");
        assert_eq!(got, want, "{spec} {kind:?} from {base:?}");
    };
    // `createRequire` takes a path in any form.
    let top = main.ancestors().nth(2).map(name).expect("2 folders");
    let other = |text: &str| node(&PathBuf::from(format!("{top}{text}")));
    let from = [
        node(&main),
        node(&plain(
            std::fs::canonicalize(d.path().join("lib/deep/er/b.js")).expect("canonical"),
        )),
    ];
    for _ in 0..3 {
        for spec in specs {
            for kind in [Kind::Import, Kind::Require] {
                same(&mut kept, spec, kind, &from[0]);
                same(&mut kept, spec, kind, &from[1]);
                for text in ["//app/main.mjs", "/./app//x", "/app/sub/", "/lib/../app/x"] {
                    same(&mut kept, spec, kind, &other(text));
                }
            }
        }
    }
    // A miss forgets the folders. With none, each file is found the short way from the second time on.
    let hits = [
        "./a.mjs",
        "./b.js",
        "./c.cjs",
        "./d.json",
        "./f.ts",
        "./g.min.js",
        "./sub/a.mjs",
        "./sub/b.js",
        "../lib/a.mjs",
        "../lib/b.js",
        "../lib/deep/er/a.mjs",
    ];
    for round in 0..3 {
        let before = short.get();
        for spec in hits {
            same(&mut kept, spec, Kind::Import, &from[0]);
            same(&mut kept, spec, Kind::Require, &from[0]);
        }
        assert!(round == 0 || short.get() == before + 2 * hits.len());
    }

    // Plain absolute paths hit `near` too (on Windows, for `require` only; `import` rejects drive paths).
    let abs_a = name(&plain(
        std::fs::canonicalize(d.path().join("app/a.mjs")).expect("canonical"),
    ));
    let abs_c = name(&plain(
        std::fs::canonicalize(d.path().join("app/c.cjs")).expect("canonical"),
    ));
    for round in 0..2 {
        let before = short.get();
        same(&mut kept, &abs_a, Kind::Require, &from[0]);
        same(&mut kept, &abs_c, Kind::Require, &from[0]);
        same(&mut kept, &abs_a, Kind::Import, &from[0]);
        if round > 0 {
            let expected = if cfg!(windows) { 2 } else { 3 };
            assert_eq!(short.get(), before + expected);
        }
    }
    let abs_bad = format!("{abs_a}/../c.cjs");
    let before = short.get();
    same(&mut kept, &abs_bad, Kind::Require, &from[0]);
    assert_eq!(short.get(), before);

    // The files change: a file goes, another one is a folder now, or a link. An `import` sees that at
    // once, a `require` can see it after the next miss, as with the search alone.
    let app = d.path().join("app");
    let mut again = |change: &dyn Fn()| {
        let specs = ["./a.mjs", "./sub/a.mjs", "./sub/b.js", "../lib/a.mjs"];
        for kind in [Kind::Import, Kind::Require, Kind::Require] {
            for spec in specs {
                same(&mut kept, spec, kind, &from[0]);
            }
        }
        change();
        for spec in specs {
            same(&mut kept, spec, Kind::Import, &from[0]);
        }
        same(&mut kept, "./no.mjs", Kind::Require, &from[0]);
        for spec in specs {
            same(&mut kept, spec, Kind::Require, &from[0]);
        }
    };
    again(&|| std::fs::remove_file(app.join("sub/a.mjs")).expect("removed"));
    again(&|| std::fs::create_dir(app.join("sub/a.mjs")).expect("a folder"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        again(&|| {
            std::fs::remove_file(app.join("sub/b.js")).expect("removed");
            symlink("../b.js", app.join("sub/b.js")).expect("a link");
        });
        again(&|| {
            std::fs::rename(app.join("sub"), app.join("old")).expect("moved");
            symlink("../lib", app.join("sub")).expect("a link");
        });
    }
}

/// Without the `napi` feature, requesting addons still resolves packages without the `"node-addons"`
/// export condition.
#[cfg(not(feature = "napi"))]
#[test]
fn non_napi_build_disables_node_addons_export_condition() {
    assert!(!crate::node::addon::enabled(true));
    let d = Dir::new("non-napi-exports");
    d.file(
        "node_modules/pkg/package.json",
        r#"{"name":"pkg","exports":{".":{"node-addons":"./native.node","default":"./fallback.js"}}}"#,
    );
    d.file("node_modules/pkg/native.node", "");
    let fallback = d.file("node_modules/pkg/fallback.js", "");
    let mut l = Loader::new(d.path().to_path_buf(), crate::node::addon::enabled(true));
    assert_eq!(l.resolved(EVAL_NAME, "pkg"), Ok(name(&fallback)));
    let from = l.eval_node();
    let id = l.require(from, "pkg").expect("require resolves fallback");
    assert_eq!(l.module(id).map(|m| m.0), Some(name(&fallback)));
}

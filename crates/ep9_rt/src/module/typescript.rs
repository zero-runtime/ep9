//! TypeScript files (H03): `.ts`, `.mts` and `.cts` run with no build step, as in node.
//!
//! ```text
//!  .mts ─► an ES module      .cts ─► CommonJS
//!  .ts  ─► the `type` of the nearest package.json, else node's syntax detection (detect.rs), on the
//!          text without its types: a file whose only imports are `import type` is CommonJS
//!  .tsx, and any of them under node_modules ─► an error (package.rs)
//! ```
//!
//! No extension is guessed (`import "./a"` does not find `a.ts`), as in node. The compile is that of
//! `ep9_frontend::compile_typescript`: enums, namespaces, parameter properties and `import x =` run
//! (node needs `--experimental-transform-types` for them), decorators are a SyntaxError.
//!
//! One thing is not as in node: class fields follow the tsconfig.json of the file (D20), as in the
//! output of tsc ([`Configs`]). node reads no tsconfig.json.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::path::Path;

use ep9_bytecode::{TsFlags, VerifiedUnit};
use ep9_frontend::{CodegenError, CompileError, CompileOptions, Goal};
use oxc_resolver::{CompilerOptions, ResolveOptions, Resolver, TsconfigDiscovery};

use super::cjs;
use crate::load::{self, Compile};

/// Is `name` the name of a TypeScript file?
pub(crate) fn is(name: &str) -> bool {
    let extension = Path::new(name).extension();
    extension.is_some_and(|e| e == "ts" || e == "mts" || e == "cts")
}

/// The TypeScript projects around the files (H03-Q1: the runtime reads them, the front end gets the
/// flags).
///
/// ```text
/// the project of a file = the nearest tsconfig.json whose files, include and exclude list it
///   none lists it, the file is the entry      ─► no project: the defaults
///   none lists it, another file imports it    ─► the nearest tsconfig.json
/// ```
///
/// The last line is because an import takes a file into the project of the file that imports it
/// (`"files": ["src/index.ts"]` lists one file of many). Nothing imports the entry.
///
/// Each resolver keeps the tsconfig.json files that it read. The resolver of the imports has no part in
/// this, so `paths` does not map a specifier, as in node.
#[derive(Default)]
pub(crate) struct Configs {
    /// Finds only a project that lists the file.
    listed: Option<Resolver>,
    /// Finds the nearest tsconfig.json, if none lists the file.
    nearest: Option<Resolver>,
    /// The entry and its flags: a program can `require` its entry again.
    entry: Option<(String, TsFlags)>,
}

impl Configs {
    /// The flags of the entry `name`. No project, or a tsconfig.json that is no JSON: the defaults.
    pub(crate) fn for_entry(&mut self, name: &str) -> TsFlags {
        let listed = find(&mut self.listed, TsconfigDiscovery::AutoStrict, name);
        let flags = listed.unwrap_or(TsFlags::DEFAULT);
        self.entry = Some((name.to_owned(), flags));
        flags
    }

    /// The flags of the file `name`, which another file imports.
    pub(crate) fn flags(&mut self, name: &str) -> TsFlags {
        match &self.entry {
            Some((entry, flags)) if entry == name => *flags,
            _ => find(&mut self.listed, TsconfigDiscovery::AutoStrict, name)
                .or_else(|| find(&mut self.nearest, TsconfigDiscovery::Auto, name))
                .unwrap_or(TsFlags::DEFAULT),
        }
    }
}

/// The flags of the tsconfig.json that `resolver`, made for `discovery`, finds for the file `name`,
/// with what that one extends.
fn find(
    resolver: &mut Option<Resolver>,
    discovery: TsconfigDiscovery,
    name: &str,
) -> Option<TsFlags> {
    let resolver = resolver.get_or_insert_with(|| {
        Resolver::new(ResolveOptions {
            tsconfig: Some(discovery),
            ..ResolveOptions::default()
        })
    });
    // The resolver reads the text after a `#` as a fragment. `\0#` is its form of a `#` in a path.
    let path = name.replace('#', "\0#");
    let config = resolver.find_tsconfig(path).ok()??;
    Some(flags_of(&config.compiler_options))
}

/// The three options of H03. `useDefineForClassFields` is by default true for a target from ES2022
/// on, and tsc 6 has such a target by default.
fn flags_of(options: &CompilerOptions) -> TsFlags {
    let set = |target: &String| {
        let old = [
            "es3", "es5", "es6", "es2015", "es2016", "es2017", "es2018", "es2019", "es2020",
            "es2021",
        ];
        old.iter().any(|old| target.eq_ignore_ascii_case(old))
    };
    let define = options.use_define_for_class_fields;
    TsFlags {
        use_define_for_class_fields: define.unwrap_or(!options.target.as_ref().is_some_and(set)),
        experimental_decorators: options.experimental_decorators.unwrap_or(false),
        emit_decorator_metadata: options.emit_decorator_metadata.unwrap_or(false),
    }
}

/// The unit of the ES module `source`.
pub(crate) fn compile_module(source: &str, flags: TsFlags) -> Result<VerifiedUnit, CodegenError> {
    load::count(Compile::File);
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let options = CompileOptions::default();
    ep9_frontend::compile_typescript(source, Goal::Module, flags, options)
}

/// The unit of the CommonJS module `source`: `cjs::compile` of a TypeScript text.
pub(crate) fn compile_commonjs(source: &str, flags: TsFlags) -> Result<VerifiedUnit, CodegenError> {
    load::count(Compile::File);
    ep9_frontend::compile_typescript_wrapper(&cjs::wrap(source), flags)
}

/// True if `source` compiles as a module (a CommonJS compile failed already).
pub(crate) fn module_ok(source: &str) -> bool {
    load::count(Compile::File);
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    ep9_frontend::check_typescript(source, Goal::Module).is_ok()
}

/// `detect::esm_syntax` of a TypeScript text.
#[cfg(test)]
pub(crate) fn esm_syntax(source: &str) -> bool {
    load::count(Compile::File);
    let commonjs = ep9_frontend::check_typescript(&cjs::wrap(source), Goal::Script);
    matches!(commonjs, Err(CompileError::Syntax(_))) && module_ok(source)
}

/// The unit of the entry `source`, which is CommonJS. With `detect`, `None`: it is an ES module by
/// node's syntax detection. The positions of an error are those of the wrapper text.
pub(crate) fn commonjs_entry(
    source: &str,
    flags: TsFlags,
    detect: bool,
) -> Result<Option<VerifiedUnit>, CodegenError> {
    match compile_commonjs(source, flags) {
        Err(e @ CodegenError::Compile(CompileError::Syntax(_)))
            if detect && (module_ok(source) || super::detect::is_module_syntax(&e)) =>
        {
            Ok(None)
        }
        compiled => compiled.map(Some),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extension_names_the_language() {
        for name in ["/a/b.ts", "b.mts", "C:\\x\\b.cts", "a.d.ts"] {
            assert!(is(name), "{name}");
        }
        for name in ["/a.ts/b", "b.js", "ts", ".ts", "b.tsx", "b.mjs"] {
            assert!(!is(name), "{name}");
        }
    }

    #[test]
    fn a_tsconfig_gives_the_flags() {
        let flags = |define: Option<bool>, target: Option<&str>| {
            let mut options = CompilerOptions::default();
            options.use_define_for_class_fields = define;
            options.target = target.map(str::to_string);
            flags_of(&options).use_define_for_class_fields
        };
        for (define, target, want) in [
            (None, None, true),
            (None, Some("ES2021"), false),
            (None, Some("es5"), false),
            (None, Some("es2022"), true),
            (None, Some("ESNext"), true),
            (Some(true), Some("es5"), true),
            (Some(false), Some("esnext"), false),
            (Some(false), None, false),
        ] {
            assert_eq!(flags(define, target), want, "{define:?} {target:?}");
        }
        assert_eq!(flags_of(&CompilerOptions::default()), TsFlags::DEFAULT);
    }

    /// Which tsconfig.json counts: the project that lists the file; for a file that none lists, no one if
    /// it is the entry, else the nearest.
    #[test]
    fn the_project_of_a_file() {
        let top = std::env::temp_dir().join(format!("ep9-projects-{}", std::process::id()));
        let file = |name: &str| top.join(name).to_string_lossy().into_owned();
        for (name, text) in [
            (
                "files/tsconfig.json",
                r#"{ "compilerOptions": { "target": "es2020" }, "files": ["index.ts"] }"#,
            ),
            (
                "exclude/tsconfig.json",
                r#"{ "compilerOptions": { "target": "es2020" }, "exclude": ["*.test.ts"] }"#,
            ),
            (
                "refs/tsconfig.json",
                r#"{ "files": [], "references": [{ "path": "./tsconfig.app.json" }, { "path": "./lib" }] }"#,
            ),
            (
                "refs/tsconfig.app.json",
                r#"{ "compilerOptions": { "target": "es2020" }, "include": ["src"] }"#,
            ),
            ("refs/lib/tsconfig.json", r#"{ "extends": "../old" }"#),
            (
                "refs/old.json",
                "{ // a comment\n \"compilerOptions\": { /* one */ \"target\": \"es5\", }, }",
            ),
            ("files/index.ts", ""),
            ("files/util.ts", ""),
            ("exclude/a.ts", ""),
            ("exclude/a.test.ts", ""),
            ("exclude/src/deep/a.ts", ""),
            ("exclude/a#b.ts", ""),
            ("exclude/c#/#.ts", ""),
            ("refs/src/deep/a.ts", ""),
            ("refs/lib/a.ts", ""),
            ("refs/a.ts", ""),
        ] {
            let path = file(name);
            let _ = std::fs::create_dir_all(Path::new(&path).parent().unwrap_or(&top));
            assert!(std::fs::write(&path, text).is_ok(), "{path}");
        }
        let define = |flags: TsFlags| flags.use_define_for_class_fields;
        for (name, entry, imported) in [
            ("files/index.ts", false, false),
            ("files/util.ts", true, false),
            ("exclude/a.ts", false, false),
            ("exclude/a.test.ts", true, false),
            ("exclude/src/deep/a.ts", false, false),
            ("exclude/a#b.ts", false, false),
            ("exclude/c#/#.ts", false, false),
            ("refs/src/deep/a.ts", false, false),
            ("refs/lib/a.ts", false, false),
            // The nearest one has no option.
            ("refs/a.ts", true, true),
        ] {
            let name = file(name);
            let mut configs = Configs::default();
            assert_eq!(define(configs.flags(&name)), imported, "{name}, imported");
            assert_eq!(define(configs.for_entry(&name)), entry, "{name}, the entry");
            // The entry that the program loads again.
            assert_eq!(define(configs.flags(&name)), entry, "{name}, again");
        }
        let _ = std::fs::remove_dir_all(&top);
    }

    #[test]
    fn detection_reads_the_text_without_types() {
        for esm in [
            "import fs from 'node:fs'; let a: number = 1;",
            "export type T = 1; export {};",
            "const a: number = await Promise.resolve(1);",
            "import { type T } from './x.ts';",
        ] {
            assert!(esm_syntax(esm), "{esm:?} is ES module syntax");
        }
        for cjs in [
            "import type { T } from './x.ts'; let a: T;",
            "export type T = 1;",
            "import fs = require('node:fs'); export = fs;",
            "enum E { A } console.log(E.A);",
            "let a: = 1;",
        ] {
            assert!(!esm_syntax(cjs), "{cjs:?} is CommonJS");
        }
    }
}

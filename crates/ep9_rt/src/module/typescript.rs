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
#[derive(Default)]
pub(crate) struct Configs {
    /// It keeps each tsconfig.json that it read. The resolver of the imports has no part in this, so
    /// `paths` does not map a specifier, as in node.
    resolver: Option<Resolver>,
}

impl Configs {
    /// The flags of the file `name`: those of the nearest tsconfig.json that has the file in its
    /// project, with what that one extends. No such file, or one that is no JSON: the defaults.
    pub(crate) fn flags(&mut self, name: &str) -> TsFlags {
        let resolver = self.resolver.get_or_insert_with(|| {
            Resolver::new(ResolveOptions {
                tsconfig: Some(TsconfigDiscovery::Auto),
                ..ResolveOptions::default()
            })
        });
        match resolver.find_tsconfig(name) {
            Ok(Some(config)) => flags_of(&config.compiler_options),
            Ok(None) | Err(_) => TsFlags::DEFAULT,
        }
    }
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
        Err(CodegenError::Compile(CompileError::Syntax(_))) if detect && module_ok(source) => {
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

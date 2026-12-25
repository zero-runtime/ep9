//! node's syntax detection for a file of [`Format::Detect`](super::Format::Detect) (rule R4,
//! stage 3; node 22.7 and later run it by default): a `.js` file with no `package.json` type,
//! or a file with no extension, is an ES module if its text does not compile as CommonJS and
//! compiles as a module. Else it is CommonJS (its CommonJS errors are the ones to report).
//!
//! ```text
//!  source ─► the CommonJS wrapper text compiles? ─► CommonJS
//!        └─ a SyntaxError ─► the module form compiles? ─► an ES module
//!                         └─ it is about `import` or `export` ─► an ES module (the SyntaxError of
//!                         │                                      the module form)
//!                         └─ else CommonJS (its SyntaxError)
//! ```
//!
//! So `import`, `export`, `import.meta`, a top-level `await` and a top-level `const require`
//! (a name of the wrapper) give an ES module, as in node. The check uses
//! `ep9_frontend::check_early_errors` (the parse and early errors, no code), in `ep9_rt`: the
//! `ep9` binary does not change (design S3 row named `ep9_frontend::detect`; this form needs no
//! file there).

use ep9_frontend::{CodegenError, CompileError, SourceOpts, Strictness};

use super::cjs;
use crate::load::{self, Compile};

/// True if `source` is ES module syntax by node's rule (the text above). `what`: how the checks
/// count (`load.rs`): the text of a file, or `-e` code.
pub(crate) fn esm_syntax(source: &str, what: Compile) -> bool {
    load::count(what);
    let as_cjs = ep9_frontend::check_early_errors(
        &cjs::wrap(source),
        SourceOpts::script(Strictness::Sloppy),
    );
    match as_cjs {
        Err(e @ CompileError::Syntax(_)) => {
            module_ok(source, what) || is_module_syntax(&CodegenError::Compile(e))
        }
        _ => false,
    }
}

/// Is `e`, the error of a compile as CommonJS, about `import`, `export` or `import.meta`? Then node takes
/// the file for an ES module, whatever else is wrong in it. The texts are those of the parser and of the
/// front end for TypeScript.
pub(crate) fn is_module_syntax(e: &CodegenError) -> bool {
    let CodegenError::Compile(CompileError::Syntax(errors)) = e else {
        return false;
    };
    let text = &*errors.first().message;
    text.ends_with("declaration can only be used at the top level of a module")
        || matches!(
            text,
            "Cannot use 'import.meta' outside a module"
                | "Cannot use import statement outside a module"
                | "Unexpected token 'export'"
        )
}

/// True if `source` compiles as a module (a CommonJS compile failed already).
pub(crate) fn module_ok(source: &str, what: Compile) -> bool {
    load::count(what);
    let s = source.strip_prefix('\u{feff}').unwrap_or(source);
    ep9_frontend::check_early_errors(s, SourceOpts::module()).is_ok()
}

#[cfg(test)]
mod tests {
    use ep9_bytecode::TsFlags;

    use super::super::typescript;
    use super::*;

    #[test]
    fn module_syntax_is_detected_as_node_does() {
        for esm in [
            "import fs from 'node:fs';",
            "export const a = 1;",
            "console.log(import.meta.url);",
            "const x = await Promise.resolve(1);",
            "const require = 1;",
            "#!/usr/bin/env node\nexport {};",
            "export const a = ;",
            "\u{feff}export default 1;",
            // node too: an ES module (its `require` is then a ReferenceError at run time).
            "const fs = require('fs');\nexport const a = 1;",
        ] {
            assert!(
                esm_syntax(esm, Compile::File),
                "{esm:?} is ES module syntax"
            );
        }
        for cjs in [
            "module.exports = 1;",
            "return 5;",
            "var await = 1;",
            "with (Math) { PI; }",
            "let let = 1;",
            "",
        ] {
            assert!(!esm_syntax(cjs, Compile::File), "{cjs:?} is CommonJS");
        }
    }

    #[test]
    fn the_error_that_names_the_format() {
        for (text, module) in [
            ("import a from 'x'; foo bar", true),
            ("export const a = ;", true),
            ("export default 1; with (a) {}", true),
            ("import.meta; foo bar", true),
            ("foo bar; import a from 'x'", false),
            ("await 1; foo bar", false),
            ("let a = ;", false),
        ] {
            let e = cjs::compile(text).expect_err(text);
            assert_eq!(is_module_syntax(&e), module, "{text}: {e}");
        }
        // The parser reads a TypeScript text as a module first and gives its error in both forms.
        for (text, module) in [
            ("import a from 'x'; a; let b: number; let b;", true),
            ("export let b: number; let b;", true),
            ("import a from 'x'; foo bar", false),
        ] {
            let typed = typescript::compile_commonjs(text, TsFlags::DEFAULT);
            let e = typed.expect_err(text);
            assert_eq!(is_module_syntax(&e), module, "typed {text}: {e}");
        }
    }
}

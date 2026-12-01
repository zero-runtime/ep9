//! The format of a module (rule R4 of lane L5 design 7.2, stage 1 form: by the file extension
//! only; there is no `package.json` reader before stage 2).

use std::path::Path;

/// How the loader runs a source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    /// A classic script: the entry script, or a host script of the runtime.
    Script,
    /// An ES module.
    Esm,
    /// A CommonJS module (`.cjs`): the loader comes in stage 2.
    Cjs,
    /// A `.json` file: a JSON module through `with { type: "json" }` only.
    Json,
    /// A built-in module (`node:*`): the ids are known, the bodies come in stage 3.
    Builtin,
}

impl Format {
    /// The format of a file that `import` names: `.cjs` CJS, `.json` JSON, any other file an
    /// ES module (the stage 1 rule, as the ep9 CLI loads modules). A JSON or text module that
    /// an import attribute asks for does not use this format: the VM asks the text hook.
    pub(crate) fn of_import(path: &Path) -> Format {
        match path.extension().and_then(|e| e.to_str()) {
            Some("cjs") => Format::Cjs,
            Some("json") => Format::Json,
            _ => Format::Esm,
        }
    }

    /// The format of an entry file: `.mjs` is an ES module, any other file a classic script.
    pub(crate) fn of_entry(path: &Path) -> Format {
        match path.extension().and_then(|e| e.to_str()) {
            Some("mjs") => Format::Esm,
            _ => Format::Script,
        }
    }
}

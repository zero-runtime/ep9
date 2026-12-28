//! The format of a module (rule R4 of lane L5 design 7.2). Stage 2 takes it from the resolver:
//! the extension, then the `type` of the nearest `package.json` (`package.rs`). Stage 3 adds
//! [`Format::Detect`]: node's syntax detection (`detect.rs`) decides when the file is read.

/// How the loader runs a source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    /// A classic script: an entry script (`--script`, `[eval]`), or a host script of the runtime.
    Script,
    /// An ES module.
    Esm,
    /// A CommonJS module: the CommonJS loader (`cjs.rs`). Under `import` the loader gives a
    /// small ES module with the `module.exports` and the names that a scan of the text finds
    /// (`facade.rs`).
    Cjs,
    /// A file with an extension that means nothing to node: `require` runs it as CommonJS, `import`
    /// is an error (`ERR_UNKNOWN_FILE_EXTENSION`) if it asks for no type of text.
    Other,
    /// A `.node` file: a native addon (`node/addon.rs`). `import` gives its exports as the default export.
    Addon,
    /// A `.json` file: a JSON module through `with { type: "json" }`, or `require`.
    Json,
    /// A built-in module (`node:*`): `node/mod.rs` has the bodies of stage 3.
    Builtin,
    /// A `.js` file with no `type` in its `package.json` (or no `package.json`), or a file with
    /// no extension: CommonJS unless its syntax is ES module syntax (node's detection; the
    /// loader reads the file, then sets [`Format::Esm`] or [`Format::Cjs`] on the node).
    Detect,
}

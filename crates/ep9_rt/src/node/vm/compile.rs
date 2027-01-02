//! The compile and the run of the code of `node:vm`, with what `import()` does in it.
//!
//! Each compile goes through the unit cache of the runtime (`module/units.rs`, route RT-VM-UNIT-CACHE): the key is
//! the kind (a script, or a compileFunction wrapper whose body passed the body check), the file name, the offsets
//! and the text; the import() policy and the realm are not in it (they act at the run). A repeated source is
//! compiled at most twice (the second compile keeps the unit); each run still loads a copy of the unit (route
//! VM-UNIT-SHARE, ep9_vm).
//!
//! A unit runs as a sloppy script whose result is its completion value (`compile_script_with_completion`). The VM
//! keeps each unit it runs until the isolate drops (`Runtime::units` only grows; route RT-UNIT-FREE, ep9_vm): each
//! run of one `vm.Script` adds a unit.
//!
//! The import() policy (node 24.22.1): a script with no `importModuleDynamically`, or with a function there, runs with
//! a referrer of its own ([`referrer`]; `Cx::run_script_of`), and the loader rejects each `import()` that comes with it
//! ([`refused_import`]), at any time: ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING, or for a function, as node 24 without
//! `--experimental-vm-modules`, ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING_FLAG. Code of `USE_MAIN_CONTEXT_DEFAULT_LOADER`
//! has its file name as the referrer, and its `import()` goes to the ep9_rt loader.

use ep9_bytecode::{FunctionCtorKind, VerifiedUnit};
use ep9_frontend::{CodegenError, CompileError, CompileOptions, Strictness};
use ep9_vm::{Cx, ErrorKind, JsObject, JsResult, JsString, Local, Throw};

use super::arrow::{self, Mark, SourcePlace};
use super::{Data, VmItem, cached};
use crate::load::{self, Compile};
use crate::module::units::{self, UnitKey, UnitKind};
use crate::module::{ResolveError, named_token};
use crate::node::errors::validate;
use crate::node::shared;

/// The code and the text of the import() rejection with no `importModuleDynamically` (node's).
const IMPORT_MISSING: (&str, &str) = (
    "ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING",
    "A dynamic import callback was not specified.",
);

/// The same with a function as `importModuleDynamically` (node 24
/// without `--experimental-vm-modules`; ep9_rt never calls the function).
const IMPORT_FLAG: (&str, &str) = (
    "ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING_FLAG",
    "A dynamic import callback was invoked without --experimental-vm-modules",
);

/// The message of `compile_function_ctor` when the body text closes the function early, and
/// V8's message for the same body (the token that closes a body is always `}`).
const EARLY_CLOSE: (&str, &str) = (
    "the Function body text closes the function early",
    "Unexpected token '}'",
);

/// A compiled script with its place and its import() policy.
pub(crate) struct Compiled {
    pub(super) unit: VerifiedUnit,
    pub(super) place: SourcePlace,
    pub(super) import: Import,
}

/// What import() does in the code of a script (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Import {
    /// `constants.USE_MAIN_CONTEXT_DEFAULT_LOADER`: the ep9_rt loader.
    Main,
    /// A function: rejected ([`IMPORT_FLAG`]).
    Flag,
    /// No option: rejected ([`IMPORT_MISSING`]).
    Missing,
}

impl Import {
    /// The policy of the option `importModuleDynamically`, with node's check (getHostDefinedOptionId): undefined, a
    /// function or `constants.USE_MAIN_CONTEXT_DEFAULT_LOADER`. ep9 never calls the function.
    pub(super) fn of<'s>(cx: &mut Cx<'s>, data: Data<'s>, v: Local<'s>) -> JsResult<Import> {
        if !v.is_undefined() && !v.is_symbol() {
            validate::function(cx, v, "options.importModuleDynamically".into())?;
            return Ok(Import::Flag);
        }
        match Import::of_symbol(cx, data, v) {
            Import::Missing if v.is_symbol() => {
                validate::function(cx, v, "options.importModuleDynamically".into())?;
                Ok(Import::Missing)
            }
            policy => Ok(policy),
        }
    }

    /// The policy of a `hostDefinedOptionId`, the last argument of `ContextifyScript`.
    pub(super) fn of_symbol<'s>(cx: &Cx<'s>, data: Data<'s>, v: Local<'s>) -> Import {
        let is = |item: VmItem| v.is_same_bits(&data.item(cx, item));
        if v.is_undefined() {
            Import::Missing
        } else if is(VmItem::MainLoader) {
            Import::Main
        } else if is(VmItem::MissingFlag) {
            Import::Flag
        } else {
            Import::Missing
        }
    }

    /// The `hostDefinedOptionId` of the policy.
    pub(super) fn symbol<'s>(self, cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s>> {
        let (item, name) = match self {
            Import::Main => return Ok(data.item(cx, VmItem::MainLoader)),
            Import::Flag => (VmItem::MissingFlag, "vm_dynamic_import_missing_flag"),
            Import::Missing => (VmItem::NoCallback, "vm_dynamic_import_no_callback"),
        };
        super::kept(cx, data, item, |cx| super::symbol(cx, name))
    }
}

/// Runs `f` in the realm of `global` (the main realm for `None`).
pub(super) fn in_realm<'s, R>(
    cx: &mut Cx<'s>,
    global: Option<Local<'s, JsObject>>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<R>,
) -> JsResult<R> {
    match global {
        Some(g) => cx.with_realm(g, f),
        None => f(cx),
    }
}

/// The UTF-16 width of the bytes `start..end` of `source` up to the end of their line (the `^`
/// marks under a SyntaxError): at least 1, but 0 at the end of the source (V8 marks nothing for
/// an error at the end of the input; M, node 26: an empty mark line for
/// `vm.compileFunction('return (')`).
fn span_width(source: &str, start: u32, end: u32) -> u32 {
    let (s, e) = (start as usize, end as usize);
    if s >= source.len() {
        return 0;
    }
    let text = source.get(s..e.max(s)).unwrap_or("");
    let line = text
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .next()
        .unwrap_or("");
    let w: usize = line.chars().map(char::len_utf16).sum();
    u32::try_from(w.max(1)).unwrap_or(1)
}

/// What a failed compile gives.
struct NoUnit {
    thrown: Throw,
    /// The place of a SyntaxError.
    mark: Option<Mark>,
}

impl From<Throw> for NoUnit {
    fn from(thrown: Throw) -> NoUnit {
        NoUnit { thrown, mark: None }
    }
}

/// Compiles `source` (a sloppy script with its completion value). A compile failure throws in
/// the realm of `global`, with the texts of `module/cjs.rs`: a `SyntaxError` with node's message
/// only and its [`Mark`] ([`arrow::decorate`] adds node's arrow lines), a `SyntaxError`
/// for a construct that BytecodeGen v0 does not support, a `RangeError` for a limit.
fn compile_in<'s>(
    cx: &mut Cx<'s>,
    source: &str,
    file: &str,
    global: Option<Local<'s, JsObject>>,
) -> Result<VerifiedUnit, NoUnit> {
    load::count(Compile::Text);
    let e = match ep9_frontend::compile_script_with_completion(source, Strictness::Sloppy) {
        Ok(u) => return Ok(u),
        Err(e) => e,
    };
    let mut mark = None;
    let thrown: Throw = in_realm(cx, global, |cx| {
        Ok(match &e {
            CodegenError::Compile(CompileError::Syntax(errors)) => {
                let first = errors.first();
                if let (Some(p), Some(span)) = (first.position, first.span) {
                    let (column, width) = named_token(source, p.line, p.column, &first.message)
                        .unwrap_or_else(|| (p.column, span_width(source, span.start, span.end)));
                    mark = Some(Mark {
                        line: p.line,
                        column,
                        width: Some(width),
                    });
                }
                cx.throw_error(ErrorKind::SyntaxError, &first.message)
            }
            CodegenError::Compile(CompileError::Range(r)) => cx.throw_range_error(&r.message),
            CodegenError::Unsupported(u) => {
                let (line, column) = (u.position.line, u.position.column);
                let msg = format!(
                    "{file}:{line}:{column}: ep9 BytecodeGen v0 does not support {} yet",
                    u.feature
                );
                cx.throw_error(ErrorKind::SyntaxError, &msg)
            }
            CodegenError::Limit(m) => cx.throw_range_error(&format!("{file}: {m}")),
            CodegenError::Internal(m) => cx.throw_error(
                ErrorKind::Error,
                &format!("{file}: internal BytecodeGen error: {m}"),
            ),
        })
    })?;
    Err(NoUnit { thrown, mark })
}

/// What stands in front of the file name in the referrer of a script whose `import()` is refused: no file name has a
/// NUL.
const REFERRERS: [(Import, &str); 2] = [
    (Import::Missing, "\0vm-import-missing\0"),
    (Import::Flag, "\0vm-import-flag\0"),
];

/// The referrer of the `import()` calls of a script, if it is not its file.
fn referrer(policy: Import, file: &str) -> Option<String> {
    let mark = REFERRERS.iter().find(|(p, _)| *p == policy);
    mark.map(|(_, mark)| format!("{mark}{file}"))
}

/// The error for an `import()` with this referrer, if it comes from a script of `node:vm` that may not import.
pub(crate) fn refused_import(referrer: &str) -> Option<ResolveError> {
    if !referrer.starts_with('\0') {
        return None;
    }
    let (policy, _) = REFERRERS.iter().find(|(_, m)| referrer.starts_with(m))?;
    let (code, text) = match policy {
        Import::Flag => IMPORT_FLAG,
        _ => IMPORT_MISSING,
    };
    Some(ResolveError::new(code, text.to_string()))
}

/// Runs `unit` as the script `file` in the realm of `global`. `head`: the characters of a wrapper at the start of
/// the text, which no stack counts.
fn run_as<'s>(
    cx: &mut Cx<'s>,
    unit: VerifiedUnit,
    file: &str,
    global: Option<Local<'s, JsObject>>,
    (head, import): (u32, Import),
) -> JsResult<Local<'s>> {
    let referrer = referrer(import, file);
    let main = cx.global();
    let referrer = match (&referrer, global) {
        (Some(name), _) => Some((name.as_str(), global.unwrap_or(main))),
        // (the modules of the main loader are those of the main realm)
        (None, Some(_)) => Some((file, main)),
        (None, None) => None,
    };
    in_realm(cx, global, |cx| {
        cx.run_script_of(unit, file, head, referrer)
    })
}

/// The completion value of a script, run in the realm of `global` (`None`: the main realm) with its import() policy.
pub(super) fn run_unit<'s>(
    cx: &mut Cx<'s>,
    script: &Compiled,
    global: Option<Local<'s, JsObject>>,
) -> JsResult<Local<'s>> {
    // A script can call vm again (a host function that recurses).
    cx.check_native_stack()?;
    let file = script.place.file();
    let unit = script.unit.clone();
    run_as(cx, unit, file, global, (0, script.import))
}

/// The error of a failed compile, with the arrow lines of a SyntaxError.
fn refused<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    code: Local<'s, JsString>,
    place: &SourcePlace,
    NoUnit { thrown, mark }: NoUnit,
) -> JsResult<Throw> {
    let Some(mark) = mark else {
        return Ok(thrown);
    };
    let e = cx.catch_exception(thrown)?;
    arrow::decorate(cx, data, e, code, place, mark)?;
    Ok(cx.throw(e))
}

/// The unit of a script. `source`: the text to compile, which is `code` with the lines and the spaces of `place` in
/// front. A SyntaxError is one of the realm of `global`.
pub(super) fn script<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    source: &str,
    code: Local<'s, JsString>,
    place: &SourcePlace,
    global: Option<Local<'s, JsObject>>,
) -> JsResult<VerifiedUnit> {
    let file = place.file();
    let key = UnitKey {
        kind: UnitKind::Script,
        file,
        line: place.line,
        column: place.column,
        text: source,
    };
    let rt = shared(cx)?;
    match units::compile_cached(&rt.loader, &key, || compile_in(cx, source, file, global)) {
        Ok(unit) => Ok(unit),
        Err(failed) => Err(refused(cx, data, code, place, failed)?),
    }
}

/// The text of a wrapper script of compileFunction.
pub(super) struct Wrapper<'a> {
    /// The text to compile, and the length of what stands in front of the body in UTF-16 units.
    pub(super) source: &'a str,
    pub(super) head: u32,
    /// The parameters and the body.
    pub(super) params: &'a str,
    pub(super) body: &'a str,
    pub(super) import: Import,
    /// `produceCachedData`.
    pub(super) produce: bool,
}

/// Compiles a wrapper script (`ready`: its unit from cached data) and runs it at once: the function, and its cached
/// data if the program wants it. Between the two, the body check: its SyntaxError is one of the
/// realm of `global` and has no arrow. The unit cache keeps a wrapper only after its body passed the check
/// ([`UnitKind::Function`]), so a hit runs at once. The check is a function of the key: one wrapper text comes from
/// one pair of parameters and body, as `function.rs` builds it (`(function (` and the `with` levels, the parameters
/// joined by `, `, `) {`, the body, then a suffix fixed by the levels), and a parameter has no `)`, `,` or space.
pub(super) fn function<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    wrapper: &Wrapper<'_>,
    code: Local<'s, JsString>,
    place: &SourcePlace,
    (global, ready): (Option<Local<'s, JsObject>>, Option<VerifiedUnit>),
) -> JsResult<(Local<'s>, Option<Vec<u8>>)> {
    let file = place.file();
    let key = UnitKey {
        kind: UnitKind::Function,
        file,
        line: place.line,
        column: place.column,
        text: wrapper.source,
    };
    let rt = shared(cx)?;
    // (cached data is of a wrapper that passed the body check: the data has the hash of its whole text)
    let unit = match ready.or_else(|| units::cached(&rt.loader, &key)) {
        Some(unit) => unit,
        None => {
            let unit = match compile_in(cx, wrapper.source, file, global) {
                Ok(unit) => unit,
                Err(failed) => return Err(refused(cx, data, code, place, failed)?),
            };
            if let Some(message) = body_check(wrapper.params, wrapper.body) {
                let t = in_realm(cx, global, |cx| {
                    Ok(cx.throw_error(ErrorKind::SyntaxError, &message))
                })?;
                return Err(t);
            }
            units::keep(&rt.loader, &key, &unit);
            unit
        }
    };
    cx.check_native_stack()?;
    let bytes = wrapper.produce.then(|| cached::bytes(&unit));
    let f = run_as(cx, unit, file, global, (wrapper.head, wrapper.import))?;
    Ok((f, bytes))
}

/// compileFunction's body check: the message of the SyntaxError for the body `body` with the
/// parameter text `params`, or `None`. The wrapper script of `function.rs` runs at once, so a body
/// that closes the wrapper's function early would run code at compile time; node parses the
/// body alone. `compile_function_ctor` (the `Function` constructor's frontend, as `hooks.rs`
/// calls it) parses the body alone in its own wrapper and checks that it ends there. Only a
/// SyntaxError counts: the `function.rs` wrapper with the same text compiled, so another result (a
/// construct that BytecodeGen v0 does not build, a limit) says nothing about the body's end.
fn body_check(params: &str, body: &str) -> Option<String> {
    load::count(Compile::Text);
    match ep9_frontend::compile_function_ctor(
        FunctionCtorKind::Normal,
        params,
        body,
        CompileOptions::default(),
    ) {
        Err(CodegenError::Compile(CompileError::Syntax(errors))) => {
            let message = &errors.first().message;
            Some(if message == EARLY_CLOSE.0 {
                EARLY_CLOSE.1.to_string()
            } else {
                message.clone()
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_that_closes_the_function_early_is_refused() {
        // Codex rt-vm finding 1: the body alone must be a function body.
        assert_eq!(
            body_check("", "}); globalThis.ran = 1; (function () {").as_deref(),
            Some("Unexpected token '}'")
        );
        assert_eq!(
            body_check("a,b", "}) + (globalThis.ran = 2) + (function () {").as_deref(),
            Some("Unexpected token '}'")
        );
        assert!(body_check("", "} }); x(); (function () { {").is_some());
        assert_eq!(body_check("a,b", "return a + b"), None);
        assert_eq!(body_check("", "if (1) { return {}; }\n// }"), None);
        assert_eq!(body_check("", "return '})'"), None);
    }

    #[test]
    fn the_span_width_stops_at_the_line_end() {
        assert_eq!(span_width("let x = ;", 8, 9), 1);
        assert_eq!(span_width("foo bar baz", 4, 7), 3);
        assert_eq!(span_width("a\nb", 0, 3), 1);
        assert_eq!(span_width("ab", 1, 1), 1);
        assert_eq!(span_width("x", 1, 1), 0);
        assert_eq!(span_width("x", 9, 2), 0);
        // é is 2 bytes and 1 UTF-16 unit; 𝒳 is 4 bytes and 2 units.
        assert_eq!(span_width("é𝒳z", 0, 7), 4);
    }
}

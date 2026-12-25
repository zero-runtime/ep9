//! The errors of the module loader, as node 24.22.1 makes them: the kind, the text, `code` and the
//! other own properties (rule R11), for `import`, `import()` and `require`.
//!
//! ```text
//!  require        the loader gives a ResolveError ─► throw
//!  import         the VM calls a hook of `Hooks` (mod.rs), which gives only a text ─► the failure
//!                 waits in Loader::failed ─► the VM asks `hook` (HH-9) before it throws its own error
//!                 ─► throw
//! ```
//!
//! A text that does not compile gives an error whose `stack` starts with the file, the line of the
//! source and the mark under the place, as node prints it.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::path::PathBuf;

use ep9_frontend::{CodegenError, CompileError};
use ep9_vm::{Cx, ErrorKind, JsResult, ModuleFailure, PropertyDescriptor, Throw};

use super::Format;
use crate::state::{self, Shared};

/// The value of an own property of an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Prop {
    Text(String),
    List(Vec<String>),
    /// A list in a property that is not enumerable.
    Hidden(Vec<String>),
}

/// Why a specifier names no module, or why its file does not load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolveError {
    /// node's error code.
    pub(crate) code: &'static str,
    pub(crate) message: String,
    /// The canonical file that the search found, when the error is about its format (a `.wasm`
    /// file, a `.node` addon). `import.meta.resolve` gives its URL: node's resolve has no
    /// format step.
    pub(crate) found: Option<PathBuf>,
    /// The URL of a file that is not there, or that is a directory: what `import.meta.resolve` gives.
    pub(crate) missing: Option<String>,
    /// The own properties behind `code`, in node's order.
    pub(crate) props: Vec<(&'static str, Prop)>,
    /// The first line of the stack has no `[code]` (the errors that node makes with `new Error`).
    pub(crate) plain: bool,
}

impl ResolveError {
    pub(crate) fn new(code: &'static str, message: String) -> ResolveError {
        ResolveError {
            code,
            message,
            found: None,
            missing: None,
            props: Vec::new(),
            plain: false,
        }
    }

    pub(crate) fn plain(mut self) -> ResolveError {
        self.plain = true;
        self
    }

    pub(crate) fn with(mut self, name: &'static str, value: String) -> ResolveError {
        self.props.push((name, Prop::Text(value)));
        self
    }

    /// The text of an error with no `code` property: the message, then the code in brackets.
    pub(crate) fn text(&self) -> String {
        format!("{} [{}]", self.message, self.code)
    }

    /// The class of the error in node.
    fn kind(&self) -> ErrorKind {
        match self.code {
            "ERR_INVALID_MODULE_SPECIFIER"
            | "ERR_PACKAGE_IMPORT_NOT_DEFINED"
            | "ERR_UNKNOWN_FILE_EXTENSION"
            | "ERR_IMPORT_ATTRIBUTE_MISSING"
            | "ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE"
            | "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED"
            | "ERR_INVALID_URL"
            | "ERR_UNSUPPORTED_RESOLVE_REQUEST"
            | "ERR_INVALID_FILE_URL_HOST"
            | "ERR_INVALID_FILE_URL_PATH"
            | "ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING"
            | "ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING_FLAG" => ErrorKind::TypeError,
            "ERR_UNKNOWN_MODULE_FORMAT" => ErrorKind::RangeError,
            _ => ErrorKind::Error,
        }
    }

    pub(crate) fn throw(&self, cx: &mut Cx<'_>) -> Throw {
        let t = if self.plain {
            crate::node::throw_code(cx, self.kind(), &self.message, self.code)
        } else {
            crate::node::coded_error(cx, self.kind(), &self.message, self.code)
        };
        if self.props.is_empty() {
            return t;
        }
        let e = match cx.catch_exception(t) {
            Ok(e) => e,
            Err(t) => return t,
        };
        if let Some(o) = e.as_object() {
            for (name, value) in &self.props {
                if let Err(t) = set_prop(cx, o, name, value) {
                    return t;
                }
            }
        }
        cx.throw(e)
    }
}

fn set_prop<'s>(
    cx: &mut Cx<'s>,
    o: ep9_vm::Local<'s, ep9_vm::JsObject>,
    name: &str,
    value: &Prop,
) -> JsResult<()> {
    match value {
        Prop::Text(s) => {
            let s = cx.new_string(s)?;
            cx.create_data_property_or_throw(o, name, s)?;
        }
        Prop::List(items) | Prop::Hidden(items) => {
            let list = cx.new_array();
            for (i, s) in items.iter().enumerate() {
                let s = cx.new_string(s)?;
                cx.create_data_property_index_or_throw(list, i as u64, s)?;
            }
            let shown = matches!(value, Prop::List(_));
            let list = PropertyDescriptor::data(list.into(), true, shown, true);
            cx.define_property_or_throw(o, name, list)?;
        }
    }
    Ok(())
}

// ---- a text that does not compile -------------------------------------------------------------

/// The error of a module text that does not compile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BadText {
    kind: ErrorKind,
    message: String,
    /// The lines in front of the stack: `file:line`, the line of the source, the marks.
    head: Option<String>,
}

impl BadText {
    /// The error `e` of the text `source` of `file` (as node shows the name: a URL for an ES module,
    /// a path for a CommonJS file). `head`: how many characters the wrapper put in front of line 1.
    pub(crate) fn new(file: &str, source: &str, e: &CodegenError, head: u32) -> BadText {
        let bad = |kind, message: String, head| BadText {
            kind,
            message,
            head,
        };
        let place = |p: Option<ep9_frontend::Position>, width: u32| {
            let p = p?;
            let column = if p.line == 1 {
                p.column.saturating_sub(head).max(1)
            } else {
                p.column
            };
            Some(marked(file, source, p.line, column, width))
        };
        match e {
            CodegenError::Compile(CompileError::Syntax(errors)) => {
                let first = errors.first();
                let width = first
                    .span
                    .map_or(1, |s| s.end.saturating_sub(s.start).max(1));
                let head = place(first.position, width);
                bad(ErrorKind::SyntaxError, first.message.clone(), head)
            }
            CodegenError::Compile(CompileError::Range(r)) => bad(
                ErrorKind::RangeError,
                r.message.clone(),
                place(r.position, 1),
            ),
            CodegenError::Unsupported(u) => {
                let message = format!("ep9 BytecodeGen v0 does not support {} yet", u.feature);
                bad(ErrorKind::SyntaxError, message, place(Some(u.position), 1))
            }
            CodegenError::Limit(m) => bad(ErrorKind::RangeError, format!("{file}: {m}"), None),
            CodegenError::Internal(m) => {
                let message = format!("{file}: internal BytecodeGen error: {m}");
                bad(ErrorKind::Error, message, None)
            }
        }
    }

    pub(crate) fn throw(&self, cx: &mut Cx<'_>) -> Throw {
        let t = cx.throw_error(self.kind, &self.message);
        match &self.head {
            Some(head) => behind(cx, t, &format!("{head}\n\n")),
            None => t,
        }
    }
}

/// Throws the error of `t` again, with `head` in front of its stack.
fn behind(cx: &mut Cx<'_>, t: Throw, head: &str) -> Throw {
    let e = match cx.catch_exception(t) {
        Ok(e) => e,
        Err(t) => return t,
    };
    if let Some(o) = e.as_object() {
        let set = (|| {
            let stack = cx.get(o, "stack")?;
            if let Some(stack) = stack.as_string() {
                let stack = cx.to_rust_string(stack)?;
                let stack = cx.new_string(&format!("{head}{stack}"))?;
                cx.set(o, "stack", stack, false)?;
            }
            Ok(())
        })();
        if let Err(t) = set {
            return t;
        }
    }
    cx.throw(e)
}

/// The lines of node in front of a stack: `file:line`, the text of the line, and `width` marks under
/// the UTF-16 column `column`. A place behind the last line (the end of the wrapper) is the end of
/// the text: no mark there, as in node.
fn marked(file: &str, source: &str, line: u32, column: u32, width: u32) -> String {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut lines = source.split(['\n', '\u{2028}', '\u{2029}']);
    let index = line.saturating_sub(1) as usize;
    let (line, text, column, width) = match lines.nth(index) {
        Some(text) => (line, text.strip_suffix('\r').unwrap_or(text), column, width),
        None => {
            let mut last = source.split(['\n', '\u{2028}', '\u{2029}']);
            let count = u32::try_from(last.clone().count()).unwrap_or(u32::MAX);
            (count, last.next_back().unwrap_or(""), u32::MAX, 0)
        }
    };
    let mut marks = String::new();
    let mut rest = text.chars();
    let mut at = 1;
    for c in rest.by_ref() {
        if at >= column {
            break;
        }
        marks.push(if c == '\t' { '\t' } else { ' ' });
        at += c.len_utf16() as u32;
    }
    // The marks end with the line.
    let left = 1 + rest.map(char::len_utf16).sum::<usize>();
    marks.push_str(&"^".repeat((width as usize).min(left)));
    format!("{file}:{line}\n{text}\n{marks}")
}

// ---- the failures of `import` -----------------------------------------------------------------

/// Why a hook of [`Hooks`](super::Hooks) gave an error: kept in the loader until the VM asks.
#[derive(Debug)]
pub(crate) enum Failure {
    Resolve(ResolveError),
    Compile(BadText),
}

/// The module error hook of the runtime (HH-9, `Isolate::set_module_error_hook`): node's error for a
/// failure of `import` or `import()`.
pub(crate) fn hook(cx: &mut Cx<'_>, failure: ModuleFailure<'_>) -> JsResult<()> {
    let Some(rt) = state::current() else {
        return Ok(());
    };
    match failure {
        ModuleFailure::Host => {
            let failed = rt.loader.borrow_mut().failed.take();
            match failed {
                Some(Failure::Resolve(e)) => Err(e.throw(cx)),
                Some(Failure::Compile(e)) => Err(e.throw(cx)),
                None => Ok(()),
            }
        }
        // node resolves the specifier first, then looks at the attributes.
        ModuleFailure::Attribute {
            key,
            value,
            referrer,
            specifier,
        } => {
            let e = attribute_error(&rt, key, value, referrer, specifier);
            Err(e.throw(cx))
        }
        ModuleFailure::Export {
            module,
            importer,
            specifier,
            name,
        } => {
            let (message, head) = no_export(&rt, module, importer, specifier, name);
            let t = cx.throw_error(ErrorKind::SyntaxError, &message);
            Err(match head {
                Some(head) => behind(cx, t, &format!("{head}\n")),
                None => t,
            })
        }
        ModuleFailure::Json { module, message } => {
            Err(cx.throw_error(ErrorKind::SyntaxError, &format!("{module}: {message}")))
        }
        _ => Ok(()),
    }
}

fn attribute_error(
    rt: &Shared,
    key: &str,
    value: &str,
    referrer: &str,
    specifier: &str,
) -> ResolveError {
    let mut loader = rt.loader.borrow_mut();
    match loader.resolve(referrer, specifier) {
        Err(e) => e,
        Ok(name) => ResolveError::new(
            "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED",
            format!(
                "Import attribute \"{key}\" with value \"{value}\" is not supported in {}",
                loader.url_of(&name)
            ),
        ),
    }
}

/// The text of node for `import { name } from "specifier"` in `importer`, where `module` has no such
/// export, and the lines in front of the stack.
fn no_export(
    rt: &Shared,
    module: &str,
    importer: &str,
    specifier: &str,
    name: &str,
) -> (String, Option<String>) {
    let (commonjs, url, path) = {
        let loader = rt.loader.borrow();
        let commonjs = loader
            .format_of(module)
            .is_some_and(|f| matches!(f, Format::Cjs | Format::Script | Format::Detect));
        (commonjs, loader.url_of(importer), loader.path_of(importer))
    };
    let source = path.and_then(|p| std::fs::read(p).ok());
    let source = source.map(|b| String::from_utf8_lossy(&b).into_owned());
    let place = source.as_deref().and_then(|s| {
        let at = import_of(s, specifier, name)?;
        let before = s.get(..at)?;
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        let line = before.matches('\n').count() + 1;
        let column = before.get(start..)?.encode_utf16().count() + 1;
        Some((
            s,
            start,
            u32::try_from(line).ok()?,
            u32::try_from(column).ok()?,
        ))
    });
    let width = u32::try_from(name.encode_utf16().count()).unwrap_or(1);
    let head = place.map(|(s, _, line, column)| marked(&url, s, line, column, width));
    if !commonjs {
        let message =
            format!("The requested module '{specifier}' does not provide an export named '{name}'");
        return (message, head);
    }
    let mut message = format!(
        "Named export '{name}' not found. The requested module '{specifier}' is a CommonJS module, \
         which may not support all module.exports as named exports.\nCommonJS modules can always be \
         imported via the default export, for example using:\n\nimport pkg from '{specifier}';\n"
    );
    // node takes the braces of the one line that its error names, and writes `a as b` as `a: b`.
    if let Some((s, start, ..)) = place
        && let Some(line) = s.get(start..).and_then(|s| s.lines().next())
        && let (Some(open), Some(close)) = (line.find('{'), line.rfind('}'))
        && let Some(list) = line.get(open..=close)
    {
        let mut text = String::new();
        for word in list.split_whitespace() {
            if word == "as" && !text.is_empty() {
                text.push(':');
            } else {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(word);
            }
        }
        message.push_str(&format!("const {text} = pkg;\n"));
    }
    (message, head)
}

/// Where `name` stands in the `import` or `export` statement of `source` that names `specifier`. The
/// VM keeps no position of an import, and an error is the only one that asks, so this reads the text:
/// from each `from "specifier"` back to the keyword.
fn import_of(source: &str, specifier: &str, name: &str) -> Option<usize> {
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let word = |text: &str, at: usize, len: usize| {
        let before = text.get(..at).and_then(|s| s.chars().next_back());
        let after = text.get(at + len..).and_then(|s| s.chars().next());
        !before.is_some_and(part) && !after.is_some_and(part)
    };
    // The end of the last statement: no search goes back over it, so the time is linear.
    let mut floor = 0;
    for (at, _) in source.match_indices(specifier) {
        let (Some(before), Some(after)) =
            (source.get(floor..at), source.get(at + specifier.len()..))
        else {
            continue;
        };
        let quote = before.chars().next_back();
        if !matches!(quote, Some('\'' | '"')) || after.chars().next() != quote {
            continue;
        }
        let before = before.get(..before.len() - 1)?.trim_end();
        let Some(list) = before.strip_suffix("from") else {
            continue;
        };
        let first = std::mem::replace(&mut floor, at + specifier.len());
        let key = |key: &str| {
            list.rmatch_indices(key)
                .map(|(i, _)| i)
                .find(|&i| word(list, i, key.len()))
        };
        let Some(start) = key("import").max(key("export")) else {
            continue;
        };
        let statement = list.get(start..)?;
        let mut found = statement.match_indices(name).map(|(i, _)| i);
        // `import default from` has the name in front; the keyword itself is not a name.
        if let Some(i) = found.find(|&i| i > 0 && word(statement, i, name.len())) {
            return Some(first + start + i);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marks_stand_under_the_place() {
        for (source, line, column, width, want) in [
            ("let b = ;\n", 1, 9, 1, "f:1\nlet b = ;\n        ^"),
            ("a\r\n\tb c\r\n", 2, 4, 1, "f:2\n\tb c\n\t  ^"),
            ("\u{feff}ab", 1, 1, 9, "f:1\nab\n^^"),
            ("'\u{1f600}' x y", 1, 6, 1, "f:1\n'\u{1f600}' x y\n    ^"),
            // Behind the text: the end of the last line, no mark.
            ("if (a) {\n  b", 3, 1, 1, "f:2\n  b\n   "),
            ("", 1, 1, 1, "f:1\n\n^"),
        ] {
            assert_eq!(marked("f", source, line, column, width), want, "{source:?}");
        }
    }

    #[test]
    fn the_import_statement_is_found() {
        let at = |source: &str, name: &str| {
            import_of(source, "./a.js", name).and_then(|i| source.get(i..).map(str::len))
        };
        for (source, name, rest) in [
            ("import { b } from './a.js'", "b", Some("b } from './a.js'")),
            (
                "import { ab, b } from \"./a.js\"",
                "b",
                Some("b } from \"./a.js\""),
            ),
            (
                "import x from './a.js'\nexport { q as b } from './a.js'",
                "q",
                Some("q as b } from './a.js'"),
            ),
            (
                "import {\n  a,\n  b\n} from './a.js'",
                "b",
                Some("b\n} from './a.js'"),
            ),
            ("import d from './a.js'", "default", None),
            ("import('./a.js')", "b", None),
            ("'./a.js'", "b", None),
            ("", "b", None),
        ] {
            assert_eq!(at(source, name), rest.map(str::len), "{source:?}");
        }
    }

    #[test]
    fn many_imports_of_one_module_take_linear_time() {
        let mut source = "import { a } from './a.js';\n".repeat(100_000);
        source.push_str(&"x from './a.js';\n".repeat(100_000));
        let start = std::time::Instant::now();
        assert_eq!(import_of(&source, "./a.js", "b"), None);
        let at = source.len();
        source.push_str("import { b } from './a.js';\n");
        assert_eq!(import_of(&source, "./a.js", "b"), Some(at + 9));
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }

    #[test]
    fn a_syntax_error_names_the_line_of_the_file() {
        let source = "const a = 1; let b = ;\n";
        let text = super::super::cjs::wrap(source);
        let e =
            ep9_frontend::compile_script_with_completion(&text, ep9_frontend::Strictness::Sloppy);
        let head = super::super::cjs::HEAD;
        let bad = e.err().map(|e| BadText::new("/x.cjs", source, &e, head));
        assert_eq!(
            bad.and_then(|b| b.head).as_deref(),
            Some("/x.cjs:1\nconst a = 1; let b = ;\n                     ^")
        );
    }
}

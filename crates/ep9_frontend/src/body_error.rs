//! The syntax error of a text that a host compiles as the body of a function (a CommonJS file).
//!
//! The host puts a function around the text. If the text does not compile, the place of the error can be in the text
//! of the host, and a `}` too many closes the function of the host:
//!
//! ```text
//!   (function (exports, ..) { a(); } \n})      one `}` too many: the error is at the last line, which the file has not
//!   (function (exports, ..) { a = 1 + \n})     the file ends too early: the error names the `}` of the host
//! ```
//!
//! So the host asks here, after a compile that failed. This parse has the text alone.

use oxc_allocator::Allocator;
use oxc_span::SourceType;

use crate::regex_check::{self, Literals};
use crate::{CodegenError, CompileError, PRESCAN_CAP, depth, early_errors, l1, prescan};

/// The syntax error that the parser finds in `source` as the body of a sloppy function. `None`: it finds none, or
/// the text is too deep for it. (The errors that need the scopes are not looked for: a name with two declarations.)
pub fn body_error(source: &str, typescript: bool) -> Option<CodegenError> {
    let depth = prescan::estimate(source.as_bytes(), false).depth;
    if depth > PRESCAN_CAP && !depth::layer0_off() {
        return None;
    }
    let owned = source.to_owned();
    let job = move || {
        let source_type = match typescript {
            // (it can have `return` and `new.target`)
            true => SourceType::ts().with_commonjs(true),
            false => SourceType::cjs(),
        };
        let allocator = Allocator::default();
        let parsed = regex_check::parse_with(&allocator, &owned, source_type, Literals::Unknown);
        match parsed {
            Ok(p) if p.diagnostics.has_errors() => {
                Some(early_errors(&owned, p.diagnostics.errors()).into())
            }
            Ok(_) => None,
            Err(stopped) => Some(stopped.into_error(&owned)),
        }
    };
    match l1::run(l1::WORKER, job).ok()?? {
        e @ CompileError::Syntax(_) => Some(CodegenError::Compile(e)),
        CompileError::Range(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_has_the_error_at_its_own_place() {
        for (source, want) in [
            (
                "function f() {\n}\n}\n",
                Some(("Unexpected token '}'", 3, 1)),
            ),
            ("a();\n}\nb();", Some(("Unexpected token '}'", 2, 1))),
            ("a = 5 +", Some(("Unexpected end of input", 1, 8))),
            (
                "if (x) {\n  y();\n",
                Some(("Unexpected end of input", 3, 1)),
            ),
            ("x = [f()", Some(("Unexpected end of input", 1, 9))),
            ("return 5;", None),
            ("x = new.target;", None),
            (
                "x = new.target;\ny = ;",
                Some(("Unexpected token ';'", 2, 5)),
            ),
            ("let a; let a;", None),
        ] {
            let e = body_error(source, false);
            let found = e.as_ref().map(|e| {
                let CodegenError::Compile(CompileError::Syntax(errors)) = e else {
                    panic!("{source:?}: {e:?}");
                };
                let first = errors.first();
                let place = first.position.expect("a place");
                (first.message.as_str(), place.line, place.column)
            });
            assert_eq!(found, want, "{source:?}");
        }
        assert!(body_error("let a: number = 5;", true).is_none());
        assert!(body_error(&"[".repeat(1 << 20), false).is_none());
    }
}

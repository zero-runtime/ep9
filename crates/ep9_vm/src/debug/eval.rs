//! Evaluation for a client.
//!
//! At the top level: a script. In a frame: direct eval code over the context of the frame, which finds
//! every captured binding by its name. The bindings in registers and argument slots go in and out as
//! the parameters of a function around the text:
//!
//! ```text
//! (function (a, b, e0) { const k = e0; try { return [0, eval("<text>"), a, b] }
//!            |                |       catch (e) { return [1, e, a, b] } let c })
//!            |                |                                |            a binding in its TDZ
//!            |                a constant: a write throws       written back if they changed
//!            values of the frame
//! ```
//!
//! Nothing here can pause (`DebugState::busy`), and a throw comes back as a value.

use core::fmt::Write as _;

use ep9_value::{JsResult, Throw};

use crate::abi::{JsString, Local};
use crate::builtins::{self, BuiltinId};
use crate::frame::{HOLE, UNDEFINED, int32_bits, slot};
use crate::interp::slow;
use crate::{natives, realm};

use super::scopes::{self, Binding};
use super::{DEBUGGER_BINDING_WRITE, DebugCx, pop_fuse, state};

/// The position operand of the call site for the eval cache: no `eval` call of a program has it.
pub(super) fn position() -> u64 {
    int32_bits(-1)
}

/// The most bindings that a function around a text takes: far below the limit of parameters.
const MAX_PARAMETERS: usize = 1000;

impl<'s> DebugCx<'_, 's> {
    /// Runs `source` as a script of the first realm and gives its completion value.
    ///
    /// # Errors
    ///
    /// The thrown value (an early error of the text too); undefined if the isolate terminates.
    pub fn evaluate(&mut self, source: &str) -> Result<Local<'s>, Local<'s>> {
        let rt = self.cx.rt();
        pop_fuse(rt, DEBUGGER_BINDING_WRITE);
        // (made when the first realm was)
        let first = BuiltinId::new(natives::VM_BLOCK, natives::vm::FUNCTION_PROTOTYPE);
        self.in_realm_of(builtins::function_object(rt, first), |cx| {
            let r = cx.cx.evaluate_script(source, "");
            cx.settle(r)
        })
    }

    /// Runs `body` in the realm of the function `f`: a stop in a `vm` context has another one than its
    /// callers, or than the program.
    fn in_realm_of<R>(&mut self, f: u64, body: impl FnOnce(&mut Self) -> R) -> R {
        let saved = realm::enter_realm_of(self.cx.inner(), f);
        let r = body(self);
        realm::leave(self.cx.inner(), saved);
        r
    }

    /// Evaluates `source` as direct eval code in a frame, in the realm of its function. Panics if there
    /// is no such frame.
    ///
    /// # Errors
    ///
    /// As [`DebugCx::evaluate`].
    pub fn evaluate_in_frame(
        &mut self,
        frame: usize,
        source: &str,
    ) -> Result<Local<'s>, Local<'s>> {
        // The text can store to any binding, also to one that the program never writes.
        pop_fuse(self.cx.rt(), DEBUGGER_BINDING_WRITE);
        let callee = self.frame(frame).word(slot::CALLEE);
        self.in_realm_of(callee, |cx| {
            let r = cx.in_frame(frame, source);
            cx.settle(r).and_then(|r| r)
        })
    }

    /// Takes the exception of a throw.
    fn settle<T>(&mut self, r: JsResult<T>) -> Result<T, Local<'s>> {
        r.map_err(|t| {
            self.cx.catch_exception(t).unwrap_or_else(|Throw| {
                // The isolate terminates: the pause ends, and throws it again.
                let rt = self.cx.inner().rt();
                rt.take_pending();
                Local::from_bits(UNDEFINED)
            })
        })
    }

    fn in_frame(&mut self, frame: usize, source: &str) -> JsResult<Result<Local<'s>, Local<'s>>> {
        let raw = self.frame(frame);
        let rt = self.cx.inner().rt();
        let strict = raw.info().is_strict();
        let (locals, waiting, this) = {
            let debugger = self.debugger();
            let scopes = scopes::of(&debugger, &raw);
            let this = scopes::this(&debugger, &raw, &scopes);
            let (mut locals, mut waiting) = (Vec::new(), Vec::new());
            let mut seen: Vec<String> = vec!["this".into(), "arguments".into(), "eval".into()];
            for b in scopes.into_iter().flat_map(|s| s.bindings) {
                if seen.contains(&b.name) {
                    continue;
                }
                seen.push(b.name.clone());
                if !matches!(b.home, scopes::Home::Frame(_) | scopes::Home::Callee) {
                    continue;
                }
                match scopes::read(&raw, b.home) {
                    HOLE => waiting.push(b.name),
                    v => locals.push((b, v)),
                }
            }
            locals.truncate(MAX_PARAMETERS);
            (locals, waiting, this)
        };
        // The own name of a function takes a write in sloppy code, which does nothing.
        let fixed = |b: &Binding| b.constant && (strict || !b.own_name);
        let names: Vec<_> = locals.iter().map(|(b, _)| (&*b.name, fixed(b))).collect();
        let text = around(source, &names, &waiting);
        let text: Local<'s, JsString> = self.cx.new_string(&text)?;
        let f = slow::debug_eval(
            self.cx.inner(),
            raw.fp,
            raw.word(slot::CALLEE),
            text.bits(),
            strict,
            position(),
        )?;
        // Function 0 of the eval unit gives the function of the text above.
        let entry: Local<'s> = Local::from_bits(f);
        let undefined: Local<'s> = Local::undefined();
        let f = self.cx.call(entry, undefined, &[])?;
        let this: Local<'s> = Local::from_bits(this);
        let mut args = self.cx.args_builder();
        for &(_, v) in &locals {
            let v: Local<'s> = Local::from_bits(v);
            args.push(self.cx, v)?;
        }
        let r = self.cx.call_built(f, this, args)?;
        let r = r.as_object().expect("the function gives an array");
        for (i, (b, old)) in (2..).zip(locals.iter().filter(|(b, _)| !fixed(b))) {
            let new = self.cx.get_index(r, i)?.bits();
            if new != *old && !b.constant && raw.writable {
                let _ = scopes::store(rt, &raw, b.home, new);
            }
        }
        let threw = self.cx.get_index(r, 0)?.as_int32() == Some(1);
        let value = self.cx.get_index(r, 1)?;
        debug_assert!(state(rt).is_some());
        Ok(if threw { Err(value) } else { Ok(value) })
    }
}

/// The function around `source` (module doc). `locals`: the names, and whether each is a constant.
fn around(source: &str, locals: &[(&str, bool)], waiting: &[String]) -> String {
    let mut error = String::from("error");
    while holds(source, &error)
        || locals.iter().any(|(name, _)| holds(name, &error))
        || waiting.iter().any(|name| holds(name, &error))
    {
        error.push('_');
    }
    let (mut parameters, mut constants, mut names) = (String::new(), String::new(), String::new());
    for (i, &(name, is_constant)) in locals.iter().enumerate() {
        if is_constant {
            let _ = write!(parameters, "{error}{i},");
            let _ = write!(constants, "const {name}={error}{i};");
        } else {
            for list in [&mut parameters, &mut names] {
                list.push_str(name);
                list.push(',');
            }
        }
    }
    let mut text = format!("(function({parameters}){{{constants}try{{return[0,eval(");
    quote(&mut text, source);
    let _ = write!(
        text,
        "),{names}]}}catch({error}){{return[1,{error},{names}]}}"
    );
    for name in waiting {
        let _ = write!(text, "let {name};");
    }
    text.push_str("})");
    text
}

/// Whether `text` holds `name`. Not `str::contains`: with a second user of it with a string, the
/// scan of the text of each eval (`abi/script.rs`) is no longer inlined.
fn holds(text: &str, name: &str) -> bool {
    let mut parts = text.as_bytes().windows(name.len());
    parts.any(|part| part == name.as_bytes())
}

/// Appends `source` as a string literal.
fn quote(out: &mut String, source: &str) {
    out.push('"');
    for c in source.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_function_around_a_text() {
        let locals = [("a", false), ("k", true)];
        assert_eq!(
            around("a + \"\\n\"\n// error", &locals, &["b".into(), "c".into()]),
            "(function(a,error_1,){const k=error_1;\
             try{return[0,eval(\"a + \\\"\\\\n\\\"\\n// error\"),a,]}\
             catch(error_){return[1,error_,a,]}let b;let c;})"
        );
    }
}

//! Code made at run time (owner P3-EVAL-VM): [`Cx::evaluate_script`], and the steps that it,
//! `eval` (direct, `interp/slow/eval.rs`; indirect, `natives.rs`) and the `Function`
//! constructor family (`natives.rs`, `generator.rs`) share. ep9_vm has no edge to the front
//! end, so every one of them reaches it through the compiler hook (`IsolateConfig::compiler`,
//! C2).
//!
//! ```text
//! source text --source_text--> &str (shim text: lone surrogate = U+FDD0 + 4 hex digits, H05-Q3)
//!   --compile (hook; eval cache)--> VerifiedUnit | CompileFailure -> SyntaxError, RangeError,
//!                                                       "unsupported: <f>", internal error
//!                       no hook -> EvalError (O2)
//!   --load_entry--> LoadedUnit (Runtime::units, never freed) + a closure of function 0
//!   --Call--> direct eval: closure over the caller's current context (the receiver is not read)
//!             indirect eval, Function(): no context, this = the global this
//!             evaluate_script: no context, this = the global object (as Cx::run_script)
//! ```
//!
//! | Compile failure (D7) | Thrown |
//! |---|---|
//! | `Syntax(m)` | `SyntaxError: m` |
//! | `Range(m)` | `RangeError: m` |
//! | `Unsupported(f)` | `Error: not implemented in ep9 v0: unsupported: f` (never a SyntaxError: an `assert.throws(SyntaxError, ...)` test must not pass on a construct that is not built yet, W4-P3-FALSE-PASS) |
//! | `Internal(m)` | `Error: ep9 internal error: m` |
//! | no hook | `EvalError: code generation from strings is not available (no compiler hook)` (V8 throws an EvalError when code generation from strings is not allowed) |
//!
//! Every unit made here stays loaded until the isolate drops (`Runtime::units` only grows):
//! each eval or `Function()` call costs its unit (P3-EVAL-VM task 8), a hit of the eval cache too.

use ep9_bytecode::{CodeKind, EvalContext, FunctionCtorKind, VerifiedUnit};
use ep9_value::{JsResult, Throw};

use super::{Args, Cx, JsFunction, JsString, Local};
use crate::builtins::{self, IntrinsicId};
use crate::compiler::{CompileFailure, CompileResult, CompilerHooks};
use crate::eval_cache::{self, Compiled, EvalSite, Form, Key, calling_function};
use crate::frame::UNDEFINED;
use crate::runtime::{ErrorKind, Root};
use crate::string::{self, JsStr};
use crate::unit::{EvalPrivateName, EvalReceiver, FunctionInfo, LoadedUnit};
use crate::{kinds, object};

/// The message of the EvalError that eval, `Function()` and [`Cx::evaluate_script`] throw on
/// an isolate without compiler hooks (O2).
pub(crate) const NO_COMPILER: &str =
    "code generation from strings is not available (no compiler hook)";

/// The file name of eval units in stack traces and locations.
pub(crate) const EVAL_FILE: &str = "<eval>";

/// The file name of `Function()` units.
const FUNCTION_FILE: &str = "<anonymous>";

impl<'s> Cx<'s> {
    /// Runs `source` as a sloppy Script (ScriptEvaluation, §16.1.6) through the compiler hook
    /// `compile_script`: the unit is loaded as [`Cx::run_script`](crate::Cx::run_script)
    /// loads one, and runs with `this` = the global object. `file` names the unit in stack
    /// traces. The result is the value the script's entry function returns (the completion
    /// value if the hook compiles with `ep9_frontend::compile_script_with_completion`).
    ///
    /// # Errors
    ///
    /// A pending exception: an early error (`SyntaxError`), a compile limit (`RangeError`), a
    /// construct that is not built yet (the v0 not-implemented `Error`), `EvalError` on an
    /// isolate without compiler hooks, or whatever the script throws.
    pub fn evaluate_script(&mut self, source: &str, file: &str) -> JsResult<Local<'s>> {
        let unit = self.compile_with(None, |h| (h.compile_script)(source))?;
        let f = self.load_entry(unit, file, UNDEFINED, EvalReceiver::default(), Box::new([]));
        let global = self.global();
        self.call(f, global, &[])
    }

    /// The shim text of the string `s` for the hooks `compile_eval` and `compile_function`,
    /// which take `&str` (`shim_text`; H05-Q3). The front end decodes it (the lone-surrogate
    /// shim, 07-runtime.md §7). A Latin-1 string holds no lone surrogate and no U+FDD0.
    pub(crate) fn source_text(&mut self, s: Local<'s, JsString>) -> JsResult<String> {
        let b = string::flatten(self.cx, s.bits());
        let text = match string::view(self.cx, b) {
            JsStr::Latin1(bytes) => bytes.iter().map(|&c| char::from(c)).collect(),
            JsStr::Utf16(units) => shim_text(units),
        };
        // Every JS string has a shim text, so the v0 not-implemented Error for a lone
        // surrogate (D8) is gone. The function keeps its line count: H31 and other docs
        // cite lines below it.
        Ok(text)
    }

    /// Runs `compile` with the isolate's compiler hooks and turns a failure into the thrown
    /// error (see the module doc). First HostEnsureCanCompileStrings(`strings`) for eval and
    /// `Function()` (`host.rs`; it may throw); `None`, a host's own script, asks no hook.
    pub(crate) fn compile_with(
        &mut self,
        strings: Option<(&[String], &str, bool)>,
        compile: impl FnOnce(&CompilerHooks) -> CompileResult,
    ) -> JsResult<VerifiedUnit> {
        ensure_can_compile_strings(self, strings)?;
        let Some(hooks) = self.rt().compiler else {
            return Err(self.throw_error(ErrorKind::EvalError, NO_COMPILER));
        };
        compile(hooks).map_err(|f| self.throw_compile_failure(f))
    }

    fn throw_compile_failure(&mut self, f: CompileFailure) -> Throw {
        match f {
            CompileFailure::Syntax(m) => self.throw_error(ErrorKind::SyntaxError, &m),
            CompileFailure::Range(m) => self.throw_error(ErrorKind::RangeError, &m),
            CompileFailure::Unsupported(what) => {
                self.not_implemented(&format!("unsupported: {what}"))
            }
            CompileFailure::Internal(m) => {
                self.throw_error(ErrorKind::Error, &format!("ep9 internal error: {m}"))
            }
        }
    }

    /// Loads `unit` as [`Cx::run_script`](crate::Cx::run_script) does, with the
    /// receiver flags `receiver` and the caller's private names `private` (direct eval code;
    /// the default and empty for everything else), and
    /// returns a closure of its function 0 over `context` (undefined: no context). GC point
    /// (the unit's strings and constants, the closure).
    pub(crate) fn load_entry(
        &mut self,
        unit: VerifiedUnit,
        file: &str,
        context: u64,
        receiver: EvalReceiver,
        private: Box<[EvalPrivateName]>,
    ) -> Local<'s, JsFunction> {
        let rt = self.rt();
        let index = u32::try_from(rt.units.borrow().len()).expect("fewer than 2^32 units");
        let mut lu = LoadedUnit::load(rt, unit, file.to_string(), index);
        lu.eval_receiver = receiver;
        lu.eval_private = private;
        if lu.unit.header.code_kind == CodeKind::Eval {
            // The ScriptOrModule of the code that runs eval or `Function()` now: `import()`
            // in the new code and in its functions resolves from there (M3-P3).
            lu.script_or_module = Some(crate::module::eval_referrer(rt, context));
        }
        let entry: *const FunctionInfo = &lu.infos[0];
        rt.units.borrow_mut().push(lu);
        Self::local(object::new_function(rt, entry, context))
    }

    /// PerformEval (§19.2.1.1) of direct eval code with the caller's `ctx`: compiles `source`
    /// (through the eval cache, keyed with the call `site`) and returns a closure of the unit's
    /// function 0 over `site.context`, the caller's current context (`interp/slow/eval.rs`).
    /// The unit keeps the receiver flags of `ctx` for the direct evals inside it, and
    /// `private`, where the caller's private names are (CX2-E9-1). GC point.
    pub(crate) fn direct_eval(
        &mut self,
        source: Local<'s, JsString>,
        ctx: &EvalContext,
        site: EvalSite,
        private: Box<[EvalPrivateName]>,
    ) -> JsResult<Local<'s, JsFunction>> {
        let text = self.source_text(source)?;
        let c = self.compile_eval_cached(&text, ctx, Some(&site))?;
        Ok(self.load_kept(c, EVAL_FILE, site.context, EvalReceiver::of(ctx), private))
    }

    /// PerformEval (§19.2.1.1) of indirect eval code: `x` is the argument of `%eval%`. A value
    /// that is not a string comes back unchanged (step 2). The code runs as global code: no
    /// context, `this` = the global this, every [`EvalContext`] flag false (steps 4-8); its
    /// sloppy `var` and function declarations become configurable global properties
    /// (`DeclareEvalVar` / `DeclareEvalFunction`, M2-P2-EVAL-SCOPE).
    pub(crate) fn indirect_eval(&mut self, x: Local<'s>) -> JsResult<Local<'s>> {
        let Some(s) = x.as_string() else {
            return Ok(x);
        };
        let text = self.source_text(s)?;
        let ctx = EvalContext::default();
        // Through the eval cache (`eval_cache.rs`): no call site, the default context.
        let unit = self.compile_eval_cached(&text, &ctx, None)?;
        let f = self.load_kept(
            unit,
            EVAL_FILE,
            UNDEFINED,
            EvalReceiver::default(),
            Box::new([]),
        );
        let this: Local<'s> = Self::local(self.cx.global_this);
        self.call(f, this, &[])
    }

    /// CreateDynamicFunction (§20.2.1.1.1) for the constructor `args.callee()` and
    /// `new_target` (undefined for a `[[Call]]`).
    ///
    /// ```text
    /// ToString of each parameter argument, then of the body (the last argument, or "")
    /// HostEnsureCanCompileStrings(params, body, false)     before any parse (host.rs; may throw)
    /// compile_function(kind, params joined by ",", body)    the FNCTOR unit contract (D8):
    ///   a CodeKind::Eval unit whose function 0 returns the new closure
    /// GetPrototypeFromConstructor(newTarget, fallback)      step 27 (a proxy trap may run)
    /// function 0: no context, this = the global this        the closure is over the global env
    /// F.[[Prototype]] = proto
    /// ```
    ///
    /// `kind` is `Normal` (`%Function%`) or `Generator` (`%GeneratorFunction%`); the async
    /// kinds answer `unsupported` through the hook until month 3.
    pub(crate) fn create_dynamic_function(
        &mut self,
        args: Args<'s>,
        new_target: Local<'s>,
        kind: FunctionCtorKind,
    ) -> JsResult<Local<'s>> {
        let constructor = args.callee();
        let new_target = match new_target.as_object() {
            Some(nt) => nt,
            None => constructor.into(),
        };
        let n = args.len();
        let mut strings = Vec::with_capacity(n);
        for i in 0..n {
            let p = self.to_string(args.get(i))?;
            strings.push(self.source_text(p)?);
        }
        let body = strings.pop().unwrap_or_default();
        let params = strings.join(",");
        // Through the eval cache (`eval_cache.rs`): a hit loads a copy of the unit of the same
        // kind, parameters and body, made in this realm from the same script.
        let unit = self.compile_function_cached(kind, &strings, &params, &body)?;
        let fallback = match kind {
            FunctionCtorKind::Generator => IntrinsicId::GeneratorFunctionPrototype,
            // §20.2.1.1.1 step 6: fallbackProto of kind async generator is
            // %AsyncGeneratorFunction.prototype%.
            FunctionCtorKind::AsyncGenerator => IntrinsicId::AsyncGeneratorFunctionPrototype,
            // §20.2.1.1.1 step 5: fallbackProto of kind async is %AsyncFunction.prototype%.
            FunctionCtorKind::Async => IntrinsicId::AsyncFunctionPrototype,
            FunctionCtorKind::Normal => IntrinsicId::FunctionPrototype,
        };
        let proto = self.get_prototype_from_constructor(new_target, fallback)?;
        let entry = self.load_kept(
            unit,
            FUNCTION_FILE,
            UNDEFINED,
            EvalReceiver::default(),
            Box::new([]),
        );
        let this: Local<'s> = Self::local(self.cx.global_this);
        let f = self.call(entry, this, &[])?;
        let Some(fo) = f.as_function() else {
            return Err(self.throw_error(
                ErrorKind::Error,
                "ep9 internal error: the Function() unit did not return a function",
            ));
        };
        if object::proto_of(fo.bits()) != proto.bits() {
            self.set_prototype_of(fo, proto)?;
        }
        Ok(fo.into())
    }

    /// `%eval%` of this realm (undefined if no table made it).
    pub(crate) fn eval_intrinsic(&self) -> u64 {
        let v = builtins::intrinsic(self.rt(), IntrinsicId::Eval);
        debug_assert!(v == UNDEFINED || kinds::is_object(v));
        v
    }

    /// The unit of eval code `text` compiled with `ctx`, through the eval cache
    /// ([`Cx::compile_cached`]): `site` is the call site of a direct eval, `None` for an
    /// indirect eval. With the unit's lone surrogates ([`lone_units`] of `[text]`). GC point.
    pub(crate) fn compile_eval_cached<'a>(
        &mut self,
        text: &'a str,
        ctx: &'a EvalContext,
        site: Option<&EvalSite>,
    ) -> JsResult<Compiled<'a>> {
        let form = match site {
            Some(s) => Form::Direct {
                ctx,
                function: calling_function(s.function),
                position: s.position,
            },
            None => Form::Indirect,
        };
        let strings: (&[String], &str, bool) = (&[], text, site.is_some());
        let mut c = self.compile_cached(strings, form, text, |h| (h.compile_eval)(text, ctx))?;
        c.lone = lone_units(c.unit.source.as_deref(), &[text]);
        Ok(c)
    }

    /// The unit of a `Function()` body of `kind` (CreateDynamicFunction), through the eval
    /// cache ([`Cx::compile_cached`]): `strings` are the parameter shim texts, `params` them
    /// joined by `,`. With the unit's lone surrogates ([`lone_units`] of `[params, body]`). GC
    /// point.
    pub(crate) fn compile_function_cached<'a>(
        &mut self,
        kind: FunctionCtorKind,
        strings: &[String],
        params: &'a str,
        body: &'a str,
    ) -> JsResult<Compiled<'a>> {
        let form = Form::Function { kind, params };
        let mut c = self.compile_cached((strings, body, false), form, body, |h| {
            (h.compile_function)(kind, params, body)
        })?;
        c.lone = lone_units(c.unit.source.as_deref(), &[params, body]);
        Ok(c)
    }

    /// [`Cx::compile_with`] (the one compile point: HostEnsureCanCompileStrings, then the
    /// hooks) with the eval cache (`eval_cache.rs`) in front of the compiler hook:
    ///
    /// ```text
    /// HostEnsureCanCompileStrings(strings)    every call (MC-w26-7: a hit too); may throw
    /// no compiler hooks                       EvalError (O2)
    /// human fast paths off                    compile, keep nothing (the steps of the base)
    /// a hit                                   a copy of the kept unit; no hook call
    /// a miss                                  compile (a failure throws, never kept); the
    ///                                         result carries the borrowed key: no copy yet
    /// ```
    ///
    /// The key: `form` and `text`, the current realm (read after the host hook), the script
    /// (the calling function's unit for a direct eval, else the nearest bytecode frame's
    /// unit) and the address of the hook. The key borrows `form` and `text`; the cache copies
    /// it only to keep it, in [`Cx::load_kept`]. GC point (the host hook).
    fn compile_cached<'a>(
        &mut self,
        strings: (&[String], &str, bool),
        form: Form<'a>,
        text: &'a str,
        compile: impl FnOnce(&CompilerHooks) -> CompileResult,
    ) -> JsResult<Compiled<'a>> {
        let rt = self.rt();
        let mut keep = None;
        let unit = self.compile_with(Some(strings), |hooks| {
            if !crate::call::human_fast_paths(rt) {
                return compile(hooks);
            }
            let (hook, script) = match form {
                Form::Direct { function, .. } => (hooks.compile_eval as usize, function.0),
                Form::Indirect => (hooks.compile_eval as usize, eval_cache::nearest_script(rt)),
                Form::Function { .. } => (
                    hooks.compile_function as usize,
                    eval_cache::nearest_script(rt),
                ),
            };
            let key = Key::new(form, text, rt.root(Root::Realm), script, hook);
            if let Some(unit) = eval_cache::get(rt, &key) {
                return Ok(unit);
            }
            let unit = compile(hooks)?;
            keep = Some(key);
            Ok(unit)
        })?;
        Ok(Compiled {
            unit,
            keep,
            lone: Box::default(),
        })
    }

    /// [`Cx::load_entry`] of a [`Compiled`]; after a miss, the eval cache keeps a copy of the
    /// key with the new unit's index (no copy of a key over its entry bound). For `Function()`
    /// this runs after the `newTarget.prototype` lookup, so no copy is held across it. The new
    /// unit keeps the lone surrogates of `compiled` (`LoadedUnit::lone`, SHIM-TOSTRING), for
    /// `Function.prototype.toString`. GC point (the load).
    pub(crate) fn load_kept(
        &mut self,
        compiled: Compiled<'_>,
        file: &str,
        context: u64,
        receiver: EvalReceiver,
        private: Box<[EvalPrivateName]>,
    ) -> Local<'s, JsFunction> {
        let f = self.load_entry(compiled.unit, file, context, receiver, private);
        if let Some(u) = object::function_info(f.bits()).loaded_unit() {
            // Set once: the unit is new (`load_entry`), and nothing else sets the cell.
            if !compiled.lone.is_empty() {
                let _ = u.lone.set(compiled.lone);
            }
            if let Some(key) = compiled.keep {
                eval_cache::keep(self.rt(), &key, u.index);
            }
        }
        f
    }
}

/// The shim text of the WTF-16 string `units` (the form of `ep9_frontend::eval_source_text`,
/// H05-Q3): a lone surrogate becomes U+FDD0 and its 4 lower-case hex digits, U+FDD0 becomes
/// U+FDD0 U+FDD0, and every other code point stays.
fn shim_text(units: &[u16]) -> String {
    use std::fmt::Write as _;
    const ESC: char = '\u{FDD0}';
    let mut out = String::with_capacity(units.len());
    for c in char::decode_utf16(units.iter().copied()) {
        match c {
            Ok(ESC) => {
                out.push(ESC);
                out.push(ESC);
            }
            Ok(c) => out.push(c),
            Err(lone) => {
                out.push(ESC);
                // Writing to a String cannot fail.
                let _ = write!(out, "{:04x}", lone.unpaired_surrogate());
            }
        }
    }
    out
}

/// HostEnsureCanCompileStrings (`host.rs`) with the text of the JS strings, not their shim
/// text ([`shim_text`], which `Cx::source_text` gives the compiler hooks): a real U+FDD0 is
/// itself again, and a lone surrogate is U+FFFD (a `&str` cannot hold it). The strings are
/// copied only when one holds U+FDD0. Out of `compile_with`, so its line count stays (H31
/// and other docs cite lines below it).
fn ensure_can_compile_strings(
    cx: &mut Cx<'_>,
    strings: Option<(&[String], &str, bool)>,
) -> JsResult<()> {
    let shown;
    let strings = match strings {
        Some((p, b, d)) if b.contains(SHIM_ESC) || p.iter().any(|s| s.contains(SHIM_ESC)) => {
            shown = (
                p.iter().map(|s| host_text(s)).collect::<Vec<_>>(),
                host_text(b),
            );
            Some((&shown.0[..], &shown.1[..], d))
        }
        s => s,
    };
    crate::host::ensure_can_compile_strings(cx, strings)
}

/// The escape char of the shim text ([`shim_text`]).
const SHIM_ESC: char = '\u{FDD0}';

/// The text that the HostEnsureCanCompileStrings hook gets for the shim text `shim`
/// ([`shim_text`]): U+FDD0 U+FDD0 is U+FDD0 again, and U+FDD0 with 4 hex digits (a lone
/// surrogate) is U+FFFD. Every other char stays.
fn host_text(shim: &str) -> String {
    let mut out = String::with_capacity(shim.len());
    let mut it = shim.chars();
    while let Some(c) = it.next() {
        if c != SHIM_ESC {
            out.push(c);
        } else if it.clone().next() == Some(SHIM_ESC) {
            it.next();
            out.push(SHIM_ESC);
        } else {
            // A lone surrogate: skip its 4 hex digits.
            for _ in 0..4 {
                it.next();
            }
            out.push(char::REPLACEMENT_CHARACTER);
        }
    }
    out
}

/// The lone surrogates of a unit that a compiler hook made from the shim texts `inputs`
/// (SHIM-TOSTRING; 07-runtime.md §7, the VM part; H05-Q3): eval code `[text]`, a `Function()`
/// body `[params, body]`. `source` is the unit source: for ep9_frontend the decoded text, with
/// U+FFFD for each lone surrogate (H05 A2). `Cx::function_source_text` puts the code units
/// back.
///
/// ```text
/// no input holds SHIM_ESC                   -> []   (one scan per input; most texts)
/// marks: the inputs in order; a real U+FFFD -> None, SHIM_ESC + 4 hex digits -> Some(unit),
///        SHIM_ESC SHIM_ESC -> no mark
/// no source, or no Some mark                -> []
/// the U+FFFD of source, in order: as many as marks?
///   no                                      -> []   (a hook that does not decode: U+FFFD stays)
///   yes                                     -> the k-th U+FFFD gets the k-th mark; the Some
///                                              marks give [LoneUnit { at, unit }], sorted
/// ```
///
/// Why the k-th U+FFFD is the k-th mark: ep9_frontend's decoder puts one U+FFFD at each lone
/// surrogate and keeps each real U+FFFD (surrogate.rs S3, S4), and the `Function()` wrapper
/// text around `params` and `body` is ASCII (the ep9_frontend test
/// `shim_unit_source_has_fffd_at_each_lone_surrogate_in_order`). [`shim_text`] made the
/// inputs, so each SHIM_ESC + 4 hex digits is a lone surrogate, and two of them never pair:
/// the encoder escapes only unpaired units, and the parts are joined by `,` and ASCII text.
fn lone_units(source: Option<&str>, inputs: &[&str]) -> Box<[crate::unit::LoneUnit]> {
    if !inputs.iter().any(|t| t.contains(SHIM_ESC)) {
        return Box::default();
    }
    let Some(source) = source else {
        return Box::default();
    };
    let mut marks: Vec<Option<u16>> = Vec::new();
    for text in inputs {
        let mut rest = *text;
        while let Some(i) = rest.find([char::REPLACEMENT_CHARACTER, SHIM_ESC]) {
            let tail = &rest[i..];
            if let Some(after) = tail.strip_prefix(char::REPLACEMENT_CHARACTER) {
                marks.push(None);
                rest = after;
                continue;
            }
            let after = &tail[SHIM_ESC.len_utf8()..];
            if let Some(after_esc) = after.strip_prefix(SHIM_ESC) {
                rest = after_esc;
            } else if let Some(u) = escaped_surrogate(after) {
                marks.push(Some(u));
                rest = &after[4..];
            } else {
                // A real U+FDD0 (the decoder's S3); `shim_text` never writes one alone.
                rest = after;
            }
        }
    }
    if marks.iter().all(Option::is_none) {
        return Box::default();
    }
    let fffd = source.match_indices(char::REPLACEMENT_CHARACTER);
    if fffd.clone().count() != marks.len() {
        return Box::default();
    }
    fffd.zip(marks)
        .filter_map(|((at, _), m)| {
            Some(crate::unit::LoneUnit {
                at: u32::try_from(at).ok()?,
                unit: m?,
            })
        })
        .collect()
}

/// The surrogate code unit of the 4 lower-case hex digits at the start of `s` (the form of
/// [`shim_text`]).
fn escaped_surrogate(s: &str) -> Option<u16> {
    let digits = s.get(..4)?;
    if !digits
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let u = u16::from_str_radix(digits, 16).ok()?;
    (0xD800..=0xDFFF).contains(&u).then_some(u)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unit::{LoneUnit, lone_in, with_lone_units};

    /// The parse text of the WTF-16 `units` as ep9_frontend's decoder gives it: U+FFFD for
    /// each lone surrogate.
    fn decoded(units: &[u16]) -> String {
        String::from_utf16_lossy(units)
    }

    /// The lone surrogates of `units` at the byte offsets of their U+FFFD in `decoded(units)`,
    /// moved by `base`.
    fn want(units: &[u16], base: usize) -> Vec<LoneUnit> {
        let mut out = Vec::new();
        let mut at = base;
        for c in char::decode_utf16(units.iter().copied()) {
            match c {
                Ok(c) => at += c.len_utf8(),
                Err(e) => {
                    out.push(LoneUnit {
                        at: at as u32,
                        unit: e.unpaired_surrogate(),
                    });
                    at += 3;
                }
            }
        }
        out
    }

    fn wtf16(parts: &[&[u16]]) -> Vec<u16> {
        parts.concat()
    }

    fn t(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// Eval code: each lone surrogate gets its entry; a real U+FFFD keeps the order but gives
    /// none; a real U+FDD0 (ESC ESC) before hex digits, a pair and other text give none.
    #[test]
    fn lone_units_of_eval_text() {
        let units = wtf16(&[
            &t("// "),
            &[0xD800],
            &t(" \u{FFFD} \u{1F600} "),
            &[0xDC00],
            &t("\nvar s = '\u{FDD0}d800"),
            &[0xDBFF],
            &t("', r = /"),
            &[0xDFFF, 0xD801],
            &t("/;"),
        ]);
        let shim = shim_text(&units);
        let source = decoded(&units);
        let got = lone_units(Some(&source), &[&shim]);
        assert_eq!(&got[..], &want(&units, 0)[..]);
        assert_eq!(got.len(), 5);
        // The code units come back for the whole text.
        assert_eq!(with_lone_units(&source, 0, &got), units);
    }

    /// `Function()`: the inputs `[params, body]`, the unit source the wrapper text around them.
    #[test]
    fn lone_units_of_a_function_body() {
        let params = wtf16(&[&t("a = '"), &[0xD800], &t("\u{FFFD}',b")]);
        let body = wtf16(&[&t("return '"), &[0xDC38], &t("' + `\u{FDD0}`")]);
        let (sp, sb) = (shim_text(&params), shim_text(&body));
        let head = "(function anonymous(";
        let mid = "\n) {\n";
        let source = format!("{head}{}{mid}{}\n}})", decoded(&params), decoded(&body));
        let got = lone_units(Some(&source), &[&sp, &sb]);
        let mut w = want(&params, head.len());
        let body_at = head.len() + decoded(&params).len() + mid.len();
        w.extend(want(&body, body_at));
        assert_eq!(&got[..], &w[..]);
        assert_eq!(got.len(), 2);
        // The CreateDynamicFunction sourceText (the range of function 1): its code units.
        let start = 1;
        let end = source.len() - 1;
        let lone = lone_in(&got, start as u32, end as u32);
        let mut real = t("function anonymous(");
        real.extend(&params);
        real.extend(t(mid));
        real.extend(&body);
        real.extend(t("\n}"));
        assert_eq!(
            with_lone_units(&source[start..end], start as u32, lone),
            real
        );
    }

    /// No list: no ESC in the inputs (a real U+FFFD only), only ESC ESC, no source, and a
    /// count that differs (a hook that does not decode keeps the shim text as its source, or
    /// adds a U+FFFD).
    #[test]
    fn lone_units_none() {
        let real = "var a = '\u{FFFD}';";
        assert!(lone_units(Some(real), &[real]).is_empty());
        let fdd0 = shim_text(&t("'\u{FDD0}d800'"));
        assert!(fdd0.contains(SHIM_ESC));
        assert!(lone_units(Some("'\u{FDD0}d800'"), &[&fdd0]).is_empty());
        let units = wtf16(&[&t("'"), &[0xD800], &t("'")]);
        let shim = shim_text(&units);
        assert!(lone_units(None, &[&shim]).is_empty());
        assert!(lone_units(Some(&shim), &[&shim]).is_empty());
        let extra = format!("{}\u{FFFD}", decoded(&units));
        assert!(lone_units(Some(&extra), &[&shim]).is_empty());
        assert_eq!(lone_units(Some(&decoded(&units)), &[&shim]).len(), 1);
    }

    /// `lone_in` and `with_lone_units` on a range that starts after some lone surrogates and
    /// ends before others, and on a range with none.
    #[test]
    fn with_lone_units_on_a_range() {
        let units = wtf16(&[
            &[0xD800],
            &t("ab"),
            &[0xDC00],
            &t("\u{1F600}c"),
            &[0xDBFF],
            &t("\u{FFFD}d"),
            &[0xDFFF],
        ]);
        let source = decoded(&units);
        let all = lone_units(Some(&source), &[&shim_text(&units)]);
        assert_eq!(all.len(), 4);
        // "ab" + DC00 + U+1F600 + "c" + DBFF + real U+FFFD + "d": bytes 3.. up to the last U+FFFD.
        let start = 3u32;
        let end = (source.len() - 3) as u32;
        let lone = lone_in(&all, start, end);
        assert_eq!(lone.len(), 2);
        let got = with_lone_units(&source[start as usize..end as usize], start, lone);
        assert_eq!(got, units[1..units.len() - 1]);
        // "ab": no lone surrogate in the range.
        assert!(lone_in(&all, 3, 5).is_empty());
        assert_eq!(with_lone_units(&source[3..5], 3, &[]), t("ab"));
        // An entry that does not name a U+FFFD of the text changes nothing.
        let stray = [LoneUnit {
            at: 4,
            unit: 0xD800,
        }];
        assert_eq!(with_lone_units(&source[3..5], 3, &stray), t("ab"));
    }
}

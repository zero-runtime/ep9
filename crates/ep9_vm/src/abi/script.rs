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

use std::rc::Rc;

use ep9_bytecode::{
    CodeKind, EvalContext, FunctionCtorKind, SourceText, VerifiedUnit, with_shared_text,
};
use ep9_value::{JsResult, Throw};

use super::{Args, Cx, JsFunction, JsString, Local};
use crate::builtins::{self, IntrinsicId};
use crate::compiler::{CompileFailure, CompileResult, CompilerHooks, LazyCompileResult};
use crate::eval_cache::{self, Compiled, EvalSite, Form, Key, calling_function};
use crate::eval_text::EvalText;
use crate::frame::{HOLE, UNDEFINED};
use crate::runtime::{ErrorKind, Root};
use crate::string::{self, JsStr, MAX_STRING_LENGTH};
use crate::unit::{EvalPrivateName, EvalReceiver, FunctionInfo, LoadedUnit};
use crate::{kinds, object};

/// The message of the EvalError that eval, `Function()` and [`Cx::evaluate_script`] throw on
/// an isolate without compiler hooks (O2).
pub(crate) const NO_COMPILER: &str =
    "code generation from strings is not available (no compiler hook)";

/// The file name of eval units in stack traces and locations.
pub(crate) const EVAL_FILE: &str = "<eval>";

/// The file name of `Function()` units.
pub(crate) const FUNCTION_FILE: &str = "<anonymous>";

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
            JsStr::Latin1(bytes) => latin1_text(bytes),
            JsStr::Utf16(units) => shim_text(units),
        };
        // Every JS string has a shim text, so the v0 not-implemented Error for a lone
        // surrogate (D8) is gone. The function keeps its line count: H31 and other docs
        // cite lines below it.
        Ok(text)
    }

    /// [`Cx::source_text`] of an eval, as the object that its unit keeps (`with_shared_text`): the
    /// bytes of a long string itself (`eval_text.rs`), else a copy.
    pub(crate) fn eval_text(&mut self, s: Local<'s, JsString>) -> JsResult<EvalText> {
        let b = string::flatten(self.cx, s.bits());
        if let Some(lent) = EvalText::lent(b) {
            return Ok(lent);
        }
        if let JsStr::Latin1(bytes) = string::view(self.cx, b)
            && bytes.is_ascii()
            && let Ok(text) = str::from_utf8(bytes)
        {
            return Ok(EvalText::own(text));
        }
        self.source_text(s).map(EvalText::own)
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
    #[inline(always)]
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
            lu.script_or_module = Some(Rc::new(crate::module::eval_referrer(rt, context)));
            if rt.stack_api.is_on() {
                lu.origin.set(crate::stack_frames::caller(rt));
            }
        }
        let entry: *const FunctionInfo = &lu.infos[0];
        rt.units.borrow_mut().push(lu);
        crate::debug::unit_loaded(rt);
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
        // With a debugger: the condition of a breakpoint compiles once.
        if crate::debug::is_attached(self.rt()) {
            return crate::debug::direct_eval(self, source, ctx, site, private);
        }
        let text = self.eval_text(source)?;
        let c = self.compile_eval_cached(&text.text, ctx, Some(&site))?;
        let f = self.load_kept(c, EVAL_FILE, site.context, EvalReceiver::of(ctx), private);
        self.keep_text(f, text);
        Ok(f)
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
        let text = self.eval_text(s)?;
        let ctx = EvalContext::default();
        // Through the eval cache (`eval_cache.rs`): no call site, the default context.
        let unit = self.compile_eval_cached(&text.text, &ctx, None)?;
        let f = self.load_kept(
            unit,
            EVAL_FILE,
            UNDEFINED,
            EvalReceiver::default(),
            Box::new([]),
        );
        self.keep_text(f, text);
        let this: Local<'s> = Self::local(self.cx.global_this);
        self.call(f, this, &[])
    }

    /// The unit of `f`, which was loaded from `text`, keeps the string that lent it (`eval_text.rs`).
    pub(crate) fn keep_text(&self, f: Local<'s, JsFunction>, text: EvalText) {
        if let Some(u) = object::function_info(f.bits()).loaded_unit() {
            text.keep_in(self.rt(), u);
        }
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
        // The length of the source text of step 14 (`compile_function_cached` has its pieces): above the
        // longest string it is a RangeError, after the last ToString. A text that is too long gets no copy.
        let mut units = "( anonymous(\n) {\n\n})".len() + kind.prefix().len();
        for i in 0..n {
            let p = self.to_string(args.get(i))?;
            units += self.string_len(p) + usize::from(i + 2 < n);
            if units <= MAX_STRING_LENGTH {
                strings.push(self.source_text(p)?);
            }
        }
        if units > MAX_STRING_LENGTH {
            return Err(self.throw_range_error("Invalid string length"));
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
    /// indirect eval. With the unit's lone surrogates ([`lone_units`]: the unit source must be
    /// `text` decoded). GC point.
    pub(crate) fn compile_eval_cached<'a>(
        &mut self,
        text: &'a SourceText,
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
        let pieces = [Piece::Shim(text)];
        // A text with no U+FDD0 has no lone surrogate.
        let plain = text.is_ascii() || !text.contains(SHIM_ESC);
        let pieces: &[Piece<'_>] = if plain { &[] } else { &pieces };
        // A1 EVAL-LAZY: the lazy hook, if the isolate has one and the text has no U+FDD0.
        let lazy = crate::host::lazy_eval_hooks(self.rt())
            .filter(|_| plain)
            .map(|h| {
                let compile = move || with_shared_text(text, || (h.compile_eval)(text, ctx));
                (h.compile_eval as usize, compile)
            });
        let lazy = lazy
            .as_ref()
            .map(|(a, f)| (*a, f as &dyn Fn() -> LazyCompileResult));
        self.compile_cached(strings, form, text, pieces, lazy, |h| {
            with_shared_text(text, || (h.compile_eval)(text, ctx))
        })
    }

    /// The unit of a `Function()` body of `kind` (CreateDynamicFunction), through the eval
    /// cache ([`Cx::compile_cached`]): `strings` are the parameter shim texts, `params` them
    /// joined by `,`. With the unit's lone surrogates ([`lone_units`]: the unit source must be
    /// ep9_frontend's text (c), `(<prefix> anonymous(` `params` `\n) {\n` `body` `\n})` with
    /// both parts decoded; function_ctor.rs F4). GC point.
    pub(crate) fn compile_function_cached<'a>(
        &mut self,
        kind: FunctionCtorKind,
        strings: &[String],
        params: &'a str,
        body: &'a str,
    ) -> JsResult<Compiled<'a>> {
        let form = Form::Function { kind, params };
        let pieces = [
            Piece::Glue("("),
            Piece::Glue(kind.prefix()),
            Piece::Glue(" anonymous("),
            Piece::Shim(params),
            Piece::Glue("\n) {\n"),
            Piece::Shim(body),
            Piece::Glue("\n})"),
        ];
        // A1 EVAL-LAZY: the lazy hook, if the isolate has one with `compile_function` and
        // neither text has U+FDD0.
        let lazy = crate::host::lazy_eval_hooks(self.rt())
            .and_then(|h| h.compile_function)
            .filter(|_| !params.contains(SHIM_ESC) && !body.contains(SHIM_ESC))
            .map(|c| (c as usize, move || c(kind, params, body)));
        let lazy = lazy
            .as_ref()
            .map(|(a, f)| (*a, f as &dyn Fn() -> LazyCompileResult));
        self.compile_cached((strings, body, false), form, body, &pieces, lazy, |h| {
            (h.compile_function)(kind, params, body)
        })
    }

    /// [`Cx::compile_with`] (the one compile point: HostEnsureCanCompileStrings, then the
    /// hooks) with the eval cache (`eval_cache.rs`) in front of the compiler hook:
    ///
    /// ```text
    /// HostEnsureCanCompileStrings(strings)    every call (MC-w26-7: a hit too); may throw
    /// no compiler hooks                       EvalError (O2)
    /// human fast paths off                    compile, keep nothing (the steps of the base)
    /// a hit                                   a copy of the kept unit; no hook call; the kept
    ///                                         unit's lone-surrogate list, shared (no copy)
    /// a miss                                  compile (a failure throws, never kept); the
    ///                                         result carries the borrowed key: no copy yet
    /// ```
    ///
    /// The key: `form` and `text`, the current realm (read after the host hook), the script
    /// (the calling function's unit for a direct eval, else the nearest bytecode frame's
    /// unit) and the address of the hook. The key borrows `form` and `text`; the cache copies
    /// it only to keep it, in [`Cx::load_kept`]. Not a hit: the lone surrogates are
    /// [`lone_units`] of `pieces` (SHIM-TOSTRING). A hit shares the list of the kept unit:
    /// the key holds `form` and `text`, so the pieces and the unit are the same (Codex r1 C2:
    /// before, each hit kept a new list for the isolate's life). GC point (the host hook).
    ///
    /// (A1 EVAL-LAZY) `lazy`: the address and the call of the isolate's lazy hook
    /// for this input (`None`: off, or a text with U+FDD0). With it, the hook part of the key
    /// is the lazy hook's address and the lazy hook compiles; a unit it marks `lazy`, or a
    /// hit on a kept lazy unit, gives `Compiled::lazy` (the record, `lazy_eval.rs`).
    fn compile_cached<'a>(
        &mut self,
        strings: (&[String], &str, bool),
        form: Form<'a>,
        text: &'a str,
        pieces: &[Piece<'_>],
        lazy: Option<(usize, &dyn Fn() -> LazyCompileResult)>,
        compile: impl FnOnce(&CompilerHooks) -> CompileResult,
    ) -> JsResult<Compiled<'a>> {
        use crate::lazy_eval::{LazyInput, LazyRecord};
        let rt = self.rt();
        let mut keep = None;
        let mut hit = None;
        // The realm and script parts of the key of a lazy unit.
        let mut lazy_at: Option<(u64, u32)> = None;
        let unit = self.compile_with(Some(strings), |hooks| {
            let script = || match form {
                Form::Direct { function, .. } => function.0,
                Form::Indirect | Form::Function { .. } => eval_cache::nearest_script(rt),
            };
            // The lazy hook's unit, and the record's place when it is lazy.
            let run = |at: &mut Option<(u64, u32)>, place: (u64, u32)| match lazy {
                Some((_, f)) => f().map(|r| {
                    if r.lazy {
                        *at = Some(place);
                    }
                    r.unit
                }),
                None => compile(hooks),
            };
            if !crate::call::human_fast_paths(rt) {
                return run(&mut lazy_at, (rt.root(Root::Realm), script()));
            }
            let hook = match (lazy, form) {
                (Some((a, _)), _) => a,
                (None, Form::Direct { .. } | Form::Indirect) => hooks.compile_eval as usize,
                (None, Form::Function { .. }) => hooks.compile_function as usize,
            };
            let (realm, script) = (rt.root(Root::Realm), script());
            let key = Key::new(form, text, realm, script, hook);
            if let Some(found) = eval_cache::get(rt, &key) {
                if found.reuse.is_some() {
                    lazy_at = Some((realm, script));
                }
                hit = Some((found.lone, found.reuse));
                return Ok(found.unit);
            }
            let unit = run(&mut lazy_at, (realm, script))?;
            keep = Some(key);
            Ok(unit)
        })?;
        let (lone, reuse) = match hit {
            Some(hit) => hit,
            None => (lone_units(unit.source.as_deref(), pieces), None),
        };
        let lazy = lazy_at.map(|key| {
            let (input, ctx) = match form {
                Form::Direct {
                    ctx,
                    function,
                    position,
                } => (LazyInput::Direct { function, position }, ctx.clone()),
                Form::Indirect => (LazyInput::Indirect, EvalContext::default()),
                Form::Function { kind, params } => (
                    LazyInput::Function {
                        kind,
                        params: params.into(),
                        body: text.into(),
                    },
                    EvalContext::default(),
                ),
            };
            LazyRecord::new(input, ctx, key, unit.functions.len(), reuse)
        });
        Ok(Compiled {
            unit,
            keep,
            lone,
            lazy,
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
            if let Some(lone) = compiled.lone {
                let _ = u.lone.set(lone);
            }
            // A1 EVAL-LAZY: a lazy unit's stubs get the LAZY kind before function 0 runs, so
            // before any closure of them exists (`lazy_eval.rs` Z1).
            if let Some(rec) = compiled.lazy {
                crate::lazy_eval::mark_stubs(u, 1);
                let _ = u.lazy.set(Box::new(rec));
            }
            if let Some(key) = compiled.keep {
                eval_cache::keep(self.rt(), &key, u.index);
            }
        }
        f
    }

    /// Loads `unit` and runs it as [`Cx::run_script`](crate::Cx::run_script) does, for a unit
    /// that the host compiled from the JS string `code_units` (UTF-16 code units; it may hold
    /// a lone surrogate, which no `&str` can hold). `file` names the unit in stack traces. The
    /// completion value comes back; a throw is the pending exception (`Err`).
    ///
    /// (SHIM-EVALSCRIPT-TOSTRING; H05-Q3, 07-runtime.md §7) A Script unit keeps the lone
    /// surrogates of `code_units` (`LoadedUnit::lone`), so [`Cx::function_source_text`] of a
    /// function it makes gives their code units, as for eval code. The list is kept only when
    /// the unit source is `code_units` decoded as ep9_frontend decodes a shim text: U+FFFD for
    /// each lone surrogate, every other code unit as it is (`lone_units`). That is the unit of
    /// `ep9_frontend::compile_shim_script_with_completion` of
    /// `ep9_frontend::eval_source_text(code_units)`. The check cannot tell a lone surrogate from
    /// a real U+FFFD at the same place: the unit holds only the decoded text, and in a comment
    /// both texts give the same unit. So pass the code units that the unit was compiled from.
    /// In every other case (no lone surrogate, another source, a unit that is not a Script)
    /// this is `run_script` itself, with no list (Codex r1 C2 of SHIM-EVALSCRIPT-TOSTRING: an
    /// Eval unit gets no `import()` referrer here either). The test262 runner's
    /// `$262.evalScript` of a text with a lone surrogate calls it. GC point.
    ///
    /// # Errors
    ///
    /// Whatever the code throws.
    pub fn run_script_from_code_units(
        &mut self,
        unit: VerifiedUnit,
        file: &str,
        code_units: &[u16],
    ) -> JsResult<Local<'s>> {
        let lone = if unit.header.code_kind == CodeKind::Script
            && char::decode_utf16(code_units.iter().copied()).any(|c| c.is_err())
        {
            let shim = shim_text(code_units);
            lone_units(unit.source.as_deref(), &[Piece::Shim(&shim)])
        } else {
            None
        };
        let Some(lone) = lone else {
            return self.run_script(unit, file);
        };
        // A Script unit: `load_entry` sets what `run_unit` sets (no receiver flags, no private
        // names, no referrer), and `load_kept` adds the list.
        let compiled = Compiled {
            unit,
            keep: None,
            lone: Some(lone),
            lazy: None,
        };
        let f = self.load_kept(
            compiled,
            file,
            UNDEFINED,
            EvalReceiver::default(),
            Box::new([]),
        );
        let this = self.rt().global();
        let b = crate::call::call_function(self.cx, f.bits(), this, &[])?;
        // The hole never leaves the VM (as `run_script`).
        Ok(Self::local(if b == HOLE { UNDEFINED } else { b }))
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

/// One piece of the unit source that [`lone_units`] expects from a compiler hook.
#[derive(Clone, Copy, Debug)]
enum Piece<'a> {
    /// Text that the unit source holds as it is (the `Function()` wrapper of ep9_frontend).
    Glue(&'a str),
    /// A shim text ([`shim_text`]) that the unit source holds decoded, as ep9_frontend's
    /// decoder gives it (surrogate.rs S3): U+FFFD for each SHIM_ESC + 4 hex digits, U+FDD0 for
    /// SHIM_ESC SHIM_ESC, every other char as it is (the text of [`host_text`]).
    Shim(&'a str),
}

/// The lone surrogates of a unit that a compiler hook made from shim texts (SHIM-TOSTRING;
/// 07-runtime.md §7, the VM part; H05-Q3), for `LoadedUnit::lone`; `None` for no list. `source`
/// is the unit source, `pieces` the text it must be: eval code, and a Script unit of
/// `Cx::run_script_from_code_units`, `[Shim(text)]`; a `Function()` body the wrapper of
/// ep9_frontend's text (c) around `Shim(params)` and `Shim(body)`.
/// `Cx::function_source_text` puts the code units back.
///
/// ```text
/// no Shim piece holds SHIM_ESC        -> None   (one scan per piece; most texts)
/// no source                           -> None
/// walk source and pieces together:
///   Glue g, plain shim text t         source goes on with g, t      else None
///   SHIM_ESC SHIM_ESC                 source goes on with U+FDD0    else None
///   SHIM_ESC + 4 hex digits (unit u)  source goes on with U+FFFD    else None
///                                     -> LoneUnit { at: its byte offset, unit: u }
///   any other SHIM_ESC                -> None   (`shim_text` never writes one)
/// source left over, or no LoneUnit    -> None
/// ```
///
/// The list is kept only when the whole source is the decoded text (Codex r1 C1): a hook that
/// does not decode, or that adds or moves text, gets none, so its U+FFFD stay (before, equal
/// U+FFFD counts were enough, and a real U+FFFD could get a lone unit). ep9_frontend gives this
/// text (the test `shim_unit_source_has_fffd_at_each_lone_surrogate_in_order`). [`shim_text`]
/// made each shim text, so each SHIM_ESC + 4 hex digits is a lone surrogate, and two of them
/// never pair: the encoder escapes only unpaired units, and the parts are joined by `,` and
/// ASCII text (a pair would be one char in the source, and the walk gives `None`).
fn lone_units(
    source: Option<&str>,
    pieces: &[Piece<'_>],
) -> Option<std::rc::Rc<[crate::unit::LoneUnit]>> {
    if !pieces
        .iter()
        .any(|p| matches!(p, Piece::Shim(t) if t.contains(SHIM_ESC)))
    {
        return None;
    }
    let source = source?;
    let mut rest = source;
    let mut out = Vec::new();
    for piece in pieces {
        let mut shim = match *piece {
            Piece::Glue(g) => {
                rest = rest.strip_prefix(g)?;
                continue;
            }
            Piece::Shim(t) => t,
        };
        while let Some(i) = shim.find(SHIM_ESC) {
            rest = rest.strip_prefix(&shim[..i])?;
            let after = &shim[i + SHIM_ESC.len_utf8()..];
            if let Some(next) = after.strip_prefix(SHIM_ESC) {
                rest = rest.strip_prefix(SHIM_ESC)?;
                shim = next;
            } else {
                let unit = escaped_surrogate(after)?;
                let at = u32::try_from(source.len() - rest.len()).ok()?;
                rest = rest.strip_prefix(char::REPLACEMENT_CHARACTER)?;
                out.push(crate::unit::LoneUnit { at, unit });
                shim = &after[4..];
            }
        }
        rest = rest.strip_prefix(shim)?;
    }
    (rest.is_empty() && !out.is_empty()).then(|| out.into())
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

/// The text of a Latin-1 string (no shim: it has no lone surrogate and no U+FDD0). An ASCII text has
/// the same bytes in UTF-8, so a block of only ASCII is copied at once, also in a text with other
/// bytes: a library has one such char in a string or a comment. A byte above 0x7F is a char of its
/// own: "\u{C3}\u{A9}" is C3 A9, which is no UTF-8 of U+E9 here.
fn latin1_text(bytes: &[u8]) -> String {
    // A count of the bytes of a block fits a u8.
    const BLOCK: usize = 128;
    let blocks = || bytes.chunks(BLOCK);
    let above = |block: &[u8]| usize::from(block.iter().map(|b| b >> 7).sum::<u8>());
    let mut text = String::with_capacity(bytes.len() + blocks().map(above).sum::<usize>());
    for block in blocks() {
        if block.is_ascii()
            && let Ok(ascii) = str::from_utf8(block)
        {
            text.push_str(ascii);
        } else {
            text.extend(block.iter().map(|&b| char::from(b)));
        }
    }
    text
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
        let got = lone_units(Some(&source), &[Piece::Shim(&shim)]).expect("a list");
        assert_eq!(&got[..], &want(&units, 0)[..]);
        assert_eq!(got.len(), 5);
        // The code units come back for the whole text.
        assert_eq!(with_lone_units(&source, 0, &got), units);
    }

    /// The pieces of a `Function()` unit of `kind` (ep9_frontend's text (c), as
    /// `Cx::compile_function_cached` gives them).
    fn function_pieces<'a>(kind: FunctionCtorKind, sp: &'a str, sb: &'a str) -> [Piece<'a>; 7] {
        [
            Piece::Glue("("),
            Piece::Glue(kind.prefix()),
            Piece::Glue(" anonymous("),
            Piece::Shim(sp),
            Piece::Glue("\n) {\n"),
            Piece::Shim(sb),
            Piece::Glue("\n})"),
        ]
    }

    /// `Function()`: the shim texts `params` and `body` in the wrapper text of ep9_frontend.
    #[test]
    fn lone_units_of_a_function_body() {
        let params = wtf16(&[&t("a = '"), &[0xD800], &t("\u{FFFD}',b")]);
        let body = wtf16(&[&t("return '"), &[0xDC38], &t("' + `\u{FDD0}`")]);
        let (sp, sb) = (shim_text(&params), shim_text(&body));
        let head = "(function anonymous(";
        let mid = "\n) {\n";
        let source = format!("{head}{}{mid}{}\n}})", decoded(&params), decoded(&body));
        let pieces = function_pieces(FunctionCtorKind::Normal, &sp, &sb);
        let got = lone_units(Some(&source), &pieces).expect("a list");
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

    /// No list: no ESC in the inputs (a real U+FFFD only), only ESC ESC, no source, a source
    /// that is not the decoded text (a hook that does not decode keeps the shim text, or adds
    /// a U+FFFD), and an ESC that `shim_text` never writes.
    #[test]
    fn lone_units_none() {
        let real = "var a = '\u{FFFD}';";
        assert!(lone_units(Some(real), &[Piece::Shim(real)]).is_none());
        let fdd0 = shim_text(&t("'\u{FDD0}d800'"));
        assert!(fdd0.contains(SHIM_ESC));
        assert!(lone_units(Some("'\u{FDD0}d800'"), &[Piece::Shim(&fdd0)]).is_none());
        let units = wtf16(&[&t("'"), &[0xD800], &t("'")]);
        let shim = shim_text(&units);
        assert!(lone_units(None, &[Piece::Shim(&shim)]).is_none());
        assert!(lone_units(Some(&shim), &[Piece::Shim(&shim)]).is_none());
        let extra = format!("{}\u{FFFD}", decoded(&units));
        assert!(lone_units(Some(&extra), &[Piece::Shim(&shim)]).is_none());
        let stray = format!("{shim}\u{FDD0}zz");
        let stray_source = format!("{}\u{FDD0}zz", decoded(&units));
        assert!(lone_units(Some(&stray_source), &[Piece::Shim(&stray)]).is_none());
        let got = lone_units(Some(&decoded(&units)), &[Piece::Shim(&shim)]);
        assert_eq!(
            got.as_deref(),
            Some(
                &[LoneUnit {
                    at: 1,
                    unit: 0xD800
                }][..]
            )
        );
    }

    /// Every Latin-1 text gives one char per byte, also when its bytes are UTF-8 by chance.
    #[test]
    fn latin1_text_is_one_char_per_byte() {
        let all: Vec<u8> = (0..=255).collect();
        let long_ascii: Vec<u8> = (0..1000u32).map(|i| (i % 128) as u8).collect();
        let mut late = long_ascii.clone();
        late[999] = 0xE9;
        for bytes in [
            &b""[..],
            b"a",
            b"\0\x7f",
            &all,
            &long_ascii,
            &late,
            b"\xc3\xa9",
            b"\xef\xb7\x90",
            b"\x80",
        ] {
            let want: String = bytes.iter().map(|&c| char::from(c)).collect();
            assert_eq!(latin1_text(bytes), want, "{bytes:?}");
            assert_eq!(latin1_text(bytes).chars().count(), bytes.len());
        }
        // One other byte at each place near the ends of the blocks, and blocks of only those.
        for len in [127, 128, 129, 256, 300] {
            for at in (0..len).filter(|at| at % 128 < 2 || at % 128 > 125) {
                let mut bytes = long_ascii[..len].to_vec();
                bytes[at] = 0xA0;
                let want: String = bytes.iter().map(|&c| char::from(c)).collect();
                let got = latin1_text(&bytes);
                assert_eq!(got, want, "{len} {at}");
                assert_eq!(got.len(), len + 1);
            }
            let bytes = vec![0xFF; len];
            assert_eq!(latin1_text(&bytes), "\u{FF}".repeat(len));
        }
    }

    /// Codex r1 C1: equal U+FFFD counts are not enough. The text has a lone surrogate in a
    /// comment and a real U+FFFD in a string; a hook that keeps the shim text and adds a
    /// comment with a U+FFFD gives a source with 2 U+FFFD, as many as the text has marks, so
    /// counting would give the real U+FFFD the lone unit. The walk gives no list. A
    /// `Function()` source with another wrapper (or kind prefix) gives none either.
    #[test]
    fn lone_units_need_the_whole_decoded_text() {
        let units = wtf16(&[&t("// "), &[0xD800], &t("\n'\u{FFFD}'")]);
        let shim = shim_text(&units);
        let raw = format!("{shim}/*\u{FFFD}*/");
        assert_eq!(raw.matches('\u{FFFD}').count(), 2);
        assert!(lone_units(Some(&raw), &[Piece::Shim(&shim)]).is_none());
        let added = format!("{}/*\u{FFFD}*/", decoded(&units));
        assert!(lone_units(Some(&added), &[Piece::Shim(&shim)]).is_none());
        assert!(lone_units(Some(&decoded(&units)), &[Piece::Shim(&shim)]).is_some());
        let (sp, sb) = (shim_text(&units), "return 1".to_string());
        let normal = format!(
            "(function anonymous({}\n) {{\nreturn 1\n}})",
            decoded(&units)
        );
        let pieces = |kind| function_pieces(kind, &sp, &sb);
        assert!(lone_units(Some(&normal), &pieces(FunctionCtorKind::Normal)).is_some());
        assert!(lone_units(Some(&normal), &pieces(FunctionCtorKind::Generator)).is_none());
        let other = format!(
            "(function anonymous({}\n) {{\nreturn 1\n}});",
            decoded(&units)
        );
        assert!(lone_units(Some(&other), &pieces(FunctionCtorKind::Normal)).is_none());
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
        let shim = shim_text(&units);
        let all = lone_units(Some(&source), &[Piece::Shim(&shim)]).expect("a list");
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

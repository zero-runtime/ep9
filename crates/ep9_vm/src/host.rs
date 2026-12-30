//! Host (Rust) functions callable from JS: the names of the week-3 API. The builtin ABI v1
//! (H20) lives in [`crate::abi`]; this module keeps the old names for one release.
//!
//! | Old name | Now |
//! |---|---|
//! | `HostFn` | [`crate::abi::HostFn`]: `for<'s> fn(&mut Cx<'s>, Local<'s>, Args<'s>, Local<'s>) -> JsResult<Local<'s>>` |
//! | `HostCx<'a>` | an alias of [`crate::abi::Cx`] (deprecated name; removed after one release) |
//! | `Args<'a>` | [`crate::abi::Args`]: one word, the host frame pointer |
//!
//! It also holds the host hook HostEnsureCanCompileStrings (§19.2.1.2; M6-P2 REALM-CLOSE,
//! plan v9 V9-A12): a fn pointer ([`CompileStringsHook`]), set per isolate by
//! [`Isolate::set_compile_strings_hook`]. The VM calls it at its one compile point of code
//! from strings (`Cx::compile_with`, `abi/script.rs`):
//!
//! ```text
//! eval(x), x a string (direct or indirect)   hook(cx, [], x, direct)        PerformEval
//! Function(p1, .., pn, body) and its kinds   hook(cx, [p1..pn], body, false) CreateDynamicFunction
//!   (after ToString of every argument)
//! eval(x), x not a string                    no call (PerformEval step 2 returns x)
//! Cx::evaluate_script, Cx::run_script        no call (a host's own script, not eval code)
//! ```
//!
//! `cx` is in the callee realm (§19.2.1.2 calleeRealm: the realm of `%eval%` or of the
//! `Function` constructor, which a builtin runs in, H20 R5; for a direct eval the realm of the
//! code that calls it), so `cx.global()` is that realm's global object. The hook runs before
//! the compiler hook, so a refused text is never parsed. No hook (the default) allows every
//! text, as the spec's default host does.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use ep9_value::{JsResult, Throw};

use crate::Isolate;
pub use crate::abi::HostFn;
use crate::abi::{Cx, JsObject, Local};
use crate::runtime::{ErrorKind, Runtime, Shared};

/// The week-3 name of [`crate::abi::Cx`]. Kept for one release (H20); new code names `Cx`.
pub type HostCx<'s> = crate::abi::Cx<'s>;

/// The type of a HostEnsureCanCompileStrings hook (the parameter of
/// [`Isolate::set_compile_strings_hook`], which spells it out, so an embedder needs no name
/// for it).
pub(crate) type CompileStringsHook = for<'s> fn(&mut Cx<'s>, &[String], &str, bool) -> JsResult<()>;

/// The message of the `EvalError` for a hook's `Err` with no pending exception.
pub(crate) const DISALLOWED: &str = "code generation from strings disallowed for this realm";

/// One isolate's hook: the isolate's `Runtime::id`, its shared state (weak: it tells whether
/// the isolate still lives) and the hook.
struct Entry {
    id: u64,
    alive: Weak<Shared>,
    hook: CompileStringsHook,
}

std::thread_local! {
    /// The HostEnsureCanCompileStrings hooks of the isolates of this thread. An isolate is not
    /// `Send` (H22-Q5), so its entry is always on the thread that runs it. The key is
    /// `Runtime::id`, which no other isolate gets (as the module hosts, `module::HOSTS`).
    /// [`Isolate::set_compile_strings_hook`] drops the entries of dropped isolates. Holds no
    /// Value (rule 8): a fn pointer and a weak pointer to Rust memory.
    static HOOKS: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

impl Isolate {
    /// Sets the HostEnsureCanCompileStrings hook of this isolate (§19.2.1.2; `None`: no hook,
    /// every text may compile, as the spec's default host). It holds for every realm of the
    /// isolate and replaces the hook set before.
    ///
    /// The VM calls `hook(cx, parameters, body, direct)` before it compiles code from a string
    /// (HostEnsureCanCompileStrings(calleeRealm, parameterStrings, bodyString, direct)):
    /// `cx` is in the callee realm (`cx.global()` is its global object), `parameters` are the
    /// parameter strings of a `Function` constructor call (empty for eval), `body` is the body
    /// or eval text, `direct` is true for a direct eval. `Ok(())` lets the VM compile the
    /// text. `Err` refuses it: the VM throws the hook's pending exception (the hook throws
    /// with [`Cx::throw_error`](crate::Cx::throw_error), for example an `EvalError` as the
    /// HTML host does); an `Err` with no pending exception throws `EvalError: code generation
    /// from strings disallowed for this realm`. The hook may run ABI code (and so JS) and
    /// collect garbage; code from strings that it makes asks the hook again.
    ///
    /// ```
    /// use ep9_vm::{Cx, ErrorKind, Isolate, IsolateConfig, JsResult};
    /// fn no_eval(cx: &mut Cx<'_>, _p: &[String], body: &str, _direct: bool) -> JsResult<()> {
    ///     Err(cx.throw_error(ErrorKind::EvalError, &format!("refused: {body}")))
    /// }
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.set_compile_strings_hook(Some(no_eval));
    /// let e = iso.with_cx(|cx| {
    ///     let eval = cx.global_binding("eval")?.expect("%eval%");
    ///     let text = cx.new_string("1 + 1")?;
    ///     let g = cx.global();
    ///     let v = cx.call(eval, g, &[text.into()])?;
    ///     Ok(cx.display(v))
    /// });
    /// assert_eq!(e.unwrap_err().message, "EvalError: refused: 1 + 1");
    /// ```
    ///
    /// The hooks live in a per-thread table, so an isolate must stay on its thread (H22-Q5):
    ///
    /// ```compile_fail
    /// fn is_send<T: Send>() {}
    /// is_send::<ep9_vm::Isolate>();
    /// ```
    // The type is spelled out: `host` is not a public path, so a type name would be one that
    // an embedder cannot write.
    #[allow(clippy::type_complexity)]
    pub fn set_compile_strings_hook(
        &mut self,
        hook: Option<for<'s> fn(&mut Cx<'s>, &[String], &str, bool) -> JsResult<()>>,
    ) {
        let id = self.rt.id;
        let alive = Rc::downgrade(&self.rt.shared);
        HOOKS.with_borrow_mut(|t| {
            t.retain(|e| e.id != id && e.alive.strong_count() > 0);
            if let Some(hook) = hook {
                t.push(Entry { id, alive, hook });
            }
        });
    }
}

/// The hook of `rt`'s isolate, if it has one.
fn hook_of(rt: &Runtime) -> Option<CompileStringsHook> {
    HOOKS.with_borrow(|t| t.iter().find(|e| e.id == rt.id).map(|e| e.hook))
}

/// HostEnsureCanCompileStrings(the current realm, parameterStrings, bodyString, direct) for
/// the compile point `Cx::compile_with` (`abi/script.rs`): `strings` is `(parameters, body,
/// direct)` for eval and `Function()`, and `None` for a host's own script
/// ([`Cx::evaluate_script`]), which asks no hook. `Ok` if there is nothing to ask, the
/// isolate has no hook or its hook allows the text; else the hook's throw (see
/// [`Isolate::set_compile_strings_hook`]). GC point when a hook runs.
#[inline(always)]
pub(crate) fn ensure_can_compile_strings(
    cx: &mut Cx<'_>,
    strings: Option<(&[String], &str, bool)>,
) -> JsResult<()> {
    let Some((parameters, body, direct)) = strings else {
        return Ok(());
    };
    let Some(hook) = hook_of(cx.inner().rt()) else {
        return Ok(());
    };
    if crate::debug::evaluates(cx.inner().rt()) {
        return Ok(());
    }
    match hook(cx, parameters, body, direct) {
        Ok(()) => {
            // R4: `Ok` comes with no pending exception.
            debug_assert!(
                cx.inner().rt().pending() == 0,
                "Ok with a pending exception"
            );
            Ok(())
        }
        Err(Throw) if cx.inner().rt().pending() == 0 => {
            Err(cx.throw_error(ErrorKind::EvalError, DISALLOWED))
        }
        Err(Throw) => Err(Throw),
    }
}

/// The number of entries in this thread's hook table (tests).
#[cfg(test)]
pub(crate) fn hook_count() -> usize {
    HOOKS.with_borrow(Vec::len)
}

// ---- the import.meta hook (HH-2) -----------------------------------------------------------

/// The type of an import.meta hook (the parameter of [`Isolate::set_import_meta_hook`], which
/// spells it out, so an embedder needs no name for it).
pub(crate) type ImportMetaHook = for<'s> fn(&mut Cx<'s>, Local<'s, JsObject>, &str) -> JsResult<()>;

/// The message of the `Error` for an import.meta hook's `Err` with no pending exception.
pub(crate) const META_FAILED: &str = "the import.meta host hook failed with no exception";

/// One isolate's import.meta hook: the [`Entry`] form (the isolate's `Runtime::id`, its
/// shared state as a weak pointer, and the hook).
struct MetaEntry {
    id: u64,
    alive: Weak<Shared>,
    hook: ImportMetaHook,
}

std::thread_local! {
    /// The import.meta hooks of the isolates of this thread, with the keys and the cleanup of
    /// [`HOOKS`]: [`Isolate::set_import_meta_hook`] drops the entries of dropped isolates.
    /// Holds no Value (rule 8): a fn pointer and a weak pointer to Rust memory.
    static META_HOOKS: RefCell<Vec<MetaEntry>> = const { RefCell::new(Vec::new()) };
}

impl Isolate {
    /// Sets the import.meta hook of this isolate (HH-2: HostGetImportMetaProperties and
    /// HostFinalizeImportMeta, §13.3.12.1; `None`: no hook, and `import.meta` stays an empty
    /// object with a null prototype, as the spec's default host). It holds for every realm of
    /// the isolate and replaces the hook set before.
    ///
    /// The VM calls `hook(cx, meta, name)` once per module, when code of the module first
    /// reads `import.meta`: `meta` is the new object (null prototype, no properties) and
    /// `name` is the name that the module host gave the module. The order (V8's order: the
    /// host first, the object is stored only after the host returns):
    ///
    /// ```text
    /// the module has an import.meta object      that object (no call)
    /// no hook                                    a new empty object, stored
    /// hook(cx, meta, name) returns Ok(())        meta is stored and is import.meta; if a nested
    ///                                            read of the same module (code that the hook
    ///                                            ran) stored an object first, that one stays
    /// hook returns Err, an exception pending     the exception; nothing is stored, so the next
    ///                                            read calls the hook again
    /// hook returns Err, no exception pending     Error: the import.meta host hook failed with
    ///                                            no exception (nothing is stored)
    /// ```
    ///
    /// The hook adds properties with ABI calls such as
    /// [`Cx::create_data_property_or_throw`](crate::Cx::create_data_property_or_throw). It may
    /// run ABI code (and so JS) and collect garbage; it must not run code of its own module
    /// that reads `import.meta`, as that calls the hook again.
    ///
    /// ```
    /// use ep9_vm::{Cx, Isolate, IsolateConfig, JsObject, JsResult, Local};
    /// fn meta<'s>(cx: &mut Cx<'s>, meta: Local<'s, JsObject>, name: &str) -> JsResult<()> {
    ///     let url = cx.new_string(&format!("file:///{name}"))?;
    ///     cx.create_data_property_or_throw(meta, "url", url)
    /// }
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.set_import_meta_hook(Some(meta));
    /// iso.set_import_meta_hook(None);
    /// ```
    // The type is spelled out, as in `set_compile_strings_hook`.
    #[allow(clippy::type_complexity)]
    pub fn set_import_meta_hook(
        &mut self,
        hook: Option<for<'s> fn(&mut Cx<'s>, Local<'s, JsObject>, &str) -> JsResult<()>>,
    ) {
        let id = self.rt.id;
        let alive = Rc::downgrade(&self.rt.shared);
        META_HOOKS.with_borrow_mut(|t| {
            t.retain(|e| e.id != id && e.alive.strong_count() > 0);
            if let Some(hook) = hook {
                t.push(MetaEntry { id, alive, hook });
            }
        });
    }
}

/// The import.meta hook of `rt`'s isolate, if it has one (`module::import_meta_with_hook`).
pub(crate) fn import_meta_hook_of(rt: &Runtime) -> Option<ImportMetaHook> {
    META_HOOKS.with_borrow(|t| t.iter().find(|e| e.id == rt.id).map(|e| e.hook))
}

/// The number of entries in this thread's import.meta hook table (tests).
#[cfg(test)]
pub(crate) fn meta_hook_count() -> usize {
    META_HOOKS.with_borrow(Vec::len)
}

// Here, so that no cited line above moves.
use crate::compiler::LazyEvalHooks;

/// One isolate's lazy compiler hooks (A1 EVAL-LAZY): the [`Entry`] form.
struct LazyEntry {
    id: u64,
    alive: Weak<Shared>,
    hooks: &'static LazyEvalHooks,
    /// The weak source of [`LazyEvalHooks::release`].
    release: Option<ep9_heap::RootId>,
}

/// [`LazyEvalHooks::release`] in a weak source: the source calls it, and so does its drop (the
/// hooks are replaced, or the heap ends).
struct Release(fn());

impl Release {
    fn run(&self) {
        (self.0)();
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        self.run();
    }
}

std::thread_local! {
    /// The lazy compiler hooks of the isolates of this thread: the [`HOOKS`] table form (key
    /// `Runtime::id`, dead entries dropped at a set). Holds no Value.
    static LAZY_HOOKS: RefCell<Vec<LazyEntry>> = const { RefCell::new(Vec::new()) };
}

impl Isolate {
    /// Sets the hook that gives the source text for the messages of TypeErrors (`x.y is not a
    /// function`). An isolate starts with none, because `ep9_vm` links no front end: the messages
    /// then show the value. A host that wants the engine default sets `ep9_frontend::site_text`.
    pub fn set_site_text_hook(&mut self, hook: Option<ep9_bytecode::SiteTextHook>) {
        self.rt.site_texts.set_hook(hook);
    }

    /// Sets the lazy compiler hooks of this isolate (A1 EVAL-LAZY). An isolate starts with none
    /// (`None`: every unit is eager), because `ep9_vm` links no front end: a host that wants
    /// the engine default sets the hooks of `ep9_frontend::LazyEval::DEFAULT`. With hooks,
    /// eval code and (with `compile_function`) `Function()` texts compile through them; a unit
    /// they mark `lazy` runs function 0, and each closure it made gets its code at its first
    /// call: its function alone (`compile_one`), or the same input compiled whole with the eager
    /// hook of [`IsolateConfig::compiler`](crate::IsolateConfig::compiler) (the errors of that
    /// compile are thrown at each call of such a closure). A text whose shim
    /// form holds U+FDD0 always takes the eager hook. Replaces the hooks set before.
    pub fn set_lazy_eval_hooks(&mut self, hooks: Option<&'static LazyEvalHooks>) {
        let id = self.rt.id;
        let heap = &self.rt.heap;
        let old = LAZY_HOOKS.with_borrow_mut(|t| {
            let old = t.iter().find(|e| e.id == id).and_then(|e| e.release);
            t.retain(|e| e.id != id && e.alive.strong_count() > 0);
            old
        });
        if let Some(source) = old {
            heap.remove_root(source);
        }
        let Some(hooks) = hooks else { return };
        if let Some(thread_stack) = hooks.thread_stack
            && let Ok(bounds) = ep9_platform::current_thread_stack_bounds()
        {
            thread_stack(bounds.low);
        }
        let entry = LazyEntry {
            id,
            alive: Rc::downgrade(&self.rt.shared),
            hooks,
            release: hooks.release.map(|f| {
                let release = Release(f);
                heap.add_weak_source(move |_| release.run())
            }),
        };
        LAZY_HOOKS.with_borrow_mut(|t| t.push(entry));
    }
}

/// The lazy compiler hooks of `rt`'s isolate, if it has them (one table read: the only new
/// work of an eval or `Function()` compile with the switch off).
pub(crate) fn lazy_eval_hooks(rt: &Runtime) -> Option<&'static LazyEvalHooks> {
    // A debugger needs the whole text of an eval as one unit, also of one from before the client came
    // (`debug/`).
    if crate::debug::is_attached(rt) {
        return None;
    }
    LAZY_HOOKS.with_borrow(|t| t.iter().find(|e| e.id == rt.id).map(|e| e.hooks))
}

// ---- the module error hook (HH-9) ----------------------------------------------------------

/// Why a load of modules fails, for the hook of [`Isolate::set_module_error_hook`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ModuleFailure<'a> {
    /// The resolve, load or text hook of the module host gave an error in this moment. The host
    /// knows more about it than the text that the hook gave.
    Host,
    /// An import attribute that the VM does not know: another key than `type`, or another type. It
    /// stands at an import of `specifier` in `referrer`, which is not resolved yet.
    Attribute {
        key: &'a str,
        value: &'a str,
        referrer: &'a str,
        specifier: &'a str,
    },
    /// `import { name } from "specifier"` in the module `importer`: the module `module` has no export
    /// `name`. Both are names of the module host.
    Export {
        module: &'a str,
        importer: &'a str,
        specifier: &'a str,
        name: &'a str,
    },
    /// The same import, of a module that has `name` from two of its `export *`.
    Ambiguous {
        importer: &'a str,
        specifier: &'a str,
        name: &'a str,
    },
    /// The text of the JSON module `module` is no JSON; `message` is that of the SyntaxError of
    /// `JSON.parse`.
    Json { module: &'a str, message: &'a str },
}

/// The type of a module error hook (the parameter of [`Isolate::set_module_error_hook`]).
pub(crate) type ModuleErrorHook = for<'s> fn(&mut Cx<'s>, ModuleFailure<'_>) -> JsResult<()>;

/// One isolate's module error hook: the [`Entry`] form.
struct ModuleErrorEntry {
    id: u64,
    alive: Weak<Shared>,
    hook: ModuleErrorHook,
}

std::thread_local! {
    /// The module error hooks of the isolates of this thread, with the keys and the cleanup of
    /// [`HOOKS`]. Holds no Value (rule 8).
    static MODULE_ERROR_HOOKS: RefCell<Vec<ModuleErrorEntry>> = const { RefCell::new(Vec::new()) };
}

impl Isolate {
    /// Sets the module error hook of this isolate (HH-9; `None`: no hook). It replaces the hook set
    /// before.
    ///
    /// The VM calls `hook(cx, failure)` when a load, a link or an attribute check of modules fails,
    /// before it throws its own error. An `Err` of the hook is the error of the load: the hook threw
    /// it, with the kind, the `code` and the text that the host wants. `Ok(())`: the VM throws the
    /// error that it throws with no hook. An error that the code of a module throws does not come here.
    /// The hook may run ABI code and collect garbage.
    ///
    /// ```
    /// use ep9_vm::{Cx, ErrorKind, Isolate, IsolateConfig, JsResult, ModuleFailure};
    /// fn failed(cx: &mut Cx<'_>, failure: ModuleFailure<'_>) -> JsResult<()> {
    ///     match failure {
    ///         ModuleFailure::Export { name, .. } => {
    ///             Err(cx.throw_error(ErrorKind::SyntaxError, &format!("no export {name}")))
    ///         }
    ///         _ => Ok(()),
    ///     }
    /// }
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.set_module_error_hook(Some(failed));
    /// iso.set_module_error_hook(None);
    /// ```
    // The type is spelled out, as in `set_compile_strings_hook`.
    #[allow(clippy::type_complexity)]
    pub fn set_module_error_hook(
        &mut self,
        hook: Option<for<'s> fn(&mut Cx<'s>, ModuleFailure<'_>) -> JsResult<()>>,
    ) {
        let id = self.rt.id;
        let alive = Rc::downgrade(&self.rt.shared);
        MODULE_ERROR_HOOKS.with_borrow_mut(|t| {
            t.retain(|e| e.id != id && e.alive.strong_count() > 0);
            if let Some(hook) = hook {
                t.push(ModuleErrorEntry { id, alive, hook });
            }
        });
    }
}

/// The module error hook of `rt`'s isolate, if it has one.
pub(crate) fn module_error_hook_of(rt: &Runtime) -> Option<ModuleErrorHook> {
    MODULE_ERROR_HOOKS.with_borrow(|t| t.iter().find(|e| e.id == rt.id).map(|e| e.hook))
}

/// The number of entries in this thread's module error hook table (tests).
#[cfg(test)]
pub(crate) fn module_error_hook_count() -> usize {
    MODULE_ERROR_HOOKS.with_borrow(Vec::len)
}

// ---- the import hook (HH-13) ----------------------------------------------------------------

/// The type of an import hook (the parameter of [`Isolate::set_import_hook`]).
pub(crate) type ImportHook =
    for<'s> fn(&mut Cx<'s>, &str, &str, &mut Vec<(String, String)>) -> JsResult<()>;

/// One isolate's import hook: the [`Entry`] form.
struct ImportEntry {
    id: u64,
    alive: Weak<Shared>,
    hook: ImportHook,
}

std::thread_local! {
    /// The import hooks of the isolates of this thread, with the keys and the cleanup of [`HOOKS`].
    /// Holds no Value (rule 8).
    static IMPORT_HOOKS: RefCell<Vec<ImportEntry>> = const { RefCell::new(Vec::new()) };
}

impl Isolate {
    /// Sets the import hook of this isolate (HH-13; `None`: no hook). It replaces the hook set before.
    ///
    /// The VM calls `hook(cx, referrer, specifier, attributes)` at each `import()`, when the specifier
    /// and the import attributes are known and before it looks at the attributes and asks the module
    /// host for a name. The hooks of a module host run no JS; this one can (it is where a host runs the
    /// loader hooks of a program), so it can prepare the answers of the module host for the whole graph.
    /// It can change the attributes: the VM goes on with what it leaves. An `Err` rejects the promise
    /// with the error that the hook threw.
    ///
    /// ```
    /// use ep9_vm::{Cx, ErrorKind, Isolate, IsolateConfig, JsResult};
    /// fn no_import(
    ///     cx: &mut Cx<'_>,
    ///     referrer: &str,
    ///     specifier: &str,
    ///     _attributes: &mut Vec<(String, String)>,
    /// ) -> JsResult<()> {
    ///     Err(cx.throw_error(ErrorKind::Error, &format!("{specifier} from {referrer}")))
    /// }
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.set_import_hook(Some(no_import));
    /// iso.set_import_hook(None);
    /// ```
    // The type is spelled out, as in `set_compile_strings_hook`.
    #[allow(clippy::type_complexity)]
    pub fn set_import_hook(
        &mut self,
        hook: Option<
            for<'s> fn(&mut Cx<'s>, &str, &str, &mut Vec<(String, String)>) -> JsResult<()>,
        >,
    ) {
        let id = self.rt.id;
        let alive = Rc::downgrade(&self.rt.shared);
        IMPORT_HOOKS.with_borrow_mut(|t| {
            t.retain(|e| e.id != id && e.alive.strong_count() > 0);
            if let Some(hook) = hook {
                t.push(ImportEntry { id, alive, hook });
            }
        });
    }
}

/// The import hook of `rt`'s isolate, if it has one.
pub(crate) fn import_hook_of(rt: &Runtime) -> Option<ImportHook> {
    IMPORT_HOOKS.with_borrow(|t| t.iter().find(|e| e.id == rt.id).map(|e| e.hook))
}

/// The number of entries in this thread's import hook table (tests).
#[cfg(test)]
pub(crate) fn import_hook_count() -> usize {
    IMPORT_HOOKS.with_borrow(Vec::len)
}

// ---- the module load hook (HH-14) -----------------------------------------------------------

/// The type of a module load hook (the parameter of [`Isolate::set_module_load_hook`]).
pub(crate) type ModuleLoadHook = for<'s> fn(&mut Cx<'s>, &str) -> JsResult<()>;

/// One isolate's module load hook: the [`Entry`] form.
struct ModuleLoadEntry {
    id: u64,
    alive: Weak<Shared>,
    hook: ModuleLoadHook,
}

std::thread_local! {
    /// The module load hooks of the isolates of this thread, with the keys and the cleanup of
    /// [`HOOKS`]. Holds no Value (rule 8).
    static MODULE_LOAD_HOOKS: RefCell<Vec<ModuleLoadEntry>> = const { RefCell::new(Vec::new()) };
}

impl Isolate {
    /// Sets the module load hook of this isolate (HH-14; `None`: no hook). It replaces the hook set
    /// before.
    ///
    /// The VM calls `hook(cx, name)` before each call of `load(name)` of the module host: the module is
    /// JavaScript, and the realm does not have it. A module host gets no `Cx`. This hook has one, so the
    /// host can look at a JS value that decides what `load` gives (is the file still in the table of the
    /// CommonJS loader?). It must run no JS code: the walk over the graph is not at its end. An `Err` is
    /// the error of the load, and `load` is not called.
    ///
    /// ```
    /// use ep9_vm::{Cx, ErrorKind, Isolate, IsolateConfig, JsResult};
    /// fn no_load(cx: &mut Cx<'_>, name: &str) -> JsResult<()> {
    ///     Err(cx.throw_error(ErrorKind::Error, &format!("{name} is closed")))
    /// }
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.set_module_load_hook(Some(no_load));
    /// iso.set_module_load_hook(None);
    /// ```
    pub fn set_module_load_hook(
        &mut self,
        hook: Option<for<'s> fn(&mut Cx<'s>, &str) -> JsResult<()>>,
    ) {
        let id = self.rt.id;
        let alive = Rc::downgrade(&self.rt.shared);
        MODULE_LOAD_HOOKS.with_borrow_mut(|t| {
            t.retain(|e| e.id != id && e.alive.strong_count() > 0);
            if let Some(hook) = hook {
                t.push(ModuleLoadEntry { id, alive, hook });
            }
        });
    }
}

/// The module load hook of `rt`'s isolate, if it has one.
pub(crate) fn module_load_hook_of(rt: &Runtime) -> Option<ModuleLoadHook> {
    MODULE_LOAD_HOOKS.with_borrow(|t| t.iter().find(|e| e.id == rt.id).map(|e| e.hook))
}

/// The number of entries in this thread's module load hook table (tests).
#[cfg(test)]
pub(crate) fn module_load_hook_count() -> usize {
    MODULE_LOAD_HOOKS.with_borrow(Vec::len)
}

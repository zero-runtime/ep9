//! Native addons: `process.dlopen`, and what `ep9_napi` needs from the runtime.
//!
//! ```text
//!  require('./x.node') ─► process.dlopen(module, path) ─► dlopen (here) ─► ep9_napi::load
//!  Isolate::end_turn (a GC) ─► after_turn ─► Bridge::ask_drain: one empty immediate, with its number kept
//!  turn.rs, Task::Immediate(that number) ─► drain: the finalizers
//!  run_main, after the workers stopped ─► end
//! ```
//!
//! Only `RuntimeOptions::addons` gives the right to load ([`State::new`]); with it off, and in a build with
//! no feature `napi`, `process.dlopen` throws node's `ERR_DLOPEN_DISABLED`.

use ep9_vm::{Args, Cx, ErrorKind, Isolate, JsObject, JsResult, Local};

use super::throw_code;

/// Effective addon capability: `RuntimeOptions::addons` can only enable addons in a `napi` build.
pub(crate) fn enabled(requested: bool) -> bool {
    cfg!(feature = "napi") && requested
}

/// The addons of a runtime (`Shared::addons`).
pub(crate) struct State {
    /// The warning of [`imported`] is out.
    warned: std::cell::Cell<bool>,
    #[cfg(feature = "napi")]
    permit: Option<ep9_napi::Permit>,
    /// The immediate that runs the finalizers.
    #[cfg(feature = "napi")]
    drain: std::cell::Cell<Option<u32>>,
    /// An addon was loaded.
    #[cfg(feature = "napi")]
    used: std::cell::Cell<bool>,
    /// The handles of the loop that belong to addons.
    #[cfg(feature = "napi")]
    handles: std::cell::RefCell<std::collections::HashSet<u32>>,
    /// `RuntimeOptions::addon_errors`.
    #[cfg(feature = "napi")]
    errors: bool,
    /// The uncaught error of an addon that ends the program. True: the error of a listener of
    /// `uncaughtException`.
    #[cfg(feature = "napi")]
    fatal: std::cell::Cell<Option<(ep9_vm::GlobalId, bool)>>,
}

impl State {
    /// `allowed`: `RuntimeOptions::addons`; `errors`: `RuntimeOptions::addon_errors`.
    pub(crate) fn new(allowed: bool, errors: bool) -> State {
        #[cfg(not(feature = "napi"))]
        let _ = (allowed, errors);
        State {
            warned: Default::default(),
            #[cfg(feature = "napi")]
            permit: allowed.then(ep9_napi::Permit::host_asked),
            #[cfg(feature = "napi")]
            drain: Default::default(),
            #[cfg(feature = "napi")]
            used: Default::default(),
            #[cfg(feature = "napi")]
            handles: Default::default(),
            #[cfg(feature = "napi")]
            errors,
            #[cfg(feature = "napi")]
            fatal: Default::default(),
        }
    }

    /// The runtime may load addons.
    pub(crate) fn allowed(&self) -> bool {
        #[cfg(feature = "napi")]
        return self.permit.is_some();
        #[cfg(not(feature = "napi"))]
        false
    }

    /// The handle `id` of the loop belongs to an addon.
    #[cfg(feature = "napi")]
    pub(crate) fn has(&self, id: u32) -> bool {
        self.handles.borrow().contains(&id)
    }
}

/// How many jobs of one handle run in one pass of the loop (node: `kMaxIterationCount`).
#[cfg(feature = "napi")]
pub(crate) const MOST: u32 = 999;

/// An ES module imports an addon: node's warning, once.
pub(crate) fn imported<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, st: &State) -> JsResult<()> {
    if st.warned.replace(true) {
        return Ok(());
    }
    let text = "Importing addons is an experimental feature and might change at any time";
    emit_warning(cx, k, text, "ExperimentalWarning", None)
}

/// `process.emitWarning(text, kind, code)`.
fn emit_warning<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    text: &str,
    kind: &str,
    code: Option<&str>,
) -> JsResult<()> {
    let process = super::get(cx, k, "node:process")?;
    let emit = cx.get_v(process, "emitWarning")?;
    let code = match code {
        Some(code) => cx.new_string(code)?.into(),
        None => Local::undefined(),
    };
    let args = [
        cx.new_string(text)?.into(),
        cx.new_string(kind)?.into(),
        code,
    ];
    cx.call(emit, process, &args)?;
    Ok(())
}

fn disabled(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    let text = "Cannot load native addon because loading addons is disabled.";
    throw_code(cx, ErrorKind::Error, text, "ERR_DLOPEN_DISABLED")
}

#[cfg(not(feature = "napi"))]
pub(super) fn dlopen<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(disabled(cx))
}

#[cfg(not(feature = "napi"))]
pub(crate) fn after_turn(_: &mut Isolate, _: &State) {}

#[cfg(not(feature = "napi"))]
pub(crate) fn after_gc(_: &mut Cx<'_>) {}

#[cfg(not(feature = "napi"))]
pub(crate) fn drains(_: &State, _: u32) -> bool {
    false
}

#[cfg(not(feature = "napi"))]
pub(crate) fn drain(_: &mut Cx<'_>) -> JsResult<()> {
    Ok(())
}

#[cfg(not(feature = "napi"))]
pub(crate) fn end(_: &mut Isolate, _: &State) {}

#[cfg(not(feature = "napi"))]
pub(crate) fn finish_works() {}

#[cfg(not(feature = "napi"))]
pub(crate) fn gone() {}

#[cfg(feature = "napi")]
pub(crate) use ep9_napi::{finish_works, gone};
#[cfg(feature = "napi")]
pub(super) use with::dlopen;
#[cfg(feature = "napi")]
pub(crate) use with::{
    after_gc, after_turn, again, closed, drain, drains, end, next, run, take_fatal,
};

#[cfg(feature = "napi")]
mod with {
    use std::path::Path;
    use std::rc::Rc;

    use ep9_napi::{Host, Job, LoadError, Request, Resource};
    use ep9_vm::{Exception, JsString};

    use super::*;
    use crate::keep;
    use crate::module::file_url;
    use crate::node::async_hooks::scope;
    use crate::node::buffer::buffer_view;
    use crate::node::{last_calls, process, shared, worker};
    use crate::state::Shared;
    use crate::turn::after_caught;

    /// `RTLD_LAZY`: node's flag if the caller gives none (Windows has no flags).
    const LAZY: i32 = 1;

    /// The runtime as the addons see it.
    struct Bridge(Rc<Shared>);

    impl Host for Bridge {
        fn ask_drain(&self) {
            let lp = &self.0.lp;
            let id = lp.next_id();
            lp.add_immediate(id);
            self.0.addons.drain.set(Some(id));
        }

        fn open_handle(&self) -> Option<(u32, Box<dyn Fn() + Send + Sync>)> {
            let (id, signal) = self.0.lp.open_handle()?;
            self.0.addons.handles.borrow_mut().insert(id);
            Some((id, Box::new(move || signal.send())))
        }

        fn close_handle(&self, id: u32) {
            self.0.lp.close_handle(id);
        }

        fn set_handle_ref(&self, id: u32, refed: bool) {
            self.0.lp.set_handle_ref(id, refed);
        }

        fn hold(&self) {
            self.0.lp.hold();
        }

        fn release(&self) {
            self.0.lp.release();
        }

        fn warn(&self, cx: &mut Cx<'_>, code: &str, text: &str) -> JsResult<()> {
            let k = keep::of_global(cx)?;
            emit_warning(cx, k, text, "DeprecationWarning", Some(code))
        }

        fn old_errors_are_uncaught(&self) -> bool {
            self.0.addons.errors
        }

        fn uncaught<'s>(&self, cx: &mut Cx<'s>, error: Local<'s>) -> JsResult<()> {
            let k = keep::of_global(cx)?;
            let (error, threw) = match process::fatal(cx, k, error, "uncaughtException") {
                Ok(true) => {
                    after_caught();
                    return Ok(());
                }
                Ok(false) => (error, false),
                Err(t) => (cx.catch_exception(t)?, true),
            };
            // node ends the program here, so no code of the program may catch it any more.
            last_calls(cx, k)?;
            worker::uncaught(cx, k, error)?;
            self.0.addons.fatal.set(Some((cx.new_global(error), threw)));
            Err(process::stop(cx, &self.0))
        }

        fn new_buffer<'s>(
            &self,
            cx: &mut Cx<'s>,
            buffer: Local<'s, JsObject>,
            offset: usize,
            length: usize,
        ) -> JsResult<Local<'s>> {
            let k = keep::of_global(cx)?;
            buffer_view(cx, k, buffer, offset as u64, length as u64)
        }

        fn new_resource<'s>(
            &self,
            cx: &mut Cx<'s>,
            kind: Local<'s, JsString>,
            object: Option<Local<'s, JsObject>>,
            weak: bool,
        ) -> JsResult<Option<Resource>> {
            if !scope::may_be_on() {
                return Ok(None);
            }
            let kind = cx.to_rust_string(kind)?;
            let shown = object.map_or(Local::undefined(), Local::from);
            let kept = scope::keep_of(cx, &kind, shown, !weak)?;
            let object = object.filter(|_| weak);
            Ok((!kept.is_undefined()).then(|| Resource {
                kept: cx.new_global(kept),
                object: object.map(|o| cx.new_weak(o, 0)),
            }))
        }

        fn enter<'s>(&self, cx: &mut Cx<'s>, of: Option<Resource>) -> JsResult<Option<Local<'s>>> {
            let kept = of.and_then(|of| cx.global_value(of.kept));
            let shown = of
                .and_then(|of| of.object)
                .and_then(|weak| cx.weak_value(weak));
            let none = Local::undefined();
            scope::open(cx, kept.unwrap_or(none), shown.unwrap_or(none))
        }

        fn leave<'s>(&self, cx: &mut Cx<'s>, before: Local<'s>, threw: bool) -> JsResult<()> {
            scope::close(cx, before, threw)
        }

        fn resource_ended(&self, cx: &mut Cx<'_>, of: Resource) {
            if let Some(kept) = cx.global_value(of.kept) {
                scope::over(cx, kept);
            }
            cx.drop_global(of.kept);
            if let Some(weak) = of.object {
                cx.drop_weak(weak);
            }
        }
    }

    /// Resolves an explicit relative path (one containing a path separator) against the runtime's
    /// working directory, preserving absolute paths and bare library names (OS library search path).
    fn resolve_dlopen_path<'a>(cwd: &Path, file: &'a str) -> std::borrow::Cow<'a, Path> {
        let path = Path::new(file);
        let has_sep = file.contains('/') || (cfg!(windows) && file.contains('\\'));
        let relative = !path.is_absolute()
            && !matches!(
                path.components().next(),
                Some(std::path::Component::Prefix(_) | std::path::Component::RootDir)
            );
        if has_sep && relative {
            std::borrow::Cow::Owned(cwd.join(path))
        } else {
            std::borrow::Cow::Borrowed(path)
        }
    }

    /// `process.dlopen(module, filename, flags)` (node: `DLOpen` in `node_binding.cc`).
    pub(in crate::node) fn dlopen<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let rt = shared(cx)?;
        let Some(permit) = &rt.addons.permit else {
            return Err(disabled(cx));
        };
        if args.len() < 2 {
            let text = "process.dlopen needs at least 2 arguments";
            return Err(throw_code(
                cx,
                ErrorKind::TypeError,
                text,
                "ERR_MISSING_ARGS",
            ));
        }
        let flags = match args.len() {
            2 => LAZY,
            _ => match cx.to_int32(args.get(2)) {
                Ok(flags) => flags,
                Err(t) => {
                    cx.catch_exception(t)?;
                    let text = "flag argument must be an integer.";
                    let code = "ERR_INVALID_ARG_TYPE";
                    return Err(throw_code(cx, ErrorKind::TypeError, text, code));
                }
            },
        };
        let module = cx.to_object(args.get(0))?;
        let exports = cx.get(module, "exports")?;
        let exports = cx.to_object(exports)?;
        let file = cx.to_rust_string(args.get(1))?;
        let resolved = resolve_dlopen_path(&rt.proc.cwd, &file);
        let name = cx.get(module, "filename")?;
        let url = match name.as_string() {
            Some(name) => {
                let name = cx.to_rust_string(name)?;
                file_url(&name, cfg!(windows)).unwrap_or(name)
            }
            None => String::new(),
        };
        rt.addons.used.set(true);
        let request = Request {
            file: &resolved,
            flags,
            url: &url,
            module,
            exports: exports.into(),
        };
        let host = Rc::new(Bridge(Rc::clone(&rt)));
        match ep9_napi::load(cx, permit, host, &request) {
            Ok(()) => Ok(Local::undefined()),
            Err(LoadError::Threw(t)) => Err(t),
            Err(LoadError::Failed(text)) => {
                Err(throw_code(cx, ErrorKind::Error, &text, "ERR_DLOPEN_FAILED"))
            }
            Err(LoadError::Error(text)) => Err(cx.throw_error(ErrorKind::Error, &text)),
        }
    }

    /// The end of a turn, after its GC.
    #[inline]
    pub(crate) fn after_turn(iso: &mut Isolate, st: &State) {
        if st.used.get() {
            let _ = iso.with_cx(|cx| {
                ep9_napi::after_turn(cx);
                Ok(())
            });
        }
    }

    /// The end of `gc()`.
    pub(crate) fn after_gc(cx: &mut Cx<'_>) {
        ep9_napi::after_turn(cx);
    }

    /// The error that `Bridge::uncaught` left for the end of the program.
    pub(crate) fn take_fatal(iso: &mut Isolate, st: &State) -> Option<(Exception, bool)> {
        let (error, threw) = st.fatal.take()?;
        let e = iso.with_cx(|cx| -> JsResult<()> {
            let v = cx.global_value(error).unwrap_or(Local::undefined());
            cx.drop_global(error);
            Err(cx.throw(v))
        });
        Some((e.err()?, threw))
    }

    /// The next callback that the handle `id` of an addon owes.
    pub(crate) fn next(id: u32) -> Option<Job> {
        ep9_napi::next_job(id)
    }

    /// The rest of the handle `id` comes in the next pass of the loop.
    pub(crate) fn again(id: u32) {
        ep9_napi::again(id);
    }

    /// The handle `id` is closed: its last callback.
    pub(crate) fn closed(st: &State, id: u32) -> Option<Job> {
        st.handles.borrow_mut().remove(&id);
        ep9_napi::closed(id)
    }

    pub(crate) fn run(cx: &mut Cx<'_>, job: Job) -> JsResult<()> {
        ep9_napi::run(cx, job)
    }

    /// Is `id` the immediate of [`Host::ask_drain`]? True once.
    pub(crate) fn drains(st: &State, id: u32) -> bool {
        let yes = st.drain.get() == Some(id);
        if yes {
            st.drain.set(None);
        }
        yes
    }

    pub(crate) fn drain(cx: &mut Cx<'_>) -> JsResult<()> {
        ep9_napi::drain(cx)
    }

    /// The end of the runtime: the cleanup hooks and the finalizers of its addons.
    pub(crate) fn end(iso: &mut Isolate, st: &State) {
        if st.used.get() {
            let _ = iso.with_cx(|cx| {
                ep9_napi::end(cx);
                Ok(())
            });
        }
    }
}

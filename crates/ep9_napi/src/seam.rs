//! What `ep9_rt` uses: the only door to this crate.

use std::ffi::CString;
use std::path::Path;
use std::rc::Rc;

use ep9_vm::{Cx, GlobalId, JsObject, JsResult, JsString, Local, Throw, WeakId};

use crate::call::into_module;
use crate::env::AddonState;
use crate::fail::Fail;
use crate::loader::{self, Found};
use crate::types::{EXPERIMENTAL, VERSION};
use crate::{fp, life, refs};

/// The right to load native code into this process. Only a host whose user runs programs of its own with
/// all rights takes one: `ep9 run`. The Fuzzilli host, the test262 host and the shell never do
/// (dep-guards.sh check 41), and a program that uses ep9 as a library decides for itself.
#[derive(Debug)]
pub struct Permit(());

impl Permit {
    /// The host was asked to run addons.
    pub fn host_asked() -> Permit {
        Permit(())
    }
}

/// What `node:async_hooks` knows of something of an addon that calls back later.
#[derive(Clone, Copy, Debug)]
pub struct Resource {
    /// The context and the ids, a value of the runtime.
    pub kept: GlobalId,
    /// The object for `executionAsyncResource()`, if the addon keeps it alive and `kept` does not hold it.
    pub object: Option<WeakId>,
}

/// What the addons of a runtime need from it. Its functions run on the thread of the runtime.
pub trait Host {
    /// Runs [`drain`] once in the check phase of the next round of the loop, and keeps the loop alive for
    /// that.
    fn ask_drain(&self);

    /// A new handle of the loop, which it keeps alive: its id, and a function that marks it from any thread. The
    /// loop calls [`next_job`](crate::next_job) for a marked one.
    fn open_handle(&self) -> Option<(u32, Box<dyn Fn() + Send + Sync>)>;

    /// Closes a handle. The loop calls [`closed`](crate::closed) for it later.
    fn close_handle(&self, id: u32);

    /// Does the handle keep the loop alive?
    fn set_handle_ref(&self, id: u32, refed: bool);

    /// Work of this runtime is under way on another thread: the loop stays alive until [`Host::release`].
    fn hold(&self);
    fn release(&self);

    /// `process.emitWarning(text, 'DeprecationWarning', code)`.
    fn warn(&self, cx: &mut Cx<'_>, code: &str, text: &str) -> JsResult<()>;

    /// `--force-node-api-uncaught-exceptions-policy`.
    fn old_errors_are_uncaught(&self) -> bool;

    /// An exception that no JS code can catch: `process.on('uncaughtException')`, or the end of the
    /// program (`Err`).
    fn uncaught<'s>(&self, cx: &mut Cx<'s>, error: Local<'s>) -> JsResult<()>;

    /// A node Buffer on `length` bytes of the ArrayBuffer `buffer` from `offset`, which are in it.
    fn new_buffer<'s>(
        &self,
        cx: &mut Cx<'s>,
        buffer: Local<'s, JsObject>,
        offset: usize,
        length: usize,
    ) -> JsResult<Local<'s>>;

    /// A new resource of the kind `kind` in the context of now; the hooks get `object`, or a new object. With `weak`
    /// the object can die before the resource. `None`: the program does not use `node:async_hooks`.
    fn new_resource<'s>(
        &self,
        cx: &mut Cx<'s>,
        kind: Local<'s, JsString>,
        object: Option<Local<'s, JsObject>>,
        weak: bool,
    ) -> JsResult<Option<Resource>>;

    /// The code from here to [`Host::leave`] runs in the context of `of`, or in none. Gives what `leave` puts back.
    fn enter<'s>(&self, cx: &mut Cx<'s>, of: Option<Resource>) -> JsResult<Option<Local<'s>>>;

    /// `threw`: the `after` hooks do not run, as in node.
    fn leave<'s>(&self, cx: &mut Cx<'s>, before: Local<'s>, threw: bool) -> JsResult<()>;

    /// `of` calls no more.
    fn resource_ended(&self, cx: &mut Cx<'_>, of: Resource);
}

/// Why [`load`] did not load.
#[derive(Debug)]
pub enum LoadError {
    /// The addon threw, or JS code did.
    Threw(Throw),
    /// node's `ERR_DLOPEN_FAILED` with this text.
    Failed(String),
    /// An Error with this text and no code.
    Error(String),
}

impl From<Throw> for LoadError {
    fn from(t: Throw) -> LoadError {
        LoadError::Threw(t)
    }
}

/// What [`load`] loads, and into what.
pub struct Request<'a, 's> {
    pub file: &'a Path,
    /// The flags of `dlopen`; Windows has none.
    pub flags: i32,
    /// The file URL of `module.filename`, for `node_api_get_module_file_name`.
    pub url: &'a str,
    pub module: Local<'s, JsObject>,
    pub exports: Local<'s>,
}

/// `process.dlopen(module, filename, flags)`: loads the library of an addon and runs its entry point.
pub fn load<'s>(
    cx: &mut Cx<'s>,
    _permit: &Permit,
    host: Rc<dyn Host>,
    request: &Request<'_, 's>,
) -> Result<(), LoadError> {
    // (the constructors of the library can make handles too)
    let top = cx.handle_top();
    let r = load_in(cx, host, request);
    cx.handle_cut(top);
    r
}

fn load_in<'s>(
    cx: &mut Cx<'s>,
    host: Rc<dyn Host>,
    request: &Request<'_, 's>,
) -> Result<(), LoadError> {
    let open = || loader::open(request.file, request.flags);
    // The constructors of the library are code of an addon: they can know the env of another one
    // in the SAME isolate. If a different isolate owns `CURRENT`, clear its `Cx` during `open` so
    // a constructor cannot pair this isolate's `Cx` with the other isolate's handle block.
    let found = match AddonState::current_for(cx) {
        Some(st) => st.with_cx(cx, open),
        None => {
            let mut out = None;
            crate::env::without_cx(|| out = Some(open()));
            out.expect("loader::open completed")
        }
    };
    // The constructors of the library ran in this thread.
    fp::restore();
    let Found { init, version } = found.map_err(LoadError::Failed)?;
    let Some(init) = init else {
        return Err(LoadError::Error(
            "Module has no declared entry point.".into(),
        ));
    };
    let version = match version {
        // node takes each older version as 8, also 0 and less.
        ..=8 => 8,
        9 | VERSION | EXPERIMENTAL => version,
        _ => {
            return Err(LoadError::Error(format!(
                "{} requires Node-API version {version}, but this version of Node.js only supports \
                 version {VERSION} add-ons.",
                request.url
            )));
        }
    };
    let full = |_: Fail| LoadError::Error("No memory for the addon".into());
    let st = AddonState::of_runtime(cx, host).map_err(full)?;
    let env = st.add_env(version, CString::new(request.url).unwrap_or_default());
    st.life.add_env(env);

    let exports = env.handle(cx, request.exports).map_err(full)?;
    // SAFETY: the entry point of the library, called as the C API says.
    let (made, thrown) = into_module(cx, env, |env| unsafe { init(env, exports) })?;
    let made = match made.is_null() || made == exports {
        true => None,
        false => env.value(cx, made).ok(),
    };
    if let Some(e) = thrown {
        return Err(cx.throw(e).into());
    }
    if let Some(v) = made {
        cx.set(request.module, "exports", v, false)?;
    }
    Ok(())
}

/// The end of a turn, and the end of `gc()`: the finalizers of what the GCs found dead get their turn
/// ([`Host::ask_drain`]). A few instructions when there is nothing.
#[inline]
pub fn after_turn(cx: &mut Cx<'_>) {
    refs::take_dead(cx);
}

/// The turn that [`Host::ask_drain`] asked for. `Err`: the program ends.
pub fn drain(cx: &mut Cx<'_>) -> JsResult<()> {
    refs::drain(cx)
}

/// The main thread ends the program at once (`process.exit()`, an uncaught error): no hook and no finalizer runs, but
/// thread-safe functions are closed so waiting work unblocks, and the async work goes on to its end first, also what
/// no thread has begun. The destructors of the libraries run behind it.
pub fn finish_works() {
    if let Some(st) = AddonState::current() {
        crate::threads::close_functions(st);
        crate::threads::wait_for_works(st);
    }
}

/// The runtime of the calling thread goes away. After [`end`] there is nothing to do. Without it (a program that uses
/// ep9 as a library, and `process.exit()`): no thread of an addon uses the memory of the isolate any more, and the next
/// runtime of the thread finds nothing of this one. Call it outside of every turn, before the isolate is dropped.
pub fn gone() {
    if let Some(st) = AddonState::current() {
        crate::threads::close_functions(st);
        crate::threads::wait_for_works(st);
        AddonState::forget();
    }
}

/// The end of the runtime: the cleanup hooks and the finalizers of its addons. After it no code of an addon
/// runs in this runtime. Call it on the thread of the runtime, outside of every turn; a runtime without
/// addons has nothing to do.
pub fn end(cx: &mut Cx<'_>) {
    if let Some(st) = AddonState::current_for(cx) {
        life::end(cx, st);
        AddonState::close(cx);
    }
}

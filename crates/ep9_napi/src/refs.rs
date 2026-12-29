//! References, wraps, externals and finalizers: one kind of record (node: `v8impl::Reference` and
//! `TrackedFinalizer`).
//!
//! ```text
//!                    count > 0            count = 0, can be weak        count = 0, other value
//!  root              Strong(GlobalId)     Weak(WeakId)                  Empty
//!
//!  the GC finds a weak value dead ──► its id in the dead list of ep9_vm ──► take_dead (end of a turn)
//!                                                                             │ Host::ask_drain
//!  drain (one immediate of the loop, one turn): the finalizer of each ◄───────┘
//! ```
//!
//! No code of an addon runs inside a GC, also not for a module of the experimental version: node allows
//! such a finalizer to do nearly nothing, so later is no loss (plan NODE-API section 10, 2).

use std::collections::VecDeque;

use ep9_vm::{Cx, GlobalId, JsResult, Local, WeakId};

use crate::call::into_module;
use crate::env::{AddonState, Env};
use crate::fail::{Fail, Res};
use crate::slab::{Kind, NUMBER_BITS, SlabId, id_of, number_of};
use crate::types::{Data, Finalize, Status};

#[derive(Clone, Copy)]
pub(crate) enum Root {
    Empty,
    Strong(GlobalId),
    Weak(WeakId),
}

/// Who ends the record (node: `ReferenceOwnership`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner {
    /// ep9, after the finalizer.
    Runtime,
    /// The addon, with `napi_delete_reference`.
    Addon,
}

#[derive(Clone, Copy)]
pub(crate) struct Reference {
    env: &'static Env,
    root: Root,
    count: u32,
    /// An object, a function or a symbol; any other value does not outlive the count.
    can_be_weak: bool,
    owner: Owner,
    /// It was made with a finalizer: it ends before the others at the end of the env, as in node.
    tracked: bool,
    finalizer: Option<Finalize>,
    pub(crate) data: Data,
    hint: Data,
    /// [`Carried::buffer`]
    buffer: bool,
    order: u64,
}

/// What a new [`Reference`] carries.
pub(crate) struct Carried {
    pub(crate) owner: Owner,
    pub(crate) finalizer: Option<Finalize>,
    pub(crate) data: Data,
    pub(crate) hint: Data,
    /// The value is an ArrayBuffer on the bytes at `data`, which the finalizer frees.
    pub(crate) buffer: bool,
}

impl Carried {
    /// A plain reference of `napi_create_reference`.
    pub(crate) const NOTHING: Carried = Carried {
        owner: Owner::Addon,
        finalizer: None,
        data: core::ptr::null_mut(),
        hint: core::ptr::null_mut(),
        buffer: false,
    };
}

/// A new reference to `v` with the count `count`. `v` `None`: a finalizer alone (the instance data, a
/// posted finalizer). Not a GC point.
pub(crate) fn add<'s>(
    cx: &mut Cx<'s>,
    env: &'static Env,
    v: Option<Local<'s>>,
    count: u32,
    c: Carried,
) -> Res<SlabId> {
    let st = env.st();
    let can_be_weak = v.is_some_and(|v| v.is_object() || v.is_symbol());
    let record = Reference {
        env,
        root: Root::Empty,
        count,
        can_be_weak,
        owner: c.owner,
        tracked: c.finalizer.is_some(),
        finalizer: c.finalizer,
        data: c.data,
        hint: c.hint,
        buffer: c.buffer,
        order: st.next_order(),
    };
    let id = st.refs.borrow_mut().insert(record).ok_or(Fail::FULL)?;
    if let Some(v) = v {
        let root = root_for(cx, &record, id, v);
        update(st, id, |r| r.root = root);
    }
    Ok(id)
}

/// The root that `r` needs for `v` at its count.
fn root_for<'s>(cx: &mut Cx<'s>, r: &Reference, id: SlabId, v: Local<'s>) -> Root {
    if r.count > 0 {
        return Root::Strong(cx.new_global(v));
    }
    if !r.can_be_weak {
        return Root::Empty;
    }
    // Only a record that has something to do after the death of its value asks for the notice.
    let notice = r.finalizer.is_some() || r.owner == Owner::Runtime;
    Root::Weak(cx.new_weak(v, if notice { id } else { 0 }))
}

fn update(st: &AddonState, id: SlabId, f: impl FnOnce(&mut Reference)) {
    if let Some(r) = st.refs.borrow_mut().get_mut(id) {
        f(r);
    }
}

pub(crate) fn find(env: &Env, id: SlabId) -> Res<Reference> {
    env.st().refs.borrow().get(id).copied().ok_or(Fail::ARG)
}

fn drop_root(cx: &mut Cx<'_>, root: Root) {
    match root {
        Root::Empty => {}
        Root::Strong(g) => {
            cx.drop_global(g);
        }
        Root::Weak(w) => {
            cx.drop_weak(w);
        }
    }
}

/// The value of the reference `id`; `None`: it is dead or was let go.
pub(crate) fn value<'s>(cx: &Cx<'s>, env: &Env, id: SlabId) -> Res<Option<Local<'s>>> {
    Ok(root_value(cx, find(env, id)?.root))
}

fn root_value<'s>(cx: &Cx<'s>, root: Root) -> Option<Local<'s>> {
    match root {
        Root::Empty => None,
        Root::Strong(g) => cx.global_value(g),
        Root::Weak(w) => cx.weak_value(w),
    }
}

/// Changes the count of `id` by one step and gives the new one (node: `Reference::Ref`, `Unref`).
pub(crate) fn step(cx: &mut Cx<'_>, env: &Env, id: SlabId, up: bool) -> Res<u32> {
    let r = find(env, id)?;
    if !up && r.count == 0 {
        return Err(Status::GENERIC_FAILURE.into());
    }
    let Some(v) = root_value(cx, r.root) else {
        return Ok(0);
    };
    let count = if up {
        r.count.saturating_add(1)
    } else {
        r.count - 1
    };
    let mut new = Reference { count, ..r };
    // The root changes only between 0 and 1.
    if r.count.min(count) == 0 {
        new.root = root_for(cx, &new, id, v);
        drop_root(cx, r.root);
    }
    update(env.st(), id, |r| *r = new);
    Ok(count)
}

/// Ends the record `id` and runs nothing: false if there is none.
pub(crate) fn delete(cx: &mut Cx<'_>, st: &AddonState, id: SlabId) -> bool {
    let r = st.refs.borrow_mut().remove(id);
    if let Some(r) = r {
        drop_root(cx, r.root);
    }
    r.is_some()
}

/// The end of a wrap that the addon took back (`napi_remove_wrap`): its finalizer never runs.
pub(crate) fn forget(cx: &mut Cx<'_>, env: &Env, id: SlabId, r: &Reference) {
    match r.owner {
        Owner::Runtime => {
            delete(cx, env.st(), id);
        }
        Owner::Addon => update(env.st(), id, |r| {
            r.finalizer = None;
            r.data = core::ptr::null_mut();
            r.hint = core::ptr::null_mut();
        }),
    }
}

/// What the private field of a wrapped object and the slot of an external hold for `id`.
pub(crate) fn token<'s>(id: SlabId) -> Local<'s> {
    Local::number(number_of(id))
}

pub(crate) fn from_token(v: Local<'_>) -> Option<SlabId> {
    v.as_number().map(|n| id_of(Kind::Ref, n))
}

/// Puts the finalizer `id` in the list of the next drain.
pub(crate) fn post(st: &AddonState, id: SlabId) {
    st.finalizers.borrow_mut().push_back(id);
    ask(st);
}

fn ask(st: &AddonState) {
    if !st.drain_asked.replace(true) {
        st.host.ask_drain();
    }
}

/// Takes the dead list of the VM: the end of a turn and `gc()` call it, so the finalizers of what a GC
/// found dead run in the next round of the loop; those of a module of the experimental version run now.
pub(crate) fn take_dead(cx: &mut Cx<'_>) {
    cx.free_dead_buffers();
    if cx.dead_weak_count() == 0 {
        return;
    }
    let Some(st) = AddonState::current_for(cx) else {
        return;
    };
    let mut dead = Vec::new();
    cx.take_dead_weaks(&mut dead);
    let mut basic = Vec::new();
    let mut list = st.finalizers.borrow_mut();
    for id in dead {
        // A JS function of an addon needs no code of the addon.
        if (id >> NUMBER_BITS) == Kind::Function as u64 {
            if let Some(w) = st.functions.remove(id) {
                cx.drop_weak(w);
            }
        } else if is_basic(st, id) {
            basic.push(id);
        } else {
            list.push_back(id);
        }
    }
    let waits = !list.is_empty();
    drop(list);
    if waits {
        ask(st);
    }
    for id in basic {
        // (no JS can run in it, so it throws nothing)
        let _ = st.as_basic(|| finalize(cx, st, id));
    }
}

fn is_basic(st: &AddonState, id: SlabId) -> bool {
    // (node runs the finalizer of a buffer outside of the GC in every version)
    let refs = st.refs.borrow();
    let r = refs.get(id).filter(|r| !r.buffer);
    r.is_some_and(|r| r.env.version == crate::types::EXPERIMENTAL)
}

/// Runs the finalizers whose turn has come. An exception of one goes to the runtime as an uncaught one;
/// `Err`: the program ends, the rest stays in the list.
pub(crate) fn drain(cx: &mut Cx<'_>) -> JsResult<()> {
    let Some(st) = AddonState::current_for(cx) else {
        return Ok(());
    };
    st.drain_asked.set(false);
    take_dead(cx);
    st.drain_asked.set(false);
    loop {
        // One at a time: a finalizer can delete another one, and can post more.
        let Some(id) = st.finalizers.borrow_mut().pop_front() else {
            return Ok(());
        };
        finalize(cx, st, id)?;
    }
}

/// `Reference::Finalize` of node: the value is gone, the finalizer runs once, the record ends if it is ours.
fn finalize(cx: &mut Cx<'_>, st: &AddonState, id: SlabId) -> JsResult<()> {
    let r = {
        let mut refs = st.refs.borrow_mut();
        let Some(r) = refs.get_mut(id) else {
            return Ok(());
        };
        let was = *r;
        r.root = Root::Empty;
        r.finalizer = None;
        was
    };
    // The end of the env: nobody may read the bytes after the finalizer.
    if r.buffer
        && let Some(b) = root_value(cx, r.root)
        && let Err(t) = cx.detach_array_buffer(b, Local::int32(1))
    {
        cx.catch_exception(t)?;
    }
    drop_root(cx, r.root);
    if r.owner == Owner::Runtime {
        delete(cx, st, id);
    }
    match r.finalizer {
        Some(f) => run_finalizer(cx, r.env, f, r.data, r.hint),
        None => Ok(()),
    }
}

/// CallFinalizer of node: the finalizer in a scope of its own; what it throws is an uncaught exception.
pub(crate) fn run_finalizer(
    cx: &mut Cx<'_>,
    env: &'static Env,
    f: Finalize,
    data: Data,
    hint: Data,
) -> JsResult<()> {
    match finalizer_in(cx, env, f, data, hint)? {
        Some(e) => env.st().host.uncaught(cx, e),
        None => Ok(()),
    }
}

/// Runs the finalizer `f` and gives what it threw.
pub(crate) fn finalizer_in<'s>(
    cx: &mut Cx<'s>,
    env: &'static Env,
    f: Finalize,
    data: Data,
    hint: Data,
) -> JsResult<Option<Local<'s>>> {
    let st = env.st();
    let top = st.handle_top(cx);
    // SAFETY: the function pointer that the addon gave with `data` and `hint`, on the thread of the env.
    let done = into_module(cx, env, |env| unsafe { f(env, data, hint) });
    st.handle_cut(cx, top);
    done.map(|((), thrown)| thrown)
}

/// The end of `env` (`napi_env__::DeleteMe`): the finalizers that wait, then all with a finalizer, newest
/// first, then the rest. JS does not run any more.
pub(crate) fn end_env(cx: &mut Cx<'_>, st: &AddonState, env: &'static Env) {
    let mine = |r: &Reference| core::ptr::eq(r.env, env);
    // The list first: node drains it before it walks the others.
    let waiting: VecDeque<SlabId> = st.finalizers.take();
    let (now, later): (Vec<_>, Vec<_>) = waiting
        .into_iter()
        .partition(|id| st.refs.borrow().get(*id).is_none_or(mine));
    st.finalizers.borrow_mut().extend(later);
    for id in now {
        // JS cannot run, so no exception comes out; one that does has nobody to go to.
        let _ = finalize(cx, st, id);
    }
    for tracked in [true, false] {
        loop {
            // A finalizer can make and delete references, so the next one is looked up each time it can
            // have changed something.
            let mut left: Vec<(u64, SlabId)> = {
                let refs = st.refs.borrow();
                refs.ids()
                    .filter_map(|id| Some((refs.get(id)?, id)))
                    .filter(|(r, _)| mine(r) && r.tracked == tracked)
                    .map(|(r, id)| (r.order, id))
                    .collect()
            };
            if left.is_empty() {
                break;
            }
            left.sort_unstable_by(|a, b| b.cmp(a));
            for (_, id) in left {
                let _ = finalize(cx, st, id);
                // A record of the addon that it did not delete: it ends with the env.
                delete(cx, st, id);
            }
        }
    }
}

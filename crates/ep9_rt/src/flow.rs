//! Flows: the work of a library function that waits for values of the program, in Rust (H40 hooks HH-18
//! and HH-19). What node writes as an `async` function is a list of steps here: a step ends with the value
//! that it waits for and the number of the next step.
//!
//! ```text
//!  async function first(list, f) {               struct First;
//!    for await (const x of list)                 impl Flow for First { fn step(cx, s, at, got) {
//!      if (await f(x)) return x;                   match at {
//!  }                                                 0 => { s.iterate(cx, 0, s.get(cx, 2))?; s.next(cx, 0, 1) }
//!                                                    1 => match step_value(cx, got)? {
//!                                                           None => Ok(flow::done(undefined)),
//!                                                           Some(x) => { s.set(cx, 4, x);
//!                                                             let r = cx.call(f, undefined, &[x]);   a throw closes too
//!                                                             .. Ok(flow::wait(r, 2)) } },
//!                                                    2 => ..  s.close(cx, 0, 3)  or  s.next(cx, 0, 1)
//!  flow::start::<First>(cx, (args.callee(), this), [..items])   ─► the promise; step 0 ran
//! ```
//!
//! | What | Here |
//! |---|---|
//! | `await v` | `Ok(flow::wait(v, next))`: step `next` gets the value or the reason. A throw of the `await` itself (a getter `constructor` of `v`) comes there as a reason too, at once |
//! | `await v` with no `try` around it | [`Got::value`] at the start of the next step: a reason goes on as a throw |
//! | `return v` | `Ok(flow::done(v))`: a thenable `v` is waited for, as in an async function |
//! | `throw e` | `Err(cx.throw(e))`: each throw of a step rejects the promise of the flow |
//! | a variable that lives across an `await` | an item of the state ([`FlowState::get`], [`FlowState::set`]). Rust keeps nothing |
//! | `for await` | [`FlowState::iterate`], [`FlowState::next`], [`step_value`], [`FlowState::close`] |
//! | an `async` member with no `await` | [`promise_of`] |
//!
//! Rules (H40 rules 1, 4 and 12): a step holds no borrow of [`crate::state::Shared`], no slab reference and no
//! slice of a buffer across a call into JS or across its end. A step runs from the job loop, so a flow of any
//! number of waits needs the native stack of one step. The order of the jobs is the one of the same `async`
//! function: one job for each `await` of a settled promise, no job for a step that ends.
//!
//! ```text
//!  state (a record that no program sees)    0 promise   1 function   2 this   3 the next step   4.. items
//! ```
//!
//! Items 1 and 2 give the line `at async <function> (node:<module>)` in `error.stack`.
use ep9_vm::{Cx, HostStep, IteratorRecord, JsArray, JsObject, JsResult, Local};

/// The steps of a kind of flow (module docs).
pub(crate) trait Flow {
    /// Step `at` with what the last wait gave. Step 0 runs inside of [`start`] and gets undefined.
    fn step<'s>(cx: &mut Cx<'s>, state: FlowState<'s>, at: u32, got: Got<'s>)
    -> JsResult<Next<'s>>;
}

type Step = for<'s> fn(&mut Cx<'s>, FlowState<'s>, u32, Got<'s>) -> JsResult<Next<'s>>;

/// What a step gets from the wait before it.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Got<'s> {
    Fulfilled(Local<'s>),
    /// The reason of a rejection, or a throw.
    Rejected(Local<'s>),
}

impl<'s> Got<'s> {
    /// `await` with no `try` around it: a reason is thrown.
    pub(crate) fn value(self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        match self {
            Got::Fulfilled(v) => Ok(v),
            Got::Rejected(e) => Err(cx.throw(e)),
        }
    }
}

/// How a step ends: [`wait`], [`done`], [`FlowState::next`], [`FlowState::close`].
#[derive(Debug)]
pub(crate) enum Next<'s> {
    Wait(Local<'s>, u32),
    /// AsyncIteratorClose.
    Close(IteratorRecord<'s>, u32),
    Done(Local<'s>),
}

/// `await v`; then step `next`.
pub(crate) fn wait<'s>(v: impl Into<Local<'s>>, next: u32) -> Next<'s> {
    Next::Wait(v.into(), next)
}

/// `return v`.
pub(crate) fn done<'s>(v: impl Into<Local<'s>>) -> Next<'s> {
    Next::Done(v.into())
}

/// The places of a state (module docs).
const PROMISE: u32 = 0;
const STEP: u32 = 3;
const ITEMS: u32 = 4;

/// The most items of a flow. A flow with a list has the list as an item.
const MOST: usize = 16;

/// The step number while [`Cx::async_iterator_close`] runs. A close with no wait calls the step inside of
/// it: the step leaves what it got here, and [`drive`] goes on. So no number of closes needs more stack.
const CLOSING: i32 = -1;

/// The state of a flow (module docs). Stack-only, as each `Local`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FlowState<'s>(Local<'s, JsArray>);

impl<'s> FlowState<'s> {
    fn at(self, cx: &Cx<'s>, i: u32) -> Local<'s> {
        let v = cx.dense_element(self.0, u64::from(i));
        debug_assert!(v.is_some(), "a flow has no place {i}");
        v.unwrap_or(Local::undefined())
    }

    fn put(self, cx: &mut Cx<'s>, i: u32, v: impl Into<Local<'s>>) {
        let (i, v) = (u64::from(i), v.into());
        debug_assert!(
            cx.dense_element(self.0, i).is_some(),
            "a flow has no place {i}"
        );
        if !cx.set_dense_item(self.0, i, v) {
            // The fast paths of the engine are off (tests): a Set of an own data property of a list that no
            // program sees. It cannot throw.
            let set = cx.set_index(self.0, i, v, true);
            debug_assert!(set.is_ok(), "a flow has no place {i}");
        }
    }

    /// Item `i` of [`start`].
    pub(crate) fn get(self, cx: &Cx<'s>, i: u32) -> Local<'s> {
        self.at(cx, ITEMS + i)
    }

    /// Item `i` is `v` from now on.
    pub(crate) fn set(self, cx: &mut Cx<'s>, i: u32, v: impl Into<Local<'s>>) {
        self.put(cx, ITEMS + i, v);
    }

    /// The state as a value, for a function that has it as its closure data.
    pub(crate) fn record(self) -> Local<'s, JsArray> {
        self.0
    }

    /// The state of [`FlowState::record`].
    pub(crate) fn of_record(record: Local<'s, JsArray>) -> FlowState<'s> {
        FlowState(record)
    }

    /// The `this` of the call that began the flow.
    pub(crate) fn this(self, cx: &Cx<'s>) -> Local<'s> {
        self.at(cx, 2)
    }

    /// The head of `for await (x of obj)`: items `i` and `i + 1` are the iterator and its `next` from now
    /// on.
    pub(crate) fn iterate(
        self,
        cx: &mut Cx<'s>,
        i: u32,
        obj: impl Into<Local<'s>>,
    ) -> JsResult<()> {
        let it = cx.get_async_iterator(obj)?;
        self.set(cx, i, it.iterator());
        self.set(cx, i + 1, it.next_method());
        Ok(())
    }

    /// The next step of the iterator at item `i`: step `next` gets the result, for [`step_value`].
    pub(crate) fn next(self, cx: &mut Cx<'s>, i: u32, next: u32) -> JsResult<Next<'s>> {
        let (it, f) = (self.get(cx, i), self.get(cx, i + 1));
        Ok(wait(cx.call(f, it, &[])?, next))
    }

    /// Leaves the loop over the iterator at item `i` (`break`, `return` or a throw of the body); then step
    /// `next`, with undefined or the reason of a close that failed. A body that threw goes on with its own
    /// error (an item): it does not look at the reason.
    pub(crate) fn close(self, cx: &mut Cx<'s>, i: u32, next: u32) -> JsResult<Next<'s>> {
        let (it, f) = (self.get(cx, i), self.get(cx, i + 1));
        let Some(it) = it.as_object() else {
            return Err(cx.throw_type_error("ep9: a flow closes an iterator that it has not"));
        };
        Ok(Next::Close(IteratorRecord::of(it, f), next))
    }
}

/// The start of the step behind [`FlowState::next`]: the next value of the loop, or `None` at its end. After an
/// `Err` the iterator is done: nobody closes it.
pub(crate) fn step_value<'s>(cx: &mut Cx<'s>, got: Got<'s>) -> JsResult<Option<Local<'s>>> {
    let result = got.value(cx)?;
    cx.iterator_result_value(result)
}

/// Begins the flow `F` with these items, runs its step 0 and gives its promise. `origin`: the host function
/// that runs (`args.callee()`) and its `this`, for the lines of a stack trace. `Err`: a termination.
pub(crate) fn start<'s, F: Flow>(
    cx: &mut Cx<'s>,
    origin: (impl Into<Local<'s>>, Local<'s>),
    items: &[Local<'s>],
) -> JsResult<Local<'s, JsObject>> {
    begin(cx, (origin.0.into(), origin.1), items, F::step, resume::<F>)
}

fn begin<'s>(
    cx: &mut Cx<'s>,
    (f, this): (Local<'s>, Local<'s>),
    items: &[Local<'s>],
    step: Step,
    resume: HostStep,
) -> JsResult<Local<'s, JsObject>> {
    let promise = new_promise(cx);
    let mut all = [Local::undefined(); ITEMS as usize + MOST];
    let head = [promise.into(), f, this, Local::int32(0)];
    let len = head.len() + items.len();
    for (to, v) in all.iter_mut().zip(head.iter().chain(items)) {
        *to = *v;
    }
    let Some(all) = all.get(..len) else {
        return Err(cx.throw_type_error("ep9: a flow with too many items"));
    };
    let state = FlowState(cx.new_record(all));
    let got = Got::Fulfilled(Local::undefined());
    if let Some(ended) = drive(cx, state, 0, got, step, resume)? {
        settle(cx, promise, ended)?;
    }
    Ok(promise)
}

/// The [`HostStep`] of the flow `F`: the only code that each kind of flow has of its own.
fn resume<'s, F: Flow>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    value: Local<'s>,
    rejected: bool,
) -> JsResult<()> {
    go_on(cx, FlowState(state), value, rejected, F::step, resume::<F>)
}

fn go_on<'s>(
    cx: &mut Cx<'s>,
    state: FlowState<'s>,
    value: Local<'s>,
    rejected: bool,
    step: Step,
    resume: HostStep,
) -> JsResult<()> {
    match state
        .at(cx, STEP)
        .as_int32()
        .and_then(|n| u32::try_from(n).ok())
    {
        Some(at) => {
            let got = if rejected {
                Got::Rejected(value)
            } else {
                Got::Fulfilled(value)
            };
            let Some(ended) = drive(cx, state, at, got, step, resume)? else {
                return Ok(());
            };
            match state.at(cx, PROMISE).as_object() {
                Some(promise) => settle(cx, promise, ended),
                None => Err(cx.throw_type_error("ep9: a flow has no promise")),
            }
        }
        // `CLOSING`: `drive` is below this call.
        None => {
            let got = cx.new_record(&[value, Local::boolean(rejected)]);
            state.put(cx, STEP, got);
            Ok(())
        }
    }
}

/// Runs steps until one waits (`None`) or ends the flow: its value or its throw. `Err`: a termination. A step
/// that starts with no job between takes a unit of the interrupt budget, as the back edge of a loop of JS.
fn drive<'s>(
    cx: &mut Cx<'s>,
    state: FlowState<'s>,
    mut at: u32,
    mut got: Got<'s>,
    step: Step,
    resume: HostStep,
) -> JsResult<Option<JsResult<Local<'s>>>> {
    loop {
        match step(cx, state, at, got) {
            Ok(Next::Wait(v, next)) => {
                state.put(cx, STEP, Local::int32(next.cast_signed()));
                at = next;
                match cx.await_host(v, resume, state.0) {
                    Ok(()) => return Ok(None),
                    // PromiseResolve threw: a throw at the `await`.
                    Err(t) => got = Got::Rejected(cx.catch_exception(t)?),
                }
            }
            Ok(Next::Close(it, next)) => {
                state.put(cx, STEP, Local::int32(CLOSING));
                cx.async_iterator_close(&it, resume, state.0)?;
                let left = state.at(cx, STEP);
                state.put(cx, STEP, Local::int32(next.cast_signed()));
                let Some(left) = left.as_array() else {
                    return Ok(None);
                };
                at = next;
                let place = |cx: &Cx<'s>, i| cx.dense_element(left, i);
                let v = place(cx, 0).unwrap_or(Local::undefined());
                got = match place(cx, 1).and_then(|r| r.as_bool()) {
                    Some(true) => Got::Rejected(v),
                    _ => Got::Fulfilled(v),
                };
            }
            Ok(Next::Done(v)) => return Ok(Some(Ok(v))),
            Err(t) => return Ok(Some(Err(t))),
        }
        cx.poll_interrupt()?;
    }
}

/// `promise` gets the value or the throw.
fn settle<'s>(
    cx: &mut Cx<'s>,
    promise: Local<'s, JsObject>,
    ended: JsResult<Local<'s>>,
) -> JsResult<()> {
    match ended {
        Ok(v) => cx.resolve_pending(promise, v),
        Err(t) => {
            let e = cx.catch_exception(t)?;
            cx.reject_promise(promise, e);
            Ok(())
        }
    }
}

/// A member that node writes as `async` and that has no `await`: `f` runs now, and its value or its throw goes
/// into the promise. `Err`: a termination.
pub(crate) fn promise_of<'s>(
    cx: &mut Cx<'s>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<Local<'s>>,
) -> JsResult<Local<'s, JsObject>> {
    let promise = new_promise(cx);
    let ended = f(cx);
    settle(cx, promise, ended)?;
    Ok(promise)
}

/// A pending promise of the current realm, that of the host function.
fn new_promise<'s>(cx: &mut Cx<'s>) -> Local<'s, JsObject> {
    let proto = cx.intrinsic(ep9_vm::IntrinsicId::PromisePrototype);
    cx.new_promise(proto)
}

#[cfg(test)]
mod tests;

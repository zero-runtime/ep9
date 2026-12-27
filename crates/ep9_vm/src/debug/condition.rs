//! The condition of a breakpoint: true lets the breakpoint pause.
//!
//! ```text
//! first hit:  the function around the text (`eval.rs`) --direct_eval--> unit 1 --+ kept here
//!             eval("<text>") inside of it              --direct_eval--> unit 2 --+
//! later hits: the same 2 compiles --[`direct_eval`]--> a new closure of function 0 of the kept unit
//! ```
//!
//! A unit lives as long as the isolate, so a condition in a hot loop must not load one at each hit.
//! The key of a kept unit is every input of its compile. An `eval` that the text itself calls is kept
//! too; the text of another program function is not.

use core::cell::RefCell;
use std::rc::Rc;

use ep9_bytecode::EvalContext;
use ep9_value::JsResult;

use crate::abi::{Cx, EVAL_FILE, JsFunction, JsString, Local};
use crate::eval_cache::{EvalSite, calling_function};
use crate::object;
use crate::unit::{EvalPrivateName, EvalReceiver, FunctionInfo};

use super::{DebugState, eval, state};

/// The most units of one condition. The function around the text changes only with the names that a
/// frame has, and with those that are in their TDZ.
const MAX_UNITS: usize = 32;

/// A condition.
pub(super) struct Condition {
    pub text: Box<str>,
    units: RefCell<Vec<Kept>>,
}

/// A unit that a compile of [`Condition::text`] made.
struct Kept {
    text: Box<str>,
    context: EvalContext,
    /// The calling function and the position of the call ([`EvalSite`]).
    caller: (u32, u32),
    position: u64,
    /// Function 0 of the unit.
    entry: *const FunctionInfo,
}

impl Condition {
    /// The condition `text`, `None` for an empty one: it holds.
    pub(super) fn new(text: &str) -> Option<Rc<Condition>> {
        (!text.trim().is_empty()).then(|| {
            Rc::new(Condition {
                text: text.into(),
                units: RefCell::default(),
            })
        })
    }

    /// Runs `evaluate` with the units of this condition at hand.
    pub(super) fn with<R>(self: &Rc<Self>, d: &DebugState, evaluate: impl FnOnce() -> R) -> R {
        *d.condition.borrow_mut() = Some(Rc::clone(self));
        let r = evaluate();
        *d.condition.borrow_mut() = None;
        r
    }

    /// Function 0 of the unit that an earlier hit made of the same direct eval.
    fn unit(
        &self,
        text: &str,
        ctx: &EvalContext,
        site: &EvalSite,
        private: &[EvalPrivateName],
    ) -> Option<*const FunctionInfo> {
        let units = self.units.borrow();
        let caller = calling_function(site.function);
        let known = units.iter().find(|k| {
            k.caller == caller
                && k.position == site.position
                && *k.text == *text
                && k.context == *ctx
        })?;
        // SAFETY: the info of a unit function lives until the isolate drops.
        let unit = unsafe { &*known.entry }.loaded_unit()?;
        // (their places in the context chain are no input of the compile)
        (*unit.eval_private == *private).then_some(known.entry)
    }

    /// Keeps the unit of `entry`, its function 0.
    fn keep(&self, text: &str, ctx: &EvalContext, site: &EvalSite, entry: *const FunctionInfo) {
        if self.calls_at(site) && self.units.borrow().len() < MAX_UNITS {
            self.units.borrow_mut().push(Kept {
                text: text.into(),
                context: ctx.clone(),
                caller: calling_function(site.function),
                position: site.position,
                entry,
            });
        }
    }

    /// Whether the condition calls direct eval at `site`: the evaluation itself, or a kept unit.
    fn calls_at(&self, site: &EvalSite) -> bool {
        site.position == eval::position()
            || self.units.borrow().iter().any(|k| {
                // SAFETY: the info of a unit function lives until the isolate drops.
                let unit = unsafe { &*k.entry }.loaded_unit();
                unit.is_some_and(|u| u.index == calling_function(site.function).0)
            })
    }
}

/// [`Cx::direct_eval`] with a debugger: the units of the condition that runs now are kept.
#[cold]
#[inline(never)]
pub(crate) fn direct_eval<'s>(
    cx: &mut Cx<'s>,
    source: Local<'s, JsString>,
    ctx: &EvalContext,
    site: EvalSite,
    private: Box<[EvalPrivateName]>,
) -> JsResult<Local<'s, JsFunction>> {
    let rt = cx.inner().rt();
    let text = cx.eval_text(source)?;
    let condition = state(rt).and_then(|d| d.condition.borrow().clone());
    let Some(condition) = condition else {
        let c = cx.compile_eval_cached(&text.text, ctx, Some(&site))?;
        let f = cx.load_kept(c, EVAL_FILE, site.context, EvalReceiver::of(ctx), private);
        cx.keep_text(f, text);
        return Ok(f);
    };
    if let Some(entry) = condition.unit(&text.text, ctx, &site, &private) {
        let f = object::new_function(rt, entry, site.context);
        return Ok(Local::from_bits(f));
    }
    let c = cx.compile_eval_cached(&text.text, ctx, Some(&site))?;
    let f = cx.load_kept(c, EVAL_FILE, site.context, EvalReceiver::of(ctx), private);
    condition.keep(&text.text, ctx, &site, object::function_info(f.bits()));
    cx.keep_text(f, text);
    Ok(f)
}

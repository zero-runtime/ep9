//! Calls and leaves.
//!
//! ```text
//!  Math.sqrt(x)       CheckIs callee {h} ; CheckNumber x ; Float64(Sqrt)          no call
//!  parseInt(o.i)      CheckIs callee {h} ; CheckInt32                            no call
//!  f(x), a leaf       CheckIs callee {h} ; the nodes of its body (leaf.rs)        no call
//!  o.m(x), 2 leaves   Is callee {h} ; Branch ; body 1 | CheckIs {k} ; body 2      no call
//!  Fallback::Call     CallAny with the state before the call ; acc = its result
//!  Fallback::Leave    LeaveT0 with the state ; the block ends (also a switch on what may be no int32)
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | L1 | The operands of a call are in the state, so the sync puts them into their slots. The one input of `CallAny` is the new.target of a construct |
//! | L2 | Rule V5: a value that lives on after a call must be in the state. `FrameWord` and `UnitConst` values are loaded again after it: [`Memo::call`](super::memo::Memo::call) |
//! | L3 | A call is typed if the fact has one callee and the row of the slot names one of the same sort: a builtin for a function of `Math`, or the same JS function. The row then says which cell the callee must be. Another cell leaves to the call, also another closure of the same function |
//! | L4 | A function of `Math` reads no object and calls nothing, so with numbers as arguments the call is the operation. An argument that is no number leaves: T0 runs `ToNumber`. An argument that is no number for certain makes the call generic (rule B8) |
//! | L5 | The checks of the callee and of the arguments have the slot of the call. Two exits there make the call generic |
//! | L6 | A body that reads `this` gets the receiver of the call (rule T5 of `leaf.rs`). The receiver of most calls has a check of its shape, from the load of the method. Where nothing says that it is an object and the function is sloppy, a [`Op::CheckObject`] comes first |
//! | L7 | **A method.** The record of a call is a sample: a site that ran can have none, and a site with 2 callees can name one. But a callee that is the field of a prototype is known by the load: the rows [`LiveIds::methods`](crate::request::LiveIds::methods) name what each field had. With one holder the call goes on as if the record had named the function. With more, the callee is a [`Op::LoadCases`], and the call is a branch on it with one body for each function that has one. Any other callee leaves. If one of the functions has no body, there is a call for it with its frame written in place (rule L11), for `MOST_KNOWN` functions at most, and the last one of these calls is for any other callee too. The rows are a guess: the code compares the function itself |
//! | L8 | `parseInt` of an int32, with no radix, with 10 or with `undefined`, is that int32: its text in base 10 is read back as the same number. The argument of most calls is a string, and no fact of the site says what it was. So the call is a node only for an int32 for certain, and for a load of a field that had int32 values only (rule L9 of `prop.rs`), which gets a check. Any other argument is left to the call |
//! | L9 | **The call of form T.** A frame of form T code can leave the native stack: the callee is a jump away, and comes back to a marker in this text, as to a site of T1 ([`Graph::sites`](crate::ir::Graph::sites)). So the call costs what it costs in T1. Nothing but the frame lives over it: no register, and no native slot (rule K11 of `regalloc`). Rule L2 says that each value is there. A construct is the same with 2 frames, and T1 has the text for it. A call with a spread argument or with more than 255 arguments, and each call of form N, is a table call |
//! | L11 | **A direct call.** A site of rule L9 whose fact names one function of bytecode writes the frame itself and jumps to the code of the function: the parameters, the registers and the receiver are known, so what the shared text of a site asks for each call is known too. What is left is the callee, its code, the end of the stack and the budget. Any other answer goes the way of rule L9, and no exit counts. A function of the unit of the code is known by its number, one of the JIT by its cell |
//! | L12 | **A construct in a body** is an object that the text makes (`make.rs`), or the body goes: the function is called and has the object in its own text. In the JIT a construct with no row may stay a call, if the function of the body has its feedback vector: the text of a construct reads it. In a unit it may not: nobody knows at the build if the function will have one |
//! | L10 | **Unit text names a function by its number in the unit.** With no rows a call has a body if its fact names one function of the unit of the code. The check of the callee takes any closure of the function ([`Op::CheckTarget`]), and the context of the body is the one of the callee itself The check proves the realm too: each run of a script loads a unit of its own, so all closures of one function are of one realm |

use ep9_bytecode::{Instruction, Opcode, Register};
use ep9_facts::{FunctionRef, IcState, SlotFacts};

use super::iter;
use super::leaf::{self, Receiver};
use super::num::{self, never};
use super::prop::{Fits, field_of};
use super::{Builder, Done};
use crate::effects::Fallback;
use crate::ir::{
    Case, Direct, FieldAt, FloatCall, FloatFn, FloatOp, Get, Guard, Int32Op, JsValue, NodeId, Op,
    Site, Ty, Who,
};
use crate::request::{Callee, Control, LiveMethod, MathFn, Refusal, Signature, Target};

/// Builds the instruction of `b`.
pub fn build(b: &mut Builder<'_>) -> Result<Done, Refusal> {
    let bad = Refusal::Bytecode(b.bc());
    if matches!(
        b.cfg.insns[b.at].fallback,
        Fallback::Leave | Fallback::Switch
    ) {
        if b.body.is_some() {
            return Err(bad);
        }
        b.safepoint(Op::LeaveT0)?;
        b.ended = true;
        return Ok(Done::Typed);
    }
    // Only a construct reads the accumulator: it is new.target.
    if b.cfg.acc_is_live(b.at) != (b.cfg.insns[b.at].opcode == Opcode::Construct) {
        return Err(bad);
    }
    if let Some(v) = typed(b)? {
        b.env.acc = Some(v);
        return Ok(Done::Typed);
    }
    if b.in_leaf() || slower(b)? {
        return Err(bad);
    }
    let mut site = site(b)?;
    if let (Some(site), Some(call)) = (&mut site, Call::of(&b.insn()?)) {
        site.direct = direct(b, &call)?;
    }
    b.env.acc = Some(any(b, site)?);
    Ok(Done::Typed)
}

/// True if the instruction makes its function too slow for a body: a construct that is a call here (rule L12).
fn slower(b: &Builder<'_>) -> Result<bool, Refusal> {
    let insn = b.insn()?;
    if insn.opcode != Opcode::Construct || !b.in_body() {
        return Ok(false);
    }
    let live = b.req.live;
    let made = live.is_some_and(|l| l.constructor(insn.unsigned(3)).is_some());
    Ok(made || !b.req.has_vector || b.req.target != Target::Jit)
}

/// A call that is one in the graph.
fn any(b: &mut Builder<'_>, site: Option<Site>) -> Result<NodeId, Refusal> {
    let n = b.safepoint(Op::CallAny)?;
    b.g.sites.extend(site.map(|s| (n, s)));
    let state = b.state()?;
    let g = &b.g;
    // Only the registers: the accumulator of a construct is `new.target`, and it is gone after the call.
    let regs = g.frame(state).regs.iter();
    let homes: Vec<JsValue> = regs.map(|&(_, v)| g.js(v)).collect();
    b.memo.call(|v| g.const_node(v) || homes.contains(&g.js(v)));
    Ok(n)
}

/// The call behind the bodies of [`leaf::switch`], for any other function. `known`: most likely it is this one,
/// and its frame is written in place (rule L11).
pub(super) fn others(b: &mut Builder<'_>, known: Option<Direct>) -> Result<NodeId, Refusal> {
    let mut site = site(b)?;
    if let Some(site) = &mut site {
        site.direct = known;
    }
    any(b, site)
}

/// The operands of the call at `b`, if it goes to its callee with no Rust between (rule L9).
fn site(b: &Builder<'_>) -> Result<Option<Site>, Refusal> {
    let threaded = b.req.control == Control::Threaded && b.req.layout.rt.call_site != 0;
    // The offset is in 3 bytes of a register, on x86-64 (`Mach::site_call`).
    if !threaded || b.bc() >= 1 << 24 {
        return Ok(None);
    }
    let insn = b.insn()?;
    let most = u32::from(u8::MAX);
    if insn.opcode == Opcode::Construct {
        let (list, count) = (insn.register(1).to_operand(), insn.unsigned(2));
        return Ok(
            (count + b.req.layout.runtime.construct_stub <= most).then(|| Site {
                callee: insn.register(0),
                this: None,
                args: (0..count as i32)
                    .map(|i| Register::from_operand(list + i))
                    .collect(),
                new: Some(insn.unsigned(3)),
                direct: None,
            }),
        );
    }
    let call = Call::of(&insn).filter(|c| c.args.len() as u32 <= most);
    Ok(call.map(|c| Site {
        direct: None,
        callee: c.callee,
        this: c.this,
        args: c.args,
        new: None,
    }))
}

/// The function that `call` always calls, if its frame can be written in place (rule L11).
fn direct(b: &mut Builder<'_>, call: &Call) -> Result<Option<Direct>, Refusal> {
    let Some((who, is)) = one(b, call) else {
        return Ok(None);
    };
    let to = frame(b, call, who, is);
    if let (Some(_), Some(guard)) = (to, b.guard_at(call.slot)) {
        object(b, call, &[is], guard)?;
    }
    Ok(to)
}

/// The function that the record of `call` names, and what its frame needs.
fn one(b: &Builder<'_>, call: &Call) -> Option<(Who, Signature)> {
    let (SlotFacts::Call(facts), _) = b.fact(call.slot)? else {
        return None;
    };
    let &[FunctionRef::Js { unit, function }] = &facts.callees.targets[..] else {
        return None;
    };
    let (who, is): (Who, Signature) = if b.req.target == Target::Jit {
        let row = b.req.live?.direct(call.slot)?;
        (Who::Cell(row.callee), row.is)
    } else if unit == b.req.facts.header().unit_hash {
        let is = b.req.signatures.get(function as usize)?;
        (Who::Function(function), *is)
    } else {
        return None;
    };
    Some((who, is))
}

/// The receiver of `call`, for a sloppy function that gets it as it is.
fn sloppy(b: &Builder<'_>, call: &Call, is: &Signature) -> Option<NodeId> {
    let sloppy = is.flags & b.req.layout.function.flag_strict == 0;
    b.reg(call.this.filter(|_| sloppy)?).ok()
}

/// Checks that the receiver of `call` is an object, if one of the functions `all` is sloppy.
fn object(
    b: &mut Builder<'_>,
    call: &Call,
    all: &[Signature],
    guard: Guard,
) -> Result<(), Refusal> {
    if let Some(this) = all.iter().find_map(|is| sloppy(b, call, is))
        && !b.ty(b.state_form(this)).is(Ty::RECEIVER)
    {
        let this = b.tagged(this);
        b.check(Op::CheckObject, &[this], guard)?;
    }
    Ok(())
}

/// The frame of `who` for `call`, if it can be written in place. The caller checks the receiver ([`object`]).
fn frame(b: &Builder<'_>, call: &Call, who: Who, is: Signature) -> Option<Direct> {
    let f = &b.req.layout.function;
    let never = f.flag_generator | f.flag_async | f.flag_async_generator | f.flag_class_constructor;
    let most = u32::from(u8::MAX);
    if is.flags & never != 0 || is.parameter_count > most {
        return None;
    }
    if sloppy(b, call, &is).is_some_and(|this| b.ty(b.state_form(this)).disjoint(Ty::RECEIVER)) {
        return None;
    }
    Some(Direct {
        who,
        params: is.parameter_count,
        registers: is.register_count,
        global: is.flags & f.flag_strict == 0 && call.this.is_none(),
    })
}

/// The most functions with no body that a call with more than one target looks for (rule L7).
const MOST_KNOWN: usize = 4;

/// The functions that a call can have (rule L7).
#[derive(Default)]
struct Targets {
    /// Those with an inlinee.
    all: Vec<(Who, u32)>,
    /// Those with none.
    large: Vec<(Who, Signature)>,
    /// There can be one more.
    others: bool,
}

impl Targets {
    /// The one function `who`, the inlinee `i`.
    fn one(who: Who, i: u32) -> Targets {
        Targets {
            all: vec![(who, i)],
            ..Targets::default()
        }
    }
}

/// The operands of a call.
struct Call {
    callee: Register,
    /// `None`: the receiver is `undefined`.
    this: Option<Register>,
    args: Vec<Register>,
    slot: u32,
}

impl Call {
    /// `None` for an opcode that spreads an argument.
    fn of(insn: &Instruction<'_>) -> Option<Call> {
        use Opcode as O;
        // The first argument and the slot. A list has its length before the slot.
        let (first, slot) = match insn.opcode {
            O::CallUndefinedReceiver0 => (1, 1),
            O::CallUndefinedReceiver1 => (1, 2),
            O::CallUndefinedReceiver2 => (1, 3),
            O::CallProperty0 => (2, 2),
            O::CallProperty1 => (2, 3),
            O::CallProperty2 => (2, 4),
            O::CallUndefinedReceiver | O::CallProperty | O::CallAnyReceiver => {
                // The receiver is the first one of the list, but for the calls that have none.
                let has = insn.opcode != O::CallUndefinedReceiver;
                let (list, count) = (insn.register(1).to_operand(), insn.unsigned(2) as i32);
                if has && count == 0 {
                    return None;
                }
                let args = (i32::from(has)..count).map(|i| Register::from_operand(list + i));
                return Some(Call {
                    callee: insn.register(0),
                    this: has.then(|| Register::from_operand(list)),
                    args: args.collect(),
                    slot: insn.unsigned(3),
                });
            }
            _ => return None,
        };
        Some(Call {
            callee: insn.register(0),
            this: (first == 2).then(|| insn.register(1)),
            args: (first..slot).map(|i| insn.register(i)).collect(),
            slot: insn.unsigned(slot),
        })
    }
}

/// The result of a call that is no call in the graph (rules L3 and L7).
fn typed(b: &mut Builder<'_>) -> Result<Option<NodeId>, Refusal> {
    if b.cfg.insns[b.at].opcode == Opcode::Construct {
        return super::make::construct(b);
    }
    let Some(call) = Call::of(&b.insn()?) else {
        return Ok(None);
    };
    let Some(guard) = b.guard_at(call.slot) else {
        return Ok(None);
    };
    let facts = match b.fact(call.slot) {
        Some((SlotFacts::Call(f), _)) => Some(&f.callees),
        _ => None,
    };
    let callee = b.reg(call.callee)?;
    let this = match call.this {
        Some(r) => b.reg(r)?,
        None => {
            let undefined = b.g.values.undefined;
            b.constant(undefined)
        }
    };
    let mut args = Vec::with_capacity(call.args.len());
    for &r in &call.args {
        args.push(b.reg(r)?);
    }
    // The record of a call is a sample: the load knows more.
    let one = facts.filter(|f| f.state == IcState::Monomorphic);
    let many = |t: &Targets| t.all.len() + t.large.len() > 1;
    if let Some(targets) = methods(b, callee).filter(|t| one.is_none() || many(t)) {
        return bodies(b, callee, targets, (this, &args), call.slot, guard);
    }
    let Some(facts) = one else {
        return Ok(None);
    };
    let Some(&row) = b.req.live.and_then(|l| l.call(call.slot)) else {
        let Some((who, i)) = of_unit(b, &facts.targets) else {
            return Ok(None);
        };
        let targets = Targets::one(who, i);
        return bodies(b, callee, targets, (this, &args), call.slot, guard);
    };
    match (&facts.targets[..], row.is) {
        (&[FunctionRef::Builtin(_)], Callee::Math(f)) => {
            let Some((x, y)) = operands(b, f, &args) else {
                return Ok(None);
            };
            let callee = b.tagged(callee);
            b.check(Op::CheckIs(row.callee), &[callee], guard)?;
            b.g.asked.calls += 1;
            math(b, f, x, y, guard).map(Some)
        }
        (&[FunctionRef::Builtin(_)], Callee::ArrayNext) => {
            iter::next(b, callee, this, row.callee, guard)
        }
        (&[FunctionRef::Builtin(_)], Callee::ParseInt) => {
            let Some(x) = parsed(b, &args) else {
                return Ok(None);
            };
            let callee = b.tagged(callee);
            b.check(Op::CheckIs(row.callee), &[callee], guard)?;
            b.g.asked.calls += 1;
            b.int32(x, guard).map(Some)
        }
        (&[FunctionRef::Builtin(_)], Callee::CharCodeAt) => {
            // With an index that is no int32 or outside, the result can be a NaN.
            let index = args.first().copied();
            let index = index.unwrap_or_else(|| b.int(0));
            if b.ty(this).disjoint(Ty::STRING) || b.ty(index).disjoint(Ty::INT32) {
                return Ok(None);
            }
            let callee = b.tagged(callee);
            b.check(Op::CheckIs(row.callee), &[callee], guard)?;
            b.g.asked.calls += 1;
            let text = b.tagged(this);
            let text = b.check(Op::CheckString, &[text], guard)?;
            let index = b.int32(index, guard)?;
            b.settle();
            let (block, bc, state) = (b.block, b.bc(), b.state()?);
            let n =
                b.g.push_guard(block, bc, Op::CodeUnit, &[text, index], state, guard);
            Ok(Some(n))
        }
        (&[target], Callee::Body(i)) if leaf::is(b, i, target) => bodies(
            b,
            callee,
            Targets::one(Who::Cell(row.callee), i),
            (this, &args),
            call.slot,
            guard,
        ),
        _ => Ok(None),
    }
}

/// What the frame of the inlinee `i` needs.
fn inlinee(b: &Builder<'_>, i: u32) -> Option<Signature> {
    let f = b.req.inlinees.get(i as usize)?;
    Some(Signature {
        parameter_count: f.parameter_count,
        register_count: f.register_count,
        flags: f.flags,
    })
}

/// The one function `targets` names, if it is one of the unit of the code and has a body (rule L10).
fn of_unit(b: &Builder<'_>, targets: &[FunctionRef]) -> Option<(Who, u32)> {
    let &[target @ FunctionRef::Js { unit, function }] = targets else {
        return None;
    };
    if b.req.target == Target::Jit || unit != b.req.facts.header().unit_hash {
        return None;
    }
    let i = (0..b.req.inlinees.len() as u32).find(|&i| leaf::is(b, i, target))?;
    Some((Who::Function(function), i))
}

/// The functions that `callee` can be, if it is a method: a field of one prototype or more.
fn methods(b: &Builder<'_>, callee: NodeId) -> Option<Targets> {
    let mut v = callee;
    while b.g.node(v).op.same_js_value() {
        v = *b.g.node(v).ins.first()?;
    }
    let live = b.req.live?;
    let load = b.g.node(v);
    // The holder and the field, for each case.
    let fields: Vec<Option<(u32, FieldAt)>> = match load.op {
        Op::LoadCases(list) => {
            let cases = b.g.cases_of(list).iter();
            let of = |c: &Case| match c.get {
                Get::Holder { holder, at, .. } => Some((holder, at)),
                _ => None,
            };
            cases.map(of).collect()
        }
        Op::LoadField { offset } | Op::LoadSlotsField { offset } => {
            let Op::CheckValid { holder, .. } = b.g.node(*load.ins.first()?).op else {
                return None;
            };
            let at = match load.op {
                Op::LoadField { .. } => FieldAt::Inside(offset),
                _ => FieldAt::Outside(offset),
            };
            vec![Some((holder, at))]
        }
        _ => return None,
    };
    let mut to = Targets::default();
    for field in fields {
        let row = field.and_then(|(holder, at)| {
            let here = |handler| field_of(b.req.layout, handler) == Some((at, Fits::Any));
            live.methods_of(holder).iter().find(|m| here(m.handler))
        });
        let Some(&LiveMethod { callee, is, .. }) = row else {
            to.others = true;
            continue;
        };
        let who = match b.req.target {
            Target::Jit => Who::Cell(callee),
            Target::Unit { .. } => Who::Function(callee),
        };
        match is {
            Callee::Body(i) if to.all.iter().all(|a| a.0 != who) => to.all.push((who, i)),
            Callee::Large(is) if to.large.iter().all(|a| a.0 != who) => to.large.push((who, is)),
            Callee::Body(_) | Callee::Large(_) => {}
            _ => to.others = true,
        }
    }
    Some(to)
}

/// The bodies of the functions that the callee can be (rules L6 and L7), and the calls of the others.
fn bodies(
    b: &mut Builder<'_>,
    callee: NodeId,
    targets: Targets,
    (this, args): (NodeId, &[NodeId]),
    slot: u32,
    guard: Guard,
) -> Result<Option<NodeId>, Refusal> {
    // The receivers first: a call that stays one for its receiver is not counted as lost (rule T10 of
    // `leaf.rs`), so nothing is built for it.
    let mut checked = false;
    let (mut large, others) = (targets.large, targets.others);
    let mut all: Vec<(Who, u32, u8)> = targets.all.iter().map(|&(who, i)| (who, i, 0)).collect();
    all.retain(|&(who, i, _)| match leaf::receiver(b, i, this) {
        None | Some(Receiver::Other) => {
            large.extend(inlinee(b, i).map(|is| (who, is)));
            false
        }
        Some(how) => {
            checked |= how == Receiver::Checked;
            true
        }
    });
    loop {
        // The form of each body: a leaf, one with a frame, none.
        let mut arms = Vec::with_capacity(all.len());
        let mut rest = large.clone();
        let mut checked = checked;
        for (who, i, form) in &mut all {
            while *form < 2 {
                // Rule T14 of `leaf.rs`.
                let framed = *form == 1;
                let how = framed.then(|| leaf::frame_receiver(b, *i, this));
                let fits = !matches!(how, Some(None | Some(Receiver::Other)));
                checked |= how == Some(Some(Receiver::Checked));
                match fits.then(|| leaf::plan(b, *i, framed)).flatten() {
                    Some(plan) => {
                        arms.push((*who, plan));
                        break;
                    }
                    None => *form += 1,
                }
            }
            if *form == 2 {
                rest.extend(inlinee(b, *i).map(|is| (*who, is)));
            }
        }
        let call = others || arms.len() < all.len() || !rest.is_empty();
        // Those whose frames can be written in place.
        let at = Call::of(&b.insn()?).filter(|_| matches!(site(b), Ok(Some(_))));
        let frames = at.iter().flat_map(|call| {
            let one = |&(who, is): &(Who, Signature)| Some((frame(b, call, who, is)?, is));
            rest.iter().filter_map(one)
        });
        let (known, kinds): (Vec<Direct>, Vec<Signature>) = frames.take(MOST_KNOWN).unzip();
        if arms.is_empty() && known.is_empty() || call && b.in_leaf() {
            return Ok(None);
        }
        let mut bad = None;
        // Rule M3 of `make.rs`: with more than 1 way, no body is on all of them.
        let sure = b.sure;
        b.sure &= arms.len() == 1 && !call;
        let done = b.attempt(|b| {
            let callee = b.tagged(callee);
            let this = if checked && !arms.is_empty() {
                let v = b.tagged(this);
                b.check(Op::CheckObject, &[v], guard)?
            } else {
                this
            };
            if let Some(at) = &at {
                object(b, at, &kinds, guard)?;
            }
            let rest = (slot, guard, call.then_some(&known[..]));
            leaf::switch(b, callee, &arms, (this, args), rest, &mut bad)
        });
        b.sure = sure;
        let done = done?;
        // The body that did not fit takes its next form.
        match all.iter_mut().find(|a| Some(a.0) == bad) {
            Some(a) if done.is_none() => a.2 += 1,
            _ => return Ok(done),
        }
    }
}

/// The argument of `parseInt`, if something says that it is an int32 and the base is 10 (rule L8).
fn parsed(b: &mut Builder<'_>, args: &[NodeId]) -> Option<NodeId> {
    let (&x, more) = args.split_first()?;
    let base = more.first().map(|&v| b.g.const_value(v));
    let ten = [b.g.values.undefined, b.g.values.int32(10)];
    if base.is_some_and(|v| v.is_none_or(|v| !ten.contains(&v))) {
        return None;
    }
    (b.known_int32(x).is_some() || b.is_int_field(x)).then_some(x)
}

/// The arguments that `f` reads. `None` with too few, where the result is a constant that nobody asks for,
/// and for one that is no number for certain.
fn operands(b: &Builder<'_>, f: MathFn, args: &[NodeId]) -> Option<(NodeId, Option<NodeId>)> {
    // `max` and `min` take all arguments; the others do not read more than they have.
    let (x, y) = match (f, args) {
        (MathFn::Max | MathFn::Min, &[x, y]) => (x, Some(y)),
        (MathFn::Max | MathFn::Min, _) => return None,
        (MathFn::Imul, &[x, y, ..]) => (x, Some(y)),
        (MathFn::Imul, _) => return None,
        // `hypot` takes all arguments too.
        (MathFn::Call(FloatCall::Hypot), &[x, y]) => (x, Some(y)),
        (MathFn::Call(FloatCall::Hypot), _) => return None,
        (MathFn::Call(f), &[x, y, ..]) if f.two() => (x, Some(y)),
        (MathFn::Call(f), _) if f.two() => return None,
        (_, &[x, ..]) => (x, None),
        _ => return None,
    };
    let bad = never(b, x) || y.is_some_and(|y| never(b, y));
    (!bad).then_some((x, y))
}

/// The function `f` of `Math` on these arguments (rule L4).
fn math(
    b: &mut Builder<'_>,
    f: MathFn,
    x: NodeId,
    y: Option<NodeId>,
    guard: Guard,
) -> Result<NodeId, Refusal> {
    let one = |f| Op::Float64Fn(f);
    let op = match f {
        MathFn::Clz32 => {
            let x = b.truncated(x, guard)?;
            return Ok(b.op(Op::Clz32, &[x]));
        }
        MathFn::Imul | MathFn::Max | MathFn::Min => {
            let y = y.unwrap_or(x);
            let (int, float) = match f {
                MathFn::Max => (Int32Op::Max, FloatOp::Max),
                _ => (Int32Op::Min, FloatOp::Min),
            };
            let v = if f == MathFn::Imul {
                let (x, y) = (b.truncated(x, guard)?, b.truncated(y, guard)?);
                b.op(Op::Int32(Int32Op::Imul), &[x, y])
            } else if let (Some(x), Some(y)) = (b.known_int32(x), b.known_int32(y)) {
                b.op(Op::Int32(int), &[x, y])
            } else {
                let (x, y) = (b.number(x, guard)?, b.number(y, guard)?);
                b.op(Op::Float64(float), &[x, y])
            };
            return Ok(v);
        }
        MathFn::Floor => one(FloatFn::Floor),
        MathFn::Ceil => one(FloatFn::Ceil),
        MathFn::Trunc => one(FloatFn::Trunc),
        MathFn::Round => one(FloatFn::Round),
        MathFn::Abs => one(FloatFn::Abs),
        MathFn::Sign => one(FloatFn::Sign),
        MathFn::Fround => one(FloatFn::Fround),
        MathFn::Sqrt => one(FloatFn::Sqrt),
        MathFn::Call(f) => {
            let x = b.number(x, guard)?;
            let Some(y) = y else {
                return Ok(b.op(Op::Float64Call(f), &[x]));
            };
            let y = b.number(y, guard)?;
            return Ok(num::function(b, f, x, y));
        }
    };
    if let Some(x) = b.known_int32(x) {
        match f {
            // An int32 is its own integer.
            MathFn::Floor | MathFn::Ceil | MathFn::Trunc | MathFn::Round => return Ok(x),
            // The larger one of `x` and `0 - x`, which leaves for -2^31.
            MathFn::Abs => {
                let zero = b.int(0);
                let other = b.check(Op::Int32(Int32Op::Sub), &[zero, x], guard)?;
                return Ok(b.op(Op::Int32(Int32Op::Max), &[x, other]));
            }
            MathFn::Sign => {
                let (low, high) = (b.int(-1), b.int(1));
                let v = b.op(Op::Int32(Int32Op::Max), &[x, low]);
                return Ok(b.op(Op::Int32(Int32Op::Min), &[v, high]));
            }
            _ => {}
        }
    }
    let x = b.number(x, guard)?;
    Ok(b.op(op, &[x]))
}

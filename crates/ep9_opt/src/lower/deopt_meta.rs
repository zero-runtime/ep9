//! The deopt table: what T0 must know to go on after a failed guard, in the H29 byte form that
//! `ep9_vm::deopt` reads.
//!
//! ```text
//!  table   uleb records, uleb consts, const* (8 bytes LE: an immediate Value), record*
//!  record  u8 0 (an exit by speculation), uleb pc, uleb bytecode, uleb counter, uleb slot + 1,
//!          uleb reason, uleb inline frames, inline*, uleb n, value*
//!  inline  uleb call, uleb next (offsets in the caller), uleb argc, uleb params, uleb registers
//!          [uleb objects, object*] if the record has new objects: its first byte is 3 then
//!  object  uleb shape * 2 (in a unit: the slot of its link in the FEEDBACK cell * 2 + 1), uleb n,
//!          (uleb byte offset in the object, u8 place | form << 4, payload)*
//!  value   u8 place | form << 4 | accumulator << 7, [zigzag uleb register], payload
//!            place 0 general register: uleb number       1 native stack: uleb byte offset
//!                  2 constant: uleb index                3 frame slot: zigzag uleb byte offset
//!                  4 new object: uleb index
//!            form  0 Tagged  1 Int32  2 Bool  3 Float64
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | M1 | The records are in the order of their stubs, so sorted by `pc`; two records never have one `pc`. The counter of a record is its index. Those of the guards are first ([`lost_record`]) |
//! | M2 | A record lists the registers that the frame does not have ([`SyncPlan::unsynced`](crate::pass::sync::SyncPlan::unsynced)) and the accumulator, if it is live |
//! | M3 | A value in its home or a constant is a Tagged Value, whatever the form of the node |
//! | M4 | No cell is in the table: a constant is an immediate Value |
//! | M6 | An exit in a body with a frame has the inline frames ([`Inline`]), the outermost one first; `bytecode` is an offset of the innermost function. The record then lists each register of the inline frames that is live, also one whose slot has the value: the reader makes the others `undefined`, and the headers. The function of each frame is a value too, in its header word |
//! | M7 | A register that holds an object of rule F7 of `ir/frame.rs` is always in the record |
//! | M5 | A double register has no dump word of its own in the form: it is a stack place below 128 |

use ep9_bytecode::Register;

use crate::ir::{Graph, Inline, NodeId, Op, Repr};
use crate::mach::Machine;
use crate::pass::Passed;
use crate::regalloc::{Allocation, Loc};
use crate::request::{OptLayout, Refusal};

/// Where the reader finds a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    /// A word of the general dump: below 31.
    Dump(u8),
    /// A byte offset from the native frame pointer of the exit: the double dump, then the spill area.
    Stack(u32),
    /// An immediate Value.
    Const(u64),
    /// A byte offset from the VM frame pointer.
    Frame(i32),
    /// An object of the record.
    Object(u32),
}

/// A new object of a record (rule M7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExitObject {
    /// Its shape, as in [`Op::NewObject`].
    pub shape: u32,
    /// The byte offset, the form and the place of each field.
    pub fields: Vec<(u32, Repr, At)>,
}

/// One value of a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitValue {
    /// The register that gets it; `None` for the accumulator.
    pub target: Option<Register>,
    /// Its form at `at`.
    pub repr: Repr,
    /// Its place.
    pub at: At,
}

/// One exit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExitRecord {
    /// The text offset of the stub.
    pub pc: u32,
    /// The instruction that T0 runs next.
    pub bytecode: u32,
    /// The feedback slot of the guard.
    pub slot: Option<u32>,
    /// Why the exit is taken: [`UNKNOWN`] or [`SHAPE_DIFFERS`].
    pub reason: u32,
    /// The frames of the bodies that the exit is in (rule M6).
    pub inline: Vec<Inline>,
    /// The values.
    pub values: Vec<ExitValue>,
    /// The new objects.
    pub objects: Vec<ExitObject>,
}

/// The reason of a check of a type, a range or a kind.
pub const UNKNOWN: u32 = 0;
/// The reason of a shape check.
pub const SHAPE_DIFFERS: u32 = 1;

/// The record of the guard `n` with its stub at `pc`.
pub fn record(
    g: &Graph,
    passed: &Passed,
    alloc: &Allocation,
    machine: &Machine,
    layout: &OptLayout,
    n: NodeId,
    pc: u32,
) -> Result<ExitRecord, Refusal> {
    let state = g.frame_of(n).ok_or(Refusal::Emit)?;
    let places = &alloc.nodes[n.index()].state;
    let missing = passed.sync.unsynced(n);
    let mut values = Vec::new();
    for (i, &(r, v)) in state.regs.iter().enumerate() {
        let inner =
            state.inline.is_some() && r.local_index().is_some_and(|i| i >= g.register_count);
        if inner || missing.contains(&(r, v)) {
            let loc = *places.get(i).ok_or(Refusal::Emit)?;
            values.push(value(g, machine, layout, Some(r), v, loc)?);
        }
    }
    if let Some(v) = state.acc {
        let loc = *places.get(state.regs.len()).ok_or(Refusal::Emit)?;
        values.push(value(g, machine, layout, None, v, loc)?);
    }
    let mut next = state.regs.len() + usize::from(state.acc.is_some());
    let mut objects = Vec::with_capacity(state.objects.len());
    for (i, o) in state.objects.iter().enumerate() {
        values.extend(o.to.iter().map(|&target| ExitValue {
            target,
            repr: Repr::Tagged,
            at: At::Object(i as u32),
        }));
        let mut fields = Vec::with_capacity(o.fields.len());
        for &(offset, v) in &o.fields {
            let loc = *places.get(next).ok_or(Refusal::Emit)?;
            let of = value(g, machine, layout, None, v, loc)?;
            fields.push((offset, of.repr, of.at));
            next += 1;
        }
        objects.push(ExitObject {
            shape: o.shape,
            fields,
        });
    }
    Ok(ExitRecord {
        pc,
        bytecode: state.bc,
        slot: g.node(n).guard.and_then(|guard| guard.slot),
        reason: match g.node(n).op {
            Op::CheckShape { .. }
            | Op::CheckShapes(_)
            | Op::LoadCases(_)
            | Op::StoreCases { .. } => SHAPE_DIFFERS,
            _ => UNKNOWN,
        },
        inline: (g.chain(state.inline).iter())
            .map(|&i| g.inlines[i as usize])
            .collect(),
        values,
        objects,
    })
}

/// The record of the added field `n` whose step gave another shape, with its stub at `pc`: every
/// register is in the frame, and the instruction leaves no accumulator.
pub fn lost_record(g: &Graph, n: NodeId, pc: u32) -> Result<ExitRecord, Refusal> {
    let Op::AddField { next, .. } = g.node(n).op else {
        return Err(Refusal::Emit);
    };
    Ok(ExitRecord {
        pc,
        bytecode: next,
        slot: None,
        reason: SHAPE_DIFFERS,
        inline: Vec::new(),
        values: Vec::new(),
        objects: Vec::new(),
    })
}

fn value(
    g: &Graph,
    machine: &Machine,
    layout: &OptLayout,
    target: Option<Register>,
    v: NodeId,
    loc: Loc,
) -> Result<ExitValue, Refusal> {
    let form = g.node(v).repr;
    let (repr, at) = match loc {
        Loc::Gp(r) if r.0 < 31 => (form, At::Dump(r.0)),
        Loc::Gp(_) => return Err(Refusal::Emit),
        Loc::Fp(r) => (
            form,
            At::Stack(8 * machine.dump_word(r).ok_or(Refusal::Emit)?),
        ),
        Loc::Spill(k) => (form, At::Stack(machine.spill_bias + 8 * k)),
        Loc::Home(r) => (Repr::Tagged, At::Frame(layout.frame.slot(r))),
        Loc::Const => {
            let bits = g.const_value(v).ok_or(Refusal::Emit)?;
            (Repr::Tagged, At::Const(bits))
        }
    };
    Ok(ExitValue { target, repr, at })
}

/// The bytes of a table. `links`: the slot of link 0, in the code of a unit. `Refusal::Emit` for a record that the
/// reader does not take.
pub fn write(records: &[ExitRecord], links: Option<u32>) -> Result<Vec<u8>, Refusal> {
    let mut consts: Vec<u64> = Vec::new();
    let mut body = Vec::new();
    let mut last = None;
    for (i, r) in records.iter().enumerate() {
        if last.is_some_and(|pc| pc >= r.pc) {
            return Err(Refusal::Emit);
        }
        last = Some(r.pc);
        body.push(if r.objects.is_empty() { 0 } else { 3 });
        let slot = r.slot.map_or(0, |s| u64::from(s) + 1);
        for field in [
            u64::from(r.pc),
            u64::from(r.bytecode),
            i as u64,
            slot,
            u64::from(r.reason),
            r.inline.len() as u64,
        ] {
            uleb(&mut body, field);
        }
        for f in &r.inline {
            for field in [f.call, f.next, f.argc, f.params, f.registers] {
                uleb(&mut body, field.into());
            }
        }
        uleb(&mut body, r.values.len() as u64);
        let mut place = |body: &mut Vec<u8>, v: &ExitValue, has_target: bool| {
            let form = match v.repr {
                Repr::Tagged => 0,
                Repr::Int32 => 1,
                Repr::Bool => 2,
                Repr::Float64 => 3,
                Repr::Raw | Repr::None => return Err(Refusal::Emit),
            };
            let (tag, payload) = match v.at {
                At::Object(i) if (i as usize) < r.objects.len() && has_target => (4, u64::from(i)),
                At::Dump(n) if n < 31 => (0, u64::from(n)),
                At::Stack(o) if o & 7 == 0 => (1, u64::from(o)),
                At::Const(bits) => {
                    let k = consts.iter().position(|&c| c == bits).unwrap_or_else(|| {
                        consts.push(bits);
                        consts.len() - 1
                    });
                    (2, k as u64)
                }
                At::Frame(o) if o & 7 == 0 => (3, zigzag(i64::from(o))),
                _ => return Err(Refusal::Emit),
            };
            let acc = has_target && v.target.is_none();
            body.push(tag | form << 4 | u8::from(acc) << 7);
            if let Some(r) = v.target {
                uleb(body, zigzag(i64::from(r.to_operand())));
            }
            uleb(body, payload);
            Ok(())
        };
        for v in &r.values {
            place(&mut body, v, true)?;
        }
        if !r.objects.is_empty() {
            uleb(&mut body, r.objects.len() as u64);
        }
        for o in &r.objects {
            let shape = u64::from(o.shape);
            uleb(
                &mut body,
                match links {
                    None => shape << 1,
                    Some(first) => (u64::from(first) + shape) << 1 | 1,
                },
            );
            uleb(&mut body, o.fields.len() as u64);
            for &(offset, repr, at) in &o.fields {
                uleb(&mut body, u64::from(offset));
                let target = None;
                place(&mut body, &ExitValue { target, repr, at }, false)?;
            }
        }
    }
    let mut out = Vec::with_capacity(body.len() + 8 * consts.len() + 8);
    uleb(&mut out, records.len() as u64);
    uleb(&mut out, consts.len() as u64);
    for c in consts {
        out.extend(c.to_le_bytes());
    }
    out.extend(body);
    Ok(out)
}

fn uleb(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

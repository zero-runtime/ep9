//! The reader of the deopt bytes, and the rules that each record keeps.
//!
//! ```text
//!  Product::deopt ──read()──> records                     the rules of ep9_vm::deopt (Table::decode)
//!                                │ check()
//!                                v
//!  record k = guard k:  pc = its stub ; bytecode = an instruction
//!                       live registers there  =  the ones that the record names, each of them once
//!                                              + the ones that the frame has already (pass::sync)
//! ```
//!
//! This crate has no edge to `ep9_vm`, so [`read`] is a copy of the rules of that reader. The numbers of
//! the form are compared with its source ([`the_numbers_of_the_vm`]); `ep9_tier` gives the bytes to the
//! reader itself.

use std::collections::BTreeSet;

use ep9_bytecode::Register;
use ep9_masm::Arch;
use ep9_opt::ir::{Graph, NodeId, Op, Repr};
use ep9_opt::mach::machine;
use ep9_opt::pass::sink::{MOST_FIELDS, MOST_OBJECTS};
use ep9_opt::{CompileRequest, Product, build, cfg, pass};

use super::V;

/// The form of the VM: name and number.
const NUMBERS: [(&str, u64); 15] = [
    ("RECORD_EXIT", 0),
    ("CLASS_SPECULATION", 0),
    ("REASONS", 6),
    ("LOC_REG", 0),
    ("LOC_STACK", 1),
    ("LOC_CONST", 2),
    ("LOC_FRAME", 3),
    ("REPR_TAGGED", 0),
    ("REPR_INT32", 1),
    ("REPR_BOOL", 2),
    ("REPR_FLOAT64", 3),
    ("RECORD_OBJECTS", 3),
    ("LOC_OBJECT", 4),
    ("MOST_OBJECTS", MOST_OBJECTS as u64),
    ("MOST_FIELDS", MOST_FIELDS as u64),
];
/// The registers of the general dump.
const DUMP_REGS: u32 = 31;

/// Where a value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    /// A word of the general dump.
    Dump(u32),
    /// A byte offset from the native frame pointer of the exit.
    Stack(u32),
    /// An immediate Value.
    Const(u64),
    /// A byte offset from the VM frame pointer.
    Frame(i32),
    /// A new object of the record.
    Object(u32),
}

/// A new object of a record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    pub shape: u64,
    /// The byte offset and the value of each field; `target` says nothing.
    pub fields: Vec<(u32, Value)>,
}

/// One value of a record; `target` is `None` for the accumulator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Value {
    pub target: Option<Register>,
    pub repr: Repr,
    pub at: At,
}

/// One record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub pc: u32,
    pub bytecode: u32,
    pub counter: u32,
    pub slot: Option<u32>,
    pub reason: u32,
    pub values: Vec<Value>,
    pub objects: Vec<Made>,
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8, String> {
        let b = *self.bytes.get(self.at).ok_or("truncated")?;
        self.at += 1;
        Ok(b)
    }

    fn uleb(&mut self) -> Result<u64, String> {
        let (mut v, mut shift) = (0u64, 0u32);
        loop {
            let b = self.byte()?;
            if shift >= 64 || (shift == 63 && b > 1) {
                return Err("a uleb is too long".into());
            }
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
            shift += 7;
        }
    }

    fn u32(&mut self) -> Result<u32, String> {
        u32::try_from(self.uleb()?).map_err(|e| e.to_string())
    }

    fn zigzag(&mut self) -> Result<i32, String> {
        let z = self.uleb()?;
        let v = (z >> 1) as i64 ^ -((z & 1) as i64);
        i32::try_from(v).map_err(|e| e.to_string())
    }
}

/// The records of a table; the error of the first rule that a byte breaks.
pub fn read(bytes: &[u8]) -> Result<Vec<Record>, String> {
    let mut r = Reader { bytes, at: 0 };
    let (records, count) = (r.u32()?, r.u32()?);
    let mut consts = Vec::new();
    for i in 0..count {
        let word = bytes.get(r.at..r.at + 8).ok_or("truncated const")?;
        let bits = u64::from_le_bytes(word.try_into().expect("8 bytes"));
        if bits == 0 || V.is_cell(bits) {
            return Err(format!("const {i} ({bits:#x}) is not an immediate Value"));
        }
        consts.push(bits);
        r.at += 8;
    }
    let mut out: Vec<Record> = Vec::new();
    for k in 0..records {
        let rec = record(&mut r, &consts, records).map_err(|e| format!("record {k}: {e}"))?;
        if out.last().is_some_and(|last| last.pc >= rec.pc) {
            return Err(format!("record {k} is not sorted by pc"));
        }
        out.push(rec);
    }
    if r.at != bytes.len() {
        return Err("bytes after the last record".into());
    }
    Ok(out)
}

fn record(r: &mut Reader<'_>, consts: &[u64], records: u32) -> Result<Record, String> {
    // The kind in the low half, the class in the high half: T2 writes only exits by speculation.
    let header = r.byte()?;
    if header != 0 && header != 3 {
        return Err(format!("the header {header:#x}"));
    }
    let (pc, bytecode, counter) = (r.u32()?, r.u32()?, r.u32()?);
    if counter >= records {
        return Err(format!("counter {counter} of {records}"));
    }
    let slot = r.u32()?.checked_sub(1);
    let reason = r.u32()?;
    if u64::from(reason) >= NUMBERS[2].1 {
        return Err(format!("reason {reason}"));
    }
    if r.uleb()? != 0 {
        return Err("an inline frame".into());
    }
    let mut values: Vec<Value> = Vec::new();
    for _ in 0..r.u32()? {
        let v = value(r, consts, true)?;
        if values.iter().any(|w| w.target == v.target) {
            return Err(format!("a second value for {:?}", v.target));
        }
        values.push(v);
    }
    let mut objects = Vec::new();
    for _ in 0..if header == 3 { r.u32()? } else { 0 } {
        let shape = r.uleb()?;
        let mut fields = Vec::new();
        for _ in 0..r.u32()? {
            fields.push((r.u32()?, value(r, consts, false)?));
        }
        objects.push(Made { shape, fields });
    }
    let of = |v: &Value| match v.at {
        At::Object(i) => Some(i as usize),
        _ => None,
    };
    let named: BTreeSet<usize> = values.iter().filter_map(of).collect();
    if header == 3 && objects.is_empty() || !named.into_iter().eq(0..objects.len()) {
        return Err("the new objects".into());
    }
    Ok(Record {
        pc,
        bytecode,
        counter,
        slot,
        reason,
        values,
        objects,
    })
}

fn value(r: &mut Reader<'_>, consts: &[u64], has_target: bool) -> Result<Value, String> {
    let tag = r.byte()?;
    let repr = match tag >> 4 & 7 {
        0 => Repr::Tagged,
        1 => Repr::Int32,
        2 => Repr::Bool,
        3 => Repr::Float64,
        x => return Err(format!("form {x}")),
    };
    let target = if tag & 0x80 != 0 || !has_target {
        None
    } else {
        Some(Register::from_operand(r.zigzag()?))
    };
    let at = match tag & 0xf {
        0 => match r.u32()? {
            n if n < DUMP_REGS => At::Dump(n),
            n => return Err(format!("register {n} is not in the dump")),
        },
        1 => At::Stack(r.u32()?),
        2 => {
            let i = r.u32()?;
            At::Const(*consts.get(i as usize).ok_or(format!("const {i}"))?)
        }
        3 => At::Frame(r.zigzag()?),
        4 if has_target => At::Object(r.u32()?),
        x => return Err(format!("place {x}")),
    };
    match at {
        At::Stack(o) if o % 8 != 0 => Err(format!("stack offset {o}")),
        At::Frame(o) if o % 8 != 0 => Err(format!("frame offset {o}")),
        _ => Ok(Value { target, repr, at }),
    }
}

/// The numbers of the form are those of `ep9_vm::deopt::form`.
pub fn the_numbers_of_the_vm() {
    const SOURCE: &str = include_str!("../../../ep9_vm/src/deopt.rs");
    let has = |text: String| assert!(SOURCE.contains(&text), "no `{text}` in ep9_vm::deopt");
    for (name, number) in NUMBERS {
        let ty = match name {
            "REASONS" | "MOST_OBJECTS" | "MOST_FIELDS" => "u32",
            _ => "u8",
        };
        has(format!("const {name}: {ty} = {number};"));
    }
    has(format!("const DUMP_REGS: usize = {DUMP_REGS};"));
    has("pub const ACC: u8 = 0x80;".into());
}

/// The table of `p`, the product of `req`, record by record.
///
/// The live registers come from the bytecode (`cfg`), and what the frame has already from the sync plan.
/// That the plan is right is a question for a run: `run.rs` and `whole.rs`.
pub fn check(req: &CompileRequest<'_>, p: &Product) -> Result<Vec<Record>, String> {
    let records = read(&p.deopt)?;
    let cfg = cfg::build(req).map_err(|e| format!("{e:?}"))?;
    let mut g = build::build(req, &cfg).map_err(|e| format!("{e:?}"))?;
    let passed = pass::run(&mut g, req).map_err(|e| format!("{e:?}"))?;
    let guards = g.guards();
    if [p.exits, p.stats.guards] != [guards.len() as u32; 2] {
        return Err("the numbers of guards and of exits differ".into());
    }
    lost(req, &cfg, &g, p, &records)?;
    let machine = machine(req.arch);
    let doubles = machine.fp.len() as u32;
    for (k, (rec, &guard)) in records.iter().zip(&guards).enumerate() {
        let bad = |what: &str| {
            Err(format!(
                "record {k}, {guard} at {}: {what}\n{rec:?}",
                rec.pc
            ))
        };
        let node = g.node(guard);
        let Some(at) = cfg.insn_at(rec.bytecode) else {
            return bad("T0 can not go on inside an instruction");
        };
        let state = g.frame_of(guard).ok_or("a guard with no state")?;
        if state.bc != rec.bytecode || rec.counter != k as u32 {
            return bad("another instruction or another counter");
        }
        if rec.slot != node.guard.and_then(|g| g.slot) {
            return bad("another feedback slot");
        }
        let shape = matches!(
            node.op,
            Op::CheckShape { .. } | Op::CheckShapes(_) | Op::LoadCases(_) | Op::StoreCases { .. }
        );
        if rec.reason != u32::from(shape) {
            return bad("another reason");
        }
        if rec.pc >= p.desc.text.len() as u32 || !is_stub(req.arch, &p.desc.text[rec.pc as usize..])
        {
            return bad("no stub is there");
        }
        // Each live register: named once, or in its slot. The reader refused a second name.
        let live: Vec<Register> = cfg.live_before(at).collect();
        let named: Vec<Register> = rec.values.iter().filter_map(|v| v.target).collect();
        if let Some(r) = named.iter().find(|r| !live.contains(r)) {
            return bad(&format!("{r} is dead"));
        }
        let missing = passed.sync.unsynced(guard);
        let made = |r: Register| state.objects.iter().any(|o| o.to.contains(&Some(r)));
        for &r in &live {
            if named.contains(&r) != (missing.iter().any(|m| m.0 == r) || made(r)) {
                return bad(&format!("{r} is live, and it is not in one place"));
            }
        }
        if rec.values.iter().any(|v| v.target.is_none()) != cfg.acc_is_live(at) {
            return bad("the accumulator");
        }
        let fields = rec.objects.iter().flat_map(|o| &o.fields);
        for v in rec.values.iter().chain(fields.map(|f| &f.1)) {
            let good = match v.at {
                At::Object(_) => v.repr == Repr::Tagged,
                At::Dump(n) => {
                    v.repr != Repr::Float64 && machine.gp.iter().any(|r| u32::from(r.0) == n)
                }
                At::Stack(o) if o < 8 * doubles => v.repr == Repr::Float64,
                At::Stack(o) => o
                    .checked_sub(machine.spill_bias)
                    .is_some_and(|o| o / 8 < p.spills),
                At::Const(_) => v.repr == Repr::Tagged,
                At::Frame(o) => {
                    v.repr == Repr::Tagged
                        && (0..cfg.acc())
                            .filter_map(|x| cfg.register(x))
                            .any(|r| req.layout.frame.slot(r) == o)
                }
            };
            if !good {
                return bad(&format!("no value is at {:?}", v.at));
            }
        }
    }
    Ok(records)
}

/// A stub is one call instruction.
fn is_stub(arch: Arch, text: &[u8]) -> bool {
    match arch {
        Arch::A64 => text.len() >= 4 && text[3] >> 2 == 0b10_0101,
        Arch::X64 => text.first() == Some(&0xe8),
    }
}

/// The records below those of the guards: one for each added field that can get another shape from T0.
/// T0 goes on after the instruction, so nothing may be missing in the frame there.
fn lost(
    req: &CompileRequest<'_>,
    cfg: &cfg::Cfg,
    g: &Graph,
    p: &Product,
    records: &[Record],
) -> Result<(), String> {
    let mut adds: Vec<NodeId> = g
        .order()
        .filter(|&n| matches!(g.node(n).op, Op::AddField { .. }))
        .collect();
    let more = records.get(p.exits as usize..).unwrap_or(&[]);
    if records.len() < p.exits as usize || more.len() != adds.len() {
        return Err("the numbers of added fields and of their records differ".into());
    }
    for rec in more {
        let bad = |what: &str| Err(format!("the record of an added field: {what}\n{rec:?}"));
        let next = |n: NodeId| match g.node(n).op {
            Op::AddField { next, .. } => next,
            _ => 0,
        };
        let Some(i) = adds.iter().position(|&n| next(n) == rec.bytecode) else {
            return bad("no such instruction");
        };
        let n = adds.swap_remove(i);
        let Some(at) = cfg.insn_at(rec.bytecode) else {
            return bad("T0 can not go on inside an instruction");
        };
        if rec.slot.is_some() || rec.reason != 1 || !rec.values.is_empty() {
            return bad("a value, a slot or another reason");
        }
        if cfg.acc_is_live(at) {
            return bad("the accumulator is live");
        }
        // The cold block writes each register of the state before the step.
        let state = g.frame_of(n).ok_or("an added field with no state")?;
        if let Some(r) = cfg.live_before(at).find(|&r| state.get(r).is_none()) {
            return bad(&format!("{r} is not in the state"));
        }
        if rec.pc >= p.desc.text.len() as u32 || !is_stub(req.arch, &p.desc.text[rec.pc as usize..])
        {
            return bad("no stub is there");
        }
    }
    Ok(())
}

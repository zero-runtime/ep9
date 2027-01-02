//! The text of a graph: one line for each node. The golden files of the tests hold it, so it has no
//! address and no hash order.
//!
//! ```text
//!  function 1: 2 parameters, 1 registers
//!  b0 @0 -> b1
//!    v0 = Param(a0) : tagged any unknown
//!    v1 = CheckInt32 v0 : int32 int32 runtime ; f0 slot 3
//!    Jump
//!  b1 @6 loop 1 <- b0 b2 -> b2 b3 ; entry f1
//!  ...
//!  f0 @4 acc v1, a0 v0, r0 v2
//! ```

use core::fmt;

use ep9_facts::FunctionRef;

use super::analysis::Analysis;
use super::{CellRef, Get, Graph, NodeId, Op, Repr};

impl fmt::Display for Graph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let a = Analysis::new(self);
        writeln!(
            f,
            "function {}: {} parameters, {} registers",
            self.function, self.parameter_count, self.register_count
        )?;
        for b in self.block_ids() {
            let block = self.block(b);
            write!(f, "{b} @{}", block.bc)?;
            if a.loop_at(b).is_some() {
                write!(f, " loop {}", a.depth(b))?;
            }
            for (arrow, list) in [(" <-", &block.preds), (" ->", &block.succs)] {
                if !list.is_empty() {
                    f.write_str(arrow)?;
                }
                for e in list {
                    write!(f, " {e}")?;
                }
            }
            if let Some(s) = block.entry {
                write!(f, " ; entry {s}")?;
            }
            writeln!(f)?;
            for &n in &block.nodes {
                self.line(f, n)?;
            }
        }
        for (i, s) in self.frames.iter().enumerate() {
            write!(f, "f{i} @{}", s.bc)?;
            let mut sep = " ";
            if let Some(v) = s.acc {
                write!(f, "{sep}acc {v}")?;
                sep = ", ";
            }
            for (r, v) in &s.regs {
                write!(f, "{sep}{r} {v}")?;
                sep = ", ";
            }
            for o in &s.objects {
                for to in &o.to {
                    match to {
                        Some(r) => write!(f, "{sep}{r}")?,
                        None => write!(f, "{sep}acc")?,
                    }
                    sep = ", ";
                }
                write!(f, " = new {{{}}} (", o.shape)?;
                for (i, (at, v)) in o.fields.iter().enumerate() {
                    write!(f, "{}+{at} {v}", if i == 0 { "" } else { ", " })?;
                }
                write!(f, ")")?;
            }
            if let Some(v) = s.budget {
                write!(f, "{sep}budget {v}")?;
                if let Some(iv) = s.budget_iv {
                    write!(f, " - {iv}")?;
                }
            }
            writeln!(f)?;
        }
        for (bc, _, body) in &self.bodies {
            match body {
                FunctionRef::Js { function, .. } => writeln!(f, "@{bc} is function {function}")?,
                FunctionRef::Builtin(id) => writeln!(f, "@{bc} is builtin {id:#x}")?,
            }
        }
        for i in 0..self.cells.len() {
            match self.word(CellRef::at(i)) {
                Some((Some(of), w)) => writeln!(f, "c{i} word {w} of function {of}")?,
                Some((None, w)) => writeln!(f, "c{i} word {w}")?,
                None => writeln!(f, "c{i} no word")?,
            }
        }
        for (i, s) in self.shapes.iter().enumerate() {
            write!(f, "s{i} {}", s.desc.kind.name())?;
            if let Some(k) = s.desc.elements {
                write!(f, " {}", k.name())?;
            }
            writeln!(f, " {} keys", s.desc.keys.len())?;
        }
        for (i, s) in self.ids.iter().enumerate() {
            write!(f, "i{i}")?;
            for id in s {
                write!(f, " {id:#x}")?;
            }
            writeln!(f)?;
        }
        for (i, list) in self.cases.iter().enumerate() {
            write!(f, "t{i}")?;
            for (k, c) in list.iter().enumerate() {
                let sep = if k > 0 { " |" } else { "" };
                write!(f, "{sep} {}: ", c.ids)?;
                match c.get {
                    Get::Own(at) => write!(f, "{at}")?,
                    Get::Holder { holder, cell, at } => write!(f, "h{holder}{at} if h{cell}")?,
                    Get::Missing { cell } => write!(f, "undefined if h{cell}")?,
                }
            }
            writeln!(f)?;
        }
        Ok(())
    }
}

impl Graph {
    fn line(&self, f: &mut fmt::Formatter<'_>, n: NodeId) -> fmt::Result {
        let node = self.node(n);
        f.write_str("  ")?;
        if node.repr != Repr::None {
            write!(f, "{n} = ")?;
        }
        write!(f, "{}", node.op.text(&self.values))?;
        for v in node.ins.iter() {
            write!(f, " {v}")?;
        }
        if node.repr != Repr::None {
            write!(
                f,
                " : {} {} {}",
                node.repr.name(),
                node.ty,
                node.trust.name()
            )?;
        }
        if let Some((_, r)) = self.claims.iter().find(|c| c.0 == n) {
            write!(f, " in {}..={}", r.lo, r.hi)?;
        }
        if let Some(s) = node.frame {
            write!(f, " ; {s}")?;
        }
        if let Some(g) = node.guard {
            match g.slot {
                Some(s) => write!(f, " slot {s}")?,
                None => write!(f, " no slot")?,
            }
        }
        // The offset where it is not the one of the state: it names the instruction that runs.
        if matches!(
            node.op,
            Op::StepBranch { .. } | Op::Poll { .. } | Op::BudgetPoll { .. } | Op::ChunkPoll { .. }
        ) || node.op.is_effect() && !node.op.is_terminator()
        {
            write!(f, " @{}", node.bc)?;
        }
        writeln!(f)
    }
}

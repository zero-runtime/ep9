//! Fast SIMD and safe-int53 pre-loops emitted on the `chunk_prep -> H` edge of strip-mined
//! guard-free single-block inner loops (`pass::poll`).
//!
//! When a strip-mined inner loop `H -> body -> H` has zero guards/safepoints (except safe
//! `PackedDouble` element ops), zero side effects outside the matched pattern, and all operands in
//! registers at `H` entry (`Allocation::entry_regs`), we emit a vectorized (`f64x2` / `u8x16`) or
//! integer-accumulator pre-loop right after `at_end[chunk_prep]` moves and right before `H`.
//! Any remaining tail elements, overlapping buffers, NaNs, or non-safe-int53 values fall straight
//! through to the unmodified scalar `H` loop.

use ep9_facts::{ElementsKind, ElementsKindSet};

use crate::ir::{
    BlockId, Cond, FloatOp, Int32Op, Mem, NodeId, Op, Repr, Safepoint, Stores, ViewType,
};
use crate::mach::{Bits, Fp, Gp, Mach, SimdF64, U8Reduce};
use crate::regalloc::Loc;
use crate::request::Refusal;

use super::Lower;

impl<M: Mach> Lower<'_, M> {
    /// Emits a fast SIMD or safe-int53 pre-loop on the `prep -> h` edge if `h` is a qualifying
    /// strip-mined inner loop header.
    pub(super) fn emit_fast_loop(&mut self, prep: BlockId, h: BlockId) -> Result<(), Refusal> {
        let g = self.g;
        if self.req.tests.fail_guard.is_some() || !self.alloc.at_start[h.index()].is_empty() {
            return Ok(());
        }
        let chunk_end = g
            .block(prep)
            .nodes
            .iter()
            .copied()
            .find(|&n| g.node(n).op == Op::ChunkEnd);
        let Some(chunk_end) = chunk_end else {
            return Ok(());
        };
        let hb = g.block(h);
        if hb.preds.len() != 2 || hb.succs.len() != 2 {
            return Ok(());
        }
        let body = hb.succs[0];
        let Some(latch_pos) = hb.preds.iter().position(|&p| p == body) else {
            return Ok(());
        };
        if hb.preds[1 - latch_pos] != prep {
            return Ok(());
        }
        let bb = g.block(body);
        if bb.preds[..] != [h] || bb.succs[..] != [h] {
            return Ok(());
        }
        // Header must end with `CompareInt32(Lt)(iv, chunk_end)` -> `Branch`.
        let mut h_non_phi = hb
            .nodes
            .iter()
            .copied()
            .filter(|&n| g.node(n).op != Op::Phi && !g.const_node(n));
        let (Some(cmp_node), Some(br_node), None) =
            (h_non_phi.next(), h_non_phi.next(), h_non_phi.next())
        else {
            return Ok(());
        };
        if g.node(br_node).op != Op::Branch || g.node(br_node).ins[..] != [cmp_node] {
            return Ok(());
        }
        let (Op::CompareInt32(Cond::Lt), &[iv, lim]) =
            (g.node(cmp_node).op, &g.node(cmp_node).ins[..])
        else {
            return Ok(());
        };
        if lim != chunk_end || g.node(iv).op != Op::Phi || g.node(iv).block != h {
            return Ok(());
        }
        // Verify `iv` steps by +1 (`AddIn`) in `body`.
        let iv_next = g.node(iv).ins[latch_pos];
        let is_one = |v: NodeId| matches!(g.node(v).op, Op::ConstInt32(1));
        let steps_one = g.node(iv_next).block == body
            && match (g.node(iv_next).op, &g.node(iv_next).ins[..]) {
                (Op::Int32(Int32Op::AddIn), &[a, b]) => {
                    (a == iv && is_one(b)) || (b == iv && is_one(a))
                }
                _ => false,
            };
        if !steps_one {
            return Ok(());
        }

        // Look up entry registers and compute free scratch registers at `h`.
        let entry = &self.alloc.entry_regs[h.index()];
        let entry_gp = |v: NodeId| -> Option<Gp> {
            entry.iter().find_map(|&(n, loc)| match loc {
                Loc::Gp(r) if n == v => Some(r),
                _ => None,
            })
        };
        let entry_fp = |v: NodeId| -> Option<Fp> {
            entry.iter().find_map(|&(n, loc)| match loc {
                Loc::Fp(r) if n == v => Some(r),
                _ => None,
            })
        };
        let (Some(iv_gp), Some(end_gp)) = (entry_gp(iv), entry_gp(chunk_end)) else {
            return Ok(());
        };
        let mut used_gp = [false; 32];
        let mut used_fp = [false; 32];
        for &(_, loc) in entry {
            match loc {
                Loc::Gp(r) => used_gp[usize::from(r.0)] = true,
                Loc::Fp(r) => used_fp[usize::from(r.0)] = true,
                _ => {}
            }
        }
        let free_gp: Vec<Gp> = self
            .machine
            .gp
            .iter()
            .copied()
            .filter(|r| !used_gp[usize::from(r.0)])
            .collect();
        let free_fp: Vec<Fp> = self
            .machine
            .fp
            .iter()
            .copied()
            .filter(|r| !used_fp[usize::from(r.0)])
            .collect();

        let packed = ElementsKindSet::of(ElementsKind::PackedDouble);
        let packed_i32 = ElementsKindSet::of(ElementsKind::PackedInt32);
        let is_packed_double_cell = |c: NodeId| -> bool {
            let b = g.node(c).block;
            b != h && b != body && g.node(c).op == Op::Elements { kinds: packed }
        };
        let is_packed_i32_cell = |c: NodeId| -> bool {
            let b = g.node(c).block;
            b != h && b != body && g.node(c).op == Op::Elements { kinds: packed_i32 }
        };
        let is_safe_mem = |n: NodeId| -> bool {
            let node = g.node(n);
            match node.op {
                Op::LoadElement {
                    stores: Stores::Doubles,
                    inside: true,
                    ..
                } => {
                    node.repr == Repr::Float64
                        && node.ins.get(2).is_some_and(|&c| is_packed_double_cell(c))
                }
                Op::StoreElement {
                    stores: Stores::Doubles,
                    inside: true,
                    ..
                } => {
                    node.ins
                        .get(2)
                        .is_some_and(|&v| g.node(v).repr == Repr::Float64)
                        && node.ins.get(3).is_some_and(|&c| is_packed_double_cell(c))
                }
                Op::LoadElement {
                    stores: Stores::Values,
                    inside: true,
                    ..
                } => {
                    node.repr == Repr::Int32
                        && node.ins.get(2).is_some_and(|&c| is_packed_i32_cell(c))
                }
                Op::StoreElement {
                    stores: Stores::Values,
                    inside: true,
                    ..
                } => {
                    node.ins
                        .get(2)
                        .is_some_and(|&v| g.node(v).repr == Repr::Int32)
                        && node.ins.get(3).is_some_and(|&c| is_packed_i32_cell(c))
                }
                _ => false,
            }
        };

        // Check `body` has no unexpected safepoints, collect writes and non-safe guards.
        let mut stores: Vec<NodeId> = Vec::new();
        let mut guards: Vec<NodeId> = Vec::new();
        for &n in &bb.nodes {
            let op = g.node(n).op;
            if is_safe_mem(n) {
                if matches!(op, Op::StoreElement { .. }) {
                    stores.push(n);
                }
                continue;
            }
            if op.safepoint() != Safepoint::None {
                return Ok(());
            }
            if op.is_guard() {
                guards.push(n);
            }
            if op.writes() != Mem::NONE {
                stores.push(n);
            }
        }

        let h_phis: Vec<NodeId> = hb
            .nodes
            .iter()
            .copied()
            .take_while(|&n| g.node(n).op == Op::Phi)
            .collect();
        let scalar = self.blocks[h.index()];

        // ---- Case 1b: loop-invariant PackedInt32 `a[idx] = a[idx] + (iv % u)` (`h_phis == [iv]`) ----
        if h_phis.len() == 1
            && stores.len() == 1
            && let st = stores[0]
            && let (
                Op::StoreElement {
                    stores: Stores::Values,
                    inside: true,
                    ..
                },
                &[arr, idx, val, cell],
            ) = (g.node(st).op, &g.node(st).ins[..])
            && is_packed_i32_cell(cell)
            && g.node(idx).block != h
            && g.node(idx).block != body
            && (guards.is_empty() || guards[..] == [val])
            && let (Op::Int32(op @ (Int32Op::Add | Int32Op::AddIn)), &[x, y]) =
                (g.node(val).op, &g.node(val).ins[..])
        {
            let is_same_load = |v: NodeId| -> bool {
                g.node(v).block == body
                    && matches!(
                        (g.node(v).op, &g.node(v).ins[..]),
                        (
                            Op::LoadElement {
                                stores: Stores::Values,
                                inside: true,
                                ..
                            },
                            &[a2, i2, c2],
                        ) if a2 == arr && i2 == idx && c2 == cell && g.node(v).repr == Repr::Int32
                    )
            };
            let mod_u = |v: NodeId| -> Option<Gp> {
                if g.node(v).op == Op::ModMagic
                    && let &[j, u, _m] = &g.node(v).ins[..]
                    && j == iv
                    && g.node(u).block != h
                    && g.node(u).block != body
                {
                    entry_gp(u)
                } else {
                    None
                }
            };
            let u_gp = if is_same_load(x) {
                mod_u(y)
            } else if is_same_load(y) {
                mod_u(x)
            } else {
                None
            };
            if let (Some(cell_gp), Some(idx_gp), Some(u_gp)) = (entry_gp(cell), entry_gp(idx), u_gp)
            {
                self.m.int32_elem_mod_sum(
                    cell_gp,
                    idx_gp,
                    iv_gp,
                    end_gp,
                    u_gp,
                    op == Int32Op::Add,
                    &free_gp,
                    scalar,
                )?;
                return Ok(());
            }
        }

        // ---- Case 1: single-store elementwise `f64x2` SIMD (`h_phis == [iv]`) ----
        if h_phis.len() == 1 && stores.len() == 1 && guards.is_empty() {
            let st = stores[0];
            let (dst_node, val) = match (g.node(st).op, &g.node(st).ins[..]) {
                (
                    Op::StoreView {
                        ty: ViewType::Float64,
                        inside: true,
                    },
                    &[data, idx, v],
                ) if idx == iv && g.node(data).block != h && g.node(data).block != body => {
                    (data, v)
                }
                (
                    Op::StoreElement {
                        stores: Stores::Doubles,
                        inside: true,
                        ..
                    },
                    &[_, idx, v, cell],
                ) if idx == iv && is_packed_double_cell(cell) => (cell, v),
                _ => return Ok(()),
            };
            let Some(dst_gp) = entry_gp(dst_node) else {
                return Ok(());
            };
            let load_base = |v: NodeId| -> Option<Gp> {
                match (g.node(v).op, &g.node(v).ins[..]) {
                    (
                        Op::LoadView {
                            ty: ViewType::Float64,
                            inside: true,
                        },
                        &[data, idx],
                    ) if idx == iv && g.node(data).block != h && g.node(data).block != body => {
                        entry_gp(data)
                    }
                    (
                        Op::LoadElement {
                            stores: Stores::Doubles,
                            inside: true,
                            ..
                        },
                        &[_, idx, cell],
                    ) if idx == iv && is_packed_double_cell(cell) => entry_gp(cell),
                    _ => None,
                }
            };
            let scalar_fp = |v: NodeId| -> Option<Fp> {
                let b = g.node(v).block;
                (b != h && b != body).then(|| entry_fp(v)).flatten()
            };
            let mul_load_scale = |v: NodeId| -> Option<(Gp, Fp)> {
                let (Op::Float64(FloatOp::Mul), &[x, y]) = (g.node(v).op, &g.node(v).ins[..])
                else {
                    return None;
                };
                if let (Some(base), Some(sc)) = (load_base(x), scalar_fp(y)) {
                    Some((base, sc))
                } else if let (Some(base), Some(sc)) = (load_base(y), scalar_fp(x)) {
                    Some((base, sc))
                } else {
                    None
                }
            };
            let plan = match (g.node(val).op, &g.node(val).ins[..]) {
                (Op::Float64(op @ (FloatOp::Add | FloatOp::Sub)), &[lhs, rhs]) => {
                    let sub = op == FloatOp::Sub;
                    if let (Some((b0, sc)), Some(b1)) = (mul_load_scale(lhs), load_base(rhs))
                        && b0 == dst_gp
                    {
                        Some(SimdF64::MulDstAddSrc {
                            dst: dst_gp,
                            src: b1,
                            scale: sc,
                            sub,
                            dst_first: true,
                        })
                    } else if let (Some(b1), Some((b0, sc))) = (load_base(lhs), mul_load_scale(rhs))
                        && b0 == dst_gp
                    {
                        Some(SimdF64::MulDstAddSrc {
                            dst: dst_gp,
                            src: b1,
                            scale: sc,
                            sub,
                            dst_first: false,
                        })
                    } else if let (Some(b0), Some((b1, sc))) = (load_base(lhs), mul_load_scale(rhs))
                        && b0 == dst_gp
                    {
                        Some(SimdF64::AddDstMulSrc {
                            dst: dst_gp,
                            src: b1,
                            scale: sc,
                            sub,
                            dst_first: true,
                        })
                    } else if let (Some((b1, sc)), Some(b0)) = (mul_load_scale(lhs), load_base(rhs))
                        && b0 == dst_gp
                    {
                        Some(SimdF64::AddDstMulSrc {
                            dst: dst_gp,
                            src: b1,
                            scale: sc,
                            sub,
                            dst_first: false,
                        })
                    } else if let (Some(a), Some(b)) = (load_base(lhs), load_base(rhs)) {
                        Some(SimdF64::Binary {
                            dst: dst_gp,
                            a,
                            b,
                            op,
                        })
                    } else if let (Some(src), Some(scale)) = (load_base(lhs), scalar_fp(rhs)) {
                        Some(SimdF64::Scale {
                            dst: dst_gp,
                            src,
                            scale,
                            op,
                            src_first: true,
                        })
                    } else if let (Some(scale), Some(src)) = (scalar_fp(lhs), load_base(rhs)) {
                        Some(SimdF64::Scale {
                            dst: dst_gp,
                            src,
                            scale,
                            op,
                            src_first: false,
                        })
                    } else {
                        None
                    }
                }
                (Op::Float64(FloatOp::Mul), &[lhs, rhs]) => {
                    if let (Some(a), Some(b)) = (load_base(lhs), load_base(rhs)) {
                        Some(SimdF64::Binary {
                            dst: dst_gp,
                            a,
                            b,
                            op: FloatOp::Mul,
                        })
                    } else if let (Some(src), Some(scale)) = (load_base(lhs), scalar_fp(rhs)) {
                        Some(SimdF64::Scale {
                            dst: dst_gp,
                            src,
                            scale,
                            op: FloatOp::Mul,
                            src_first: true,
                        })
                    } else if let (Some(scale), Some(src)) = (scalar_fp(lhs), load_base(rhs)) {
                        Some(SimdF64::Scale {
                            dst: dst_gp,
                            src,
                            scale,
                            op: FloatOp::Mul,
                            src_first: true,
                        })
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(plan) = plan {
                self.m
                    .simd_f64(plan, iv_gp, end_gp, &free_gp, &free_fp, scalar)?;
            }
            return Ok(());
        }

        // ---- Case 2: pure reduction loops (`h_phis == [iv, acc]`, zero stores) ----
        if h_phis.len() == 2 && stores.is_empty() {
            let acc = if h_phis[0] == iv {
                h_phis[1]
            } else {
                h_phis[0]
            };
            let acc_next = g.node(acc).ins[latch_pos];
            let u8_load = |v: NodeId| -> Option<Gp> {
                match (g.node(v).op, &g.node(v).ins[..]) {
                    (
                        Op::LoadView {
                            ty: ViewType::Uint8,
                            inside: true,
                        },
                        &[data, idx],
                    ) if idx == iv && g.node(data).block != h && g.node(data).block != body => {
                        entry_gp(data)
                    }
                    _ => None,
                }
            };
            let int_to_f64 = |v: NodeId| -> Option<NodeId> {
                match (g.node(v).op, &g.node(v).ins[..]) {
                    (Op::Int32ToFloat64, &[inner]) => Some(inner),
                    _ => None,
                }
            };
            match (g.node(acc_next).op, &g.node(acc_next).ins[..]) {
                (Op::Int32(Int32Op::Xor), &[x, y]) if guards.is_empty() => {
                    let other = if x == acc {
                        Some(y)
                    } else if y == acc {
                        Some(x)
                    } else {
                        None
                    };
                    if let (Some(acc_gp), Some(data_gp)) = (entry_gp(acc), other.and_then(u8_load))
                    {
                        self.m.simd_u8_reduce(
                            U8Reduce::Xor,
                            data_gp,
                            iv_gp,
                            end_gp,
                            Bits::Gp(acc_gp),
                            &free_gp,
                            &free_fp,
                            scalar,
                        )?;
                    }
                }
                (Op::Int32(op @ (Int32Op::AddIn | Int32Op::Add)), &[x, y])
                    if guards.is_empty() || guards[..] == [acc_next] =>
                {
                    let other = if x == acc {
                        Some(y)
                    } else if y == acc {
                        Some(x)
                    } else {
                        None
                    };
                    if let (Some(acc_gp), Some(data_gp)) = (entry_gp(acc), other.and_then(u8_load))
                    {
                        self.m.simd_u8_reduce(
                            U8Reduce::Sum {
                                checked: op == Int32Op::Add,
                            },
                            data_gp,
                            iv_gp,
                            end_gp,
                            Bits::Gp(acc_gp),
                            &free_gp,
                            &free_fp,
                            scalar,
                        )?;
                    }
                }
                (Op::Float64(op @ (FloatOp::Add | FloatOp::Sub)), &[x, y]) if guards.is_empty() => {
                    let Some(acc_fp) = entry_fp(acc) else {
                        return Ok(());
                    };
                    let (sub, term) = if x == acc {
                        (op == FloatOp::Sub, Some(y))
                    } else if y == acc && op == FloatOp::Add {
                        (false, Some(x))
                    } else {
                        (false, None)
                    };
                    let Some(inner) = term.and_then(int_to_f64) else {
                        return Ok(());
                    };
                    if !sub && let Some(data_gp) = u8_load(inner) {
                        self.m.simd_u8_reduce(
                            U8Reduce::Sum { checked: false },
                            data_gp,
                            iv_gp,
                            end_gp,
                            Bits::Fp(acc_fp),
                            &free_gp,
                            &free_fp,
                            scalar,
                        )?;
                    } else if inner == iv {
                        self.m
                            .int53_iv_sum(iv_gp, end_gp, acc_fp, sub, &free_gp, scalar)?;
                    } else if !sub
                        && g.node(inner).op == Op::ModMagic
                        && let &[j, u, _m] = &g.node(inner).ins[..]
                        && j == iv
                        && g.node(u).block != h
                        && g.node(u).block != body
                        && let Some(u_gp) = entry_gp(u)
                    {
                        self.m
                            .int53_mod_sum(iv_gp, end_gp, u_gp, acc_fp, &free_gp, scalar)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

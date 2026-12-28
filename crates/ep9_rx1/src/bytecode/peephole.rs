// Copyright 2019 the V8 project authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Ported for ep9 from V8 src/regexp/regexp-bytecode-peephole.cc (BytecodeSequenceNode,
// BytecodePeepholeSequences, BytecodePeephole) at 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0.
// The V8 licence text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)").

//! The peephole pass (V8 `BytecodePeepholeOptimization`): it replaces fixed sequences of
//! bytecodes with one fused bytecode, mostly the scan loops of the search.
//!
//! ```text
//! LoadCurrentCharacter c, b, on_failure        SkipUntilChar cp_offset=c advance_by=n
//! CheckCharacter x, on_equal              ->     character=x bounds_check_offset=b
//! AdvanceCpAndGoto n, <back to the load>         on_match=on_equal on_no_match=on_failure
//! ```
//!
//! The sequences live in a trie; at each bytecode the pass takes the longest sequence whose
//! operand checks hold. A bytecode inside a replaced sequence that a jump from outside
//! reaches is kept after the fused bytecode (with every bytecode after it in the sequence),
//! and every jump target is moved by the size change before it.

use std::sync::LazyLock;

use ep9_mem::AVec;

use super::generator::BytecodeWriter;
use super::{BIT_TABLE_BYTES, BYTECODE_ALIGNMENT, Bytecode, OperandType};
use crate::memory;

/// An operand: its offset in its bytecode and its type (V8 `OpInfo`).
#[derive(Clone, Copy, Debug)]
struct OpInfo {
    offset: usize,
    ty: OperandType,
}

fn op(bc: Bytecode, name: &str) -> OpInfo {
    let i = bc.operand_index(name);
    OpInfo {
        offset: bc.operand_offset(i),
        ty: bc.operands()[i].1,
    }
}

/// V8 `BytecodeArgumentMapping`.
#[derive(Clone, Copy, Debug)]
enum Mapping {
    /// Copy the value at `src_offset` (from the sequence start, `src_len` bytes) to the
    /// operand `to` of the fused bytecode.
    Copy {
        src_offset: usize,
        src_len: usize,
        to: OpInfo,
    },
    /// The operand `to` is the place right after the sequence (and the bytecodes kept).
    OffsetAfterSequence { to: OpInfo },
}

/// V8 `BytecodeArgumentCheck`.
#[derive(Clone, Copy, Debug)]
enum Check {
    /// The value at `offset` is the sequence start plus `check_offset`.
    Address {
        offset: usize,
        length: usize,
        check_offset: usize,
    },
    /// The values at `offset` and `other_offset` are equal.
    Value {
        offset: usize,
        length: usize,
        other_offset: usize,
        other_length: usize,
    },
}

/// V8 `BytecodeSequenceNode`: one node of the trie.
#[derive(Clone, Debug, Default)]
struct SeqNode {
    bytecode: Option<Bytecode>,
    replacement: Option<Bytecode>,
    index_in_sequence: usize,
    /// The offset of this bytecode from the start of the sequence.
    start_offset: usize,
    parent: Option<usize>,
    children: Vec<(Bytecode, usize)>,
    mappings: Vec<Mapping>,
    checks: Vec<Check>,
}

impl SeqNode {
    fn sequence_length(&self) -> usize {
        self.start_offset + self.bytecode.expect("a bytecode").size()
    }
}

/// V8 `BytecodePeepholeSequences`: the trie (node 0 is the root).
struct Sequences {
    nodes: Vec<SeqNode>,
    /// The bytecodes that start a sequence, one bit each.
    starts: u128,
}

impl Sequences {
    /// V8 `FollowedBy`.
    fn followed_by(&mut self, node: usize, bc: Bytecode) -> usize {
        if let Some(&(_, child)) = self.nodes[node].children.iter().find(|(b, _)| *b == bc) {
            debug_assert!(self.nodes[child].checks.is_empty());
            return child;
        }
        let parent = &self.nodes[node];
        let mut new_node = SeqNode {
            bytecode: Some(bc),
            ..SeqNode::default()
        };
        if let Some(parent_bc) = parent.bytecode {
            new_node.start_offset = parent.start_offset + parent_bc.size();
            new_node.index_in_sequence = parent.index_in_sequence + 1;
            new_node.parent = Some(node);
        }
        let id = self.nodes.len();
        self.nodes.push(new_node);
        self.nodes[node].children.push((bc, id));
        id
    }

    /// V8 `ReplaceWith`.
    fn replace_with(&mut self, node: usize, bc: Bytecode) {
        debug_assert!(self.nodes[node].replacement.is_none());
        self.nodes[node].replacement = Some(bc);
    }

    /// V8 `GetNodeByIndexInSequence`.
    fn node_by_index(&self, mut node: usize, index: usize) -> usize {
        while self.nodes[node].index_in_sequence > index {
            node = self.nodes[node].parent.expect("a parent");
        }
        node
    }

    /// V8 `MapArgument`: operand `to` of the fused bytecode is operand `from` of the
    /// bytecode at `from_index` in the sequence.
    fn map_argument(&mut self, node: usize, to: OpInfo, from_index: usize, from: OpInfo) {
        let ref_node = self.node_by_index(node, from_index);
        let src_offset = self.nodes[ref_node].start_offset + from.offset;
        self.nodes[node].mappings.push(Mapping::Copy {
            src_offset,
            src_len: from.ty.size(),
            to,
        });
    }

    /// V8 `EmitOffsetAfterSequence`.
    fn emit_offset_after_sequence(&mut self, node: usize, to: OpInfo) {
        self.nodes[node]
            .mappings
            .push(Mapping::OffsetAfterSequence { to });
    }

    /// V8 `IfArgumentEqualsOffset`: the operand is the sequence start plus
    /// `check_byte_offset`.
    fn if_argument_equals_offset(&mut self, node: usize, op: OpInfo, check_byte_offset: usize) {
        let offset = self.nodes[node].start_offset + op.offset;
        self.nodes[node].checks.push(Check::Address {
            offset,
            length: op.ty.size(),
            check_offset: check_byte_offset,
        });
    }

    /// V8 `IfArgumentEqualsValueAtOffset`.
    fn if_argument_equals_value_at_offset(
        &mut self,
        node: usize,
        this_op: OpInfo,
        other_index: usize,
        other_op: OpInfo,
    ) {
        debug_assert_eq!(this_op.ty.size(), other_op.ty.size());
        let ref_node = self.node_by_index(node, other_index);
        let offset = self.nodes[node].start_offset + this_op.offset;
        let other_offset = self.nodes[ref_node].start_offset + other_op.offset;
        self.nodes[node].checks.push(Check::Value {
            offset,
            length: this_op.ty.size(),
            other_offset,
            other_length: other_op.ty.size(),
        });
    }

    /// V8 `CheckArguments`.
    fn check_arguments(&self, node: usize, bytecode: &[u8], pc: usize) -> bool {
        self.nodes[node].checks.iter().all(|check| match *check {
            Check::Address {
                offset,
                length,
                check_offset,
            } => argument_value(bytecode, pc + offset, length) == (pc + check_offset) as i64,
            Check::Value {
                offset,
                length,
                other_offset,
                other_length,
            } => {
                argument_value(bytecode, pc + offset, length)
                    == argument_value(bytecode, pc + other_offset, other_length)
            }
        })
    }

    fn find(&self, node: usize, bc: Bytecode) -> Option<usize> {
        self.nodes[node]
            .children
            .iter()
            .find(|(b, _)| *b == bc)
            .map(|&(_, child)| child)
    }

    /// V8 `DefineStandardSequences`. (V8 also lists the operands each fused bytecode drops,
    /// for a debug check only; they are not listed here.)
    fn standard() -> Sequences {
        use Bytecode as B;
        let mut s = Sequences {
            nodes: vec![SeqNode::default()],
            starts: 0,
        };
        let root = 0;

        {
            let t = B::SkipUntilBitInTable;
            let n = s.followed_by(root, B::LoadCurrentCharacter);
            let n = s.followed_by(n, B::CheckBitInTable);
            let n = s.followed_by(n, B::AdvanceCpAndGoto);
            s.if_argument_equals_offset(n, op(B::AdvanceCpAndGoto, "on_goto"), 0);
            s.replace_with(n, t);
            s.map_argument(
                n,
                op(t, "cp_offset"),
                0,
                op(B::LoadCurrentCharacter, "cp_offset"),
            );
            s.map_argument(n, op(t, "advance_by"), 2, op(B::AdvanceCpAndGoto, "by"));
            s.map_argument(n, op(t, "table"), 1, op(B::CheckBitInTable, "table"));
            s.map_argument(
                n,
                op(t, "bounds_check_offset"),
                0,
                op(B::LoadCurrentCharacter, "bounds_check_offset"),
            );
            s.map_argument(
                n,
                op(t, "on_match"),
                1,
                op(B::CheckBitInTable, "on_bit_set"),
            );
            s.map_argument(
                n,
                op(t, "on_no_match"),
                0,
                op(B::LoadCurrentCharacter, "on_failure"),
            );
        }

        {
            let t = B::SkipUntilCharAnd;
            let n = s.followed_by(root, B::LoadCurrentCharacter);
            let n = s.followed_by(n, B::CheckCharacterAfterAnd);
            let n = s.followed_by(n, B::AdvanceCpAndGoto);
            s.if_argument_equals_offset(n, op(B::AdvanceCpAndGoto, "on_goto"), 0);
            s.replace_with(n, t);
            s.map_argument(
                n,
                op(t, "cp_offset"),
                0,
                op(B::LoadCurrentCharacter, "cp_offset"),
            );
            s.map_argument(n, op(t, "advance_by"), 2, op(B::AdvanceCpAndGoto, "by"));
            s.map_argument(
                n,
                op(t, "character"),
                1,
                op(B::CheckCharacterAfterAnd, "character"),
            );
            s.map_argument(n, op(t, "mask"), 1, op(B::CheckCharacterAfterAnd, "mask"));
            s.map_argument(
                n,
                op(t, "bounds_check_offset"),
                0,
                op(B::LoadCurrentCharacter, "bounds_check_offset"),
            );
            s.map_argument(
                n,
                op(t, "on_match"),
                1,
                op(B::CheckCharacterAfterAnd, "on_equal"),
            );
            s.map_argument(
                n,
                op(t, "on_no_match"),
                0,
                op(B::LoadCurrentCharacter, "on_failure"),
            );
        }

        {
            let t = B::SkipUntilChar;
            let n = s.followed_by(root, B::LoadCurrentCharacter);
            let n = s.followed_by(n, B::CheckCharacter);
            let n = s.followed_by(n, B::AdvanceCpAndGoto);
            s.if_argument_equals_offset(n, op(B::AdvanceCpAndGoto, "on_goto"), 0);
            s.replace_with(n, t);
            s.map_argument(
                n,
                op(t, "cp_offset"),
                0,
                op(B::LoadCurrentCharacter, "cp_offset"),
            );
            s.map_argument(n, op(t, "advance_by"), 2, op(B::AdvanceCpAndGoto, "by"));
            s.map_argument(n, op(t, "character"), 1, op(B::CheckCharacter, "character"));
            s.map_argument(
                n,
                op(t, "bounds_check_offset"),
                0,
                op(B::LoadCurrentCharacter, "bounds_check_offset"),
            );
            s.map_argument(n, op(t, "on_match"), 1, op(B::CheckCharacter, "on_equal"));
            s.map_argument(
                n,
                op(t, "on_no_match"),
                0,
                op(B::LoadCurrentCharacter, "on_failure"),
            );
        }

        {
            let t = B::SkipUntilCharOrChar;
            let n = s.followed_by(root, B::LoadCurrentCharacter);
            let n = s.followed_by(n, B::CheckCharacter);
            let n = s.followed_by(n, B::CheckCharacter);
            s.if_argument_equals_value_at_offset(
                n,
                op(B::CheckCharacter, "on_equal"),
                1,
                op(B::CheckCharacter, "on_equal"),
            );
            let n = s.followed_by(n, B::AdvanceCpAndGoto);
            s.if_argument_equals_offset(n, op(B::AdvanceCpAndGoto, "on_goto"), 0);
            s.replace_with(n, t);
            s.map_argument(
                n,
                op(t, "cp_offset"),
                0,
                op(B::LoadCurrentCharacter, "cp_offset"),
            );
            s.map_argument(n, op(t, "advance_by"), 3, op(B::AdvanceCpAndGoto, "by"));
            s.map_argument(n, op(t, "char1"), 1, op(B::CheckCharacter, "character"));
            s.map_argument(n, op(t, "char2"), 2, op(B::CheckCharacter, "character"));
            s.map_argument(
                n,
                op(t, "bounds_check_offset"),
                0,
                op(B::LoadCurrentCharacter, "bounds_check_offset"),
            );
            s.map_argument(n, op(t, "on_match"), 1, op(B::CheckCharacter, "on_equal"));
            s.map_argument(
                n,
                op(t, "on_no_match"),
                0,
                op(B::LoadCurrentCharacter, "on_failure"),
            );
        }

        {
            let t = B::SkipUntilGtOrNotBitInTable;
            let n = s.followed_by(root, B::LoadCurrentCharacter);
            let n = s.followed_by(n, B::CheckCharacterGT);
            // The target of CheckCharacterGT is the first bytecode after the sequence.
            s.if_argument_equals_offset(n, op(B::CheckCharacterGT, "on_greater"), 60);
            let n = s.followed_by(n, B::CheckBitInTable);
            // The target of CheckBitInTable is the AdvanceCpAndGoto at the end.
            s.if_argument_equals_offset(n, op(B::CheckBitInTable, "on_bit_set"), 52);
            let n = s.followed_by(n, B::GoTo);
            // GoTo goes where CheckCharacterGT goes (after the sequence).
            s.if_argument_equals_value_at_offset(
                n,
                op(B::GoTo, "label"),
                1,
                op(B::CheckCharacterGT, "on_greater"),
            );
            let n = s.followed_by(n, B::AdvanceCpAndGoto);
            s.if_argument_equals_offset(n, op(B::AdvanceCpAndGoto, "on_goto"), 0);
            s.replace_with(n, t);
            s.map_argument(
                n,
                op(t, "cp_offset"),
                0,
                op(B::LoadCurrentCharacter, "cp_offset"),
            );
            s.map_argument(n, op(t, "advance_by"), 4, op(B::AdvanceCpAndGoto, "by"));
            s.map_argument(n, op(t, "character"), 1, op(B::CheckCharacterGT, "limit"));
            s.map_argument(n, op(t, "table"), 2, op(B::CheckBitInTable, "table"));
            s.map_argument(
                n,
                op(t, "bounds_check_offset"),
                0,
                op(B::LoadCurrentCharacter, "bounds_check_offset"),
            );
            s.map_argument(
                n,
                op(t, "on_match"),
                1,
                op(B::CheckCharacterGT, "on_greater"),
            );
            s.map_argument(
                n,
                op(t, "on_no_match"),
                0,
                op(B::LoadCurrentCharacter, "on_failure"),
            );
        }

        {
            let t = B::SkipUntilOneOfMasked;
            let n = s.followed_by(root, B::Load4CurrentChars);
            let n = s.followed_by(n, B::AndCheck4Chars);
            // The target is the second AndCheck4Chars (right after AdvanceCpAndGoto).
            s.if_argument_equals_offset(n, op(B::AndCheck4Chars, "on_equal"), 0x24);
            let n = s.followed_by(n, B::AdvanceCpAndGoto);
            s.if_argument_equals_offset(n, op(B::AdvanceCpAndGoto, "on_goto"), 0);
            let n = s.followed_by(n, B::AndCheck4Chars);
            let n = s.followed_by(n, B::AndCheckNot4Chars);
            // The target is AdvanceCpAndGoto.
            s.if_argument_equals_offset(n, op(B::AndCheckNot4Chars, "on_not_equal"), 0x1c);
            s.replace_with(n, t);
            s.map_argument(
                n,
                op(t, "cp_offset"),
                0,
                op(B::Load4CurrentChars, "cp_offset"),
            );
            s.map_argument(n, op(t, "advance_by"), 2, op(B::AdvanceCpAndGoto, "by"));
            s.map_argument(
                n,
                op(t, "both_chars"),
                1,
                op(B::AndCheck4Chars, "characters"),
            );
            s.map_argument(n, op(t, "both_mask"), 1, op(B::AndCheck4Chars, "mask"));
            s.map_argument(
                n,
                op(t, "max_offset"),
                0,
                op(B::Load4CurrentChars, "bounds_check_offset"),
            );
            s.map_argument(n, op(t, "chars1"), 3, op(B::AndCheck4Chars, "characters"));
            s.map_argument(n, op(t, "mask1"), 3, op(B::AndCheck4Chars, "mask"));
            s.map_argument(
                n,
                op(t, "chars2"),
                4,
                op(B::AndCheckNot4Chars, "characters"),
            );
            s.map_argument(n, op(t, "mask2"), 4, op(B::AndCheckNot4Chars, "mask"));
            s.map_argument(n, op(t, "on_match1"), 3, op(B::AndCheck4Chars, "on_equal"));
            s.emit_offset_after_sequence(n, op(t, "on_match2"));
            s.map_argument(
                n,
                op(t, "on_failure"),
                0,
                op(B::Load4CurrentChars, "on_failure"),
            );
        }

        // SkipUntilOneOfMasked3 replaces, at these offsets:
        //   bc0 0x00 SkipUntilBitInTable   bc1 0x24 Load4CurrentChars  bc2 0x30 AndCheck4Chars
        //   bc3 0x40 AdvanceCpAndGoto      bc4 0x48 Load4CurrentChars  bc5 0x54 AndCheck4Chars
        //   bc6 0x64 AndCheck4Chars        bc7 0x74 AndCheckNot4Chars
        {
            const BC0: usize = 0x0;
            const BC1: usize = 0x24;
            const BC3: usize = 0x40;
            const BC4: usize = 0x48;
            let t = B::SkipUntilOneOfMasked3;
            let n = s.followed_by(root, B::SkipUntilBitInTable);
            s.if_argument_equals_offset(n, op(B::SkipUntilBitInTable, "on_match"), BC1);
            s.if_argument_equals_offset(n, op(B::SkipUntilBitInTable, "on_no_match"), BC1);
            debug_assert_eq!(s.nodes[n].sequence_length(), BC1);
            let n = s.followed_by(n, B::Load4CurrentChars);
            let n = s.followed_by(n, B::AndCheck4Chars);
            s.if_argument_equals_offset(n, op(B::AndCheck4Chars, "on_equal"), BC4);
            debug_assert_eq!(s.nodes[n].sequence_length(), BC3);
            let n = s.followed_by(n, B::AdvanceCpAndGoto);
            s.if_argument_equals_offset(n, op(B::AdvanceCpAndGoto, "on_goto"), BC0);
            debug_assert_eq!(s.nodes[n].sequence_length(), BC4);
            let n = s.followed_by(n, B::Load4CurrentChars);
            s.if_argument_equals_offset(n, op(B::Load4CurrentChars, "on_failure"), BC3);
            let n = s.followed_by(n, B::AndCheck4Chars);
            let n = s.followed_by(n, B::AndCheck4Chars);
            let n = s.followed_by(n, B::AndCheckNot4Chars);
            s.if_argument_equals_offset(n, op(B::AndCheckNot4Chars, "on_not_equal"), BC3);
            s.replace_with(n, t);
            s.map_argument(
                n,
                op(t, "bc0_cp_offset"),
                0,
                op(B::SkipUntilBitInTable, "cp_offset"),
            );
            s.map_argument(
                n,
                op(t, "bc0_advance_by"),
                0,
                op(B::SkipUntilBitInTable, "advance_by"),
            );
            s.map_argument(
                n,
                op(t, "bc0_table"),
                0,
                op(B::SkipUntilBitInTable, "table"),
            );
            s.map_argument(
                n,
                op(t, "bc1_bounds_check_offset"),
                1,
                op(B::Load4CurrentChars, "bounds_check_offset"),
            );
            s.map_argument(
                n,
                op(t, "bc1_on_failure"),
                1,
                op(B::Load4CurrentChars, "on_failure"),
            );
            s.map_argument(
                n,
                op(t, "bc1_cp_offset"),
                1,
                op(B::Load4CurrentChars, "cp_offset"),
            );
            s.map_argument(
                n,
                op(t, "bc2_characters"),
                2,
                op(B::AndCheck4Chars, "characters"),
            );
            s.map_argument(n, op(t, "bc2_mask"), 2, op(B::AndCheck4Chars, "mask"));
            s.map_argument(n, op(t, "bc3_by"), 3, op(B::AdvanceCpAndGoto, "by"));
            s.map_argument(
                n,
                op(t, "bc4_bounds_check_offset"),
                4,
                op(B::Load4CurrentChars, "bounds_check_offset"),
            );
            s.map_argument(
                n,
                op(t, "bc4_cp_offset"),
                4,
                op(B::Load4CurrentChars, "cp_offset"),
            );
            s.map_argument(
                n,
                op(t, "bc5_characters"),
                5,
                op(B::AndCheck4Chars, "characters"),
            );
            s.map_argument(n, op(t, "bc5_mask"), 5, op(B::AndCheck4Chars, "mask"));
            s.map_argument(
                n,
                op(t, "bc5_on_equal"),
                5,
                op(B::AndCheck4Chars, "on_equal"),
            );
            s.map_argument(
                n,
                op(t, "bc6_characters"),
                6,
                op(B::AndCheck4Chars, "characters"),
            );
            s.map_argument(n, op(t, "bc6_mask"), 6, op(B::AndCheck4Chars, "mask"));
            s.map_argument(
                n,
                op(t, "bc6_on_equal"),
                6,
                op(B::AndCheck4Chars, "on_equal"),
            );
            s.map_argument(
                n,
                op(t, "bc7_characters"),
                7,
                op(B::AndCheckNot4Chars, "characters"),
            );
            s.map_argument(n, op(t, "bc7_mask"), 7, op(B::AndCheckNot4Chars, "mask"));
            s.emit_offset_after_sequence(n, op(t, "fallthrough_jump_target"));
        }

        for &(bc, _) in &s.nodes[root].children {
            s.starts |= 1 << bc as u8;
        }
        s
    }
}

const _: () = assert!(Bytecode::ALL.len() <= u128::BITS as usize);

static SEQUENCES: LazyLock<Sequences> = LazyLock::new(Sequences::standard);

/// V8 `GetArgumentValue`: 1 byte unsigned, 2 bytes signed, 4 bytes signed.
fn argument_value(bytecode: &[u8], at: usize, length: usize) -> i64 {
    match length {
        1 => i64::from(bytecode[at]),
        2 => i64::from(i16::from_le_bytes([bytecode[at], bytecode[at + 1]])),
        4 => i64::from(i32::from_le_bytes([
            bytecode[at],
            bytecode[at + 1],
            bytecode[at + 2],
            bytecode[at + 3],
        ])),
        _ => unreachable!("operand length {length}"),
    }
}

/// Longest peephole sequence matching `bytecode` starting at `start_pc` (node index in
/// `seqs`), or `None` if no sequence matches.
fn find_sequence(seqs: &Sequences, bytecode: &[u8], start_pc: usize) -> Option<usize> {
    if (seqs.starts >> bytecode[start_pc]) & 1 == 0 {
        return None;
    }
    let mut node = 0;
    let mut valid_seq_end = None;
    let mut current_pc = start_pc;
    while current_pc < bytecode.len() {
        let bc = Bytecode::from_byte(bytecode[current_pc]).expect("a valid bytecode");
        let Some(next) = seqs.find(node, bc) else {
            break;
        };
        node = next;
        if !seqs.check_arguments(node, bytecode, start_pc) {
            break;
        }
        if seqs.nodes[node].replacement.is_some() {
            valid_seq_end = Some(node);
        }
        current_pc += bc.size();
    }
    valid_seq_end
}

/// V8 `BytecodePeephole`.
struct Peephole<'s, 'a> {
    seqs: &'static Sequences,
    src: &'s BytecodeWriter<'a>,
    dst: BytecodeWriter<'a>,
    /// How many jumps go to each 4-byte block (old offsets; V8 has a map).
    jump_usage_counts: AVec<'a, u32>,
    /// From each old offset on (the key), the delta to the new offset. Sorted: the pass goes
    /// forward, so each new key is above the others (V8 has a map).
    jump_destination_fixups: AVec<'a, (i64, i64)>,
    /// The first old place not yet copied.
    next_src_pc_to_emit: usize,
}

impl<'s, 'a> Peephole<'s, 'a> {
    fn new(seqs: &'static Sequences, src: &'s BytecodeWriter<'a>) -> Peephole<'s, 'a> {
        let arena = *src.buffer.allocator();
        let mut jump_usage_counts = memory::filled(0, src.pc() / BYTECODE_ALIGNMENT, arena);
        for &(_, target) in &src.jump_edges {
            jump_usage_counts[target / BYTECODE_ALIGNMENT] += 1;
        }
        let mut jump_destination_fixups = Vec::with_capacity_in(16, arena);
        // A sentinel before the first place.
        jump_destination_fixups.push((-1, 0));
        Peephole {
            seqs,
            src,
            dst: BytecodeWriter::with_capacity(src.buffer.len(), src.jump_edges.len(), arena),
            jump_usage_counts,
            jump_destination_fixups,
            next_src_pc_to_emit: 0,
        }
    }

    /// V8 `TryOptimizeSequence`: the length replaced at `start_pc` (0 for none).
    fn try_optimize_sequence(&mut self, start_pc: usize) -> usize {
        match find_sequence(self.seqs, &self.src.buffer, start_pc) {
            Some(end) => {
                let last_node = &self.seqs.nodes[end];
                self.emit_optimization(start_pc, last_node);
                last_node.sequence_length()
            }
            None => 0,
        }
    }

    /// V8 `EmitOptimization`.
    fn emit_optimization(&mut self, start_pc: usize, last_node: &SeqNode) {
        let src = self.src;
        // Copy what was not copied yet.
        if start_pc > self.next_src_pc_to_emit {
            self.dst.emit_raw(
                src,
                self.next_src_pc_to_emit,
                start_pc - self.next_src_pc_to_emit,
            );
        }
        let sequence_length = last_node.sequence_length();
        let seq_end = start_pc + sequence_length;
        self.next_src_pc_to_emit = seq_end;

        // The jumps from inside the sequence go away; the fused bytecode adds its own.
        for &(_, target) in src.edges_in(start_pc..seq_end) {
            self.jump_usage_counts[target / BYTECODE_ALIGNMENT] -= 1;
        }

        let optimized_start_pc = self.dst.pc();
        let mut after_sequence_offsets = Vec::new_in(*src.buffer.allocator());
        let bc = last_node.replacement.expect("a sequence end");
        self.dst.begin(bc);
        for mapping in &last_node.mappings {
            match *mapping {
                Mapping::Copy {
                    src_offset,
                    src_len,
                    to,
                } => {
                    let at = optimized_start_pc + to.offset;
                    let from = start_pc + src_offset;
                    match to.ty {
                        OperandType::BitTable => {
                            debug_assert_eq!(src_len, BIT_TABLE_BYTES);
                            let bits = &src.buffer[from..from + BIT_TABLE_BYTES];
                            self.dst.put_table(at, bits);
                        }
                        OperandType::JumpTarget => {
                            let target = argument_value(&src.buffer, from, src_len);
                            let target = usize::try_from(target).expect("a jump target");
                            self.jump_usage_counts[target / BYTECODE_ALIGNMENT] += 1;
                            self.dst.put_jump(at, target);
                        }
                        ty => {
                            let value = argument_value(&src.buffer, from, src_len);
                            // V8 static_cast to the operand's C type.
                            let value = match ty.size() {
                                1 => value & 0xff,
                                2 if matches!(ty, OperandType::Char | OperandType::Register) => {
                                    value & 0xffff
                                }
                                _ => value,
                            };
                            self.dst.put(at, ty, value);
                        }
                    }
                }
                Mapping::OffsetAfterSequence { to } => {
                    after_sequence_offsets.push(optimized_start_pc + to.offset);
                    // A place holder until the place is known.
                    self.dst
                        .put(optimized_start_pc + to.offset, OperandType::JumpTarget, 0);
                }
            }
        }
        debug_assert_eq!(self.dst.pc(), optimized_start_pc + bc.size());

        let mut fixup_length = bc.size() as i64 - sequence_length as i64;

        // A jump from outside into the old sequence keeps the bytecodes from its target on.
        let inside = start_pc / BYTECODE_ALIGNMENT + 1..seq_end / BYTECODE_ALIGNMENT;
        let candidate = inside
            .into_iter()
            .find(|&block| self.jump_usage_counts[block] != 0)
            .map(|block| block * BYTECODE_ALIGNMENT);
        match candidate {
            Some(destination) => {
                let mut preserve_from = destination;
                // A jump in the kept part to a place in the sequence before it keeps that
                // place too.
                let first = preserve_from;
                for &(_, target) in src.edges_in(first..seq_end) {
                    if target > start_pc && target < preserve_from {
                        preserve_from = target;
                    }
                }
                // Everything to the end of the sequence is kept (V8: conservative).
                let preserve_length = seq_end - preserve_from;
                fixup_length += preserve_length as i64;
                self.add_jump_destination_fixup(fixup_length, start_pc as i64 + 1);
                // Jumps to the kept part move to its new place.
                let fixup = self.dst.pc() as i64 - preserve_from as i64;
                self.set_jump_destination_fixup(fixup, preserve_from as i64);
                self.dst.emit_raw(src, preserve_from, preserve_length);
            }
            _ => self.add_jump_destination_fixup(fixup_length, start_pc as i64 + 1),
        }

        let after = self.dst.pc();
        for offset in after_sequence_offsets {
            self.dst.put(offset, OperandType::JumpTarget, after as i64);
            // Recorded with the old place, so FixJumps moves it with the others.
            self.dst.record_jump_edge(offset, seq_end);
        }
    }

    /// The fixup of the last key, which is before `pos`.
    fn previous_fixup(&self, pos: i64) -> i64 {
        let &(key, fixup) = self.jump_destination_fixups.last().expect("the sentinel");
        debug_assert!(key < pos, "the keys go up");
        fixup
    }

    /// V8 `AddJumpDestinationFixup`.
    fn add_jump_destination_fixup(&mut self, fixup: i64, pos: i64) {
        let previous = self.previous_fixup(pos);
        self.jump_destination_fixups.push((pos, previous + fixup));
    }

    /// V8 `SetJumpDestinationFixup`.
    fn set_jump_destination_fixup(&mut self, fixup: i64, pos: i64) {
        let previous = self.previous_fixup(pos);
        self.jump_destination_fixups
            .extend([(pos, fixup), (pos + 1, previous)]);
    }

    /// V8 `FixJumps`.
    fn fix_jumps(&mut self) {
        for i in 0..self.dst.jump_edges.len() {
            let (source, destination) = self.dst.jump_edges[i];
            let fixups = &self.jump_destination_fixups;
            let next = fixups.partition_point(|&(key, _)| key <= destination as i64);
            let delta = fixups[next - 1].1;
            let fixed = usize::try_from(destination as i64 + delta).expect("a new place");
            debug_assert!(fixed < self.dst.pc());
            debug_assert!(
                Bytecode::from_byte(self.dst.buffer[fixed]).is_some_and(|b| b != Bytecode::Break)
            );
            if fixed != destination {
                self.dst.put(source, OperandType::JumpTarget, fixed as i64);
                self.dst.jump_edges[i].1 = fixed;
            }
        }
    }
}

/// V8 `BytecodePeephole::OptimizeBytecode`: the new bytecode, or `None` when no sequence
/// matched (the input stays as it is).
pub(crate) fn optimize<'a>(src: &mut BytecodeWriter<'a>) -> Option<BytecodeWriter<'a>> {
    // Every standard peephole sequence contains an `AdvanceCpAndGoto` back-edge.
    if !src.has_advance_cp_and_goto {
        return None;
    }
    let seqs = &*SEQUENCES;
    let length = src.pc();
    let mut old_pc = 0;
    let first = loop {
        if old_pc >= length {
            return None;
        }
        if let Some(end_node) = find_sequence(seqs, &src.buffer, old_pc) {
            break (old_pc, end_node);
        }
        let bc = Bytecode::from_byte(src.buffer[old_pc]).expect("a valid bytecode");
        old_pc += bc.size();
    };

    src.sort_jump_edges();
    let mut p = Peephole::new(seqs, src);
    let first_node = &seqs.nodes[first.1];
    p.emit_optimization(first.0, first_node);
    old_pc = first.0 + first_node.sequence_length();
    while old_pc < length {
        let replaced = p.try_optimize_sequence(old_pc);
        if replaced > 0 {
            old_pc += replaced;
        } else {
            let bc = Bytecode::from_byte(src.buffer[old_pc]).expect("a valid bytecode");
            old_pc += bc.size();
        }
    }
    if old_pc > p.next_src_pc_to_emit {
        let from = p.next_src_pc_to_emit;
        p.dst.emit_raw(src, from, old_pc - from);
    }
    p.fix_jumps();
    Some(p.dst)
}

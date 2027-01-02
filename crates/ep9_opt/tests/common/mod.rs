//! What the tests share: a sample of the VM layout, a request for a JS function, and short ways to
//! make a graph.

#![allow(dead_code)]

pub mod check;
pub mod code;
pub mod functions;
pub mod leaves;
pub mod naive;
pub mod object;
pub mod programs;
pub mod props;
pub mod random;
pub mod ranges;
pub mod reader;
pub mod t0;

use ep9_bytecode::{Function, Register, VerifiedUnit};
use ep9_facts::{FactHeader, FactSnapshot, FactSource};
use ep9_masm::{Arch, CodeDesc, JitEnv, finalize_jit};
use ep9_opt::ir::{BlockId, FrameId, FrameState, Graph, Guard, NodeId, Op, Repr};
use ep9_opt::request::*;

/// The seed of the program of a random test, which prints it if the test fails there.
pub struct Seed(pub u64);

impl Drop for Seed {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("seed {}", self.0);
        }
    }
}

/// Numbers in the form of the VM layout. The Value encoding is the real one. The offsets are a
/// sample: `ep9_tier` gives the real ones, and no test here depends on one of them.
pub const LAYOUT: OptLayout = OptLayout {
    cx: CxFacts {
        budget: 8,
        native_limit: 48,
        stack_limit: 56,
        out_fp: 80,
        out_pc: 88,
        out_acc: 2400,
        table: 128,
        rt_inline: 2560,
        heap: 2408,
        global_this: 2416,
        realm: 2424,
        roots: 2432,
    },
    frame: FrameFacts {
        caller_fp: -64,
        return_pc: -56,
        callee: -48,
        argc: -40,
        function_info: -32,
        new_target: -24,
        context: -16,
        bytecode_offset: -8,
        receiver: -72,
        header_words: 8,
        native_word_offset: NATIVE_WORD,
    },
    function: FunctionFacts {
        vector: 72,
        code: 0,
        consts: 8,
        flag_generator: 256,
        flag_async: 512,
        flag_async_generator: 1024,
        flag_class_constructor: 64,
        flag_strict: 1,
        size: 192,
        slot_entry: 88,
        push: 100,
        push_t0: 2,
        direct_entry: 60,
    },
    rt: RtFacts {
        call_any: 1,
        stack_overflow: 5,
        unwind: 7,
        unwind_frame: 21,
        step1: 14,
        family_number: 18,
        family_access: 19,
        run_t0: 15,
        poll_loop: 17,
        deopt_code: 24,
        call_site: 0,
        construct_site: 0,
        new_object: 34,
        math: 35,
        code_unit: 36,
    },
    values: ValueBits {
        undefined: 0x0a,
        null: 0x02,
        true_: 0x07,
        false_: 0x06,
        hole: 0x22,
        int32_tag: 0xFFFE << 48,
        not_cell_mask: 0xFFFE << 48 | 3,
        double_offset: 1 << 49,
        nan: (0x7FF8 << 48) + (1 << 49),
    },
    object: ObjectFacts {
        shape_id: 0,
        kind: 4,
        gc_state: 7,
        slots: 8,
        cage_align: 1 << 32,
        shape_counts: 48,
        shape_kind_shift: 28,
        shape_flags: 56,
        frozen: 32,
        fields: 24,
        slots_data: 16,
        slots_kind: 12,
        slots_capacity: 8,
        string_last: 4,
        first_object: 13,
        function_context: 16,
        function_info: 0,
        function_kind: 0x22,
        iterator_kind: 0x23,
        iterator_object: 24,
        iterator_next: 32,
        iterator_gives: 40,
        string_length: 8,
        string_wide: 2,
        string_slice: 4,
        string_linked: 4,
        string_first: 16,
        string_data: 16,
        bigint: 6,
        // Not the offset of a string here, so that the code of one can not pass for that of the other.
        bigint_length: 12,
        validity_state: 8,
        validity_valid: 0xFFFE << 48 | 1,
        realm_lexical: 40,
    },
    tlab: TlabFacts {
        cursor: 16,
        limit: 24,
        page: 18,
        bits: 4160,
        header: 9 << 24 | 20,
    },
    array: ArrayFacts {
        kind: 21,
        length: 24,
        elements: 16,
        kind_values: 5,
        kind_doubles: 6,
        capacity: 8,
        data: 16,
        double_hole: 0x7FF8_0000_0000_0001,
        extensible_bit: 0,
        prototype: (6, 1),
        fuses: 80,
        no_elements: 16,
        intact: 1,
    },
    view: ViewFacts {
        first: 40,
        last: 51,
        buffer: 24,
        data: 32,
        length: 40,
        fixed: 7,
        buffer_class: 24,
        shared: 17,
    },
    getter: GetterFacts {
        handler: 60,
        sort: 8,
        getter: 9,
        valid: 16,
        holder: 24,
        location: 32,
        get: 8,
        function: 20,
        info: 24,
        id: 12,
        builtin: 1 << 31,
        view_length: 0x5207,
    },
    context: ContextFacts {
        kind: 9,
        previous: 8,
        length: 24,
        slots: 32,
    },
    feedback: FeedbackFacts {
        slots: 16,
        slot_size: 16,
        key: 0,
        value: 8,
        kind_mask: 15,
        shift: 4,
        in_object: 1,
        out_of_line: 2,
        array_length: 3,
        store_int32: 9,
        store_number: 11,
        store_heap: 13,
    },
    runtime: RuntimeFacts {
        poll_bit: 1 << 32,
        barrier_threshold: 0,
        dump_bytes: 256,
        site_argc_shift: 2,
        site_low_bits: 3,
        construct_stub: 9,
        inline_room: 0,
    },
    construct_text: &[],
};

/// The Value encoding.
pub const V: ValueBits = LAYOUT.values;

/// An empty snapshot from this run.
pub fn no_facts() -> FactSnapshot {
    FactSnapshot::new(FactHeader {
        bytecode_abi: ep9_bytecode::ABI_VERSION,
        unit_hash: [0; 32],
        source: FactSource::Runtime,
    })
}

/// The unit of a sloppy script.
pub fn unit(src: &str) -> VerifiedUnit {
    ep9_frontend::compile_script(src, ep9_frontend::Strictness::Sloppy)
        .unwrap_or_else(|e| panic!("{src}: {e:?}"))
}

/// A request for `f` with every switch in its place of S1.
pub fn request<'a>(function: u32, f: &'a Function, facts: &'a FactSnapshot) -> CompileRequest<'a> {
    CompileRequest {
        function,
        bytecode: &f.bytecode,
        handlers: &f.handlers,
        constants: &f.constants,
        slot_kinds: &f.feedback_slots,
        register_count: f.register_count,
        parameter_count: f.parameter_count,
        flags: 0,
        debug: false,
        osr: None,
        has_vector: true,
        force: false,
        facts,
        exited: &[],
        live: None,
        inlinees: &[],
        signatures: &[],
        arch: Arch::A64,
        control: Control::Threaded,
        target: Target::Jit,
        lowering: Lowering::Jit,
        guards: GuardTable::JIT,
        layout: &LAYOUT,
        tests: TestControls::OFF,
    }
}

/// The offset of a native word in the test world and in the golden cases of T1.
pub const NATIVE_WORD: u64 = 1 << 49;

/// True if the request has the offset of a native word (rule N4 of `lower::seams`). Without it the
/// tests of form T and of the nodes that read the FunctionInfo have nothing to run, and
/// `compile.rs` has the refusals.
pub fn native_feed() -> bool {
    let mut m = Make::new(0, 0);
    let f = m.state(None, &[]);
    m.safe(Op::LeaveT0, &[], f);
    let facts = no_facts();
    match ep9_opt::compile_graph(&by_hand(&m.g, &facts, &LAYOUT), &m.g) {
        Ok(_) => true,
        Err(Refusal::Missing(Part::NativeFeed)) => false,
        Err(e) => panic!("{e:?}"),
    }
}

/// A request for a graph made by hand, of form N: no bytecode is read.
pub fn by_hand<'a>(
    g: &Graph,
    facts: &'a FactSnapshot,
    layout: &'a OptLayout,
) -> CompileRequest<'a> {
    CompileRequest {
        function: g.function,
        bytecode: &[0],
        handlers: &[],
        constants: &[],
        slot_kinds: &[],
        register_count: g.register_count,
        parameter_count: g.parameter_count,
        flags: 0,
        debug: false,
        osr: None,
        has_vector: true,
        force: true,
        facts,
        exited: &[],
        live: None,
        inlinees: &[],
        signatures: &[],
        arch: Arch::A64,
        control: Control::Nested,
        target: Target::Jit,
        lowering: Lowering::Jit,
        guards: GuardTable::JIT,
        layout,
        tests: TestControls::OFF,
    }
}

/// Parameter `k`.
pub const fn a(k: u32) -> Register {
    Register::parameter(k)
}

/// Local `i`.
pub const fn r(i: u32) -> Register {
    Register::local(i)
}

/// A graph with a block that gets the nodes.
pub struct Make {
    /// The graph.
    pub g: Graph,
    /// The block.
    pub b: BlockId,
    /// The instruction.
    pub bc: u32,
}

impl Make {
    /// A graph with its entry block.
    pub fn new(params: u32, regs: u32) -> Make {
        let mut g = Graph::new(0, params, regs, V);
        let b = g.add_block(0);
        Make { g, b, bc: 0 }
    }

    /// Moves to instruction `bc`.
    pub fn at(&mut self, bc: u32) -> &mut Make {
        self.bc = bc;
        self
    }

    /// A new block that gets the nodes from here.
    pub fn block(&mut self, bc: u32) -> BlockId {
        self.b = self.g.add_block(bc);
        self.bc = bc;
        self.b
    }

    /// A node with no guard and no state.
    pub fn op(&mut self, op: Op, ins: &[NodeId]) -> NodeId {
        self.g.push(self.b, self.bc, op, ins)
    }

    /// A phi of the form `repr`.
    pub fn phi(&mut self, repr: Repr, ins: &[NodeId]) -> NodeId {
        let n = self.op(Op::Phi, ins);
        self.g.node_mut(n).repr = repr;
        n
    }

    /// The state before instruction `bc`.
    pub fn state(&mut self, acc: Option<NodeId>, regs: &[(Register, NodeId)]) -> FrameId {
        self.g
            .add_frame(FrameState::new(self.bc, acc, regs.to_vec()))
    }

    /// A guard on a fact of this run, with feedback slot 0.
    pub fn guard(&mut self, op: Op, ins: &[NodeId], state: FrameId) -> NodeId {
        let g = Guard::deopt(FactSource::Runtime, Some(0));
        self.g.push_guard(self.b, self.bc, op, ins, state, g)
    }

    /// A safepoint.
    pub fn safe(&mut self, op: Op, ins: &[NodeId], state: FrameId) -> NodeId {
        self.g.push_safepoint(self.b, self.bc, op, ins, state)
    }

    /// `Jump` to `to`.
    pub fn jump(&mut self, to: BlockId) {
        self.op(Op::Jump, &[]);
        self.g.add_edge(self.b, to);
    }

    /// `Branch` on `c`.
    pub fn branch(&mut self, c: NodeId, yes: BlockId, no: BlockId) {
        self.op(Op::Branch, &[c]);
        self.g.add_edge(self.b, yes);
        self.g.add_edge(self.b, no);
    }
}

/// `function f(n) { var s = 0; for (var i = 0; i < n; i++) s = s + i; return s; }` as the graph that
/// `build` and `repr` should make: an int32 loop with a poll.
///
/// ```text
///  0  LdaZero ; Star r0 ; Star r1        8  s = s + i          14  JumpLoop 4
///  4  i < n ; JumpIfFalse 18            12  i++                18  return s
/// ```
pub fn sum_loop() -> Graph {
    let mut m = Make::new(1, 2);
    let n = m.op(Op::Param(a(0)), &[]);
    let zero = m.op(Op::ConstInt32(0), &[]);
    let (entry, header, body, exit) = (m.b, m.g.add_block(4), m.g.add_block(8), m.g.add_block(18));
    m.jump(header);

    (m.b, m.bc) = (header, 4);
    let s = m.phi(Repr::Int32, &[]);
    let i = m.phi(Repr::Int32, &[]);
    let f = m.state(None, &[(a(0), n), (r(0), s), (r(1), i)]);
    m.g.blocks[header.index()].entry = Some(f);
    let limit = m.guard(Op::CheckInt32, &[n], f);
    let less = m.op(Op::CompareInt32(ep9_opt::ir::Cond::Lt), &[i, limit]);
    m.branch(less, body, exit);

    (m.b, m.bc) = (body, 8);
    let f = m.state(None, &[(a(0), n), (r(0), s), (r(1), i)]);
    let s2 = m.guard(Op::Int32(ep9_opt::ir::Int32Op::Add), &[s, i], f);
    m.at(12);
    let one = m.op(Op::ConstInt32(1), &[]);
    let f = m.state(None, &[(a(0), n), (r(0), s2), (r(1), i)]);
    let i2 = m.guard(Op::Int32(ep9_opt::ir::Int32Op::Add), &[i, one], f);
    m.at(14);
    let f = m.state(None, &[(a(0), n), (r(0), s2), (r(1), i2)]);
    m.safe(Op::Poll { slot: 2 }, &[], f);
    m.jump(header);

    (m.b, m.bc) = (exit, 18);
    let v = m.op(Op::BoxInt32, &[s]);
    m.op(Op::Return, &[v]);
    debug_assert_eq!(entry, BlockId(0));
    m.g.set_ins(s, &[zero, s2]);
    m.g.set_ins(i, &[zero, i2]);
    m.g.settle();
    m.g
}

/// Compares `text` with a file of `tests/golden`. `EP9_BLESS=1` writes the file.
pub fn golden(name: &str, text: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    if std::env::var_os("EP9_BLESS").is_some() {
        std::fs::write(&path, text).expect("the golden file");
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default();
    if want != text {
        let line = want
            .lines()
            .zip(text.lines())
            .position(|(a, b)| a != b)
            .unwrap_or(want.lines().count().min(text.lines().count()));
        panic!(
            "{name} differs at line {}:\n  file {:?}\n  now  {:?}\nrun with EP9_BLESS=1 if the change is right",
            line + 1,
            want.lines().nth(line),
            text.lines().nth(line)
        );
    }
}

/// The env of the golden files of T1: the text at 0, entry i at 2192 + 8 i, IC word c at 24 + 8 c.
struct AtZero;

impl JitEnv for AtZero {
    fn code_address(&self) -> u64 {
        0
    }
    fn stub(&self, _: u32) -> Option<u64> {
        None
    }
    fn runtime(&self, _: u32) -> Option<u64> {
        None
    }
    fn runtime_slot(&self, id: u32) -> Option<i64> {
        Some(2192 + 8 * i64::from(id))
    }
    fn link(&self, _: u32) -> Option<u64> {
        None
    }
    fn ic_cell(&self, _: u32) -> Option<u64> {
        None
    }
    fn ic_offset(&self, index: u32) -> Option<i64> {
        Some(24 + 8 * i64::from(index))
    }
    fn root_slot(&self, _: u32) -> Option<i64> {
        None
    }
    fn deopt_entry(&self) -> u64 {
        0
    }
    fn heap_const(&self, index: u32) -> Option<u64> {
        Some(0x7000 + 16 * u64::from(index))
    }
}

/// The finalized text of `desc`, for address 0.
pub fn text(desc: &CodeDesc) -> Vec<u8> {
    finalize_jit(desc, &AtZero).expect("the relocations").text
}

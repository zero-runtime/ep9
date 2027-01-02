//! The options that the text of a native unit depends on, and their hash: the header field
//! `codegen_flags` (H35 S4 step 4).
//!
//! ```text
//!  CodegenOptions::current()  the options of this build, on this target
//!    ep9c::native          ──> the translator reads them (crates/ep9_tier/src/facts.rs)
//!                          └─> hash() ──> the header field
//!    HostInfo::current()   ──> hash() ──> equal? the text runs, else the unit runs its bytecode
//! ```
//!
//! One list, so an option that changes the text changes the key: [`CodegenOptions::hash`] takes the
//! struct apart by name, and a new field does not build before it is there. The numbers of the VM
//! ([`LAYOUT`]) are in it too: the engine build id names the commit, not the changes of a tree that
//! is not clean. The test `the_key_has_every_number_of_the_text` of `ep9c` reads the names that the
//! translator gets and looks for each one here. One is missing on purpose: the offset of a native word
//! is a fact of the value encoding, whose version is a field of the header (`Versions`), and H25 keeps
//! its name out of this crate. The offset of the FunctionInfo word of a function cell is missing for the same
//! reason: it is a fact of the object layout, another field of the header.
//!
//! No text has a root shape in it, so the header field `root_shapes` stays 0 on both sides.

use ep9_bytecode::sha256::sha256;
use ep9_vm::layout;

/// What the writer of native unit text may choose or must know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodegenOptions {
    /// The code is form T of H38 (the T0 handler ABI: a JS call is a jump), else form N (a JS call
    /// nests a native frame).
    pub threaded: bool,
    /// The routines of the calls have the texts of the VM (`ep9_vm::layout::site_text`): their bytes are in the
    /// text, so they are in the hash. Else a call goes through the RuntimeTable.
    pub site_texts: bool,
    /// The IC words that the data register reaches: a site past them calls the runtime.
    pub ic_cell_max: u32,
    /// The most inline sites of a function.
    pub ic_sites_max: u32,
    /// The most sites of one kind with a cold block of their own.
    pub own_sites: u32,
    /// The numbers of the VM in the text.
    pub layout: &'static [u64],
}

impl CodegenOptions {
    /// The options of this build on this target. The limits are the ones of the JIT
    /// (`ep9_tier::t1`), so a function has the same text from both.
    pub const fn current() -> CodegenOptions {
        CodegenOptions {
            threaded: true,
            site_texts: true,
            // An aarch64 64-bit `ldr` reaches 8 x 4095 bytes.
            ic_cell_max: (8 * 4095 - layout::FEEDBACK_SLOTS) / 8,
            ic_sites_max: 256,
            own_sites: 16,
            layout: LAYOUT,
        }
    }

    /// The first 8 bytes of SHA-256 over a tag and every option.
    pub fn hash(&self) -> [u8; 8] {
        let CodegenOptions {
            threaded,
            site_texts,
            ic_cell_max,
            ic_sites_max,
            own_sites,
            layout: numbers,
        } = *self;
        let mut b = b"ep9 codegen options v2\0".to_vec();
        b.extend([u8::from(threaded), u8::from(site_texts)]);
        for v in [ic_cell_max, ic_sites_max, own_sites] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for v in numbers {
            b.extend_from_slice(&v.to_le_bytes());
        }
        if site_texts {
            for text in texts() {
                b.extend_from_slice(&(text.len() as u64).to_le_bytes());
                b.extend_from_slice(text);
            }
        }
        let digest = sha256(&b);
        core::array::from_fn(|i| digest[i])
    }
}

/// The texts of the VM that the shared routines of a unit are copies of.
fn texts() -> impl Iterator<Item = &'static [u8]> {
    let calls = (0..=layout::SITE_TEXTS).flat_map(|i| {
        let count = (i < layout::SITE_TEXTS).then_some(i);
        [false, true].map(|receiver| layout::site_text(count, receiver))
    });
    let accesses = [false, true].map(layout::access_text);
    calls.chain(accesses).chain([layout::construct_text()])
}

/// The numbers of `ep9_vm::layout` that the text has in it: offsets, kinds, tags, table entries.
#[allow(clippy::unnecessary_cast)] // the constants have 8 types
pub const LAYOUT: &[u64] = &[
    layout::FEEDBACK_SLOTS as u64,
    layout::CX_BUDGET as u64,
    layout::CX_NATIVE_LIMIT as u64,
    layout::CX_OUT_FP as u64,
    layout::CX_OUT_PC as u64,
    layout::CX_OUT_ACC as u64,
    layout::CX_UNIT_DATA as u64,
    layout::CX_TABLE as u64,
    layout::CX_RT_INLINE as u64,
    layout::CX_TIER_OPS as u64,
    layout::FP_FUNCTION_INFO as u64,
    layout::FP_CALLEE as u64,
    layout::FP_NEW_TARGET as u64,
    layout::FP_CALLER_FP as u64,
    layout::FP_RETURN_PC as u64,
    layout::FP_RECEIVER as u64,
    layout::FRAME_HEADER_WORDS as u64,
    layout::FI_VECTOR as u64,
    layout::FI_CODE as u64,
    layout::FI_SLOT_FORM as u64,
    layout::SLOT_FORM_THREADED as u64,
    layout::FI_SLOT_ENTRY as u64,
    layout::RT_POLL as u64,
    layout::RT_CALL_ANY as u64,
    layout::RT_STACK_OVERFLOW as u64,
    layout::RT_THROW as u64,
    layout::RT_UNWIND as u64,
    layout::RT_STEP1 as u64,
    layout::RT_RUN_T0 as u64,
    layout::RT_RECORD_CALL as u64,
    layout::RT_POLL_LOOP as u64,
    layout::POLL_OPTIMIZED,
    layout::RT_FAMILY_NUMBER as u64,
    layout::RT_FAMILY_ACCESS as u64,
    layout::RT_CONSTRUCT as u64,
    layout::RT_UNWIND_FRAME as u64,
    layout::RT_CALL_PUSH as u64,
    layout::RT_ACCESS_PUSH as u64,
    layout::RT_CONSTRUCT_SITE as u64,
    layout::RT_CALL_SITE as u64,
    layout::RT_PLACED_SITE as u64,
    layout::RT_ACCESS_SITE as u64,
    layout::HOLE as u64,
    layout::SHAPE_ID_BYTE as u64,
    layout::SMI_KIND_MASK as u64,
    layout::SMI_SHIFT as u64,
    layout::SMI_FIELD_IN_OBJECT as u64,
    layout::SMI_FIELD_OUT_OF_LINE as u64,
    layout::OBJECT_SLOTS as u64,
    layout::IC_HANDLER_KIND as u64,
    layout::IC_HANDLER_CELL as u64,
    layout::IC_HANDLER_REF as u64,
    layout::IC_HANDLER_LOCATION as u64,
    layout::IC_HANDLER_PROTO_LOAD as u64,
    layout::VALIDITY_STATE as u64,
    layout::VALIDITY_VALID as u64,
    layout::POLY_CASES as u64,
    layout::POLY_CASE_SIZE as u64,
    layout::POLY_HANDLER as u64,
    layout::POLY_COUNT as u64,
    layout::FI_CONSTS as u64,
    layout::FP_CONTEXT as u64,
    layout::KIND_BYTE as u64,
    layout::KIND_CONTEXT as u64,
    layout::CONTEXT_PREVIOUS as u64,
    layout::CONTEXT_LENGTH as u64,
    layout::CONTEXT_SLOTS as u64,
    layout::KIND_ARRAY as u64,
    layout::ARRAY_LENGTH as u64,
    layout::ARRAY_ELEMENTS as u64,
    layout::KIND_ELEMENTS as u64,
    layout::ELEMENTS_CAPACITY as u64,
    layout::ELEMENTS_DATA as u64,
    layout::CX_GLOBAL_THIS as u64,
    layout::CX_REALM as u64,
    layout::REALM_GLOBAL_LEXICAL as u64,
    layout::IC_HANDLER_GLOBAL as u64,
    layout::KIND_OBJECT as u64,
    layout::KIND_OBJECT_LAST as u64,
    layout::KIND_ELEMENTS_DOUBLE as u64,
    layout::ELEMENTS_DOUBLE_HOLE as u64,
    layout::PROFILE_WINDOW_FLOOR as u64,
    layout::SHAPE_COUNTS as u64,
    layout::SHAPE_ELEMENTS_KIND_SHIFT as u64,
    layout::KIND_SYMBOL as u64,
    layout::KIND_BIGINT as u64,
    layout::KIND_FUNCTION as u64,
    layout::KIND_BOUND_FUNCTION as u64,
    layout::KIND_PROXY_CALLABLE as u64,
    layout::BINARY_HINT_NUMBER as u64,
    layout::COMPARE_HINT_NUMBER as u64,
    layout::COMPARE_HINT_NULLISH as u64,
    layout::COMPARE_HINT_RECEIVER as u64,
    layout::COMPARE_HINT_BOOLEAN as u64,
    layout::COMPARE_HINT_SYMBOL as u64,
    layout::COMPARE_HINT_OTHER as u64,
    layout::BINARY_HINT_INT32_OVERFLOW as u64,
    layout::SMI_ARRAY_LENGTH as u64,
    layout::SMI_STRING_LENGTH as u64,
    layout::STRING_CELL_LENGTH as u64,
    layout::KIND_STRING_LAST as u64,
    layout::BIGINT_CELL_LENGTH as u64,
    layout::SMI_FIELD_INT32_IN_OBJECT as u64,
    layout::SMI_FIELD_NUMBER_IN_OBJECT as u64,
    layout::SMI_FIELD_HEAP_IN_OBJECT as u64,
    layout::CX_HEAP as u64,
    layout::GC_STATE_BYTE as u64,
    layout::ACCESS_SLOTS as u64,
    layout::CONSTRUCT_FRAME_STUB as u64,
    layout::CALL_SITE_ARGC_SHIFT as u64,
    layout::CALL_SITE_LOW_BITS as u64,
    layout::KIND_GENERATOR as u64,
    layout::GEN_STATE as u64,
    layout::GEN_STATE_EXECUTING as u64,
    layout::GEN_MODE as u64,
    layout::GEN_MODE_ASYNC_FUNCTION as u64,
    layout::GEN_FUNCTION as u64,
    layout::GEN_CONTEXT as u64,
    layout::GEN_REGS as u64,
    layout::GEN_RESUME_MODE as u64,
    layout::GEN_ASYNC as u64,
    layout::KIND_MODULE as u64,
    layout::MODULE_ENVIRONMENT as u64,
    layout::MODULE_ENV_CELLS as u64,
    layout::KIND_POLY_IC as u64,
    layout::IC_HANDLER_MISSING as u64,
    layout::IC_HANDLER_PROTO_DICT_LOAD as u64,
    layout::IC_HANDLER_ADD as u64,
    layout::SLOTS_CAPACITY as u64,
    layout::SLOTS_DATA as u64,
    layout::SHAPE_COUNT_MASK as u64,
    layout::SHAPE_DESCRIPTORS as u64,
    layout::DESCRIPTOR_SIZE_LOG2 as u64,
    layout::DESCRIPTORS_DETAILS as u64,
    layout::DETAILS_REP_SHIFT as u64,
    layout::REPS_INT32 as u64,
    layout::REPS_NUMBER as u64,
    layout::REPS_HEAP as u64,
    layout::SHAPE_CAGE_ALIGN as u64,
    layout::SHAPE_FLAGS as u64,
    layout::SHAPE_FLAG_FROZEN as u64,
    layout::INSTANCEOF_CELL as u64,
    layout::INSTANCEOF_SHAPE as u64,
    layout::INSTANCEOF_FIELD as u64,
    layout::FUNCTION_FIELDS as u64,
    layout::SHAPE_CAPACITY_SHIFT as u64,
    layout::SHAPE_CAPACITY_BITS as u64,
    layout::SHAPE_PROTO as u64,
    layout::KIND_PROXY as u64,
    layout::FLAGS_BYTE as u64,
    layout::FLAG_ATOM_BIT as u64,
    layout::COMPARE_HINT_ATOM as u64,
    layout::COMPARE_HINT_STRING as u64,
    layout::CX_STUB_LOADS as u64,
    layout::CX_STUB_STORES as u64,
    layout::STUB_ENTRIES_LOG2 as u64,
    layout::STUB_ENTRY_LOG2 as u64,
    layout::STUB_VICTIM_LOADS as u64,
    layout::STUB_VICTIM_STORES as u64,
    layout::STUB_VICTIM_LOG2 as u64,
    layout::STUB_OP_LOAD as u64,
    layout::STUB_OP_STORE as u64,
    layout::STUB_OP_DEFINE as u64,
    layout::STUB_OP_SYMBOL_LOAD as u64,
    layout::STUB_OP_SYMBOL_STORE as u64,
    layout::STUB_OP_SYMBOL_DEFINE as u64,
    layout::IC_MEGA as u64,
    layout::KEYED_SYMBOL_BIT as u64,
    layout::KEYED_OBJECT_BIT as u64,
    layout::DEFINE_PRIVATE_FLAGS as u64,
    layout::HEAP_BARRIER_THRESHOLD as u64,
    layout::ELEMENTS_DOUBLE_CAPACITY as u64,
    layout::ELEMENTS_DOUBLE_DATA as u64,
    layout::SITE_TEXTS as u64,
    layout::RT_STEPS as u64,
    layout::CX_ROOTS as u64,
    layout::CX_PENDING_MESSAGE as u64,
    layout::ROOTS_CHARS as u64,
    layout::ROOTS_TYPEOF[0] as u64,
    layout::ROOTS_TYPEOF[1] as u64,
    layout::ROOTS_TYPEOF[2] as u64,
    layout::ROOTS_TYPEOF[3] as u64,
    layout::ROOTS_TYPEOF[4] as u64,
    layout::ROOTS_TYPEOF[5] as u64,
    layout::ROOTS_TYPEOF[6] as u64,
    layout::ROOTS_TYPEOF[7] as u64,
    layout::ROOTS_TYPEOF[8] as u64,
    layout::ROOTS_TYPEOF[9] as u64,
    layout::ROOTS_TYPEOF[10] as u64,
    layout::ROOTS_TYPEOF[11] as u64,
    layout::KEYED_INDEX_BIT as u64,
    layout::KEYED_STRING_BIT as u64,
    layout::CONS_PARTS[0] as u64,
    layout::CONS_PARTS[1] as u64,
    layout::STRING_DATA as u64,
    layout::KIND_VALIDITY_CELL as u64,
    layout::KIND_SHAPE as u64,
    layout::FOR_IN_BIT as u64,
    layout::ELEMENTS_KIND_PACKED_ELEMENTS as u64,
    layout::KEYED_ARRAY_BIT as u64,
    layout::KEYED_HOLE_BIT as u64,
    layout::KEYED_OUT_OF_BOUNDS_BIT as u64,
    layout::KEYED_KINDS_SHIFT as u64,
    layout::SHAPE_EXTENSIBLE_BIT as u64,
    layout::HEADER_PROTOTYPE.0 as u64,
    layout::HEADER_PROTOTYPE.1 as u64,
    layout::ROOTS_FUSES as u64,
    layout::FUSE_NO_ELEMENTS as u64,
    layout::FUSE_INTACT as u64,
    layout::ROOTS_ARRAY_PROTOTYPE as u64,
    layout::FUSE_NO_ELEMENTS_INITIAL as u64,
    layout::RT_INLINE_CAP as u64,
    layout::FEEDBACK_SLOT_SIZE as u64,
    layout::FEEDBACK_KEY as u64,
    layout::FEEDBACK_VALUE as u64,
    ep9_vm::tier::STUB_OP_NAME_LOAD as u64,
    ep9_vm::tier::KEYED_NAME_BIT as u64,
    ep9_bytecode::RuntimeId::RunClassFieldsInitializer as u64,
    // The optimized code (`ep9_tier/src/t2_facts.rs`).
    layout::FP_BYTECODE_OFFSET as u64,
    layout::FI_FLAG_GENERATOR as u64,
    layout::FI_FLAG_ASYNC as u64,
    layout::FI_FLAG_ASYNC_GENERATOR as u64,
    layout::FI_FLAG_CLASS_CONSTRUCTOR as u64,
    layout::FI_FLAG_STRICT as u64,
    layout::RT_DEOPT_CODE as u64,
    layout::OBJECT_FIELDS as u64,
    layout::FUNCTION_CONTEXT as u64,
    layout::DUMP_BYTES as u64,
    layout::FI_SIZE as u64,
    layout::RT_NEW_OBJECT as u64,
    layout::RT_MATH as u64,
    layout::KIND_SLOTS as u64,
    layout::HEAP_TLAB_CURSOR as u64,
    layout::HEAP_TLAB_LIMIT as u64,
    layout::HEAP_PAGE_LOG2 as u64,
    layout::HEAP_VO_BITS as u64,
    layout::NEW_OBJECT_HEADER as u64,
    layout::POLL_OPTIMIZED as u64,
    layout::RT_CODE_UNIT as u64,
    layout::KIND_SEQ_UTF16 as u64,
    layout::KIND_SLICED as u64,
    layout::KIND_THIN as u64,
    layout::STRING_FIRST as u64,
    layout::CX_STACK_LIMIT as u64,
    layout::FP_ARGC as u64,
    layout::FI_PUSH_BITS as u64,
    layout::PUSH_T0 as u64,
    layout::DIRECT_ENTRY as u64,
    layout::KIND_ITERATOR as u64,
    layout::ITERATOR_OBJECT as u64,
    layout::ITERATOR_NEXT as u64,
    layout::ITERATOR_GIVES as u64,
    layout::INLINE_ROOM as u64,
    // Optimized code: its poll, typed arrays and their `length`.
    layout::KIND_FIRST_VIEW as u64,
    layout::KIND_LAST_VIEW as u64,
    layout::VIEW_BUFFER as u64,
    layout::VIEW_DATA as u64,
    layout::VIEW_LENGTH as u64,
    layout::ELEMENTS_KIND_TYPED_FIXED as u64,
    layout::SLOT_OBJECT_CLASS as u64,
    layout::CLASS_SHARED_BUFFER as u64,
    layout::KIND_IC_HANDLER as u64,
    layout::IC_HANDLER_GETTER as u64,
    layout::ACCESSOR_PAIR_GETTER as u64,
    layout::FUNCTION_INFO as u64,
    layout::FI_FUNCTION_ID as u64,
    layout::FUNCTION_ID_BUILTIN as u64,
    layout::BUILTIN_TYPED_ARRAY_LENGTH as u64,
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Each option changes the hash, and the hash of one build is fixed.
    #[test]
    fn every_option_is_in_the_hash() {
        let o = CodegenOptions::current();
        assert_eq!(o.hash(), CodegenOptions::current().hash());
        assert_ne!(o.hash(), [0; 8]);
        let mut layout = LAYOUT.to_vec();
        *layout.last_mut().unwrap() ^= 1;
        let others = [
            CodegenOptions {
                threaded: !o.threaded,
                ..o
            },
            CodegenOptions {
                site_texts: !o.site_texts,
                ..o
            },
            CodegenOptions {
                ic_cell_max: o.ic_cell_max - 1,
                ..o
            },
            CodegenOptions {
                ic_sites_max: o.ic_sites_max + 1,
                ..o
            },
            CodegenOptions {
                own_sites: o.own_sites + 1,
                ..o
            },
            CodegenOptions {
                layout: layout.leak(),
                ..o
            },
        ];
        let mut hashes: Vec<[u8; 8]> = others.iter().map(CodegenOptions::hash).collect();
        hashes.push(o.hash());
        hashes.sort_unstable();
        hashes.dedup();
        assert_eq!(hashes.len(), others.len() + 1);
    }
}

//! The facts of the steps of T1 text and of the paths that take their place (`ep9_baseline`
//! `StepFacts`), from `ep9_vm::layout`. The tests of both crates take them from here too.

use ep9_baseline::StepFacts;
use ep9_vm::layout;

/// The facts of this build.
pub(crate) fn facts() -> StepFacts {
    StepFacts {
        table: (layout::RT_STEPS / 8) as u32,
        roots: layout::CX_ROOTS as u32,
        message: layout::CX_PENDING_MESSAGE as u32,
        chars: layout::ROOTS_CHARS,
        type_names: layout::ROOTS_TYPEOF,
        index_bit: layout::KEYED_INDEX_BIT,
        string_bit: layout::KEYED_STRING_BIT,
        cons_parts: layout::CONS_PARTS,
        string_data: layout::STRING_DATA,
        kind_validity: layout::KIND_VALIDITY_CELL,
        kind_shape: layout::KIND_SHAPE,
        for_in_bit: layout::FOR_IN_BIT,
        packed: layout::ELEMENTS_KIND_PACKED_ELEMENTS as u32,
        keys_data: layout::ELEMENTS_DATA,
        array_bit: layout::KEYED_ARRAY_BIT,
        hole_bit: layout::KEYED_HOLE_BIT,
        past_bit: layout::KEYED_OUT_OF_BOUNDS_BIT,
        kinds_shift: layout::KEYED_KINDS_SHIFT,
        extensible_bit: layout::SHAPE_EXTENSIBLE_BIT,
        prototype: layout::HEADER_PROTOTYPE,
        fuses: layout::ROOTS_FUSES,
        no_elements: layout::FUSE_NO_ELEMENTS,
        intact: layout::FUSE_INTACT,
        array_prototype: layout::ROOTS_ARRAY_PROTOTYPE,
        no_elements_initial: layout::FUSE_NO_ELEMENTS_INITIAL,
    }
}

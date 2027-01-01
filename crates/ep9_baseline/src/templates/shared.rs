//! The shared routines (T1-SHARE): the long, less hot parts of the inline paths, 1 time per
//! function and not 1 time per site.
//!
//! ```text
//!  site (in line)   the first tests and the most common hit
//!    | another case
//!  stub (cold)      [T1 = the IC word]  near_call ROUTINE  j<hit> DONE  (falls into the miss block)
//!                                          |      ^
//!  ROUTINE (after the return seam)         v      | near_ret: Eq = a hit, Ne = a miss
//!                   the tests and the work of the case; no table call, no slot of the frame
//! ```
//!
//! | Routine | In | A hit gives |
//! |---|---|---|
//! | [`Near::Load`] | T0 = the receiver, T3 = the key word, T1 = the value word | acc = the value |
//! | [`Near::LoadPoly`] | T0 = the object, T2 = its ShapeId, T1 = the value word, T3 = the constant of the name | acc |
//! | [`Near::LoadHandler`] | T0 = the object, T1 = the handler of its shape | acc |
//! | [`Near::Store`], [`Near::StorePoly`], [`Near::StoreHandler`] | the same, acc = the value | the store is done |
//! | [`Near::Arith`] | T0 and acc = the operands, T1 = the hints | acc = the number |
//! | [`Near::Divide`] | the same; with `by`: acc = the left operand, T0 = the int32 on the right | acc = the quotient |
//! | [`Near::Compare`] | T0 and acc = the operands, T1 = the hints | acc = the boolean |
//! | [`Near::Int32`] | acc = the operand (`pair`: T0 too), T1 = the hints | acc (and T0) = its ToInt32 |
//! | [`Near::InstanceOf`] | T0 = the left operand, acc = the function, T1 and T2 = the key and value words | acc = the boolean |
//! | [`Near::ArrayStore`] | T0 = an Array, T1 = the key, T3 = the key word, acc = the value | the store is done |
//! | [`Near::KeyLoad`] | T1 = the receiver, acc = the key (a symbol, or with `name` an atom), T3 = the value word | acc = the value |
//! | [`Near::SymbolStore`] | T0 = the receiver, T1 = the key, T3 = the value word, acc = the value | the store is done |
//! | [`Near::KeyAny`] | as [`Near::KeyLoad`], and the key is any value (`templates/typed.rs`) | acc = the value |
//! | [`Near::StoreAny`] | as [`Near::SymbolStore`], and the key is any value (`templates/typed.rs`) | the store is done |
//! | [`Near::ForInNext`] | T0 = the receiver, T1 = the index, T2 and T3 = the cache type and the keys, acc = the key word | acc = the key |
//! | [`Near::TypeOf`] | acc = the operand, T1 = the value word | acc = the string |
//! | [`Near::ForInPrepare`] | acc = the keys, T1 = the value word | acc stays, T0 = the cache type, T1 = the number of keys |
//! | [`Near::LiteralElement`] | T0 = the Array, T1 = the index, acc = the value, T3 = the value word | the store is done |
//! | [`Near::Truth`] | acc = a double, a BigInt or a symbol | its ToBoolean is true (a miss: false) |
//!
//! The second most common case of a site (a method of a prototype, a field out of line, the length
//! of an Array, a store of a value that is no int32, an operator on 2 doubles) has a cold block of
//! the site in the first `SharedFacts::own_sites` sites of its kind ([`Own`]), and the routine after
//! them: a small hot function pays no call for it, and a large one stays small.
//!
//! Rules:
//! - **A miss changes nothing.** The accumulator, the frame and the heap are as before, so the
//!   miss block of the site calls the T0 body, which does the whole instruction (rule I-2). The
//!   temps have no meaning after a routine, but at a named access of form T: there T1 is the handler cell
//!   of a kind that no routine knows (a getter, a setter, a holder in dictionary mode) and T2 the
//!   receiver, or T1 is 0. The site hands both to [`Near::Access`] (`templates/tail.rs`).
//! - **No feedback write** (H38 R11). A routine takes a path only when T0 records nothing on it:
//!   the hint bits of the pair are set already, or the T0 hit records nothing.
//! - **No table call, no poll, no frame.** A routine is a leaf: the return address is in the link
//!   register (aarch64; its caller value is in the native record) or in 1 native stack word
//!   (x86-64). On unix, DWARF CFI has the native frame pointer as its CFA base, so it holds inside
//!   a routine too; on Windows x64, the routines have an `UnwindRow::Leaf` gap so the leaf rule pops
//!   their return address before unwinding the enclosing frame. So a routine is no GC point, and it
//!   needs no site of its own.
//! - **1 read of the frame.** A routine reads no register and no argument of the frame: a site gives
//!   it each value in a machine register. Only the function word of the header is the same at every
//!   site and has no writer in the text, so the routine of a megamorphic site reads the name through it.
//!   The routines of the generator steps (`templates/generator.rs`) are leaves too, but they copy the
//!   registers and the parameters: that is the work of their instructions.
//! - **The text of a function depends on its bytecode only**, as before: a routine is there when a
//!   site can call it.
//!
//! **Named load.** The hits of `ep9_vm::ic::load_with`, test for test: 1 or 2 to 4 shapes, a field
//! in the object or out of line, a field of a prototype, a missing property (`undefined`, while the
//! validity cell of the chain is valid), the length of an Array or a string.
//!
//! **Named store.** The hits of `ep9_vm::ic::store_with`: an existing field, and the add of a field:
//!
//! ```text
//!  T1 = a handler cell of the kind ADD, else miss
//!  its validity cell            valid, or undefined (a site that defines, `ic::Handler::Add`)
//!  T3 = its target shape        a cell, else miss (weak)
//!  the value                    fits the representation of the last field of T3, else miss
//!  the object T0                its gc_state is above the threshold, else miss: the write of the
//!                               shape needs the barrier for every value (`ep9_heap::set_shape`)
//!  T2 = the field               in the object: the 1st write
//!                               out of line: the field store has room for it, and the barrier test
//!                               of that cell for a value that is a cell; then the 1st write
//!  the ShapeId of T0 = T3       the last write, 32 bits: the other half of the header has the
//!                               gc_state byte
//! ```
//!
//! The order of the 2 writes is the order of T0: the value, then the shape that names it. No GC
//! point comes between them.
//!
//! **Equality.** The arms of `templates/number.rs`, and 2 strings: the same cell is equal; 2 atoms
//! that are not the same cell are not (an atom is the only one of its text); 2 strings of another
//! length are not. The rest (the text compare) misses.
//!
//! **ToInt32.** The operands of a bit operator that are numbers but not int32: the site goes on with
//! its int32 path, which has no miss for the operators that use it (not `>>>`).
//!
//! **An Array at a site with many shapes.** The tail of `ep9_vm::keyed_ic::fast_set` for a
//! megamorphic key half: a present element, a value that fits the elements kind, no frozen Array.
//! In the record window T0 records the kind there, so the routine misses in it, as the inline
//! keyed load does.
//!
//! **The stub cache** (`ep9_vm::stub_cache`). A megamorphic named site, and each site with a private
//! name, asks for the entry of (operation, ShapeId, name): the primary entry, then the victim entry,
//! with no write (T0 moves a victim entry back). Then the handler of the entry runs as the handler of
//! a site with 1 shape. The name is in the entry, so the names of 2 evaluations of a class stay
//! apart. A private name records nothing only at a site that has the bits of the access already; else
//! it misses.
//!
//! ```text
//!  T2 = the ShapeId, T1 = the name        i = a hash of the 2
//!  entry i of the table in Cx             its name and its key (operation, ShapeId), else j
//!  entry j of the second table            j = another hash; the same 2 tests, else miss
//!  T1 = its handler                       as for a site with 1 shape
//! ```
//!
//! **instanceof.** The hit of `ep9_vm::instance_ic`: the handler of the function, then at most
//! [`WALK`] steps up the chain. T0 takes budget units after each full group of 8 steps; a longer
//! walk misses, so a routine takes none.

use ep9_bytecode::{Instruction, Opcode};
use ep9_masm::{CodeDesc, Label};

use super::{After, Cold, Emitter};
use crate::classes::Miss;
use crate::ops::{Base, Cc, F, FOp, R, STUB_LABEL_BIT, StubCase};
use crate::request::{Arch, CompileRequest, Control, DataReg, Refusal, TestControls, VmLayout};

/// A kind of site whose first `SharedFacts::own_sites` sites have a cold block of their own for the
/// second most common case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Own {
    /// `GetNamedPropertyStar`, the form of each method load: a field of a prototype, a field out of
    /// line, the length of an Array.
    Method,
    /// `GetNamedProperty`: a field out of line, the length of an Array.
    Load,
    /// A named store: a value that is no int32.
    Store,
    /// An arithmetic or relational operator: 2 doubles.
    Number,
}

/// The most steps of the chain walk of [`Near::InstanceOf`]: 1 group of `ep9_vm::instance_ic`.
const WALK: u32 = 8;

/// A shared routine (an entry of 1), the value of `Emitter::near`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Near {
    /// A whole named load.
    Load,
    /// A named load at a site with another key.
    LoadPoly,
    /// A named load with its handler.
    LoadHandler,
    /// A whole named store.
    Store,
    /// A named store at a site with another key; `define`: `DefineNamedOwnProperty`.
    StorePoly { define: bool },
    /// A named store with its handler.
    StoreHandler,
    /// 2 numbers that are not 2 int32.
    Arith(FOp),
    /// 2 operands of a compare that are not 2 int32; `Eq` is `==`, `strict` is `===`.
    Compare { cc: Cc, strict: bool },
    /// A whole division: T0 by the accumulator, or with `by` the accumulator by the int32 in T0.
    Divide { by: bool },
    /// The operand of a bit operator, or the 2 operands with `pair`, that are no int32.
    Int32 { pair: bool },
    /// `instanceof`.
    InstanceOf,
    /// A store to an Array at a megamorphic site.
    ArrayStore,
    /// A load with a key that is a symbol, or with `name` an atom.
    KeyLoad { name: bool },
    /// A store with a private name, or with `define` the add of one.
    SymbolStore { define: bool },
    /// A whole global load.
    Global,
    /// A whole load of a present element of an Array.
    Element,
    /// ToBoolean of the accumulator, a double, a BigInt or a symbol: a hit is true, a miss is false.
    Truth,
    /// A keyed load that is no element of an Array (`templates/typed.rs`).
    KeyAny,
    /// A keyed store that is no element of an Array (`templates/typed.rs`).
    StoreAny,
    /// The next key of a `for-in` (`templates/for_in.rs`).
    ForInNext,
    /// `typeof` (`templates/for_in.rs`).
    TypeOf,
    /// A computed element of an array literal (`templates/make.rs`).
    LiteralElement,
    /// The cache type and the number of the keys of a `for-in` (`templates/for_in.rs`).
    ForInPrepare,
    /// Form T: the call of a site with `count` arguments (`None`: any count, with the limit in the operand
    /// register), with a receiver in the accumulator or with none. It is no leaf: it goes on in the callee.
    Call { count: Option<u8>, receiver: bool },
    /// Form T: the named access of a site that is no field: the call of the getter (or with `set` of the
    /// setter) of the case T1 of the receiver T2, or for T1 = 0 whatever entry `access_site` does. T0 is the
    /// place of the frame. It is no leaf either.
    Access { set: bool },
    /// Form T: the `Construct` of a site (`templates/construct.rs`): what entry `construct_site` does. It is no
    /// leaf either.
    Construct,
}

/// The argument counts below this one have a routine of their own ([`Near::Call`]).
pub(super) const CALL_COUNTS: u32 = 4;

/// The texts of `Near::Call`, `Near::Access` and `Near::Construct` in the shared slab. They have no address and
/// no relocation (`ep9_vm` `layout::{site_text, access_text, construct_text}`). An empty one: the routine goes to the entry of its kind.
#[derive(Clone, Copy, Debug, Default)]
pub struct SiteTexts {
    /// By the argument count and the receiver (0: none); the last ones are for any count.
    pub calls: [[&'static [u8]; 2]; CALL_COUNTS as usize + 1],
    /// A getter, a setter.
    pub accesses: [&'static [u8]; 2],
    /// A construct.
    pub construct: &'static [u8],
}

/// The routines that the body of a routine goes on to, by the routine; in an order in which each one
/// is before the routines that it needs.
const TAILS: &[(Near, &[Near])] = &[
    (Near::Element, &[Near::KeyAny]),
    (
        Near::KeyAny,
        &[Near::KeyLoad { name: false }, Near::KeyLoad { name: true }],
    ),
    (Near::StoreAny, &[Near::SymbolStore { define: false }]),
];

/// Number of entry points in a [`SharedRoutines`] slab: the shared `Near` routines, then the stubs of the
/// steps (`step_label`).
pub const SHARED_ROUTINE_COUNT: usize = NEAR_ROUTINES + 256;

/// Number of shared `Near` routine entry points.
const NEAR_ROUTINES: usize = 49;

/// The entry of the slab with the stub of the step ([`crate::StepFacts::table`]) of an instruction with
/// the first byte `byte`: a T1 site calls it with the accumulator and the offset of the instruction.
pub(super) fn step_label(byte: u8) -> Label {
    Label(STUB_LABEL_BIT | (NEAR_ROUTINES as u32 + u32::from(byte)))
}

/// Every shared [`Near`] entry point in stub-id order (`0..NEAR_ROUTINES`).
const ALL_SHARED_NEAR: [Near; NEAR_ROUTINES] = [
    Near::Load,
    Near::LoadPoly,
    Near::LoadHandler,
    Near::Store,
    Near::StorePoly { define: true },
    Near::StorePoly { define: false },
    Near::StoreHandler,
    Near::SymbolStore { define: false },
    Near::SymbolStore { define: true },
    Near::Arith(FOp::Add),
    Near::Arith(FOp::Sub),
    Near::Arith(FOp::Mul),
    Near::Arith(FOp::Div),
    Near::Divide { by: false },
    Near::Divide { by: true },
    Near::Compare {
        cc: Cc::Eq,
        strict: true,
    },
    Near::Compare {
        cc: Cc::Eq,
        strict: false,
    },
    Near::Compare {
        cc: Cc::Lt,
        strict: false,
    },
    Near::Compare {
        cc: Cc::Le,
        strict: false,
    },
    Near::Compare {
        cc: Cc::Gt,
        strict: false,
    },
    Near::Compare {
        cc: Cc::Ge,
        strict: false,
    },
    Near::Int32 { pair: false },
    Near::Int32 { pair: true },
    Near::InstanceOf,
    Near::ArrayStore,
    Near::KeyLoad { name: false },
    Near::KeyLoad { name: true },
    Near::Global,
    Near::Element,
    Near::Truth,
    Near::KeyAny,
    Near::StoreAny,
    Near::ForInNext,
    Near::TypeOf,
    Near::LiteralElement,
    Near::ForInPrepare,
    Near::call(0),
    Near::call(1),
    Near::call(2),
    Near::call(3),
    Near::call(4),
    Near::call(5),
    Near::call(6),
    Near::call(7),
    Near::call(8),
    Near::call(9),
    Near::Access { set: false },
    Near::Access { set: true },
    Near::Construct,
];

impl Near {
    /// The calls in the order of [`SiteTexts::calls`].
    const fn call(i: u32) -> Near {
        Near::Call {
            count: if i / 2 < CALL_COUNTS {
                Some((i / 2) as u8)
            } else {
                None
            },
            receiver: i % 2 == 1,
        }
    }

    /// Stub id for this routine in [`SharedRoutines`], or `None` if not in the shared slab.
    pub(super) const fn stub_id(self) -> Option<u32> {
        Some(match self {
            Near::Load => 0,
            Near::LoadPoly => 1,
            Near::LoadHandler => 2,
            Near::Store => 3,
            Near::StorePoly { define: true } => 4,
            Near::StorePoly { define: false } => 5,
            Near::StoreHandler => 6,
            Near::SymbolStore { define: false } => 7,
            Near::SymbolStore { define: true } => 8,
            Near::Arith(FOp::Add) => 9,
            Near::Arith(FOp::Sub) => 10,
            Near::Arith(FOp::Mul) => 11,
            Near::Arith(FOp::Div) => 12,
            Near::Divide { by: false } => 13,
            Near::Divide { by: true } => 14,
            Near::Compare {
                cc: Cc::Eq,
                strict: true,
            } => 15,
            Near::Compare {
                cc: Cc::Eq,
                strict: false,
            } => 16,
            Near::Compare {
                cc: Cc::Lt,
                strict: false,
            } => 17,
            Near::Compare {
                cc: Cc::Le,
                strict: false,
            } => 18,
            Near::Compare {
                cc: Cc::Gt,
                strict: false,
            } => 19,
            Near::Compare {
                cc: Cc::Ge,
                strict: false,
            } => 20,
            Near::Int32 { pair: false } => 21,
            Near::Int32 { pair: true } => 22,
            Near::InstanceOf => 23,
            Near::ArrayStore => 24,
            Near::KeyLoad { name: false } => 25,
            Near::KeyLoad { name: true } => 26,
            Near::Global => 27,
            Near::Element => 28,
            Near::Truth => 29,
            Near::KeyAny => 30,
            Near::StoreAny => 31,
            Near::ForInNext => 32,
            Near::TypeOf => 33,
            Near::LiteralElement => 34,
            Near::ForInPrepare => 35,
            Near::Call { count, receiver } => {
                let count = match count {
                    Some(n) => n as u32,
                    None => CALL_COUNTS,
                };
                36 + 2 * count + receiver as u32
            }
            Near::Access { set } => 46 + set as u32,
            Near::Construct => 48,
            Near::Compare { .. } => return None,
        })
    }
}

const _: () = {
    let mut i = 0;
    while i < NEAR_ROUTINES {
        assert!(
            matches!(ALL_SHARED_NEAR[i].stub_id(), Some(id) if id as usize == i),
            "ALL_SHARED_NEAR order must match Near::stub_id"
        );
        i += 1;
    }
};

/// One standalone code object holding every shared routine for `(arch, control, layout)`, called
/// from JIT functions translated with [`crate::translate_shared`] via `RelocKind::Stub`.
#[derive(Clone, Debug)]
pub struct SharedRoutines {
    /// The routine text and its internal `RelocKind::Local` relocations (no external relocations).
    pub desc: CodeDesc,
    /// Byte offset inside `desc.text` of each stub id `0..SHARED_ROUTINE_COUNT`.
    pub entries: [u32; SHARED_ROUTINE_COUNT],
}

/// Emits one shared copy of all `Near` routines for `(arch, control, layout)`.
///
/// The emitted routines are pure leaves (no table call, no feedback write, no frame allocation,
/// only `RelocKind::Local` relocations) and depend on no per-function property. The calls of a site
/// (`texts`) go on in the callee; up to that jump they are leaves too. After them come the stubs of the
/// steps, 1 for each opcode: a jump that leaves the return address of the site, so a stub is a leaf too.
pub fn shared_routines(
    arch: Arch,
    control: Control,
    layout: VmLayout,
    texts: &SiteTexts,
) -> Result<SharedRoutines, Refusal> {
    some_routines(arch, control, layout, texts, &[true; SHARED_ROUTINE_COUNT])
}

/// [`SharedRoutines::entries`] of a routine that nobody asked for.
pub(crate) const NO_ENTRY: u32 = u32::MAX;

/// [`shared_routines`], with the entries `wanted` only, and the routines that those go on to.
pub(crate) fn some_routines(
    arch: Arch,
    control: Control,
    layout: VmLayout,
    texts: &SiteTexts,
    wanted: &[bool; SHARED_ROUTINE_COUNT],
) -> Result<SharedRoutines, Refusal> {
    let req = CompileRequest {
        bytecode: &[],
        handlers: &[],
        constants: &[],
        register_count: 0,
        parameter_count: 0,
        flags: 0,
        has_vector: true,
        debug: false,
        arch,
        control,
        data: DataReg::Vector,
        count: false,
        layout,
        tests: TestControls::default(),
    };
    let mut em = Emitter::new(&req);
    em.site_texts = *texts;
    let mut labels = [None; NEAR_ROUTINES];
    for ((l, n), _) in (labels.iter_mut().zip(ALL_SHARED_NEAR).zip(wanted)).filter(|(_, w)| **w) {
        *l = Some(em.near(n));
    }
    em.routines(&[])?;
    let mut entries = [NO_ENTRY; SHARED_ROUTINE_COUNT];
    for (dst, l) in entries.iter_mut().zip(labels) {
        if let Some(l) = l {
            *dst = em.ops.asm().bound(l).ok_or(Refusal::Emit)?;
        }
    }
    let word = layout.rt_word(layout.steps.table);
    // A byte that is no opcode has the stub before it: no text calls that one.
    let mut at = 0;
    let steps = entries[NEAR_ROUTINES..].iter_mut();
    for (byte, (dst, _)) in (0..=u8::MAX)
        .zip(steps.zip(&wanted[NEAR_ROUTINES..]))
        .filter(|(_, (_, w))| **w)
    {
        if byte == 0 || Opcode::from_u8(byte).is_some() {
            at = em.ops.asm().offset();
            em.ops.step_stub(word, byte)?;
        }
        *dst = at;
    }
    let desc = em.ops.into_asm().finish().map_err(|_| Refusal::Emit)?;
    Ok(SharedRoutines { desc, entries })
}

/// The entries of the routine of the named loads or of the named stores ([`Near`]), each one only
/// when a site calls it, with the stub cache entries that it asks.
struct Cases {
    /// A whole access.
    site: Option<Label>,
    /// The stores with a private name.
    symbol: [Option<(Label, StubCase)>; 2],
    /// A site with another key. The last one falls into the code of the handler.
    poly: [Option<(Label, StubCase)>; 2],
    /// An access with its handler.
    handler: Option<Label>,
}

impl Cases {
    fn is_empty(&self) -> bool {
        self.site.is_none()
            && self.handler.is_none()
            && self.symbol.iter().chain(&self.poly).all(Option::is_none)
    }
}

impl Emitter<'_, '_> {
    /// True for the first `SharedFacts::own_sites` sites of the kind `own`; 1 call per site.
    pub(super) fn own_site(&mut self, own: Own) -> bool {
        let n = &mut self.own_sites[own as usize];
        *n += 1;
        *n <= self.req.layout.shared.own_sites
    }

    /// The label of the routine `n`, which [`Emitter::routines`] then writes (or a tagged
    /// external `RelocKind::Stub` label when `self.shared_stubs` is enabled).
    pub(super) fn near(&mut self, n: Near) -> Label {
        if self.shared_stubs
            && let Some(id) = n.stub_id()
        {
            return Label(STUB_LABEL_BIT | id);
        }
        if let Some((_, l)) = self.near.iter().find(|(m, _)| *m == n) {
            return *l;
        }
        let l = self.new_label();
        self.near.push((n, l));
        l
    }

    /// A cold stub that calls `to` for the instruction at `off`, with the frame slot `slot` in T1
    /// and an IC word in its register: a hit goes on at `done`, a miss at `miss`. With no `miss` the
    /// caller pushes the miss block next ([`Emitter::miss_at`]).
    pub(super) fn near_stub(
        &mut self,
        off: u32,
        slot: Option<i64>,
        word: Option<(R, u32)>,
        to: Near,
        done: Label,
        miss: Option<Label>,
    ) -> Label {
        let label = self.new_label();
        self.cold.push(Cold::Near {
            label,
            off,
            slot,
            word,
            to,
            done,
            miss,
            again: None,
        });
        label
    }

    /// The block of [`Cold::Near`].
    pub(super) fn near_block(
        &mut self,
        slot: Option<i64>,
        word: Option<(R, u32)>,
        to: Near,
        done: Label,
        miss: Option<Label>,
    ) -> Result<(), Refusal> {
        if let Some((r, w)) = word {
            self.ops.ld_ic(r, w)?;
        }
        let end = self.new_label();
        // A site that has seen nothing that the routine answers (a typed array, an object with index keys)
        // makes no call.
        let seen = self.answers(to);
        if seen != 0 {
            self.ops.tst32_imm(R::T3, seen)?;
            self.ops.jcc(Cc::Eq, miss.unwrap_or(end))?;
        }
        if let Some(s) = slot {
            self.ops.ld_slot(R::T1, s)?;
        }
        let to = self.near(to);
        self.ops.near_call(to)?;
        self.ops.jcc(Cc::Eq, done)?;
        if let Some(miss) = miss {
            self.ops.jmp(miss)?;
        }
        Ok(self.ops.bind(end)?)
    }

    /// The bits in the value half of a keyed site without which [`Near::KeyAny`] or [`Near::StoreAny`] has no hit;
    /// 0 for another routine.
    fn answers(&self, to: Near) -> i32 {
        let (s, k) = (self.req.layout.steps, self.req.layout.shared.stub);
        match to {
            Near::KeyAny => 1 << k.symbol_bit | 1 << k.name_bit | 1 << s.string_bit,
            Near::StoreAny => 1 << k.symbol_bit | 1 << s.hole_bit | 1 << s.past_bit,
            _ => 0,
        }
    }

    /// The block of [`Cold::NearCases`]: `poly` comes here with the ShapeId of the object in T2,
    /// `other` with its handler in T1.
    pub(super) fn near_cases_block(
        &mut self,
        [poly, other]: [Label; 2],
        [value, name]: [u32; 2],
        [to_poly, to_other]: [Near; 2],
        done: Label,
        miss: Label,
    ) -> Result<(), Refusal> {
        self.ops.bind(poly)?;
        self.ops.ld_ic(R::T1, value)?;
        self.ops.mov_imm(R::T3, u64::from(name))?;
        let l = self.near(to_poly);
        self.ops.near_call(l)?;
        self.ops.jcc(Cc::Eq, done)?;
        self.ops.jmp(miss)?;
        self.ops.bind(other)?;
        let l = self.near(to_other);
        self.ops.near_call(l)?;
        Ok(self.ops.jcc(Cc::Eq, done)?)
    }

    /// The routines that the body of this function has called, and those that its cold blocks
    /// `cold`, which come next, will call.
    pub(super) fn routines(&mut self, cold: &[Cold]) -> Result<(), Refusal> {
        for c in cold {
            let to: &[Near] = match c {
                Cold::Near { to, .. } => std::slice::from_ref(to),
                Cold::NearCases { to, .. } => to,
                Cold::Truth { .. } => &[Near::Truth],
                Cold::Access { after, .. } => match after {
                    After::Load(_) => &[Near::Access { set: false }],
                    After::Store(_) => &[Near::Access { set: true }],
                },
                _ => &[],
            };
            for &n in to {
                self.near(n);
            }
        }
        // The routines that another one goes on to.
        for (n, tails) in TAILS {
            if self.near.iter().any(|&(m, _)| m == *n) {
                for &t in *tails {
                    self.near(t);
                }
            }
        }
        // The list stays: the cold blocks take their labels from it.
        let near = self.near.clone();
        if near.is_empty() {
            return Ok(());
        }
        // No call, so no site needs a row of its own (as the shared tail, offset 0).
        self.site(0)?;
        let at = |n: Near| near.iter().find(|(m, _)| *m == n).map(|&(_, l)| l);
        let stub = self.req.layout.shared.stub;
        let load = Cases {
            site: at(Near::Load),
            symbol: [None; 2],
            poly: [
                at(Near::LoadPoly).map(|l| (l, stub.load_case(stub.load))),
                None,
            ],
            handler: at(Near::LoadHandler),
        };
        self.cases_routine(load, Self::load_body)?;
        let (set, define) = (stub.store, stub.define);
        let store = Cases {
            site: at(Near::Store),
            symbol: [(false, stub.symbol_store), (true, stub.symbol_define)].map(|(define, op)| {
                at(Near::SymbolStore { define }).map(|l| (l, stub.store_case(op)))
            }),
            poly: [(true, define), (false, set)].map(|(define, op)| {
                at(Near::StorePoly { define }).map(|l| (l, stub.store_case(op)))
            }),
            handler: at(Near::StoreHandler),
        };
        self.cases_routine(store, Self::store_body)?;
        for (n, l) in near {
            match n {
                Near::Arith(op) => self.routine(l, |e, done, miss| e.arith_body(op, done, miss))?,
                Near::Divide { by } => {
                    self.routine(l, |e, done, miss| e.divide_body(by, done, miss))?
                }
                Near::Compare { cc, strict } => {
                    self.routine(l, |e, done, miss| e.compare_body(cc, strict, done, miss))?
                }
                Near::Int32 { pair } => {
                    self.routine(l, |e, done, miss| e.int32_body(pair, done, miss))?
                }
                Near::ArrayStore => self.routine(l, Self::array_store_body)?,
                Near::InstanceOf => self.routine(l, Self::instance_of_body)?,
                Near::KeyLoad { name: false } => self.routine(l, Self::symbol_load_body)?,
                Near::KeyLoad { name: true } => self.routine(l, Self::name_load_body)?,
                // T1 = the key half of the site, T3 = its value half. The hit falls into the return.
                Near::Global => self.routine(l, |e, _, miss| e.global_value(None, miss))?,
                Near::Element => self.routine(l, Self::element_body)?,
                Near::Truth => self.routine(l, Self::truth_body)?,
                Near::KeyAny => self.routine(l, Self::key_any_body)?,
                Near::StoreAny => self.routine(l, Self::store_any_body)?,
                Near::ForInNext => self.routine(l, Self::for_in_next_body)?,
                Near::TypeOf => self.routine(l, Self::type_of_body)?,
                Near::LiteralElement => self.routine(l, Self::literal_element_body)?,
                Near::ForInPrepare => self.routine(l, Self::for_in_prepare_body)?,
                Near::Call { count, receiver } => self.call_routine(l, count, receiver)?,
                Near::Access { set } => {
                    let text = self.site_texts.accesses[usize::from(set)];
                    if self.site_routine(l, text)? {
                        let layout = self.req.layout;
                        let entry = layout.rt_word(layout.rt.access_site);
                        self.ops.tail_site(entry, None)?;
                    }
                }
                Near::Construct => {
                    if self.site_routine(l, self.site_texts.construct)? {
                        let layout = self.req.layout;
                        let entry = layout.rt_word(layout.rt.construct_site);
                        self.ops.tail_site(entry, None)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The start of the routine at `l` with the text `text`. True if that is empty: the way to an entry
    /// comes next.
    fn site_routine(&mut self, l: Label, text: &[u8]) -> Result<bool, Refusal> {
        self.ops.bind(l)?;
        if text.is_empty() {
            self.ops.near_pad()?;
        } else {
            self.ops.asm().put(text);
        }
        Ok(text.is_empty())
    }

    /// The routine at `l` of [`Near::Call`]: its text, or the way to entry `call_site`.
    fn call_routine(&mut self, l: Label, count: Option<u8>, receiver: bool) -> Result<(), Refusal> {
        let i = count.map_or(CALL_COUNTS as usize, usize::from);
        if !self.site_routine(l, self.site_texts.calls[i][usize::from(receiver)])? {
            return Ok(());
        }
        let layout = self.req.layout;
        if !receiver {
            self.ops.mov_imm(R::Acc, layout.values.undefined)?;
        }
        let limit = count.map(|n| self.limit(n.into()));
        Ok(self
            .ops
            .tail_site(layout.rt_word(layout.rt.call_site), limit)?)
    }

    /// The routine at `l`: its pad, `body` with the labels of a hit and a miss, the 2 returns.
    fn routine(
        &mut self,
        l: Label,
        body: impl FnOnce(&mut Self, Label, Label) -> Result<(), Refusal>,
    ) -> Result<(), Refusal> {
        let (done, miss) = (self.new_label(), self.new_label());
        self.ops.bind(l)?;
        self.ops.near_pad()?;
        body(self, done, miss)?;
        self.returns(done, miss)
    }

    /// The 2 returns of a routine.
    pub(super) fn returns(&mut self, done: Label, miss: Label) -> Result<(), Refusal> {
        self.ops.bind(done)?;
        self.ops.near_ret(true)?;
        self.ops.bind(miss)?;
        Ok(self.ops.near_ret(false)?)
    }

    /// A routine of a named access or of a private name with its entries ([`Cases`]); then `body`
    /// with the object in T0 and its handler in T1. No code when no site calls it.
    fn cases_routine(
        &mut self,
        c: Cases,
        body: fn(&mut Self, Label, Label) -> Result<(), Refusal>,
    ) -> Result<(), Refusal> {
        if c.is_empty() {
            return Ok(());
        }
        let (v, ic) = (self.req.layout.values, self.req.layout.ic);
        let (done, miss, found) = (self.new_label(), self.new_label(), self.new_label());
        let mut second = Vec::new();
        if let Some(l) = c.site {
            self.ops.bind(l)?;
            self.ops.near_pad()?;
            self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
            self.ops
                .ld(R::T2, Base::R(R::T0), i64::from(ic.shape_id_off))?;
            self.ops.cmp32(R::T3, R::T2)?;
            self.ops.jcc(Cc::Eq, found)?;
            // The routine does not know the name, so a megamorphic site misses.
            self.poly_cell(miss, miss)?;
            self.ops.jmp(found)?;
        }
        for (l, s) in c.symbol.into_iter().flatten() {
            self.ops.bind(l)?;
            self.ops.near_pad()?;
            self.symbol_site(R::T0, miss)?;
            second.push((self.stub_handler(s)?, s));
            self.ops.jmp(found)?;
        }
        let mut falls = false;
        for (l, s) in c.poly.into_iter().flatten() {
            if falls {
                self.ops.jmp(found)?;
            }
            let mega = self.new_label();
            self.ops.bind(mega)?;
            self.mega_name(miss)?;
            second.push((self.stub_handler(s)?, s));
            self.ops.jmp(found)?;
            self.ops.bind(l)?;
            self.ops.near_pad()?;
            self.poly_cell(mega, miss)?;
            falls = true;
        }
        if let Some(l) = c.handler {
            self.ops.bind(l)?;
            self.ops.near_pad()?;
        }
        self.ops.bind(found)?;
        body(self, done, miss)?;
        self.second_entries(&second, found, miss)?;
        self.ops.bind(done)?;
        self.ops.near_ret(true)?;
        self.ops.bind(miss)?;
        if self.threaded() {
            self.ops.mov_imm(R::T1, 0)?;
        }
        Ok(self.ops.near_ret(false)?)
    }

    /// The way out of a routine of the named accesses (form T) with the handler cell T1 of an accessor of the
    /// receiver T0: the site gets both, T1 and T2 = the receiver. In form N an accessor is a plain miss.
    fn accessor_case(&mut self) -> Result<(), Refusal> {
        self.ops.mov(R::T2, R::T0)?;
        Ok(self.ops.near_ret(false)?)
    }

    /// The code of a routine whose first stub cache entry was another case (the labels of `cases`):
    /// T1 = the handler of the second entry, then `found`.
    fn second_entries(
        &mut self,
        cases: &[(Label, StubCase)],
        found: Label,
        miss: Label,
    ) -> Result<(), Refusal> {
        let Some(&(_, any)) = cases.first() else {
            return Ok(());
        };
        let probe = self.new_label();
        for (i, &(l, s)) in cases.iter().enumerate() {
            self.ops.bind(l)?;
            self.ops.mov_imm(R::T3, u64::from(s.op))?;
            if i + 1 != cases.len() {
                self.ops.jmp(probe)?;
            }
        }
        self.ops.bind(probe)?;
        self.ops.stub_victim(R::T3, R::T2, R::T1, any, miss)?;
        self.ops.mov(R::T1, R::T3)?;
        Ok(self.ops.jmp(found)?)
    }

    /// T1 = the handler of the ShapeId T2 in the POLY_IC cell T1, the value half of a site with 2 to
    /// 4 shapes only. Another value goes to `no_cell`.
    fn poly_cell(&mut self, no_cell: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        self.ops.is_cell(R::T1, l.values.not_cell_mask, no_cell)?;
        self.ops
            .is_kind(R::T1, l.heap.kind_off, l.shared.kind_poly, miss)?;
        Ok(self.ops.poly_case(R::T1, R::T2, l.ic.poly, miss)?)
    }

    /// T1 = the name of a megamorphic site with the value half T1: the constant T3 of the function.
    fn mega_name(&mut self, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        self.ops.cmp32_imm(R::T1, l.shared.stub.mega)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops
            .ld(R::T1, Base::Fp, i64::from(l.fp_function_info))?;
        self.ops.untag_native(R::T1.into(), l.native_word_offset)?;
        self.ops
            .ld(R::T1, Base::R(R::T1), i64::from(l.heap.fi_consts))?;
        Ok(self.ops.ld_elem(R::T1, R::T1, R::T3, 0)?)
    }

    /// T1 = the handler of the stub cache entry of the ShapeId T2 and the name T1. Gives the label
    /// where the text goes with both of them when the entry has another case
    /// (`Emitter::second_entries`).
    fn stub_handler(&mut self, s: StubCase) -> Result<Label, Refusal> {
        let second = self.new_label();
        self.ops.stub_case(R::T3, R::T2, R::T1, s, second)?;
        self.ops.mov(R::T1, R::T3)?;
        Ok(second)
    }

    /// The tests of a site with a symbol or an atom key, and T2 = the ShapeId of `object`. T0 hits with
    /// no record only when the value half of the site (T3) has the bits of the access
    /// (`ep9_vm::ic::private::recorded`): that key, and an object that is no Array. The site has
    /// tested the first bit ([`Emitter::near_block`]); a define with the private flags has only symbol
    /// keys, so it has that bit with the other one.
    fn symbol_site(&mut self, object: R, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, s) = (l.values, l.heap, l.shared.stub);
        let go = self.new_label();
        self.ops.jz_bit(R::T3, s.object_bit, miss)?;
        self.ops.is_cell(object, v.not_cell_mask, miss)?;
        self.ops.is_kind(object, h.kind_off, h.kind_array, go)?;
        self.ops.jmp(miss)?;
        self.ops.bind(go)?;
        Ok(self
            .ops
            .ld(R::T2, Base::R(object), i64::from(l.ic.shape_id_off))?)
    }

    /// [`Emitter::key_load_body`] for the entries of the symbols.
    fn symbol_load_body(&mut self, _: Label, miss: Label) -> Result<(), Refusal> {
        self.key_load_body(self.req.layout.shared.stub.symbol_load, None, miss)
    }

    /// [`Emitter::key_load_body`] for the entries of the atoms (`ep9_vm::ic::private::own_name_hit`,
    /// `chain_name_hit`).
    fn name_load_body(&mut self, done: Label, miss: Label) -> Result<(), Refusal> {
        self.key_load_body(self.req.layout.shared.stub.name_load, Some(done), miss)
    }

    /// acc = the field of the object T1 with the key acc, at a site with the value half T3
    /// (`ep9_vm::ic::private::load_hit`), for the entries of the operation `op`. The entry has the key
    /// in it, so the key needs no test of its own: another key (a double, an index, a string that is
    /// no atom, a symbol for the atoms) has none. A field with the hole (a lazy property) misses.
    ///
    /// With `chain` (where a missing name goes with undefined in acc) an entry can have the handler cell
    /// of a prototype or of a missing name too, as at a named site ([`Emitter::load_body`]). The cell has
    /// the field of its holder, so the text goes back to the load of a field with the holder as the
    /// object. An entry never has a string as its receiver.
    fn key_load_body(&mut self, op: u32, chain: Option<Label>, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, ic, s) = (l.values, l.ic, l.shared.stub);
        let bias = self.req.tests.ic_bias;
        let case = s.load_case(op);
        let [second, found, out_of_line, load] = [0; 4].map(|_| self.new_label());
        self.symbol_site(R::T1, miss)?;
        self.ops.stub_case(R::T3, R::T2, R::Acc, case, second)?;
        self.ops.bind(found)?;
        self.ops.smi_off(
            R::T2,
            R::T3,
            ic.field.in_object,
            ic.field,
            v.int32_tag,
            out_of_line,
        )?;
        self.ops.bind(load)?;
        self.ops.ld_off(R::T1, R::T1, R::T2, ic.field, bias)?;
        self.ops.cmp_imm(R::T1, v.hole)?;
        self.ops.jcc(Cc::Eq, miss)?;
        self.ops.mov(R::Acc, R::T1)?;
        self.ops.near_ret(true)?;
        self.ops.bind(out_of_line)?;
        let cases = chain
            .zip(ic.proto)
            .map(|(done, p)| (done, p, self.new_label()));
        self.ops.smi_off(
            R::T2,
            R::T3,
            ic.field.out_of_line,
            ic.field,
            v.int32_tag,
            cases.map_or(miss, |c| c.2),
        )?;
        self.ops
            .ld(R::T1, Base::R(R::T1), i64::from(ic.object_slots))?;
        self.ops.is_cell(R::T1, v.not_cell_mask, miss)?;
        self.ops.jmp(load)?;
        if let Some((done, p, cell)) = cases {
            let at = |off: u32| i64::from(off);
            let holder = self.new_label();
            self.ops.bind(cell)?;
            self.ops.is_cell(R::T3, v.not_cell_mask, miss)?;
            self.ops.ld(R::T2, Base::R(R::T3), at(p.cell))?;
            self.ops.is_cell(R::T2, v.not_cell_mask, miss)?;
            self.ops.ld(R::T2, Base::R(R::T2), at(p.state))?;
            self.ops.cmp32_imm(R::T2, p.valid as u32)?;
            self.ops.jcc(Cc::Ne, miss)?;
            self.ops.ld(R::T2, Base::R(R::T3), at(p.kind))?;
            self.ops.cmp32_imm(R::T2, p.proto_load)?;
            self.ops.jcc(Cc::Eq, holder)?;
            self.ops.cmp32_imm(R::T2, l.shared.missing)?;
            self.ops.jcc(Cc::Ne, miss)?;
            self.ops.mov_imm(R::Acc, v.undefined)?;
            self.ops.jmp(done)?;
            self.ops.bind(holder)?;
            self.ops.ld(R::T1, Base::R(R::T3), at(p.holder))?;
            self.ops.is_cell(R::T1, v.not_cell_mask, miss)?;
            self.ops.ld(R::T3, Base::R(R::T3), at(p.location))?;
            self.ops.jmp(found)?;
        }
        self.ops.bind(second)?;
        self.ops.mov_imm(R::T3, u64::from(case.op))?;
        self.ops.stub_victim(R::T3, R::T2, R::Acc, case, miss)?;
        Ok(self.ops.jmp(found)?)
    }

    /// acc = what the handler T1 gives for the object T0.
    fn load_body(&mut self, done: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, ic, h, n) = (l.values, l.ic, l.heap, l.length);
        let bias = self.req.tests.ic_bias;
        let at = |off: u32| i64::from(off);
        let (field, other, out_of_line) = (self.new_label(), self.new_label(), self.new_label());
        self.ops.bind(field)?;
        self.ops.smi_off(
            R::T2,
            R::T1,
            ic.field.in_object,
            ic.field,
            v.int32_tag,
            other,
        )?;
        self.ops.ld_off(R::Acc, R::T0, R::T2, ic.field, bias)?;
        self.ops.near_ret(true)?;
        self.ops.bind(other)?;
        if let Some(p) = ic.proto {
            // The kind and the state are int32 Values, as each word compared here.
            debug_assert_eq!(p.valid >> 32, v.int32_tag >> 32);
            self.ops.is_cell(R::T1, v.not_cell_mask, out_of_line)?;
            let (string, go, holder) = (self.new_label(), self.new_label(), self.new_label());
            // The 2 kinds with a hit here are the first ones (`SharedFacts::missing`). A getter is
            // the common other kind.
            let known = self.new_label();
            self.ops.ld(R::T3, Base::R(R::T1), at(p.kind))?;
            self.ops.cmp32_imm(R::T3, l.shared.missing)?;
            if self.threaded() {
                self.ops.jcc(Cc::Le, known)?;
                // A field of a prototype in dictionary mode is a plain miss: `Near::Access` would only
                // pass it on.
                self.ops.cmp32_imm(R::T3, l.shared.dictionary_holder)?;
                self.ops.jcc(Cc::Eq, miss)?;
                self.accessor_case()?;
            } else {
                self.ops.jcc(Cc::Gt, miss)?;
            }
            self.ops.bind(known)?;
            self.ops.ld(R::T2, Base::R(R::T0), at(ic.shape_id_off))?;
            self.ops.jz32(R::T2, string)?;
            self.ops.bind(go)?;
            self.ops.ld(R::T2, Base::R(R::T1), at(p.cell))?;
            self.ops.is_cell(R::T2, v.not_cell_mask, miss)?;
            self.ops.ld(R::T2, Base::R(R::T2), at(p.state))?;
            self.ops.cmp32_imm(R::T2, p.valid as u32)?;
            self.ops.jcc(Cc::Ne, miss)?;
            self.ops.cmp32_imm(R::T3, p.proto_load)?;
            self.ops.jcc(Cc::Eq, holder)?;
            self.ops.mov_imm(R::Acc, v.undefined)?;
            self.ops.jmp(done)?;
            self.ops.bind(holder)?;
            self.ops.ld(R::T0, Base::R(R::T1), at(p.holder))?;
            self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
            self.ops.ld(R::T1, Base::R(R::T1), at(p.location))?;
            self.ops.jmp(field)?;
            self.ops.bind(string)?;
            self.ops.is_string(R::T0, h.kind_off, n.kind_last, miss)?;
            self.ops.jmp(go)?;
        }
        self.ops.bind(out_of_line)?;
        let (length, array) = (self.new_label(), self.new_label());
        self.ops.smi_off(
            R::T2,
            R::T1,
            ic.field.out_of_line,
            ic.field,
            v.int32_tag,
            length,
        )?;
        self.ops.ld(R::T0, Base::R(R::T0), at(ic.object_slots))?;
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.ld_off(R::Acc, R::T0, R::T2, ic.field, bias)?;
        self.ops.near_ret(true)?;
        // The 2 length handlers have offset 0, so the whole payload is the kind.
        self.ops.bind(length)?;
        self.ops.is_int32(R::T1, v.int32_tag, miss)?;
        self.ops.cmp32_imm(R::T1, n.string)?;
        self.ops.jcc(Cc::Ne, array)?;
        self.ops.is_string(R::T0, h.kind_off, n.kind_last, miss)?;
        self.ops
            .ld_len(R::Acc, R::T0, n.string_length, v.int32_tag)?;
        self.length_done(bias, done)?;
        self.ops.bind(array)?;
        self.ops.cmp32_imm(R::T1, n.array)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld(R::Acc, Base::R(R::T0), at(h.array_length))?;
        self.length_done(bias, done)
    }

    /// The end of a length load: `bias` (a test control) makes the length longer.
    pub(super) fn length_done(&mut self, bias: u32, done: Label) -> Result<(), Refusal> {
        if bias != 0 {
            self.ops.add_imm(R::Acc, bias)?;
        }
        Ok(self.ops.jmp(done)?)
    }

    /// Stores acc through the handler T1 for the object T0.
    fn store_body(&mut self, _: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, ic, p) = (l.values, l.ic, l.shared);
        let bias = self.req.tests.slot_bias;
        let at = |off: u32| i64::from(off);
        let [add, out_of_line, host, kind, cell] = [0; 5].map(|_| self.new_label());
        self.ops.is_int32(R::T1, v.int32_tag, add)?;
        // An odd kind is a field in the object.
        self.ops.jz_bit(R::T1, 0, out_of_line)?;
        self.ops.bind(host)?;
        self.value_kinds(kind, cell)?;
        self.ops.bind(cell)?;
        self.barrier(R::T0, miss)?;
        self.ops.bind(kind)?;
        self.ops.kind_in(R::T1, R::T2, miss)?;
        self.ops.st_field(R::Acc, R::T0, R::T1, ic.field, bias)?;
        self.ops.near_ret(true)?;
        self.ops.bind(out_of_line)?;
        self.ops.ld(R::T0, Base::R(R::T0), at(ic.object_slots))?;
        self.ops.is_cell(R::T0, v.not_cell_mask, miss)?;
        self.ops.jmp(host)?;

        // The add of a field.
        self.ops.bind(add)?;
        let Some(h) = ic.proto else {
            return Ok(self.ops.jmp(miss)?);
        };
        let [chain, fits, shape, slots, write] = [0; 5].map(|_| self.new_label());
        self.ops.is_cell(R::T1, v.not_cell_mask, miss)?;
        self.ops.ld(R::T2, Base::R(R::T1), at(h.kind))?;
        self.ops.cmp32_imm(R::T2, p.add)?;
        if self.threaded() {
            let add = self.new_label();
            self.ops.jcc(Cc::Eq, add)?;
            self.accessor_case()?;
            self.ops.bind(add)?;
        } else {
            self.ops.jcc(Cc::Ne, miss)?;
        }
        self.ops.ld(R::T2, Base::R(R::T1), at(h.cell))?;
        self.ops.is_cell(R::T2, v.not_cell_mask, chain)?;
        self.ops.ld(R::T2, Base::R(R::T2), at(h.state))?;
        self.ops.cmp32_imm(R::T2, h.valid as u32)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.bind(chain)?;
        self.ops.ld(R::T3, Base::R(R::T1), at(h.holder))?;
        self.ops.is_cell(R::T3, v.not_cell_mask, miss)?;
        self.value_kinds(fits, fits)?;
        self.ops.bind(fits)?;
        self.ops.rep_in(R::T3, R::T2, p.last_field, miss)?;
        self.barrier(R::T0, miss)?;
        self.ops.ld(R::T2, Base::R(R::T1), at(h.location))?;
        self.ops.jz_bit(R::T2, 0, slots)?;
        self.ops.st_field(R::Acc, R::T0, R::T2, ic.field, bias)?;
        self.ops.bind(shape)?;
        self.ops.st32(R::T3, R::T0)?;
        self.ops.near_ret(true)?;
        self.ops.bind(slots)?;
        self.ops.ld(R::T1, Base::R(R::T0), at(ic.object_slots))?;
        self.ops.is_cell(R::T1, v.not_cell_mask, miss)?;
        self.ops
            .has_room(R::T1, R::T2, ic.field, p.slots_capacity, p.slots_data, miss)?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, write)?;
        self.barrier(R::T1, miss)?;
        self.ops.bind(write)?;
        self.ops.st_field(R::Acc, R::T1, R::T2, ic.field, bias)?;
        Ok(self.ops.jmp(shape)?)
    }

    /// The barrier test of a store into `host` (a test control leaves it out).
    pub(super) fn barrier(&mut self, host: R, miss: Label) -> Result<(), Refusal> {
        let s = self.req.layout.store;
        if !self.req.tests.drop_barrier {
            self.ops.barrier(host, s.heap_word, s.gc_state, miss)?;
        }
        Ok(())
    }

    /// T2 = the kinds of a smi field handler and the representations of a field
    /// (`LastField::set_shift`) that hold the value in the accumulator; goes on at `cell` when it
    /// is a cell, else at `other`.
    fn value_kinds(&mut self, other: Label, cell: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, s, reps) = (l.values, l.store, l.shared.reps);
        let number = self.new_label();
        self.ops
            .mov_imm(R::T2, self.kinds(&[s.number], reps.number))?;
        self.ops
            .is_no_number(R::Acc, l.number.double_offset, number)?;
        self.ops.mov_imm(R::T2, self.kinds(&[s.heap], reps.heap))?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, other)?;
        self.ops.jmp(cell)?;
        self.ops.bind(number)?;
        self.ops.is_int32(R::Acc, v.int32_tag, other)?;
        self.ops
            .mov_imm(R::T2, self.kinds(&[s.int32, s.number], reps.int32))?;
        Ok(self.ops.jmp(other)?)
    }

    /// The set of field kinds that hold a value: the 2 plain ones, and each checked kind of
    /// `checked` (in the object, and the next one: out of line), 1 bit per kind; `reps`: the
    /// representations that hold it, from `LastField::set_shift` on.
    pub(super) fn kinds(&self, checked: &[u32], reps: u32) -> u64 {
        let f = self.req.layout.ic.field;
        let plain = 1 << f.in_object | 1 << f.out_of_line;
        let set = checked.iter().fold(plain, |set, k| set | 0b11 << k);
        set | u64::from(reps) << self.req.layout.shared.last_field.set_shift
    }

    /// acc = T0 `op` acc for 2 numbers.
    fn arith_body(&mut self, op: FOp, done: Label, miss: Label) -> Result<(), Refusal> {
        let go = self.new_label();
        self.wide_pair(go, miss)?;
        self.two_doubles(self.req.layout.number.binary_hint, miss)?;
        self.ops.bind(go)?;
        self.arith(op, None, done)
    }

    /// acc = T0 / acc, or with `by` acc / T0: the cases of a site of its own ([`Emitter::quotient`]). An
    /// int32 quotient of 2 int32 asks for no hint, as in T0.
    fn divide_body(&mut self, by: bool, done: Label, miss: Label) -> Result<(), Refusal> {
        let (tag, n) = (self.req.layout.values.int32_tag, self.req.layout.number);
        let (a, b) = if by { (R::Acc, R::T0) } else { (R::T0, R::Acc) };
        let [other, over, go] = [0; 3].map(|_| self.new_label());
        self.ops.is_int32_pair(R::T0, R::Acc, tag, other)?;
        self.ops.div32(R::Acc, a, b, tag, over)?;
        self.ops.near_ret(true)?;
        self.ops.bind(over)?;
        self.ops
            .jz_bit(R::T1, n.overflow_hint.trailing_zeros(), miss)?;
        self.ops.jmp(go)?;
        self.ops.bind(other)?;
        self.ops
            .jz_bit(R::T1, n.binary_hint.trailing_zeros(), miss)?;
        self.ops.pair_to_f(a, b, n.double_offset, miss)?;
        self.arith(FOp::Div, Some(go), done)
    }

    /// acc = whether T0 `cc` acc.
    fn compare_body(
        &mut self,
        cc: Cc,
        strict: bool,
        done: Label,
        miss: Label,
    ) -> Result<(), Refusal> {
        let v = self.req.layout.values;
        let (yes, no) = (self.new_label(), self.new_label());
        if cc == Cc::Eq {
            self.eq_test(strict, yes, no, miss)?;
        }
        self.two_doubles(self.req.layout.number.compare_hint, miss)?;
        self.ops.f_jcc(cc, F::F0, F::F1, yes)?;
        self.ops.bind(no)?;
        self.ops.mov_imm(R::Acc, v.false_)?;
        self.ops.jmp(done)?;
        self.ops.bind(yes)?;
        Ok(self.ops.mov_imm(R::Acc, v.true_)?)
    }

    /// acc (and T0 with `pair`) = its ToInt32.
    fn int32_body(&mut self, pair: bool, _: Label, miss: Label) -> Result<(), Refusal> {
        let (tag, n) = (self.req.layout.values.int32_tag, self.req.layout.number);
        self.ops
            .jz_bit(R::T1, n.binary_hint.trailing_zeros(), miss)?;
        // Nothing changes before the last miss.
        self.ops.num_to_f(F::F0, R::Acc, n.double_offset, miss)?;
        if pair {
            self.ops.num_to_f(F::F1, R::T0, n.double_offset, miss)?;
            self.ops.f_to_int32(R::T0, F::F1, tag, miss)?;
        }
        Ok(self.ops.f_to_int32(R::Acc, F::F0, tag, miss)?)
    }

    /// Element T1 of the Array T0 = acc, at a site whose key half (T3) is the hole.
    fn array_store_body(&mut self, _: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, n, p) = (l.values, l.heap, l.number, l.shared);
        let data = self.elements_at();
        let at = |off: u32| i64::from(off);
        let [doubles, value, store] = [0; 3].map(|_| self.new_label());
        self.ops.cmp_imm(R::T3, v.hole)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld(R::T3, Base::Cx, at(l.cx_budget))?;
        self.ops.cmp_imm(R::T3, h.window_floor)?;
        self.ops.jcc(Cc::Gt, miss)?;
        self.ops.is_int32(R::T1, v.int32_tag, miss)?;
        self.ops.shape_of(R::T3, R::T0, p.shape_cage)?;
        self.ops.ld(R::T2, Base::R(R::T3), at(p.shape_flags))?;
        self.ops.bits32(R::T2, R::T2, p.frozen_bit, 1)?;
        self.ops.jnz(R::T2, miss)?;
        self.ops.ld(R::T3, Base::R(R::T3), at(h.shape_counts))?;
        self.element_cell(R::T1, miss)?;
        self.ops
            .is_kind(R::T0, h.kind_off, h.kind_elements, doubles)?;
        self.ops.ld_elem(R::T2, R::T0, R::T1, data)?;
        self.ops.cmp_imm(R::T2, v.hole)?;
        self.ops.jcc(Cc::Eq, miss)?;
        self.ops.is_int32(R::Acc, v.int32_tag, value)?;
        self.ops.bind(store)?;
        self.ops.st_elem(R::Acc, R::T0, R::T1, data)?;
        self.ops.near_ret(true)?;
        // Another value: the kind PACKED_ELEMENTS or HOLEY_ELEMENTS (bit 2 of the elements kind).
        self.ops.bind(value)?;
        self.ops
            .jz_bit(R::T3, h.shape_elements_kind_shift + 2, miss)?;
        self.ops.is_cell(R::Acc, v.not_cell_mask, store)?;
        self.barrier(R::T0, miss)?;
        self.ops.jmp(store)?;
        self.ops.bind(doubles)?;
        self.ops
            .is_kind(R::T0, h.kind_off, h.kind_elements_double, miss)?;
        self.ops.ld_elem(R::T2, R::T0, R::T1, data)?;
        self.ops.cmp_imm(R::T2, h.double_hole)?;
        self.ops.jcc(Cc::Eq, miss)?;
        self.ops.num_to_f(F::F0, R::Acc, n.double_offset, miss)?;
        self.ops
            .f_to_raw(R::T2, F::F0, n.nan.wrapping_sub(n.double_offset))?;
        Ok(self.ops.st_elem(R::T2, R::T0, R::T1, data)?)
    }

    /// acc = whether T0 is an instance of the function acc.
    fn instance_of_body(&mut self, done: Label, miss: Label) -> Result<(), Refusal> {
        let l = self.req.layout;
        let (v, h, ic, i) = (l.values, l.heap, l.ic, l.shared.instance);
        let at = |off: u32| i64::from(off);
        let Some(p) = ic.proto else {
            return Ok(self.ops.jmp(miss)?);
        };
        let [case, no, yes, next, plain] = [0; 5].map(|_| self.new_label());
        self.ops.is_cell(R::Acc, v.not_cell_mask, miss)?;
        self.ops.cmp(R::T1, R::Acc)?;
        self.ops.jcc(Cc::Eq, case)?;
        self.ops.is_cell(R::T2, v.not_cell_mask, miss)?;
        self.ops
            .is_kind(R::T2, h.kind_off, l.shared.kind_poly, miss)?;
        // The whole word of each key: 2 functions of a cage can have the same low 32 bits.
        let found = self.new_label();
        for n in 0..ic.poly.count {
            let key = ic.poly.cases + n * ic.poly.size;
            self.ops.ld(R::T1, Base::R(R::T2), at(key))?;
            self.ops
                .ld(R::T3, Base::R(R::T2), at(key + ic.poly.handler))?;
            self.ops.cmp(R::T1, R::Acc)?;
            self.ops.jcc(Cc::Eq, found)?;
        }
        self.ops.jmp(miss)?;
        self.ops.bind(found)?;
        self.ops.mov(R::T2, R::T3)?;
        self.ops.bind(case)?;
        self.ops.is_cell(R::T2, v.not_cell_mask, miss)?;
        // The shape of the function is the one of the handler (weak: a dead one is `undefined`).
        self.ops.ld(R::T3, Base::R(R::T2), at(i.shape))?;
        self.ops.ld(R::T1, Base::R(R::Acc), at(ic.shape_id_off))?;
        self.ops.cmp32(R::T1, R::T3)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.ld(R::T1, Base::R(R::T2), at(i.cell))?;
        self.ops.is_cell(R::T1, v.not_cell_mask, miss)?;
        self.ops.ld(R::T1, Base::R(R::T1), at(p.state))?;
        self.ops.cmp32_imm(R::T1, p.valid as u32)?;
        self.ops.jcc(Cc::Ne, miss)?;
        let object = [h.kind_object, h.kind_object_last];
        self.ops.is_cell(R::T0, v.not_cell_mask, no)?;
        self.ops
            .kind_outside(R::T0, h.kind_off, object[0], object[1], no)?;
        // T1 = the `prototype` of the function: in the cell below its in-object capacity (T3), else
        // in its field store.
        let [in_object, prototype] = [0; 2].map(|_| self.new_label());
        self.ops.ld(R::T1, Base::R(R::T2), at(i.field))?;
        self.ops.ld(R::T3, Base::R(R::T3), at(h.shape_counts))?;
        self.ops
            .bits32(R::T3, R::T3, i.capacity_shift, i.capacity_bits)?;
        let bias = self.req.tests.slot_bias;
        self.ops.cmp32(R::T1, R::T3)?;
        self.ops.jcc(Cc::Lo, in_object)?;
        self.ops.sub32_ovf(R::T1, R::T1, R::T3, v.int32_tag, miss)?;
        self.ops.ld(R::T3, Base::R(R::Acc), at(ic.object_slots))?;
        self.ops.is_cell(R::T3, v.not_cell_mask, miss)?;
        self.ops
            .ld_elem(R::T1, R::T3, R::T1, l.shared.slots_data + bias)?;
        self.ops.jmp(prototype)?;
        self.ops.bind(in_object)?;
        self.ops
            .ld_elem(R::T1, R::Acc, R::T1, i.function_fields + bias)?;
        self.ops.bind(prototype)?;
        self.ops.is_cell(R::T1, v.not_cell_mask, miss)?;
        self.ops
            .kind_outside(R::T1, h.kind_off, object[0], object[1], miss)?;
        // The chain of T0. The [[GetPrototypeOf]] of a proxy is a trap.
        self.ops.mov_imm(R::T3, 0)?;
        self.ops.bind(next)?;
        let proxy = [i.kind_proxy, h.kind_proxy_callable];
        self.ops
            .kind_outside(R::T0, h.kind_off, proxy[0], proxy[1], plain)?;
        self.ops.jmp(miss)?;
        self.ops.bind(plain)?;
        self.ops.shape_of(R::T2, R::T0, l.shared.shape_cage)?;
        self.ops.ld(R::T0, Base::R(R::T2), at(i.shape_proto))?;
        self.ops.cmp(R::T0, R::T1)?;
        self.ops.jcc(Cc::Eq, yes)?;
        self.ops.cmp_imm(R::T0, v.null)?;
        self.ops.jcc(Cc::Eq, no)?;
        self.ops.add_imm(R::T3, 1)?;
        self.ops.cmp32_imm(R::T3, WALK)?;
        self.ops.jcc(Cc::Ne, next)?;
        self.ops.jmp(miss)?;
        self.ops.bind(no)?;
        self.ops.mov_imm(R::Acc, v.false_)?;
        self.ops.jmp(done)?;
        self.ops.bind(yes)?;
        Ok(self.ops.mov_imm(R::Acc, v.true_)?)
    }

    /// `TestInstanceOf object, slot`: the whole hit is in the routine.
    pub(super) fn instance_of(
        &mut self,
        insn: &Instruction<'_>,
        miss: Miss,
    ) -> Result<(), Refusal> {
        let (key, value) = Self::ic_words(insn)?.ok_or(Refusal::Bytecode(insn.offset))?;
        let entry = self.miss_entry(miss, insn)?;
        let miss = self.miss(entry, insn)?;
        let s = self.slot(insn.operand(0));
        self.ops.ld_slot(R::T0, s)?;
        self.ops.ld_ic(R::T1, key)?;
        self.ops.ld_ic(R::T2, value)?;
        let to = self.near(Near::InstanceOf);
        self.ops.near_call(to)?;
        Ok(self.ops.jcc(Cc::Ne, miss)?)
    }

    /// The body of [`Near::Element`]: T0 = the object, the accumulator is the key, T3 = the value half of
    /// the site.
    fn element_body(&mut self, done: Label, miss: Label) -> Result<(), Refusal> {
        let [doubles, other] = [0; 2].map(|_| self.new_label());
        self.ops
            .is_int32(R::Acc, self.req.layout.values.int32_tag, other)?;
        self.element(None, doubles, other, miss)?;
        self.ops.jmp(done)?;
        self.ops.bind(other)?;
        self.ops.mov(R::T1, R::T0)?;
        let any = self.near(Near::KeyAny);
        self.ops.jmp(any)?;
        self.ops.bind(doubles)?;
        self.doubles_block(None, done, miss)
    }

    /// The form of a named access, a global load or a keyed load past the site cap
    /// (`IcFacts::sites_max`): the call of the whole routine, with `entry` as its miss. It is smaller
    /// than a site with an inline path by more than half. False (and no code) for an instruction with
    /// no such form.
    pub(super) fn compact(&mut self, insn: &Instruction<'_>, entry: u32) -> Result<bool, Refusal> {
        let to = match insn.opcode {
            Opcode::GetNamedProperty | Opcode::GetNamedPropertyStar => Near::Load,
            Opcode::SetNamedProperty | Opcode::DefineNamedOwnProperty => Near::Store,
            Opcode::LdaGlobal | Opcode::LdaGlobalInsideTypeof => Near::Global,
            Opcode::GetKeyedProperty => Near::Element,
            _ => return Ok(false),
        };
        let Some(value) = self.hint_word(insn)? else {
            return Ok(false);
        };
        let done = self.new_label();
        let after = match insn.opcode {
            Opcode::GetNamedProperty | Opcode::GetNamedPropertyStar => Some(After::Load(done)),
            Opcode::SetNamedProperty => Some(After::Store(done)),
            _ => None,
        };
        let miss = match after.filter(|_| self.accessor_calls(insn.offset)) {
            Some(after) => {
                let call = self.new_label();
                self.cold.push(Cold::Access {
                    miss: None,
                    call,
                    off: insn.offset,
                    after,
                });
                call
            }
            None => self.miss(entry, insn)?,
        };
        let object = self.slot(insn.operand(0));
        match to {
            Near::Global => {
                self.ops.ld_ic(R::T1, value - 1)?;
                self.ops.ld_ic(R::T3, value)?;
            }
            Near::Element => {
                // A site that has seen another object than an Array, and nothing that `KeyAny` answers, makes no
                // call. (T0 records no bit for the plain load of an Array: there is none to ask for.)
                let go = self.new_label();
                self.ops.ld_ic(R::T3, value)?;
                self.ops
                    .jz_bit(R::T3, self.req.layout.shared.stub.object_bit, go)?;
                self.ops.tst32_imm(R::T3, self.answers(Near::KeyAny))?;
                self.ops.jcc(Cc::Eq, miss)?;
                self.ops.bind(go)?;
                self.ops.ld_slot(R::T0, object)?;
            }
            _ => {
                self.ops.ld_slot(R::T0, object)?;
                self.ops.ld_ic(R::T3, value - 1)?;
                self.ops.ld_ic(R::T1, value)?;
            }
        }
        let to = self.near(to);
        self.ops.near_call(to)?;
        self.ops.jcc(Cc::Ne, miss)?;
        self.ops.bind(done)?;
        if insn.opcode == Opcode::GetNamedPropertyStar {
            let dst = self.slot(insn.operand(3));
            self.ops.st_slot(R::Acc, dst)?;
        }
        Ok(true)
    }

    /// The IC word of the value half of the slot of `insn`, when a load through the data register
    /// reaches it. `None` for each site of a request with no site allowed (a test control).
    pub(super) fn hint_word(&self, insn: &Instruction<'_>) -> Result<Option<u32>, Refusal> {
        let ic = self.req.layout.ic;
        let word = Self::ic_words(insn)?.map(|(_, value)| value);
        Ok(word.filter(|&w| w <= ic.cell_max && ic.sites_max != 0))
    }
}

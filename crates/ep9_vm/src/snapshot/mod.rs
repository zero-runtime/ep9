//! The startup snapshot of an isolate (H13 part "snapshot build", first form): an isolate with its
//! first realm and builtins, as `Isolate::new` leaves it, written as an image, and a new isolate from
//! that image. `ep9_unit::snapshot` is the container around the bytes and checks them.
//!
//! ```text
//!  write.rs   the live cells of a new isolate -> 6 sections   (no address, no hash, no seed)
//!  load.rs    Heap::new, Runtime::new, builtins::prepare as always, then instead of realm::init and
//!             realm::install:  pages of the cells  -> roots -> atoms, symbols, tables of hashes
//!                              -> pointers to FunctionInfos -> fuses
//! ```
//!
//! - A cell is named by its offset from the cage base, and it keeps the place that the bootstrap gave
//!   it: the cells that died in the bootstrap are holes of zeros. So the ShapeIds, the place of each
//!   next cell and the free lines after a collection are those of an isolate with no snapshot. (The
//!   holes are 30 of the 157 KB. Without them the heaps differ from the first collection on.)
//! - The key of the string hash is of the process. The image holds none and nothing made from it: the
//!   hash words of strings and symbols are 0, the index of a descriptor array is empty, the
//!   transitions of a shape stand by address. The loader makes them with the key of its process.
//! - An image is for one builtin table and one build of the engine. An isolate that it does not fit
//!   (another table, another heap layout, a heap that is too small) runs the bootstrap.
//! - No JS code can see which way an isolate started.
//!
//! The heap section, in little-endian words:
//!
//! | Part | Words |
//! |---|---|
//! | head | [`HEAD`] numbers: the names in [`Head`] |
//! | each page, the shape pages first | the bytes of its cells; the cells; a bit for each cell start; a bit for each pointer |
//! | FunctionInfo pointers | the offset of a FUNCTION cell, high half: module and place (16 bits each) |
//! | atoms, symbols, cells with an index, shapes with a transition table | an offset each |
//! | root ranges | for each range its length, then its words |
//! | other words | the roots of `symbol.rs`, then the prototype epoch |

mod load;
#[cfg(test)]
mod tests;
mod write;

use crate::builtins::BuiltinTable;
use crate::isolate::{Isolate, IsolateConfig};
use crate::kinds as kind;
use crate::object::fun;
use crate::symbol;

pub(crate) use load::load;

/// The number of sections: `ep9_unit::snapshot::Kind`, whose order the constants below have.
pub const SECTIONS: usize = 6;
/// One word per root slot of the isolate.
const ROOTS: usize = 0;
/// One word per `IntrinsicId`.
const INTRINSICS: usize = 1;
/// One word per static fuse.
const FUSES: usize = 2;
/// The ShapeId of each `shape.rs` root and of each intrinsic object (0: none).
const ROOT_SHAPES: usize = 3;
/// What the FunctionInfo pointers count on: block and definitions of each builtin module.
const EXTERNAL_REFS: usize = 4;
/// The cells.
const HEAP: usize = 5;

/// The numbers at the start of the heap section.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Head {
    shape_space_bytes: usize,
    shape_pages: usize,
    shape_cursor: usize,
    pages: usize,
    cursor: usize,
    functions: usize,
    atoms: usize,
    symbols: usize,
    indexes: usize,
    tables: usize,
    ranges: usize,
    words: usize,
}

/// The number of words of a [`Head`].
const HEAD: usize = 12;

impl Head {
    fn words(self) -> [usize; HEAD] {
        let h = self;
        [
            h.shape_space_bytes,
            h.shape_pages,
            h.shape_cursor,
            h.pages,
            h.cursor,
            h.functions,
            h.atoms,
            h.symbols,
            h.indexes,
            h.tables,
            h.ranges,
            h.words,
        ]
    }

    fn from_words(w: [usize; HEAD]) -> Head {
        let [
            shape_space_bytes,
            shape_pages,
            shape_cursor,
            pages,
            cursor,
            functions,
            atoms,
            symbols,
            indexes,
            tables,
            ranges,
            words,
        ] = w;
        Head {
            shape_space_bytes,
            shape_pages,
            shape_cursor,
            pages,
            cursor,
            functions,
            atoms,
            symbols,
            indexes,
            tables,
            ranges,
            words,
        }
    }
}

/// What a word of a cell after its word0 holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Word {
    /// A Value: a cell pointer if it has the bits of one.
    Value,
    /// Bits that are no Value: text, lengths, the words of a FUSE block.
    Raw,
    /// The address of a FunctionInfo.
    ExternalRef,
    /// The hash of a symbol.
    SymbolHash,
}

/// The form of the word at `at` in a cell of kind `k`; `None`: no isolate has a cell of this kind right
/// after its start, and the writer does not know its words. A word is known by its kind and place, never
/// by its bits: the double of `Number.MIN_VALUE` has the bits of an address.
fn form(k: u8, at: usize) -> Option<Word> {
    const VALUES: [ep9_heap::KindId; 13] = [
        kind::OBJECT,
        kind::ARRAY,
        kind::PRIMITIVE_WRAPPER,
        kind::ELEMENTS,
        kind::ACCESSOR_PAIR,
        kind::SLOTS,
        kind::DESCRIPTORS,
        kind::DESC_INDEX,
        kind::TRANSITIONS,
        kind::PROTO_INFO,
        kind::REALM,
        kind::VALIDITY_CELL,
        kind::SHAPE,
    ];
    let is = |id: ep9_heap::KindId| k == id.get();
    if is(kind::SEQ_LATIN1) || is(kind::SEQ_UTF16) || is(kind::FUSE) {
        Some(Word::Raw)
    } else if is(kind::FUNCTION) {
        Some(if at == fun::INFO {
            Word::ExternalRef
        } else {
            Word::Value
        })
    } else if is(kind::SYMBOL) {
        let hash = at == symbol::HASH_WORD;
        Some(if hash { Word::SymbolHash } else { Word::Value })
    } else {
        VALUES.into_iter().any(is).then_some(Word::Value)
    }
}

/// The bytes of a snapshot and the builtin table they are for, for `Isolate::from_snapshot`.
#[derive(Clone, Copy)]
pub struct Snapshot {
    sections: [&'static [u8]; SECTIONS],
    table: Option<&'static BuiltinTable>,
}

impl Snapshot {
    /// A snapshot of isolates with the builtin table `table`.
    ///
    /// # Safety
    /// `sections` are the bytes that [`build_snapshot`] of this build of the engine gave for `table`,
    /// with no byte changed. The loader checks that they fit the isolate, not that they are sound.
    pub const unsafe fn new(
        sections: [&'static [u8]; SECTIONS],
        table: Option<&'static BuiltinTable>,
    ) -> Snapshot {
        Snapshot { sections, table }
    }
}

impl core::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let sizes = self.sections.map(<[u8]>::len);
        f.debug_struct("Snapshot").field("sizes", &sizes).finish()
    }
}

/// The sections of the snapshot for isolates with the builtin table `table`, from an isolate that the
/// bootstrap makes on this thread. Each process of one build gives the same bytes. An error names what
/// the writer has no form for.
pub fn build_snapshot(table: Option<&'static BuiltinTable>) -> Result<[Vec<u8>; SECTIONS], String> {
    write::write(&new_isolate(table, None)?)
}

/// Checks `image` against the bootstrap of this program: the bootstrap gives these bytes, and an
/// isolate that starts from them holds what they say. The error names the first word that differs.
pub fn check_snapshot(image: Snapshot) -> Result<(), String> {
    let same = |what: &str, sections: [Vec<u8>; SECTIONS]| {
        for (i, (a, b)) in image.sections.iter().zip(&sections).enumerate() {
            if **a != **b {
                let at = a.iter().zip(b).take_while(|(x, y)| x == y).count() / 8;
                let sizes = (a.len() / 8, b.len() / 8);
                return Err(format!(
                    "section {i} differs from {what} at word {at} (of {sizes:?})"
                ));
            }
        }
        Ok(())
    };
    same("the bootstrap", build_snapshot(image.table)?)?;
    let loaded = new_isolate(image.table, Some(image))?;
    if !loaded.started_from_snapshot() {
        return Err("an isolate refused the snapshot".into());
    }
    same("the isolate that started from it", write::write(&loaded)?)
}

fn new_isolate(
    builtins: Option<&'static BuiltinTable>,
    snapshot: Option<Snapshot>,
) -> Result<Isolate, String> {
    let config = IsolateConfig {
        builtins,
        ..IsolateConfig::default()
    };
    Isolate::new_from(config, crate::ExecOptions::default(), snapshot).map_err(|e| e.to_string())
}

/// `EP9_SNAPSHOT=self`: an isolate with no snapshot in its config starts from one that this process
/// builds at the first isolate with the same builtin table. So each test suite runs with snapshots, in
/// a debug build or with `--cfg ep9_snapshot_self`.
#[cfg(any(debug_assertions, ep9_snapshot_self))]
pub(crate) fn own(table: Option<&'static BuiltinTable>) -> Option<Snapshot> {
    use std::sync::{LazyLock, Mutex, PoisonError};
    static ON: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("EP9_SNAPSHOT").is_some_and(|v| v == "self"));
    static BUILT: Mutex<Vec<(usize, Snapshot)>> = Mutex::new(Vec::new());
    if !*ON {
        return None;
    }
    let key = table.map_or(0, |t| core::ptr::from_ref(t).addr());
    let mut built = BUILT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, image)) = built.iter().find(|(k, _)| *k == key) {
        return Some(*image);
    }
    // On a thread of its own, so nothing that is counted per thread sees the isolates of the build.
    let build = move || {
        // A table that the bootstrap refuses has no snapshot: the caller gets the error of its own start.
        new_isolate(table, None).ok()?;
        let sections = build_snapshot(table).unwrap_or_else(|e| panic!("EP9_SNAPSHOT=self: {e}"));
        Some(sections.map(|s| &*Vec::leak(s)))
    };
    let thread = std::thread::Builder::new().stack_size(64 << 20);
    let sections = thread
        .spawn(build)
        .expect("a thread")
        .join()
        .expect("the snapshot")?;
    // SAFETY: this build made the bytes for this table just now.
    let image = unsafe { Snapshot::new(sections, table) };
    built.push((key, image));
    Some(image)
}

#[cfg(not(any(debug_assertions, ep9_snapshot_self)))]
pub(crate) fn own(_: Option<&'static BuiltinTable>) -> Option<Snapshot> {
    None
}

//! The loader of a snapshot ([`super`]): the cells, roots and tables of a new isolate from an image.

use ep9_heap::image::{AllocState, CellImage, ImagePage, bitmap_words};
use ep9_heap::layout::PAGE_CELL_BYTES;

use super::*;
use crate::builtins;
use crate::external_ref::ExternalRef;
use crate::kinds::is_cell_bits;
use crate::object::{cell, init};
use crate::runtime::{Runtime, val};
use crate::{atoms, fuse, shape, symbol};

/// Reads the words of a section.
#[derive(Clone, Copy)]
struct Words<'a>(&'a [u8]);

const SHORT: &str = "the size of the heap section";

impl<'a> Words<'a> {
    /// The next `n` bytes.
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        let (a, b) = self.0.split_at_checked(n).ok_or(SHORT)?;
        self.0 = b;
        Ok(a)
    }

    /// The next `n` words.
    fn list(&mut self, n: usize) -> Result<Words<'a>, &'static str> {
        self.bytes(n.checked_mul(8).ok_or(SHORT)?).map(Words)
    }

    fn next(&mut self) -> Result<u64, &'static str> {
        let (w, rest) = self.0.split_first_chunk().ok_or(SHORT)?;
        self.0 = rest;
        Ok(u64::from_le_bytes(*w))
    }

    fn iter(self) -> impl ExactSizeIterator<Item = u64> + use<'a> {
        let words = self.0.as_chunks::<8>().0.iter();
        words.map(|w| u64::from_le_bytes(*w))
    }
}

/// The parts of the heap section.
struct Parts<'a> {
    pages: Vec<ImagePage<'a>>,
    head: Head,
    functions: Words<'a>,
    atoms: Words<'a>,
    symbols: Words<'a>,
    indexes: Words<'a>,
    tables: Words<'a>,
    ranges: Vec<Words<'a>>,
    words: Words<'a>,
}

impl<'a> Parts<'a> {
    fn read(section: &'a [u8]) -> Result<Parts<'a>, &'static str> {
        let mut r = Words(section);
        let mut head = [0; HEAD];
        for w in &mut head {
            *w = r.next()? as usize;
        }
        let head = Head::from_words(head);
        let mut pages = Vec::new();
        for _ in 0..head.shape_pages.checked_add(head.pages).ok_or(SHORT)? {
            let used = r.next()? as usize;
            if used > PAGE_CELL_BYTES {
                return Err(SHORT);
            }
            let bits = 8 * bitmap_words(used);
            pages.push(ImagePage {
                cells: r.bytes(used)?,
                starts: r.bytes(bits)?,
                pointers: r.bytes(bits)?,
            });
        }
        let functions = r.list(head.functions)?;
        let atoms = r.list(head.atoms)?;
        let symbols = r.list(head.symbols)?;
        let indexes = r.list(head.indexes)?;
        let tables = r.list(head.tables)?;
        let mut ranges = Vec::new();
        for _ in 0..head.ranges {
            let n = r.next()? as usize;
            ranges.push(r.list(n)?);
        }
        let words = r.list(head.words)?;
        if !r.0.is_empty() {
            return Err(SHORT);
        }
        Ok(Parts {
            pages,
            head,
            functions,
            atoms,
            symbols,
            indexes,
            tables,
            ranges,
            words,
        })
    }
}

/// Makes `rt` what `realm::init` and `realm::install` make of it, from `image`. `rt` is new:
/// `Runtime::new`, `builtins::prepare` and `exec::install` ran, and nothing else. An error names what
/// does not fit; then nothing is changed. Not a GC point.
pub(crate) fn load(rt: &Runtime, image: &Snapshot) -> Result<(), &'static str> {
    let table = |t: Option<&'static BuiltinTable>| t.map(core::ptr::from_ref);
    if table(image.table) != table(rt.builtins.table()) {
        return Err("the builtin table");
    }
    let section = |i: usize| Words(image.sections[i]).iter();
    if !section(EXTERNAL_REFS).eq(builtins::module_sizes(rt)) {
        return Err("the modules of the builtin table");
    }
    if !section(FUSES).eq(fuse::static_words(rt)) {
        return Err("the static fuses");
    }
    if section(ROOTS).len() != rt.root_words().len() {
        return Err("the number of root slots");
    }
    let parts = Parts::read(image.sections[HEAP])?;
    let ranges = rt.heap.strong_ranges();
    let same_lengths = ranges.len() == parts.ranges.len()
        && (ranges.iter().zip(&parts.ranges)).all(|(a, b)| a.len() == b.iter().len());
    if !same_lengths {
        return Err("the root ranges");
    }
    if parts.head.words != rt.symbols.words().count() + 1 {
        return Err("the number of state words");
    }
    let head = &parts.head;
    let (shape_pages, pages) = parts.pages.split_at(head.shape_pages);
    let cells = CellImage {
        shape_pages,
        pages,
        state: AllocState {
            shape_pages: head.shape_pages,
            shape_cursor: head.shape_cursor,
            pages: head.pages,
            cursor: head.cursor,
        },
        shape_space_bytes: head.shape_space_bytes,
    };
    rt.heap.can_adopt(&cells)?;

    // From here on the isolate changes, and only a missing page can stop it: the end of the program, as
    // for every allocation (`Runtime::alloc`).
    // SAFETY: `Snapshot::new`: the writer of this build made the image, from a heap with these kinds. The
    // FunctionInfo words and the roots follow below, and no GC point is between.
    if let Err(e) = unsafe { rt.heap.adopt_image(&cells) } {
        panic!("ep9: heap limit reached ({e})");
    }
    let base = rt.heap.cage_base() as u64;
    let word = |w: u64| {
        if w != 0 && is_cell_bits(w) {
            w + base
        } else {
            w
        }
    };
    for (slot, w) in rt.root_words().iter().zip(section(ROOTS)) {
        slot.set(word(w));
    }
    for (range, words) in ranges.iter().zip(&parts.ranges) {
        // SAFETY: a registered range is valid until its owner removes it, and the VM's stay.
        for (slot, w) in unsafe { range.as_ref() }.iter().zip(words.iter()) {
            // E3: a store into a root takes no barrier.
            slot.init(val(word(w)));
        }
    }
    let mut words = parts.words.iter();
    for (slot, w) in rt.symbols.words().zip(&mut words) {
        slot.set(word(w));
    }
    let epoch = words.next().expect("counted above");
    rt.shapes.proto_epoch.set(epoch as u32);
    symbol::add_roots(rt);

    // What the key of this process makes: first the hashes of the names, then the tables of them.
    atoms::adopt(rt, parts.atoms.iter().map(|a| a + base));
    for s in parts.symbols.iter() {
        symbol::new_hash(rt, cell(s + base));
    }
    for d in parts.indexes.iter() {
        shape::fill_index(cell(d + base));
    }
    for s in parts.tables.iter() {
        shape::sort_transitions(cell(s + base));
    }

    let infos = builtins::infos_of_modules(rt);
    for f in parts.functions.iter() {
        let (at, module, i) = (f as u32, (f >> 48) as usize, (f >> 32) as u16 as usize);
        // SAFETY: the infos of a module live as long as the isolate and do not move.
        let info = unsafe { &(&(*infos[module]))[i] };
        let c = cell(u64::from(at) + base);
        init(
            c,
            fun::INFO,
            ExternalRef::new(core::ptr::from_ref(info)).to_word(),
        );
    }
    fuse::adopt_first_realm(rt);
    #[cfg(debug_assertions)]
    {
        atoms::verify(rt).unwrap_or_else(|e| panic!("the atoms of a snapshot: {e}"));
        if let Err(e) = rt.heap.verify() {
            panic!("the heap of a snapshot: {e}");
        }
    }
    Ok(())
}

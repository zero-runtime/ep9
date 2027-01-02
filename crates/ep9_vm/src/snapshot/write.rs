//! The writer of a snapshot ([`super`]). It reads a new isolate and changes nothing that the isolate
//! needs, but the isolate is of no more use: its caches are empty and its cells are old.

use std::collections::{HashMap, HashSet};

use ep9_heap::CellPtr;
use ep9_heap::image::{FIRST_BITMAP_WORD, bitmap_words};
use ep9_heap::layout::{FIRST_CELL_OFFSET, GRANULE, PAGE_SIZE};

use super::*;
use crate::builtins;
use crate::external_ref::ExternalRef;
use crate::frame::{UNDEFINED, int32_bits};
use crate::interp::BUDGET;
use crate::kinds::is_cell_bits;
use crate::object::rd;
use crate::runtime::Runtime;
use crate::unit::FunctionInfo;
use crate::{atoms, fuse, shape, string};

/// A section or a part of one.
#[derive(Default)]
struct Bytes(Vec<u8>);

impl Bytes {
    fn word(&mut self, w: u64) {
        self.0.extend_from_slice(&w.to_le_bytes());
    }

    fn words(&mut self, words: impl IntoIterator<Item = u64>) {
        words.into_iter().for_each(|w| self.word(w));
    }
}

/// One page of the image.
#[derive(Default)]
struct Page {
    cells: Vec<u8>,
    starts: Vec<u64>,
    pointers: Vec<u64>,
}

fn set_bit(bits: &mut Vec<u64>, offset: usize) {
    let bit = offset / GRANULE - FIRST_BITMAP_WORD * 64;
    if bits.len() <= bit / 64 {
        bits.resize(bit / 64 + 1, 0);
    }
    bits[bit / 64] |= 1 << (bit % 64);
}

/// The live cells: the image names one by its offset from the cage base.
struct Places {
    base: usize,
    cells: HashSet<usize>,
}

impl Places {
    fn of(&self, addr: usize) -> Result<u64, String> {
        if self.cells.contains(&addr) {
            Ok((addr - self.base) as u64)
        } else {
            Err(format!("a pointer to {addr:#x}, where no live cell starts"))
        }
    }

    /// The word `w` as the image has it: a cell pointer as an offset, all else as it is.
    fn word(&self, w: u64) -> Result<u64, String> {
        if w != 0 && is_cell_bits(w) {
            self.of(w as usize)
        } else {
            Ok(w)
        }
    }
}

/// The state that the image does not hold must be that of a new isolate.
fn check_state(iso: &Isolate) -> Result<(), String> {
    // Every field has its line here, or in `write` and `load`: a new one does not build without it.
    let Runtime {
        // The cells and the roots.
        heap: _,
        shared,
        atoms: _,
        symbols,
        shapes: _,
        builtins: _,
        fuses: _,
        // Empty in a new isolate.
        units,
        infos,
        jobs,
        templates,
        terminating,
        tier_state,
        host_roots,
        handles,
        debug,
        // Made new by `Runtime::new` and `exec::install`, from the config or the process.
        construct_stub: _,
        registry: _,
        native_limit: _,
        stack_trace_limit: _,
        compiler: _,
        global_hooks: _, // (an image has one realm)
        terminate: _,
        interrupt_requests: _,
        id: _,
        rng: _,
        exec: _,
        call_window_jitter: _,
        look_soon: _,
        // Their cells are roots, which `write` compares with the words it saved.
        kept_objects: _,
        regexp_programs: _,
        stack_api: _,
        buffers: _,
        // Filled by JS code or its host. (`write` refuses a function whose info is in one of them.)
        host_classes: _,
        host_tables: _,
        host_functions: _,
        deopt: _,
        site_texts: _,
        look: _,
        // Caches: each collection empties them. (The credit of the refits, in the first one, is none.)
        stub_cache: _,
        shape_cache,
        for_in_cache: _,
        lookup_cache: _,
        first_shapes: _,
    } = &*iso.rt;
    let rt = &*iso.rt;
    if let Some(name) = builtins::used_info(rt) {
        return Err(format!("the builtin `{name}` ran"));
    }
    let new = [
        ("a unit", units.borrow().is_empty()),
        ("a host function", infos.borrow().is_empty()),
        ("a job or its caches", jobs.is_new()),
        ("a template object", templates.borrow().is_empty()),
        ("a termination", !terminating.get()),
        ("a tier", tier_state.take().is_none()),
        ("a host root", host_roots.is_new()),
        ("a handle stack", handles.is_new()),
        ("a debugger", debug.get().is_none()),
        ("an exception", shared.pending.get() == 0),
        ("a throw site", shared.throw_site.get().is_none()),
        ("a frame", shared.stack.fp().is_null()),
        ("a registered symbol", symbols.registry_is_empty()),
        ("a fuse", fuse::is_new(rt)),
        ("less credit for refits", shape_cache.is_new()),
        ("a poll", iso.cx.budget == BUDGET),
    ];
    match new.iter().find(|(_, ok)| !ok) {
        Some((what, _)) => Err(format!("the start left {what}")),
        None => Ok(()),
    }
}

/// The words of a cell after word0, as the image has them, and which of them are pointers.
struct CellWords {
    words: Vec<u64>,
    pointers: Vec<usize>,
    /// The cells that they name in the isolate, for the check against the trace function.
    names: Vec<usize>,
}

fn cell_words(c: CellPtr, size: usize, places: &Places) -> Result<CellWords, String> {
    // SAFETY: `live_cells` gave the cell and its size.
    let k = unsafe { c.header() }.kind();
    let mut out = CellWords {
        words: Vec::with_capacity(size / 8 - 1),
        pointers: Vec::new(),
        names: Vec::new(),
    };
    for at in (8..size).step_by(8) {
        // SAFETY: as above: `at` is a word of the cell.
        let w = unsafe { c.field::<u64>(at).read() };
        let form = form(k, at).ok_or_else(|| format!("a cell of kind {k}"))?;
        out.words.push(match form {
            Word::Raw => w,
            Word::ExternalRef => 0,
            Word::SymbolHash => int32_bits(0),
            Word::Value if is_cell_bits(w) => {
                out.pointers.push(at);
                out.names.push(w as usize);
                places.word(w)?
            }
            Word::Value => w,
        });
    }
    if string::is_seq(c.to_value().to_bits()) {
        string::image_words(c, &mut out.words);
    }
    Ok(out)
}

/// The sections of the isolate `iso`, which only ran its start.
pub(super) fn write(iso: &Isolate) -> Result<[Vec<u8>; SECTIONS], String> {
    let rt = &*iso.rt;
    check_state(iso)?;
    let heap = &rt.heap;
    let state = heap.alloc_state().ok_or("the pages of the heap")?;
    let atom_count = atoms::count(rt);
    // SAFETY: no JS code runs, and this function holds no cell yet: the roots have all of them.
    unsafe { heap.collect_roots_only() };
    let cells = heap.live_cells().ok_or("a large object")?;

    let base = heap.cage_base();
    let shape_space_bytes = heap.shape_space_bytes();
    let places = Places {
        base,
        cells: cells.iter().map(|(c, _)| c.addr()).collect(),
    };

    // The tables whose order comes from the hash, by the address of the table.
    let mut hashed = HashMap::new();
    let (mut indexes, mut tables) = (Vec::new(), Vec::new());
    for &(c, _) in &cells {
        if let Some(t) = shape::hashed_table(c) {
            // SAFETY: a live cell.
            let is_shape = unsafe { c.header() }.kind() == kind::SHAPE.get();
            let list = if is_shape { &mut tables } else { &mut indexes };
            list.push(places.of(c.addr())?);
            if hashed.insert(t as usize, is_shape).is_some() {
                return Err("two cells have one hash table".into());
            }
        }
    }

    let new_pages = |n| (0..n).map(|_| Page::default()).collect::<Vec<_>>();
    let mut pages = [new_pages(state.shape_pages), new_pages(state.pages)];
    let (mut functions, mut atom_list, mut symbols) = (Vec::new(), Vec::new(), Vec::new());
    for &(c, size) in &cells {
        let (bits, place) = (c.to_value().to_bits(), places.of(c.addr())?);
        // SAFETY: a live cell.
        let header = unsafe { c.header() };
        let k = header.kind();
        let mut cell = cell_words(c, size, &places)?;
        // The trace function of the kind and the forms must name the same cells, or a form is wrong.
        // SAFETY: a live cell.
        let mut edges: Vec<usize> = unsafe { heap.edges_of(c) }
            .iter()
            .map(|e| e.addr())
            .collect();
        edges.sort_unstable();
        cell.names.sort_unstable();
        if edges != cell.names {
            return Err(format!(
                "the words of kind {k} and its trace function differ"
            ));
        }
        if k == kind::FUNCTION.get() {
            let info = ExternalRef::<FunctionInfo>::from_word(rd(c, fun::INFO)).get();
            let (module, i) = builtins::place_of_info(rt, info.addr())
                .ok_or("a function that is no builtin of a table")?;
            if module >> 16 != 0 || i >> 16 != 0 {
                return Err("too many builtins".into());
            }
            functions.push(place | u64::from(module) << 48 | u64::from(i) << 32);
        } else if k == kind::SYMBOL.get() {
            symbols.push(place);
        } else if string::is_atom(bits) {
            atom_list.push(place);
        }
        if let Some(&is_shape) = hashed.get(&c.addr()) {
            unhash(&mut cell, is_shape);
        }
        let shape = match header.shape_id().get() {
            0 => 0,
            id => places.of(base + id as usize)?,
        };
        // White, as a new cell (`gc_state::WHITE`); kind and flags stay.
        let word0 = shape
            | u64::from(ep9_heap::gc_state::WHITE) << 32
            | u64::from(k) << 40
            | u64::from(header.flags()) << 48;

        let (space, first) = match place as usize >= shape_space_bytes {
            false => (0, 0),
            true => (1, shape_space_bytes / PAGE_SIZE),
        };
        let page = pages[space]
            .get_mut(place as usize / PAGE_SIZE - first)
            .ok_or("more pages than the start took")?;
        let offset = place as usize % PAGE_SIZE;
        page.cells.resize(offset - FIRST_CELL_OFFSET, 0);
        page.cells.extend_from_slice(&word0.to_le_bytes());
        for w in &cell.words {
            page.cells.extend_from_slice(&w.to_le_bytes());
        }
        set_bit(&mut page.starts, offset);
        for at in cell.pointers {
            set_bit(&mut page.pointers, offset + at);
        }
    }
    if atom_list.len() != atom_count {
        return Err(format!(
            "{atom_count} atoms, {} of them alive",
            atom_list.len()
        ));
    }

    let mut out: [Bytes; SECTIONS] = Default::default();
    let mut saved = Vec::new();
    let mut save = |w: u64| {
        if w != 0 && is_cell_bits(w) {
            saved.push(w as usize);
        }
        places.word(w)
    };
    for w in rt.root_words() {
        out[ROOTS].word(save(w.get())?);
    }
    let ranges = heap.strong_ranges();
    let mut range_words = Bytes::default();
    for r in &ranges {
        // SAFETY: a registered range is valid until its owner removes it, and the VM's stay.
        let slots = unsafe { r.as_ref() };
        range_words.word(slots.len() as u64);
        for s in slots {
            range_words.word(save(s.bits())?);
        }
    }
    let mut words: Vec<u64> = Vec::new();
    for w in rt.symbols.words() {
        words.push(save(w.get())?);
    }
    words.push(u64::from(rt.shapes.proto_epoch.get()));
    saved.sort_unstable();
    let mut rooted: Vec<usize> = heap.root_edges().iter().map(|c| c.addr()).collect();
    rooted.sort_unstable();
    if saved != rooted {
        return Err("a root that no word of the snapshot holds".into());
    }

    let shape_id = |v: u64| -> Result<u64, String> {
        if !is_cell_bits(v) || !kind::is_object(v) {
            return Ok(0);
        }
        // SAFETY: a root holds a live cell.
        let id = unsafe { crate::object::cell(v).header() }.shape_id().get();
        places.of(base + id as usize)
    };
    for v in shape::root_shapes(rt) {
        out[ROOT_SHAPES].word(if v == UNDEFINED { 0 } else { places.word(v)? });
    }
    for id in builtins::IntrinsicId::ALL {
        let v = builtins::intrinsic(rt, id);
        out[INTRINSICS].word(places.word(v)?);
        out[ROOT_SHAPES].word(shape_id(v)?);
    }
    out[FUSES].words(fuse::static_words(rt));
    out[EXTERNAL_REFS].words(builtins::module_sizes(rt));

    let head = Head {
        shape_space_bytes,
        shape_pages: state.shape_pages,
        shape_cursor: state.shape_cursor,
        pages: state.pages,
        cursor: state.cursor,
        functions: functions.len(),
        atoms: atom_list.len(),
        symbols: symbols.len(),
        indexes: indexes.len(),
        tables: tables.len(),
        ranges: ranges.len(),
        words: words.len(),
    };
    let body = &mut out[HEAP];
    body.words(head.words().map(|w| w as u64));
    for mut page in pages.into_iter().flatten() {
        let used = page.cells.len();
        page.starts.resize(bitmap_words(used), 0);
        page.pointers.resize(bitmap_words(used), 0);
        body.word(used as u64);
        body.0.append(&mut page.cells);
        body.words(page.starts);
        body.words(page.pointers);
    }
    for list in [functions, atom_list, symbols, indexes, tables] {
        body.words(list);
    }
    body.0.append(&mut range_words.0);
    body.words(words);
    Ok(out.map(|b| b.0))
}

/// Takes the order of the hash key out of a table: an index gets empty buckets, a transition table its
/// children by their place, at the front. (Both kinds have their capacity at +8, then the entries.)
fn unhash(cell: &mut CellWords, is_transitions: bool) {
    let entries = &mut cell.words[1..];
    if !is_transitions {
        entries.fill(UNDEFINED);
        return;
    }
    entries.sort_unstable_by_key(|&w| (w == UNDEFINED, w));
    let children = entries.iter().take_while(|&&w| w != UNDEFINED).count();
    cell.pointers = (0..children).map(|i| 16 + 8 * i).collect();
}

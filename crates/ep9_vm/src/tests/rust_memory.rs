//! The Rust memory of an isolate as a list of words that two isolates can compare: every word of the
//! `Runtime`, and of each allocation that it leads to. For the startup snapshot (`snapshot/tests.rs`): a
//! state that the bootstrap leaves outside of the cells and the loader forgets is a word that differs.

use std::alloc::Layout;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::interp::Cx;
use crate::runtime::Runtime;
use crate::shape;

/// Live allocations of a thread: address and size.
pub(crate) type Live = BTreeMap<usize, usize>;

thread_local! {
    /// The list that [`record`] fills; null: nobody asks. (A pointer, because an allocator may not use a
    /// thread-local value that has a destructor.)
    static LIVE: Cell<*mut Live> = const { Cell::new(core::ptr::null_mut()) };
}

fn with_live(f: impl FnOnce(&mut Live)) {
    // The list is out of its place while `f` runs, so what the list allocates is not in it.
    let live = LIVE.replace(core::ptr::null_mut());
    // SAFETY: null, or the list of `record`, which nothing else uses now.
    if let Some(list) = unsafe { live.as_mut() } {
        f(list);
        LIVE.set(live);
    }
}

/// The allocator of the tests made `layout` at `p`, whose first `kept` bytes hold something.
pub(super) fn made(p: *mut u8, layout: Layout, kept: usize) {
    with_live(|live| {
        if !p.is_null() {
            // SAFETY: a new allocation of this size. No word of it is left from another use.
            unsafe { p.add(kept).write_bytes(0, layout.size() - kept) };
            live.insert(p.addr(), layout.size());
        }
    });
}

/// The program gives `p` back. True: the allocator of the tests must not free it, because this thread makes a
/// list. So no two blocks of a list have one address: an old address, which a value can hold in its padding,
/// leads to the same block in each isolate or to none, also when other tests moved the free memory.
pub(super) fn keeps(p: *mut u8) -> bool {
    let mut listed = false;
    with_live(|live| {
        live.remove(&p.addr());
        listed = true;
    });
    listed
}

/// True if this thread makes a list ([`record`]).
pub(super) fn records() -> bool {
    !LIVE.get().is_null()
}

/// Runs `make`, and keeps the allocations that it makes and frees in `live`.
pub(crate) fn record<T>(live: &mut Live, make: impl FnOnce() -> T) -> T {
    /// Ends the list, also when `make` panics.
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            LIVE.set(core::ptr::null_mut());
        }
    }
    LIVE.set(live);
    let _end = End;
    make()
}

/// Fills the stack below the caller with `byte`: what the next values hold in their padding.
#[inline(never)]
pub(crate) fn fill_stack(byte: u8) {
    std::hint::black_box(&mut [byte; 256 << 10]);
}

/// What a word holds, with no address in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Word {
    /// An address in an allocation of the isolate: the place that led to the allocation first, and the
    /// offset in it.
    Rust(String, usize),
    /// An address in the cage: the offset from its base.
    Cell(usize),
    Bits(u64),
}

/// A field of the `Runtime`: its name and its bytes.
pub(crate) type Field = (&'static str, core::ops::Range<usize>);

/// The allocation of `live` that has the address `to`: its address and its size.
fn block_of(live: &Live, to: usize) -> Option<(usize, usize)> {
    let (&block, &size) = live.range(..=to).next_back()?;
    (to < block + size).then_some((block, size))
}

/// The allocations that the fields `from` lead to, at most `steps` steps away.
fn blocks_of(
    rt: &Runtime,
    live: &Live,
    fields: &[Field],
    from: &[&str],
    steps: u32,
) -> BTreeSet<usize> {
    let first = core::ptr::from_ref(rt).addr();
    let mut blocks = BTreeSet::new();
    let mut step: Vec<core::ops::Range<usize>> = fields
        .iter()
        .filter(|f| from.contains(&f.0))
        .map(|f| first + f.1.start..first + f.1.end)
        .collect();
    for _ in 0..steps {
        let mut next = Vec::new();
        for at in step
            .into_iter()
            .flat_map(|r| (r.start..r.end / 8 * 8).step_by(8))
        {
            // SAFETY: a word of the runtime or of a live allocation, which `made` filled first.
            let to = unsafe { (at as *const usize).read_volatile() };
            if let Some((block, size)) = block_of(live, to)
                && block != first
                && blocks.insert(block)
            {
                next.push(block..block + size);
            }
        }
        step = next;
    }
    blocks
}

/// The tables of the heap and of `caches`. An old address in one of them can lead to a block of another field:
/// what such a field itself points to is not left out, nor are the root slots (`shared`) and the FunctionInfos
/// (`builtins`), 2 steps away.
fn tables_left_out(
    rt: &Runtime,
    live: &Live,
    fields: &[Field],
    caches: &[&str],
) -> BTreeSet<usize> {
    let blocks = |from: &[&str], steps| blocks_of(rt, live, fields, from, steps);
    let names = fields.iter().map(|f| f.0);
    let others: Vec<&str> = names
        .filter(|f| *f != "heap" && !caches.contains(f))
        .collect();
    let mut tables = blocks(caches, 3);
    tables.extend(blocks(&["heap"], 1));
    for kept in [blocks(&others, 1), blocks(&["shared", "builtins"], 2)] {
        tables.retain(|b| !kept.contains(b));
    }
    tables.extend(blocks(caches, 1));
    tables
}

/// The words of `rt` and `cx` and of every allocation of `live` that they lead to, by their place:
/// `field+offset`, then `>+offset` for each step. Not those of the field `heap`, and not the caches. Their
/// tables have no place at all: a word that nobody wrote can hold an old address, and it must not lead to a
/// table that differs for a good reason. (Of the heap only its own tables: its root sources lead to others.)
pub(crate) fn words_of(
    rt: &Runtime,
    cx: Option<&Cx>,
    live: &Live,
    fields: &[Field],
    caches: &[&str],
) -> BTreeMap<String, Word> {
    let left_out = tables_left_out(rt, live, fields, caches);
    let cage = rt.heap.cage_base();
    let first = core::ptr::from_ref(rt).addr();
    let mut names = BTreeMap::from([(first, "Runtime".to_string())]);
    let cx = cx.map(|cx| {
        let addr = core::ptr::from_ref(cx).addr();
        names.insert(addr, "Cx".to_string());
        addr
    });
    let mut words = BTreeMap::new();
    let mut walk = |root: usize, root_size: usize| {
        let mut todo = VecDeque::from([(root, root_size)]);
        while let Some((from, size)) = todo.pop_front() {
            for at in (0..size / 8 * 8).step_by(8) {
                let field = fields.iter().find(|f| from == first && f.1.contains(&at));
                let place = match field {
                    Some((name, _)) if *name == "heap" || caches.contains(name) => continue,
                    Some((name, bytes)) => format!("{name}+{:#x}", at - bytes.start),
                    None => format!("{}>+{at:#x}", names[&from]),
                };
                // SAFETY: a word of the runtime or of a live allocation, which `made` filled first.
                let w = unsafe { ((from + at) as *const u64).read_volatile() };
                let to = w as usize;
                let word = if let Some((block, size)) = block_of(live, to) {
                    if left_out.contains(&block) {
                        continue;
                    }
                    let name = names.entry(block).or_insert_with(|| {
                        todo.push_back((block, size));
                        place.clone()
                    });
                    Word::Rust(name.clone(), to - block)
                } else if (cage..cage + shape::CAGE_ALIGN).contains(&to) {
                    Word::Cell(to - cage)
                } else {
                    Word::Bits(w)
                };
                words.insert(place, word);
            }
        }
    };
    // Walk `Runtime` to completion before `Cx`, so a direct pointer in `Cx` (e.g. `CX_ROOTS`)
    // never claims and renames an allocation that `Runtime` reaches at a greater depth.
    walk(first, size_of::<Runtime>());
    if let Some(cx) = cx {
        walk(cx, size_of::<Cx>());
    }
    words
}

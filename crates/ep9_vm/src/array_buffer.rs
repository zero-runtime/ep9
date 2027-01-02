//! ArrayBuffer and SharedArrayBuffer data (ECMA-262 §25.1, §25.2; TypedArray TA-1 TA-VM,
//! design `docs/plan/notes/typedarray-design.md` §2.2, §2.3, §5): the slots of a buffer, the
//! BYTES cell, the off-heap stores and the isolate [`BufferTable`], and the byte access that
//! the views (`typed_array.rs`), the DataView and the Atomics share.
//!
//! ```text
//! ArrayBuffer / SAB (SLOT_OBJECT, ObjectClass 5 / 36)       Runtime.buffers: BufferTable (Rust memory)
//!   slot 0 store: BYTES cell | int32 entry | undefined     entries[i]: owner (weak), store, views (weak)
//!   slot 1 byteLength  2 maxByteLength (undefined: fixed)      store: Resizable(Reservation) | Shared(Arc)
//!   slot 3 detach key  4 flags (int32)                     one weak source (every GC kind):
//!   slot 5 its own entry index (int32)                       owner dead -> remove its external bytes,
//! DataView (SLOT_OBJECT, ObjectClass 37)                       free the entry (the store is dropped
//!   slot 4 its own entry index (int32; no store, no views)     after the GC); else drop dead views
//!
//!   BYTES (kind 85): +8 byte length, +16 bytes (zeroed)
//! ```
//!
//! | Buffer | Store | Data address | Freed by |
//! |---|---|---|---|
//! | fixed-length ArrayBuffer | a BYTES cell in slot 0 (on the heap; counts against `max_heap_bytes`) | the cell + 16 | the GC (a dead cell) |
//! | a second ArrayBuffer of the host on those bytes ([`second_buffer`]) | the same BYTES cell | the same | the GC, once neither buffer holds it |
//! | zero-length or detached ArrayBuffer | none (slot 0 undefined) | null | - |
//! | resizable ArrayBuffer | a [`Reservation`] of the maximum; the committed pages are the heap's external bytes | the reservation base (never moves) | the table's weak source |
//! | SharedArrayBuffer | an `Arc<`[`SharedBlock`]`>` (a reservation, the byte length as an atomic) | the block base | the last `Arc` |
//! | ArrayBuffer on bytes of the host | the address ([`Store::Host`]), flag [`flag::HOST`] | the address | the host, once the buffer is dead (a weak root tells it) |
//! | SharedArrayBuffer on bytes of the host | a [`SharedBlock`] on them ([`Bytes::Host`]) | the address | the host: the last `Arc` calls it |
//!
//! Rules:
//! - **GC (plan rule 8).** Rust memory holds a buffer and its views only weakly, in the
//!   table, which one weak source sweeps in every GC kind (minor too). The table is indexed by
//!   the int32 in slot 5 (a DataView: slot 4), never by an address (H12).
//! - **The brand (TA-1 fixer r3; Codex TA-1 r1 finding 1).** Every buffer and DataView that
//!   this file makes (an engine object) owns one table entry from birth: the maker inserts it
//!   right after the allocation (no GC point between them), and only `BufferTable::insert`
//!   sets an owner. [`buffer_class`] and [`is_data_view`] test that the entry that the table
//!   slot names has the object as its owner, so an object of these classes that the generic
//!   slot API makes (any slot count, any slot values) is not a buffer or a DataView here: a
//!   TypeError. The weak source frees a dead owner's entry in the GC that finds it dead, before
//!   the sweep can give its address again, so a new object never finds itself the owner of an
//!   old entry.
//! - **External bytes (needs N1).** A new off-heap store: the buffer is made and held in a Rust
//!   local first, then `Heap::add_external_bytes` (a GC point) runs with no borrow of the table,
//!   and only after `Ok` the store goes into the table; on `Err` the store is dropped. The weak
//!   source calls `Heap::remove_external_bytes` for a dead buffer's bytes (it takes no heap
//!   borrow). A dead store is dropped (unmapped) at the next table call, after the GC.
//! - **Detach (TA-D5, design §5.2).** Every live view of the buffer gets a null data word; a
//!   TYPED_FIXED view also gets length 0 and a fixed DataView byte length 0. A TYPED_VARIABLE
//!   view keeps its length field (its bound reads the buffer's byte length, 0 once detached).
//!   Then the buffer is flagged detached, its byte length is 0, and the store goes.
//! - **Resize.** A resizable store keeps its base, so the views keep their data word; the bytes
//!   from the byte length to the committed end are always 0 (a shrink zeroes them), so a later
//!   grow reads zeros.
//! - **Bytes of a host (HH-17).** They have a fixed length and any alignment. A transfer copies them. A view needs
//!   aligned elements, so `typed_array::new_view` refuses one whose first element is not aligned; a DataView
//!   needs none. [`fixed_facts`] takes only buffers with no flag, so each short way for a BYTES cell leaves
//!   such a buffer alone.
//! - **Shared bytes (TA-D11; TA-4 TA-SHARED-MIXED-WIDTH, V13-D8).** Every access to SAB bytes goes
//!   through `ep9_platform::shared_mem` (inline asm outside the Rust model; Rust atomics under
//!   Miri): a racy access of the element width for a TypedArray, racy bytes for a DataView
//!   (TA-ORCH-13, [`IsTypedArray`]), a racy copy, SeqCst Atomics. So two widths on the same
//!   bytes are no mixed-size access in the Rust model.
//! - **Caps (design §2.3, est.).** A `maxByteLength` above [`MAX_RESERVATION`] is a RangeError;
//!   a fixed buffer above `max_heap_bytes` or that the heap cannot allocate is a RangeError
//!   (CreateByteDataBlock).
//! - **Policy (M-R9).** Nothing here reads `ExecPolicy`, `ExecOptions` or the code set.

use core::alloc::Layout;
use core::cell::{Cell, RefCell, UnsafeCell};
use core::ptr::NonNull;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ep9_heap::{CellKind, CellPtr, CellSize, Heap, KindId, Tracer};
use ep9_platform::shared_mem;
use ep9_platform::va::{Reservation, allocation_granularity, page_size};
use ep9_platform::waiters;

use crate::abi::ObjectClass;
use crate::abi::ready;
use crate::external_ref::ExternalRef;
use crate::frame::{UNDEFINED, int32_bits, int32_of};
use crate::kinds;
use crate::layout;
use crate::object::{self, cell, elems, init, obj, rd, rd_i32, slot_obj, wr};
use crate::runtime::{Runtime, val};
use crate::shape;

/// The internal slots of an ArrayBuffer or a SharedArrayBuffer (design §2.2).
pub(crate) mod slot {
    /// The store: a BYTES cell, the int32 entry index of an off-heap store, or undefined (no
    /// bytes: zero length or detached).
    pub const STORE: usize = 0;
    /// `[[ArrayBufferByteLength]]` (a number; 0 once detached). A SharedArrayBuffer's length
    /// is in its block (it can grow from another isolate); this slot keeps its first length.
    pub const BYTE_LENGTH: usize = 1;
    /// `[[ArrayBufferMaxByteLength]]`: a number, or undefined for a fixed-length buffer.
    pub const MAX_BYTE_LENGTH: usize = 2;
    /// `[[ArrayBufferDetachKey]]` (undefined by default).
    pub const DETACH_KEY: usize = 3;
    /// The [`super::flag`] bits (an int32).
    pub const FLAGS: usize = 4;
    /// The int32 index of the buffer's own [`super::BufferTable`] entry: the brand of
    /// [`super::buffer_class`].
    pub const TABLE: usize = 5;
    /// The slot count.
    pub const COUNT: usize = 6;
}

/// The bits of [`slot::FLAGS`].
pub(crate) mod flag {
    /// The buffer is detached (IsDetachedBuffer).
    pub const DETACHED: i32 = 1;
    /// A resizable ArrayBuffer or a growable SharedArrayBuffer (not IsFixedLengthArrayBuffer).
    pub const RESIZABLE: i32 = 2;
    /// The bytes belong to the host ([`super::allocate_on`]).
    pub const HOST: i32 = 4;
}

/// The internal slots of a DataView (design §2.2; ObjectClass 37).
pub(crate) mod dv_slot {
    /// `[[ViewedArrayBuffer]]`.
    pub const BUFFER: usize = 0;
    /// `[[ByteOffset]]` (a number).
    pub const BYTE_OFFSET: usize = 1;
    /// `[[ByteLength]]`: a number, or the int32 -1 (`layout::VIEW_LENGTH_AUTO`) for auto.
    pub const BYTE_LENGTH: usize = 2;
    /// The data address (an `ExternalRef<u8>` native word): the store base + the byte offset,
    /// null when detached (the H25 inventory).
    pub const DATA: usize = 3;
    /// The int32 index of the DataView's own [`super::BufferTable`] entry (no store, no
    /// views): the brand of [`super::is_data_view`].
    pub const TABLE: usize = 4;
    /// The slot count.
    pub const COUNT: usize = 5;
}

/// The largest `maxByteLength` of a resizable or growable buffer (design §2.3, est.: a T0
/// tuning fact, not a rule for other tiers): 2^32 bytes of address space are reserved at most.
pub(crate) const MAX_RESERVATION: u64 = 1 << 32;

/// Why a buffer operation failed: the caller throws the error of that kind with the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Fail {
    Type(&'static str),
    Range(&'static str),
    /// A RangeError whose text has a number or a class in it.
    RangeOf(String),
}

pub(crate) type BufResult<T> = Result<T, Fail>;

// ---- the BYTES cell (kind 85) --------------------------------------------------------------

/// The byte length of a BYTES cell (+8, a number Value).
fn bytes_len(c: CellPtr) -> usize {
    val(rd(c, layout::BYTES_LENGTH as usize))
        .as_number()
        .expect("a BYTES length") as usize
}

fn bytes_size(c: CellPtr) -> usize {
    layout::BYTES_DATA as usize + bytes_len(c).next_multiple_of(8)
}

/// The bytes are not Values: the GC visits nothing (as ELEMENTS_DOUBLE).
fn trace_bytes(_c: CellPtr, _t: &mut Tracer<'_>) {}

/// Registers the BYTES kind (85). `object::register_kinds` calls it.
pub(crate) fn register_kind(heap: &Heap) {
    heap.register_kind(
        kinds::BYTES,
        CellKind {
            name: "bytes",
            size: CellSize::Dynamic(bytes_size),
            trace: trace_bytes,
        },
    )
    .expect("register BYTES");
}

/// Inline TLAB-first `Heap::alloc_unfilled` with a cold OOM abort (same panic text as
/// `Runtime::alloc_unfilled`), avoiding out-of-line wrapper calls on hot TypedArray / buffer
/// allocation paths. GC point.
///
/// # Safety
/// As [`Heap::alloc_unfilled`].
#[inline(always)]
unsafe fn alloc_unfilled_fast(rt: &Runtime, kind: KindId, size: usize) -> CellPtr {
    // SAFETY: caller contract.
    match unsafe { rt.heap.alloc_unfilled(kind, size) } {
        Ok(c) => c,
        Err(e) => alloc_unfilled_failed(e),
    }
}

#[cold]
#[inline(never)]
fn alloc_unfilled_failed(e: ep9_heap::AllocError) -> ! {
    match e {
        ep9_heap::AllocError::OutOfMemory => panic!("ep9: heap limit reached"),
        e => panic!("ep9: heap allocation failed: {e:?}"),
    }
}

/// Largest BYTES payload that fits in a small heap cell (`<= MAX_SMALL_SIZE`).
const SMALL_BYTES: usize = ep9_heap::layout::MAX_SMALL_SIZE - layout::BYTES_DATA as usize;

/// A new BYTES cell of `len` zero bytes, or `None` if the heap cannot give it. GC point.
#[inline(always)]
fn new_bytes(rt: &Runtime, len: usize) -> Option<u64> {
    const START: usize = layout::BYTES_DATA as usize;
    if len <= SMALL_BYTES {
        let aligned = (len + 7) & !7;
        let size = START + aligned;
        // SAFETY: we write BYTES_LENGTH (+8) and zero [START, size) before any GC point.
        let c = unsafe { rt.heap.alloc_unfilled(kinds::BYTES, size) }.ok()?;
        init(c, layout::BYTES_LENGTH as usize, index_value(len as u64));
        // SAFETY: `c` is a fresh live BYTES cell of `size` bytes; [START, size) holds raw
        // bytes (no Value) and `aligned` is a multiple of 8 bytes. `c + START` is 8B-aligned.
        unsafe {
            let dst = c.field::<u8>(START);
            if aligned == 64 {
                dst.cast::<[u64; 8]>().write([0u64; 8]);
            } else if aligned <= 256 {
                let mut p = dst.cast::<u64>();
                let mut words = aligned >> 3;
                while words >= 2 {
                    p.write(0);
                    p.add(1).write(0);
                    p = p.add(2);
                    words -= 2;
                }
                if words != 0 {
                    p.write(0);
                }
            } else {
                dst.write_bytes(0, aligned);
            }
        }
        return Some(c.to_value().to_bits());
    }
    new_bytes_large(rt, len)
}

/// [`new_bytes`] for cells above `MAX_SMALL_SIZE` (large-object space). GC point.
#[cold]
#[inline(never)]
fn new_bytes_large(rt: &Runtime, len: usize) -> Option<u64> {
    if len as u64 > rt.heap.max_heap_bytes() as u64 {
        return None;
    }
    let size = (layout::BYTES_DATA as usize).checked_add(len.checked_next_multiple_of(8)?)?;
    let c = rt.heap.alloc_zeroed(kinds::BYTES, size).ok()?;
    init(c, layout::BYTES_LENGTH as usize, index_value(len as u64));
    Some(c.to_value().to_bits())
}

/// A new BYTES cell with the bytes of `data`, or `None` if the heap cannot give it: `new_bytes` with no
/// zeros written before the bytes. GC point.
fn new_bytes_with(rt: &Runtime, data: &[u8]) -> Option<u64> {
    let len = data.len();
    if len as u64 > rt.heap.max_heap_bytes() as u64 {
        return None;
    }
    let start = layout::BYTES_DATA as usize;
    let size = start.checked_add(len.checked_next_multiple_of(8)?)?;
    // SAFETY: each word is written below, with no GC point before.
    let c = unsafe { rt.heap.alloc_unfilled(kinds::BYTES, size) }.ok()?;
    init(c, layout::BYTES_LENGTH as usize, index_value(len as u64));
    // SAFETY: `c` is the new live BYTES cell of `size` bytes; [16, size) holds no Value, and no slice of
    // a caller lies in a new cell. `len` and the zeros behind it (less than a word) end at `size`.
    unsafe {
        let to = c.field::<u8>(start);
        core::ptr::copy_nonoverlapping(data.as_ptr(), to, len);
        core::ptr::write_bytes(to.add(len), 0, size - start - len);
    }
    Some(c.to_value().to_bits())
}

/// The address of byte 0 of the BYTES cell `b`.
fn bytes_data(b: u64) -> *mut u8 {
    debug_assert_eq!(kinds::cell_kind(b), kinds::BYTES.get());
    // SAFETY: `b` is a live BYTES cell; +16 is its first data byte.
    unsafe { cell(b).field::<u8>(layout::BYTES_DATA as usize) }
}

// ---- the off-heap stores and the BufferTable ----------------------------------------------

/// The largest fixed-length SharedArrayBuffer kept inline inside [`SharedBlock`].
const INLINE_SHARED: usize = 64;

/// The largest fixed-length SharedArrayBuffer backed by the process heap allocator (`alloc_zeroed`);
/// larger fixed SharedArrayBuffers use demand-paged OS virtual memory (`Bytes::FixedVa`) so
/// untouched pages are never eagerly faulted in.
const HEAP_SHARED_MAX: usize = 64 << 10;

/// Required alignment of a SharedArrayBuffer backing store: 8 bytes covers every TypedArray
/// and `Atomics` width (up to 64-bit `BigInt64Array`/`Float64Array`).
const SHARED_ALIGN: usize = 8;

/// Zeroed inline bytes of a fixed-length SharedArrayBuffer (`1..=INLINE_SHARED` bytes),
/// 8-byte aligned and stored directly inside `Arc<SharedBlock>` with zero syscalls.
#[repr(C, align(8))]
struct InlineShared(UnsafeCell<[u8; INLINE_SHARED]>);

impl InlineShared {
    #[inline(always)]
    const fn zeroed() -> Self {
        Self(UnsafeCell::new([0u8; INLINE_SHARED]))
    }

    #[inline(always)]
    fn as_ptr(&self) -> *mut u8 {
        self.0.get().cast::<u8>()
    }
}

// SAFETY: Every read and write to shared bytes goes through `ep9_platform::shared_mem`
// (inline asm outside the Rust memory model, or Rust atomics under Miri); no `&[u8]` or
// `&mut [u8]` reference is ever created over these bytes after construction.
unsafe impl Sync for InlineShared {}

/// Zeroed heap bytes of a fixed-length SharedArrayBuffer larger than [`INLINE_SHARED`] bytes,
/// 8-byte aligned for every TypedArray and `Atomics` element width.
struct HeapShared {
    ptr: NonNull<u8>,
    layout: Layout,
}

impl HeapShared {
    fn new_zeroed(len: usize) -> Option<Self> {
        debug_assert!(len > INLINE_SHARED);
        let layout = Layout::from_size_align(len, SHARED_ALIGN).ok()?;
        // SAFETY: `layout.size() == len > 0`.
        let ptr = NonNull::new(unsafe { std::alloc::alloc_zeroed(layout) })?;
        Some(Self { ptr, layout })
    }
}

// SAFETY: `HeapShared` exclusively owns the allocation at `ptr` and frees it on `Drop` when
// the last `Arc<SharedBlock>` drops. All accesses go through `ep9_platform::shared_mem`.
unsafe impl Send for HeapShared {}
// SAFETY: Every read and write to shared bytes goes through `ep9_platform::shared_mem` (inline
// asm outside the Rust memory model, or Rust atomics under Miri), so concurrent access from
// multiple threads via `Arc<SharedBlock>` introduces no Rust data race.
unsafe impl Sync for HeapShared {}

impl Drop for HeapShared {
    fn drop(&mut self) {
        // SAFETY: `ptr` was allocated with `std::alloc::alloc_zeroed(self.layout)` with size > 0.
        unsafe { std::alloc::dealloc(self.ptr.as_ptr(), self.layout) };
    }
}

/// The bytes of a SharedArrayBuffer (§25.2): inline or heap-allocated for fixed-length SABs
/// (zero syscalls, 8-byte aligned), reserved VA committed on demand for growable SABs, shared
/// through an `Arc` by every isolate that holds the SAB (TA-D11). A growable SAB's byte length
/// is read and written with order seq-cst.
#[derive(Debug)]
pub(crate) struct SharedBlock {
    mem: Bytes,
    len: AtomicUsize,
    /// A number no other block of the process gets (the waiter-list key of TA-ATOMICS).
    serial: u64,
}

/// Where the bytes of a [`SharedBlock`] are.
enum Bytes {
    /// A fixed-length zero-byte SharedArrayBuffer (no backing store).
    Empty,
    /// A fixed-length SharedArrayBuffer of `1..=INLINE_SHARED` bytes, inline in the `Arc`.
    Inline(InlineShared),
    /// A fixed-length SharedArrayBuffer of `INLINE_SHARED + 1..=HEAP_SHARED_MAX` bytes on the heap.
    Heap(HeapShared),
    /// A large fixed-length SharedArrayBuffer (`> HEAP_SHARED_MAX` bytes): demand-paged OS VA,
    /// no `Mutex` needed because the length never changes.
    FixedVa(Reservation),
    /// A growable SharedArrayBuffer: VA reserved to `max`, committed bytes guarded by the lock.
    Growable {
        mem: Reservation,
        max: usize,
        committed: Mutex<usize>,
    },
    /// They belong to a host: their address, and what it does after the last use, on any thread.
    Host(usize, Mutex<Option<HostEnd>>),
}

/// What a host does when nobody uses its bytes any more.
pub(crate) type HostEnd = Box<dyn FnOnce() + Send>;

impl core::fmt::Debug for Bytes {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Bytes::Empty => f.write_str("Empty"),
            Bytes::Inline(_) => f.write_str("Inline"),
            Bytes::Heap(h) => f.debug_tuple("Heap").field(&h.layout.size()).finish(),
            Bytes::FixedVa(mem) => f.debug_tuple("FixedVa").field(mem).finish(),
            Bytes::Growable { mem, max, .. } => f
                .debug_struct("Growable")
                .field("mem", mem)
                .field("max", max)
                .finish(),
            Bytes::Host(..) => f.write_str("Host"),
        }
    }
}

impl Drop for Bytes {
    fn drop(&mut self) {
        if let Bytes::Host(_, end) = self
            && let Some(end) = end.get_mut().unwrap_or_else(PoisonError::into_inner).take()
        {
            end();
        }
    }
}

/// The next [`SharedBlock::serial`].
static NEXT_SERIAL: AtomicU64 = AtomicU64::new(1);

impl SharedBlock {
    /// The byte length (seq-cst for growable blocks; relaxed for fixed blocks whose length
    /// never changes after publication through `Arc`).
    #[inline]
    pub(crate) fn byte_length(&self) -> usize {
        if matches!(self.mem, Bytes::Growable { .. }) {
            self.len.load(Ordering::SeqCst)
        } else {
            self.len.load(Ordering::Relaxed)
        }
    }

    /// The maximum byte length of a growable block, else `None`.
    #[inline]
    fn max(&self) -> Option<usize> {
        match &self.mem {
            Bytes::Growable { max, .. } => Some(*max),
            _ => None,
        }
    }

    /// The external bytes to account for when an isolate holds this block.
    fn committed_bytes(&self) -> usize {
        match &self.mem {
            Bytes::Empty => 0,
            Bytes::Inline(_) | Bytes::Heap(_) | Bytes::Host(..) => self.len.load(Ordering::Relaxed),
            Bytes::FixedVa(_) => self
                .len
                .load(Ordering::Relaxed)
                .next_multiple_of(page_size()),
            Bytes::Growable { committed, .. } => {
                *committed.lock().unwrap_or_else(PoisonError::into_inner)
            }
        }
    }

    /// The process-wide serial number of the block (never an address).
    pub(crate) fn serial(&self) -> u64 {
        self.serial
    }

    #[inline]
    fn base(&self) -> *mut u8 {
        match &self.mem {
            Bytes::Empty => core::ptr::null_mut(),
            Bytes::Inline(buf) => buf.as_ptr(),
            Bytes::Heap(h) => h.ptr.as_ptr(),
            Bytes::FixedVa(mem) | Bytes::Growable { mem, .. } => {
                core::ptr::with_exposed_provenance_mut(mem.base())
            }
            Bytes::Host(at, _) => core::ptr::with_exposed_provenance_mut(*at),
        }
    }
}

/// An off-heap store of the table.
#[derive(Debug)]
enum Store {
    /// A resizable ArrayBuffer: the reservation and its committed bytes.
    Resizable { mem: Reservation, committed: usize },
    /// A SharedArrayBuffer's block.
    Shared(Arc<SharedBlock>),
    /// An ArrayBuffer on bytes of the host: their address.
    Host(usize),
}

impl Store {
    fn base(&self) -> *mut u8 {
        match self {
            Store::Resizable { mem, .. } => core::ptr::with_exposed_provenance_mut(mem.base()),
            Store::Shared(b) => b.base(),
            Store::Host(at) => core::ptr::with_exposed_provenance_mut(*at),
        }
    }
}

/// One table entry: a buffer (held weakly), its off-heap store and its views (held weakly). Most
/// buffers have their bytes in a BYTES cell and at most one view: 3 words for each of them, and the rest
/// in memory of its own ([`More`]), since each `new Uint8Array(n)` makes an entry and each GC reads all.
#[derive(Debug)]
struct Entry {
    /// The buffer's Value bits; UNDEFINED for a free entry.
    owner: u64,
    /// The first of the live views (TypedArrays and DataViews) on the buffer, as of the last GC plus
    /// the ones made since; UNDEFINED: none, and then `more` has none. Not a cache: the list never
    /// refuses work (design §5.1).
    first: u64,
    more: Option<Box<More>>,
}

/// What few buffers have.
#[derive(Debug)]
struct More {
    /// The views after the first one: the next few in their place (UNDEFINED: none, and no view comes
    /// after it), so that a buffer with some views needs one block of memory.
    near: [u64; NEAR],
    far: Vec<u64>,
    store: Option<Store>,
    /// The external bytes this entry reported to the heap (`Heap::add_external_bytes`).
    external: usize,
}

const NEAR: usize = 3;

impl Entry {
    #[cfg(test)]
    const FREE: Entry = Entry {
        owner: UNDEFINED,
        first: UNDEFINED,
        more: None,
    };

    fn store(&self) -> Option<&Store> {
        self.more.as_ref()?.store.as_ref()
    }

    fn more(&mut self) -> &mut More {
        self.more.get_or_insert_with(|| {
            Box::new(More {
                near: [UNDEFINED; NEAR],
                far: Vec::new(),
                store: None,
                external: 0,
            })
        })
    }

    #[inline(always)]
    fn push_view(&mut self, v: u64) {
        if self.first == UNDEFINED {
            self.first = v;
            return;
        }
        let more = self.more();
        // `retain_views` packs `far` back into `first` and `near` before leaving anything in
        // `far`, so a non-empty `far` means every `near` slot is occupied.
        if !more.far.is_empty() {
            more.far.push(v);
            return;
        }
        if more.near[0] == UNDEFINED {
            more.near[0] = v;
        } else if more.near[1] == UNDEFINED {
            more.near[1] = v;
        } else if more.near[2] == UNDEFINED {
            more.near[2] = v;
        } else {
            more.far.push(v);
        }
    }

    /// Keeps the views with `keep`, in their order.
    fn retain_views(&mut self, keep: impl Fn(u64) -> bool) {
        let keep = |v: u64| v != UNDEFINED && keep(v);
        let Some(more) = &mut self.more else {
            if !keep(self.first) {
                self.first = UNDEFINED;
            }
            return;
        };
        more.far.retain(|&v| keep(v));
        // The places before `far`, filled again from the front.
        let [a, b, c] = more.near;
        let mut places = [self.first, a, b, c];
        let mut n = 0;
        for i in 0..places.len() {
            if keep(places[i]) {
                places[n] = places[i];
                n += 1;
            }
        }
        let free = (places.len() - n).min(more.far.len());
        for v in more.far.drain(..free) {
            places[n] = v;
            n += 1;
        }
        places[n..].fill(UNDEFINED);
        self.first = places[0];
        more.near.copy_from_slice(&places[1..]);
    }

    fn views(&self) -> impl Iterator<Item = u64> + '_ {
        let more = self.more.iter().flat_map(|m| m.near.iter().chain(&m.far));
        let all = core::iter::once(&self.first).chain(more);
        all.copied().filter(|&v| v != UNDEFINED)
    }

    /// Takes the views out.
    fn take_views(&mut self) -> Vec<u64> {
        let views = self.views().collect();
        self.first = UNDEFINED;
        if let Some(more) = &mut self.more {
            more.near = [UNDEFINED; NEAR];
            more.far = Vec::new();
        }
        views
    }

    /// Takes the store and the count of its external bytes out.
    fn take_store(&mut self) -> (Option<Store>, usize) {
        match &mut self.more {
            Some(more) => (more.store.take(), core::mem::take(&mut more.external)),
            None => (None, 0),
        }
    }
}

/// Most recycled `Box<More>` allocations kept in [`Table::spare_more`].
const SPARE_MORE_CAP: usize = 256;

#[derive(Debug, Default)]
struct Table {
    entries: Vec<Entry>,
    free: Vec<u32>,
    /// The stores of dead buffers: dropped (unmapped) at the next table call, after the GC.
    dead: Vec<Store>,
    /// Recycled `Box<More>` blocks from dead off-heap buffers (avoids malloc/free churn on SABs).
    #[allow(clippy::vec_box)]
    spare_more: Vec<Box<More>>,
}

/// Verified per-element-type species guard for `Cx::typed_species_is_intrinsic` (`abi/typed_bulk.rs`),
/// cleared on every GC inside [`BufferTable`]'s weak source (holds no strong root).
#[derive(Clone, Copy)]
pub(crate) struct SpeciesCache {
    /// Current realm (`rt.root(Root::Realm)`); `0` marks an empty slot.
    pub realm: u64,
    /// Packed `(ctor_id, proto_id, species_id)` for a single compare.
    pub ids: u64,
    /// Verified raw `ShapeId` of the view (`!is_dictionary && count == 0 && proto == intrinsic(proto_id)`).
    pub view_sid: u32,
    /// Verified raw `ShapeId` of `proto`, `ctor`, and `%TypedArray%` (`base`).
    pub proto_sid: u32,
    pub ctor_sid: u32,
    pub base_sid: u32,
    /// Slot location of `proto.constructor` (verified data property): `(off << 1) | in_slots`.
    pub proto_ctor_place: u32,
    /// Slot location of `base[@@species]` (verified accessor property): `(off << 1) | in_slots`.
    pub base_species_place: u32,
    /// Verified prototype, constructor, `%TypedArray%`, and immutable `ACCESSOR_PAIR` cells.
    pub proto: u64,
    pub ctor: u64,
    pub base: u64,
    pub species_pair: u64,
}

impl SpeciesCache {
    pub(crate) const EMPTY: Self = Self {
        realm: 0,
        ids: 0,
        view_sid: 0,
        proto_sid: 0,
        ctor_sid: 0,
        base_sid: 0,
        proto_ctor_place: 0,
        base_species_place: 0,
        proto: 0,
        ctor: 0,
        base: 0,
        species_pair: 0,
    };
}

/// Cached `(buf_proto, view_proto) -> (buf_shape, view_shape)` per element type for
/// [`allocate_typed_array`], cleared on every GC (holds no strong root).
#[derive(Clone, Copy)]
struct AllocShapes {
    buf_proto: u64,
    view_proto: u64,
    buf_shape: u64,
    view_shape: u64,
}

impl AllocShapes {
    const EMPTY: Self = Self {
        buf_proto: 0,
        view_proto: 0,
        buf_shape: 0,
        view_shape: 0,
    };
}

/// Per-element-type [`SpeciesCache`] and [`AllocShapes`] arrays cleared on every GC.
/// Isolate-thread-only (`Rc` is `!Send + !Sync`); `UnsafeCell` avoids copying the 72-byte
/// `SpeciesCache` by value on every `subarray` / `slice` lookup.
pub(crate) struct SpeciesSlots {
    pub any: Cell<bool>,
    pub slots: UnsafeCell<[SpeciesCache; kinds::VIEW_KINDS as usize]>,
    alloc_any: Cell<bool>,
    alloc: UnsafeCell<[AllocShapes; kinds::VIEW_KINDS as usize]>,
}

impl SpeciesSlots {
    fn new() -> Self {
        Self {
            any: Cell::new(false),
            slots: UnsafeCell::new([SpeciesCache::EMPTY; kinds::VIEW_KINDS as usize]),
            alloc_any: Cell::new(false),
            alloc: UnsafeCell::new([AllocShapes::EMPTY; kinds::VIEW_KINDS as usize]),
        }
    }

    #[inline(always)]
    fn clear(&self) {
        if self.any.get() {
            // SAFETY: called inside the GC weak source on the isolate thread; no lookup or
            // slow-path populate holds a reference into `slots` across a GC point.
            unsafe { *self.slots.get() = [SpeciesCache::EMPTY; kinds::VIEW_KINDS as usize] };
            self.any.set(false);
        }
        if self.alloc_any.get() {
            // SAFETY: as above; `allocate_typed_array` copies `(buf_shape, view_shape)` out
            // before any GC point, so no reference into `alloc` lives across GC.
            unsafe { *self.alloc.get() = [AllocShapes::EMPTY; kinds::VIEW_KINDS as usize] };
            self.alloc_any.set(false);
        }
    }
}

/// The isolate's buffer table (`Runtime::buffers`; design §5.1): Rust memory with one weak
/// source. No Value lives here strongly (plan rule 8).
pub(crate) struct BufferTable {
    inner: Rc<RefCell<Table>>,
    /// The isolate's heap, for the weak source's `remove_external_bytes`: set by the first
    /// table call that adds bytes (the `Runtime` is boxed, so the address stays).
    heap: Rc<Cell<*const Heap>>,
    /// True when `inner.dead` is non-empty (lets [`BufferTable::drain_dead`] skip `RefCell::borrow`).
    has_dead: Rc<Cell<bool>>,
    /// Per-element-type species guard cache, cleared on every GC.
    pub(crate) species: Rc<SpeciesSlots>,
}

impl BufferTable {
    /// The empty table of a new isolate; registers its weak source with `heap`.
    pub(crate) fn new(heap: &Heap) -> BufferTable {
        let inner = Rc::new(RefCell::new(Table::default()));
        let hp: Rc<Cell<*const Heap>> = Rc::new(Cell::new(core::ptr::null()));
        let has_dead = Rc::new(Cell::new(false));
        let species = Rc::new(SpeciesSlots::new());
        let table = Rc::clone(&inner);
        let heap_ptr = Rc::clone(&hp);
        let has_dead_weak = Rc::clone(&has_dead);
        let species_weak = Rc::clone(&species);
        heap.add_weak_source(move |w| {
            species_weak.clear();
            let mut t = table
                .try_borrow_mut()
                .expect("the BufferTable is borrowed across a GC point");
            let t = &mut *t;
            // Reverse sweep + trailing trim: dead nursery buffers at the tail shrink `entries`
            // directly without pushing to `free`, keeping the live prefix compact and sequential.
            t.free.clear();
            let mut new_len = t.entries.len();
            for i in (0..t.entries.len()).rev() {
                let e = &mut t.entries[i];
                if e.owner != UNDEFINED {
                    if w.is_live(val(e.owner)) {
                        if e.more.is_none() {
                            if e.first != UNDEFINED && !w.is_live(val(e.first)) {
                                e.first = UNDEFINED;
                            }
                        } else {
                            e.retain_views(|v| w.is_live(val(v)));
                        }
                        continue;
                    }
                    if let Some(mut more) = e.more.take() {
                        let external = core::mem::take(&mut more.external);
                        if external > 0 {
                            let h = heap_ptr.get();
                            assert!(!h.is_null(), "external bytes with no heap");
                            // SAFETY: the heap owns this weak source and runs it only while it is
                            // alive; `h` is the address of the `Runtime`'s heap (boxed, never moved).
                            // `remove_external_bytes` takes no heap borrow, so it may run in a GC.
                            unsafe { &*h }.remove_external_bytes(external);
                        }
                        if let Some(store) = more.store.take() {
                            t.dead.push(store);
                            has_dead_weak.set(true);
                        }
                        if t.spare_more.len() < SPARE_MORE_CAP {
                            more.near = [UNDEFINED; NEAR];
                            more.far.clear();
                            more.far.shrink_to(0);
                            t.spare_more.push(more);
                        }
                    }
                    e.owner = UNDEFINED;
                    e.first = UNDEFINED;
                }
                if i + 1 == new_len {
                    new_len = i;
                } else {
                    t.free.push(i as u32);
                }
            }
            t.entries.truncate(new_len);
        });
        BufferTable {
            inner,
            heap: hp,
            has_dead,
            species,
        }
    }

    /// Drops the stores of buffers that died (outside a GC). Not a GC point.
    #[inline(always)]
    pub(crate) fn drain_dead(&self) {
        if !self.has_dead.get() {
            return;
        }
        self.drain_dead_slow();
    }

    #[cold]
    #[inline(never)]
    fn drain_dead_slow(&self) {
        // Clear the flag and drop the table borrow before dropping stores (a `HostEnd` callback
        // could run on drop).
        self.has_dead.set(false);
        let dead = core::mem::take(&mut self.inner.borrow_mut().dead);
        drop(dead);
    }

    /// A new entry for `owner` (no store, no views); its index. Not a GC point. The only
    /// writer of an owner: its callers are the makers of this file, right after they allocate
    /// `owner`.
    #[inline(always)]
    fn insert(&self, owner: u64) -> i32 {
        self.insert_with_view(owner, UNDEFINED)
    }

    /// [`BufferTable::insert`] with the initial view `first` (`UNDEFINED` for none), in one
    /// borrow. Not a GC point.
    #[inline(always)]
    fn insert_with_view(&self, owner: u64, first: u64) -> i32 {
        let mut t = self.inner.borrow_mut();
        let t = &mut *t;
        let i = match t.free.pop() {
            Some(i) => {
                let e = &mut t.entries[i as usize];
                debug_assert!(e.owner == UNDEFINED && e.more.is_none());
                e.owner = owner;
                e.first = first;
                i as usize
            }
            None => {
                let i = t.entries.len();
                t.entries.push(Entry {
                    owner,
                    first,
                    more: None,
                });
                i
            }
        };
        i32::try_from(i).expect("fewer than 2^31 buffers with a table entry")
    }

    /// Puts `store` and its external byte count into entry `i` (made with no store at its
    /// owner's birth). Not a GC point.
    fn set_store(&self, i: usize, store: Option<Store>, external: usize) {
        let mut t = self.inner.borrow_mut();
        let t = &mut *t;
        let e = &mut t.entries[i];
        let more = match &mut e.more {
            Some(m) => m,
            None => {
                let m = t.spare_more.pop().unwrap_or_else(|| {
                    Box::new(More {
                        near: [UNDEFINED; NEAR],
                        far: Vec::new(),
                        store: None,
                        external: 0,
                    })
                });
                e.more.insert(m)
            }
        };
        debug_assert!(more.store.is_none() && more.external == 0);
        more.store = store;
        more.external = external;
    }

    /// True if entry `i` exists and `o` is its owner (the brand). Not a GC point.
    #[inline(always)]
    pub(crate) fn owns(&self, i: usize, o: u64) -> bool {
        self.inner
            .borrow()
            .entries
            .get(i)
            .is_some_and(|e| e.owner == o)
    }

    /// The number of live entries (tests).
    #[cfg(test)]
    pub(crate) fn live_entries(&self) -> usize {
        self.inner
            .borrow()
            .entries
            .iter()
            .filter(|e| e.owner != UNDEFINED)
            .count()
    }

    /// The views the entry of `buffer` lists (tests).
    #[cfg(test)]
    pub(crate) fn views_of(&self, buffer: u64) -> Vec<u64> {
        match entry_index(buffer) {
            Some(i) => self.inner.borrow().entries[i].views().collect(),
            None => Vec::new(),
        }
    }

    /// The dead stores that wait for the next table call (tests).
    #[cfg(test)]
    pub(crate) fn dead_stores(&self) -> usize {
        self.inner.borrow().dead.len()
    }
}

/// Reports `n` more external bytes (needs N1): a GC point, called with the buffer in a Rust
/// local and no borrow of the table.
fn add_external(rt: &Runtime, n: usize) -> BufResult<()> {
    if n == 0 {
        return Ok(());
    }
    rt.buffers.heap.set(&rt.heap);
    rt.heap
        .add_external_bytes(n)
        .map_err(|_| Fail::Range("Array buffer allocation failed"))
}

// ---- buffers ----------------------------------------------------------------------------------

/// The ObjectClass of `b` if it is an ArrayBuffer or a SharedArrayBuffer made here: it owns
/// the table entry that its slot 5 names (the brand, module doc). `None` for any other value,
/// an object of these classes from the generic slot API included.
#[inline(always)]
pub(crate) fn buffer_class(rt: &Runtime, b: u64) -> Option<ObjectClass> {
    let c = CellPtr::from_value(val(b))?;
    // SAFETY: a cell value the VM holds is live (crate invariant, object.rs).
    if unsafe { c.header() }.kind() != kinds::SLOT_OBJECT.get() {
        return None;
    }
    let class = match rd_i32(c, slot_obj::CLASS) as u16 {
        id if id == ObjectClass::ArrayBuffer.id() => ObjectClass::ArrayBuffer,
        id if id == ObjectClass::SharedArrayBuffer.id() => ObjectClass::SharedArrayBuffer,
        _ => return None,
    };
    let s = CellPtr::from_value(val(rd(c, slot_obj::SLOTS)))?;
    // SAFETY: the slots cell of a SLOT_OBJECT is a live ELEMENTS cell.
    if unsafe { s.header() }.kind() != kinds::ELEMENTS.get()
        || rd_i32(s, elems::CAPACITY) != slot::COUNT as i32
    {
        return None;
    }
    val(rd(s, elems::DATA + 8 * slot::TABLE))
        .as_int32()
        .is_some_and(|i| i >= 0 && rt.buffers.owns(i as usize, b))
        .then_some(class)
}

/// True if `v` is a DataView made here ([`new_data_view`]): it owns the table entry that its
/// slot 4 names (the brand). A DataView reader (TA-2) trusts the slots of `v` only after this.
#[inline(always)]
pub(crate) fn is_data_view(rt: &Runtime, v: u64) -> bool {
    branded_slots(rt, v, ObjectClass::DataView).is_some()
}

/// True if `o` is a buffer or a DataView made here (an engine object; any value).
pub(crate) fn is_engine_object(rt: &Runtime, o: u64) -> bool {
    buffer_class(rt, o).is_some() || is_data_view(rt, o)
}

/// The pre-filter of the `object::slot_set` choke: true if a SLOT_OBJECT with `count` slots
/// and class id `class` can be an engine object (the slot count of a buffer or a DataView,
/// and one of their classes). One compare for most objects.
#[inline(always)]
pub(crate) fn may_be_engine_object(count: usize, class: i32) -> bool {
    const AB: i32 = ObjectClass::ArrayBuffer.id() as i32;
    const SAB: i32 = ObjectClass::SharedArrayBuffer.id() as i32;
    const DV: i32 = ObjectClass::DataView.id() as i32;
    (count == slot::COUNT || count == dv_slot::COUNT) && matches!(class, AB | SAB | DV)
}

/// The brand test of the `object::slot_set` choke (cold: only a SLOT_OBJECT that passed
/// [`may_be_engine_object`] comes here): panics if `o` is an engine object. Its slots bound raw
/// memory accesses, so only this file writes them (`object::engine_slot_set`).
#[cold]
#[inline(never)]
pub(crate) fn refuse_engine_write(rt: &Runtime, o: u64, i: usize) {
    if is_engine_object(rt, o) {
        let class = object::slot_class(o)
            .and_then(ObjectClass::from_id)
            .map_or("?", ObjectClass::name);
        panic!("internal slot {i} of an engine {class} belongs to abi/typed.rs");
    }
}

/// The slots cell of `v` if it is an object of `class` (a buffer or a DataView) made here: the test of
/// [`buffer_class`] or [`is_data_view`] with one read of each word. The slot `i` of it is at
/// `elems::DATA + 8 * i`. Not a GC point.
#[inline(always)]
fn branded_slots(rt: &Runtime, v: u64, class: ObjectClass) -> Option<CellPtr> {
    let c = CellPtr::from_value(val(v))?;
    // SAFETY: a cell value the VM holds is live (crate invariant, object.rs).
    if unsafe { c.header() }.kind() != kinds::SLOT_OBJECT.get()
        || rd_i32(c, slot_obj::CLASS) != i32::from(class.id())
    {
        return None;
    }
    let (count, table) = if class.id() == ObjectClass::DataView.id() {
        (dv_slot::COUNT, dv_slot::TABLE)
    } else {
        (slot::COUNT, slot::TABLE)
    };
    // The slots cell of a SLOT_OBJECT is an ELEMENTS cell, or undefined with no slot.
    let s = CellPtr::from_value(val(rd(c, slot_obj::SLOTS)))?;
    // (the count first: an object of this class that an embedder made can have fewer slots)
    if rd_i32(s, elems::CAPACITY) != count as i32 {
        return None;
    }
    val(rd(s, elems::DATA + 8 * table))
        .as_int32()
        .is_some_and(|i| i >= 0 && rt.buffers.owns(i as usize, v))
        .then_some(s)
}

/// True if the buffer `b` (its [`buffer_class`] is `Some`) is a SharedArrayBuffer.
#[inline]
pub(crate) fn is_shared(b: u64) -> bool {
    object::slot_class(b) == Some(ObjectClass::SharedArrayBuffer.id())
}

fn flags(b: u64) -> i32 {
    int32_of(object::slot_get(b, slot::FLAGS))
}

/// IsDetachedBuffer (§25.1.3.4) of the buffer `b`.
#[inline]
pub(crate) fn is_detached(b: u64) -> bool {
    flags(b) & flag::DETACHED != 0
}

/// True unless IsFixedLengthArrayBuffer (§25.1.3.7): a resizable ArrayBuffer or a growable
/// SharedArrayBuffer.
#[inline]
pub(crate) fn is_resizable(b: u64) -> bool {
    flags(b) & flag::RESIZABLE != 0
}

/// The bytes of `b` belong to the host.
pub(crate) fn is_on_host_bytes(b: u64) -> bool {
    flags(b) & flag::HOST != 0
}

fn entry_index(b: u64) -> Option<usize> {
    let i = object::slot_get(b, slot::TABLE);
    (i != UNDEFINED).then(|| int32_of(i) as usize)
}

fn number_slot(b: u64, i: usize) -> u64 {
    val(object::slot_get(b, i))
        .as_number()
        .expect("a number slot") as u64
}

/// ArrayBufferByteLength (§25.1.3.2) with order seq-cst: 0 when detached.
/// A fixed-length SharedArrayBuffer never grows or detaches, so step 1 only reads the atomic
/// length for growable SharedArrayBuffers; every other buffer reads `slot::BYTE_LENGTH`.
#[inline]
pub(crate) fn byte_length(rt: &Runtime, b: u64) -> usize {
    if is_shared(b) && is_resizable(b) {
        let i = entry_index(b).expect("a SharedArrayBuffer has an entry");
        return match rt.buffers.inner.borrow().entries[i].store() {
            Some(Store::Shared(block)) => block.byte_length(),
            _ => panic!("a SharedArrayBuffer without its block"),
        };
    }
    number_slot(b, slot::BYTE_LENGTH) as usize
}

/// `[[ArrayBufferMaxByteLength]]`, or `None` for a fixed-length buffer.
pub(crate) fn max_byte_length(b: u64) -> Option<u64> {
    let m = object::slot_get(b, slot::MAX_BYTE_LENGTH);
    (m != UNDEFINED).then(|| val(m).as_number().expect("a number") as u64)
}

/// The block of the SharedArrayBuffer `b`.
fn shared_block(rt: &Runtime, b: u64) -> Arc<SharedBlock> {
    let i = entry_index(b).expect("a SharedArrayBuffer has an entry");
    match rt.buffers.inner.borrow().entries[i].store() {
        Some(Store::Shared(block)) => Arc::clone(block),
        _ => panic!("a SharedArrayBuffer without its block"),
    }
}

/// The address of byte 0 of the store of `b`; null when it has none (zero length, detached).
pub(crate) fn data_base(rt: &Runtime, b: u64) -> *mut u8 {
    let s = object::slot_get(b, slot::STORE);
    if s == UNDEFINED {
        return core::ptr::null_mut();
    }
    if kinds::cell_kind(s) == kinds::BYTES.get() {
        return bytes_data(s);
    }
    let t = rt.buffers.inner.borrow();
    match t.entries[int32_of(s) as usize].store() {
        Some(st) => st.base(),
        None => core::ptr::null_mut(),
    }
}

/// The class's slots on a new SLOT_OBJECT, with its own table entry (no store yet), byte
/// length, maximum and flags. GC point.
fn new_buffer_object(
    rt: &Runtime,
    proto: u64,
    class: ObjectClass,
    len: u64,
    max: Option<u64>,
) -> u64 {
    let o = object::new_slot_object(rt, proto, class.id(), slot::COUNT);
    // The brand: `o` owns its entry from birth (no GC point since the allocation).
    let i = rt.buffers.insert(o);
    object::engine_slot_set(rt, o, slot::TABLE, int32_bits(i));
    let fl = if max.is_some() { flag::RESIZABLE } else { 0 };
    object::engine_slot_set(rt, o, slot::BYTE_LENGTH, crate::conv::num(len as f64));
    let m = max.map_or(UNDEFINED, |m| crate::conv::num(m as f64));
    object::engine_slot_set(rt, o, slot::MAX_BYTE_LENGTH, m);
    object::engine_slot_set(rt, o, slot::FLAGS, int32_bits(fl));
    o
}

/// The reservation size for a maximum of `max` bytes: a multiple of the allocation
/// granularity, at least one.
fn reservation_size(max: u64) -> usize {
    let g = allocation_granularity();
    (max as usize).max(1).next_multiple_of(g)
}

/// AllocateArrayBuffer (§25.1.3.1) after OrdinaryCreateFromConstructor: a new ArrayBuffer
/// with prototype `proto` and `len` zero bytes; resizable up to `max` with `Some(max)`. GC
/// point.
pub(crate) fn allocate(rt: &Runtime, proto: u64, len: u64, max: Option<u64>) -> BufResult<u64> {
    rt.buffers.drain_dead();
    if let Some(m) = max {
        if len > m {
            return Err(Fail::Range("Invalid array buffer length"));
        }
        if m > MAX_RESERVATION {
            return Err(Fail::Range("Invalid array buffer max length"));
        }
    }
    if usize::try_from(len).is_err() {
        return Err(Fail::Range("Array buffer allocation failed"));
    }
    if max.is_none() {
        return allocate_fixed(rt, proto, len as usize).map(|made| made.0);
    }
    // GC points: `b` lives in a Rust local (CSS).
    let b = new_buffer_object(rt, proto, ObjectClass::ArrayBuffer, len, max);
    match max {
        None => unreachable!("a buffer of a fixed length"),
        Some(m) => {
            let mem = Reservation::reserve(reservation_size(m))
                .map_err(|_| Fail::Range("Array buffer allocation failed"))?;
            let committed = (len as usize).next_multiple_of(page_size());
            if committed > 0 {
                mem.commit(0, committed)
                    .map_err(|_| Fail::Range("Array buffer allocation failed"))?;
            }
            // Needs N1: the add is a GC point, with `b` in a Rust local and no table borrow; on
            // Err `mem` drops here.
            add_external(rt, committed)?;
            let i = entry_index(b).expect("an engine buffer has its entry");
            rt.buffers
                .set_store(i, Some(Store::Resizable { mem, committed }), committed);
            object::engine_slot_set(rt, b, slot::STORE, int32_bits(i as i32));
        }
    }
    Ok(b)
}

/// [`allocate`] of a fixed length for the TypedArray that the caller makes on it next: the buffer, the index
/// of its entry ([`first_view`]) and the address of its byte 0 (null with no byte). GC point.
#[inline]
pub(crate) fn allocate_for_view(
    rt: &Runtime,
    proto: u64,
    len: u64,
) -> BufResult<(u64, usize, *const u8)> {
    rt.buffers.drain_dead();
    let len = usize::try_from(len).map_err(|_| Fail::Range("Array buffer allocation failed"))?;
    allocate_fixed(rt, proto, len)
}

/// [`add_view`] of the first view `v` on the buffer whose entry `i` is new. Not a GC point.
#[inline]
pub(crate) fn first_view(rt: &Runtime, i: usize, v: u64) {
    let first = &mut rt.buffers.inner.borrow_mut().entries[i].first;
    debug_assert!(*first == UNDEFINED);
    *first = v;
}

/// Inline `SLOT_OBJECT` + `ELEMENTS(N)` allocation using [`alloc_unfilled_fast`],
/// writing every word after word0 before any GC point (avoids non-inlined `Runtime::alloc`).
/// GC point: `s` and `v` live in Rust locals (CSS).
#[inline(always)]
fn alloc_slot_object_unfilled<const N: usize>(
    rt: &Runtime,
    s: u64,
    class: u16,
    v: [u64; N],
) -> u64 {
    const { assert!(0 < N && N <= slot_obj::MAX_SLOTS) }
    // SAFETY: every word of `sc` (+8 capacity and N slots) is written below before any GC point.
    let sc = unsafe { alloc_unfilled_fast(rt, kinds::ELEMENTS, elems::DATA + 8 * N) };
    let put = crate::arguments::InitStores::new();
    put.init(sc, elems::CAPACITY, int32_bits(N as i32));
    for (i, w) in v.into_iter().enumerate() {
        put.init(sc, elems::DATA + 8 * i, w);
    }
    let slots = sc.to_value().to_bits();
    // SAFETY: every word of `c` (+8 SLOTS, +16 ELEMENTS, +24 CLASS, +32 SLOTS) is written below
    // before any GC point.
    let c =
        unsafe { alloc_unfilled_fast(rt, kinds::SLOT_OBJECT, obj::FIXED + 8 * slot_obj::FIXED) };
    let o = c.to_value().to_bits();
    debug_assert!(shape::is_shape(s) && shape::object_kind(s) == kinds::SLOT_OBJECT.get());
    let id = rt.heap.shape_id_of(cell(s));
    // SAFETY: `c` is the fresh live cell (flags are 0 = no in-object slots).
    ep9_heap::set_shape(unsafe { c.header() }, id, rt.heap.barrier());
    let put = crate::arguments::InitStores::new();
    put.init(c, obj::SLOTS, UNDEFINED);
    put.init(c, obj::ELEMENTS, UNDEFINED);
    put.init(c, slot_obj::CLASS, int32_bits(i32::from(class)));
    put.init(c, slot_obj::SLOTS, slots);
    o
}

/// Cold fallback for [`allocate_typed_array`] on an `AllocShapes` cache miss: resolves
/// `buf_shape` first, allocates the fallible backing bytes before resolving a possibly fresh
/// `view_shape` (matching `ta::new_of_length` OOM order), and populates the cache. GC point.
#[cold]
#[inline(never)]
fn allocate_typed_array_miss(
    rt: &Runtime,
    buffer_proto: u64,
    view_proto: u64,
    t: u8,
    view_kind: KindId,
    byte_len: usize,
) -> BufResult<(u64, u64, u64)> {
    let ready = ready::of(rt);
    let buf_shape = ready.slot_shape(rt, buffer_proto);
    let bytes_cell = match byte_len {
        0 => UNDEFINED,
        m => new_bytes(rt, m).ok_or(Fail::Range("Array buffer allocation failed"))?,
    };
    let view_shape = ready.view_shape(t, view_proto, || {
        let s = shape::initial_shape(rt, view_proto, view_kind, 0);
        shape::with_elements_kind(rt, s, crate::elements::kind::TYPED_FIXED)
            .expect("a root shape has no property")
    });
    // SAFETY: isolate-thread-only; no GC point follows before the write completes.
    unsafe {
        (*rt.buffers.species.alloc.get())[usize::from(t)] = AllocShapes {
            buf_proto: buffer_proto,
            view_proto,
            buf_shape,
            view_shape,
        };
    }
    rt.buffers.species.alloc_any.set(true);
    Ok((buf_shape, view_shape, bytes_cell))
}

/// The bytes, then the buffer with all its slots. GC point.
fn allocate_fixed(rt: &Runtime, proto: u64, len: usize) -> BufResult<(u64, usize, *const u8)> {
    // Reject impossible lengths before allocating a custom shape, then resolve the shape before
    // committing backing bytes so a near-limit byte request returns RangeError cleanly.
    if len > SMALL_BYTES && len as u64 > rt.heap.max_heap_bytes() as u64 {
        return Err(Fail::Range("Array buffer allocation failed"));
    }
    let class = ObjectClass::ArrayBuffer;
    // GC points: `proto`, `s`, and `bytes` live in Rust locals (CSS).
    let s = ready::of(rt).slot_shape(rt, proto);
    let bytes = match len {
        0 => UNDEFINED,
        n => new_bytes(rt, n).ok_or(Fail::Range("Array buffer allocation failed"))?,
    };
    let mut v = [UNDEFINED; slot::COUNT];
    v[slot::STORE] = bytes;
    v[slot::BYTE_LENGTH] = index_value(len as u64);
    v[slot::FLAGS] = int32_bits(0);
    let b = alloc_slot_object_unfilled(rt, s, class.id(), v);
    // The brand: `b` owns its entry from birth (no GC point since the allocation).
    let i = rt.buffers.insert(b);
    set_table_slot(b, slot::TABLE, i);
    let base = if len == 0 {
        core::ptr::null()
    } else {
        bytes_data(bytes).cast_const()
    };
    Ok((b, i as usize, base))
}

/// Fused AllocateTypedArrayBuffer + TypedArrayCreate (`Cx::new_typed_array_of`,
/// `typed_slice_plain`, `typed_with_plain`): allocates the BYTES cell, fixed ArrayBuffer, and
/// TYPED_FIXED view cell inline with [`alloc_unfilled_fast`], then registers the buffer with its
/// first view in one table borrow. GC point.
pub(crate) fn allocate_typed_array(
    rt: &Runtime,
    buffer_proto: u64,
    view_proto: u64,
    t: u8,
    n: u64,
) -> BufResult<u64> {
    assert!(t < kinds::VIEW_KINDS, "element type {t}");
    let Some(bytes) = n.checked_mul(elem_size(t) as u64) else {
        return Err(Fail::Range("Array buffer allocation failed"));
    };
    let Ok(byte_len) = usize::try_from(bytes) else {
        return Err(Fail::Range("Array buffer allocation failed"));
    };
    // Reject impossible lengths before allocating custom shapes on cache miss, then resolve
    // shapes before committing backing bytes so a near-limit byte request returns RangeError
    // instead of starving a fresh shape page allocation.
    if byte_len > SMALL_BYTES && byte_len as u64 > rt.heap.max_heap_bytes() as u64 {
        return Err(Fail::Range("Array buffer allocation failed"));
    }
    rt.buffers.drain_dead();
    let view_kind = KindId::new(kinds::INT8_VIEW.get() + t).expect("a view kind");
    // GC points below: `buffer_proto`, `view_proto`, `buf_shape`, `view_shape`, `bytes_cell`,
    // `slots`, `b` live in Rust locals (CSS).
    // SAFETY: isolate-thread-only; copies `u64` values out before any GC point.
    let cached = unsafe { (*rt.buffers.species.alloc.get())[usize::from(t)] };
    let (buf_shape, view_shape, bytes_cell) =
        if cached.buf_proto == buffer_proto && cached.view_proto == view_proto {
            let bytes_cell = match byte_len {
                0 => UNDEFINED,
                m => new_bytes(rt, m).ok_or(Fail::Range("Array buffer allocation failed"))?,
            };
            (cached.buf_shape, cached.view_shape, bytes_cell)
        } else {
            allocate_typed_array_miss(rt, buffer_proto, view_proto, t, view_kind, byte_len)?
        };
    // 1. Buffer slots cell (`ELEMENTS(6)`).
    // SAFETY: every word (+8 capacity and 6 slots) is written below before the next GC point.
    let sc = unsafe { alloc_unfilled_fast(rt, kinds::ELEMENTS, elems::DATA + 8 * slot::COUNT) };
    let put = crate::arguments::InitStores::new();
    put.init(sc, elems::CAPACITY, int32_bits(slot::COUNT as i32));
    put.init(sc, elems::DATA + 8 * slot::STORE, bytes_cell);
    put.init(sc, elems::DATA + 8 * slot::BYTE_LENGTH, index_value(bytes));
    put.init(sc, elems::DATA + 8 * slot::MAX_BYTE_LENGTH, UNDEFINED);
    put.init(sc, elems::DATA + 8 * slot::DETACH_KEY, UNDEFINED);
    put.init(sc, elems::DATA + 8 * slot::FLAGS, int32_bits(0));
    put.init(sc, elems::DATA + 8 * slot::TABLE, UNDEFINED);
    let slots = sc.to_value().to_bits();
    // 2. Buffer object (`SLOT_OBJECT`).
    // SAFETY: every word (+8..+40) is written below before the next GC point.
    let bc =
        unsafe { alloc_unfilled_fast(rt, kinds::SLOT_OBJECT, obj::FIXED + 8 * slot_obj::FIXED) };
    let b = bc.to_value().to_bits();
    let buf_id = rt.heap.shape_id_of(cell(buf_shape));
    // SAFETY: `bc` is the fresh live cell (flags are 0 = no in-object slots).
    ep9_heap::set_shape(unsafe { bc.header() }, buf_id, rt.heap.barrier());
    let put = crate::arguments::InitStores::new();
    put.init(bc, obj::SLOTS, UNDEFINED);
    put.init(bc, obj::ELEMENTS, UNDEFINED);
    put.init(
        bc,
        slot_obj::CLASS,
        int32_bits(i32::from(ObjectClass::ArrayBuffer.id())),
    );
    put.init(bc, slot_obj::SLOTS, slots);
    // 3. View object (`TYPED_FIXED`, last GC point); `b` keeps `sc` and `bytes_cell` alive.
    // SAFETY: every word (+8..+56) is written below.
    let vc = unsafe {
        alloc_unfilled_fast(
            rt,
            view_kind,
            obj::FIXED + 8 * crate::typed_array::VIEW_FIXED,
        )
    };
    let o = vc.to_value().to_bits();
    let view_id = rt.heap.shape_id_of(cell(view_shape));
    // SAFETY: `vc` is the fresh live view cell (flags are 0 = VIEW_CAPACITY).
    ep9_heap::set_shape(unsafe { vc.header() }, view_id, rt.heap.barrier());
    let data = if byte_len == 0 {
        core::ptr::null()
    } else {
        bytes_data(bytes_cell).cast_const()
    };
    let put = crate::arguments::InitStores::new();
    put.init(vc, obj::SLOTS, UNDEFINED);
    put.init(vc, obj::ELEMENTS, UNDEFINED);
    put.init(vc, layout::VIEW_BUFFER as usize, b);
    put.init(
        vc,
        layout::VIEW_DATA as usize,
        ExternalRef::new(data).to_word(),
    );
    put.init(vc, layout::VIEW_LENGTH as usize, index_value(n));
    put.init(vc, layout::VIEW_BYTE_OFFSET as usize, int32_bits(0));
    // No GC point from here on: establish `b`'s brand and record its first view in one borrow.
    // `sc` is non-moving and kept live by `b` (`slots`); `wr` with an int32 skips the barrier.
    let i = rt.buffers.insert_with_view(b, o);
    wr(&rt.heap, sc, elems::DATA + 8 * slot::TABLE, int32_bits(i));
    Ok(o)
}

/// Fused [`crate::typed_array::new_part`]: allocates a fixed-length subarray view of `o` on the
/// same buffer inline with [`alloc_unfilled_fast`] and appends it to the buffer's view list
/// without redundant slot-count checks. GC point.
pub(crate) fn new_typed_part(rt: &Runtime, o: u64, from: u64, n: u64) -> Option<u64> {
    // SAFETY: `o` is a live TypedArray cell.
    let id = unsafe { cell(o).header() }.shape_id();
    let s = shape::shape_of(o);
    let len =
        crate::typed_array::fixed_length(o).filter(|_| crate::typed_array::is_fixed_length(o))?;
    let plain = !shape::is_dictionary(s)
        && shape::count(s) == 0
        && shape::is_extensible(s)
        && !shape::is_prototype_object(o);
    if !plain || len == 0 || from.checked_add(n)? > len {
        return None;
    }
    let t = crate::typed_array::element_type(o);
    let b = crate::typed_array::buffer_of(o);
    // A fixed-length view on a growable SharedArrayBuffer must fall back to `new_view` so
    // InitializeTypedArrayFromArrayBuffer performs the SeqCst ArrayBufferByteLength read.
    if is_resizable(b) {
        return None;
    }
    let skip = from * elem_size(t) as u64;
    let at = index_value(crate::typed_array::byte_offset(o) + skip);
    let view_kind = KindId::new(kinds::INT8_VIEW.get() + t).expect("a view kind");
    // GC point: `o`, `s`, `b` live in Rust locals (CSS); buffer store never moves.
    // SAFETY: every word of `vc` (+8 SLOTS, +16 ELEMENTS, +24..+56 VIEW_*) is written below.
    let vc = unsafe {
        alloc_unfilled_fast(
            rt,
            view_kind,
            obj::FIXED + 8 * crate::typed_array::VIEW_FIXED,
        )
    };
    let v = vc.to_value().to_bits();
    // SAFETY: `vc` is the fresh live view cell (flags are 0 = VIEW_CAPACITY); `s` stays rooted.
    ep9_heap::set_shape(unsafe { vc.header() }, id, rt.heap.barrier());
    let data = crate::typed_array::data_of(o).wrapping_add(skip as usize);
    let put = crate::arguments::InitStores::new();
    put.init(vc, obj::SLOTS, UNDEFINED);
    put.init(vc, obj::ELEMENTS, UNDEFINED);
    put.init(vc, layout::VIEW_BUFFER as usize, b);
    put.init(
        vc,
        layout::VIEW_DATA as usize,
        ExternalRef::new(data.cast_const()).to_word(),
    );
    put.init(vc, layout::VIEW_LENGTH as usize, index_value(n));
    put.init(vc, layout::VIEW_BYTE_OFFSET as usize, at);
    // `b` is the engine buffer of `o`: its slot `TABLE` is its live entry index.
    // Drain any deferred dead stores queued by earlier GCs (matching `add_view`; 1 Cell check).
    rt.buffers.drain_dead();
    let b_slots = cell(rd(cell(b), slot_obj::SLOTS));
    let entry = int32_of(rd(b_slots, elems::DATA + 8 * slot::TABLE)) as usize;
    add_view_at(rt, entry, v);
    Some(v)
}

/// [`allocate`] of a buffer that is not resizable, with the bytes of `data`. GC point.
pub(crate) fn allocate_with(rt: &Runtime, proto: u64, data: &[u8]) -> BufResult<u64> {
    rt.buffers.drain_dead();
    // GC points: `b` lives in a Rust local (CSS).
    let len = data.len() as u64;
    let b = new_buffer_object(rt, proto, ObjectClass::ArrayBuffer, len, None);
    if len > 0 {
        let bytes =
            new_bytes_with(rt, data).ok_or(Fail::Range("Array buffer allocation failed"))?;
        object::engine_slot_set(rt, b, slot::STORE, bytes);
    }
    Ok(b)
}

/// A new ArrayBuffer (`end` `None`) or SharedArrayBuffer with prototype `proto` on the `len` > 0 bytes at `data`,
/// which the host keeps until the buffer is dead (`end`: until it is called). GC point. On `Err` `end` is
/// dropped and does not run.
///
/// # Safety
/// The bytes are valid for reads and writes so long, for an ArrayBuffer only from this thread.
pub(crate) unsafe fn allocate_on(
    rt: &Runtime,
    proto: u64,
    data: *mut u8,
    len: usize,
    end: Option<HostEnd>,
) -> BufResult<u64> {
    rt.buffers.drain_dead();
    debug_assert!(len > 0 && !data.is_null());
    let class = match end {
        None => ObjectClass::ArrayBuffer,
        Some(_) => ObjectClass::SharedArrayBuffer,
    };
    // GC points: `b` lives in a Rust local (CSS).
    let b = new_buffer_object(rt, proto, class, len as u64, None);
    add_external(rt, len)?;
    let at = data.expose_provenance();
    let store = match end {
        None => Store::Host(at),
        Some(end) => Store::Shared(Arc::new(SharedBlock {
            mem: Bytes::Host(at, Mutex::new(Some(end))),
            len: AtomicUsize::new(len),
            serial: NEXT_SERIAL.fetch_add(1, Ordering::Relaxed),
        })),
    };
    let i = entry_index(b).expect("an engine buffer has its entry");
    rt.buffers.set_store(i, Some(store), len);
    object::engine_slot_set(rt, b, slot::STORE, int32_bits(i as i32));
    object::engine_slot_set(rt, b, slot::FLAGS, int32_bits(flag::HOST));
    Ok(b)
}

/// The Number of a length or an offset.
#[inline(always)]
pub(crate) fn index_value(n: u64) -> u64 {
    match i32::try_from(n) {
        Ok(i) => int32_bits(i),
        Err(_) => crate::conv::num(n as f64),
    }
}

/// Writes the index `i` of the entry of the new buffer or DataView `o` into its slot `at`: the brand. E1: an int32
/// is no cell, so no barrier. Not a GC point.
#[inline(always)]
fn set_table_slot(o: u64, at: usize, i: i32) {
    let slots = cell(rd(cell(o), slot_obj::SLOTS));
    init(slots, elems::DATA + 8 * at, int32_bits(i));
}

/// AllocateSharedArrayBuffer (§25.2.2.1): a new SharedArrayBuffer with prototype `proto` and
/// `len` zero bytes, growable up to `max` with `Some(max)`. GC point.
///
/// Fixed-length SharedArrayBuffers (`max == None`) use inline storage inside `Arc<SharedBlock>`
/// up to [`INLINE_SHARED`] bytes and 8-byte-aligned heap allocation above that (zero `mmap` /
/// `mprotect` syscalls and zero `Mutex`). Growable SharedArrayBuffers reserve VA up to `max`
/// and commit pages on demand.
pub(crate) fn allocate_shared(
    rt: &Runtime,
    proto: u64,
    len: u64,
    max: Option<u64>,
) -> BufResult<u64> {
    rt.buffers.drain_dead();
    match max {
        None => allocate_shared_fixed(rt, proto, len),
        Some(m) => allocate_shared_growable(rt, proto, len, m),
    }
}

/// Fixed-length SharedArrayBuffer allocation: inline up to [`INLINE_SHARED`], 8-byte aligned heap
/// up to [`HEAP_SHARED_MAX`] (zero syscalls, no `Mutex`), and demand-paged VA above that so large
/// buffers never eagerly fault untouched pages. GC point.
fn allocate_shared_fixed(rt: &Runtime, proto: u64, len: u64) -> BufResult<u64> {
    if len > MAX_RESERVATION {
        return Err(Fail::Range("Array buffer allocation failed"));
    }
    let Ok(n) = usize::try_from(len) else {
        return Err(Fail::Range("Array buffer allocation failed"));
    };
    if n > HEAP_SHARED_MAX {
        return allocate_shared_fixed_va(rt, proto, len, n);
    }
    // GC points: `proto`, `s`, `b` live in Rust locals (CSS).
    let s = ready::of(rt).slot_shape(rt, proto);
    let mut slots = [UNDEFINED; slot::COUNT];
    slots[slot::BYTE_LENGTH] = index_value(len);
    slots[slot::FLAGS] = int32_bits(0);
    let b = alloc_slot_object_unfilled(rt, s, ObjectClass::SharedArrayBuffer.id(), slots);
    // The brand: `b` owns its entry from birth (no GC point since the allocation).
    let i = rt.buffers.insert(b);
    set_table_slot(b, slot::TABLE, i);
    // Needs N1: `add_external` is a GC point, called with `b` rooted and no table borrow.
    add_external(rt, n)?;
    let mem = if n == 0 {
        Bytes::Empty
    } else if n <= INLINE_SHARED {
        Bytes::Inline(InlineShared::zeroed())
    } else {
        let Some(heap) = HeapShared::new_zeroed(n) else {
            rt.heap.remove_external_bytes(n);
            return Err(Fail::Range("Array buffer allocation failed"));
        };
        Bytes::Heap(heap)
    };
    let block = Arc::new(SharedBlock {
        mem,
        len: AtomicUsize::new(n),
        serial: NEXT_SERIAL.fetch_add(1, Ordering::Relaxed),
    });
    rt.buffers
        .set_store(i as usize, Some(Store::Shared(block)), n);
    // `wr` with an int32 skips the write barrier and is E2-safe after the `add_external` GC point.
    let b_slots = cell(rd(cell(b), slot_obj::SLOTS));
    wr(
        &rt.heap,
        b_slots,
        elems::DATA + 8 * slot::STORE,
        int32_bits(i),
    );
    Ok(b)
}

/// Large fixed-length SharedArrayBuffer (`> HEAP_SHARED_MAX`): demand-paged VA reservation with
/// no `Mutex`. GC point.
#[cold]
#[inline(never)]
fn allocate_shared_fixed_va(rt: &Runtime, proto: u64, len: u64, n: usize) -> BufResult<u64> {
    let b = new_buffer_object(rt, proto, ObjectClass::SharedArrayBuffer, len, None);
    let mem = Reservation::reserve(reservation_size(len))
        .map_err(|_| Fail::Range("Array buffer allocation failed"))?;
    let committed = n.next_multiple_of(page_size());
    mem.commit(0, committed)
        .map_err(|_| Fail::Range("Array buffer allocation failed"))?;
    let block = Arc::new(SharedBlock {
        mem: Bytes::FixedVa(mem),
        len: AtomicUsize::new(n),
        serial: NEXT_SERIAL.fetch_add(1, Ordering::Relaxed),
    });
    // Needs N1 (as `allocate`): `b` is rooted and table is not borrowed; on Err `block` drops.
    add_external(rt, committed)?;
    let i = entry_index(b).expect("an engine buffer has its entry");
    rt.buffers
        .set_store(i, Some(Store::Shared(block)), committed);
    object::engine_slot_set(rt, b, slot::STORE, int32_bits(i as i32));
    Ok(b)
}

/// Growable SharedArrayBuffer allocation (`maxByteLength` specified): VA reservation + commit.
/// GC point.
#[cold]
#[inline(never)]
fn allocate_shared_growable(rt: &Runtime, proto: u64, len: u64, max: u64) -> BufResult<u64> {
    if len > max {
        return Err(Fail::Range("Invalid array buffer length"));
    }
    if max > MAX_RESERVATION {
        return Err(Fail::Range("Invalid array buffer max length"));
    }
    let b = new_buffer_object(rt, proto, ObjectClass::SharedArrayBuffer, len, Some(max));
    let mem = Reservation::reserve(reservation_size(max))
        .map_err(|_| Fail::Range("Array buffer allocation failed"))?;
    let committed = (len as usize).next_multiple_of(page_size());
    if committed > 0 {
        mem.commit(0, committed)
            .map_err(|_| Fail::Range("Array buffer allocation failed"))?;
    }
    let block = Arc::new(SharedBlock {
        mem: Bytes::Growable {
            mem,
            max: max as usize,
            committed: Mutex::new(committed),
        },
        len: AtomicUsize::new(len as usize),
        serial: NEXT_SERIAL.fetch_add(1, Ordering::Relaxed),
    });
    // Needs N1 (as `allocate`); TA-ORCH-4: this isolate counts the block once.
    add_external(rt, committed)?;
    let i = entry_index(b).expect("an engine buffer has its entry");
    rt.buffers
        .set_store(i, Some(Store::Shared(block)), committed);
    object::engine_slot_set(rt, b, slot::STORE, int32_bits(i as i32));
    Ok(b)
}

/// The byte length, the address of byte 0 and the index of the entry of the ArrayBuffer `b` made here, if it
/// has a fixed length and is not detached. `None` for any other value. Not a GC point.
#[inline]
pub(crate) fn fixed_facts(rt: &Runtime, b: u64) -> Option<(u64, *const u8, usize)> {
    let s = branded_slots(rt, b, ObjectClass::ArrayBuffer)?;
    let at = |i: usize| rd(s, elems::DATA + 8 * i);
    if at(slot::FLAGS) != int32_bits(0) {
        return None;
    }
    let bytes = at(slot::STORE);
    let base = if bytes == UNDEFINED {
        core::ptr::null()
    } else {
        bytes_data(bytes).cast_const()
    };
    let len = val(at(slot::BYTE_LENGTH)).as_number()? as u64;
    Some((len, base, int32_of(at(slot::TABLE)) as usize))
}

/// [`add_view`] for the entry `i`. Not a GC point.
#[inline(always)]
pub(crate) fn add_view_at(rt: &Runtime, i: usize, v: u64) {
    rt.buffers.inner.borrow_mut().entries[i].push_view(v);
}

/// Adds the view `v` (a TypedArray or a DataView) to the view list of the buffer `b` (its
/// entry exists from its birth). Not a GC point; no JS.
#[inline]
pub(crate) fn add_view(rt: &Runtime, b: u64, v: u64) {
    rt.buffers.drain_dead();
    let b_slots = cell(rd(cell(b), slot_obj::SLOTS));
    let i = int32_of(rd(b_slots, elems::DATA + 8 * slot::TABLE)) as usize;
    rt.buffers.inner.borrow_mut().entries[i].push_view(v);
}

/// The data word of a view at `byte_offset` of a store whose byte 0 is at `base`.
fn data_at(base: *mut u8, byte_offset: usize) -> *const u8 {
    if base.is_null() {
        core::ptr::null()
    } else {
        base.wrapping_add(byte_offset).cast_const()
    }
}

/// The data word of a view at `byte_offset` of the buffer `b`.
pub(crate) fn view_data(rt: &Runtime, b: u64, byte_offset: usize) -> *const u8 {
    data_at(data_base(rt, b), byte_offset)
}

/// DetachArrayBuffer (§25.1.3.5) of the ArrayBuffer `b` with `key`: the steps of design §5.2.
/// A TypeError for a SharedArrayBuffer or a key that is not the buffer's (SameValue). Not a
/// GC point.
pub(crate) fn detach(rt: &Runtime, b: u64, key: u64) -> BufResult<()> {
    match buffer_class(rt, b) {
        Some(ObjectClass::ArrayBuffer) => {}
        Some(_) => return Err(Fail::Type("Cannot detach a SharedArrayBuffer")),
        None => return Err(Fail::Type("Receiver is not an ArrayBuffer")),
    }
    if !crate::property::same_value(object::slot_get(b, slot::DETACH_KEY), key) {
        return Err(Fail::Type("The detach key does not match"));
    }
    if is_detached(b) {
        return Ok(());
    }
    detach_unchecked(rt, b);
    Ok(())
}

/// Gives the ArrayBuffer `b` a `[[ArrayBufferDetachKey]]` that no caller has: `transfer` and
/// a structured clone cannot take its bytes away from now on. Not a GC point.
pub(crate) fn make_undetachable(rt: &Runtime, b: u64) -> BufResult<()> {
    if buffer_class(rt, b) != Some(ObjectClass::ArrayBuffer) {
        return Err(Fail::Type("Receiver is not an ArrayBuffer"));
    }
    object::engine_slot_set(rt, b, slot::DETACH_KEY, int32_bits(1));
    Ok(())
}

/// True if `b` is an ArrayBuffer with a detach key.
pub(crate) fn has_detach_key(rt: &Runtime, b: u64) -> bool {
    buffer_class(rt, b) == Some(ObjectClass::ArrayBuffer)
        && object::slot_get(b, slot::DETACH_KEY) != UNDEFINED
}

/// The steps 2-4 of design §5.2 on a non-shared buffer `b` that is not detached: zero every
/// view, flag the buffer, drop its store. Not a GC point.
fn detach_unchecked(rt: &Runtime, b: u64) {
    rt.buffers.drain_dead();
    let i = entry_index(b);
    if let Some(i) = i {
        let views = rt.buffers.inner.borrow_mut().entries[i].take_views();
        views.into_iter().for_each(|v| zero_view(rt, v));
    }
    object::engine_slot_set(rt, b, slot::FLAGS, int32_bits(flags(b) | flag::DETACHED));
    object::engine_slot_set(rt, b, slot::BYTE_LENGTH, int32_bits(0));
    object::engine_slot_set(rt, b, slot::STORE, UNDEFINED);
    if let Some(i) = i {
        let (store, external) = take_store(rt, i);
        if external > 0 {
            rt.heap.remove_external_bytes(external);
        }
        drop(store);
    }
}

/// Step 2 of design §5.2 for one view: a null data word; length 0 for a TYPED_FIXED view, byte
/// length 0 for a fixed DataView. Not a GC point.
fn zero_view(rt: &Runtime, v: u64) {
    if kinds::is_view(v) {
        crate::typed_array::detach_view(rt, v);
        return;
    }
    debug_assert_eq!(object::slot_class(v), Some(ObjectClass::DataView.id()));
    let null = ExternalRef::<u8>::new(core::ptr::null());
    object::engine_slot_set(rt, v, dv_slot::DATA, ExternalRef::to_word(null));
    if object::slot_get(v, dv_slot::BYTE_LENGTH) != int32_bits(layout::VIEW_LENGTH_AUTO) {
        object::engine_slot_set(rt, v, dv_slot::BYTE_LENGTH, int32_bits(0));
    }
}

/// ArrayBufferCopyAndDetach (§25.1.3.3) after its ToIndex step (`transfer`,
/// `transferToFixedLength`): a new ArrayBuffer with prototype `proto` and `new_len` bytes,
/// resizable with the old maximum if `preserve` and `b` is resizable. The store moves with no
/// copy when it can (a BYTES cell of the same length; a resizable reservation that stays
/// resizable); else the first min(old, new) bytes are copied. Then `b` is detached: only after
/// the new buffer has its store (the spec's order: AllocateArrayBuffer, step 7, before
/// DetachArrayBuffer), so an error leaves `b` as it was. GC point.
pub(crate) fn copy_and_detach(
    rt: &Runtime,
    b: u64,
    proto: u64,
    new_len: u64,
    preserve: bool,
) -> BufResult<u64> {
    match buffer_class(rt, b) {
        Some(ObjectClass::ArrayBuffer) => {}
        Some(_) => return Err(Fail::Type("Cannot transfer a SharedArrayBuffer")),
        None => return Err(Fail::Type("Receiver is not an ArrayBuffer")),
    }
    let new_max = if preserve && is_resizable(b) {
        max_byte_length(b)
    } else {
        None
    };
    if is_detached(b) {
        return Err(Fail::Type("Cannot transfer a detached ArrayBuffer"));
    }
    if object::slot_get(b, slot::DETACH_KEY) != UNDEFINED {
        return Err(Fail::Type(
            "Cannot transfer an ArrayBuffer with a detach key",
        ));
    }
    if let Some(m) = new_max
        && new_len > m
    {
        return Err(Fail::Range("Invalid array buffer length"));
    }
    let old_len = byte_length(rt, b) as u64;
    let store = object::slot_get(b, slot::STORE);
    // The move cases: the new buffer takes the store itself (design §5.2).
    let can_move = !is_resizable(b) && !is_on_host_bytes(b);
    if new_max.is_none() && can_move && new_len == old_len {
        let nb = new_buffer_object(rt, proto, ObjectClass::ArrayBuffer, new_len, None);
        // GC point above: `store` (a BYTES cell or undefined) is in a Rust local and `b` holds it.
        object::engine_slot_set(rt, nb, slot::STORE, store);
        detach_unchecked(rt, b);
        return Ok(nb);
    }
    if new_max.is_some() {
        // A resizable store stays resizable: move the reservation, resize it, then detach `b`.
        let nb = new_buffer_object(rt, proto, ObjectClass::ArrayBuffer, old_len, new_max);
        let i = entry_index(b).expect("a resizable buffer has an entry");
        let j = entry_index(nb).expect("an engine buffer has its entry");
        let (moved, external) = take_store(rt, i);
        rt.buffers.set_store(j, moved, external);
        object::engine_slot_set(rt, nb, slot::STORE, int32_bits(j as i32));
        // GC point (a grow adds external bytes): `b` and `nb` live in Rust locals, and no JS
        // runs before the detach, so the views of `b` see no state between the two.
        if let Err(e) = resize(rt, nb, new_len) {
            // The grow failed (its external bytes or its commit; `resize` took back what it
            // added): the store and its count go back to `b`, which stays as it was.
            let (store, external) = take_store(rt, j);
            rt.buffers.set_store(i, store, external);
            return Err(e);
        }
        detach_unchecked(rt, b);
        return Ok(nb);
    }
    // Copy: allocate first (it can throw a RangeError and leaves `b` as it was).
    let nb = allocate(rt, proto, new_len, None)?;
    let n = old_len.min(new_len) as usize;
    if n > 0 {
        let from = data_base(rt, b);
        let to = data_base(rt, nb);
        // SAFETY: both stores are live (Rust locals hold `b` and `nb`), non-shared, and hold at
        // least `n` bytes; they are distinct allocations.
        unsafe { core::ptr::copy_nonoverlapping(from, to, n) };
    }
    detach_unchecked(rt, b);
    Ok(nb)
}

/// A second ArrayBuffer with prototype `proto` on the bytes of the ArrayBuffer `b`: both hold one BYTES cell, so the
/// bytes live on when `b` is detached or its store moves to a third buffer ([`copy_and_detach`]). `None` if `b` has
/// no such cell: it is no ArrayBuffer, is detached or empty, is resizable, or is on bytes of the host. GC point.
pub(crate) fn second_buffer(rt: &Runtime, b: u64, proto: u64) -> Option<u64> {
    if buffer_class(rt, b) != Some(ObjectClass::ArrayBuffer) || is_detached(b) {
        return None;
    }
    let store = object::slot_get(b, slot::STORE);
    if store == UNDEFINED || kinds::cell_kind(store) != kinds::BYTES.get() {
        return None;
    }
    let len = byte_length(rt, b) as u64;
    // (GC point: `b`, which holds the cell, and `store` are in Rust locals)
    let second = new_buffer_object(rt, proto, ObjectClass::ArrayBuffer, len, None);
    object::engine_slot_set(rt, second, slot::STORE, store);
    Some(second)
}

/// Takes the store and the external byte count out of table entry `i` (they move to another
/// entry, or the store drops). Not a GC point.
fn take_store(rt: &Runtime, i: usize) -> (Option<Store>, usize) {
    rt.buffers.inner.borrow_mut().entries[i].take_store()
}

/// The resize of `ArrayBuffer.prototype.resize` (§25.1.6.6) after its ToIndex step. GC point
/// (the external bytes of a grow).
pub(crate) fn resize(rt: &Runtime, b: u64, new_len: u64) -> BufResult<()> {
    if buffer_class(rt, b) != Some(ObjectClass::ArrayBuffer) || !is_resizable(b) {
        return Err(Fail::Type("Receiver is not a resizable ArrayBuffer"));
    }
    if is_detached(b) {
        return Err(Fail::Type("Cannot resize a detached ArrayBuffer"));
    }
    let max = max_byte_length(b).expect("a resizable buffer has a maximum");
    if new_len > max {
        return Err(Fail::Range("Invalid array buffer length"));
    }
    rt.buffers.drain_dead();
    let i = entry_index(b).expect("a resizable buffer has an entry");
    let old_len = byte_length(rt, b);
    let new_len = new_len as usize;
    let want = new_len.next_multiple_of(page_size());
    let have = match rt.buffers.inner.borrow().entries[i].store() {
        Some(Store::Resizable { committed, .. }) => *committed,
        _ => panic!("a resizable buffer without its store"),
    };
    if want > have {
        // Needs N1: the add (a GC point) with no table borrow, then the commit.
        add_external(rt, want - have)?;
        let mut t = rt.buffers.inner.borrow_mut();
        let e = t.entries[i].more();
        let Some(Store::Resizable { mem, committed }) = &mut e.store else {
            unreachable!("checked above")
        };
        if mem.commit(have, want - have).is_err() {
            drop(t);
            rt.heap.remove_external_bytes(want - have);
            return Err(Fail::Range("Array buffer allocation failed"));
        }
        *committed = want;
        e.external += want - have;
    } else if new_len < old_len {
        let mut t = rt.buffers.inner.borrow_mut();
        let e = t.entries[i].more();
        let Some(Store::Resizable { mem, committed }) = &mut e.store else {
            unreachable!("checked above")
        };
        let base: *mut u8 = core::ptr::with_exposed_provenance_mut(mem.base());
        // The bytes [new_len, committed end) are 0 after a shrink (a later grow reads zeros):
        // the bytes past `old_len` are 0 already; zero [new_len, old_len) in the pages that
        // stay, and decommit the others.
        let zero_end = old_len.min(want);
        // SAFETY: [new_len, zero_end) lies in the committed pages of this reservation.
        unsafe { core::ptr::write_bytes(base.wrapping_add(new_len), 0, zero_end - new_len) };
        if want < have {
            // SAFETY: no view reads past the byte length: every access checks its bound against
            // the buffer's byte length first (TYPED_VARIABLE views, DataView, the buffer ops).
            let r = unsafe { mem.decommit(want, have - want) };
            if r.is_ok() {
                *committed = want;
                e.external -= have - want;
                drop(t);
                rt.heap.remove_external_bytes(have - want);
            } else if old_len > want {
                // The pages stay committed: zero them so the rule holds.
                // SAFETY: [want, old_len) is committed in this reservation.
                unsafe { core::ptr::write_bytes(base.wrapping_add(want), 0, old_len - want) };
            }
        }
    }
    object::engine_slot_set(rt, b, slot::BYTE_LENGTH, crate::conv::num(new_len as f64));
    Ok(())
}

/// The grow of `SharedArrayBuffer.prototype.grow` (§25.2.5.3) after its ToIndex step. GC
/// point (the external bytes).
pub(crate) fn grow_shared(rt: &Runtime, b: u64, new_len: u64) -> BufResult<()> {
    if buffer_class(rt, b) != Some(ObjectClass::SharedArrayBuffer) || !is_resizable(b) {
        return Err(Fail::Type("Receiver is not a growable SharedArrayBuffer"));
    }
    let block = shared_block(rt, b);
    let Bytes::Growable {
        mem,
        max,
        committed: committed_lock,
    } = &block.mem
    else {
        unreachable!("only a growable SharedBlock can grow")
    };
    if new_len > *max as u64 {
        return Err(Fail::Range("Invalid array buffer length"));
    }
    let new_len = new_len as usize;
    if new_len < block.byte_length() {
        return Err(Fail::Range("Invalid array buffer length: it cannot shrink"));
    }
    let want = new_len.next_multiple_of(page_size());
    let have = *committed_lock
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let extra = want.saturating_sub(have);
    // Needs N1: the add (a GC point) before the lock and with no table borrow.
    add_external(rt, extra)?;
    let mut committed = committed_lock
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if new_len < block.byte_length() {
        drop(committed);
        rt.heap.remove_external_bytes(extra);
        return Err(Fail::Range("Invalid array buffer length: it cannot shrink"));
    }
    if want > *committed && mem.commit(*committed, want - *committed).is_err() {
        drop(committed);
        rt.heap.remove_external_bytes(extra);
        return Err(Fail::Range("Array buffer allocation failed"));
    }
    *committed = (*committed).max(want);
    block.len.store(new_len, Ordering::SeqCst);
    drop(committed);
    if extra > 0 {
        let i = entry_index(b).expect("a SAB has an entry");
        rt.buffers.inner.borrow_mut().entries[i].more().external += extra;
    }
    Ok(())
}

// ---- byte access ------------------------------------------------------------------------------

/// The size in bytes of the element type `t` (a Table 71 row).
#[inline(always)]
pub(crate) fn elem_size(t: u8) -> usize {
    usize::from(layout::VIEW_ELEMENT_SIZES[usize::from(t)])
}

/// True for the BigInt element types (rows 7 BigInt64 and 8 BigUint64).
#[inline(always)]
pub(crate) fn is_bigint_elem(t: u8) -> bool {
    t == 7 || t == 8
}

#[cfg(test)]
thread_local! {
    /// Tests (TA-ORCH-12, TA-ORCH-13): the count of racy (`shared_mem`) accesses to shared
    /// bytes on the plain (Unordered) paths of this thread ([`read_raw`], [`write_raw`]), by
    /// width: index 0, 1, 2 and 3 for 1, 2, 4 and 8 bytes. [`IsTypedArray::Yes`] counts one
    /// access of the element width; [`IsTypedArray::No`] counts one 1-byte access per byte.
    pub(crate) static PLAIN_SHARED_WIDTHS: Cell<[u32; 4]> = const { Cell::new([0; 4]) };
}

/// Tests: counts one plain access of `size` bytes to shared bytes ([`PLAIN_SHARED_WIDTHS`]).
#[cfg(test)]
fn note_plain_shared(size: usize) {
    PLAIN_SHARED_WIDTHS.with(|c| {
        let mut w = c.get();
        w[size.trailing_zeros() as usize] += 1;
        c.set(w);
    });
}

/// Reads `size` (1, 2, 4 or 8) bytes at `p` as a little-endian integer, order Unordered.
/// Non-shared bytes have no other thread (one isolate, one thread): a plain load. Shared bytes
/// take the tear rule of `ita`, the isTypedArray argument of the caller's spec step, never a
/// rule from `size` ([`read_shared`], TA-ORCH-13): TypedArrayGetElement and GetValueFromBuffer
/// pass [`IsTypedArray::Yes`]; GetViewValue and a byte copy pass [`IsTypedArray::No`].
///
/// # Safety
/// `[p, p + size)` is inside a live store. Shared bytes with [`IsTypedArray::Yes`]: `p` is a
/// multiple of `size` (a TypedArray element is aligned by construction).
#[inline]
pub(crate) unsafe fn read_raw(p: *const u8, size: usize, shared: bool, ita: IsTypedArray) -> u64 {
    let p = p.cast_mut();
    if shared {
        // SAFETY: the caller's contract: the range, and for `IsTypedArray::Yes` the alignment of
        // a TypedArray element.
        return unsafe { read_shared(p, size, ita) };
    }
    // SAFETY: inside a live store (caller); no other thread writes non-shared bytes.
    unsafe {
        match size {
            1 => u64::from(p.read()),
            2 => u64::from(u16::from_le(p.cast::<u16>().read_unaligned())),
            4 => u64::from(u32::from_le(p.cast::<u32>().read_unaligned())),
            _ => u64::from_le(p.cast::<u64>().read_unaligned()),
        }
    }
}

/// Writes the low `size` bytes of `x` at `p`, little endian, order Unordered, with the rules
/// of [`read_raw`] ([`write_shared`]): TypedArraySetElement and SetValueInBuffer pass
/// [`IsTypedArray::Yes`]; SetViewValue and a byte copy pass [`IsTypedArray::No`].
///
/// # Safety
/// `[p, p + size)` is inside a live store. Shared bytes with [`IsTypedArray::Yes`]: `p` is a
/// multiple of `size`.
#[inline]
pub(crate) unsafe fn write_raw(p: *mut u8, size: usize, x: u64, shared: bool, ita: IsTypedArray) {
    if shared {
        // SAFETY: the caller's contract ([`read_raw`]).
        unsafe { write_shared(p, size, x, ita) };
        return;
    }
    // SAFETY: as `read_raw`.
    unsafe {
        match size {
            1 => p.write(x as u8),
            2 => p.cast::<u16>().write_unaligned((x as u16).to_le()),
            4 => p.cast::<u32>().write_unaligned((x as u32).to_le()),
            _ => p.cast::<u64>().write_unaligned(x.to_le()),
        }
    }
}

/// ToUint8Clamp (§7.1.12): NaN and below 0 give 0, above 255 gives 255, else round half to
/// even.
fn to_uint8_clamp(n: f64) -> u8 {
    if n.is_nan() || n <= 0.0 {
        return 0;
    }
    if n >= 255.0 {
        return 255;
    }
    n.round_ties_even() as u8
}

/// NumericToRawBytes (§25.1.3.17) of the Number `n` for the Number element type `t`, as the
/// little-endian integer of its bytes. One NaN pattern per type.
///
/// Rows 0-6 except 2 (ToInt8 ... ToUint32, §7.1.6-11) keep the low bytes of ToUint32: the
/// truncated value modulo 2^32, 0 for NaN and ±∞. `ep9_value::to_uint32` gets it with integer
/// operations on the bits (H36 "ToInt32"), so no target calls `fmod` or emits an FMA for it
/// (`cargo xtask fp-check`).
pub(crate) fn number_to_raw(t: u8, n: f64) -> u64 {
    match t {
        0 | 1 | 3 | 4 | 5 | 6 => u64::from(ep9_value::to_uint32(n)),
        2 => u64::from(to_uint8_clamp(n)),
        9 => u64::from(ep9_math::f16::to_bits(n)),
        10 => {
            let f = if n.is_nan() { f32::NAN } else { n as f32 };
            u64::from(f.to_bits())
        }
        11 => {
            let d = if n.is_nan() { f64::NAN } else { n };
            d.to_bits()
        }
        _ => panic!("element type {t} holds no Number"),
    }
}

/// NumericToRawBytes of the BigInt `b` (Value bits) for BigInt64 or BigUint64: ℝ(b) modulo
/// 2^64 (ToBigInt64, ToBigUint64 share the bytes). Not a GC point.
pub(crate) fn bigint_to_raw(b: u64) -> u64 {
    let v = crate::bigint::view(&b);
    let low = v.digits.first().copied().unwrap_or(0);
    if v.neg { low.wrapping_neg() } else { low }
}

/// RawBytesToNumeric (§25.1.3.15) of the little-endian bytes `x` of element type `t`: a
/// Number, or a BigInt for rows 7 and 8 (a GC point then). NaN boxes as the one NaN.
#[inline]
pub(crate) fn raw_to_value(rt: &Runtime, t: u8, x: u64) -> u64 {
    let num = crate::conv::num;
    match t {
        0 => int32_bits(i32::from(x as u8 as i8)),
        1 | 2 => int32_bits(i32::from(x as u8)),
        3 => int32_bits(i32::from(x as u16 as i16)),
        4 => int32_bits(i32::from(x as u16)),
        5 => int32_bits(x as u32 as i32),
        6 => num(f64::from(x as u32)),
        7 => crate::bigint::from_i128(rt, i128::from(x as i64)),
        8 => crate::bigint::from_i128(rt, i128::from(x)),
        9 => num(ep9_math::f16::from_bits(x as u16)),
        10 => num(f64::from(f32::from_bits(x as u32))),
        11 => num(f64::from_bits(x)),
        _ => panic!("element type {t}"),
    }
}

/// The raw bytes of a converted value for element type `t`: a Number for rows 0-6 and 9-11, a
/// BigInt for rows 7 and 8; `None` for a value of the wrong type.
#[inline(always)]
pub(crate) fn value_to_raw(t: u8, v: u64) -> Option<u64> {
    if is_bigint_elem(t) {
        return kinds::is_bigint(v).then(|| bigint_to_raw(v));
    }
    if let Some(i) = val(v).as_int32() {
        return Some(match t {
            0 | 1 | 3 | 4 | 5 | 6 => u64::from(i as u32),
            2 => u64::from(i.clamp(0, 255) as u8),
            9 => u64::from(ep9_math::f16::to_bits(f64::from(i))),
            10 => u64::from((i as f32).to_bits()),
            _ => f64::from(i).to_bits(),
        });
    }
    val(v).as_number().map(|n| number_to_raw(t, n))
}

/// The address of `[index, index + size)` of the buffer `b` after the checks of
/// GetValueFromBuffer and SetValueInBuffer: a buffer, not detached, inside its byte length.
fn checked_range(rt: &Runtime, b: u64, index: u64, size: usize) -> BufResult<*mut u8> {
    if buffer_class(rt, b).is_none() {
        return Err(Fail::Type(
            "Receiver is not an ArrayBuffer or a SharedArrayBuffer",
        ));
    }
    if is_detached(b) {
        return Err(Fail::Type(
            "Cannot perform this operation on a detached ArrayBuffer",
        ));
    }
    let len = byte_length(rt, b) as u64;
    if index.checked_add(size as u64).is_none_or(|end| end > len) {
        return Err(Fail::Range("Offset is outside the bounds of the buffer"));
    }
    Ok(data_base(rt, b).wrapping_add(index as usize))
}

/// GetValueFromBuffer (§25.1.3.16) with order unordered. GC point (a BigInt).
pub(crate) fn get_value(
    rt: &Runtime,
    b: u64,
    index: u64,
    t: u8,
    little_endian: bool,
) -> BufResult<u64> {
    let size = elem_size(t);
    let p = checked_range(rt, b, index, size)?;
    // isTypedArray true: the ABI pair is the TypedArray form ([`IsTypedArray::abi_index`]).
    let ita = IsTypedArray::abi_index(index, size);
    // SAFETY: `checked_range` checked the range; `abi_index` gives `Yes` only when aligned.
    let mut x = unsafe { read_raw(p, size, is_shared(b), ita) };
    if !little_endian {
        x = x.swap_bytes() >> (64 - 8 * size);
    }
    Ok(raw_to_value(rt, t, x))
}

/// SetValueInBuffer (§25.1.3.18) with order unordered of the converted `v`. Not a GC point.
pub(crate) fn set_value(
    rt: &Runtime,
    b: u64,
    index: u64,
    t: u8,
    v: u64,
    little_endian: bool,
) -> BufResult<()> {
    let size = elem_size(t);
    let Some(mut x) = value_to_raw(t, v) else {
        return Err(WRONG_TYPE);
    };
    let p = checked_range(rt, b, index, size)?;
    if !little_endian {
        x = x.swap_bytes() >> (64 - 8 * size);
    }
    // isTypedArray true: the ABI pair is the TypedArray form ([`IsTypedArray::abi_index`]).
    let ita = IsTypedArray::abi_index(index, size);
    // SAFETY: `checked_range` checked the range; `abi_index` gives `Yes` only when aligned.
    unsafe { write_raw(p, size, x, is_shared(b), ita) };
    Ok(())
}

/// CopyDataBlockBytes (§6.2.9.3) between the stores of two buffers (the same one too, with
/// overlap: as if through a temporary copy). Not a GC point.
pub(crate) fn copy_bytes(
    rt: &Runtime,
    to: u64,
    to_index: u64,
    from: u64,
    from_index: u64,
    count: u64,
) -> BufResult<()> {
    let dst = checked_range(rt, to, to_index, 0)?;
    let src = checked_range(rt, from, from_index, 0)?;
    let n = usize::try_from(count)
        .map_err(|_| Fail::Range("Offset is outside the bounds of the buffer"))?;
    checked_range(rt, to, to_index, n)?;
    checked_range(rt, from, from_index, n)?;
    if n == 0 {
        return Ok(());
    }
    if is_shared(to) || is_shared(from) {
        // The width probe counts a copy in its tear unit, one byte read and one byte write per
        // byte (`copy_racy` may move 8-byte words: each byte of one is still one Unordered
        // access).
        #[cfg(test)]
        for _ in 0..2 * n {
            note_plain_shared(1);
        }
        // SAFETY: both ranges were checked against live stores; `copy_racy` reads and writes
        // the bytes outside the Rust model (racy bytes and words, TA-D11) in the direction that
        // keeps an overlap right.
        unsafe { shared_mem::copy_racy(dst, src, n) };
    } else {
        // SAFETY: both ranges were checked against live, non-shared stores.
        unsafe { core::ptr::copy(src, dst, n) };
    }
    Ok(())
}

// ---- Atomics: seq-cst access of an integer element (§25.4) ----------------------------------

/// The aligned address of the integer element at `index` of `b` for an Atomics access.
fn atomic_range(rt: &Runtime, b: u64, index: u64, t: u8) -> BufResult<*mut u8> {
    if is_bigint_elem(t) || (t <= 6 && t != 2) {
        let size = elem_size(t);
        if !index.is_multiple_of(size as u64) {
            return Err(Fail::Range("Invalid atomic access index"));
        }
        return checked_range(rt, b, index, size);
    }
    Err(Fail::Type("Atomics needs an integer element type"))
}

/// GetValueFromBuffer with order seq-cst (`Atomics.load`). GC point (a BigInt).
pub(crate) fn atomic_load(rt: &Runtime, b: u64, index: u64, t: u8) -> BufResult<u64> {
    let p = atomic_range(rt, b, index, t)?;
    // SAFETY: aligned to the element size and inside the live store (`atomic_range`);
    // `shared_mem` accesses it outside the Rust model, shared or not (V13-D8).
    let x = unsafe { shared_mem::load_seqcst(p, elem_size(t)) };
    Ok(raw_to_value(rt, t, x))
}

/// The error of a value that is not a Number (BigInt for rows 7 and 8).
const WRONG_TYPE: Fail = Fail::Type("The value has the wrong type for the element");

/// SetValueInBuffer with order seq-cst (`Atomics.store`). Not a GC point.
pub(crate) fn atomic_store(rt: &Runtime, b: u64, index: u64, t: u8, v: u64) -> BufResult<()> {
    let x = value_to_raw(t, v).ok_or(WRONG_TYPE)?;
    let p = atomic_range(rt, b, index, t)?;
    // SAFETY: aligned and checked (`atomic_range`).
    unsafe { shared_mem::store_seqcst(p, elem_size(t), x) };
    Ok(())
}

/// The op `op` of `Cx::atomic_read_modify_write`.
#[inline(always)]
pub(crate) fn rmw_op(op: u8) -> Option<shared_mem::Rmw> {
    Some(match op {
        0 => shared_mem::Rmw::Add,
        1 => shared_mem::Rmw::And,
        2 => shared_mem::Rmw::Exchange,
        3 => shared_mem::Rmw::Or,
        4 => shared_mem::Rmw::Sub,
        5 => shared_mem::Rmw::Xor,
        _ => return None,
    })
}

/// GetModifySetValueInBuffer (§25.1.3.19), seq-cst, with the op of `Cx::atomic_read_modify_write`
/// (0 add, 1 and, 2 exchange, 3 or, 4 sub, 5 xor): the old element. GC point (a BigInt).
pub(crate) fn atomic_rmw(
    rt: &Runtime,
    b: u64,
    index: u64,
    t: u8,
    op: u8,
    v: u64,
) -> BufResult<u64> {
    let x = value_to_raw(t, v).ok_or(WRONG_TYPE)?;
    let op = rmw_op(op).ok_or(Fail::Type("Unknown Atomics operation"))?;
    let p = atomic_range(rt, b, index, t)?;
    // SAFETY: aligned and checked (`atomic_range`).
    let old = unsafe { shared_mem::rmw(p, elem_size(t), op, x) };
    Ok(raw_to_value(rt, t, old))
}

/// The compare-exchange of `Atomics.compareExchange` (§25.4.5), seq-cst: the old element; the
/// element changes only when its bytes equal those of `expected`. GC point (a BigInt).
pub(crate) fn atomic_compare_exchange(
    rt: &Runtime,
    b: u64,
    index: u64,
    t: u8,
    expected: u64,
    replacement: u64,
) -> BufResult<u64> {
    let e = value_to_raw(t, expected).ok_or(WRONG_TYPE)?;
    let r = value_to_raw(t, replacement).ok_or(WRONG_TYPE)?;
    let p = atomic_range(rt, b, index, t)?;
    // SAFETY: aligned and checked (`shared_mem` compares the element width only).
    let old = unsafe { shared_mem::compare_exchange(p, elem_size(t), e, r) };
    Ok(raw_to_value(rt, t, old))
}

// ---- the waiter list (TypedArray TA-4: `Atomics.wait`, `waitAsync`, `notify`; design §5.6) ----

/// The address of the Int32 or BigInt64 element (row 5 or 7) at byte `index` of the
/// SharedArrayBuffer `b`. A TypeError if `b` is not a SharedArrayBuffer or `t` is not a waitable
/// type; a RangeError for an index that is not aligned or is past the byte length. Not a GC point.
fn waiter_address(rt: &Runtime, b: u64, index: u64, t: u8) -> BufResult<*mut u8> {
    if buffer_class(rt, b) != Some(ObjectClass::SharedArrayBuffer) {
        return Err(Fail::Type("Atomics.wait needs a SharedArrayBuffer"));
    }
    if t != 5 && t != 7 {
        return Err(Fail::Type(
            "Atomics.wait needs an Int32Array or a BigInt64Array",
        ));
    }
    atomic_range(rt, b, index, t)
}

/// The waiter-list site of an element ([`waiter_address`]): an `Arc` of its block (it keeps the
/// bytes mapped during a wait), the key (the block serial and the byte index, never an address:
/// H12) and the element address. Not a GC point.
fn waiter_site(
    rt: &Runtime,
    b: u64,
    index: u64,
    t: u8,
) -> BufResult<(Arc<SharedBlock>, waiters::Key, *mut u8)> {
    let p = waiter_address(rt, b, index, t)?;
    let block = shared_block(rt, b);
    let key = waiters::Key {
        block: block.serial(),
        byte_index: index,
    };
    Ok((block, key, p))
}

/// The wait of `Atomics.wait` (DoWait mode sync, `sec-dowait`) on the element of row `t` at
/// byte `index` of the SharedArrayBuffer `b`, after the caller's checks (AgentCanSuspend):
/// a SeqCst load of the element (through `shared_mem`) not equal to the converted `v` is
/// "not-equal" (before and again under the waiter-list lock); else the thread waits for a notify, `timeout` (`None`: no
/// timeout) or `stop()` (the caller's terminate word). Errors as [`waiter_site`], or a
/// TypeError if `v` has the wrong type. Not a GC point.
pub(crate) fn wait_sync(
    rt: &Runtime,
    b: u64,
    index: u64,
    t: u8,
    v: u64,
    timeout: Option<std::time::Duration>,
    stop: impl Fn() -> bool,
) -> BufResult<waiters::SyncWait> {
    let x = value_to_raw(t, v).ok_or(WRONG_TYPE)?;
    let size = elem_size(t);
    let p = waiter_address(rt, b, index, t)?;
    // A value that is not equal needs no lock: no thread can tell if this load was under it.
    // SAFETY: aligned and checked; `b` lives in this function, which is no GC point.
    if unsafe { shared_mem::load_seqcst(p, size) } != x {
        return Ok(waiters::SyncWait::NotEqual);
    }
    let (block, key, p) = waiter_site(rt, b, index, t)?;
    // SAFETY: aligned and checked; `block` keeps the bytes mapped (a SharedArrayBuffer never
    // shrinks or detaches).
    let equal = || unsafe { shared_mem::load_seqcst(p, size) } == x;
    let r = waiters::wait(key, equal, timeout, stop);
    drop(block);
    Ok(r)
}

/// The enqueue of `Atomics.waitAsync` (DoWait mode async) for the agent `agent`, with the
/// checks and compare of [`wait_sync`]: "not-equal", "timed-out" (a zero `timeout`) or the
/// id of the new async waiter. Not a GC point.
pub(crate) fn wait_async(
    rt: &Runtime,
    agent: &waiters::Agent,
    b: u64,
    index: u64,
    t: u8,
    v: u64,
    timeout: Option<std::time::Duration>,
) -> BufResult<waiters::AsyncWait> {
    let x = value_to_raw(t, v).ok_or(WRONG_TYPE)?;
    let (block, key, p) = waiter_site(rt, b, index, t)?;
    let size = elem_size(t);
    // SAFETY: as `wait_sync`.
    let equal = || unsafe { shared_mem::load_seqcst(p, size) } == x;
    let r = agent.wait_async(key, equal, timeout);
    drop(block);
    Ok(r)
}

/// `Atomics.notify` on byte `index` of the buffer `b` after the caller's checks: wakes at most
/// `count` waiters, first come first woken; 0 for a buffer that is not shared (step 7). A
/// TypeError if `b` is not a buffer. No byte is accessed. Not a GC point.
pub(crate) fn notify(rt: &Runtime, b: u64, index: u64, count: u64) -> BufResult<u64> {
    match buffer_class(rt, b) {
        None => Err(Fail::Type(
            "Receiver is not an ArrayBuffer or a SharedArrayBuffer",
        )),
        Some(ObjectClass::SharedArrayBuffer) => {
            let key = waiters::Key {
                block: shared_block(rt, b).serial(),
                byte_index: index,
            };
            Ok(waiters::notify(key, count))
        }
        Some(_) => Ok(0),
    }
}

// ---- DataView ---------------------------------------------------------------------------------

/// A new DataView with prototype `proto` on the buffer `b` from `offset`: `Some(n)` bytes, or
/// for `None` (byteLength undefined) the rest of a fixed-length buffer (a fixed view of
/// byteLength - `offset` bytes: the DataView constructor's step 8.a, as `typed_array::new_view`
/// does; TA-1 review F3, route TA2-DV-FIXED) or a length-tracking view on a resizable or
/// growable one. Checks that `b` is a buffer, not detached, and the range is inside it. GC
/// point.
pub(crate) fn new_data_view(
    rt: &Runtime,
    proto: u64,
    b: u64,
    offset: u64,
    len: Option<u64>,
) -> BufResult<u64> {
    if let Some(v) = data_view_of_fixed(rt, proto, b, offset, len) {
        return Ok(v);
    }
    if buffer_class(rt, b).is_none() {
        return Err(Fail::Type(
            "First argument to DataView constructor must be an ArrayBuffer",
        ));
    }
    if is_detached(b) {
        return Err(Fail::Type(
            "Cannot perform DataView on a detached ArrayBuffer",
        ));
    }
    let buf_len = byte_length(rt, b) as u64;
    if offset > buf_len || len.is_some_and(|n| offset.checked_add(n).is_none_or(|e| e > buf_len)) {
        return Err(Fail::RangeOf(format!(
            "Start offset {offset} is outside the bounds of the buffer"
        )));
    }
    // Step 8.a: no byteLength on a fixed-length buffer (IsFixedLengthArrayBuffer) gives a fixed
    // view of the rest; only a resizable or growable buffer gets an auto view (step 8.b).
    let len = match len {
        None if !is_resizable(b) => Some(buf_len - offset),
        l => l,
    };
    let entry = entry_index(b).expect("an engine buffer has its entry");
    let data = view_data(rt, b, offset as usize);
    Ok(data_view_at(rt, proto, (b, entry), offset, len, data))
}

/// [`new_data_view`] on an ArrayBuffer with a fixed length, with each fact of it read once. `None`: another buffer,
/// or a range that throws. GC point.
#[inline]
pub(crate) fn data_view_of_fixed(
    rt: &Runtime,
    proto: u64,
    b: u64,
    offset: u64,
    len: Option<u64>,
) -> Option<u64> {
    let (bytes, base, entry) = fixed_facts(rt, b)?;
    let rest = bytes.checked_sub(offset)?;
    let n = len.unwrap_or(rest);
    if n > rest {
        return None;
    }
    let data = data_at(base.cast_mut(), offset as usize);
    Some(data_view_at(rt, proto, (b, entry), offset, Some(n), data))
}

/// The DataView on the buffer `b.0`, whose entry is `b.1`, with the address `data` of its first byte: its range is
/// checked. GC point: `proto`, `b` and `s` live in Rust locals (CSS); the store of `b` does not move.
#[inline(always)]
fn data_view_at(
    rt: &Runtime,
    proto: u64,
    b: (u64, usize),
    offset: u64,
    len: Option<u64>,
    data: *const u8,
) -> u64 {
    let s = ready::of(rt).slot_shape(rt, proto);
    let mut slots = [UNDEFINED; dv_slot::COUNT];
    slots[dv_slot::BUFFER] = b.0;
    slots[dv_slot::BYTE_OFFSET] = index_value(offset);
    slots[dv_slot::BYTE_LENGTH] = len.map_or(int32_bits(layout::VIEW_LENGTH_AUTO), index_value);
    slots[dv_slot::DATA] = ExternalRef::to_word(ExternalRef::new(data));
    let v = object::new_slot_object_from(rt, s, ObjectClass::DataView.id(), slots);
    // The brand: `v` owns its entry from birth (no GC point since the allocation).
    set_table_slot(v, dv_slot::TABLE, rt.buffers.insert(v));
    add_view_at(rt, b.1, v);
    v
}

// ---- TA-2 TA-BUFFERS: the DataView reads and the DataView get and set (§25.3) ---------------
//
// Each caller ran `is_data_view` on `v` first (judge 4.7: a raw access trusts the slots only of
// an object that passed the brand). A DataView's slot 0 is the engine buffer that
// `new_data_view` checked (`buffer_class`), and only this file writes it.

/// `[[ViewedArrayBuffer]]` of the DataView `v` (also when it is detached).
pub(crate) fn data_view_buffer(v: u64) -> u64 {
    object::slot_get(v, dv_slot::BUFFER)
}

/// `[[ByteOffset]]` of the DataView `v` as stored.
pub(crate) fn data_view_byte_offset(v: u64) -> u64 {
    number_slot(v, dv_slot::BYTE_OFFSET)
}

/// IsViewOutOfBounds (§25.3.1.3) and GetViewByteLength (§25.3.1.2) of
/// MakeDataViewWithBufferWitnessRecord(`v`, seq-cst): `None` when the view is out of bounds (a
/// detached buffer included), else its byte length (for an auto view: the buffer's byte length
/// now, less the byte offset). Not a GC point.
pub(crate) fn data_view_byte_length(rt: &Runtime, v: u64) -> Option<u64> {
    let b = data_view_buffer(v);
    if is_detached(b) {
        return None;
    }
    let buf_len = byte_length(rt, b) as u64;
    let start = data_view_byte_offset(v);
    let bl = object::slot_get(v, dv_slot::BYTE_LENGTH);
    let end = if bl == int32_bits(layout::VIEW_LENGTH_AUTO) {
        buf_len
    } else {
        start.checked_add(number_slot(v, dv_slot::BYTE_LENGTH))?
    };
    (start <= buf_len && end <= buf_len).then(|| end - start)
}

/// The address of `[index, index + size)` of the DataView `v` after the checks of GetViewValue
/// and SetViewValue (§25.3.1.5 steps 4-9, §25.3.1.6 steps 6-11): the brand, then
/// IsViewOutOfBounds (a TypeError), then the range inside the view (a RangeError). The address
/// comes from the buffer's store (`data_base`), not from the DataView's cached data word
/// (slot 3; R2 of the TA-1 design study: the access trusts only the brand-checked buffer and
/// its current byte length; a debug build checks that the cached word agrees). Not a GC point.
#[inline(always)]
fn data_view_range(rt: &Runtime, v: u64, index: u64, size: usize) -> BufResult<*mut u8> {
    match plain_view_range(rt, v, index, size) {
        Some(p) => Ok(p),
        None => any_view_range(rt, v, index, size),
    }
}

/// [`data_view_range`] of a view of a fixed length on an ArrayBuffer of a fixed length that is not detached:
/// `None` for any other view, and for a range that is not inside. The view was inside its buffer when it
/// was made, and such a buffer keeps its length up to its detach. Not a GC point.
#[inline(always)]
fn plain_view_range(rt: &Runtime, v: u64, index: u64, size: usize) -> Option<*mut u8> {
    let s = branded_slots(rt, v, ObjectClass::DataView)?;
    let own = |i: usize| val(rd(s, elems::DATA + 8 * i));
    let b = CellPtr::from_value(own(dv_slot::BUFFER))?;
    let slots = CellPtr::from_value(val(rd(b, slot_obj::SLOTS)))?;
    let of_buffer = |i: usize| rd(slots, elems::DATA + 8 * i);
    // Neither detached nor resizable; and a store on the heap, so it is not shared.
    let store = of_buffer(slot::STORE);
    if of_buffer(slot::FLAGS) != int32_bits(0) || kinds::cell_kind(store) != kinds::BYTES.get() {
        return None;
    }
    // (an auto length, -1, is one of a resizable buffer)
    let len = u64::try_from(own(dv_slot::BYTE_LENGTH).as_int32()?).ok()?;
    let offset = own(dv_slot::BYTE_OFFSET).as_int32()? as usize;
    let end = index.checked_add(size as u64)?;
    (end <= len).then(|| bytes_data(store).wrapping_add(offset + index as usize))
}

/// [`data_view_range`] of any view.
#[inline(never)]
fn any_view_range(rt: &Runtime, v: u64, index: u64, size: usize) -> BufResult<*mut u8> {
    if !is_data_view(rt, v) {
        return Err(Fail::Type("Receiver is not a DataView"));
    }
    let Some(view_len) = data_view_byte_length(rt, v) else {
        return Err(Fail::Type(
            "Cannot perform this operation on a detached or out-of-bounds DataView",
        ));
    };
    if index
        .checked_add(size as u64)
        .is_none_or(|end| end > view_len)
    {
        return Err(Fail::Range("Offset is outside the bounds of the DataView"));
    }
    let b = data_view_buffer(v);
    let offset = data_view_byte_offset(v) as usize;
    let base = data_base(rt, b);
    debug_assert_eq!(
        ExternalRef::<u8>::from_word(object::slot_get(v, dv_slot::DATA)).get(),
        data_at(base, offset),
        "the cached data word of a DataView agrees with its buffer"
    );
    // In bounds: index + size <= view_len, and offset + view_len <= the byte length of the
    // buffer, whose store holds at least that many bytes (a non-null base when it is above 0).
    Ok(base.wrapping_add(offset + index as usize))
}

/// GetViewValue (§25.3.1.5) after its ToIndex and ToBoolean steps: the element of type `t` at
/// byte `index` of the DataView `v`. GC point (a BigInt).
pub(crate) fn data_view_get(
    rt: &Runtime,
    v: u64,
    index: u64,
    t: u8,
    little_endian: bool,
) -> BufResult<u64> {
    let size = elem_size(t);
    let p = data_view_range(rt, v, index, size)?;
    // SAFETY: `data_view_range` checked the range against the live store of the view's buffer.
    let mut x = unsafe { read_raw(p, size, is_shared(data_view_buffer(v)), IsTypedArray::No) };
    if !little_endian {
        x = x.swap_bytes() >> (64 - 8 * size);
    }
    Ok(raw_to_value(rt, t, x))
}

/// [`data_view_get`] with the usual view ([`plain_view_range`]) first; `None` where that is an error. GC point
/// for a BigInt.
#[inline(always)]
pub(crate) fn leaf_view_get<const T: u8>(
    rt: &Runtime,
    v: u64,
    index: u64,
    little_endian: bool,
) -> Option<u64> {
    let size = elem_size(T);
    let Some(p) = plain_view_range(rt, v, index, size) else {
        return data_view_get(rt, v, index, T, little_endian).ok();
    };
    // SAFETY: `plain_view_range` checked the range against the live store, which is not shared.
    let mut x = unsafe { read_raw(p, size, false, IsTypedArray::No) };
    if !little_endian {
        x = x.swap_bytes() >> (64 - 8 * size);
    }
    Some(raw_to_value(rt, T, x))
}

/// [`data_view_set`] with the usual view first; false where that is an error, and for a value of another type:
/// nothing is done. Not a GC point.
#[inline(always)]
pub(crate) fn leaf_view_set<const T: u8>(
    rt: &Runtime,
    v: u64,
    index: u64,
    value: u64,
    little: bool,
) -> bool {
    let size = elem_size(T);
    let Some(p) = plain_view_range(rt, v, index, size) else {
        return data_view_set(rt, v, index, T, value, little).is_ok();
    };
    let Some(x) = value_to_raw(T, value) else {
        return false;
    };
    let x = if little {
        x
    } else {
        x.swap_bytes() >> (64 - 8 * size)
    };
    // SAFETY: as `leaf_view_get`.
    unsafe { write_raw(p, size, x, false, IsTypedArray::No) };
    true
}

/// The byte length and the detached mark of an ArrayBuffer made here that is not shared; `None` for any other
/// value. Not a GC point.
#[inline(always)]
pub(crate) fn plain_buffer(rt: &Runtime, b: u64) -> Option<(u64, bool)> {
    let s = branded_slots(rt, b, ObjectClass::ArrayBuffer)?;
    let flags = int32_of(rd(s, elems::DATA + 8 * slot::FLAGS));
    Some((
        rd(s, elems::DATA + 8 * slot::BYTE_LENGTH),
        flags & flag::DETACHED != 0,
    ))
}

/// SetViewValue (§25.3.1.6) after its ToIndex, ToNumber or ToBigInt, and ToBoolean steps:
/// stores the converted `value` as the element of type `t` at byte `index` of the DataView
/// `v`. Not a GC point.
pub(crate) fn data_view_set(
    rt: &Runtime,
    v: u64,
    index: u64,
    t: u8,
    value: u64,
    little_endian: bool,
) -> BufResult<()> {
    let size = elem_size(t);
    let Some(mut x) = value_to_raw(t, value) else {
        return Err(WRONG_TYPE);
    };
    let p = data_view_range(rt, v, index, size)?;
    if !little_endian {
        x = x.swap_bytes() >> (64 - 8 * size);
    }
    // SAFETY: `data_view_range` checked the range against the live store of the view's buffer.
    unsafe { write_raw(p, size, x, is_shared(data_view_buffer(v)), IsTypedArray::No) };
    Ok(())
}

// ---- shared bytes: the tear rule (TA-D11, TA-ORCH-13, design §5.6) ---------------------------

/// The isTypedArray argument of GetValueFromBuffer and SetValueInBuffer (§25.1.3.15,
/// §25.1.3.17): it sets the tear rule of a plain (Unordered, §29) access to shared bytes
/// ([`read_raw`], [`write_raw`]). Non-shared bytes ignore it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IsTypedArray {
    /// true: a TypedArray element (TypedArrayGetElement, TypedArraySetElement, and
    /// GetValueFromBuffer and SetValueInBuffer of a TypedArray). One racy access of the
    /// element width (`shared_mem`), so the element does not tear: IsNoTearConfiguration (§25.1.3.12) is true
    /// for the unclamped integer types, and the other types allow it. A TypedArray element is
    /// aligned to its size (a byte offset that is a multiple of the size, on a page-aligned
    /// shared block); a debug build checks it.
    Yes,
    /// false: a DataView access (GetViewValue, SetViewValue: any byte index) or a byte copy
    /// (CopyDataBlockBytes). One racy 1-byte access per byte: the access may tear.
    No,
}

impl IsTypedArray {
    /// The isTypedArray argument of the ABI pair `Cx::get_value_from_buffer` and
    /// `Cx::set_value_in_buffer`: true, the TypedArray form (a DataView uses
    /// `Cx::data_view_get_value`). A byte index that is not a multiple of the element size is
    /// no TypedArray element (no TypedArray can make it), so it goes byte by byte (`No`) and the
    /// access stays aligned.
    fn abi_index(index: u64, size: usize) -> IsTypedArray {
        if index.is_multiple_of(size as u64) {
            IsTypedArray::Yes
        } else {
            IsTypedArray::No
        }
    }
}

/// [`read_raw`] of shared bytes. `Yes`: one racy load of the element width. `No`: one racy
/// 1-byte load per byte.
///
/// The final form of route TA-SHARED-MIXED-WIDTH (TypedArray TA-4, V13-D8; design §5.6): two
/// threads may access the same shared bytes with two widths (two TypedArrays of two element
/// types, a DataView and a TypedArray, or `Atomics` and a plain access). Each access is one
/// `ep9_platform::shared_mem` op: inline asm outside the Rust model (a plain machine load or
/// store of the width, single-copy atomic when aligned on aarch64 and x86-64), so a mixed-size
/// access is no undefined behavior in Rust. Under Miri the ops are Rust atomics.
///
/// # Safety
/// As [`read_raw`].
#[inline]
unsafe fn read_shared(p: *mut u8, size: usize, ita: IsTypedArray) -> u64 {
    if ita == IsTypedArray::Yes {
        debug_assert!(
            p.addr().is_multiple_of(size),
            "a TypedArray element is aligned"
        );
        #[cfg(test)]
        note_plain_shared(size);
        // SAFETY: aligned to `size` (caller), inside a live store; `shared_mem` (TA-D11).
        return unsafe { shared_mem::load_racy(p, size) };
    }
    let mut x = 0u64;
    for i in 0..size {
        #[cfg(test)]
        note_plain_shared(1);
        // SAFETY: inside a live store (caller), one byte at a time (TA-D11).
        let byte = unsafe { shared_mem::load_racy(p.add(i), 1) };
        x |= byte << (8 * i);
    }
    x
}

/// [`write_raw`] of shared bytes, with the rules of [`read_shared`].
///
/// # Safety
/// As [`read_raw`].
#[inline]
unsafe fn write_shared(p: *mut u8, size: usize, x: u64, ita: IsTypedArray) {
    if ita == IsTypedArray::Yes {
        debug_assert!(
            p.addr().is_multiple_of(size),
            "a TypedArray element is aligned"
        );
        #[cfg(test)]
        note_plain_shared(size);
        // SAFETY: as `read_shared`.
        unsafe { shared_mem::store_racy(p, size, x) };
        return;
    }
    for i in 0..size {
        #[cfg(test)]
        note_plain_shared(1);
        // SAFETY: as `read_shared`, one byte at a time.
        unsafe { shared_mem::store_racy(p.add(i), 1, x >> (8 * i)) };
    }
}

// ---- TA-2 fixer (N1): a SharedArrayBuffer block shared across isolates (H22-Q8) ------------
//
// A SharedArrayBuffer object belongs to one isolate; its block (`Arc<SharedBlock>`) may go to
// another isolate on another thread, which makes its own SharedArrayBuffer on it. Each object
// owns its own table entry from birth (`new_buffer_object`) and holds one `Arc` clone there;
// the last clone frees the block. Each isolate counts the committed bytes of the block once
// per object that it makes on it (TA-ORCH-4; TA-4 TA-ATOMICS decides the count of a block
// that another isolate grows).

/// The block of the SharedArrayBuffer `b` for another isolate: one `Arc` clone. A TypeError
/// if `b` is not a SharedArrayBuffer made here (the brand). Not a GC point.
pub(crate) fn shared_block_of(rt: &Runtime, b: u64) -> BufResult<Arc<SharedBlock>> {
    match buffer_class(rt, b) {
        Some(ObjectClass::SharedArrayBuffer) => Ok(shared_block(rt, b)),
        _ => Err(Fail::Type("not a SharedArrayBuffer")),
    }
}

/// A new SharedArrayBuffer of this isolate with prototype `proto` on `block` (the block of a
/// SharedArrayBuffer of any isolate): the same bytes, the block's byte length now and its
/// maximum. It owns its entry from birth and holds one `Arc` clone in it. A RangeError if the
/// heap refuses the committed bytes as external bytes. GC point.
pub(crate) fn adopt_shared(rt: &Runtime, proto: u64, block: Arc<SharedBlock>) -> BufResult<u64> {
    rt.buffers.drain_dead();
    let len = block.byte_length() as u64;
    let max = block.max().map(|m| m as u64);
    let committed = block.committed_bytes();
    // GC points: `b` lives in a Rust local (CSS); `block` is Rust memory with no Value.
    let b = new_buffer_object(rt, proto, ObjectClass::SharedArrayBuffer, len, max);
    add_external(rt, committed)?;
    if matches!(block.mem, Bytes::Host(..)) {
        object::engine_slot_set(rt, b, slot::FLAGS, int32_bits(flag::HOST));
    }
    let i = entry_index(b).expect("an engine buffer has its entry");
    rt.buffers
        .set_store(i, Some(Store::Shared(block)), committed);
    object::engine_slot_set(rt, b, slot::STORE, int32_bits(i as i32));
    Ok(b)
}

/// True if `a` and `b` are SharedArrayBuffers made here on the same block (the block test of
/// SharedArrayBuffer.prototype.slice: `new.[[ArrayBufferData]] is O.[[ArrayBufferData]]`):
/// the serial numbers agree, never an address (H12). False if either is not one (the brand).
/// Not a GC point.
pub(crate) fn is_same_shared_block(rt: &Runtime, a: u64, b: u64) -> bool {
    let shared = |v| buffer_class(rt, v) == Some(ObjectClass::SharedArrayBuffer);
    shared(a) && shared(b) && shared_block(rt, a).serial() == shared_block(rt, b).serial()
}

// ---- byte runs between a store and Rust memory (`abi/host_forms.rs`) --------------------------

/// Appends the bytes `[index, index + count)` of the buffer `b` to `out`; no byte is no access, so
/// `b` is not looked at then. Not a GC point.
pub(crate) fn read_bytes(
    rt: &Runtime,
    b: u64,
    index: u64,
    count: u64,
    out: &mut Vec<u8>,
) -> BufResult<()> {
    if count == 0 {
        return Ok(());
    }
    let n = usize::try_from(count)
        .map_err(|_| Fail::Range("Offset is outside the bounds of the buffer"))?;
    let src = checked_range(rt, b, index, n)?;
    out.reserve(n);
    let dst = out.spare_capacity_mut().as_mut_ptr().cast::<u8>();
    if is_shared(b) {
        // SAFETY: `src` was checked against the live store, and `dst` has room for `n` bytes that
        // only this call can reach; `copy_racy` reads the shared bytes outside the Rust model
        // (TA-D11).
        unsafe { shared_mem::copy_racy(dst, src, n) };
    } else {
        // SAFETY: `src` was checked against the live, non-shared store, and `dst` is `n` bytes of
        // spare capacity of `out`, which is no part of a store.
        unsafe { core::ptr::copy_nonoverlapping(src, dst, n) };
    }
    // SAFETY: the `n` bytes after the old length are written (above) and inside the capacity.
    unsafe { out.set_len(out.len() + n) };
    Ok(())
}

/// Writes `bytes` to the buffer `b` from byte `index` on; no byte is no access, as [`read_bytes`].
/// Not a GC point.
pub(crate) fn write_bytes(rt: &Runtime, b: u64, index: u64, bytes: &[u8]) -> BufResult<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    let n = bytes.len();
    let dst = checked_range(rt, b, index, n)?;
    if is_shared(b) {
        // SAFETY: `dst` was checked against the live store and `bytes` is a Rust slice of `n`
        // bytes; `copy_racy` writes the shared bytes outside the Rust model (TA-D11).
        unsafe { shared_mem::copy_racy(dst, bytes.as_ptr(), n) };
    } else {
        // SAFETY: `dst` was checked against the live, non-shared store, and `bytes` is a Rust
        // slice, which is no part of a store.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, n) };
    }
    Ok(())
}

/// Gives `f` the bytes `[index, index + count)` of the ArrayBuffer `b` to write into; no byte is no
/// access, as [`read_bytes`]. Not a GC point.
pub(crate) fn fill_bytes<R>(
    rt: &Runtime,
    b: u64,
    index: u64,
    count: u64,
    f: impl FnOnce(&mut [u8]) -> R,
) -> BufResult<R> {
    if count == 0 {
        return Ok(f(&mut []));
    }
    let n = usize::try_from(count)
        .map_err(|_| Fail::Range("Offset is outside the bounds of the buffer"))?;
    let dst = checked_range(rt, b, index, n)?;
    if is_shared(b) {
        return Err(Fail::Type("Receiver is not an ArrayBuffer"));
    }
    // SAFETY: `dst` was checked against the live, non-shared store, whose bytes all have a value (a
    // new store is zeros). `f` cannot reach the store in another way while the slice lives: it has no
    // `Runtime` (the caller holds the `Cx`), so it runs no JS and no GC, and only this thread uses a
    // store that is not shared.
    Ok(f(unsafe { core::slice::from_raw_parts_mut(dst, n) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The views of an entry against a list, for each length and each set of views that a GC keeps.
    #[test]
    fn the_views_keep_their_order() {
        for n in 0..=8u32 {
            for kept in 0..1u64 << n {
                let mut e = Entry::FREE;
                let mut want: Vec<u64> = (0..n).map(|i| int32_bits(i as i32)).collect();
                want.iter().for_each(|&v| e.push_view(v));
                assert!(e.views().eq(want.iter().copied()));
                let keep = |v: u64| kept >> int32_of(v) & 1 != 0;
                e.retain_views(keep);
                want.retain(|&v| keep(v));
                assert!(e.views().eq(want.iter().copied()), "{kept:b} of {n}");
                assert_eq!(e.first == UNDEFINED, want.is_empty());
                // The next one comes last.
                e.push_view(int32_bits(9));
                want.push(int32_bits(9));
                assert_eq!(e.take_views(), want);
                assert_eq!(e.views().count(), 0);
            }
        }
    }
}

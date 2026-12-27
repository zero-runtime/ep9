//! Tests only: random steps on an allocator against a map of the blocks that are in use.
//!
//! After each step: no block overlaps another one, each has its alignment and at least its size, and each block
//! holds the bytes that the test wrote into it, up to its free. The seeds are fixed.

use std::alloc::{Allocator, Layout};
use std::collections::BTreeMap;
use std::ptr::NonNull;

/// Miri needs up to 0.1 s for a step.
pub(crate) const STEPS: usize = if cfg!(miri) { 400 } else { 1_000_000 };

/// splitmix64.
pub(crate) struct Rng(pub(crate) u64);

impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// From 0 to `n - 1`.
    pub(crate) fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub(crate) fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    /// Up to `1 << bits`, each number of digits as often as the others.
    pub(crate) fn size(&mut self, bits: usize) -> usize {
        let top = 1 << self.below(bits + 1);
        1 + self.below(top)
    }
}

/// The places of a block that the test writes and reads: all of a small one, the ends and 8 more of a large one.
fn spots(len: usize) -> impl Iterator<Item = usize> {
    let all = if len <= 128 { len } else { 32 };
    let more = if len <= 128 { 0..0 } else { 1..9 };
    (0..all)
        .chain(more.map(move |i| len / 9 * i))
        .chain(len.max(all + 32) - 32..len)
        .filter(move |&at| at < len)
}

fn mark(seed: u64, at: usize) -> u8 {
    (seed as usize ^ (at.wrapping_mul(31))) as u8
}

struct Block {
    ptr: NonNull<u8>,
    layout: Layout,
    /// The bytes that the allocator gave.
    len: usize,
    seed: u64,
}

impl Block {
    fn new(given: NonNull<[u8]>, layout: Layout, seed: u64) -> Block {
        let block = Block {
            ptr: given.cast(),
            layout,
            len: given.len(),
            seed,
        };
        assert!(block.len >= layout.size(), "{} for {layout:?}", block.len);
        assert!(block.ptr.addr().get().is_multiple_of(layout.align()));
        for at in spots(block.len) {
            // SAFETY: the allocator gave `len` bytes.
            unsafe { block.ptr.add(at).write(mark(seed, at)) };
        }
        block
    }

    fn check(&self, len: usize) {
        for at in spots(self.len).filter(|&at| at < len) {
            // SAFETY: the block has these bytes, and the test wrote them.
            let byte = unsafe { self.ptr.add(at).read() };
            assert_eq!(byte, mark(self.seed, at), "byte {at} of {:?}", self.layout);
        }
    }

    /// With any size that fits the block.
    fn free(self, a: &impl Allocator, rng: &mut Rng) {
        self.check(self.len);
        let layout = self.any_layout(rng);
        // SAFETY: the block is of this allocator, and nothing uses it any more.
        unsafe { a.deallocate(self.ptr, layout) };
    }

    fn any_layout(&self, rng: &mut Rng) -> Layout {
        let more = rng.below(self.len - self.layout.size() + 1);
        Layout::from_size_align(self.layout.size() + more, self.layout.align()).unwrap()
    }
}

pub(crate) struct Model {
    pub(crate) rng: Rng,
    live: Vec<Block>,
    /// The start and the end of each block that is no empty one.
    ranges: BTreeMap<usize, usize>,
    /// The largest size has so many bits.
    bits: usize,
    most: usize,
}

impl Model {
    pub(crate) fn new(seed: u64, bits: usize, most: usize) -> Model {
        Model {
            rng: Rng(seed),
            live: Vec::new(),
            ranges: BTreeMap::new(),
            bits,
            most,
        }
    }

    fn layout(&mut self) -> Layout {
        let rng = &mut self.rng;
        let size = if rng.one_in(50) {
            0
        } else {
            // Large blocks take nearly all of the time, and the pool has a test of its own.
            let bits = if rng.one_in(10) { 23 } else { 14 };
            rng.size(self.bits.min(bits))
        };
        let align = match rng.below(2_000) {
            0 => 2 << 20,
            1..5 => 64 << 10,
            5..25 => 4 << 10,
            _ => 1 << rng.below(7),
        };
        Layout::from_size_align(size, align).unwrap()
    }

    fn add(&mut self, block: Block) {
        let (from, to) = (block.ptr.addr().get(), block.ptr.addr().get() + block.len);
        if from < to {
            let before = self.ranges.range(..to).next_back();
            assert!(
                before.is_none_or(|(_, &end)| end <= from),
                "{from:#x}..{to:#x} overlaps a block in use"
            );
            self.ranges.insert(from, to);
        }
        self.live.push(block);
    }

    fn take_out(&mut self) -> Option<Block> {
        if self.live.is_empty() {
            return None;
        }
        // Often the newest one: that is the case of a stack.
        let i = match self.rng.one_in(3) {
            true => self.live.len() - 1,
            false => self.rng.below(self.live.len()),
        };
        let block = self.live.swap_remove(i);
        if block.len > 0 {
            self.ranges.remove(&block.ptr.addr().get());
        }
        Some(block)
    }

    pub(crate) fn step(&mut self, a: &impl Allocator) {
        let what = self.rng.below(100);
        let seed = self.rng.next();
        if what < 45 && self.live.len() < self.most {
            let layout = self.layout();
            let given = match what < 5 {
                false => a.allocate(layout),
                true => a.allocate_zeroed(layout),
            }
            .unwrap();
            if what < 5 {
                for at in spots(given.len()) {
                    // SAFETY: the allocator gave these bytes, and all of them are 0.
                    assert_eq!(unsafe { given.cast::<u8>().add(at).read() }, 0);
                }
            }
            return self.add(Block::new(given, layout, seed));
        }
        let Some(block) = self.take_out() else {
            return;
        };
        if what < 80 {
            return block.free(a, &mut self.rng);
        }
        block.check(block.len);
        let old = block.any_layout(&mut self.rng);
        let align = match self.rng.one_in(10) {
            true => self.layout().align(),
            false => old.align(),
        };
        let layout = |size| Layout::from_size_align(size, align).unwrap();
        // SAFETY: a block of this allocator with a layout that fits; the old pointer is not used again.
        let (given, new, kept) = unsafe {
            if what < 90 {
                let bits = if self.rng.one_in(10) { 20 } else { 12 };
                let new = layout(old.size() + self.rng.size(self.bits.min(bits)));
                let given = match what < 82 {
                    false => a.grow(block.ptr, old, new),
                    true => a.grow_zeroed(block.ptr, old, new),
                };
                (given, new, old.size())
            } else {
                let new = layout(self.rng.below(old.size() + 1));
                (a.shrink(block.ptr, old, new), new, new.size())
            }
        };
        let given = given.unwrap();
        let moved = Block {
            ptr: given.cast(),
            ..block
        };
        moved.check(kept);
        if what < 82 {
            for at in spots(new.size()).filter(|&at| at >= kept) {
                // SAFETY: the allocator gave these bytes, and the new ones are 0.
                assert_eq!(unsafe { given.cast::<u8>().add(at).read() }, 0);
            }
        }
        self.add(Block::new(given, new, seed));
    }

    pub(crate) fn free_all(&mut self, a: &impl Allocator) {
        while let Some(block) = self.take_out() {
            block.free(a, &mut self.rng);
        }
        assert!(self.ranges.is_empty());
    }

    /// All blocks are gone at once, as after the reset of an arena. Checks their bytes for the last time.
    pub(crate) fn forget_all(&mut self) {
        for block in self.live.drain(..) {
            block.check(block.len);
        }
        self.ranges.clear();
    }

    pub(crate) fn live(&self) -> usize {
        self.live.len()
    }
}

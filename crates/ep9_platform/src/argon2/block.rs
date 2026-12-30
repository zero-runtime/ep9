//! [`Block`], [`Instance`], and [`Position`] — the working set of the compression loop.

use super::params::{Algorithm, BLOCK_SIZE, Params, QWORDS_IN_BLOCK, SYNC_POINTS, Version};
#[cfg(test)]
use super::params::{Memory, TagLen};

// ---------------------------------------------------------------------------
// Block
// ---------------------------------------------------------------------------

/// A 1 KiB Argon2 memory block: 128 little-endian 64-bit words.
///
/// `#[repr(C, align(64))]` keeps blocks cache-line aligned for SIMD loads/stores.
#[derive(Clone, Copy)]
#[repr(C, align(64))]
pub(super) struct Block(pub(super) [u64; QWORDS_IN_BLOCK]);

impl Block {
    /// An all-zero block.
    pub(super) const ZERO: Block = Block([0; QWORDS_IN_BLOCK]);

    /// Set every byte of the block to `byte`.
    #[cfg(test)]
    #[inline]
    pub(super) fn fill(&mut self, byte: u8) {
        let word = u64::from_ne_bytes([byte; 8]);
        self.0 = [word; QWORDS_IN_BLOCK];
    }

    /// Copy `src` into `self`.
    #[cfg(test)]
    #[inline]
    pub(super) fn copy_from(&mut self, src: &Block) {
        self.0 = src.0;
    }

    /// `self ^= src`, word by word.
    #[inline]
    pub(super) fn xor_with(&mut self, src: &Block) {
        for i in 0..QWORDS_IN_BLOCK {
            self.0[i] ^= src.0[i];
        }
    }

    /// Read 128 little-endian `u64`s out of `bytes`.
    #[inline]
    pub(super) fn load_le(&mut self, bytes: &[u8; BLOCK_SIZE]) {
        for (word, chunk) in self.0.iter_mut().zip(bytes.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*chunk);
        }
    }

    /// Write 128 little-endian `u64`s into `out`.
    #[inline]
    pub(super) fn store_le(&self, out: &mut [u8; BLOCK_SIZE]) {
        for (word, chunk) in self.0.iter().zip(out.as_chunks_mut::<8>().0) {
            *chunk = word.to_le_bytes();
        }
    }

    /// [`Block::load_le`] as a constructor.
    #[cfg(test)]
    #[inline]
    #[must_use]
    pub(super) fn from_le_bytes(bytes: &[u8; BLOCK_SIZE]) -> Block {
        let mut b = Block::ZERO;
        b.load_le(bytes);
        b
    }

    /// [`Block::store_le`] into a fresh array.
    #[allow(clippy::wrong_self_convention)]
    #[inline]
    #[must_use]
    pub(super) fn to_le_bytes(&self) -> [u8; BLOCK_SIZE] {
        let mut out = [0u8; BLOCK_SIZE];
        self.store_le(&mut out);
        out
    }

    /// A raw byte view of the block, in native byte order.
    #[cfg(test)]
    #[inline]
    #[must_use]
    pub(super) fn as_bytes(&self) -> &[u8; BLOCK_SIZE] {
        // SAFETY: `[u64; 128]` and `[u8; 1024]` have the same size, `u8` has
        // alignment 1, `[u64]` has no padding, and every bit pattern is a valid `u8`.
        unsafe { &*self.0.as_ptr().cast::<[u8; BLOCK_SIZE]>() }
    }

    /// Pointer to word 0, for SIMD loads.
    #[allow(dead_code)]
    #[inline]
    #[must_use]
    pub(super) fn as_ptr(&self) -> *const u64 {
        self.0.as_ptr()
    }

    /// Mutable pointer to word 0, for SIMD stores.
    #[allow(dead_code)]
    #[inline]
    #[must_use]
    pub(super) fn as_mut_ptr(&mut self) -> *mut u64 {
        self.0.as_mut_ptr()
    }
}

impl Default for Block {
    #[inline]
    fn default() -> Block {
        Block::ZERO
    }
}

impl core::ops::Index<usize> for Block {
    type Output = u64;
    #[inline]
    fn index(&self, index: usize) -> &u64 {
        &self.0[index]
    }
}

impl core::ops::IndexMut<usize> for Block {
    #[inline]
    fn index_mut(&mut self, index: usize) -> &mut u64 {
        &mut self.0[index]
    }
}

impl PartialEq for Block {
    /// Word-wise equality (not constant time).
    #[inline]
    fn eq(&self, other: &Block) -> bool {
        self.0 == other.0
    }
}

impl Eq for Block {}

impl core::fmt::Debug for Block {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "Block([{:#018x}, {:#018x}, .., {:#018x}])",
            self.0[0],
            self.0[1],
            self.0[QWORDS_IN_BLOCK - 1]
        )
    }
}

// ---------------------------------------------------------------------------
// Position
// ---------------------------------------------------------------------------

/// Where the compression loop currently is (`argon2_position_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub(super) struct Position {
    /// Pass index, `0..instance.passes`.
    pub(super) pass: u32,
    /// Lane index, `0..instance.lanes`.
    pub(super) lane: u32,
    /// Slice index, `0..SYNC_POINTS`.
    pub(super) slice: u32,
    /// Block index inside the segment, `0..instance.segment_length`.
    pub(super) index: u32,
}

impl Position {
    /// Build a position.
    #[inline]
    #[must_use]
    pub(super) const fn new(pass: u32, lane: u32, slice: u32, index: u32) -> Position {
        Position {
            pass,
            lane,
            slice,
            index,
        }
    }
}

// ---------------------------------------------------------------------------
// Instance
// ---------------------------------------------------------------------------

/// A live Argon2 computation (`argon2_instance_t`).
///
/// Module-private wrapper borrowing the block arena as a raw pointer so
/// [`super::fill_block::FillSegmentFn`] can write disjoint lane segments through a
/// shared `&Instance`. Layout fields are read-only once constructed from validated [`Params`].
#[derive(Debug)]
pub(super) struct Instance {
    memory: *mut Block,
    memory_len: usize,
    /// `instance.version`.
    pub(super) version: Version,
    /// `instance.passes` (`t_cost`).
    pub(super) passes: u32,
    /// `instance.memory_blocks`.
    #[allow(dead_code)]
    pub(super) memory_blocks: u32,
    /// `instance.segment_length`.
    pub(super) segment_length: u32,
    /// `instance.lane_length` = `segment_length * SYNC_POINTS`.
    pub(super) lane_length: u32,
    /// `instance.lanes`.
    pub(super) lanes: u32,
    /// `instance.threads`, already clamped to `min(threads, lanes)`.
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    pub(super) threads: u32,
    /// `instance.type`.
    pub(super) algorithm: Algorithm,
}

impl Instance {
    /// Build an instance over an existing arena.
    ///
    /// # Safety
    ///
    /// `memory` must be valid for reads and writes of `memory_len` `Block`s,
    /// 64-byte aligned, and must outlive every use of the returned `Instance`.
    /// `memory_len` must equal `params.memory_blocks() as usize`.
    #[must_use]
    pub(super) unsafe fn new(
        memory: *mut Block,
        memory_len: usize,
        algorithm: Algorithm,
        version: Version,
        params: &Params,
    ) -> Instance {
        let (memory_blocks, segment_length, lane_length) = params.memory_layout();
        Instance {
            memory,
            memory_len,
            version,
            passes: params.passes(),
            memory_blocks,
            segment_length,
            lane_length,
            lanes: params.lanes(),
            threads: params.effective_threads(),
            algorithm,
        }
    }

    /// Raw arena pointer.
    #[inline]
    #[must_use]
    pub(super) fn memory_ptr(&self) -> *mut Block {
        self.memory
    }

    /// Number of blocks the arena holds.
    #[inline]
    #[must_use]
    pub(super) fn memory_len(&self) -> usize {
        self.memory_len
    }

    /// Pointer to block `index`.
    ///
    /// # Safety
    ///
    /// `index` must be `< self.memory_len()`.
    #[inline]
    #[must_use]
    pub unsafe fn block_ptr(&self, index: u32) -> *mut Block {
        debug_assert!((index as usize) < self.memory_len);
        // SAFETY: the caller guarantees `index` is in bounds.
        unsafe { self.memory.add(index as usize) }
    }

    /// Shared reference to block `index`.
    ///
    /// # Safety
    ///
    /// `index` must be `< self.memory_len()`, and no `&mut Block` to the same
    /// index may be live.
    #[inline]
    #[must_use]
    pub unsafe fn block(&self, index: u32) -> &Block {
        // SAFETY: guaranteed by the caller.
        unsafe { &*self.block_ptr(index) }
    }

    /// Exclusive reference to block `index`, through a shared `&self`.
    ///
    /// # Safety
    ///
    /// `index` must be `< self.memory_len()`, and no other reference to that
    /// block may be live.
    #[inline]
    #[must_use]
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn block_mut(&self, index: u32) -> &mut Block {
        // SAFETY: guaranteed by the caller.
        unsafe { &mut *self.block_ptr(index) }
    }

    /// Whether this position uses data-independent addressing.
    #[inline]
    #[must_use]
    pub fn data_independent_addressing(&self, position: &Position) -> bool {
        matches!(self.algorithm, Algorithm::Argon2i)
            || (matches!(self.algorithm, Algorithm::Argon2id)
                && position.pass == 0
                && position.slice < SYNC_POINTS / 2)
    }

    /// Whether `fill_segment` XORs into existing blocks (`V0x13` from pass 1 on).
    #[inline]
    #[must_use]
    pub fn with_xor(&self, pass: u32) -> bool {
        !matches!(self.version, Version::V0x10) && pass != 0
    }

    /// The seed block `fill_segment` builds for data-independent addressing.
    #[inline]
    #[must_use]
    pub fn address_input_block(&self, position: &Position) -> Block {
        let mut b = Block::ZERO;
        b.0[0] = u64::from(position.pass);
        b.0[1] = u64::from(position.lane);
        b.0[2] = u64::from(position.slice);
        b.0[3] = u64::from(self.memory_blocks);
        b.0[4] = u64::from(self.passes);
        b.0[5] = u64::from(self.algorithm.as_u32());
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_is_1kib_and_64_byte_aligned() {
        assert_eq!(size_of::<Block>(), BLOCK_SIZE);
        assert_eq!(align_of::<Block>(), 64);
    }

    #[test]
    fn le_round_trip_and_ops() {
        let mut bytes = [0u8; BLOCK_SIZE];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = (i % 251) as u8;
        }
        let b = Block::from_le_bytes(&bytes);
        assert_eq!(b.0[0], u64::from_le_bytes([0, 1, 2, 3, 4, 5, 6, 7]));
        assert_eq!(b.to_le_bytes(), bytes);

        let mut a = Block::ZERO;
        a.fill(0xF0);
        let mut c = Block::ZERO;
        c.fill(0x0F);
        a.xor_with(&c);
        assert!(a.as_bytes().iter().all(|&x| x == 0xFF));
        a.copy_from(&c);
        assert_eq!(a, c);
    }

    #[test]
    fn with_xor_and_addressing() {
        let params = Params::builder()
            .memory(Memory::kib(1 << 12))
            .passes(2)
            .lanes(1)
            .tag_len(TagLen::bytes(32))
            .build()
            .expect("params");
        let mut arena = [Block::ZERO; 2];
        // SAFETY: `arena` outlives `inst` and is not indexed here.
        let inst = unsafe {
            Instance::new(
                arena.as_mut_ptr(),
                arena.len(),
                Algorithm::Argon2id,
                Version::V0x13,
                &params,
            )
        };
        assert!(!inst.with_xor(0));
        assert!(inst.with_xor(1));
        assert!(inst.data_independent_addressing(&Position::new(0, 0, 0, 0)));
        assert!(inst.data_independent_addressing(&Position::new(0, 0, 1, 0)));
        assert!(!inst.data_independent_addressing(&Position::new(0, 0, 2, 0)));
        assert!(!inst.data_independent_addressing(&Position::new(1, 0, 0, 0)));
    }
}

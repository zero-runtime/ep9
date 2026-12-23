//! The code memory of one isolate for RegExp code: blocks that are freed and used again.
//!
//! ```text
//! CodeRange::process().alloc(512 KiB) -> OwnedCodeMemory (executable, W^X)
//!   chunk: [ code | free | code | code | free ............ ]    blocks of 64 bytes
//!   place: the first free run that is long enough             free: merged with its neighbours
//!   a chunk with no code in it goes back to the range (not the first one)
//! ```
//!
//! | Rule | Why |
//! |---|---|
//! | At most [`LIMIT`] bytes for each isolate. | The code range is one for the process. Patterns past the limit stay in the bytecode until others die. |
//! | From the first block that finds no room on, the arena is full until [`LIMIT_AGAIN`] or less is in use. | A program with no room does not make its code in vain, and one freed block does not wake all that wait. |
//! | A block is written once, in one window, before its code can run. | While a window is open on a host without per-thread W^X, its pages are not executable. This thread runs no RegExp code then, and no other code is in these chunks. |
//! | The owner of a block ([`crate::enter::Code`]) frees it when it drops, after its unwind data. | Then no exec of it is running: an exec borrows the `Code`. |

use std::io;

use ep9_platform::CodeRange;
use ep9_platform::jit::{OwnedCodeMemory, WxMode};

/// The length of a chunk.
const CHUNK: usize = 512 << 10;

/// The length of a block is a multiple of this, and so is its place.
const BLOCK: usize = 64;

/// The most code bytes of an isolate.
pub(crate) const LIMIT: usize = 8 << 20;

/// A full arena takes blocks again when not more than this is in use.
const LIMIT_AGAIN: usize = LIMIT / 4 * 3;

struct Chunk {
    memory: OwnedCodeMemory<'static>,
    /// The free runs (place, length), in order, never adjacent.
    free: Vec<(usize, usize)>,
}

/// The code memory of an isolate.
#[derive(Default)]
pub(crate) struct Arena {
    chunks: Vec<Option<Chunk>>,
    used: usize,
    /// No room at the last try, and not much was freed since ([`LIMIT_AGAIN`]).
    full: bool,
}

/// A part of a chunk. It is not `Copy`: the one that has it frees it, once.
#[derive(Debug)]
pub(crate) struct Block {
    chunk: usize,
    at: usize,
    len: usize,
}

impl Arena {
    /// The bytes in use.
    pub(crate) fn used(&self) -> usize {
        self.used
    }

    /// Whether the arena is full: [`Arena::install`] will not find room.
    pub(crate) fn is_full(&self) -> bool {
        self.full
    }

    /// The chunks that the arena holds.
    pub(crate) fn chunks(&self) -> usize {
        self.chunks.iter().flatten().count()
    }

    /// Writes `bytes` to a new block and makes it executable. The block and its address; an error
    /// of the system, or [`Arena::is_full`].
    pub(crate) fn install(&mut self, bytes: &[u8]) -> io::Result<(Block, usize)> {
        let len = bytes.len().next_multiple_of(BLOCK);
        self.full |= self.used + len > LIMIT;
        if self.full {
            return Err(io::ErrorKind::OutOfMemory.into());
        }
        let block = match self.place(len) {
            Some(block) => block,
            None => {
                self.grow(len)?;
                self.place(len)
                    .expect("a new chunk has room for what it was made for")
            }
        };
        self.used += len;
        match self.write(&block, bytes) {
            Ok(address) => Ok((block, address)),
            Err(e) => {
                self.free(block);
                Err(e)
            }
        }
    }

    fn write(&mut self, block: &Block, bytes: &[u8]) -> io::Result<usize> {
        let memory = &mut self.chunk(block.chunk).memory;
        let mut window = memory.open_write(block.at, bytes.len())?;
        window.bytes().copy_from_slice(bytes);
        window.close()?;
        Ok(memory.memory().exec_addr(block.at))
    }

    fn chunk(&mut self, i: usize) -> &mut Chunk {
        self.chunks[i].as_mut().expect("a block is in a live chunk")
    }

    /// The first free run of `len` bytes.
    fn place(&mut self, len: usize) -> Option<Block> {
        for (chunk, c) in self.chunks.iter_mut().enumerate() {
            let Some(c) = c else { continue };
            let Some(i) = c.free.iter().position(|&(_, free)| free >= len) else {
                continue;
            };
            let (at, free) = c.free[i];
            if free == len {
                c.free.remove(i);
            } else {
                c.free[i] = (at + len, free - len);
            }
            return Some(Block { chunk, at, len });
        }
        None
    }

    fn grow(&mut self, len: usize) -> io::Result<()> {
        let range = CodeRange::process().map_err(io::Error::other)?;
        let memory = OwnedCodeMemory::commit(range.alloc(len.max(CHUNK))?, WxMode::DEFAULT)?;
        let chunk = Chunk {
            free: vec![(0, memory.memory().len())],
            memory,
        };
        match self.chunks.iter_mut().find(|c| c.is_none()) {
            Some(place) => *place = Some(chunk),
            None => self.chunks.push(Some(chunk)),
        }
        Ok(())
    }

    /// Takes the block back. No code of it runs, and none will.
    pub(crate) fn free(&mut self, block: Block) {
        self.used -= block.len;
        self.full &= self.used > LIMIT_AGAIN;
        let chunk = self.chunk(block.chunk);
        let free = &mut chunk.free;
        let i = free.partition_point(|&(at, _)| at < block.at);
        free.insert(i, (block.at, block.len));
        if i + 1 < free.len() && free[i].0 + free[i].1 == free[i + 1].0 {
            free[i].1 += free.remove(i + 1).1;
        }
        if i > 0 && free[i - 1].0 + free[i - 1].1 == free[i].0 {
            free[i - 1].1 += free.remove(i).1;
        }
        let empty = free[..] == [(0, chunk.memory.memory().len())];
        if empty && block.chunk > 0 {
            self.chunks[block.chunk] = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocks of many lengths, freed in another order: no two live ones overlap, the free runs come
    /// together again, and an empty chunk goes back.
    #[test]
    fn blocks_are_used_again() {
        let mut arena = Arena::default();
        let mut live: Vec<(Block, usize, usize)> = Vec::new();
        let mut turn = 0usize;
        let mut most = 0;
        for i in 0..3000usize {
            // Up to 20 KiB; about 400 blocks at a time.
            let len = 1 + (i * 7919) % 20_000;
            let (block, address) = arena.install(&vec![0xcc; len]).expect("room");
            assert_eq!(address % BLOCK, 0);
            for (_, other, n) in &live {
                assert!(address + len <= *other || other + n <= address, "overlap");
            }
            live.push((block, address, len));
            most = most.max(arena.chunks());
            if live.len() > 400 {
                turn = (turn * 31 + 17) % live.len();
                arena.free(live.swap_remove(turn).0);
            }
        }
        let sum: usize = live.iter().map(|b| b.2.next_multiple_of(BLOCK)).sum();
        assert_eq!(arena.used(), sum);
        // 400 blocks of 10 KiB are 8 chunks; the rest is what lies free between blocks.
        assert!((8..=14).contains(&most), "{most} chunks");
        for (block, ..) in live {
            arena.free(block);
        }
        assert_eq!((arena.used(), arena.chunks()), (0, 1));
        let chunk = arena.chunks[0].as_ref().expect("the first chunk");
        assert_eq!(chunk.free, [(0, chunk.memory.memory().len())]);
    }

    /// At the limit there is no code; there is room again when a part of it is free, not at the
    /// first free block.
    #[test]
    fn the_limit_holds() {
        let mut arena = Arena::default();
        let bytes = vec![0xcc; LIMIT / 16];
        let mut live: Vec<Block> = (0..16)
            .map(|_| arena.install(&bytes).expect("room").0)
            .collect();
        assert_eq!(arena.used(), LIMIT);
        assert!(!arena.is_full(), "nobody asked for more");
        for freed in 1..=4 {
            let full = arena.install(&[0xcc]).expect_err("the limit");
            assert_eq!(full.kind(), io::ErrorKind::OutOfMemory);
            assert!(arena.is_full());
            arena.free(live.pop().expect("a block"));
            assert_eq!(arena.is_full(), freed < 4, "{freed} of 16 blocks are free");
        }
        live.extend((0..4).map(|_| arena.install(&bytes).expect("room again").0));
        assert_eq!(arena.used(), LIMIT);
        for block in live {
            arena.free(block);
        }
        assert_eq!((arena.used(), arena.chunks()), (0, 1));
    }
}

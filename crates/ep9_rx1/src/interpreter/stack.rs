// Copyright 2011 the V8 project authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Ported for ep9 from V8 src/regexp/regexp-interpreter.cc (class BacktrackStack) and
// src/regexp/regexp-stack.h (kMaximumStackSize) at 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0.
// The V8 licence text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)").

//! The backtrack stack of the interpreter (V8 `BacktrackStack`): backtrack targets (byte
//! offsets into the code), saved positions and saved register values, as `i32`.
//!
//! ```text
//! push(v):  len == limit -> refused (the run ends with StackOverflow)
//!           else v on top
//! limit:    MAX_ENTRIES (V8: 64 MB of int), or a smaller cap for a test (Limits)
//! ```
//!
//! The stack lives in the caller's scratch memory, so its buffer is reused from one exec to
//! the next; [`BacktrackStack::trim`] drops a buffer above [`KEEP_BYTES`].

/// V8 `BacktrackStack::kMaxSize`: `RegExpStack::kMaximumStackSize` (64 MB) over the size of
/// one entry (4 bytes). The same in debug and release builds.
pub const MAX_ENTRIES: usize = 16_777_216;

/// A buffer above this many bytes is dropped after an exec (the RX0 rule of
/// `ep9_regexp`, `SCRATCH_KEEP_BYTES`), so one exec that backtracked a lot does not keep its
/// stack for the life of the isolate.
pub const KEEP_BYTES: usize = 1 << 20;

/// V8 `BacktrackStack`.
#[derive(Debug, Default)]
pub struct BacktrackStack {
    data: Vec<i32>,
}

impl BacktrackStack {
    /// An empty stack with no buffer.
    #[must_use]
    pub const fn new() -> BacktrackStack {
        BacktrackStack { data: Vec::new() }
    }

    /// Empties the stack (the buffer stays).
    pub(crate) fn clear(&mut self) {
        self.data.clear();
    }

    /// V8 `push`: false when the stack already holds `limit` entries (V8 pushes, then
    /// compares the size with `kMaxSize`; the result is the same).
    #[inline]
    #[must_use]
    pub(crate) fn push(&mut self, v: i32, limit: usize) -> bool {
        if self.data.len() >= limit {
            return false;
        }
        self.data.push(v);
        true
    }

    /// V8 `peek`. The code never reads an empty stack: the generator pushes the fail
    /// target first, so a panic here is a code generator bug (V8 `SBXCHECK`).
    #[inline]
    pub(crate) fn peek(&self) -> i32 {
        *self.data.last().expect("the backtrack stack is not empty")
    }

    /// V8 `pop` (a panic on an empty stack, as [`BacktrackStack::peek`]).
    #[inline]
    pub(crate) fn pop(&mut self) -> i32 {
        self.data.pop().expect("the backtrack stack is not empty")
    }

    /// V8 `sp`: the entry count.
    #[inline]
    pub(crate) fn sp(&self) -> i32 {
        // The count is at most MAX_ENTRIES (2^24).
        self.data.len() as i32
    }

    /// V8 `set_sp`: the stack shrinks to `sp` entries. V8 only shrinks it here (a
    /// `DCHECK_LE`); a larger value is a code generator bug and panics.
    #[inline]
    pub(crate) fn set_sp(&mut self, sp: i32) {
        let sp = usize::try_from(sp).expect("a stack pointer");
        assert!(sp <= self.data.len(), "the stack pointer only moves down");
        self.data.truncate(sp);
    }

    /// The entries now on the stack.
    #[must_use]
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// True when the stack holds nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// The bytes of the buffer.
    #[must_use]
    pub fn buffer_bytes(&self) -> usize {
        self.data.capacity() * size_of::<i32>()
    }

    /// Empties the stack and drops a buffer above [`KEEP_BYTES`].
    pub fn trim(&mut self) {
        if self.buffer_bytes() > KEEP_BYTES {
            self.data = Vec::new();
        } else {
            self.data.clear();
        }
    }
}

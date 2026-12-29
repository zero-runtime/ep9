//! Which T1 code ends (H38-Q4). The code memory of an isolate has a cap. A compile that finds no room
//! runs a round: it picks whole chunks whose code did little since the last round, puts their functions
//! back on T0 and gives the chunks back. A function that is hot again gets new code later.
//!
//! ```text
//! compile -> translate -> room?  yes -> place, publish
//!    |                    no  -> round:  Round::uses         what did each piece do, who holds it?
//!    |                                   plan                the chunks that go (this file)
//!    |                                   Round::end          their functions run in T0
//!    |                                   Round::unused       nothing names the chunk: release it
//!    |                                   TierCx::look        the hotness starts at 0 again
//!    |                    room now?  yes -> place, publish
//!    |                    no  -> TierCx::later: T0, and it asks again when it is hot (`again`)
//!    +-> the memory is full and no round is due (`Brake`): `later` at once, with no translate
//! ```
//!
//! A chunk is the unit, because published bytes never change (H38 D6): no code is written over old code
//! in a mapped chunk. So the code windows open only when a new object is written (H28-Q1).
//!
//! | Chunk | What happens |
//! |---|---|
//! | a frame or a word of the native stack holds a piece of it | it stays |
//! | no round looked at it yet, or it is the newest one | it stays |
//! | no piece ran since the last look | it can go |
//! | the pieces that ran take less than 1/4 of it, and more than 3/4 of the cap is in use | it can go too, after those |
//!
//! A round takes chunks until 1/8 of the cap is free, not more. So a program whose functions run in turn and
//! have a little more code than the cap keeps most of it. If all code that looks cold went, it would make
//! that code again and again. For the same reason the first round only looks: most functions had no sample
//! yet since they got their code.

use core::ops::Range;

/// The hotness that a function needs for new code: this, doubled for each of its ends
/// (`TierWord::ends`).
const AGAIN: u32 = 16;
/// The asks with no round after a round that gave little back: this, doubled for each such round in a
/// row, up to `GAP_MAX`. A function with ends waits for `GAP` asks after each round. A function that waits
/// asks once in 32 samples after 1 end, and once in 2,048 samples after 7 ends or more. So a function that is
/// hot alone, after other code was hot, gets its code after `GAP_MAX` such times at most: 80 million units
/// after 1 end, 5 billion after 7. (Measured after 600 functions ran 200 times in turn: 10 to 15 seconds.)
const GAP: u32 = 64;
const GAP_MAX: u32 = 256;

/// A round makes this part of the cap free, not more.
const PART: usize = 8;

/// True if a function whose code ended `ends` times is hot enough for new code.
pub(crate) fn again(ends: u32, hotness: u32) -> bool {
    cfg!(feature = "end-stress") || ends == 0 || hotness >= AGAIN << ends
}

/// When the next round may run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Brake {
    /// The last ask found no room.
    full: bool,
    /// The asks since the last round that got no translate.
    asks: u32,
    /// The gap after the last round; 0 after a round that gave enough back.
    gap: u32,
}

impl Brake {
    /// A function whose code ended `ends` times asks for code: is a translate worth it? False while the
    /// memory is full and no round is due.
    pub(crate) fn asks(&mut self, ends: u32) -> bool {
        if !self.full || self.due(ends) {
            return true;
        }
        self.asks += 1;
        false
    }

    /// An object of such a function found no room: does a round run now? A function that had code, or asked
    /// before, waits `GAP` asks at least: the code that would go for it is often of the same kind, and comes
    /// back in its turn. A new function does not wait for that.
    pub(crate) fn due(&self, ends: u32) -> bool {
        let gap = if ends == 0 { 0 } else { GAP };
        self.asks >= self.gap.max(gap)
    }

    /// An object found its room, or not.
    pub(crate) fn room(&mut self, found: bool) {
        self.full = !found;
    }

    /// A round gave `freed` bytes back; the cap is `cap`.
    pub(crate) fn ran(&mut self, freed: usize, cap: usize) {
        self.gap = if freed >= cap / PART {
            0
        } else {
            (self.gap * 2).clamp(GAP, GAP_MAX)
        };
        self.asks = 0;
    }
}

/// A piece of code, as the plan sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Piece {
    pub range: Range<usize>,
    /// Its function had a sample since the last look.
    pub ran: bool,
    /// A frame or a stack word can reach it.
    pub held: bool,
}

/// A chunk, as the plan sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chunk {
    pub range: Range<usize>,
    /// Length of the hot region whose `CodeRegistry` entries `pieces` covers (`range.len()` when
    /// unsplit, `cold_base` when split), used for the 1/4 active-code threshold.
    pub hot_len: usize,
    /// A round looked at it, and it is not the newest one.
    pub may_go: bool,
}

/// The chunks of `chunks` that go, by index. `pieces` holds the code in them, by address; `cap` is the
/// cap of the isolate, and `need` the length of the chunk that the caller wants. In the stress build each
/// chunk but the newest one goes, if nothing holds it.
pub(crate) fn plan(chunks: &[Chunk], pieces: &[Piece], cap: usize, need: usize) -> Vec<usize> {
    if cfg!(all(feature = "end-stress", not(test))) {
        let held = |c: &Chunk| {
            pieces[inside(&c.range, pieces, |p| p.range.start)]
                .iter()
                .any(|p| p.held)
        };
        return (0..chunks.len() - 1)
            .filter(|&i| !held(&chunks[i]))
            .collect();
    }
    let mut can: Vec<(usize, usize)> = Vec::new();
    for (i, chunk) in chunks.iter().enumerate().filter(|(_, c)| c.may_go) {
        let inside = &pieces[inside(&chunk.range, pieces, |p| p.range.start)];
        if inside.iter().any(|p| p.held) {
            continue;
        }
        let ran = inside.iter().filter(|p| p.ran).map(|p| p.range.len()).sum();
        if ran < chunk.hot_len / 4 {
            can.push((ran, i));
        }
    }
    can.sort_unstable();
    let mut left: usize = chunks.iter().map(|c| c.range.len()).sum();
    let warm = left > cap / 4 * 3;
    // An isolate can have more than its cap: other isolates came, and the share of each one went down.
    let stop = left.min(cap).saturating_sub(need.max(cap / PART));
    let mut go = Vec::new();
    for (ran, i) in can {
        if left <= stop || ran > 0 && !warm {
            break;
        }
        left -= chunks[i].range.len();
        go.push(i);
    }
    go
}

/// The index range of the items of `list` that start in `chunk`; `list` is by address.
pub(crate) fn inside<T>(
    chunk: &Range<usize>,
    list: &[T],
    start: impl Fn(&T) -> usize,
) -> Range<usize> {
    let from = list.partition_point(|p| start(p) < chunk.start);
    from..list.partition_point(|p| start(p) < chunk.end)
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: usize = 1 << 10;

    /// `n` chunks of 64 KiB; all but the last may go.
    fn chunks(n: usize) -> Vec<Chunk> {
        (0..n)
            .map(|i| Chunk {
                range: i * 64 * K..(i + 1) * 64 * K,
                hot_len: 64 * K,
                may_go: i + 1 != n,
            })
            .collect()
    }

    /// A piece of `len` KiB at `at` KiB in the chunk `chunk`.
    fn piece(chunk: usize, at: usize, len: usize, ran: bool, held: bool) -> Piece {
        let start = (chunk * 64 + at) * K;
        Piece {
            range: start..start + len * K,
            ran,
            held,
        }
    }

    #[test]
    fn cold_chunks_go_and_a_held_piece_keeps_its_chunk() {
        let pieces = [
            piece(0, 0, 8, false, false),
            piece(1, 0, 8, false, false),
            piece(1, 8, 8, false, true),
            piece(3, 0, 8, false, false),
        ];
        // Chunk 2 has no code at all; chunk 3 is the newest one.
        assert_eq!(plan(&chunks(4), &pieces, 16 << 20, 0), [0, 2]);
        // No round looked at chunk 0.
        let mut unseen = chunks(4);
        unseen[0].may_go = false;
        assert_eq!(plan(&unseen, &pieces, 16 << 20, 0), [2]);
    }

    /// The rest of the cold code stays: it can be the code of functions that run in turn.
    #[test]
    fn a_round_makes_an_eighth_of_the_cap_free() {
        let cold: Vec<_> = (0..32).map(|c| piece(c, 0, 64, false, false)).collect();
        let cap = 32 * 64 * K;
        assert_eq!(plan(&chunks(32), &cold, cap, 64 * K), [0, 1, 2, 3]);
        // The caller wants more than that in one chunk.
        assert_eq!(
            plan(&chunks(32), &cold, cap, 6 * 64 * K)[..],
            [0, 1, 2, 3, 4, 5]
        );
        // The process has no room, and the isolate has less than its cap.
        assert_eq!(plan(&chunks(8), &cold[..8], cap, 64 * K), [0, 1, 2, 3]);
        // The share of the isolate went down to half of what it has.
        let go = plan(&chunks(32), &cold, cap / 2, 64 * K);
        assert_eq!(go, (0..18).collect::<Vec<_>>());
    }

    #[test]
    fn warm_chunks_go_only_above_three_quarters_of_the_cap() {
        // 8 chunks = 512 KiB. Chunk i has 8 - i KiB that ran; all have cold code too. Chunk 5 is cold.
        let pieces: Vec<_> = (0..8)
            .flat_map(|c| {
                [
                    piece(c, 0, 8 - c, c != 5, false),
                    piece(c, 32, 8, false, false),
                ]
            })
            .collect();
        // The cold one first, then the ones with the least that ran, but not the newest one.
        let all = 8 * 64 * K;
        assert_eq!(plan(&chunks(8), &pieces, all, 64 * K), [5]);
        assert_eq!(plan(&chunks(8), &pieces, all, 192 * K), [5, 6, 4]);
        // At 3/4 of the cap or below nothing that ran goes.
        assert_eq!(plan(&chunks(8), &pieces, all * 4 / 3 + 4, 192 * K), [5]);
        // 1/4 of a chunk ran: it stays, also with a full cap.
        let hot: Vec<_> = (0..8).map(|c| piece(c, 0, 16, true, false)).collect();
        assert_eq!(plan(&chunks(8), &hot, all, 64 * K), [0; 0]);
    }

    #[test]
    fn the_brake_doubles_and_lets_go() {
        let cap = 16 << 20;
        let mut b = Brake::default();
        assert!(b.asks(0) && b.asks(1) && b.due(0));
        let mut waits = Vec::new();
        for _ in 0..12 {
            b.ran(0, cap);
            b.room(false);
            let mut n = 0;
            while !b.asks(0) {
                n += 1;
            }
            assert!(b.due(0) && b.due(1));
            waits.push(n);
        }
        let want: Vec<u32> = (0..12).map(|i| (GAP << i).min(GAP_MAX)).collect();
        assert_eq!(waits, want);
        // A little is not enough; an eighth of the cap is.
        b.ran(cap / 8 - 1, cap);
        assert!(!b.due(0));
        // Room lets each ask translate, but no round runs before the gap ends.
        b.room(true);
        assert!(b.asks(0) && !b.due(0));
        b.ran(cap / 8, cap);
        assert_eq!((b.gap, b.asks), (0, 0));
    }

    /// After a good round a new function starts the next one at once, and one with ends does not.
    #[test]
    fn a_function_that_comes_back_waits_for_its_round() {
        let cap = 16 << 20;
        let mut b = Brake::default();
        b.ran(cap / 8, cap);
        b.room(false);
        assert!(b.asks(0) && b.due(0));
        assert_eq!((0..).take_while(|_| !b.asks(1)).count(), GAP as usize);
        assert!(b.due(1));
    }

    /// A function that is hot for ever and loses its code at each round compiles a few times only.
    #[test]
    #[cfg(not(feature = "end-stress"))]
    fn a_function_compiles_a_few_times_in_a_million_samples() {
        let (mut ends, mut hotness, mut compiles) = (0, 0, 0);
        for _ in 0..1_000_000 {
            hotness += 1;
            if again(ends, hotness) {
                compiles += 1;
                hotness = 0;
                ends = (ends + 1).min(ep9_vm::tier::ENDS_MAX);
            }
        }
        // 32 + 64 + ... + 2,048 samples, then one compile per 2,048 samples (20 million units).
        assert_eq!(compiles, 1 + 6 + (1_000_000 - 1 - 2_016) / 2_048);
    }

    #[test]
    fn split_chunk_uses_hot_len_for_quarter_threshold() {
        // A 64 KiB split chunk has 32 KiB hot: 8 KiB ran is 1/4 of hot, so it must stay even
        // though 8 KiB is only 1/8 of the full 64 KiB chunk.
        let mut cs = chunks(4);
        for c in &mut cs {
            c.hot_len = 32 * K;
        }
        let pieces: Vec<_> = (0..4).map(|c| piece(c, 0, 8, true, false)).collect();
        assert_eq!(plan(&cs, &pieces, 4 * 64 * K, 64 * K), [0; 0]);
        // Below 1/4 of hot (7 KiB < 8 KiB): chunk 0 can go when above 3/4 of cap.
        let cooler: Vec<_> = (0..4)
            .map(|c| piece(c, 0, if c == 0 { 7 } else { 8 }, true, false))
            .collect();
        assert_eq!(plan(&cs, &cooler, 4 * 64 * K, 64 * K), [0]);
    }
}

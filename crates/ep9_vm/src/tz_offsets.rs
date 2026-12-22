//! The local time zone offsets that `Cx::local_tz_offset_ms` asked for last.
//!
//! The zone lookup of the C runtime is slow (on macOS each call reads TZ and asks for a change of
//! the system zone), and a program asks for the fields of one date many times. So
//! `local_tz_offset_ms` keeps its answers per whole second in a small table of the thread:
//!
//! ```text
//! (second of t, is_utc) ─ hit ─> the offset
//!                       └ miss ─> ep9_platform, then the table
//! now_epoch_ns: the clock is in another second (2^30 ns) than at the last call -> the table is
//!               emptied, so a program that reads the clock sees a new system zone as before
//! ```

use core::cell::Cell;

/// The entries of an [`OffsetTable`], a power of 2.
const OFFSETS: usize = 64;

/// The key of an empty entry (no time value in the Date range has it).
const EMPTY: i64 = i64::MIN;

/// The largest magnitude of a time with an entry: the Date range (§21.4.1.1) and two days, for
/// a local time and the days around it. Each quotient by 1000 is below 2^43, where an f64 keeps
/// it apart from the next integer, so the second of `t` alone gives the platform's answer.
const MAX_MS: u64 = 8_640_000_000_000_000 + 2 * 86_400_000;

/// The offsets that `ep9_platform::time::local_offset_ms` gave for some seconds, direct mapped.
struct OffsetTable {
    /// The clock (in units of 2^30 ns) when the table was emptied last.
    clock: Cell<i64>,
    /// (2 x second + is_utc, the offset in milliseconds).
    entries: [Cell<(i64, i32)>; OFFSETS],
}

thread_local! {
    static TABLE: OffsetTable = const {
        OffsetTable {
            clock: Cell::new(0),
            entries: [const { Cell::new((EMPTY, 0)) }; OFFSETS],
        }
    };
}

impl OffsetTable {
    /// The clock is at `ns`.
    fn note_clock(&self, ns: i128) {
        let now = (ns >> 30) as i64;
        if self.clock.replace(now) != now {
            for e in &self.entries {
                e.set((EMPTY, 0));
            }
        }
    }

    /// `ep9_platform::time::local_offset_ms(t_ms, is_utc)`.
    fn offset_ms(&self, t_ms: f64, is_utc: bool) -> f64 {
        let ms = t_ms as i64;
        // (NaN, a fraction and a time past the range have no entry)
        if ms as f64 != t_ms || ms.unsigned_abs() > MAX_MS {
            return ep9_platform::time::local_offset_ms(t_ms, is_utc);
        }
        let key = ms.div_euclid(1000) * 2 + i64::from(is_utc);
        // The high bits of a multiplicative hash: the seconds of a program are often a whole
        // number of days apart.
        let i = ((key as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize % OFFSETS;
        let (k, offset) = self.entries[i].get();
        if k == key {
            return f64::from(offset);
        }
        let offset = ep9_platform::time::local_offset_ms(t_ms, is_utc);
        if f64::from(offset as i32) == offset {
            self.entries[i].set((key, offset as i32));
        }
        offset
    }
}

/// The clock was read: `ns` since the epoch.
pub(crate) fn note_clock(ns: i128) {
    TABLE.with(|t| t.note_clock(ns));
}

/// `ep9_platform::time::local_offset_ms(t_ms, is_utc)`, from the table of the thread if it has
/// the second of `t_ms`.
pub(crate) fn offset_ms(t_ms: f64, is_utc: bool) -> f64 {
    TABLE.with(|t| t.offset_ms(t_ms, is_utc))
}

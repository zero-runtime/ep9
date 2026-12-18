// ep9 code (R40 W4-3, section 3.2; plan section 5).

//! The `Date` value of an answer: the 29-byte IMF-fixdate of RFC 9110 5.6.7
//! (`Sun, 06 Nov 1994 08:49:37 GMT`), the form of node's `utcDate()` (`toUTCString`,
//! `lib/internal/http.js:27-45`). Day arithmetic only (days from civil, H. Hinnant's
//! algorithm); no clock read: the IO layer reads the clock and caches the value per second.

/// The last second with a 4-digit year: 9999-12-31 23:59:59 UTC. A later time gives this one.
pub const MAX_FIXDATE_SECS: u64 = 253_402_300_799;

const DAYS: [&[u8; 3]; 7] = [b"Sun", b"Mon", b"Tue", b"Wed", b"Thu", b"Fri", b"Sat"];
const MONTHS: [&[u8; 3]; 12] = [
    b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov", b"Dec",
];

/// The year, month (1-12) and day (1-31) of day `days` after 1970-01-01 (`days` >= 0).
fn civil(days: u64) -> (u64, u64, u64) {
    // H. Hinnant, "chrono-Compatible Low-Level Date Algorithms", civil_from_days, for days >= 0:
    // eras of 400 years (146,097 days) that start on 0000-03-01.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + u64::from(m <= 2);
    (y, m, d)
}

/// Writes the `n` low decimal digits of `v` at `at`.
fn digits(out: &mut [u8; 29], at: usize, mut v: u64, n: usize) {
    for i in (at..at + n).rev() {
        if let Some(b) = out.get_mut(i) {
            *b = b'0' + (v % 10) as u8;
        }
        v /= 10;
    }
}

fn put(out: &mut [u8; 29], at: usize, text: &[u8]) {
    if let Some(dst) = out.get_mut(at..at + text.len()) {
        dst.copy_from_slice(text);
    }
}

use crate::write::{WriteError, is_value};

/// A validated 29-byte HTTP `Date` header value (IMF-fixdate, RFC 9110 5.6.7).
///
/// Constructed either from a Unix timestamp via [`FixDate::from_unix_secs`] (which emits only
/// printable ASCII bytes) or from raw bytes validated by [`FixDate::try_from_bytes`]. Because its
/// bytes are validated at construction time, [`crate::write_head_block`] copies it without
/// re-scanning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixDate([u8; 29]);

impl FixDate {
    /// Formats `unix_secs` (seconds since 1970-01-01 00:00:00 UTC) as a validated [`FixDate`].
    #[must_use]
    pub fn from_unix_secs(unix_secs: u64) -> FixDate {
        FixDate(imf_fixdate(unix_secs))
    }

    /// Validates a 29-byte `Date` value against the HTTP header value byte rule.
    ///
    /// Returns [`WriteError::Date`] if any byte is not a valid header value byte.
    pub fn try_from_bytes(bytes: [u8; 29]) -> Result<FixDate, WriteError> {
        if !is_value(&bytes) {
            return Err(WriteError::Date);
        }
        Ok(FixDate(bytes))
    }

    /// The 29 ASCII/Latin-1 bytes of this `Date` value.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 29] {
        &self.0
    }
}

/// The IMF-fixdate of `unix_secs` (seconds since 1970-01-01 00:00:00 UTC), 29 bytes:
/// `Www, DD Mmm YYYY HH:MM:SS GMT`. A time after [`MAX_FIXDATE_SECS`] gives that time.
#[must_use]
pub fn imf_fixdate(unix_secs: u64) -> [u8; 29] {
    let secs = unix_secs.min(MAX_FIXDATE_SECS);
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (y, m, d) = civil(days);
    let mut out = *b"Thu, 01 Jan 1970 00:00:00 GMT";
    // 1970-01-01 was a Thursday (index 4).
    let wday = usize::try_from((days + 4) % 7).unwrap_or(0);
    let month = usize::try_from(m - 1).unwrap_or(0);
    put(&mut out, 0, DAYS.get(wday).copied().unwrap_or(b"Thu"));
    digits(&mut out, 5, d, 2);
    put(&mut out, 8, MONTHS.get(month).copied().unwrap_or(b"Jan"));
    digits(&mut out, 12, y, 4);
    digits(&mut out, 17, rem / 3_600, 2);
    digits(&mut out, 20, rem / 60 % 60, 2);
    digits(&mut out, 23, rem % 60, 2);
    out
}

#[cfg(test)]
mod tests {
    use super::{MAX_FIXDATE_SECS, imf_fixdate};

    #[test]
    fn fixed_points() {
        assert_eq!(&imf_fixdate(0), b"Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(&imf_fixdate(784_111_777), b"Sun, 06 Nov 1994 08:49:37 GMT");
        assert_eq!(
            &imf_fixdate(MAX_FIXDATE_SECS),
            b"Fri, 31 Dec 9999 23:59:59 GMT"
        );
        assert_eq!(imf_fixdate(u64::MAX), imf_fixdate(MAX_FIXDATE_SECS));
    }
}

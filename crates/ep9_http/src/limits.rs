//! The limits of one connection (R40 section 3.2).

/// The limits of one connection: a `Conn` takes them at `Conn::new`.
///
/// The 2 timers of R40 (a header read timer and an idle timer) are not here: the `Conn` has no
/// clock. `Conn::phase` tells the IO layer which timer runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most bytes of a head: from the first byte of the message to the end of the empty
    /// line, leading empty lines counted (F2, F3). The same limit holds for one chunk line
    /// (F14) and for the trailer section (F17). Default 16,384 (16 KiB). `Conn::new` keeps it
    /// in `64..=1_048_576`.
    pub max_head: usize,
    /// The most header lines of a head, and of a trailer section (F4, F17). Default 100.
    /// `Conn::new` keeps it in `1..=100`.
    pub max_headers: usize,
    /// The most body bytes: a `Content-Length` above it (F10) or a chunked total above it (F16)
    /// gives 413. Default 1 MiB. `Conn::new` keeps it at most 1 GiB (spans are `u32`).
    pub max_body: u64,
    /// The `Host` rule (F18): HTTP/1.1 needs exactly 1 `Host` field, HTTP/1.0 at most 1.
    /// Default on (node's `requireHostHeader`). Off only for pure parser tests.
    pub require_host: bool,
}

impl Limits {
    /// The most header slots: `max_headers` is at most this.
    pub const MAX_HEADERS: usize = 100;
    /// The smallest `max_head` that `Conn::new` keeps.
    pub const MIN_HEAD: usize = 64;
    /// The largest `max_head` that `Conn::new` keeps (1 MiB).
    pub const MAX_HEAD: usize = 1 << 20;
    /// The largest `max_body` that `Conn::new` keeps (1 GiB): every offset into the buffer of
    /// one message then fits a `u32` span.
    pub const MAX_BODY: u64 = 1 << 30;

    /// These limits with each field in its range (the clamps above).
    #[must_use]
    pub fn clamped(self) -> Limits {
        Limits {
            max_head: self.max_head.clamp(Self::MIN_HEAD, Self::MAX_HEAD),
            max_headers: self.max_headers.clamp(1, Self::MAX_HEADERS),
            max_body: self.max_body.min(Self::MAX_BODY),
            require_host: self.require_host,
        }
    }
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_head: 16_384,
            max_headers: 100,
            max_body: 1 << 20,
            require_host: true,
        }
    }
}

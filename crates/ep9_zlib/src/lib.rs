// A port of the classes ZlibContext, BrotliContext and ZstdContext of node v24.22.1, src/node_zlib.cc (MIT:
// THIRD-PARTY-LICENSE, "Node.js").

//! `ep9_zlib`: the packers and unpackers of `node:zlib`, with no JS and no IO. Bytes go in, bytes come out.
//!
//! ```text
//!  Codec, PackZstd ─► Step::run(flush, input, output) ─► Left { input, output }   what neither side used
//!                     Step::problem()                 ─► what node reports after this run
//!                     Step::reset(), Codec::set_level()
//! ```
//!
//! | File | What | Crate below |
//! |---|---|---|
//! | `deflate.rs` | deflate, gzip, raw; the unpackers, with several members in one gzip file | `zlib-rs` |
//! | `brotli.rs` | brotli | `brotli`, `brotli-decompressor` |
//! | `zstd.rs` | zstd: frames one after the other, frames to skip | `structured-zstd` |
//!
//! - `Left::output == 0` means: call again, there may be more. That is the contract of `lib/zlib.js`.
//! - A codec makes its state at the first `run`, on the thread that calls it: a stream that never gets a byte costs
//!   nothing.
//! - A [`Codec`] can go to another thread between two calls. [`PackZstd`] cannot, `structured-zstd` does not allow it:
//!   its [`ZstdSettings`] can, and it is made on the thread that it stays on.
//! - No input makes a panic or takes more memory than its window. The tests hold that for each cut and each changed
//!   byte of small inputs.
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod brotli;
mod deflate;
mod zstd;

use std::borrow::Cow;

pub use brotli::{PackBrotli, UnpackBrotli};
pub use deflate::{Settings, Zlib};
pub use zstd::{PackZstd, UnpackZstd, ZstdSettings};

/// node's `node_zlib_mode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    Deflate = 1,
    Inflate = 2,
    Gzip = 3,
    Gunzip = 4,
    DeflateRaw = 5,
    InflateRaw = 6,
    Unzip = 7,
    BrotliDecode = 8,
    BrotliEncode = 9,
    ZstdCompress = 10,
    ZstdDecompress = 11,
}

/// The numbers of zlib for a result.
pub(crate) const Z_BUF_ERROR: i32 = -5;

/// The name of node for a number of zlib.
pub(crate) fn name_of(code: i32) -> &'static str {
    match code {
        0 => "Z_OK",
        1 => "Z_STREAM_END",
        2 => "Z_NEED_DICT",
        -1 => "Z_ERRNO",
        -2 => "Z_STREAM_ERROR",
        -3 => "Z_DATA_ERROR",
        -4 => "Z_MEM_ERROR",
        -5 => "Z_BUF_ERROR",
        -6 => "Z_VERSION_ERROR",
        _ => "Z_UNKNOWN_ERROR",
    }
}

/// An error as node shows it: `message`, `code`, `errno`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub message: Cow<'static, str>,
    pub code: Cow<'static, str>,
    pub errno: i32,
}

impl Problem {
    pub(crate) fn new(
        message: impl Into<Cow<'static, str>>,
        code: impl Into<Cow<'static, str>>,
        errno: i32,
    ) -> Problem {
        Problem {
            message: message.into(),
            code: code.into(),
            errno,
        }
    }

    pub(crate) fn cut_short() -> Problem {
        Problem::new("unexpected end of file", "Z_BUF_ERROR", Z_BUF_ERROR)
    }
}

/// How many bytes of the input were not read, and how many of the output were not written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Left {
    pub input: usize,
    pub output: usize,
}

/// What each packer and unpacker can do.
pub trait Step {
    /// Reads from `input` and writes to `output`; `flush` is the number of the operation in the codec's own list.
    fn run(&mut self, flush: u32, input: &[u8], output: &mut [u8]) -> Left;

    /// The error of the last [`Step::run`], if node reports one.
    fn problem(&self) -> Option<Problem>;

    /// Starts again with a new stream of bytes.
    fn reset(&mut self) -> Result<(), Problem>;
}

/// One packer or unpacker; the packer of zstd is [`PackZstd`].
pub enum Codec {
    Zlib(Zlib),
    PackBrotli(PackBrotli),
    UnpackBrotli(UnpackBrotli),
    UnpackZstd(UnpackZstd),
}

impl Step for Codec {
    fn run(&mut self, flush: u32, input: &[u8], output: &mut [u8]) -> Left {
        match self {
            Codec::Zlib(c) => c.run(flush, input, output),
            Codec::PackBrotli(c) => c.run(flush, input, output),
            Codec::UnpackBrotli(c) => c.run(flush, input, output),
            Codec::UnpackZstd(c) => c.run(flush, input, output),
        }
    }

    fn problem(&self) -> Option<Problem> {
        match self {
            Codec::Zlib(c) => c.problem(),
            Codec::PackBrotli(c) => c.problem(),
            Codec::UnpackBrotli(c) => c.problem(),
            Codec::UnpackZstd(c) => c.problem(),
        }
    }

    fn reset(&mut self) -> Result<(), Problem> {
        match self {
            Codec::Zlib(c) => return c.reset(),
            Codec::PackBrotli(c) => c.reset(),
            Codec::UnpackBrotli(c) => c.reset(),
            Codec::UnpackZstd(c) => c.reset(),
        }
        Ok(())
    }
}

impl Codec {
    /// It is an unpacker: it can leave a part of its input, at the end of the packed data.
    pub fn may_stop(&self) -> bool {
        match self {
            Codec::Zlib(c) => c.is_unpacker(),
            Codec::PackBrotli(_) => false,
            Codec::UnpackBrotli(_) | Codec::UnpackZstd(_) => true,
        }
    }

    /// Another level for the bytes that come. Only [`Mode::Deflate`] and [`Mode::DeflateRaw`] have it, as in node.
    pub fn set_level(&mut self, level: i32) -> Result<(), Problem> {
        match self {
            Codec::Zlib(c) => c.set_level(level),
            _ => Ok(()),
        }
    }

    /// About the bytes of memory that a codec of this kind holds after its first bytes (for the garbage collector,
    /// which sees only the small JS object).
    pub fn weight(&self) -> usize {
        match self {
            Codec::Zlib(c) => c.weight(),
            Codec::PackBrotli(c) => c.weight(),
            Codec::UnpackBrotli(c) => c.weight(),
            Codec::UnpackZstd(c) => c.weight(),
        }
    }
}

impl Step for PackZstd {
    fn run(&mut self, flush: u32, input: &[u8], output: &mut [u8]) -> Left {
        self.step(flush, input, output)
    }

    fn problem(&self) -> Option<Problem> {
        self.error()
    }

    fn reset(&mut self) -> Result<(), Problem> {
        self.restart();
        Ok(())
    }
}

/// The CRC-32 of gzip of `bytes`, that goes on from `start`.
pub fn crc32(bytes: &[u8], start: u32) -> u32 {
    zlib_rs::crc32::crc32(start, bytes)
}

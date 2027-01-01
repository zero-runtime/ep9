//! zstd: node's `ZstdCompressContext` and `ZstdDecompressContext`, and the part of `ZSTD_decompressStream` that keeps
//! a block until all of it is there.
//!
//! ```text
//!  pack:    input ─► the frame of the crate ─► `out`, what has no place yet ─► output
//!  unpack:  input ─► `held`: a header or a block that is not whole ─► the crate ─► output
//!                 └─► whole blocks: the crate ─► output, with no copy
//! ```

use structured_zstd::decoding::errors::FrameDecoderError;
use structured_zstd::decoding::{DictionaryHandle, FrameDecoder};
use structured_zstd::encoding::{
    CompressionContext, CompressionLevel, CompressionParameters, EncoderDictionary, Strategy,
};

use crate::{Left, Problem};

const FLUSH: u32 = 1;
const END: u32 = 2;

/// The errors of zstd that can happen here: number, name, text.
type Error = (i32, &'static str, &'static str);
const GENERIC: Error = (1, "ZSTD_error_GENERIC", "Error (generic)");
const PREFIX_UNKNOWN: Error = (10, "ZSTD_error_prefix_unknown", "Unknown frame descriptor");
const PARAMETER: Error = (
    14,
    "ZSTD_error_frameParameter_unsupported",
    "Unsupported frame parameter",
);
const WINDOW: Error = (
    16,
    "ZSTD_error_frameParameter_windowTooLarge",
    "Frame requires too much memory for decoding",
);
const CORRUPT: Error = (
    20,
    "ZSTD_error_corruption_detected",
    "Data corruption detected",
);
const CHECKSUM: Error = (
    22,
    "ZSTD_error_checksum_wrong",
    "Restored data doesn't match checksum",
);
const DICTIONARY: Error = (32, "ZSTD_error_dictionary_wrong", "Dictionary mismatch");
const SOURCE_SIZE: Error = (72, "ZSTD_error_srcSize_wrong", "Src size is incorrect");

/// The 2 things that `init` of node's handle can throw: text and code.
const BAD_DICTIONARY: (&str, &str) = (
    "Failed to load zstd dictionary",
    "ERR_ZLIB_DICTIONARY_LOAD_FAILED",
);
const BAD_PARAMETER: (&str, &str) = ("Setting parameter failed", "ERR_ZSTD_PARAM_SET_FAILED");

fn problem(e: Error) -> Problem {
    Problem::new(e.2, e.1, e.0)
}

/// The numbers of `ZSTD_c_*` that a program can give, the least and the most value of each. 0 is the default value.
const LIMITS: [(u32, i32, i32); 12] = [
    (101, 10, 31),
    (102, 6, 30),
    (103, 6, 30),
    (104, 1, 30),
    (105, 3, 7),
    (106, 0, 1 << 17),
    (107, 1, 9),
    (160, 0, 2),
    (161, 6, 30),
    (162, 4, 4096),
    (163, 1, 8),
    (164, 0, 25),
];

/// The settings of a packer: each `ZSTD_c_*` with its value.
#[derive(Clone, Default)]
struct Params {
    level: i32,
    list: Vec<(u32, u32)>,
    has_checksum: bool,
    no_size: bool,
    no_dictionary_id: bool,
    block: Option<u32>,
}

impl Params {
    fn of(params: &[(u32, u32)]) -> Option<Params> {
        let mut all = Params {
            level: 3,
            ..Params::default()
        };
        for &(key, value) in params {
            let signed = value.cast_signed();
            match key {
                // (0 is the default level; a level outside of the limits becomes the nearest)
                100 if signed == 0 => {}
                100 => all.level = signed.clamp(-(1 << 17), 22),
                200 => all.no_size = value == 0,
                201 => all.has_checksum = value != 0,
                202 => all.no_dictionary_id = value == 0,
                130 if value == 0 => all.block = None,
                130 if signed > 1 << 17 => return None,
                130 => all.block = Some(signed.max(1340).cast_unsigned()),
                // More threads, and how they share: node's zstd has them, one frame needs none.
                400..=402 => {}
                _ => {
                    let (_, least, most) = LIMITS.iter().find(|l| l.0 == key)?;
                    if signed != 0 {
                        if signed < *least || signed > *most {
                            return None;
                        }
                        all.list.push((key, value));
                    }
                }
            }
        }
        Some(all)
    }

    fn build(&self) -> Option<CompressionParameters> {
        let mut b = CompressionParameters::builder(CompressionLevel::from_level(self.level));
        for &(key, value) in &self.list {
            b = match key {
                101 => b.window_log(value),
                102 => b.hash_log(value),
                103 => b.chain_log(value),
                104 => b.search_log(value),
                105 => b.min_match(value),
                106 => b.target_length(value),
                107 => match Strategy::from_ordinal(value) {
                    Some(strategy) => b.strategy(strategy),
                    None => b,
                },
                160 => b.enable_long_distance_matching(value == 1),
                161 => b.ldm_hash_log(value),
                162 => b.ldm_min_match(value),
                163 => b.ldm_bucket_size_log(value),
                164 => b.ldm_hash_rate_log(value),
                _ => b,
            };
        }
        b.build().ok()
    }
}

/// What a packer is made from. The numbers and the dictionary are good.
#[derive(Clone)]
pub struct ZstdSettings {
    params: Params,
    built: CompressionParameters,
    dictionary: Option<EncoderDictionary>,
    /// The size of all data, if the program said it.
    pledge: Option<u64>,
}

impl ZstdSettings {
    /// `params`: pairs of a number of `ZSTD_c_*` and a value. `Err`: node's text and code.
    pub fn new(
        params: &[(u32, u32)],
        pledge: Option<u64>,
        dictionary: &[u8],
    ) -> Result<ZstdSettings, (&'static str, &'static str)> {
        let dictionary = match dictionary.is_empty() {
            true => None,
            false => Some(
                EncoderDictionary::from_serialized_or_raw_content(dictionary)
                    .map_err(|_| BAD_DICTIONARY)?,
            ),
        };
        let params = Params::of(params).ok_or(BAD_PARAMETER)?;
        let built = params.build().ok_or(BAD_PARAMETER)?;
        Ok(ZstdSettings {
            params,
            built,
            dictionary,
            pledge,
        })
    }

    /// See [`crate::Codec::weight`].
    pub fn weight(&self) -> usize {
        match self.params.level {
            ..=4 => 3 << 20,
            5..=12 => 8 << 20,
            _ => 32 << 20,
        }
    }
}

pub struct PackZstd {
    settings: ZstdSettings,
    /// The bytes that came, while the pledge holds.
    came: Option<u64>,
    state: Option<Box<CompressionContext>>,
    /// Packed bytes with no place in an output so far, from `at` on.
    out: Vec<u8>,
    at: usize,
    /// A frame is open: bytes of it came.
    is_open: bool,
    /// The operation of the last call is done, only `out` waits: the same call again brings no new operation.
    is_done: bool,
    error: Option<Error>,
}

impl PackZstd {
    pub fn new(settings: ZstdSettings) -> PackZstd {
        PackZstd {
            came: settings.pledge.map(|_| 0),
            settings,
            state: None,
            out: Vec::new(),
            at: 0,
            is_open: false,
            is_done: false,
            error: None,
        }
    }

    fn open(&mut self) -> Result<(), std::io::Error> {
        if self.state.is_some() {
            return Ok(());
        }
        let ZstdSettings {
            params,
            built,
            dictionary,
            ..
        } = &self.settings;
        let mut c = Box::new(CompressionContext::new(CompressionLevel::from_level(
            params.level,
        )));
        c.set_parameters(built)?;
        c.set_content_checksum(params.has_checksum)?;
        c.set_content_size_flag(!params.no_size)?;
        c.set_dictionary_id_flag(!params.no_dictionary_id)?;
        c.set_target_block_size(params.block)?;
        if let Some(dictionary) = dictionary {
            c.set_encoder_dictionary(dictionary.clone())?;
        }
        self.state = Some(c);
        Ok(())
    }

    pub(crate) fn step(&mut self, flush: u32, input: &[u8], output: &mut [u8]) -> Left {
        let mut left = Left {
            input: input.len(),
            output: output.len(),
        };
        self.give(output, &mut left);
        // `lib/zlib.js` calls again after a full output, with what is left of the input: here nothing.
        let is_again = std::mem::take(&mut self.is_done) && input.is_empty();
        if is_again {
            self.is_done = left.output == 0;
            return left;
        }
        if left.output != 0 && self.pack(flush, input, output, &mut left).is_err() {
            // (memory is the only other thing that can go wrong: the settings were good)
            self.error = Some(match self.came != self.settings.pledge {
                true => SOURCE_SIZE,
                false => GENERIC,
            });
        }
        left
    }

    fn pack(
        &mut self,
        flush: u32,
        input: &[u8],
        output: &mut [u8],
        left: &mut Left,
    ) -> Result<(), std::io::Error> {
        self.open()?;
        let Some(c) = &mut self.state else {
            return Ok(());
        };
        if !self.is_open {
            // The first call of a frame has all of it: that wins over the pledge, as in zstd.
            let size = if flush == END {
                Some(input.len() as u64)
            } else {
                self.settings.pledge
            };
            if let Some(size) = size {
                c.set_pledged_content_size(size)?;
            }
            self.is_open = true;
        }
        // One block at a time: what is packed waits for a place, and no more is made before it has one.
        const STEP: usize = 1 << 17;
        while left.input != 0 {
            let rest = input.get(input.len() - left.input..).unwrap_or_default();
            let part = rest.get(..STEP.min(rest.len())).unwrap_or_default();
            if let Some(came) = &mut self.came {
                *came += part.len() as u64;
            }
            let Some(c) = &mut self.state else { break };
            let mut from = part;
            while !from.is_empty() {
                let n = c.write(&mut self.out, from)?;
                from = from.get(n.max(1)..).unwrap_or_default();
            }
            left.input -= part.len();
            self.give(output, left);
            if left.output == 0 && left.input != 0 {
                return Ok(());
            }
        }
        if let Some(c) = &mut self.state {
            match flush {
                FLUSH => c.flush(&mut self.out)?,
                END => {
                    c.finish_frame(&mut self.out)?;
                    self.is_open = false;
                }
                _ => {}
            }
        }
        self.give(output, left);
        self.is_done = left.output == 0;
        let pledge = self.settings.pledge;
        if flush == END && self.came.take().is_some_and(|came| Some(came) != pledge) {
            self.error = Some(SOURCE_SIZE);
        }
        Ok(())
    }

    /// Moves what waits in `out` to the output.
    fn give(&mut self, output: &mut [u8], left: &mut Left) {
        let waits = self.out.get(self.at..).unwrap_or_default();
        let n = waits.len().min(left.output);
        let wrote = output.len() - left.output;
        if let (Some(to), Some(from)) = (output.get_mut(wrote..wrote + n), waits.get(..n)) {
            to.copy_from_slice(from);
        }
        left.output -= n;
        self.at += n;
        if self.at == self.out.len() {
            self.out.clear();
            self.at = 0;
        }
    }

    pub(crate) fn error(&self) -> Option<Problem> {
        self.error.map(problem)
    }

    pub(crate) fn restart(&mut self) {
        if let Some(c) = &mut self.state {
            c.abandon_frame();
        }
        self.out.clear();
        self.at = 0;
        self.is_open = false;
        self.is_done = false;
        self.came = self.settings.pledge.map(|_| 0);
        self.error = None;
    }
}

/// What the next bytes of a frame are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    /// The header of a frame.
    Header,
    /// Blocks, and the checksum.
    Blocks,
    /// The rest of a frame that has no data for us.
    Skip(u64),
}

const MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];
/// The magic of a frame to skip: the low 4 bits of the first byte are free.
const SKIP: [u8; 4] = [0x50, 0x2a, 0x4d, 0x18];

pub struct UnpackZstd {
    dictionary: Option<DictionaryHandle>,
    window: u64,
    is_strict: bool,
    state: Option<Box<FrameDecoder>>,
    next: Next,
    /// The start of a header or of a block that is not whole.
    held: Vec<u8>,
    /// node's fields of the same names.
    frame_complete: bool,
    after_complete: bool,
    ignores_rest: bool,
    prefix: usize,
    may_be: u8,
    is_last: bool,
    left: Left,
    error: Option<Problem>,
}

impl UnpackZstd {
    /// `Err`: node's text for why there is no unpacker.
    pub fn new(
        params: &[(u32, u32)],
        dictionary: &[u8],
        is_strict: bool,
    ) -> Result<UnpackZstd, (&'static str, &'static str)> {
        let dictionary = match dictionary.is_empty() {
            true => None,
            false => Some(
                DictionaryHandle::from_serialized_or_raw_content(dictionary)
                    .map_err(|_| BAD_DICTIONARY)?,
            ),
        };
        // ZSTD_WINDOWLOG_LIMIT_DEFAULT
        let mut window = 27;
        for &(key, value) in params {
            match (key, value) {
                (100, 0) => {}
                (100, 10..=31) => window = value,
                _ => return Err(BAD_PARAMETER),
            }
        }
        Ok(UnpackZstd {
            dictionary,
            window: 1 << window,
            is_strict,
            state: None,
            next: Next::Header,
            held: Vec::new(),
            frame_complete: false,
            after_complete: false,
            ignores_rest: false,
            prefix: 0,
            may_be: 0,
            is_last: false,
            left: Left {
                input: 0,
                output: 0,
            },
            error: None,
        })
    }

    pub(crate) fn weight(&self) -> usize {
        256 << 10
    }

    /// `DoThreadPoolWork`: one frame after the other.
    pub(crate) fn run(&mut self, flush: u32, input: &[u8], output: &mut [u8]) -> Left {
        self.is_last = flush == END;
        let mut left = Left {
            input: input.len(),
            output: output.len(),
        };
        // (an empty input after a full output is no start of a frame)
        if !self.ignores_rest && !(self.frame_complete && input.is_empty()) {
            self.frames(input, output, &mut left);
        }
        self.left = left;
        left
    }

    fn frames(&mut self, input: &[u8], output: &mut [u8], left: &mut Left) {
        loop {
            if self.frame_complete {
                self.after_complete = true;
                self.prefix = 0;
                self.may_be = 0b11;
            }
            if self.after_complete && self.prefix < 4 {
                let rest = input.get(input.len() - left.input..).unwrap_or_default();
                self.look_at_prefix(rest);
                if self.may_be == 0 {
                    self.frame_complete = true;
                    self.after_complete = false;
                    if self.is_strict {
                        self.error = Some(trailing(1));
                    } else {
                        self.ignores_rest = true;
                    }
                    return;
                }
            }
            match self.stream(input, output, left) {
                Ok(is_complete) => self.frame_complete = is_complete,
                Err(e) => {
                    self.frame_complete = false;
                    self.error = Some(problem(e));
                    return;
                }
            }
            if self.frame_complete {
                self.after_complete = false;
            }
            if !(self.frame_complete && left.input != 0 && left.output != 0) {
                return;
            }
        }
    }

    /// Whether the bytes after a frame can start another one.
    fn look_at_prefix(&mut self, rest: &[u8]) {
        for byte in rest.iter().take(4 - self.prefix) {
            let i = self.prefix;
            if MAGIC.get(i) != Some(byte) {
                self.may_be &= !0b01;
            }
            let own = if i == 0 { byte & 0xf0 } else { *byte };
            if SKIP.get(i) != Some(&own) {
                self.may_be &= !0b10;
            }
            self.prefix += 1;
        }
    }

    /// `ZSTD_decompressStream`: true at the end of a frame whose data is all given out. It takes all of the input
    /// while the output has place.
    fn stream(&mut self, input: &[u8], output: &mut [u8], left: &mut Left) -> Result<bool, Error> {
        loop {
            let rest = input.get(input.len() - left.input..).unwrap_or_default();
            match self.next {
                Next::Skip(n) => {
                    let part = n.min(rest.len() as u64);
                    left.input -= part as usize;
                    self.next = Next::Skip(n - part);
                    if n == part {
                        self.next = Next::Header;
                        return Ok(true);
                    }
                    return Ok(false);
                }
                Next::Header => {
                    let (taken, is_whole) = self.hold_header(rest)?;
                    left.input -= taken;
                    if !is_whole {
                        return Ok(false);
                    }
                    self.open_frame()?;
                }
                Next::Blocks => return self.blocks(input, output, left),
            }
        }
    }

    /// Moves bytes to `held` until it has a header: how many, and whether it has one.
    fn hold_header(&mut self, rest: &[u8]) -> Result<(usize, bool), Error> {
        let mut taken = 0;
        loop {
            let want = header_size(&self.held)?;
            if want == self.held.len() {
                return Ok((taken, true));
            }
            let part = rest
                .get(taken..rest.len().min(taken + want - self.held.len()))
                .unwrap_or_default();
            if part.is_empty() {
                return Ok((taken, false));
            }
            self.held.extend_from_slice(part);
            taken += part.len();
        }
    }

    fn open_frame(&mut self) -> Result<(), Error> {
        if let Some(size) = self.held.get(4..).and_then(|b| b.first_chunk::<4>())
            && self.held.first_chunk::<4>() != Some(&MAGIC)
        {
            self.next = Next::Skip(u64::from(u32::from_le_bytes(*size)));
            self.held.clear();
            return Ok(());
        }
        let window = self.window;
        let c = self.state.get_or_insert_with(|| {
            let mut c = Box::new(FrameDecoder::new());
            // (the limits of `new` are inside of the limits here)
            let _ = c.set_max_window_size(window);
            c.set_content_checksum(structured_zstd::decoding::ContentChecksum::Verify);
            c
        });
        let done = match &self.dictionary {
            Some(dictionary) => c.reset_with_dict_handle(&self.held[..], dictionary),
            None => c.reset(&self.held[..]),
        };
        self.held.clear();
        done.map_err(|e| of_crate(&e, true))?;
        self.next = Next::Blocks;
        Ok(())
    }

    fn blocks(&mut self, input: &[u8], output: &mut [u8], left: &mut Left) -> Result<bool, Error> {
        let Some(c) = &mut self.state else {
            return Err(GENERIC);
        };
        loop {
            let rest = input.get(input.len() - left.input..).unwrap_or_default();
            let wrote = output.len() - left.output;
            let place = output.get_mut(wrote..).unwrap_or_default();
            let is_held = !self.held.is_empty();
            if is_held {
                // What is missing of the block (or of the checksum) comes to `held` first. (Of a block that says more
                // than the frame allows, only the header: its error does not wait for the bytes.)
                let want = c.input_needed(&self.held);
                let part = rest
                    .get(..rest.len().min(want.saturating_sub(self.held.len())))
                    .unwrap_or_default();
                self.held.extend_from_slice(part);
                left.input -= part.len();
                if self.held.len() < c.input_needed(&self.held) {
                    if left.input == 0 {
                        return Ok(false);
                    }
                    continue;
                }
            }
            let from = if is_held { &self.held[..] } else { rest };
            let (read, n) = c
                .decode_from_to(from, place)
                .map_err(|e| of_crate(&e, false))?;
            left.output -= n;
            if is_held {
                self.held.drain(..read);
            } else {
                left.input -= read;
            }
            if c.is_finished() && c.can_collect() == 0 {
                self.next = Next::Header;
                return Ok(true);
            }
            if left.output == 0 || c.can_collect() != 0 {
                return Ok(false);
            }
            if read == 0 && n == 0 {
                if is_held {
                    // (a whole block that gives nothing: no way on)
                    return Err(CORRUPT);
                }
                // The start of a block.
                let rest = input.get(input.len() - left.input..).unwrap_or_default();
                self.held.extend_from_slice(rest);
                left.input = 0;
                if self.held.len() < c.input_needed(&self.held) {
                    return Ok(false);
                }
            }
        }
    }

    /// `GetErrorInfo`.
    pub(crate) fn problem(&self) -> Option<Problem> {
        if let Some(e) = &self.error {
            return Some(e.clone());
        }
        let is_cut =
            self.is_last && !self.frame_complete && self.left.input == 0 && self.left.output != 0;
        if !is_cut {
            return None;
        }
        // Up to 3 bytes that could start a frame.
        if self.after_complete && self.prefix < 4 {
            return self.is_strict.then(|| trailing(-1));
        }
        Some(Problem::cut_short())
    }

    pub(crate) fn reset(&mut self) {
        self.next = Next::Header;
        self.held.clear();
        self.state = None;
        self.frame_complete = false;
        self.after_complete = false;
        self.ignores_rest = false;
        self.prefix = 0;
        self.may_be = 0;
        self.error = None;
    }
}

fn trailing(errno: i32) -> Problem {
    Problem::new(
        "Trailing junk found after the end of the compressed stream",
        "ERR_TRAILING_JUNK_AFTER_STREAM_END",
        errno,
    )
}

/// The size of the header that starts with `held`; more than `held` has if that is not known yet.
fn header_size(held: &[u8]) -> Result<usize, Error> {
    let starts = |magic: &[u8; 4]| {
        held.iter().zip(magic).enumerate().all(|(i, (byte, want))| {
            let own = if i == 0 && magic == &SKIP {
                byte & 0xf0
            } else {
                *byte
            };
            own == *want
        })
    };
    if starts(&MAGIC) {
        let Some(descriptor) = held.get(4) else {
            return Ok(5);
        };
        let is_single = descriptor & 0x20 != 0;
        let dictionary = match descriptor & 3 {
            3 => 4,
            n => usize::from(n),
        };
        let size = match descriptor >> 6 {
            0 => usize::from(is_single),
            n => 1 << n,
        };
        return Ok(5 + usize::from(!is_single) + dictionary + size);
    }
    if starts(&SKIP) {
        return Ok(8);
    }
    Err(PREFIX_UNKNOWN)
}

/// zstd's error for one of the crate.
fn of_crate(e: &FrameDecoderError, is_header: bool) -> Error {
    match e {
        FrameDecoderError::WindowSizeTooBig { .. } => WINDOW,
        FrameDecoderError::DictNotProvided { .. } | FrameDecoderError::DictIdMismatch { .. } => {
            DICTIONARY
        }
        FrameDecoderError::ChecksumMismatch { .. } => CHECKSUM,
        _ if is_header => PARAMETER,
        _ => CORRUPT,
    }
}

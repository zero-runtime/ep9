//! deflate and inflate in their 3 frames: node's `ZlibContext`.

use zlib_rs::{
    Deflate, DeflateConfig, DeflateFlush, Inflate, InflateError, InflateFlush, Method, Status,
    Strategy,
};

use crate::{Left, Mode, Problem, name_of};

const Z_OK: i32 = 0;
const Z_STREAM_END: i32 = 1;
const Z_NEED_DICT: i32 = 2;
const Z_STREAM_ERROR: i32 = -2;
const Z_DATA_ERROR: i32 = -3;
const Z_MEM_ERROR: i32 = -4;
const Z_FINISH: u32 = 4;
/// The first 2 bytes of a gzip member.
const GZIP: [u8; 2] = [0x1f, 0x8b];

/// What a program asked for; the caller has checked the numbers.
#[derive(Clone, Debug)]
pub struct Settings {
    pub mode: Mode,
    /// -1 to 9.
    pub level: i32,
    /// 8 to 15; for an unpacker with a header also 0: what the header says.
    pub window_bits: u8,
    /// 1 to 9.
    pub mem_level: i32,
    /// 0 to 4.
    pub strategy: i32,
    /// Empty: none.
    pub dictionary: Vec<u8>,
    /// What follows the first gzip member is no part of the data.
    pub is_strict: bool,
}

enum State {
    /// No byte came so far.
    New,
    Pack(Deflate),
    Unpack(Inflate),
}

pub struct Zlib {
    settings: Settings,
    state: State,
    /// [`Mode::Unzip`] becomes one of the others at the first bytes.
    mode: Mode,
    /// How many bytes of [`GZIP`] came in [`Mode::Unzip`].
    seen: u8,
    /// zlib's number of the last result.
    result: i32,
    flush: u32,
    /// The last run left place in the output.
    has_place: bool,
}

impl Zlib {
    pub fn new(settings: Settings) -> Zlib {
        Zlib {
            mode: settings.mode,
            settings,
            state: State::New,
            seen: 0,
            result: Z_OK,
            flush: 0,
            has_place: false,
        }
    }

    pub(crate) fn is_unpacker(&self) -> bool {
        !matches!(
            self.settings.mode,
            Mode::Deflate | Mode::Gzip | Mode::DeflateRaw
        )
    }

    pub(crate) fn weight(&self) -> usize {
        if self.is_unpacker() {
            return 48 << 10;
        }
        // (deflateInit2: "(1 << (windowBits+2)) + (1 << (memLevel+9))")
        let memory = self.settings.mem_level.clamp(1, 9);
        (1 << (self.settings.window_bits.clamp(8, 15) + 2)) + (1 << (memory + 9))
    }

    /// `InitZlib`: makes the state at the first use, with the dictionary of the packers and of raw data.
    fn open(&mut self) {
        if !matches!(self.state, State::New) {
            return;
        }
        let s = &self.settings;
        // (zlib has no window of 256 bytes for gzip and for raw data; both constructors refuse other numbers with a
        // panic, so none may get there)
        let least = if self.mode == Mode::Deflate { 8 } else { 9 };
        let bits = i32::from(s.window_bits.clamp(least, 15));
        self.state = match self.mode {
            Mode::Deflate | Mode::Gzip | Mode::DeflateRaw => {
                State::Pack(Deflate::new_with_config(DeflateConfig {
                    level: s.level.clamp(-1, 9),
                    method: Method::Deflated,
                    window_bits: match self.mode {
                        Mode::Gzip => bits + 16,
                        Mode::DeflateRaw => -bits,
                        _ => bits,
                    },
                    mem_level: s.mem_level.clamp(1, 9),
                    strategy: Strategy::try_from(s.strategy).unwrap_or_default(),
                }))
            }
            _ => State::Unpack(Self::unpacker(s)),
        };
        self.set_dictionary();
    }

    /// (`Inflate::reset` knows the zlib header and raw data only: a gzip member after the first gets a new one.)
    fn unpacker(s: &Settings) -> Inflate {
        let bits = match s.window_bits {
            0 if s.mode != Mode::InflateRaw => 0,
            bits => bits.clamp(8, 15),
        };
        match s.mode {
            Mode::InflateRaw => Inflate::new(false, bits),
            Mode::Gunzip => Inflate::new(true, bits + 16),
            Mode::Unzip => Inflate::new(true, bits + 32),
            _ => Inflate::new(true, bits),
        }
    }

    /// `SetDictionary`. (An unpacker with a header asks for its dictionary.)
    fn set_dictionary(&mut self) {
        let dictionary = &self.settings.dictionary;
        if dictionary.is_empty() {
            return;
        }
        self.result = match &mut self.state {
            State::Pack(c) if self.mode != Mode::Gzip => match c.set_dictionary(dictionary) {
                Ok(_) => Z_OK,
                Err(_) => Z_STREAM_ERROR,
            },
            State::Unpack(c) if self.mode == Mode::InflateRaw => {
                match c.set_dictionary(dictionary) {
                    Ok(_) => Z_OK,
                    Err(e) => number_of(e),
                }
            }
            _ => Z_OK,
        };
    }

    pub(crate) fn run(&mut self, flush: u32, input: &[u8], output: &mut [u8]) -> Left {
        self.flush = flush;
        self.open();
        if self.mode == Mode::Unzip {
            self.look_at_header(input);
        }
        let left = match &mut self.state {
            State::Pack(c) => {
                let (read, wrote) = (c.total_in(), c.total_out());
                self.result = match c.compress(input, output, pack_flush(flush)) {
                    Ok(status) => number(status),
                    Err(e) => e as i32,
                };
                Left {
                    input: input.len() - (c.total_in() - read) as usize,
                    output: output.len() - (c.total_out() - wrote) as usize,
                }
            }
            _ => self.unpack(input, output),
        };
        self.has_place = left.output != 0;
        left
    }

    /// The part of `DoThreadPoolWork` that tells gzip from zlib. zlib finds it out itself; the mode says if members
    /// can follow.
    fn look_at_header(&mut self, input: &[u8]) {
        for byte in input.iter().take(2 - usize::from(self.seen.min(2))) {
            if GZIP.get(usize::from(self.seen)) != Some(byte) {
                self.mode = Mode::Inflate;
                return;
            }
            self.seen += 1;
        }
        if self.seen == 2 {
            self.mode = Mode::Gunzip;
        }
    }

    fn unpack(&mut self, input: &[u8], output: &mut [u8]) -> Left {
        let mut left = Left {
            input: input.len(),
            output: output.len(),
        };
        self.step(input, output, &mut left);
        if self.result == Z_NEED_DICT
            && self.mode != Mode::InflateRaw
            && !self.settings.dictionary.is_empty()
            && let State::Unpack(c) = &mut self.state
        {
            match c.set_dictionary(&self.settings.dictionary) {
                Ok(_) => self.step(input, output, &mut left),
                // Both calls give "data error": this number tells a wrong dictionary from wrong data.
                Err(InflateError::DataError) => self.result = Z_NEED_DICT,
                Err(e) => self.result = number_of(e),
            }
        }
        // More bytes: another member, or bytes that are none. Zeros are padding.
        while self.mode == Mode::Gunzip
            && self.result == Z_STREAM_END
            && !self.settings.is_strict
            && input
                .get(input.len() - left.input)
                .is_some_and(|byte| *byte != 0)
        {
            self.state = State::Unpack(Self::unpacker(&self.settings));
            self.step(input, output, &mut left);
        }
        left
    }

    /// One call of `inflate` on what is left of both sides.
    fn step(&mut self, input: &[u8], output: &mut [u8], left: &mut Left) {
        let State::Unpack(c) = &mut self.state else {
            self.result = Z_STREAM_ERROR;
            return;
        };
        let rest = input.get(input.len() - left.input..).unwrap_or_default();
        let wrote = output.len() - left.output;
        let place = output.get_mut(wrote..).unwrap_or_default();
        let (from, to) = (c.total_in(), c.total_out());
        let result = c.decompress(rest, place, unpack_flush(self.flush));
        left.input -= (c.total_in() - from) as usize;
        left.output -= (c.total_out() - to) as usize;
        self.result = result.map_or_else(number_of, number);
    }

    /// `GetErrorInfo`.
    pub(crate) fn problem(&self) -> Option<Problem> {
        let message = match self.result {
            Z_OK | crate::Z_BUF_ERROR if self.has_place && self.flush == Z_FINISH => {
                "unexpected end of file"
            }
            Z_OK | crate::Z_BUF_ERROR | Z_STREAM_END => return None,
            Z_NEED_DICT if self.settings.dictionary.is_empty() => "Missing dictionary",
            Z_NEED_DICT => "Bad dictionary",
            _ => "Zlib error",
        };
        Some(self.problem_of(message))
    }

    /// `ErrorForMessage`: the text of zlib itself, if it has one.
    fn problem_of(&self, message: &'static str) -> Problem {
        let own = match &self.state {
            State::New => None,
            State::Pack(c) => c.error_message(),
            State::Unpack(c) => c.error_message(),
        };
        Problem::new(own.unwrap_or(message), name_of(self.result), self.result)
    }

    /// `ResetStream`.
    pub(crate) fn reset(&mut self) -> Result<(), Problem> {
        self.open();
        self.result = Z_OK;
        match &mut self.state {
            State::Pack(c) => c.reset(),
            _ => self.state = State::Unpack(Self::unpacker(&self.settings)),
        }
        self.set_dictionary();
        match self.result {
            Z_OK => Ok(()),
            _ => Err(self.problem_of("Failed to set dictionary")),
        }
    }

    /// `SetParams`. (The strategy only chooses between ways to pack: `zlib-rs` changes the level alone.)
    pub(crate) fn set_level(&mut self, level: i32) -> Result<(), Problem> {
        self.open();
        self.result = Z_OK;
        if let State::Pack(c) = &mut self.state
            && self.mode != Mode::Gzip
            && let Err(e) = c.set_level(level)
        {
            self.result = e as i32;
            return Err(self.problem_of("Failed to set parameters"));
        }
        Ok(())
    }
}

fn number(status: Status) -> i32 {
    match status {
        Status::Ok => Z_OK,
        Status::StreamEnd => Z_STREAM_END,
        Status::BufError => crate::Z_BUF_ERROR,
    }
}

fn number_of(e: InflateError) -> i32 {
    match e {
        InflateError::NeedDict { .. } => Z_NEED_DICT,
        InflateError::StreamError => Z_STREAM_ERROR,
        InflateError::DataError => Z_DATA_ERROR,
        InflateError::MemError => Z_MEM_ERROR,
    }
}

fn pack_flush(flush: u32) -> DeflateFlush {
    match flush {
        1 => DeflateFlush::PartialFlush,
        2 => DeflateFlush::SyncFlush,
        3 => DeflateFlush::FullFlush,
        Z_FINISH => DeflateFlush::Finish,
        5 => DeflateFlush::Block,
        _ => DeflateFlush::NoFlush,
    }
}

/// (An unpacker makes no difference between the first 4.)
fn unpack_flush(flush: u32) -> InflateFlush {
    match flush {
        0 => InflateFlush::NoFlush,
        Z_FINISH => InflateFlush::Finish,
        5 => InflateFlush::Block,
        _ => InflateFlush::SyncFlush,
    }
}

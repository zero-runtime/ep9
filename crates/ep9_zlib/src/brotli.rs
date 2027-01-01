//! brotli: node's `BrotliEncoderContext` and `BrotliDecoderContext`.

use ::brotli::enc::StandardAlloc;
use ::brotli::enc::encode::{
    BrotliEncoderOperation, BrotliEncoderParameter as Key, BrotliEncoderStateStruct,
};
use brotli_decompressor::{
    BrotliDecoderErrorCode, BrotliDecompressStream, BrotliResult, BrotliState,
};

use crate::{Left, Problem};

/// `BROTLI_OPERATION_FINISH`.
const FINISH: u32 = 2;

type Packer = BrotliEncoderStateStruct<StandardAlloc>;
type Unpacker = BrotliState<StandardAlloc, StandardAlloc, StandardAlloc>;

pub struct PackBrotli {
    /// The parameters of the program: the numbers of `BROTLI_PARAM_*` and their values.
    params: Vec<(u32, u32)>,
    dictionary: Vec<u8>,
    state: Option<Box<Packer>>,
    is_good: bool,
}

impl PackBrotli {
    /// `None` if a parameter has a value that brotli refuses. `params`: pairs of a number (0 to 8) and a value.
    pub fn new(params: Vec<(u32, u32)>, dictionary: Vec<u8>) -> Option<PackBrotli> {
        // BROTLI_PARAM_DISABLE_LITERAL_CONTEXT_MODELING is the only one with a check.
        if params.iter().any(|(key, value)| *key == 4 && *value > 1) {
            return None;
        }
        Some(PackBrotli {
            params,
            dictionary,
            state: None,
            is_good: true,
        })
    }

    pub(crate) fn weight(&self) -> usize {
        let of = |key: u32| self.params.iter().rev().find(|p| p.0 == key).map(|p| p.1);
        // The ring of the window, and the tables of the search: about 4 times the window at quality 10 and 11.
        let window = 1usize << of(2).unwrap_or(22).clamp(10, 24);
        match of(1).unwrap_or(11) {
            0..=1 => 1 << 20,
            2..=9 => window * 2,
            _ => window * 4,
        }
    }

    fn open(params: &[(u32, u32)], dictionary: &[u8]) -> Box<Packer> {
        let mut state = Box::new(Packer::new(StandardAlloc::default()));
        for &(key, value) in params {
            let key = match key {
                0 => Key::BROTLI_PARAM_MODE,
                1 => Key::BROTLI_PARAM_QUALITY,
                2 => Key::BROTLI_PARAM_LGWIN,
                3 => Key::BROTLI_PARAM_LGBLOCK,
                4 => Key::BROTLI_PARAM_DISABLE_LITERAL_CONTEXT_MODELING,
                5 => Key::BROTLI_PARAM_SIZE_HINT,
                6 => Key::BROTLI_PARAM_LARGE_WINDOW,
                // BROTLI_PARAM_NPOSTFIX and NDIRECT choose the code of the distances: this packer chooses alone.
                _ => continue,
            };
            state.set_parameter(key, value);
        }
        if !dictionary.is_empty() {
            state.set_custom_dictionary(dictionary.len(), dictionary);
        }
        state
    }

    pub(crate) fn run(&mut self, flush: u32, input: &[u8], output: &mut [u8]) -> Left {
        let state = self
            .state
            .get_or_insert_with(|| Self::open(&self.params, &self.dictionary));
        let mut left = Left {
            input: input.len(),
            output: output.len(),
        };
        let (mut read, mut wrote) = (0, 0);
        let operation = match flush {
            0 => BrotliEncoderOperation::BROTLI_OPERATION_PROCESS,
            1 => BrotliEncoderOperation::BROTLI_OPERATION_FLUSH,
            FINISH => BrotliEncoderOperation::BROTLI_OPERATION_FINISH,
            _ => BrotliEncoderOperation::BROTLI_OPERATION_EMIT_METADATA,
        };
        self.is_good = state.compress_stream(
            operation,
            &mut left.input,
            input,
            &mut read,
            &mut left.output,
            output,
            &mut wrote,
            &mut None,
            &mut |_, _, _, _| {},
        );
        left
    }

    pub(crate) fn problem(&self) -> Option<Problem> {
        (!self.is_good)
            .then(|| Problem::new("Compression failed", "ERR_BROTLI_COMPRESSION_FAILED", -1))
    }

    /// (node makes a new state here, with no parameter and no dictionary.)
    pub(crate) fn reset(&mut self) {
        self.params.clear();
        self.dictionary.clear();
        self.state = None;
        self.is_good = true;
    }
}

pub struct UnpackBrotli {
    /// `BROTLI_DECODER_PARAM_LARGE_WINDOW`.
    is_large: bool,
    dictionary: Vec<u8>,
    state: Option<Box<Unpacker>>,
    needs_input: bool,
    is_last: bool,
    error: Option<BrotliDecoderErrorCode>,
}

impl UnpackBrotli {
    /// `None` if a parameter is none of brotli.
    pub fn new(params: &[(u32, u32)], dictionary: Vec<u8>) -> Option<UnpackBrotli> {
        if params.iter().any(|(key, _)| *key > 1) {
            return None;
        }
        Some(UnpackBrotli {
            is_large: params.iter().any(|(key, value)| *key == 1 && *value != 0),
            dictionary,
            state: None,
            needs_input: false,
            is_last: false,
            error: None,
        })
    }

    pub(crate) fn weight(&self) -> usize {
        64 << 10
    }

    pub(crate) fn run(&mut self, flush: u32, input: &[u8], output: &mut [u8]) -> Left {
        self.is_last = flush == FINISH;
        let (is_large, dictionary) = (self.is_large, &mut self.dictionary);
        let state = self.state.get_or_insert_with(|| {
            let [a, b, c] = [(); 3].map(|()| StandardAlloc::default());
            let mut state = Box::new(match is_large {
                true => Unpacker::new(a, b, c),
                false => Unpacker::new_strict(a, b, c),
            });
            if !dictionary.is_empty() {
                state.attach_dictionary(std::mem::take(dictionary).into());
            }
            state
        });
        let mut left = Left {
            input: input.len(),
            output: output.len(),
        };
        let (mut read, mut wrote, mut total) = (0, 0, 0);
        let result = BrotliDecompressStream(
            &mut left.input,
            &mut read,
            input,
            &mut left.output,
            &mut wrote,
            output,
            &mut total,
            state,
        );
        self.needs_input = matches!(result, BrotliResult::NeedsMoreInput);
        if matches!(result, BrotliResult::ResultFailure) {
            self.error = Some(state.error_code);
        }
        left
    }

    pub(crate) fn problem(&self) -> Option<Problem> {
        if let Some(code) = self.error {
            let name = format!("{code:?}");
            let name = name.trim_start_matches("BROTLI_DECODER");
            return Some(Problem::new(
                "Decompression failed",
                format!("ERR_{name}"),
                code as i32,
            ));
        }
        (self.is_last && self.needs_input).then(Problem::cut_short)
    }

    pub(crate) fn reset(&mut self) {
        self.dictionary.clear();
        self.is_large = false;
        self.state = None;
        self.error = None;
        self.needs_input = false;
    }
}

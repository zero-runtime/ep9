//! Each codec: there and back in all sizes of pieces, what node says to wrong bytes, and that no wrong byte makes a
//! panic. The expected texts are those of node v24.22.1.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use ep9_zlib::{
    Codec, Mode, PackBrotli, PackZstd, Problem, Settings, Step, UnpackBrotli, UnpackZstd, Zlib,
    ZstdSettings, crc32,
};

type Any = Box<dyn Step>;

fn zstd(params: &[(u32, u32)], pledge: Option<u64>, dictionary: &[u8]) -> Any {
    Box::new(PackZstd::new(
        ZstdSettings::new(params, pledge, dictionary).unwrap(),
    ))
}

fn zlib(mode: Mode) -> Any {
    zlib_with(mode, &[], false)
}

fn settings(mode: Mode) -> Settings {
    Settings {
        mode,
        level: -1,
        window_bits: 15,
        mem_level: 8,
        strategy: 0,
        dictionary: Vec::new(),
        is_strict: false,
    }
}

fn zlib_with(mode: Mode, dictionary: &[u8], is_strict: bool) -> Any {
    Box::new(Codec::Zlib(Zlib::new(Settings {
        dictionary: dictionary.to_vec(),
        is_strict,
        ..settings(mode)
    })))
}

fn pair(name: &str) -> (Any, Any) {
    match name {
        "deflate" => (zlib(Mode::Deflate), zlib(Mode::Inflate)),
        "gzip" => (zlib(Mode::Gzip), zlib(Mode::Gunzip)),
        "unzip" => (zlib(Mode::Deflate), zlib(Mode::Unzip)),
        "gzip-unzip" => (zlib(Mode::Gzip), zlib(Mode::Unzip)),
        "raw" => (zlib(Mode::DeflateRaw), zlib(Mode::InflateRaw)),
        "brotli" => (
            Box::new(Codec::PackBrotli(
                PackBrotli::new(vec![(1, 5)], Vec::new()).unwrap(),
            )),
            Box::new(Codec::UnpackBrotli(
                UnpackBrotli::new(&[], Vec::new()).unwrap(),
            )),
        ),
        _ => (zstd(&[(201, 1)], None, &[]), unzstd(&[], &[], false)),
    }
}

const NAMES: [&str; 7] = [
    "deflate",
    "gzip",
    "unzip",
    "gzip-unzip",
    "raw",
    "brotli",
    "zstd",
];

/// The numbers of "end" and of "flush" of a codec.
fn end_of(name: &str) -> (u32, u32) {
    match name {
        "brotli" => (2, 1),
        "zstd" => (2, 1),
        _ => (4, 2),
    }
}

/// `processChunkSync` of `lib/zlib.js`: calls until the output keeps a place.
fn feed(
    codec: &mut Any,
    flush: u32,
    mut input: &[u8],
    place: usize,
    all: &mut Vec<u8>,
) -> Result<usize, Problem> {
    let mut output = vec![0; place];
    for _ in 0..10_000_000 {
        let left = codec.run(flush, input, &mut output);
        if let Some(problem) = codec.problem() {
            return Err(problem);
        }
        all.extend_from_slice(&output[..place - left.output]);
        input = &input[input.len() - left.input..];
        if left.output != 0 {
            return Ok(left.input);
        }
    }
    panic!("it never ends");
}

fn unzstd(params: &[(u32, u32)], dictionary: &[u8], is_strict: bool) -> Any {
    Box::new(Codec::UnpackZstd(
        UnpackZstd::new(params, dictionary, is_strict).unwrap(),
    ))
}

/// Bytes with repeats and without, the same at each run.
fn sample(size: usize) -> Vec<u8> {
    let mut x = 0x2545_f491_4f6c_dd1du64;
    let mut out = Vec::with_capacity(size);
    while out.len() < size {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        match x % 5 {
            0 => out.extend_from_slice(&x.to_le_bytes()),
            1 => out.extend_from_slice(&vec![b'a'; (x >> 20) as usize % 700]),
            _ => out.extend_from_slice(b"the quick brown fox jumps over the lazy dog, "),
        }
    }
    out.truncate(size);
    out
}

fn pack(name: &str, data: &[u8]) -> Vec<u8> {
    let mut packed = Vec::new();
    feed(
        &mut pair(name).0,
        end_of(name).0,
        data,
        1 << 16,
        &mut packed,
    )
    .unwrap();
    packed
}

fn unpack(name: &str, data: &[u8]) -> Result<Vec<u8>, Problem> {
    let mut plain = Vec::new();
    feed(&mut pair(name).1, end_of(name).0, data, 1 << 16, &mut plain)?;
    Ok(plain)
}

#[test]
fn all_pieces() {
    for name in NAMES {
        let (end, flush) = end_of(name);
        for size in [0, 1, 2, 100, 5_000, 270_000] {
            let data = sample(size);
            for (read, place, flushes) in [
                (usize::MAX, 1 << 16, false),
                (usize::MAX, 64, false),
                (1000, 1 << 14, false),
                (1000, 100, true),
                (131_072, 131_072, true),
                (7, 1 << 14, false),
            ] {
                if read < 100 && size > 5_000 {
                    continue;
                }
                let (mut packer, mut unpacker) = pair(name);
                for round in 0..if size > 5_000 { 1 } else { 2 } {
                    let what = format!("{name} size {size} read {read} place {place} {round}");
                    let mut packed = Vec::new();
                    for part in data.chunks(read.min(size.max(1))) {
                        let op = if flushes { flush } else { 0 };
                        assert_eq!(
                            feed(&mut packer, op, part, place, &mut packed),
                            Ok(0),
                            "{what}"
                        );
                    }
                    assert_eq!(
                        feed(&mut packer, end, &[], place, &mut packed),
                        Ok(0),
                        "{what}"
                    );
                    let mut plain = Vec::new();
                    for part in packed.chunks(read) {
                        assert_eq!(
                            feed(&mut unpacker, 0, part, place, &mut plain),
                            Ok(0),
                            "{what}"
                        );
                    }
                    feed(&mut unpacker, end, &[], place, &mut plain).expect(&what);
                    assert!(plain == data, "{what}");
                    packer.reset().unwrap();
                    unpacker.reset().unwrap();
                }
            }
        }
    }
}

/// After a flush the other side has all bytes.
#[test]
fn flush_gives_all() {
    for name in NAMES {
        let (mut packer, mut unpacker) = pair(name);
        let flush = end_of(name).1;
        let mut plain = Vec::new();
        for i in 1..30 {
            let part = sample(i * 37);
            let mut packed = Vec::new();
            feed(&mut packer, flush, &part, 1 << 14, &mut packed).unwrap();
            plain.clear();
            feed(&mut unpacker, flush, &packed, 1 << 14, &mut plain).unwrap();
            assert!(plain == part, "{name} {i}");
        }
    }
}

#[test]
fn cut_input() {
    for name in NAMES {
        let packed = pack(name, &sample(300));
        for n in 0..packed.len() {
            let problem = unpack(name, &packed[..n]).expect_err(name);
            assert_eq!(problem.message, "unexpected end of file", "{name} {n}");
            assert_eq!((&*problem.code, problem.errno), ("Z_BUF_ERROR", -5));
        }
    }
}

/// Each changed byte: an answer or an error, never a panic and never an endless loop.
#[test]
fn wrong_bytes() {
    for name in NAMES {
        let packed = pack(name, &sample(600));
        for i in 0..packed.len() {
            for bit in 0..8 {
                let mut wrong = packed.clone();
                wrong[i] ^= 1 << bit;
                let _ = unpack(name, &wrong);
                let (_, mut unpacker) = pair(name);
                let mut plain = Vec::new();
                for part in wrong.chunks(3) {
                    if feed(&mut unpacker, 0, part, 50, &mut plain).is_err() {
                        break;
                    }
                }
            }
        }
    }
}

#[test]
fn members_of_gzip() {
    let data = sample(500);
    let one = pack("gzip", &data);
    let two = [one.clone(), one.clone()].concat();
    let twice = [data.clone(), data.clone()].concat();
    assert!(unpack("gzip", &two).unwrap() == twice);
    assert!(unpack("gzip-unzip", &two).unwrap() == twice);
    let zeros = [&one[..], &[0; 9]].concat();
    assert!(unpack("gzip", &zeros).unwrap() == data);
    let junk = [&one[..], &[1, 2, 3, 4, 5, 6, 7, 8]].concat();
    let problem = unpack("gzip", &junk).unwrap_err();
    assert_eq!(
        (&*problem.message, &*problem.code, problem.errno),
        ("incorrect header check", "Z_DATA_ERROR", -3)
    );
    // (the caller reports what is left)
    let mut strict = zlib_with(Mode::Gunzip, &[], true);
    let mut plain = Vec::new();
    assert_eq!(feed(&mut strict, 4, &two, 4096, &mut plain), Ok(one.len()));
}

#[test]
fn frames_of_zstd() {
    let data = sample(500);
    let one = pack("zstd", &data);
    let twice = [data.clone(), data.clone()].concat();
    let skip = [0x5a, 0x2a, 0x4d, 0x18, 3, 0, 0, 0, 7, 7, 7];
    assert!(unpack("zstd", &[&one[..], &one[..]].concat()).unwrap() == twice);
    assert!(unpack("zstd", &[&one[..], &skip[..], &one[..]].concat()).unwrap() == twice);
    assert!(unpack("zstd", &[&skip[..], &one[..]].concat()).unwrap() == data);
    let cases: [(&[u8], bool); 6] = [
        (&[0], true),
        (&[0x28], true),
        (&[0x28, 0xb5, 0x2f], true),
        (&[1, 2, 3, 4, 5], true),
        (&skip[..4], false),
        (&skip[..9], false),
    ];
    for (tail, is_junk) in cases {
        for is_strict in [false, true] {
            let bytes = [&one[..], tail].concat();
            for size in [1, 4, 5, 1000] {
                let mut codec = unzstd(&[], &[], is_strict);
                let mut plain = Vec::new();
                let done = bytes
                    .chunks(size)
                    .try_for_each(|part| feed(&mut codec, 0, part, 4096, &mut plain).map(|_| ()))
                    .and_then(|()| feed(&mut codec, 2, &[], 4096, &mut plain).map(|_| ()));
                let code = done.err().map(|e| e.code.into_owned());
                let expected = match (is_junk, is_strict) {
                    (true, false) => None,
                    (true, true) => Some("ERR_TRAILING_JUNK_AFTER_STREAM_END"),
                    (false, _) => Some("Z_BUF_ERROR"),
                };
                assert_eq!(code.as_deref(), expected, "{tail:?} {is_strict} {size}");
            }
        }
    }
}

#[test]
fn errors_of_zstd() {
    // node: zstdCompressSync("hello hello hello hello hello hello hello hello")
    let good = [
        0x28, 0xb5, 0x2f, 0xfd, 0x20, 0x2f, 0x65, 0, 0, 0x30, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x20,
        1, 0, 2, 0x95, 0x22,
    ];
    assert_eq!(
        unpack("zstd", &good).unwrap(),
        b"hello hello hello hello hello hello hello hello"
    );
    let code = |i: usize| {
        let mut wrong = good;
        wrong[i] ^= 0x55;
        unpack("zstd", &wrong)
            .err()
            .map(|e| (e.code.into_owned(), e.errno))
    };
    let is = |name: &str, n: i32| Some((format!("ZSTD_error_{name}"), n));
    for i in 0..4 {
        assert_eq!(code(i), is("prefix_unknown", 10));
    }
    assert_eq!(code(4), is("dictionary_wrong", 32));
    assert_eq!(code(5), is("corruption_detected", 20));
    assert_eq!(code(9), is("corruption_detected", 20));
    assert_eq!(code(10), None);
    // A checksum that is wrong.
    let mut packed = pack("zstd", &sample(300));
    *packed.last_mut().unwrap() ^= 1;
    assert_eq!(unpack("zstd", &packed).unwrap_err().errno, 22);
}

/// A block that says more bytes than its frame allows: the error comes with the header of the block, not after all of
/// its bytes, and nothing keeps them.
#[test]
fn block_of_zstd_over_the_limit() {
    // A window of 1 KiB, then the header of a last block of 2,000 plain bytes, or of a block of a type that is none.
    let frame = [0x28, 0xb5, 0x2f, 0xfd, 0, 0];
    let head = |head: u32| [&frame[..], &head.to_le_bytes()[..3]].concat();
    for bytes in [
        head((2_000 << 3) | 1),
        head((2_000 << 3) | 5),
        head((5 << 3) | 6),
    ] {
        for size in [1, 4, 9] {
            for tail in [0, 1, 500] {
                let bytes = [&bytes[..], &vec![7; tail]].concat();
                let mut codec = unzstd(&[], &[], false);
                let done = bytes
                    .chunks(size)
                    .try_for_each(|part| feed(&mut codec, 0, part, 64, &mut Vec::new()).map(drop));
                assert_eq!(done.map_err(|e| e.errno), Err(20), "{size} {tail}");
            }
        }
    }
    let good = [&head((5 << 3) | 1)[..], b"hello"].concat();
    assert_eq!(unpack("zstd", &good).unwrap(), b"hello");
}

#[test]
fn settings_of_zstd() {
    let made = |params: &[(u32, u32)]| ZstdSettings::new(params, None, &[]).is_ok();
    for (key, good, bad) in [
        (101, vec![0, 10, 31], vec![1, 9, 32]),
        (104, vec![0, 1, 30], vec![31]),
        (107, vec![0, 1, 9], vec![10]),
        (130, vec![0, 1, 1340, 1 << 17], vec![(1 << 17) + 1]),
        (160, vec![0, 1, 2], vec![3]),
        (400, vec![0, 1, 2000], vec![]),
        (300, vec![], vec![0, 1]),
    ] {
        for value in good {
            assert!(made(&[(key, value)]), "{key} {value}");
        }
        for value in bad {
            assert!(!made(&[(key, value)]), "{key} {value}");
        }
    }
    let data = sample(200_000);
    for params in [
        vec![(100, 1)],
        vec![(100, 19)],
        vec![(100, (-5i32).cast_unsigned())],
        vec![(100, 100), (101, 12)],
        vec![(107, 9), (105, 3)],
        vec![(160, 1), (101, 20)],
        vec![(200, 0), (201, 1)],
        vec![(130, 1340)],
    ] {
        let mut codec = zstd(&params, None, &[]);
        let mut packed = Vec::new();
        for part in data.chunks(30_000) {
            feed(&mut codec, 0, part, 1 << 14, &mut packed).unwrap();
        }
        feed(&mut codec, 2, &[], 1 << 14, &mut packed).unwrap();
        assert!(unpack("zstd", &packed).unwrap() == data, "{params:?}");
    }
    // The window of a frame that is over the limit.
    let mut codec = zstd(&[(101, 20)], None, &[]);
    let mut packed = Vec::new();
    feed(&mut codec, 0, &data, 1 << 18, &mut packed).unwrap();
    let mut small = unzstd(&[(100, 12)], &[], false);
    let problem = feed(&mut small, 0, &packed, 1 << 18, &mut Vec::new()).unwrap_err();
    assert_eq!(
        problem.message,
        "Frame requires too much memory for decoding"
    );
    assert!(UnpackZstd::new(&[(100, 9)], &[], false).is_err());
}

#[test]
fn size_said_before() {
    let data = sample(50_000);
    for (pledge, is_good) in [(50_000, true), (49_999, false), (50_001, false), (0, false)] {
        for size in [50_000, 7_000] {
            let mut codec = zstd(&[], Some(pledge), &[]);
            let mut packed = Vec::new();
            let done = match size {
                50_000 => feed(&mut codec, 2, &data, 1 << 14, &mut packed),
                _ => data
                    .chunks(size)
                    .try_for_each(|part| {
                        feed(&mut codec, 0, part, 1 << 14, &mut packed).map(|_| ())
                    })
                    .and_then(|()| feed(&mut codec, 2, &[], 1 << 14, &mut packed)),
            };
            assert_eq!(done.is_ok(), is_good, "{pledge} {size}");
            match done {
                Ok(_) => assert!(unpack("zstd", &packed).unwrap() == data),
                Err(e) => assert_eq!((&*e.code, e.errno), ("ZSTD_error_srcSize_wrong", 72)),
            }
        }
    }
}

#[test]
fn dictionaries() {
    let dictionary = sample(3_000);
    let data = [&dictionary[500..1500], b"and more"].concat();
    type Make = fn(&[u8]) -> Any;
    let pairs: [(&str, Make, Make, u32); 5] = [
        (
            "deflate",
            |d| zlib_with(Mode::Deflate, d, false),
            |d| zlib_with(Mode::Inflate, d, false),
            4,
        ),
        (
            "raw",
            |d| zlib_with(Mode::DeflateRaw, d, false),
            |d| zlib_with(Mode::InflateRaw, d, false),
            4,
        ),
        (
            "unzip",
            |d| zlib_with(Mode::Deflate, d, false),
            |d| zlib_with(Mode::Unzip, d, false),
            4,
        ),
        (
            "brotli",
            |d| {
                Box::new(Codec::PackBrotli(
                    PackBrotli::new(Vec::new(), d.to_vec()).unwrap(),
                ))
            },
            |d| {
                Box::new(Codec::UnpackBrotli(
                    UnpackBrotli::new(&[], d.to_vec()).unwrap(),
                ))
            },
            2,
        ),
        ("zstd", |d| zstd(&[], None, d), |d| unzstd(&[], d, false), 2),
    ];
    for (name, packer, unpacker, end) in pairs {
        let mut codec = packer(&dictionary);
        let (mut packed, mut plain) = (Vec::new(), Vec::new());
        feed(&mut codec, end, &data, 4096, &mut packed).unwrap();
        // The dictionary was of use: the data has bytes that nothing else can pack.
        assert!(
            packed.len() < pack("raw", &data).len(),
            "{name} {}",
            packed.len()
        );
        feed(&mut unpacker(&dictionary), end, &packed, 4096, &mut plain).unwrap();
        assert!(plain == data, "{name}");
        // One byte after the other.
        let mut codec = unpacker(&dictionary);
        plain.clear();
        for part in packed.chunks(1) {
            feed(&mut codec, 0, part, 4096, &mut plain).unwrap();
        }
        assert!(plain == data, "{name}");
    }
    let mut packed = Vec::new();
    feed(
        &mut zlib_with(Mode::Deflate, b"words", false),
        4,
        &data,
        4096,
        &mut packed,
    )
    .unwrap();
    for (dictionary, message) in [("", "Missing dictionary"), ("other", "Bad dictionary")] {
        let mut codec = zlib_with(Mode::Inflate, dictionary.as_bytes(), false);
        let problem = feed(&mut codec, 4, &packed, 4096, &mut Vec::new()).unwrap_err();
        assert_eq!(
            (&*problem.message, &*problem.code, problem.errno),
            (message, "Z_NEED_DICT", 2)
        );
    }
}

#[test]
fn level_in_the_middle() {
    let data = sample(100_000);
    let mut codec = Codec::Zlib(Zlib::new(settings(Mode::Deflate)));
    let mut packed = vec![0; 1 << 18];
    let mut at = 0;
    for (i, part) in data.chunks(9_000).chain([&[][..]]).enumerate() {
        // (5 is Z_BLOCK, that node uses here; 4 is the end)
        let end = if part.is_empty() { 4 } else { 5 };
        let left = codec.run(end, part, &mut packed[at..]);
        assert_eq!((left.input, codec.problem()), (0, None));
        at = (1 << 18) - left.output;
        if end == 5 {
            codec.set_level((i % 10) as i32).unwrap();
        }
    }
    assert!(unpack("deflate", &packed[..at]).unwrap() == data);
}

/// Numbers that only a program with the handle in its hand can give.
#[test]
fn settings_out_of_range() {
    for mode in [
        Mode::Deflate,
        Mode::Inflate,
        Mode::Gzip,
        Mode::Gunzip,
        Mode::DeflateRaw,
        Mode::InflateRaw,
        Mode::Unzip,
    ] {
        for window_bits in [0, 1, 8, 16, 40, 255] {
            for (level, mem_level, strategy) in [(-9, 0, 9), (99, 99, -1)] {
                let mut codec = Codec::Zlib(Zlib::new(Settings {
                    mode,
                    level,
                    window_bits,
                    mem_level,
                    strategy,
                    dictionary: Vec::new(),
                    is_strict: false,
                }));
                let _ = codec.run(77, b"abc", &mut [0; 9]);
                let _ = codec.set_level(99);
                let _ = codec.reset();
                assert!(codec.weight() < 1 << 20);
            }
        }
    }
}

#[test]
fn goes_to_another_thread() {
    fn is_send<T: Send + 'static>() {}
    is_send::<Codec>();
    is_send::<ZstdSettings>();
}

#[test]
fn crc() {
    assert_eq!(crc32(b"", 0), 0);
    assert_eq!(crc32(b"hello world", 0), 0x0d4a_1185);
    assert_eq!(crc32(b"world", crc32(b"hello ", 0)), 0x0d4a_1185);
}

//! The perf map and jitdump writers (H24-Q2; H38 I2b): the bytes against the perf jitdump
//! layout written out by hand, the reader and its refusals, and the files of this process.

use super::*;

fn le32(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}
fn le64(v: u64) -> [u8; 8] {
    v.to_le_bytes()
}

/// The header, one DEBUG_INFO, one CODE_LOAD and CODE_CLOSE, byte by byte against the perf
/// layout (little-endian: every ep9 target). The expected bytes are built from the field
/// list of the format, not from the writer.
#[test]
#[cfg(target_endian = "little")]
fn the_bytes_follow_the_jitdump_layout() {
    let mut d = JitDump::new(
        Vec::new(),
        &DumpHeader {
            elf_mach: EM_AARCH64,
            pid: 0x1234,
            timestamp: 0x0102_0304_0506_0708,
        },
    )
    .unwrap();
    let code = [0xC0, 0x03, 0x5F, 0xD6]; // ret
    let index = d
        .code_load_with_debug(
            &CodeLoad {
                timestamp: 6,
                tid: 0x55,
                addr: 0x7000,
                code: &code,
                name: "f",
            },
            &[DebugEntry {
                addr: 0x7004,
                line: 3,
                discrim: 9,
                file: "a.js",
            }],
        )
        .unwrap();
    assert_eq!(index, 0);
    assert_eq!(d.next_index(), 1);
    let got = d.close(7).unwrap();

    let mut want = Vec::new();
    // header: magic, version, total_size, elf_mach, pad1, pid, timestamp, flags
    want.extend(le32(0x4A69_5444));
    want.extend(le32(1));
    want.extend(le32(40));
    want.extend(le32(183));
    want.extend(le32(0));
    want.extend(le32(0x1234));
    want.extend(le64(0x0102_0304_0506_0708));
    want.extend(le64(0));
    assert_eq!(want.len(), 40);
    // DEBUG_INFO: id 2, total_size, timestamp; code_addr, nr_entry; entry: addr, lineno,
    // discrim, name + NUL; zero pad to 8. 16 + 16 + 8 + 4 + 4 + 5 = 53 -> 56. The time stamp
    // and code_addr are those of the CODE_LOAD.
    want.extend(le32(2));
    want.extend(le32(56));
    want.extend(le64(6));
    want.extend(le64(0x7000));
    want.extend(le64(1));
    want.extend(le64(0x7004));
    want.extend(le32(3));
    want.extend(le32(9));
    want.extend(b"a.js\0");
    want.extend([0, 0, 0]);
    // CODE_LOAD: id 0, total_size, timestamp; pid, tid, vma, code_addr, code_size,
    // code_index; name + NUL; code. 16 + 40 + 2 + 4 = 62.
    want.extend(le32(0));
    want.extend(le32(62));
    want.extend(le64(6));
    want.extend(le32(0x1234));
    want.extend(le32(0x55));
    want.extend(le64(0x7000));
    want.extend(le64(0x7000));
    want.extend(le64(4));
    want.extend(le64(0));
    want.extend(b"f\0");
    want.extend(code);
    // CODE_CLOSE: id 3, total_size 16, timestamp.
    want.extend(le32(3));
    want.extend(le32(16));
    want.extend(le64(7));
    assert_eq!(got, want);
}

/// The reader gives back what the writer wrote; code indexes count up.
#[test]
fn the_reader_reads_what_the_writer_wrote() {
    let mut d = JitDump::new(
        Vec::new(),
        &DumpHeader {
            elf_mach: EM_X86_64,
            pid: 77,
            timestamp: 1,
        },
    )
    .unwrap();
    let a = [0x90u8; 13];
    let b = [0xCCu8; 3];
    let i0 = d
        .code_load(&CodeLoad {
            timestamp: 2,
            tid: 8,
            addr: 0x1000,
            code: &a,
            name: "one",
        })
        .unwrap();
    let i1 = d
        .code_load_with_debug(
            &CodeLoad {
                timestamp: 4,
                tid: 8,
                addr: 0x2000,
                code: &b,
                name: "two\nlines\0",
            },
            &[
                DebugEntry {
                    addr: 0x2000,
                    line: 1,
                    discrim: 0,
                    file: "x.js",
                },
                DebugEntry {
                    addr: 0x2002,
                    line: 2,
                    discrim: 4,
                    file: "x.js",
                },
            ],
        )
        .unwrap();
    assert_eq!((i0, i1), (0, 1));
    let bytes = d.close(5).unwrap();
    let (h, recs) = read_jitdump(&bytes).unwrap();
    assert_eq!(
        h,
        ReadHeader {
            version: 1,
            size: 40,
            elf_mach: EM_X86_64,
            pid: 77,
            timestamp: 1,
            flags: 0,
        }
    );
    assert_eq!(
        recs,
        [
            ReadRecord::CodeLoad {
                timestamp: 2,
                pid: 77,
                tid: 8,
                vma: 0x1000,
                addr: 0x1000,
                index: 0,
                name: "one".into(),
                code: a.to_vec(),
            },
            ReadRecord::DebugInfo {
                timestamp: 4,
                addr: 0x2000,
                entries: vec![(0x2000, 1, 0, "x.js".into()), (0x2002, 2, 4, "x.js".into()),],
            },
            ReadRecord::CodeLoad {
                timestamp: 4,
                pid: 77,
                tid: 8,
                vma: 0x2000,
                addr: 0x2000,
                index: 1,
                name: "two?lines?".into(),
                code: b.to_vec(),
            },
            ReadRecord::CodeClose { timestamp: 5 },
        ]
    );
}

fn sample() -> Vec<u8> {
    let mut d = JitDump::new(
        Vec::new(),
        &DumpHeader {
            elf_mach: EM_AARCH64,
            pid: 1,
            timestamp: 0,
        },
    )
    .unwrap();
    d.code_load(&CodeLoad {
        timestamp: 0,
        tid: 1,
        addr: 0x10,
        code: &[1, 2, 3, 4],
        name: "s",
    })
    .unwrap();
    d.close(0).unwrap()
}

fn refused(bytes: &[u8]) -> String {
    read_jitdump(bytes)
        .expect_err("the reader must refuse this file")
        .to_string()
}

/// Negative controls: the reader refuses each broken form, so a pass of the file tests means
/// the form holds.
#[test]
fn the_reader_refuses_broken_files() {
    let good = sample();
    read_jitdump(&good).unwrap();
    // CODE_LOAD starts at 40; its total_size is at 44; its code_size field at 40 + 40.
    let load_size = 16 + 40 + 2 + 4;

    let mut b = good.clone();
    b[0] ^= 1;
    assert!(refused(&b).contains("magic"));

    let mut b = good.clone();
    b[4..8].copy_from_slice(&2u32.to_ne_bytes());
    assert!(refused(&b).contains("version"));

    let mut b = good.clone();
    b[8..12].copy_from_slice(&39u32.to_ne_bytes());
    assert!(refused(&b).contains("header size"));

    // A file cut inside the CODE_LOAD record.
    assert!(refused(&good[..40 + 20]).contains("past the end"));

    // code_size 5: the code would not end the record.
    let mut b = good.clone();
    b[80..88].copy_from_slice(&5u64.to_ne_bytes());
    assert!(refused(&b).contains("do not end"));

    // A record size below the prefix.
    let mut b = good.clone();
    b[44..48].copy_from_slice(&8u32.to_ne_bytes());
    assert!(refused(&b).contains("below 16"));

    // A name with no NUL in its record.
    let mut b = good.clone();
    let name_at = 40 + 56;
    b[name_at + 1] = b'x';
    assert!(refused(&b).contains("NUL") || refused(&b).contains("do not end"));

    // A record after CODE_CLOSE.
    let mut b = good.clone();
    b.extend_from_slice(&good[40..40 + load_size]);
    assert!(refused(&b).contains("after CODE_CLOSE"));

    // A CODE_CLOSE that is not empty.
    let mut b = good[..40 + load_size].to_vec();
    b.extend_from_slice(&3u32.to_ne_bytes());
    b.extend_from_slice(&24u32.to_ne_bytes());
    b.extend_from_slice(&0u64.to_ne_bytes());
    b.extend_from_slice(&0u64.to_ne_bytes());
    assert!(refused(&b).contains("not empty"));
}

/// A DEBUG_INFO record (at 40) with one entry of file "a", then the CODE_LOAD of "s".
fn sample_with_debug() -> Vec<u8> {
    let mut d = JitDump::new(
        Vec::new(),
        &DumpHeader {
            elf_mach: EM_AARCH64,
            pid: 1,
            timestamp: 0,
        },
    )
    .unwrap();
    d.code_load_with_debug(
        &CodeLoad {
            timestamp: 0,
            tid: 1,
            addr: 0,
            code: &[],
            name: "s",
        },
        &[DebugEntry {
            addr: 0,
            line: 1,
            discrim: 0,
            file: "a",
        }],
    )
    .unwrap();
    d.into_inner_for_test()
}

/// DEBUG_INFO padding must be zero; an entry count past the record is refused.
#[test]
fn the_reader_checks_debug_info() {
    let good = sample_with_debug();
    read_jitdump(&good).unwrap();
    // 16 + 16 + 16 + 2 = 50 -> 56: byte 55 of the record is padding.
    assert_eq!(&good[44..48], &56u32.to_ne_bytes());
    let mut b = good.clone();
    b[40 + 55] = 1;
    assert!(refused(&b).contains("padding"));
    let mut b = good.clone();
    b[40 + 24..40 + 32].copy_from_slice(&2u64.to_ne_bytes());
    refused(&b);
}

/// The perf form `FF 00` of a DEBUG_INFO file name (the file of the entry before) is read; in
/// the first entry it is refused. ep9 never writes it, so the bytes are made by hand.
#[test]
fn an_ff_00_file_name_is_read() {
    let mut b = JitDump::new(
        Vec::new(),
        &DumpHeader {
            elf_mach: EM_AARCH64,
            pid: 1,
            timestamp: 0,
        },
    )
    .unwrap()
    .into_inner_for_test();
    // DEBUG_INFO: prefix, code_addr, 2 entries: (0x10, 1, 0, "x.js\0"), (0x14, 2, 0, FF 00).
    // 16 + 16 + 21 + 18 = 71 -> 72.
    let rec = |first_name: &[u8]| {
        let mut r = Vec::new();
        r.extend((RecordId::DebugInfo as u32).to_ne_bytes());
        r.extend(0u32.to_ne_bytes());
        r.extend(0u64.to_ne_bytes());
        r.extend(0x10u64.to_ne_bytes());
        r.extend(2u64.to_ne_bytes());
        r.extend(0x10u64.to_ne_bytes());
        r.extend(1u32.to_ne_bytes());
        r.extend(0u32.to_ne_bytes());
        r.extend(first_name);
        r.extend(0x14u64.to_ne_bytes());
        r.extend(2u32.to_ne_bytes());
        r.extend(0u32.to_ne_bytes());
        r.extend([0xFF, 0]);
        r.resize(r.len().next_multiple_of(8), 0);
        let n = r.len() as u32;
        r[4..8].copy_from_slice(&n.to_ne_bytes());
        r
    };
    let head = b.clone();
    b.extend(rec(b"x.js\0"));
    let (_, recs) = read_jitdump(&b).unwrap();
    assert_eq!(
        recs,
        [ReadRecord::DebugInfo {
            timestamp: 0,
            addr: 0x10,
            entries: vec![(0x10, 1, 0, "x.js".into()), (0x14, 2, 0, "x.js".into())],
        }]
    );
    // FF 00 in the first entry: there is no file name before it.
    let mut b = head;
    b.extend(rec(&[0xFF, 0]));
    assert!(refused(&b).contains("FF 00"));
}

/// Many `FF 00` entries after one long file name share that name (route T1-PERF-FF00-MEM):
/// each repeat is a clone of the first entry's `Arc`, not a copy of the name, so the reader's
/// memory stays linear in the input (a copy per repeat grew with the square of the record
/// size). The bytes are made by hand, as in `an_ff_00_file_name_is_read`.
#[test]
fn ff_00_repeats_share_one_name() {
    const REPEATS: usize = 2000;
    let name = "n".repeat(4096);
    let mut r = Vec::new();
    r.extend((RecordId::DebugInfo as u32).to_ne_bytes());
    r.extend(0u32.to_ne_bytes()); // total_size, set below
    r.extend(0u64.to_ne_bytes());
    r.extend(0x10u64.to_ne_bytes());
    r.extend((1 + REPEATS as u64).to_ne_bytes());
    r.extend(0x10u64.to_ne_bytes());
    r.extend(1u32.to_ne_bytes());
    r.extend(0u32.to_ne_bytes());
    r.extend(name.as_bytes());
    r.push(0);
    for i in 0..REPEATS as u64 {
        r.extend((0x14 + 4 * i).to_ne_bytes());
        r.extend((2 + i as u32).to_ne_bytes());
        r.extend(0u32.to_ne_bytes());
        r.extend([0xFF, 0]);
    }
    r.resize(r.len().next_multiple_of(8), 0);
    let n = u32::try_from(r.len()).unwrap();
    r[4..8].copy_from_slice(&n.to_ne_bytes());
    let mut b = JitDump::new(
        Vec::new(),
        &DumpHeader {
            elf_mach: EM_AARCH64,
            pid: 1,
            timestamp: 0,
        },
    )
    .unwrap()
    .into_inner_for_test();
    b.extend(r);
    let (_, recs) = read_jitdump(&b).unwrap();
    let [ReadRecord::DebugInfo { entries, .. }] = &recs[..] else {
        panic!("not one DEBUG_INFO record: {} records", recs.len());
    };
    assert_eq!(entries.len(), 1 + REPEATS);
    let first = &entries[0].3;
    assert_eq!(
        (entries[0].0, entries[0].1, &**first),
        (0x10, 1, name.as_str())
    );
    for (i, e) in entries.iter().enumerate().skip(1) {
        assert!(
            Arc::ptr_eq(&e.3, first),
            "entry {i} has its own copy of the name"
        );
        assert_eq!(
            (e.0, e.1, e.2),
            (0x14 + 4 * (i as u64 - 1), 1 + i as u32, 0)
        );
    }
    // One allocation for the name: the first entry and each repeat hold it.
    assert_eq!(Arc::strong_count(first), 1 + REPEATS);
}

/// perf gives a DEBUG_INFO to the next CODE_LOAD whatever its address, so the pair is one
/// write: a writer that counts `write` calls sees 1 call for the 2 records, the DEBUG_INFO
/// `code_addr` is the code address, and the records read back in that order.
#[test]
fn the_debug_info_and_its_code_load_are_one_write() {
    struct Count(Vec<u8>, usize);
    impl Write for Count {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.1 += 1;
            self.0.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut d = JitDump::new(
        Count(Vec::new(), 0),
        &DumpHeader {
            elf_mach: EM_AARCH64,
            pid: 1,
            timestamp: 0,
        },
    )
    .unwrap();
    assert_eq!(d.out.1, 1, "the header");
    let entry = DebugEntry {
        addr: 0x9004,
        line: 4,
        discrim: 0,
        file: "b.js",
    };
    let c = CodeLoad {
        timestamp: 9,
        tid: 1,
        addr: 0x9000,
        code: &[0xAA; 8],
        name: "g",
    };
    assert_eq!(d.code_load_with_debug(&c, &[entry]).unwrap(), 0);
    assert_eq!(d.out.1, 2, "DEBUG_INFO and CODE_LOAD in one write");
    // With no entries, only the CODE_LOAD.
    assert_eq!(d.code_load_with_debug(&c, &[]).unwrap(), 1);
    assert_eq!(d.out.1, 3);
    let (_, recs) = read_jitdump(&d.out.0).unwrap();
    assert!(
        matches!(&recs[..], [
            ReadRecord::DebugInfo { addr: 0x9000, entries, .. },
            ReadRecord::CodeLoad { addr: 0x9000, index: 0, .. },
            ReadRecord::CodeLoad { addr: 0x9000, index: 1, .. },
        ] if entries == &[(0x9004, 4, 0, Arc::from("b.js"))]),
        "{recs:?}"
    );
}

/// A `Write` that takes `left` more bytes, then fails (as a full disk does), and takes a
/// write in parts of at most 7 bytes (so a record goes in several `write` calls).
struct FailAfter {
    got: Vec<u8>,
    left: usize,
}

impl Write for FailAfter {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Err(io::Error::other("no space"));
        }
        let n = b.len().min(self.left).min(7);
        self.got.extend_from_slice(&b[..n]);
        self.left -= n;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A write that fails in the middle of a record stops the writer: once space is back, every
/// later record call fails and writes nothing, so the file ends with the one short record
/// (the reader and perf stop there) and never has bytes of a later record inside it.
#[test]
fn a_failed_write_stops_the_writer() {
    let h = DumpHeader {
        elf_mach: EM_AARCH64,
        pid: 1,
        timestamp: 0,
    };
    let c = CodeLoad {
        timestamp: 1,
        tid: 1,
        addr: 0x10,
        code: &[1, 2, 3, 4],
        name: "s",
    };
    let mut d = JitDump::new(
        FailAfter {
            got: Vec::new(),
            left: 40 + 20,
        },
        &h,
    )
    .unwrap();
    assert!(
        d.code_load(&c).is_err(),
        "the disk is full in the CODE_LOAD"
    );
    assert_eq!(d.out.got.len(), 60, "a prefix of the record is in the file");
    d.out.left = usize::MAX; // space is back
    let e = d.code_load(&c).unwrap_err();
    assert!(e.to_string().contains("stopped"), "{e}");
    assert!(d.code_load_with_debug(&c, &[]).is_err());
    assert_eq!(d.next_index(), 0);
    assert_eq!(d.out.got.len(), 60, "nothing more was written");
    let got = d.out.got.clone();
    assert!(d.close(2).is_err());
    assert!(
        refused(&got).contains("past the end"),
        "the short record is the last"
    );
    // The negative control: with space, the same calls write a whole file.
    let mut d = JitDump::new(
        FailAfter {
            got: Vec::new(),
            left: usize::MAX,
        },
        &h,
    )
    .unwrap();
    d.code_load(&c).unwrap();
    read_jitdump(&d.close(2).unwrap().got).unwrap();

    // The perf map: a line cut by a full disk is not followed by another line.
    let mut m = PerfMap::new(FailAfter {
        got: Vec::new(),
        left: 5,
    });
    assert!(m.code(0x1000, 0x20, "one").is_err());
    m.out.left = usize::MAX;
    assert!(m.code(0x1020, 0x8, "two").is_err());
    assert_eq!(m.into_inner().got, b"1000 ");
}

impl JitDump<Vec<u8>> {
    fn into_inner_for_test(self) -> Vec<u8> {
        self.out
    }
}

/// A perf map line: lower-case hex start and length, no `0x`, the name to the end of the line.
#[test]
fn perf_map_lines() {
    assert_eq!(
        perf_map_line(0xFFFF_0000_ABCD, 0x1F0, "ep9 baseline f"),
        "ffff0000abcd 1f0 ep9 baseline f\n"
    );
    assert_eq!(perf_map_line(16, 1, "a\nb\rc\0d"), "10 1 a?b?c?d\n");
    // perf skips a name of 2 bytes or less: such a name gets the prefix "jit:". A name of 3
    // bytes or more is written as it is.
    assert_eq!(perf_map_line(0xab00, 0x40, "f"), "ab00 40 jit:f\n");
    assert_eq!(perf_map_line(0xab00, 0x40, "id"), "ab00 40 jit:id\n");
    assert_eq!(perf_map_line(0xab00, 0x40, ""), "ab00 40 jit:\n");
    assert_eq!(perf_map_line(0xab00, 0x40, "\n\n"), "ab00 40 jit:??\n");
    assert_eq!(perf_map_line(0xab00, 0x40, "abc"), "ab00 40 abc\n");
    assert_eq!(perf_map_line(0xab00, 0x40, "é"), "ab00 40 jit:é\n");
    assert_eq!(perf_map_line(0xab00, 0x40, "éa"), "ab00 40 éa\n");
    // The perf rule (symbol.c, dso__load_perf_map) on each line: after the size field and its
    // space, more than 2 bytes must stay before the end of the line.
    for name in ["", "f", "id", "abc", "\n\n", "é"] {
        let line = perf_map_line(0xab00, 0x40, name);
        let line = line.strip_suffix('\n').unwrap();
        let len = "ab00 40 ".len();
        assert!(len + 2 < line.len(), "perf would skip {line:?}");
    }
    let mut m = PerfMap::new(Vec::new());
    m.code(0x1000, 0x20, "one").unwrap();
    m.code(0x1020, 0x8, "two").unwrap();
    assert_eq!(m.into_inner(), b"1000 20 one\n1020 8 two\n");
    assert!(matches!(clean_name("plain"), Cow::Borrowed("plain")));
}

/// The file names that perf looks for.
#[test]
fn file_names() {
    let d = Path::new("/tmp");
    assert_eq!(perf_map_path(d, 42), Path::new("/tmp/perf-42.map"));
    assert_eq!(jitdump_path(d, 42), Path::new("/tmp/jit-42.dump"));
}

fn temp_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!(
        "ep9-perf-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The perf map file of this process.
#[test]
fn perf_map_file() {
    let dir = temp_dir("map");
    let mut m = PerfMap::create_in(&dir).unwrap();
    m.code(0xAB00, 0x40, "f").unwrap();
    drop(m);
    let path = perf_map_path(&dir, std::process::id());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "ab00 40 jit:f\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // A second create_in fails with AlreadyExists, and the first file is kept.
    let e = PerfMap::create_in(&dir).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "ab00 40 jit:f\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A file at the path (left by another process, or made by someone else) is refused with
/// `AlreadyExists`: it is not truncated or written, and its mode is not changed. On unix the
/// negative control is the same call in an empty dir.
#[cfg(unix)]
#[test]
fn an_existing_file_at_the_path_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("exists");
    let map = perf_map_path(&dir, std::process::id());
    let dump = jitdump_path(&dir, std::process::id());
    for p in [&map, &dump] {
        std::fs::write(p, b"keep").unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let e = PerfMap::create_in(&dir).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
    let e = JitDumpFile::create_in(&dir).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
    for p in [&map, &dump] {
        assert_eq!(std::fs::read(p).unwrap(), b"keep", "{p:?} is kept");
        let mode = std::fs::metadata(p).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o644);
    }
    // A second JitDumpFile in the process is refused; the first one still writes a whole file.
    let dir2 = temp_dir("exists2");
    let mut f = JitDumpFile::create_in(&dir2).unwrap();
    let e = JitDumpFile::create_in(&dir2).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
    f.code_load(0x10, &[1, 2], "kept").unwrap();
    let path = f.path().to_path_buf();
    f.close().unwrap();
    let (_, recs) = read_jitdump(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(recs.len(), 2);
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::remove_dir_all(&dir2).unwrap();
}

/// Plants a failure of the next `JitDumpFile::start` on this thread (the test hook
/// `START_FAILS`).
#[cfg(unix)]
fn fail_next_start(f: impl FnOnce(&Path) -> io::Error + 'static) {
    START_FAILS.set(Some(Box::new(f)));
}

/// Nothing, not even a link, is at `p`.
#[cfg(unix)]
fn nothing_at(p: &Path) -> bool {
    matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

/// The failure path of `JitDumpFile::create_in` (route T1-PERF-CLEANUP), through the test hook
/// that makes `start` fail after the new file is made. Each time the error keeps the kind of
/// the failure, and its text says what the cleanup did. (1) The new file is removed, and the
/// same call then works. (2) A file put at the path before the cleanup is kept. (3) A file
/// that is gone before the cleanup: nothing is removed. (4) A removal that fails (the
/// directory has no write access) leaves the file, and the next `create_in` gives
/// `AlreadyExists`.
#[cfg(unix)]
#[test]
fn a_failed_start_removes_only_the_file_it_made() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("startfail");
    let path = jitdump_path(&dir, std::process::id());

    // (1) The new file (empty, made by this call) is removed.
    fail_next_start(|p| {
        let m = std::fs::symlink_metadata(p).expect("the new file is at the path");
        assert!(m.is_file() && m.len() == 0, "{m:?}");
        io::Error::new(io::ErrorKind::PermissionDenied, "planted map failure")
    });
    let e = JitDumpFile::create_in(&dir).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
    let text = e.to_string();
    assert!(
        text.starts_with("planted map failure; cleanup of "),
        "{text}"
    );
    assert!(text.ends_with(": the new file is removed"), "{text}");
    assert!(nothing_at(&path), "the new file is gone");
    // The negative control: with no planted failure the same call makes a whole file.
    let f = JitDumpFile::create_in(&dir).unwrap();
    f.close().unwrap();
    read_jitdump(&std::fs::read(&path).unwrap()).unwrap();
    std::fs::remove_file(&path).unwrap();

    // (2) Another file is put at the path before the cleanup: it is kept.
    fail_next_start(|p| {
        std::fs::remove_file(p).unwrap();
        std::fs::write(p, b"another").unwrap();
        io::Error::other("planted header failure")
    });
    let e = JitDumpFile::create_in(&dir).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::Other);
    assert!(
        e.to_string()
            .ends_with(": not removed: another file is at the path now"),
        "{e}"
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"another",
        "the other file is kept"
    );
    std::fs::remove_file(&path).unwrap();

    // (3) The new file is gone before the cleanup.
    fail_next_start(|p| {
        std::fs::remove_file(p).unwrap();
        io::Error::other("planted")
    });
    let e = JitDumpFile::create_in(&dir).unwrap_err();
    assert!(
        e.to_string().ends_with(": the new file is gone already"),
        "{e}"
    );
    assert!(nothing_at(&path));

    // (4) The removal fails: the directory has no write access when the cleanup runs.
    fail_next_start(|p| {
        let d = p.parent().unwrap();
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o500)).unwrap();
        io::Error::other("planted")
    });
    let e = JitDumpFile::create_in(&dir).unwrap_err();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    if e.to_string().ends_with(": the new file is removed") {
        // root, or a file system with no mode checks: the mode did not stop the removal.
        eprintln!("the directory mode did not stop the removal: case (4) not checked here");
        assert!(nothing_at(&path));
    } else {
        assert!(
            e.to_string()
                .contains(": the new file is left: its removal failed ("),
            "{e}"
        );
        assert!(std::fs::symlink_metadata(&path).unwrap().is_file(), "left");
        let again = JitDumpFile::create_in(&dir).unwrap_err();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
        std::fs::remove_file(&path).unwrap();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A symbolic link at the path is refused (O_NOFOLLOW): the file is not written through it.
#[cfg(unix)]
#[test]
fn a_link_at_the_path_is_refused() {
    let dir = temp_dir("link");
    let target = dir.join("target");
    std::fs::write(&target, b"keep").unwrap();
    std::os::unix::fs::symlink(&target, perf_map_path(&dir, std::process::id())).unwrap();
    std::os::unix::fs::symlink(&target, jitdump_path(&dir, std::process::id())).unwrap();
    assert!(PerfMap::create_in(&dir).is_err());
    assert!(JitDumpFile::create_in(&dir).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"keep");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The jitdump file of this process parses (H38 S2 "the jitdump file parses"): the header
/// has this host's ELF machine and pid, the records this thread's id and growing time
/// stamps, and the code bytes are the given bytes.
#[cfg(unix)]
#[test]
fn the_jitdump_file_parses() {
    let dir = temp_dir("dump");
    let mut f = JitDumpFile::create_in(&dir).unwrap();
    let path = f.path().to_path_buf();
    assert_eq!(path, jitdump_path(&dir, std::process::id()));
    #[cfg(target_os = "linux")]
    assert!(
        maps_line(&path).is_some_and(|l| l.contains(" r-xp ")),
        "the marker map of the dump file is in /proc/self/maps as r-xp"
    );
    let code: Vec<u8> = (0u8..32).collect();
    assert_eq!(f.code_load(0x4000, &code, "f0").unwrap(), 0);
    let entry = DebugEntry {
        addr: 0x5000,
        line: 7,
        discrim: 1,
        file: "t.js",
    };
    assert_eq!(
        f.code_load_with_debug(0x5000, &code[..8], "f1", &[entry])
            .unwrap(),
        1
    );
    f.close().unwrap();
    #[cfg(target_os = "linux")]
    assert!(maps_line(&path).is_none(), "close unmaps the marker");

    let bytes = std::fs::read(&path).unwrap();
    let (h, recs) = read_jitdump(&bytes).unwrap();
    assert_eq!(h.elf_mach, host_elf_mach().unwrap());
    assert_eq!(h.pid, std::process::id());
    assert_eq!(h.flags, 0);
    assert_eq!(recs.len(), 4);
    let tid = thread_id();
    let mut last = h.timestamp;
    for r in &recs {
        let ts = match r {
            ReadRecord::CodeLoad {
                timestamp,
                pid,
                tid: t,
                ..
            } => {
                assert_eq!((*pid, *t), (std::process::id(), tid));
                *timestamp
            }
            ReadRecord::DebugInfo { timestamp, .. } | ReadRecord::CodeClose { timestamp } => {
                *timestamp
            }
            ReadRecord::Other { .. } => panic!("no other record"),
        };
        assert!(ts >= last, "time stamps do not go back");
        last = ts;
    }
    match &recs[0] {
        ReadRecord::CodeLoad {
            addr,
            name,
            code: c,
            ..
        } => {
            assert_eq!(
                (*addr, name.as_str(), c.as_slice()),
                (0x4000, "f0", &code[..])
            );
        }
        r => panic!("{r:?}"),
    }
    assert!(matches!(recs[3], ReadRecord::CodeClose { .. }));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The /proc/self/maps line of `path`, if mapped.
#[cfg(target_os = "linux")]
fn maps_line(path: &Path) -> Option<String> {
    let p = std::fs::canonicalize(path).ok()?;
    let p = p.to_str()?;
    std::fs::read_to_string("/proc/self/maps")
        .ok()?
        .lines()
        .find(|l| l.ends_with(p))
        .map(str::to_owned)
}

/// The cleanup of a failed `JitDumpFile::create_in` (route T1-PERF-CLEANUP) does not follow a
/// link at the path: the hook moves the new file away and puts a symbolic link to it at the
/// path. The link has its own device and inode, so the cleanup finds another file there and
/// keeps it, and the moved new file stays too. A check that followed the link would find the
/// new file, remove the link and say that the new file is removed.
#[cfg(unix)]
#[test]
fn a_failed_start_keeps_a_link_put_at_the_path() {
    let dir = temp_dir("startfail-link");
    let path = jitdump_path(&dir, std::process::id());
    let moved = path.with_extension("moved");
    let to = moved.clone();
    fail_next_start(move |p| {
        std::fs::rename(p, &to).unwrap();
        std::os::unix::fs::symlink(&to, p).unwrap();
        io::Error::other("planted header failure")
    });
    let e = JitDumpFile::create_in(&dir).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::Other);
    assert!(
        e.to_string()
            .ends_with(": not removed: another file is at the path now"),
        "{e}"
    );
    let m = std::fs::symlink_metadata(&path).unwrap();
    assert!(m.file_type().is_symlink(), "the link is kept: {m:?}");
    assert_eq!(std::fs::read_link(&path).unwrap(), moved);
    let m = std::fs::symlink_metadata(&moved).unwrap();
    assert!(
        m.is_file() && m.len() == 0,
        "the moved new file is kept: {m:?}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `FF 00` is the file name of the entry just before it (perf jitdump.h), not the first name of
/// the record: in [a.js, FF 00, b.js, FF 00] the second repeat takes b.js and shares its `Arc`
/// (route T1-PERF-FF00-MEM). The other `FF 00` tests have one named entry, so there the first
/// and the last name before a repeat are the same. The bytes are made by hand, as in
/// `ff_00_repeats_share_one_name`.
#[test]
fn ff_00_takes_the_name_of_the_entry_before() {
    let names: [&[u8]; 4] = [b"a.js\0", &[0xFF, 0], b"b.js\0", &[0xFF, 0]];
    let mut r = Vec::new();
    r.extend((RecordId::DebugInfo as u32).to_ne_bytes());
    r.extend(0u32.to_ne_bytes()); // total_size, set below
    r.extend(0u64.to_ne_bytes());
    r.extend(0x10u64.to_ne_bytes());
    r.extend((names.len() as u64).to_ne_bytes());
    for (i, name) in names.iter().enumerate() {
        r.extend((0x10 + 4 * i as u64).to_ne_bytes());
        r.extend((1 + i as u32).to_ne_bytes());
        r.extend(0u32.to_ne_bytes());
        r.extend(*name);
    }
    r.resize(r.len().next_multiple_of(8), 0);
    let n = u32::try_from(r.len()).unwrap();
    r[4..8].copy_from_slice(&n.to_ne_bytes());
    let mut b = JitDump::new(
        Vec::new(),
        &DumpHeader {
            elf_mach: EM_AARCH64,
            pid: 1,
            timestamp: 0,
        },
    )
    .unwrap()
    .into_inner_for_test();
    b.extend(r);
    let (_, recs) = read_jitdump(&b).unwrap();
    let [ReadRecord::DebugInfo { entries, .. }] = &recs[..] else {
        panic!("not one DEBUG_INFO record: {} records", recs.len());
    };
    let got: Vec<(u64, u32, &str)> = entries.iter().map(|e| (e.0, e.1, &*e.3)).collect();
    assert_eq!(
        got,
        [
            (0x10, 1, "a.js"),
            (0x14, 2, "a.js"),
            (0x18, 3, "b.js"),
            (0x1c, 4, "b.js")
        ]
    );
    assert!(Arc::ptr_eq(&entries[1].3, &entries[0].3));
    assert!(
        Arc::ptr_eq(&entries[3].3, &entries[2].3),
        "the second FF 00 shares the name just before it"
    );
    assert!(!Arc::ptr_eq(&entries[3].3, &entries[0].3));
}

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
    d.debug_info(
        5,
        0x7000,
        &[DebugEntry {
            addr: 0x7004,
            line: 3,
            discrim: 9,
            file: "a.js",
        }],
    )
    .unwrap();
    let code = [0xC0, 0x03, 0x5F, 0xD6]; // ret
    let index = d
        .code_load(&CodeLoad {
            timestamp: 6,
            tid: 0x55,
            addr: 0x7000,
            code: &code,
            name: "f",
        })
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
    // discrim, name + NUL; zero pad to 8. 16 + 16 + 8 + 4 + 4 + 5 = 53 -> 56.
    want.extend(le32(2));
    want.extend(le32(56));
    want.extend(le64(5));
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
    d.debug_info(
        3,
        0x2000,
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
    let i1 = d
        .code_load(&CodeLoad {
            timestamp: 4,
            tid: 8,
            addr: 0x2000,
            code: &b,
            name: "two\nlines\0",
        })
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
                timestamp: 3,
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

/// DEBUG_INFO padding must be zero; an entry count past the record is refused.
#[test]
fn the_reader_checks_debug_info() {
    let mut d = JitDump::new(
        Vec::new(),
        &DumpHeader {
            elf_mach: EM_AARCH64,
            pid: 1,
            timestamp: 0,
        },
    )
    .unwrap();
    d.debug_info(
        0,
        0,
        &[DebugEntry {
            addr: 0,
            line: 1,
            discrim: 0,
            file: "a",
        }],
    )
    .unwrap();
    let good = d.into_inner_for_test();
    read_jitdump(&good).unwrap();
    // 16 + 16 + 16 + 2 = 50 -> 56: the last byte is padding.
    assert_eq!(good.len(), 40 + 56);
    let mut b = good.clone();
    *b.last_mut().unwrap() = 1;
    assert!(refused(&b).contains("padding"));
    let mut b = good.clone();
    b[40 + 24..40 + 32].copy_from_slice(&2u64.to_ne_bytes());
    refused(&b);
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
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "ab00 40 f\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // create_in truncates.
    drop(PerfMap::create_in(&dir).unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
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
    f.debug_info(
        0x5000,
        &[DebugEntry {
            addr: 0x5000,
            line: 7,
            discrim: 1,
            file: "t.js",
        }],
    )
    .unwrap();
    assert_eq!(f.code_load(0x5000, &code[..8], "f1").unwrap(), 1);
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

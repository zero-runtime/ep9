//! I2 (H38 D6, R4): the code space, the D6 publish order, and the child test that a write
//! into published code faults.
#![cfg(any(
    all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
    all(windows, target_arch = "x86_64")
))]

mod common;

use std::io;
use std::ops::Range;

use common::{NullSink, Stub, call, chunk, const_stub, install};
use ep9_baseline::{CodeSpace, KIND_BASELINE, OBJECT_ALIGN, PublishSink};

/// One publish step, as a sink sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Registry(Range<usize>, u8),
    Profiler(Range<usize>, String),
    Slot(usize),
}

/// Records the steps. At the registry step it calls the code: the window is closed and the
/// code runs before any part of the VM can see it.
#[derive(Default)]
struct Recorder {
    steps: Vec<Step>,
    ran: Option<u64>,
}

impl PublishSink for Recorder {
    fn registry(&mut self, code: Range<usize>, kind: u8) -> io::Result<()> {
        // SAFETY: `code.start` is the entry of the constant stub, closed and registered.
        self.ran = Some(unsafe { call(code.start, std::ptr::null(), 0) });
        self.steps.push(Step::Registry(code, kind));
        Ok(())
    }
    fn profiler(&mut self, code: Range<usize>, name: &str) -> io::Result<()> {
        self.steps.push(Step::Profiler(code, name.to_owned()));
        Ok(())
    }
    fn slot(&mut self, entry: usize) {
        self.steps.push(Step::Slot(entry));
    }
}

/// The D6 order: write and close, unwind, then registry, profiler and the slot last.
#[test]
fn publish_follows_the_d6_order() {
    let mut c = chunk();
    let mut space = CodeSpace::new(&mut c).expect("a code space");
    let stub = const_stub(7);
    let len = stub.desc.text.len();
    let r = space.reserve(len, stub.unwind.clone()).expect("reserve");
    let addr = r.addr();
    let closed = r.write(&stub.desc.text).expect("write and close");
    assert_eq!(closed.addr(), addr);
    // `publish` exists only on the result of `register_unwind`: the unwind step comes first.
    let unwound = closed.register_unwind().expect("unwind");
    assert_eq!(unwound.range(), addr..addr + len);
    let mut rec = Recorder::default();
    let p = unwound.publish(&mut rec, "const7").expect("publish");
    assert_eq!(rec.ran, Some(7), "the code runs at the registry step");
    assert_eq!(
        rec.steps,
        [
            Step::Registry(addr..addr + len, KIND_BASELINE),
            Step::Profiler(addr..addr + len, "const7".to_owned()),
            Step::Slot(addr),
        ]
    );
    assert_eq!(p.entry(), addr);
    assert_eq!(p.range(), addr..addr + len);
    assert_eq!(space.registrations(), 1, "the space owns the registration");
    // SAFETY: `p` is the published constant stub; the space lives.
    assert_eq!(unsafe { call(p.entry(), std::ptr::null(), 0) }, 7);
}

/// A sink whose registry step fails: the publish stops before the slot write.
#[test]
fn a_failed_registry_step_writes_no_slot() {
    struct Refuse(Vec<&'static str>);
    impl PublishSink for Refuse {
        fn registry(&mut self, _code: Range<usize>, _kind: u8) -> io::Result<()> {
            self.0.push("registry");
            Err(io::Error::other("overlap"))
        }
        fn profiler(&mut self, _code: Range<usize>, _name: &str) -> io::Result<()> {
            self.0.push("profiler");
            Ok(())
        }
        fn slot(&mut self, _entry: usize) {
            self.0.push("slot");
        }
    }
    let mut c = chunk();
    let mut space = CodeSpace::new(&mut c).expect("a code space");
    let stub = const_stub(1);
    let r = space
        .reserve(stub.desc.text.len(), stub.unwind.clone())
        .expect("reserve");
    let mut sink = Refuse(Vec::new());
    let e = r
        .write(&stub.desc.text)
        .unwrap()
        .register_unwind()
        .unwrap()
        .publish(&mut sink, "x")
        .expect_err("the registry refuses");
    assert_eq!(e.kind(), io::ErrorKind::Other);
    assert_eq!(sink.0, ["registry"]);
}

/// Objects start at multiples of 16 (H38-Q7), one after another; a full space and an empty
/// or wrong-length text are refused.
#[test]
fn reserve_aligns_and_refuses() {
    let mut c = chunk();
    let mut space = CodeSpace::new(&mut c).expect("a code space");
    assert_eq!(space.capacity(), ep9_platform::page_size());
    let stub = const_stub(3);
    let len = stub.desc.text.len();
    let mut addrs = Vec::new();
    for _ in 0..3 {
        let (p, _) = install(&mut space, &stub, 0, &mut NullSink, "c");
        addrs.push(p.entry());
    }
    for (i, a) in addrs.iter().enumerate() {
        assert_eq!(a % OBJECT_ALIGN, 0, "object {i} is 16-byte aligned");
        // SAFETY: each address is a published constant stub; the space lives.
        assert_eq!(unsafe { call(*a, std::ptr::null(), 0) }, 3);
    }
    assert!(
        addrs
            .windows(2)
            .all(|w| w[1] - w[0] == len.next_multiple_of(OBJECT_ALIGN))
    );
    assert_eq!(space.registrations(), 3);

    let e = space
        .reserve(0, stub.unwind.clone())
        .expect_err("an empty text");
    assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
    let e = space
        .reserve(space.capacity(), stub.unwind.clone())
        .expect_err("more than the free room");
    assert_eq!(e.kind(), io::ErrorKind::OutOfMemory);
    let e = space
        .reserve(len, stub.unwind.clone())
        .unwrap()
        .write(&[0; 3])
        .expect_err("a text of another length");
    assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
    // Fill the space: the last reserve that fits, then a refusal (H38-Q4: kept, not freed).
    let Stub { unwind, .. } = stub;
    let free = space.capacity() - space.used().next_multiple_of(OBJECT_ALIGN);
    #[cfg(windows)]
    let free = free - 4;
    space.reserve(free, unwind.clone()).expect("the last room");
    let e = space.reserve(1, unwind).expect_err("full");
    assert_eq!(e.kind(), io::ErrorKind::OutOfMemory);
}

const CHILD_ENV: &str = "EP9_BASELINE_R4_CHILD";

/// The child of [`a_write_into_published_code_faults`]: publishes a stub, runs it, then
/// writes 1 byte into it. Does nothing unless the parent started it. It prints the W^X state
/// of the host first, so a CI log shows it (a macOS VM can lack per-thread MAP_JIT W^X).
#[test]
fn r4_child_writes_published_code() {
    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    #[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
    {
        // SAFETY: the call takes no arguments and only reads a capability of the host.
        let wx = unsafe { libc::pthread_jit_write_protect_supported_np() };
        eprintln!("child: jit write protect supported = {wx}");
    }
    let mut c = chunk();
    let range = ep9_platform::CodeRange::process().expect("the process code range");
    eprintln!(
        "child: code range map_jit = {}, modes = {:?}",
        range.is_map_jit(),
        ep9_platform::jit::WxMode::available()
    );
    let mut space = CodeSpace::new(&mut c).expect("a code space");
    let (p, _) = install(&mut space, &const_stub(9), 0, &mut NullSink, "c");
    // SAFETY: `p` is the published constant stub; the space lives.
    let v = unsafe { call(p.entry(), std::ptr::null(), 0) };
    eprintln!("child: the stub returned {v}");
    eprintln!("child: before the write");
    // SAFETY: not safe on purpose. Published code is executable and not writable, so the
    // write faults and the child dies. This is what the parent test checks (R4).
    unsafe { (p.entry() as *mut u8).write_volatile(0xcc) };
    eprintln!("child: wrote into published code");
}

/// R4: published text is never written. A write into published code faults in a child
/// process: SIGSEGV or SIGBUS on unix, an access violation on Windows, never exit 0.
#[test]
fn a_write_into_published_code_faults() {
    let exe = std::env::current_exe().unwrap();
    let out = std::process::Command::new(exe)
        .args([
            "r4_child_writes_published_code",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_ENV, "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    println!("child status: {:?}\n{stderr}", out.status);
    // macOS arm64: the code range is MAP_JIT exactly when the host has per-thread MAP_JIT
    // W^X; without it, MAP_JIT pages would be RWX for every thread.
    #[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
    {
        let wx = stderr.contains("child: jit write protect supported = 1");
        let no_wx = stderr.contains("child: jit write protect supported = 0");
        assert!(wx != no_wx, "the child printed no W^X state: {stderr}");
        let want = format!("child: code range map_jit = {wx},");
        assert!(stderr.contains(&want), "want {want:?}: {stderr}");
    }
    assert!(
        stderr.contains("child: the stub returned 9"),
        "the child did not run the published stub: {stderr}"
    );
    assert!(
        stderr.contains("child: before the write"),
        "the child did not reach the write: {stderr}"
    );
    assert!(
        !stderr.contains("wrote into published code"),
        "the write did not fault: {stderr}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        let sig = out.status.signal();
        assert!(
            sig == Some(libc::SIGSEGV) || sig == Some(libc::SIGBUS),
            "the child must die from SIGSEGV or SIGBUS, got {:?}",
            out.status
        );
    }
    #[cfg(windows)]
    assert_eq!(
        out.status.code(),
        Some(0xC000_0005_u32 as i32),
        "expected an access violation"
    );
}

/// I2b at the D6 profiler step (H38 S2 "the jitdump file parses"): a sink writes the perf map
/// line and the jitdump CODE_LOAD of the published text with the `ep9_platform::perf`
/// writers. The record holds the bytes read back from the code memory, so they equal the
/// stub text; the perf map names the same range.
#[cfg(unix)]
#[test]
fn the_profiler_step_writes_the_perf_map_and_the_jitdump() {
    use ep9_platform::perf::{
        JitDumpFile, PerfMap, ReadRecord, host_elf_mach, perf_map_path, read_jitdump,
    };
    use std::fs::File;

    struct Profiler {
        map: PerfMap<File>,
        dump: JitDumpFile,
    }
    impl PublishSink for Profiler {
        fn registry(&mut self, _code: Range<usize>, _kind: u8) -> io::Result<()> {
            Ok(())
        }
        fn profiler(&mut self, code: Range<usize>, name: &str) -> io::Result<()> {
            // SAFETY: `code` is the text of an object that is written and closed (RX, never
            // written again), and the space that maps it lives during the publish.
            let bytes = unsafe { std::slice::from_raw_parts(code.start as *const u8, code.len()) };
            self.map.code(code.start, code.len(), name)?;
            self.dump.code_load(code.start, bytes, name).map(drop)
        }
        fn slot(&mut self, _entry: usize) {}
    }

    let dir = std::env::temp_dir().join(format!("ep9-baseline-perf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut sink = Profiler {
        map: PerfMap::create_in(&dir).unwrap(),
        dump: JitDumpFile::create_in(&dir).unwrap(),
    };
    let dump_path = sink.dump.path().to_path_buf();
    let mut c = chunk();
    let mut space = CodeSpace::new(&mut c).expect("a code space");
    let stub = const_stub(5);
    let text = stub.desc.text.clone();
    let p = space
        .reserve(text.len(), stub.unwind.clone())
        .unwrap()
        .write(&text)
        .unwrap()
        .register_unwind()
        .unwrap()
        .publish(&mut sink, "ep9 t1 const5")
        .unwrap();
    let Profiler { map, dump } = sink;
    drop(map);
    dump.close().unwrap();

    let line = std::fs::read_to_string(perf_map_path(&dir, std::process::id())).unwrap();
    assert_eq!(
        line,
        format!("{:x} {:x} ep9 t1 const5\n", p.entry(), text.len())
    );
    let (h, recs) = read_jitdump(&std::fs::read(&dump_path).unwrap()).unwrap();
    assert_eq!(Some(h.elf_mach), host_elf_mach());
    assert_eq!(recs.len(), 2, "one CODE_LOAD and CODE_CLOSE: {recs:?}");
    match &recs[0] {
        ReadRecord::CodeLoad {
            vma,
            addr,
            index,
            name,
            code,
            ..
        } => {
            assert_eq!(
                (*vma, *addr, *index),
                (p.entry() as u64, p.entry() as u64, 0)
            );
            assert_eq!(name, "ep9 t1 const5");
            assert_eq!(code, &text, "the record holds the published bytes");
        }
        r => panic!("not a CODE_LOAD: {r:?}"),
    }
    assert!(matches!(recs[1], ReadRecord::CodeClose { .. }));
    // SAFETY: `p` is the published constant stub; the space lives.
    assert_eq!(unsafe { call(p.entry(), std::ptr::null(), 0) }, 5);
    drop(space);
    std::fs::remove_dir_all(&dir).unwrap();
}

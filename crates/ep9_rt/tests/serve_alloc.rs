//! The Rust allocations of a request of `Ep9.serve` in the steady state (R40 W4-4, fast path F2).
//!
//! Done line (e): 0 Rust allocations per request in ep9_rt, ep9_http, ep9_vm and ep9_heap in the
//! steady state, asserted on Linux; the one tokio site (64 bytes, 3 to 4 in 1,000 requests in
//! release) is accepted and its count is printed (DL SERVE-CUT-1).
//!
//! The tokio site is `runtime/scheduler/defer.rs:25`. `loop_/reactor.rs` `io_wait` calls
//! `yield_now` when the last pass ended at its first poll (`turn_first`); tokio makes a new defer
//! list for each `block_on`, so each such wait allocates 64 bytes. How often that happens depends
//! on the timing. All reads, in 1,000 requests on 1 connection: 0 to 11 times in a release build
//! on Linux arm64 (3 to 4 in the last 4); 189 to 500 times in a debug build there; 0 to 17 times
//! in a debug build on a Mac.
//!
//! What is asserted: every other site gives 0 (`sorts_the_allocations_by_site`), and all together
//! stay below 1 for each request (`the_allocations_of_a_request`). Both print the count.
//!
//! ```text
//!  a counting global allocator (this test binary only) counts the calls of one flagged thread
//!  runtime thread (flagged)   Runtime::new + run_main on tests/hono/serve/hr1.mjs (hono, HR1)
//!  client thread              1 keep-alive connection: 2,000 requests, the count c0,
//!                             1,000 requests, the count c1, then GET /stop
//!  print c1 - c0
//! ```
//!
//! The JS objects of a request are in the ep9 heap, which is not the Rust allocator. A collection
//! can use the Rust allocator for its own lists: that is the engine's work, not a request
//! object, so one run has a heap budget with no collection in it, and one has the default heap.
//!
//! `sorts_the_allocations_by_site` takes a backtrace of each allocation in a window of 200 requests
//! with no collection: it counts those of the tokio site and prints all others. It needs the file
//! names in the backtrace of a release build, which were seen on Linux only, so the other targets
//! ignore it.
//! This file is the one place of `ep9_rt` with `unsafe` (a `GlobalAlloc` has no other form);
//! rt-guards.mjs FORBID allows only the lines of these 4 methods.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use ep9_rt::{Entry, Runtime, RuntimeOptions, Stdio};

const WARM_UP: u32 = 2_000;
const WINDOW: u32 = 1_000;
/// The window of the test that takes a backtrace of each allocation.
const SORT_WINDOW: u32 = 200;
/// The time limit of a run; each socket read and write has [`SOCKET`].
const LIMIT: Duration = Duration::from_secs(120);
const SOCKET: Duration = Duration::from_secs(10);

struct CountingAlloc;

thread_local! {
    /// The allocations of this thread count.
    static COUNTED: Cell<bool> = const { Cell::new(false) };
}

/// The allocations of the counted threads.
static CALLS: AtomicU64 = AtomicU64::new(0);
/// Each counted allocation takes a backtrace.
static TRACE: AtomicBool = AtomicBool::new(false);
/// The traced allocations of the tokio site, and all others.
static TOKIO_DEFER: AtomicU64 = AtomicU64::new(0);
static OTHER: AtomicU64 = AtomicU64::new(0);
/// The counters are for one run at a time.
static ONE_RUN: Mutex<()> = Mutex::new(());

fn count(size: usize, align: usize) {
    // `try_with`: no count while the thread-local is being destroyed.
    if COUNTED.try_with(Cell::get) != Ok(true) {
        return;
    }
    CALLS.fetch_add(1, Ordering::Relaxed);
    if TRACE.load(Ordering::Relaxed) {
        // The capture and the print allocate: they do not count.
        COUNTED.set(false);
        let at = std::backtrace::Backtrace::force_capture().to_string();
        // The file names: a release build inlines these functions and prints other names.
        if at.contains("defer.rs") && at.contains("reactor.rs") {
            TOKIO_DEFER.fetch_add(1, Ordering::Relaxed);
        } else {
            OTHER.fetch_add(1, Ordering::Relaxed);
            eprintln!("allocation: size {size} align {align}\n{at}");
        }
        COUNTED.set(true);
    }
}

// SAFETY: every method forwards to `System` with the same arguments, so `System`'s contract
// holds; the count is an atomic and a thread-local `Cell` with no destructor.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size(), layout.align());
        // SAFETY: the caller keeps `GlobalAlloc::alloc`'s contract (non-zero size).
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size(), layout.align());
        // SAFETY: as `alloc`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from this allocator, so from `System`, with `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(new_size, layout.align());
        // SAFETY: as `dealloc`, and the caller keeps `realloc`'s size contract.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static COUNTING_ALLOC: CountingAlloc = CountingAlloc;

fn calls() -> u64 {
    CALLS.load(Ordering::Relaxed)
}

/// One GET on the open connection `s`; the body.
fn get<'b>(s: &mut TcpStream, path: &str, buf: &'b mut [u8]) -> &'b str {
    let head = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:3000\r\n\r\n");
    s.write_all(head.as_bytes()).expect("a write");
    let mut n = 0;
    loop {
        let got = s.read(&mut buf[n..]).expect("a read in 10 s");
        assert!(got > 0, "the server closed");
        n += got;
        let text = std::str::from_utf8(&buf[..n]).expect("ASCII");
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let len = head
                .split_once("Content-Length: ")
                .and_then(|(_, r)| r.split("\r\n").next())
                .and_then(|r| r.parse::<usize>().ok())
                .expect("a length");
            if body.len() >= len {
                assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
                let at = n - len;
                return std::str::from_utf8(&buf[at..n]).expect("ASCII");
            }
        }
    }
}

/// Options with a heap budget so large that a run has no collection.
fn no_collection() -> RuntimeOptions {
    let mut opts = RuntimeOptions::default();
    opts.heap.initial_budget = 1 << 30;
    opts
}

/// The count in `requests` requests on a runtime with `opts`; with `trace`, each allocation is
/// sorted.
fn window(mut opts: RuntimeOptions, requests: u32, trace: bool) -> u64 {
    let out: Arc<Mutex<Vec<u8>>> = Arc::default();
    opts.stdio = Stdio::Capture(Arc::clone(&out));
    opts.entry =
        Entry::File(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/hono/serve/hr1.mjs"));
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut rt = Runtime::new(opts).expect("a runtime");
            let term = rt.isolate().terminate_handle();
            let waker = rt.waker();
            let (end, life) = mpsc::channel::<()>();
            std::thread::spawn(move || {
                if life.recv_timeout(LIMIT) == Err(mpsc::RecvTimeoutError::Timeout) {
                    eprintln!("time guard 120 s: terminate the runtime");
                    term.terminate();
                    waker.wake();
                }
            });
            COUNTED.set(true);
            let status = rt.run_main();
            COUNTED.set(false);
            drop(end);
            let _ = tx.send(status);
        })
        .expect("a thread");

    let t0 = Instant::now();
    let port = loop {
        let text = String::from_utf8_lossy(&out.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        if let Some(p) = text
            .strip_prefix("listening ")
            .and_then(|t| t.strip_suffix('\n'))
        {
            break p.parse::<u16>().expect("a port");
        }
        assert!(t0.elapsed() < LIMIT, "no listening line: {text}");
        std::thread::sleep(Duration::from_millis(2));
    };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut s = TcpStream::connect_timeout(&addr, SOCKET).expect("connect");
    s.set_read_timeout(Some(SOCKET)).expect("a read timeout");
    s.set_write_timeout(Some(SOCKET)).expect("a write timeout");
    s.set_nodelay(true).expect("nodelay");
    let mut buf = [0; 1024];
    for _ in 0..WARM_UP {
        assert_eq!(get(&mut s, "/", &mut buf), "Hi");
    }
    TRACE.store(trace, Ordering::Relaxed);
    let c0 = calls();
    for _ in 0..requests {
        assert_eq!(get(&mut s, "/", &mut buf), "Hi");
    }
    let c1 = calls();
    TRACE.store(false, Ordering::Relaxed);
    assert_eq!(get(&mut s, "/stop", &mut buf), "stopping");
    drop(s);
    let status = rx.recv_timeout(LIMIT).expect("the run ends");
    assert_eq!(status, 0);
    c1 - c0
}

/// The counter works, each answer is right, and there is less than 1 allocation for each request
/// with no collection in the run. The counts are printed (the file doc says why they are not 0).
#[test]
fn the_allocations_of_a_request() {
    let _one = ONE_RUN.lock().unwrap_or_else(PoisonError::into_inner);
    // A1c: the counter works, and only on a flagged thread.
    let before = calls();
    drop(std::hint::black_box(Box::new([1u8; 64])));
    assert_eq!(calls(), before, "this thread does not count");
    COUNTED.set(true);
    drop(std::hint::black_box(Box::new([1u8; 64])));
    COUNTED.set(false);
    assert_eq!(calls(), before + 1, "the counter works");

    // A1b: the default heap (its collections use the Rust allocator).
    let n = window(RuntimeOptions::default(), WINDOW, false);
    println!("default heap: {n} allocations in {WINDOW} requests");

    // A1: no collection in the run. The tokio site gave at most 500.
    let n = window(no_collection(), WINDOW, false);
    println!("no collection: {n} allocations in {WINDOW} requests");
    assert!(
        n < u64::from(WINDOW),
        "{n} allocations in {WINDOW} requests"
    );
}

/// No allocation of a request has a site other than the one in tokio.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "a backtrace with no file names cannot be sorted"
)]
fn sorts_the_allocations_by_site() {
    let _one = ONE_RUN.lock().unwrap_or_else(PoisonError::into_inner);
    // The sort works: this counted allocation is not the one of tokio (it prints its backtrace).
    TRACE.store(true, Ordering::Relaxed);
    COUNTED.set(true);
    drop(std::hint::black_box(Box::new([1u8; 64])));
    COUNTED.set(false);
    TRACE.store(false, Ordering::Relaxed);
    assert_eq!(OTHER.swap(0, Ordering::Relaxed), 1, "the sort works");

    // `n` is not compared with the sorted ones: the server thread can allocate between the switch
    // of `TRACE` and the read of the count in `window`, so the 2 can differ by 1 at each end.
    let n = window(no_collection(), SORT_WINDOW, true);
    let tokio = TOKIO_DEFER.load(Ordering::Relaxed);
    let other = OTHER.load(Ordering::Relaxed);
    println!("{n} allocations in {SORT_WINDOW} requests: tokio defer {tokio}, other {other}");
    assert_eq!(other, 0, "a new site allocates (its backtrace is above)");
}

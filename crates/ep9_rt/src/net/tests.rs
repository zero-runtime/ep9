//! W4-2 tests N1-N12: the sockets on the real reactor (the loop, the tokio runtime, loopback
//! sockets), no VM. Each test has a time guard: 30 s after the start it wakes the loop and the
//! test host ends the run (`Stop::Terminated`; each test asserts another stop); 30 s after that
//! it aborts the test binary. Each client sets 10 s read and write timeouts and reports on a
//! channel that the test reads with a 30 s limit.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream as StdStream};
use std::pin::Pin;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::*;
use crate::loop_::{Loop, MonotonicClock, ParkReactor, Reactor, RunMode, Stop, Turn, TurnHost};

const GUARD: Duration = Duration::from_secs(30);
const CLIENT: Duration = Duration::from_secs(10);

/// The time guard of one test (see the module doc). Dropping it ends its thread.
struct Guard {
    _done: mpsc::Sender<()>,
    fired: Arc<AtomicBool>,
}

fn guard(lp: &Loop, what: &'static str) -> Guard {
    guard_waker(lp.waker(), what)
}

/// [`guard`] for a test that waits on a reactor with no loop: its wake ends a parked wait.
fn guard_waker(waker: crate::loop_::Waker, what: &'static str) -> Guard {
    let (tx, rx) = mpsc::channel::<()>();
    let fired = Arc::new(AtomicBool::new(false));
    let f = Arc::clone(&fired);
    std::thread::spawn(move || {
        if rx.recv_timeout(GUARD) != Err(mpsc::RecvTimeoutError::Timeout) {
            return;
        }
        eprintln!("time guard 30 s: {what} still runs; wake the loop");
        f.store(true, Ordering::SeqCst);
        waker.wake();
        if rx.recv_timeout(GUARD) == Err(mpsc::RecvTimeoutError::Timeout) {
            eprintln!("time guard: {what} still runs 30 s after the wake; abort");
            std::process::abort();
        }
    });
    Guard { _done: tx, fired }
}

fn new_loop() -> Rc<Loop> {
    Rc::new(Loop::new(
        Box::new(MonotonicClock::new()),
        Box::new(ParkReactor::new()),
    ))
}

fn lo() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 0))
}

type IoAction = Box<dyn FnMut(&Loop, u32, u32)>;
type Action = Box<dyn FnMut(&Loop)>;

/// The test host: runs the action of a timer or an immediate id, logs each `Task::Io` and runs
/// `on_io` for it, and stops when the time guard fired.
struct Host {
    lp: Rc<Loop>,
    fired: Arc<AtomicBool>,
    log: Rc<RefCell<Vec<String>>>,
    on_io: Option<IoAction>,
    actions: HashMap<u32, Action>,
}

impl Host {
    fn new(lp: &Rc<Loop>, g: &Guard) -> Host {
        Host {
            lp: Rc::clone(lp),
            fired: Arc::clone(&g.fired),
            log: Rc::default(),
            on_io: None,
            actions: HashMap::new(),
        }
    }

    fn run(&mut self, mode: RunMode) -> Stop {
        let lp = Rc::clone(&self.lp);
        lp.run(self, mode)
    }
}

impl TurnHost for Host {
    fn run_task(&mut self, task: Task) -> Turn {
        match task {
            Task::Io { handle, token } => {
                self.log.borrow_mut().push(format!("io {handle} {token}"));
                if let Some(f) = &mut self.on_io {
                    f(&self.lp, handle, token);
                }
            }
            Task::Timer(id) | Task::Immediate(id) => {
                if let Some(f) = self.actions.get_mut(&id) {
                    f(&self.lp);
                }
            }
            other => self.log.borrow_mut().push(format!("{other:?}")),
        }
        Turn::Continue
    }

    fn terminated(&mut self) -> bool {
        self.fired.load(Ordering::SeqCst)
    }
}

/// Echoes every byte; closes its listener after `accepts` connections; counts the closes.
struct Echo {
    accepts: usize,
    closed: Rc<Cell<usize>>,
}

impl Echo {
    fn counted(accepts: usize) -> (Echo, Rc<Cell<usize>>) {
        let closed = Rc::new(Cell::new(0));
        (
            Echo {
                accepts,
                closed: Rc::clone(&closed),
            },
            closed,
        )
    }
}

impl ByteHandler for Echo {
    fn on_accept(&mut self, cx: &mut ConnCx<'_>) {
        self.accepts = self.accepts.saturating_sub(1);
        if self.accepts == 0 {
            cx.close_listener();
        }
    }

    fn on_data(&mut self, cx: &mut ConnCx<'_>, input: &[u8]) -> usize {
        cx.write(input);
        input.len()
    }

    fn on_close(&mut self, _: u32) {
        self.closed.set(self.closed.get() + 1);
    }
}

/// The same bytes on every run.
fn pattern(n: usize, mut s: u64) -> Vec<u8> {
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s.to_le_bytes()[0]
        })
        .collect()
}

fn connect(addr: SocketAddr) -> io::Result<StdStream> {
    let s = StdStream::connect_timeout(&addr, CLIENT)?;
    s.set_read_timeout(Some(CLIENT))?;
    s.set_write_timeout(Some(CLIENT))?;
    Ok(s)
}

/// Writes `data` while a second thread reads (so the echo cannot block on full socket
/// buffers), shuts the write side, reads to EOF.
fn echo(addr: SocketAddr, data: &[u8]) -> io::Result<Vec<u8>> {
    let s = connect(addr)?;
    let mut r = s.try_clone()?;
    let reader = std::thread::spawn(move || {
        let mut got = Vec::new();
        r.read_to_end(&mut got).map(|_| got)
    });
    (&s).write_all(data)?;
    s.shutdown(Shutdown::Write)?;
    reader
        .join()
        .map_err(|_| io::Error::other("the reader panicked"))?
}

/// A client thread that runs [`echo`] and reports on the channel.
fn echo_client(addr: SocketAddr, data: Vec<u8>) -> mpsc::Receiver<io::Result<Vec<u8>>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(echo(addr, &data));
    });
    rx
}

fn report<T>(rx: &mpsc::Receiver<io::Result<T>>) -> T {
    rx.recv_timeout(GUARD)
        .expect("the client reports in 30 s")
        .expect("the client")
}

/// N1: listen, accept, read, short writes, the writable path, EOF, close. The listener closes
/// after one connection, so the loop ends Done.
#[test]
fn echo_one_client_one_mib() {
    let lp = new_loop();
    let g = guard(&lp, "echo_one_client_one_mib");
    let (handler, closed) = Echo::counted(1);
    let id = lp
        .listen(ListenOptions::new(lo()), Box::new(handler))
        .expect("listen");
    let addr = lp.local_addr(id).expect("an address");
    assert_ne!(addr.port(), 0);
    assert!(lp.io_started(), "the first listen makes the IO runtime");
    let data = pattern(1 << 20, 0x9e37_79b9_7f4a_7c15);
    let rx = echo_client(addr, data.clone());
    let mut h = Host::new(&lp, &g);
    assert_eq!(h.run(RunMode::Default), Stop::Done, "time guard 30 s");
    let got = report(&rx);
    assert!(
        got == data,
        "the echo differs ({} bytes of {})",
        got.len(),
        data.len()
    );
    assert_eq!(closed.get(), 1);
    assert_eq!(lp.net_live(), 0);
}

/// N2: 16 clients at once: the ready list and fairness (16 is below the accept cap of 64; N10
/// goes past it).
#[test]
fn echo_sixteen_clients_at_once() {
    let lp = new_loop();
    let g = guard(&lp, "echo_sixteen_clients_at_once");
    let (handler, closed) = Echo::counted(16);
    let id = lp
        .listen(ListenOptions::new(lo()), Box::new(handler))
        .expect("listen");
    let addr = lp.local_addr(id).expect("an address");
    let clients: Vec<_> = (0..16u64)
        .map(|i| {
            let data = pattern(64 << 10, i + 1);
            let rx = echo_client(addr, data.clone());
            (data, rx)
        })
        .collect();
    let mut h = Host::new(&lp, &g);
    assert_eq!(h.run(RunMode::Default), Stop::Done, "time guard 30 s");
    for (i, (data, rx)) in clients.iter().enumerate() {
        assert!(report(rx) == *data, "client {i}: the echo differs");
    }
    assert_eq!(closed.get(), 16);
    assert_eq!(lp.net_live(), 0);
}

/// N3 (RK-1): an immediate queues itself in every turn, so every POLL has timeout 0; the
/// sockets still accept and read.
#[test]
fn a_zero_timeout_poll_still_accepts_and_reads() {
    struct Ping {
        got: Vec<u8>,
        seen: Rc<Cell<bool>>,
    }
    impl ByteHandler for Ping {
        fn on_accept(&mut self, cx: &mut ConnCx<'_>) {
            cx.close_listener();
        }
        fn on_data(&mut self, cx: &mut ConnCx<'_>, input: &[u8]) -> usize {
            cx.write(input);
            self.got.extend_from_slice(input);
            if self.got.windows(4).any(|w| w == b"ping") {
                self.seen.set(true);
            }
            input.len()
        }
    }
    let lp = new_loop();
    let g = guard(&lp, "a_zero_timeout_poll_still_accepts_and_reads");
    let seen = Rc::new(Cell::new(false));
    let id = lp
        .listen(
            ListenOptions::new(lo()),
            Box::new(Ping {
                got: Vec::new(),
                seen: Rc::clone(&seen),
            }),
        )
        .expect("listen");
    let addr = lp.local_addr(id).expect("an address");
    let mut h = Host::new(&lp, &g);
    let imm = lp.next_id();
    lp.add_immediate(imm);
    let spins = Rc::new(Cell::new(0u64));
    let (s, n) = (Rc::clone(&seen), Rc::clone(&spins));
    h.actions.insert(
        imm,
        Box::new(move |lp: &Loop| {
            n.set(n.get() + 1);
            if !s.get() {
                lp.add_immediate(imm);
            }
        }),
    );
    let rx = echo_client(addr, b"ping".to_vec());
    assert_eq!(h.run(RunMode::Default), Stop::Done, "time guard 30 s");
    assert_eq!(report(&rx), b"ping");
    assert!(seen.get());
    assert!(spins.get() > 0);
}

/// N4: no client; an unref'd 30 ms timer closes the listener in its turn. Only the listener
/// keeps the loop alive until then, and POLL waits for the timer.
#[test]
fn a_listener_keeps_the_loop_alive_and_timers_run() {
    let lp = new_loop();
    let g = guard(&lp, "a_listener_keeps_the_loop_alive_and_timers_run");
    let (handler, _) = Echo::counted(usize::MAX);
    let id = lp
        .listen(ListenOptions::new(lo()), Box::new(handler))
        .expect("listen");
    let t = lp.next_id();
    lp.add_timer(t, 30, false);
    assert!(lp.set_timer_ref(t, false));
    let start = Instant::now();
    let ran = Rc::new(Cell::new(None));
    let r = Rc::clone(&ran);
    let mut h = Host::new(&lp, &g);
    h.actions.insert(
        t,
        Box::new(move |lp: &Loop| {
            r.set(Some(start.elapsed()));
            assert!(lp.net_close(id));
            assert!(!lp.net_close(id), "a second close finds nothing");
        }),
    );
    assert_eq!(h.run(RunMode::Default), Stop::Done, "time guard 30 s");
    let at = ran.get().expect("the timer ran");
    assert!(at >= Duration::from_millis(30), "{at:?}");
    assert_eq!(lp.net_live(), 0);
}

/// N5: the W4-4 seam. `on_data` pauses and pushes a task; the host's turn for it writes back,
/// resumes and closes.
#[test]
fn a_handler_task_runs_as_a_turn_and_writes_back() {
    struct Ask {
        log: Rc<RefCell<Vec<String>>>,
        listener: Rc<Cell<u32>>,
    }
    impl ByteHandler for Ask {
        fn on_accept(&mut self, cx: &mut ConnCx<'_>) {
            self.listener.set(cx.listener());
            cx.close_listener();
        }
        fn on_data(&mut self, cx: &mut ConnCx<'_>, input: &[u8]) -> usize {
            // Not all 5 bytes yet: use none, and get them again with the next ones.
            if input.len() < 5 {
                return 0;
            }
            let text = String::from_utf8_lossy(input);
            self.log
                .borrow_mut()
                .push(format!("data {} {text}", cx.id()));
            cx.pause();
            cx.push(7);
            input.len()
        }
        fn on_close(&mut self, id: u32) {
            self.log.borrow_mut().push(format!("close {id}"));
        }
    }
    let lp = new_loop();
    let g = guard(&lp, "a_handler_task_runs_as_a_turn_and_writes_back");
    let mut h = Host::new(&lp, &g);
    let listener = Rc::new(Cell::new(0));
    let id = lp
        .listen(
            ListenOptions::new(lo()),
            Box::new(Ask {
                log: Rc::clone(&h.log),
                listener: Rc::clone(&listener),
            }),
        )
        .expect("listen");
    let addr = lp.local_addr(id).expect("an address");
    h.on_io = Some(Box::new(|lp: &Loop, conn: u32, token: u32| {
        assert_eq!(token, 7);
        assert!(lp.net_write(conn, b"ok"));
        assert!(lp.net_resume(conn));
        assert!(lp.net_close(conn));
    }));
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let run = || -> io::Result<Vec<u8>> {
            let mut s = connect(addr)?;
            s.write_all(b"hello")?;
            let mut got = Vec::new();
            s.read_to_end(&mut got)?;
            Ok(got)
        };
        let _ = tx.send(run());
    });
    assert_eq!(h.run(RunMode::Default), Stop::Done, "time guard 30 s");
    assert_eq!(report(&rx), b"ok");
    assert_eq!(listener.get(), id);
    let conn = id + 1;
    assert_eq!(
        *h.log.borrow(),
        [
            format!("data {conn} hello"),
            format!("io {conn} 7"),
            format!("close {conn}")
        ]
    );
}

/// N6: a port in use: the listen fails, and no socket and no IO runtime are left (review A2: a
/// failed first listen keeps the condvar wait).
#[test]
fn listen_on_a_port_in_use_fails_and_adds_no_socket() {
    let held = std::net::TcpListener::bind(lo()).expect("a std listener");
    let addr = held.local_addr().expect("its address");
    let lp = new_loop();
    let g = guard(&lp, "listen_on_a_port_in_use_fails_and_adds_no_socket");
    let (handler, _) = Echo::counted(1);
    let err = lp
        .listen(ListenOptions::new(addr), Box::new(handler))
        .expect_err("the port is in use");
    assert_eq!(err.kind(), io::ErrorKind::AddrInUse, "{err}");
    assert_eq!(lp.net_live(), 0);
    assert!(
        !lp.io_started(),
        "a failed first listen keeps no IO runtime"
    );
    let start = Instant::now();
    let mut h = Host::new(&lp, &g);
    assert_eq!(h.run(RunMode::Default), Stop::Done);
    assert!(start.elapsed() < Duration::from_secs(5));
    drop(held);
}

/// N7: the peer reads 1 byte and goes; the handler wrote 4 MiB. The write (or the read) fails,
/// the connection closes once, and the run ends: no signal, no panic.
#[test]
fn a_write_to_a_closed_peer_closes_the_connection() {
    struct Flood {
        closed: Rc<Cell<usize>>,
    }
    impl ByteHandler for Flood {
        fn on_accept(&mut self, cx: &mut ConnCx<'_>) {
            cx.close_listener();
            cx.write(&vec![7u8; 4 << 20]);
        }
        fn on_data(&mut self, _: &mut ConnCx<'_>, input: &[u8]) -> usize {
            input.len()
        }
        fn on_close(&mut self, _: u32) {
            self.closed.set(self.closed.get() + 1);
        }
    }
    let lp = new_loop();
    let g = guard(&lp, "a_write_to_a_closed_peer_closes_the_connection");
    let closed = Rc::new(Cell::new(0));
    let id = lp
        .listen(
            ListenOptions::new(lo()),
            Box::new(Flood {
                closed: Rc::clone(&closed),
            }),
        )
        .expect("listen");
    let addr = lp.local_addr(id).expect("an address");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let run = || -> io::Result<()> {
            let mut s = connect(addr)?;
            let mut one = [0u8; 1];
            s.read_exact(&mut one)?;
            // The rest stays unread: the close resets the connection.
            Ok(())
        };
        let _ = tx.send(run());
    });
    let mut h = Host::new(&lp, &g);
    assert_eq!(h.run(RunMode::Default), Stop::Done, "time guard 30 s");
    report(&rx);
    assert_eq!(closed.get(), 1);
    assert_eq!(lp.net_live(), 0);
}

/// N8: the same echo on the IPv6 loopback. A host where std cannot bind `[::1]` skips; where
/// std can, the listen must work (review B F3: a bug in the IPv6 listen path is a failure).
#[test]
fn ipv6_loopback_echo() {
    let addr = SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 0));
    if let Err(e) = std::net::TcpListener::bind(addr) {
        eprintln!("ipv6_loopback_echo: skip: std cannot bind [::1] here ({e})");
        return;
    }
    let lp = new_loop();
    let g = guard(&lp, "ipv6_loopback_echo");
    let (handler, closed) = Echo::counted(1);
    let id = lp
        .listen(ListenOptions::new(addr), Box::new(handler))
        .expect("std can bind [::1], so the listen must work");
    let addr = lp.local_addr(id).expect("an address");
    assert!(addr.is_ipv6());
    let data = pattern(64 << 10, 7);
    let rx = echo_client(addr, data.clone());
    let mut h = Host::new(&lp, &g);
    assert_eq!(h.run(RunMode::Default), Stop::Done, "time guard 30 s");
    assert!(report(&rx) == data, "the echo differs");
    assert_eq!(closed.get(), 1);
}

/// N9 (RK-7): a loop dropped with a listener and an open connection: the sockets close before
/// the IO runtime; no panic, and the client sees EOF or a reset.
#[test]
fn a_loop_dropped_with_open_sockets_does_not_panic() {
    struct Hold {
        accepted: Rc<Cell<bool>>,
    }
    impl ByteHandler for Hold {
        fn on_accept(&mut self, _: &mut ConnCx<'_>) {
            self.accepted.set(true);
        }
        fn on_data(&mut self, _: &mut ConnCx<'_>, input: &[u8]) -> usize {
            input.len()
        }
    }
    let lp = new_loop();
    let g = guard(&lp, "a_loop_dropped_with_open_sockets_does_not_panic");
    let accepted = Rc::new(Cell::new(false));
    let id = lp
        .listen(
            ListenOptions::new(lo()),
            Box::new(Hold {
                accepted: Rc::clone(&accepted),
            }),
        )
        .expect("listen");
    let addr = lp.local_addr(id).expect("an address");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let run = || -> io::Result<usize> {
            let mut s = connect(addr)?;
            s.write_all(b"x")?;
            let mut buf = [0u8; 16];
            s.read(&mut buf)
        };
        let _ = tx.send(run().map_err(|e| e.kind()));
    });
    let mut h = Host::new(&lp, &g);
    while !accepted.get() {
        assert_eq!(h.run(RunMode::Once), Stop::Alive, "time guard 30 s");
    }
    assert_eq!(lp.net_live(), 2);
    drop(h);
    drop(lp);
    let r = rx.recv_timeout(GUARD).expect("the client reports in 30 s");
    assert!(
        matches!(
            r,
            Ok(0) | Err(io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted)
        ),
        "{r:?}"
    );
    drop(g);
}

/// N10: 70 clients connect and send 1 byte each before the loop runs, so one pass serves many
/// sockets (more ready polls than tokio's coop budget of 128) and the listener goes past the
/// accept cap of 64 (it queues itself again). Each client gets its byte back. With the budget
/// in the pass, a socket that it stopped would lose its wake when the pass ended Ready, and its
/// client would wait (reactor.rs io_wait; read in the tokio code: no run of the code before the
/// fix shows it).
#[test]
fn seventy_clients_that_send_before_the_loop_runs_all_get_their_echo() {
    const N: usize = 70;
    let lp = new_loop();
    let g = guard(
        &lp,
        "seventy_clients_that_send_before_the_loop_runs_all_get_their_echo",
    );
    let (handler, closed) = Echo::counted(N);
    let id = lp
        .listen(ListenOptions::new(lo()), Box::new(handler))
        .expect("listen");
    let addr = lp.local_addr(id).expect("an address");
    let (sent_tx, sent_rx) = mpsc::channel::<()>();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let run = || -> io::Result<()> {
            let mut socks = Vec::with_capacity(N);
            for i in 0..N {
                let mut s = connect(addr)?;
                s.write_all(&[u8::try_from(i).expect("i < 256")])?;
                socks.push(s);
            }
            let _ = sent_tx.send(());
            for (i, s) in socks.iter_mut().enumerate() {
                let mut one = [0u8; 1];
                s.read_exact(&mut one)?;
                if usize::from(one[0]) != i {
                    return Err(io::Error::other(format!(
                        "client {i}: the echo is {}",
                        one[0]
                    )));
                }
            }
            Ok(())
        };
        let _ = tx.send(run());
    });
    // The loop runs only when all 70 bytes are sent (the kernel queues the connections).
    if sent_rx.recv_timeout(GUARD).is_err() {
        report(&rx);
        panic!("the clients did not send in 30 s");
    }
    let mut h = Host::new(&lp, &g);
    assert_eq!(h.run(RunMode::Default), Stop::Done, "time guard 30 s");
    report(&rx);
    assert_eq!(closed.get(), N);
    assert_eq!(lp.net_live(), 0);
}

/// N11: a source with work in every pass (a socket that stays readable past the read cap) does
/// not starve the IO driver: a 1 ms tokio timer that the passes poll fires. A pass that ends
/// Ready at its first poll ran before any driver turn, so the next wait turns the driver first
/// (reactor.rs io_wait).
#[test]
fn a_source_with_work_in_every_pass_does_not_starve_the_io_driver() {
    struct Hot {
        sleep: Pin<Box<tokio::time::Sleep>>,
        fired: bool,
        passes: u32,
    }
    impl IoSources for Hot {
        fn poll_io(&mut self, cx: &mut Context<'_>, _: &mut Vec<Task>) -> bool {
            self.passes += 1;
            if self.sleep.as_mut().poll(cx).is_ready() {
                self.fired = true;
            }
            true
        }
        fn live(&self) -> usize {
            1
        }
    }
    let mut r = ParkReactor::new();
    let h = r.io_handle().expect("an IO runtime");
    let sleep = {
        let _rt = h.enter();
        Box::pin(tokio::time::sleep(Duration::from_millis(1)))
    };
    let mut hot = Hot {
        sleep,
        fired: false,
        passes: 0,
    };
    let mut out = Vec::new();
    // The time guards: each wait returns at once (the source always did work), so the loop
    // stops after 5 s at most; a wait that parks is woken by the guard after 30 s (review B
    // F1), and a wait that a lost wake keeps parked is aborted 30 s later.
    let g = guard_waker(
        r.waker(),
        "a_source_with_work_in_every_pass_does_not_starve_the_io_driver",
    );
    let start = Instant::now();
    while !hot.fired && !g.fired.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(5)
    {
        r.wait(None, &mut hot, &mut out);
    }
    assert!(
        !g.fired.load(Ordering::SeqCst),
        "time guard 30 s: a wait parked"
    );
    assert!(
        hot.fired,
        "the timer did not fire in 5 s ({} passes): the IO driver did not turn",
        hot.passes
    );
    assert!(out.is_empty());
}

/// N12: ids are given again, so the listener id that a connection keeps can name a new
/// listener after its own listener closed. `ConnCx::close_listener` of such a connection must
/// not close the new listener. Listener A (id a) gets client 1; the turn of its task closes A
/// and listens B (it gets id a again); then client 1 asks its handler to close "its" listener;
/// then client 2 connects to B and gets its echo.
#[test]
fn close_listener_of_a_connection_does_not_close_a_new_listener_with_the_same_id() {
    struct Old;
    impl ByteHandler for Old {
        fn on_data(&mut self, cx: &mut ConnCx<'_>, input: &[u8]) -> usize {
            match input {
                b"a" => cx.push(1),
                b"x" => {
                    cx.close_listener();
                    cx.close();
                }
                _ => {}
            }
            input.len()
        }
    }
    let lp = new_loop();
    let g = guard(
        &lp,
        "close_listener_of_a_connection_does_not_close_a_new_listener_with_the_same_id",
    );
    let a = lp
        .listen(ListenOptions::new(lo()), Box::new(Old))
        .expect("listen A");
    let a_addr = lp.local_addr(a).expect("an address");
    let (b_tx, b_rx) = mpsc::channel::<SocketAddr>();
    let b_id = Rc::new(Cell::new(0));
    let b = Rc::clone(&b_id);
    let mut h = Host::new(&lp, &g);
    h.on_io = Some(Box::new(move |lp: &Loop, conn: u32, token: u32| {
        assert_eq!(token, 1);
        assert!(lp.net_close(a));
        let (echo, _) = Echo::counted(1);
        let id = lp
            .listen(ListenOptions::new(lo()), Box::new(echo))
            .expect("listen B");
        b.set(id);
        let _ = b_tx.send(lp.local_addr(id).expect("an address"));
        assert!(lp.net_write(conn, b"ok"));
    }));
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let run = || -> io::Result<Vec<u8>> {
            let mut s = connect(a_addr)?;
            s.write_all(b"a")?;
            let mut ok = [0u8; 2];
            s.read_exact(&mut ok)?;
            let b_addr = b_rx
                .recv_timeout(CLIENT)
                .map_err(|_| io::Error::other("no address of B"))?;
            s.write_all(b"x")?;
            // EOF: the handler of A has run for "x".
            let mut rest = Vec::new();
            s.read_to_end(&mut rest)?;
            echo(b_addr, b"hi")
        };
        let _ = tx.send(run());
    });
    assert_eq!(h.run(RunMode::Default), Stop::Done, "time guard 30 s");
    assert_eq!(b_id.get(), a, "the test needs B to get the id of A");
    assert_eq!(report(&rx), b"hi", "B was open for client 2");
    assert_eq!(lp.net_live(), 0);
}

/// N14 (review A3): `on_data` that uses none of a part request gets the same bytes again only
/// with new bytes. The client sends "hel", waits 100 ms, then sends "lo"; the handler uses
/// nothing below 5 bytes. No call repeats the input of the call before it.
#[test]
fn on_data_gets_a_part_request_again_only_with_new_bytes() {
    struct Part {
        calls: Rc<RefCell<Vec<Vec<u8>>>>,
    }
    impl ByteHandler for Part {
        fn on_accept(&mut self, cx: &mut ConnCx<'_>) {
            cx.close_listener();
        }
        fn on_data(&mut self, cx: &mut ConnCx<'_>, input: &[u8]) -> usize {
            self.calls.borrow_mut().push(input.to_vec());
            if input.len() < 5 {
                return 0;
            }
            cx.write(b"ok");
            cx.close();
            input.len()
        }
    }
    let lp = new_loop();
    let g = guard(&lp, "on_data_gets_a_part_request_again_only_with_new_bytes");
    let calls = Rc::new(RefCell::new(Vec::new()));
    let id = lp
        .listen(
            ListenOptions::new(lo()),
            Box::new(Part {
                calls: Rc::clone(&calls),
            }),
        )
        .expect("listen");
    let addr = lp.local_addr(id).expect("an address");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let run = || -> io::Result<Vec<u8>> {
            let mut s = connect(addr)?;
            s.set_nodelay(true)?;
            s.write_all(b"hel")?;
            std::thread::sleep(Duration::from_millis(100));
            s.write_all(b"lo")?;
            let mut got = Vec::new();
            s.read_to_end(&mut got)?;
            Ok(got)
        };
        let _ = tx.send(run());
    });
    let mut h = Host::new(&lp, &g);
    assert_eq!(h.run(RunMode::Default), Stop::Done, "time guard 30 s");
    assert_eq!(report(&rx), b"ok");
    let calls = calls.borrow();
    let shown: Vec<_> = calls.iter().map(|c| String::from_utf8_lossy(c)).collect();
    assert_eq!(
        calls.last().map(Vec::as_slice),
        Some(&b"hello"[..]),
        "{shown:?}"
    );
    assert!(
        calls.windows(2).all(|w| w[0] != w[1]),
        "on_data got the same bytes again with no new byte: {shown:?}"
    );
}

/// N13 (review B F2; R40 3.4, backpressure): a connection with bytes left to write is not read.
/// `on_accept` writes 64 MiB (more than the loopback socket buffers take), so its out buffer
/// keeps bytes until the client reads. The client sends "b" at once, waits 200 ms with no read,
/// sets `reading`, then reads all. `on_data` must get "b" only after the out buffer is empty,
/// so `reading` is set then. This also runs the short write, the write waker and the drain.
#[test]
fn a_connection_with_bytes_left_to_write_is_not_read() {
    const BIG: usize = 64 << 20;
    struct Big {
        reading: Arc<AtomicBool>,
        saw: Rc<Cell<Option<bool>>>,
    }
    impl ByteHandler for Big {
        fn on_accept(&mut self, cx: &mut ConnCx<'_>) {
            cx.close_listener();
            cx.write(&vec![5u8; BIG]);
        }
        fn on_data(&mut self, cx: &mut ConnCx<'_>, input: &[u8]) -> usize {
            if self.saw.get().is_none() {
                self.saw.set(Some(self.reading.load(Ordering::SeqCst)));
            }
            cx.close();
            input.len()
        }
    }
    let lp = new_loop();
    let g = guard(&lp, "a_connection_with_bytes_left_to_write_is_not_read");
    let reading = Arc::new(AtomicBool::new(false));
    let saw = Rc::new(Cell::new(None));
    let id = lp
        .listen(
            ListenOptions::new(lo()),
            Box::new(Big {
                reading: Arc::clone(&reading),
                saw: Rc::clone(&saw),
            }),
        )
        .expect("listen");
    let addr = lp.local_addr(id).expect("an address");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let run = || -> io::Result<usize> {
            let mut s = connect(addr)?;
            s.write_all(b"b")?;
            std::thread::sleep(Duration::from_millis(200));
            reading.store(true, Ordering::SeqCst);
            let mut buf = vec![0u8; 64 << 10];
            let mut n = 0;
            loop {
                match s.read(&mut buf) {
                    Ok(0) => return Ok(n),
                    Ok(k) => n += k,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            }
        };
        let _ = tx.send(run());
    });
    let mut h = Host::new(&lp, &g);
    assert_eq!(h.run(RunMode::Default), Stop::Done, "time guard 30 s");
    assert_eq!(report(&rx), BIG);
    assert_eq!(
        saw.get(),
        Some(true),
        "on_data got \"b\" before the client read: the connection was read while bytes were \
         left to write"
    );
    assert_eq!(lp.net_live(), 0);
}

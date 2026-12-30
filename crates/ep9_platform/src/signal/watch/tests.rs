use std::sync::atomic::{AtomicU32, Ordering};

use super::super::SIGNALS;
use super::*;

/// Signals are for the whole process: one test at a time.
static ONE: Mutex<()> = Mutex::new(());

fn one() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn number(name: &str) -> i32 {
    SIGNALS.iter().find(|s| s.0 == name).unwrap().1
}

/// A watch of `sig` that adds `n` to `seen`.
fn add(seen: &Arc<AtomicU32>, sig: i32, n: u32) -> Watch {
    let seen = Arc::clone(seen);
    let f = move |_| {
        seen.fetch_add(n, Ordering::SeqCst);
    };
    watch(sig, Arc::new(f)).unwrap()
}

#[test]
fn a_watch_that_is_dropped_gets_nothing() {
    let _one = one();
    let sig = number("SIGWINCH");
    let seen = Arc::new(AtomicU32::new(0));
    let (a, b) = (add(&seen, sig, 1), add(&seen, sig, 100));
    assert!(watched(sig));
    deliver(sig, u64::MAX);
    assert_eq!(seen.load(Ordering::SeqCst), 101);
    drop(a);
    deliver(sig, u64::MAX);
    assert_eq!(seen.load(Ordering::SeqCst), 201);
    drop(b);
    assert!(!watched(sig) && !deliver(sig, u64::MAX));
    assert_eq!(seen.load(Ordering::SeqCst), 201);
    // (what a program can ask for and the system cannot do)
    for bad in [4000, 0, -1] {
        assert!(watch(bad, Arc::new(|_| ())).is_err(), "{bad}");
    }
}

#[cfg(unix)]
mod unix {
    use std::os::unix::process::ExitStatusExt as _;
    use std::time::{Duration, Instant};

    use super::super::super::kill;
    use super::*;

    fn own() -> i32 {
        i32::try_from(std::process::id()).unwrap()
    }

    /// A child process: this test binary runs `name` alone, with `EP9_SIGNAL_CHILD` set to `arg`. In the child:
    /// `None`, and the argument is there.
    fn child(name: &str, arg: &str) -> Option<std::process::ExitStatus> {
        child_that_blocks(None, name, arg)
    }

    /// [`child`], and all threads of the child block the signal `blocked`.
    fn child_that_blocks(
        blocked: Option<i32>,
        name: &str,
        arg: &str,
    ) -> Option<std::process::ExitStatus> {
        const CHILD: &str = "EP9_SIGNAL_CHILD";
        if std::env::var_os(CHILD).is_some() {
            return None;
        }
        let test = format!("signal::watch::tests::{name}");
        let mut c = std::process::Command::new(std::env::current_exe().unwrap());
        c.args([&*test, "--exact", "--nocapture", "--test-threads=1"]);
        c.env(CHILD, arg).stdout(std::process::Stdio::null());
        if let Some(sig) = blocked {
            use std::os::unix::process::CommandExt as _;
            // SAFETY: between fork and exec it changes the mask of the new process, with no memory of the allocator.
            unsafe {
                c.pre_exec(move || {
                    block(libc::SIG_BLOCK, sig);
                    Ok(())
                })
            };
        }
        let (start, mut c) = (Instant::now(), c.spawn().unwrap());
        loop {
            if let Some(status) = c.try_wait().unwrap() {
                return Some(status);
            }
            if start.elapsed() > Duration::from_secs(20) {
                c.kill().unwrap();
                panic!("no end: {name} {arg}");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn until(what: &str, f: impl Fn() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// `process.kill` of this process, then what a loop does.
    fn kill_and_look(sig: i32) {
        kill(own(), sig).unwrap();
        dispatch();
    }

    #[test]
    fn signals_come_in_their_order_and_the_default_comes_back() {
        let _one = one();
        let seen: Arc<Mutex<Vec<i32>>> = Arc::default();
        let watch_it = |name: &str| {
            let seen = Arc::clone(&seen);
            let f = move |s| seen.lock().unwrap().push(s);
            watch(number(name), Arc::new(f)).unwrap()
        };
        let (usr1, usr2) = (number("SIGUSR1"), number("SIGUSR2"));
        let (a, b) = (watch_it("SIGUSR1"), watch_it("SIGUSR2"));
        for round in 1..=50 {
            kill(own(), usr1).unwrap();
            kill(own(), usr2).unwrap();
            dispatch();
            // (also if the thread of the signals was the first one that saw them)
            assert_eq!(seen.lock().unwrap().len(), 2 * round);
        }
        let list = seen.lock().unwrap().clone();
        assert!(list.chunks(2).all(|c| c == [usr1, usr2]), "{list:?}");
        // From another process, and with no dispatch.
        let sent = std::process::Command::new("kill")
            .args(["-USR1", &own().to_string()])
            .status();
        assert!(sent.unwrap().success());
        until("the signal of a process", || {
            seen.lock().unwrap().len() == 101
        });
        // The two that Rust's std has a handler for: one signal is one event.
        let c = (watch_it("SIGSEGV"), watch_it("SIGBUS"));
        kill_and_look(number("SIGSEGV"));
        kill_and_look(number("SIGBUS"));
        assert_eq!(seen.lock().unwrap().len(), 103);
        drop((a, b, c));
        // SIGWINCH does nothing by default: with a handler left over it would be in the list.
        drop(watch_it("SIGWINCH"));
        kill_and_look(number("SIGWINCH"));
        assert_eq!(seen.lock().unwrap().len(), 103);
        for name in ["SIGKILL", "SIGSTOP"] {
            let e = watch(number(name), Arc::new(|_| ())).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::EINVAL), "{name}");
        }
    }

    /// A signal is for those who watch it when it comes, not for one who begins right after.
    #[test]
    fn a_new_watch_gets_no_old_signal() {
        let _one = one();
        let sig = number("SIGUSR2");
        let (old, new) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        for round in 1..=500 {
            let a = add(&old, sig, 1);
            kill(own(), sig).unwrap();
            drop(a);
            let b = add(&new, sig, 1);
            dispatch();
            drop(b);
            let both = (old.load(Ordering::SeqCst), new.load(Ordering::SeqCst));
            assert_eq!(both, (round, 0));
        }
        // Nor beside an older one.
        let a = add(&old, sig, 1);
        for round in 1..=500 {
            kill(own(), sig).unwrap();
            let b = add(&new, sig, 1);
            dispatch();
            drop(b);
            let both = (old.load(Ordering::SeqCst), new.load(Ordering::SeqCst));
            assert_eq!(both, (500 + round, 0));
        }
        drop(a);
    }

    /// `sig` comes in the middle of `change`: that one has looked at the queue already and stands at the lock of the
    /// watchers, which this function has. (On a slow machine it can come before that look: then a test says less.)
    fn in_the_middle<T: Send>(sig: i32, change: impl FnOnce() -> T + Send) -> T {
        let hold = watchers();
        std::thread::scope(|s| {
            let change = s.spawn(change);
            std::thread::sleep(Duration::from_millis(10));
            // (to this thread, so the handler has run when it returns)
            sys::kill(own(), sig).unwrap();
            std::thread::sleep(Duration::from_millis(5));
            drop(hold);
            change.join().unwrap()
        })
    }

    /// The same if the signal comes in the middle of the new watch.
    #[test]
    fn a_watch_in_the_middle_gets_no_old_signal() {
        let _one = one();
        let sig = number("SIGUSR2");
        let (old, new) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let a = add(&old, sig, 1);
        for round in 1..=30 {
            let b = in_the_middle(sig, || add(&new, sig, 1));
            dispatch();
            drop(b);
            let both = (old.load(Ordering::SeqCst), new.load(Ordering::SeqCst));
            assert_eq!(both, (round, 0));
        }
        drop(a);
    }

    /// A SIGTERM in the middle of a change, while a guard of [`before_end`] lives. The last watch goes: somebody watched
    /// when the signal came, so it does not end the process. The guard goes, and nobody watched: the signal is not lost. A
    /// new watch: nobody watched, so the process ends, or the new watcher hears it, if it is there in time.
    #[test]
    fn a_signal_in_the_middle_of_a_change() {
        let name = "unix::a_signal_in_the_middle_of_a_change";
        let sig = number("SIGTERM");
        for (arg, want) in [
            ("watch", &[Ok(77)][..]),
            ("guard", &[Err(sig)]),
            ("new", &[Ok(77), Err(sig)]),
        ] {
            for _ in 0..3 {
                let Some(status) = child(name, arg) else {
                    let arg = std::env::var("EP9_SIGNAL_CHILD").unwrap();
                    let guard = before_end(|| {
                        ENDS.fetch_add(1, Ordering::SeqCst);
                    });
                    let guard = guard.unwrap();
                    let seen = Arc::new(AtomicU32::new(0));
                    match &*arg {
                        "watch" => {
                            for _ in 0..30 {
                                let w = add(&seen, sig, 1);
                                in_the_middle(sig, || drop(w));
                                dispatch();
                            }
                        }
                        "guard" => in_the_middle(sig, || drop(guard)),
                        _ => {
                            let _w = in_the_middle(sig, || add(&seen, sig, 1));
                            until("a signal", || seen.load(Ordering::SeqCst) == 1);
                        }
                    }
                    dispatch();
                    std::thread::sleep(Duration::from_millis(20));
                    std::process::exit(77 + ENDS.load(Ordering::SeqCst).cast_signed());
                };
                let got = status.code().ok_or(status.signal().unwrap_or_default());
                assert!(want.contains(&got), "{arg} {status}");
            }
        }
    }

    /// More signals than the queue has places for: some are lost, none is wrong, and it goes on after.
    #[test]
    fn a_flood_does_not_stop_the_queue() {
        let _one = one();
        let sig = number("SIGURG");
        let (seen, go) = (
            Arc::new(AtomicU32::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        let (n, wait) = (Arc::clone(&seen), Arc::clone(&go));
        let f = move |s| {
            assert_eq!(s, sig);
            if n.fetch_add(1, Ordering::SeqCst) == 0 {
                until("the flood", || wait.load(Ordering::SeqCst));
            }
        };
        let w = watch(sig, Arc::new(f)).unwrap();
        // The thread of the signals stops in the first one, and then four threads send.
        kill(own(), sig).unwrap();
        until("the first one", || seen.load(Ordering::SeqCst) == 1);
        let threads: Vec<_> = (0..4)
            .map(|_| std::thread::spawn(move || (0..4000).for_each(|_| kill(own(), sig).unwrap())))
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        go.store(true, Ordering::SeqCst);
        dispatch();
        // All that had a place, with the first one.
        assert_eq!(seen.load(Ordering::SeqCst), 4096);
        kill_and_look(sig);
        assert_eq!(seen.load(Ordering::SeqCst), 4097);
        drop(w);
    }

    /// The action of `sig` now, and with `new` another one.
    fn action(sig: i32, new: Option<libc::sighandler_t>) -> libc::sigaction {
        // SAFETY: zeros are a valid action and set; the handlers of these tests have the form of the flags
        // that they get.
        unsafe {
            let mut old: libc::sigaction = std::mem::zeroed();
            let mut act: libc::sigaction = std::mem::zeroed();
            act.sa_sigaction = new.unwrap_or_default();
            act.sa_flags = libc::SA_RESTART | libc::SA_NODEFER;
            libc::sigaddset(&raw mut act.sa_mask, libc::SIGWINCH);
            let new = match new {
                Some(_) => &raw const act,
                None => std::ptr::null(),
            };
            assert_eq!(libc::sigaction(sig, new, &raw mut old), 0);
            old
        }
    }

    fn block(how: i32, sig: i32) -> bool {
        // SAFETY: zeros are a valid set; the calls read and change locals and the mask of this thread.
        unsafe {
            let (mut one, mut old): (libc::sigset_t, libc::sigset_t) = std::mem::zeroed();
            libc::sigaddset(&raw mut one, sig);
            assert_eq!(libc::pthread_sigmask(how, &raw const one, &raw mut old), 0);
            libc::sigismember(&raw const old, sig) == 1
        }
    }

    static HOST: AtomicU32 = AtomicU32::new(0);

    extern "C" fn host(_sig: i32) {
        HOST.fetch_add(1, Ordering::SeqCst);
    }

    extern "C" fn later(_sig: i32) {
        HOST.fetch_add(100, Ordering::SeqCst);
    }

    /// A host has a handler, a signal that it ignores and one that it blocks: a watch puts all back.
    #[test]
    fn a_host_gets_its_handler_back() {
        let _one = one();
        let sig = number("SIGUSR2");
        let seen = Arc::new(AtomicU32::new(0));
        let both = || (HOST.load(Ordering::SeqCst), seen.load(Ordering::SeqCst));
        let handler: extern "C" fn(i32) = host;
        action(sig, Some(handler as libc::sighandler_t));
        kill_and_look(sig);
        assert_eq!(both(), (1, 0));
        let (a, b) = (add(&seen, sig, 1), add(&seen, sig, 1));
        kill_and_look(sig);
        drop(a);
        kill_and_look(sig);
        assert_eq!(both(), (1, 3));
        drop(b);
        kill_and_look(sig);
        assert_eq!(both(), (2, 3));
        let now = action(sig, None);
        // SAFETY: the set is a whole one.
        let masked = unsafe { libc::sigismember(&raw const now.sa_mask, libc::SIGWINCH) };
        // (Linux adds a flag of its own)
        let flags = now.sa_flags & (libc::SA_RESTART | libc::SA_NODEFER | libc::SA_SIGINFO);
        assert_eq!((masked, flags), (1, libc::SA_RESTART | libc::SA_NODEFER));

        // The host sets another handler while somebody watches: that one stays.
        let c = add(&seen, sig, 1);
        let handler: extern "C" fn(i32) = later;
        action(sig, Some(handler as libc::sighandler_t));
        drop(c);
        kill_and_look(sig);
        assert_eq!(both(), (102, 3));

        action(sig, Some(libc::SIG_IGN));
        let d = add(&seen, sig, 1);
        kill_and_look(sig);
        drop(d);
        kill_and_look(sig);
        assert_eq!(both(), (102, 4));
        assert_eq!(action(sig, None).sa_sigaction, libc::SIG_IGN);

        action(sig, Some(libc::SIG_DFL));
        assert!(!block(libc::SIG_BLOCK, sig));
        kill(own(), sig).unwrap();
        let e = add(&seen, sig, 1);
        // The one that came before the watch, and a new one.
        dispatch();
        assert_eq!(both(), (102, 5));
        kill_and_look(sig);
        assert_eq!(both(), (102, 6));
        drop(e);
        assert!(block(libc::SIG_BLOCK, sig));
        // (with the default action and no block this would end the test)
        kill(own(), sig).unwrap();
        action(sig, Some(libc::SIG_IGN));
        action(sig, Some(libc::SIG_DFL));
        block(libc::SIG_UNBLOCK, sig);
    }

    /// The host sets its handler at the same moment at which ep9 takes its own away, or looks if it may set one: in each
    /// order the handler of the host is there at the end. (Not macOS: its `sigaction` reads the old action and sets the
    /// new one in two steps, so of two calls at the same moment one can be lost in the system.)
    #[cfg(target_os = "linux")]
    #[test]
    fn a_host_that_sets_its_handler_meanwhile_keeps_it() {
        use std::sync::atomic::AtomicUsize;
        let _one = one();
        let handler: extern "C" fn(i32) = later;
        let handler = handler as libc::sighandler_t;
        let (go, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
        const ROUNDS: usize = 20_000;
        for (sig, guard) in [(number("SIGUSR2"), false), (number("SIGTERM"), true)] {
            go.store(0, Ordering::SeqCst);
            done.store(0, Ordering::SeqCst);
            std::thread::scope(|s| {
                s.spawn(|| {
                    for round in 1..=ROUNDS {
                        while go.load(Ordering::SeqCst) < round {
                            std::hint::spin_loop();
                        }
                        (0..round % 200).for_each(|_| std::hint::spin_loop());
                        action(sig, Some(handler));
                        done.store(round, Ordering::SeqCst);
                    }
                });
                let mut lost = 0;
                for round in 1..=ROUNDS {
                    let w = (!guard).then(|| watch(sig, Arc::new(|_| ())).unwrap());
                    go.store(round, Ordering::SeqCst);
                    let g = guard.then(|| before_end(|| ()).unwrap());
                    drop(w);
                    while done.load(Ordering::SeqCst) < round {
                        std::hint::spin_loop();
                    }
                    lost += u32::from(action(sig, None).sa_sigaction != handler);
                    drop(g);
                    lost += u32::from(action(sig, None).sa_sigaction != handler);
                    action(sig, Some(libc::SIG_DFL));
                }
                assert_eq!(lost, 0, "{guard}");
            });
        }
    }

    /// The command line: after the last watcher a signal that the parent has switched off ends the process.
    #[test]
    fn an_own_process_gets_the_default_action() {
        let name = "unix::an_own_process_gets_the_default_action";
        let sig = number("SIGHUP");
        let Some(status) = child(name, "") else {
            action(sig, Some(libc::SIG_IGN));
            own_process();
            kill_and_look(sig);
            drop(watch(sig, Arc::new(|_| ())).unwrap());
            kill_and_look(sig);
            std::process::exit(77);
        };
        assert_eq!(status.signal(), Some(sig), "{status}");
    }

    static ENDS: AtomicU32 = AtomicU32::new(0);

    /// What [`before_end`] promises, for a signal of this process and of another one.
    #[test]
    fn a_function_runs_before_the_end() {
        let name = "unix::a_function_runs_before_the_end";
        let sig = number("SIGTERM");
        for (arg, want) in [
            // The function ends the process with a status of its own, so the parent sees that it ran.
            ("kill", Ok(9)),
            ("other", Ok(9)),
            // (the same after a watch that came and went)
            ("other, left", Ok(9)),
            ("signal", Err(sig)),
            ("watched", Ok(77)),
            ("gone", Err(sig)),
            ("host", Ok(78)),
        ] {
            let Some(status) = child(name, arg) else {
                let arg = std::env::var("EP9_SIGNAL_CHILD").unwrap();
                if arg == "host" {
                    let handler: extern "C" fn(i32) = host;
                    action(sig, Some(handler as libc::sighandler_t));
                }
                let guard = before_end(match &*arg {
                    "signal" => || {
                        ENDS.fetch_add(1, Ordering::SeqCst);
                    },
                    _ => || std::process::exit(9),
                });
                let guard = guard.unwrap();
                let watch = (arg == "watched").then(|| watch(sig, Arc::new(|_| ())).unwrap());
                if arg == "gone" {
                    drop(guard);
                }
                if arg == "other, left" {
                    drop(super::watch(sig, Arc::new(|_| ())).unwrap());
                }
                if arg.starts_with("other") {
                    let me = own().to_string();
                    let _ = std::process::Command::new("kill")
                        .args(["-TERM", &me])
                        .status();
                    std::thread::sleep(Duration::from_secs(10));
                    std::process::exit(75);
                }
                if ["kill", "signal"].contains(&&*arg) {
                    // (the process ends before `kill` returns)
                    kill(own(), sig).unwrap();
                    std::process::exit(76);
                }
                kill_and_look(sig);
                drop(watch);
                std::process::exit(if HOST.load(Ordering::SeqCst) == 1 {
                    78
                } else {
                    77
                });
            };
            let got = status.code().ok_or(status.signal().unwrap_or_default());
            assert_eq!(got, want, "{arg}");
        }
    }

    /// The host sets a handler while a guard lives, and its handler calls the one that was there before, the one of ep9: the
    /// two do not call each other for ever.
    #[test]
    fn a_host_that_calls_the_handler_before_its_own() {
        use std::sync::OnceLock;
        type Handler = extern "C" fn(i32, *mut libc::siginfo_t, *mut libc::c_void);
        static BEFORE: OnceLock<Handler> = OnceLock::new();
        extern "C" fn calls(sig: i32, info: *mut libc::siginfo_t, context: *mut libc::c_void) {
            HOST.fetch_add(1, Ordering::SeqCst);
            BEFORE.get().unwrap()(sig, info, context);
        }
        let name = "unix::a_host_that_calls_the_handler_before_its_own";
        let sig = number("SIGTERM");
        let Some(status) = child(name, "") else {
            let _guard = before_end(|| ()).unwrap();
            let before = action(sig, None).sa_sigaction;
            // SAFETY: the handler of ep9 has this form (SA_SIGINFO).
            let _ = BEFORE.set(unsafe { std::mem::transmute::<usize, Handler>(before) });
            let own: Handler = calls;
            // SAFETY: zeros are a valid action; the handler has the form of the flag, and the action lives for the call.
            unsafe {
                let mut act: libc::sigaction = std::mem::zeroed();
                act.sa_sigaction = own as libc::sighandler_t;
                act.sa_flags = libc::SA_SIGINFO;
                assert_eq!(
                    libc::sigaction(sig, &raw const act, std::ptr::null_mut()),
                    0
                );
            }
            sys::kill_process(sig);
            std::thread::sleep(Duration::from_millis(200));
            let n = HOST.load(Ordering::SeqCst);
            std::process::exit(if (1..=2).contains(&n) { 77 } else { 78 });
        };
        assert_eq!(status.code(), Some(77), "{status}");
    }

    /// The system gives no pipe: the caller hears of it, and nothing has changed. With a pipe again it works.
    #[test]
    fn no_guard_is_an_error() {
        let name = "unix::no_guard_is_an_error";
        let sig = number("SIGTERM");
        let Some(status) = child(name, "") else {
            let files = |n| {
                // SAFETY: zeros are a valid value; the calls read and write this local.
                unsafe {
                    let mut limit: libc::rlimit = std::mem::zeroed();
                    assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit), 0);
                    let before = std::mem::replace(&mut limit.rlim_cur, n);
                    assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit), 0);
                    before
                }
            };
            let before = files(3);
            let e = before_end(|| std::process::exit(9)).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::EMFILE));
            assert!(watch(sig, Arc::new(|_| ())).is_err());
            assert_eq!(action(sig, None).sa_sigaction, libc::SIG_DFL);
            files(before);
            let _guard = before_end(|| std::process::exit(9)).unwrap();
            kill(own(), sig).unwrap();
            std::process::exit(76);
        };
        assert_eq!(status.code(), Some(9), "{status}");
    }

    /// The thread of the signals lives until the process ends, and the host does not know it. So it never takes a signal
    /// that the host blocks on all of its threads and waits for, also if it was not blocked when the thread began. And
    /// a watch does not need that thread for it.
    #[test]
    fn the_thread_of_the_signals_takes_none() {
        let name = "unix::the_thread_of_the_signals_takes_none";
        let (usr, term) = (number("SIGUSR1"), number("SIGTERM"));
        for arg in ["host", "watch"] {
            let Some(status) = child_that_blocks(Some(term), name, arg) else {
                let nothing: Action = Arc::new(|_| ());
                assert!(block(libc::SIG_UNBLOCK, term));
                assert!(!block(libc::SIG_BLOCK, number("SIGURG")));
                drop(watch(usr, Arc::clone(&nothing)).unwrap());
                // (this thread has its own mask again)
                assert!(!block(libc::SIG_BLOCK, term));
                assert!(block(libc::SIG_UNBLOCK, number("SIGURG")));
                assert!(!block(libc::SIG_BLOCK, usr));
                let seen = Arc::new(AtomicU32::new(0));
                if std::env::var("EP9_SIGNAL_CHILD").unwrap() == "watch" {
                    let _w = add(&seen, term, 1);
                    sys::kill_process(term);
                    until("a signal", || seen.load(Ordering::SeqCst) == 1);
                    std::process::exit(77);
                }
                for _ in 0..20 {
                    sys::kill_process(term);
                    // (time for a thread that takes it)
                    std::thread::sleep(Duration::from_millis(2));
                    // SAFETY: zeros are a valid set; both live for the calls.
                    let got = unsafe {
                        let mut set: libc::sigset_t = std::mem::zeroed();
                        libc::sigaddset(&raw mut set, term);
                        let mut got = 0;
                        assert_eq!(libc::sigwait(&raw const set, &raw mut got), 0);
                        got
                    };
                    assert_eq!(got, term);
                }
                std::process::exit(77);
            };
            assert_eq!(status.code(), Some(77), "{arg} {status}");
        }
    }

    /// Two threads of a host (two runtimes) block a signal, and both watch it: each takes it as long as its own watch
    /// lives, and blocks it again right after.
    #[test]
    fn each_thread_gets_its_block_back() {
        let _one = one();
        let sig = number("SIGURG");
        let seen = Arc::new(AtomicU32::new(0));
        let count = || seen.load(Ordering::SeqCst);
        std::thread::scope(|s| {
            let (first, on_first) = std::sync::mpsc::channel::<()>();
            let (told, answer) = std::sync::mpsc::channel::<bool>();
            block(libc::SIG_BLOCK, sig);
            let n = &seen;
            s.spawn(move || {
                block(libc::SIG_BLOCK, sig);
                let a = add(n, sig, 1);
                told.send(true).unwrap();
                on_first.recv().unwrap();
                drop(a);
                told.send(block(libc::SIG_UNBLOCK, sig)).unwrap();
            });
            answer.recv().unwrap();
            let b = add(&seen, sig, 100);
            kill_and_look(sig);
            assert_eq!(count(), 101);
            first.send(()).unwrap();
            assert!(answer.recv().unwrap(), "the first thread blocks it again");
            // (this thread still takes it)
            kill_and_look(sig);
            assert_eq!(count(), 201);
            // Two watches of one thread: the block comes back with the last one, in any order.
            let c = add(&seen, sig, 1000);
            drop(b);
            kill_and_look(sig);
            assert_eq!(count(), 1201);
            drop(c);
            assert!(block(libc::SIG_UNBLOCK, sig));
        });
    }

    /// The first child of a program sets the action of SIGCHLD if it is no function: the handler of a watch, or of a
    /// host, keeps its flags and its mask.
    #[test]
    fn the_first_child_leaves_the_handler_alone() {
        let name = "unix::the_first_child_leaves_the_handler_alone";
        let sig = number("SIGCHLD");
        for arg in [
            "watch",
            "host",
            "ignored",
            "ignored, watch",
            "watch, then ignored",
        ] {
            let Some(status) = child(name, arg) else {
                let arg = std::env::var("EP9_SIGNAL_CHILD").unwrap();
                let handler: extern "C" fn(i32) = host;
                match &*arg {
                    "host" => drop(action(sig, Some(handler as libc::sighandler_t))),
                    "ignored" | "ignored, watch" => drop(action(sig, Some(libc::SIG_IGN))),
                    _ => {}
                }
                let then = arg == "watch, then ignored";
                let watch =
                    (then || arg.ends_with("watch")).then(|| watch(sig, Arc::new(|_| ())).unwrap());
                if then {
                    // (the host takes the place of the handler of ep9)
                    action(sig, Some(libc::SIG_IGN));
                }
                let all = |a: libc::sigaction| {
                    // SAFETY: the set is a whole one.
                    let blocks = |s| unsafe { libc::sigismember(&raw const a.sa_mask, s) };
                    let blocks = [libc::SIGWINCH, libc::SIGINT].map(blocks);
                    (a.sa_sigaction, a.sa_flags, blocks)
                };
                let before = all(action(sig, None));
                crate::child::prepare();
                let now = all(action(sig, None));
                let right = match watch.is_some() && !then || arg == "host" {
                    true => now == before,
                    false => now.0 == libc::SIG_DFL,
                };
                // (with SIGCHLD ignored the system throws the status of each child away: not after the watch either)
                drop(watch);
                let ignored = action(sig, None).sa_sigaction == libc::SIG_IGN;
                std::process::exit(if right && !ignored { 77 } else { 78 });
            };
            assert_eq!(status.code(), Some(77), "{arg} {status}");
        }
    }

    /// The first child of one thread beside a watch that another one begins: the watch keeps its handler.
    #[test]
    fn the_first_child_beside_a_new_watch() {
        let _one = one();
        let sig = number("SIGCHLD");
        let end = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                while !end.load(Ordering::SeqCst) {
                    never_ignore(sig);
                }
            });
            let mut lost = 0;
            for _ in 0..2_000 {
                let w = watch(sig, Arc::new(|_| ())).unwrap();
                (0..50).for_each(|_| std::hint::spin_loop());
                lost += u32::from(action(sig, None).sa_sigaction == libc::SIG_DFL);
                drop(w);
            }
            end.store(true, Ordering::SeqCst);
            assert_eq!(lost, 0);
        });
    }

    /// A thread that sends `sig` to the calling one until its watcher has seen 500. (On a busy machine many become
    /// one, so it counts what came. With no end in sight, [`child`] ends the process.)
    fn sends_faults(
        sig: i32,
        seen: &Arc<AtomicU32>,
        wait: Duration,
    ) -> std::thread::JoinHandle<()> {
        // SAFETY: the call has no arguments.
        let me = unsafe { libc::pthread_self() } as usize;
        let seen = Arc::clone(seen);
        std::thread::spawn(move || {
            while seen.load(Ordering::SeqCst) < 500 {
                // SAFETY: the thread runs until this one has ended.
                unsafe { libc::pthread_kill(me as libc::pthread_t, sig) };
                std::thread::sleep(wait);
            }
        })
    }

    /// A signal that is sent is an event, also if the thread has a page fault at that moment, which goes well.
    #[test]
    fn a_page_fault_is_no_fault() {
        let name = "unix::a_page_fault_is_no_fault";
        for arg in ["SIGSEGV", "SIGILL"] {
            let Some(status) = child(name, arg) else {
                let sig = number(&std::env::var("EP9_SIGNAL_CHILD").unwrap());
                let seen = Arc::new(AtomicU32::new(0));
                let w = add(&seen, sig, 1);
                let sends = sends_faults(sig, &seen, Duration::from_micros(100));
                // SAFETY: the calls take numbers; the memory is new, and nobody else has it.
                unsafe {
                    while !sends.is_finished() {
                        const LEN: usize = 4 << 20;
                        let rw = libc::PROT_READ | libc::PROT_WRITE;
                        let own = libc::MAP_PRIVATE | libc::MAP_ANON;
                        let p = libc::mmap(std::ptr::null_mut(), LEN, rw, own, -1, 0);
                        assert_ne!(p, libc::MAP_FAILED);
                        for at in (0..LEN).step_by(4096) {
                            p.cast::<u8>().add(at).write_volatile(1);
                        }
                        libc::munmap(p, LEN);
                    }
                }
                drop(w);
                std::process::exit(77);
            };
            assert_eq!(status.code(), Some(77), "{arg} {status}");
        }
    }

    /// The same for a thread that stands at one instruction, right after a page fault, while many signals come: the
    /// place alone does not make a fault.
    #[test]
    fn many_signals_at_one_place_are_no_fault() {
        let name = "unix::many_signals_at_one_place_are_no_fault";
        for arg in ["SIGSEGV", "SIGILL", "SIGFPE"] {
            let Some(status) = child(name, arg) else {
                let sig = number(&std::env::var("EP9_SIGNAL_CHILD").unwrap());
                let seen = Arc::new(AtomicU32::new(0));
                let _w = add(&seen, sig, 1);
                let sends = sends_faults(sig, &seen, Duration::from_micros(20));
                std::thread::spawn(move || {
                    sends.join().unwrap();
                    std::process::exit(77);
                });
                // SAFETY: the calls take numbers; the memory is new, and nobody else has it. The last instruction jumps
                // to itself until the other thread ends the process.
                unsafe {
                    let rw = libc::PROT_READ | libc::PROT_WRITE;
                    let own = libc::MAP_PRIVATE | libc::MAP_ANON;
                    let p = libc::mmap(std::ptr::null_mut(), 4096, rw, own, -1, 0);
                    assert_ne!(p, libc::MAP_FAILED);
                    p.cast::<u8>().write_volatile(1);
                    #[cfg(target_arch = "aarch64")]
                    std::arch::asm!("2: b 2b", options(noreturn));
                    #[cfg(target_arch = "x86_64")]
                    std::arch::asm!("2: jmp 2b", options(noreturn));
                }
            };
            assert_eq!(status.code(), Some(77), "{arg} {status}");
        }
    }

    /// A signal that an instruction causes ends the process also with a watcher: it does not run for ever.
    #[test]
    fn a_real_fault_ends_the_process() {
        let name = "unix::a_real_fault_ends_the_process";
        for (arg, want) in [
            ("memory", &["SIGSEGV", "SIGBUS"][..]),
            ("null", &["SIGSEGV", "SIGBUS"]),
            ("trap", &["SIGTRAP"]),
            // (x86-64 has no such fault: there the load goes well)
            #[cfg(target_arch = "aarch64")]
            ("stack", &["SIGBUS"]),
            ("illegal", &["SIGILL"]),
            // (arm64 gives 0 for it)
            #[cfg(target_arch = "x86_64")]
            ("division", &["SIGFPE"]),
            // (macOS on arm64 gives this one for a float that the program wants to hear of; Linux needs a processor
            // that can do it)
            #[cfg(all(target_arch = "aarch64", target_os = "macos"))]
            ("division", &["SIGILL"]),
        ] {
            let Some(status) = child(name, arg) else {
                let all = ["SIGSEGV", "SIGBUS", "SIGILL", "SIGFPE", "SIGTRAP"].map(number);
                let w = all.map(|n| watch(n, Arc::new(|_| ())).unwrap());
                // (one that is sent is no fault. SIGTRAP is the last one: macOS gives the sender of the others to the next
                // signal that tells its sender)
                all.into_iter().for_each(kill_and_look);
                let arg = std::env::var("EP9_SIGNAL_CHILD").unwrap();
                // SAFETY: none: this child is to end here. Nothing is at the address, and the instruction is the
                // one of a breakpoint.
                unsafe {
                    // (by an instruction of its own: std looks at the address in a debug build)
                    let store = |at: usize| {
                        #[cfg(target_arch = "aarch64")]
                        std::arch::asm!("strb wzr, [{}]", in(reg) at);
                        #[cfg(target_arch = "x86_64")]
                        std::arch::asm!("mov byte ptr [{}], 0", in(reg) at);
                    };
                    match &*arg {
                        "memory" => store(64),
                        "null" => store(0),
                        // The place of the stack is no multiple of 16. (It is put back, but nothing gets there.)
                        #[cfg(target_arch = "aarch64")]
                        "stack" => std::arch::asm!(
                            "sub sp, sp, #8",
                            "ldr {x}, [sp]",
                            "add sp, sp, #8",
                            x = out(reg) _,
                        ),
                        #[cfg(target_arch = "aarch64")]
                        "illegal" => std::arch::asm!("udf #0"),
                        #[cfg(target_arch = "x86_64")]
                        "illegal" => std::arch::asm!("ud2"),
                        #[cfg(target_arch = "x86_64")]
                        "division" => std::arch::asm!(
                            "div {zero:e}",
                            zero = in(reg) 0,
                            inout("eax") 1 => _,
                            inout("edx") 0 => _,
                        ),
                        // (the bit of the control register of the floats for a division by 0)
                        #[cfg(target_arch = "aarch64")]
                        "division" => std::arch::asm!(
                            "msr fpcr, {traps}",
                            "fdiv {x:d}, {one:d}, {zero:d}",
                            traps = in(reg) 1u64 << 9,
                            x = out(vreg) _,
                            one = in(vreg) 1f64,
                            zero = in(vreg) 0f64,
                        ),
                        _ => {}
                    }
                    #[cfg(target_arch = "aarch64")]
                    std::arch::asm!("brk #1");
                    #[cfg(target_arch = "x86_64")]
                    std::arch::asm!("int3");
                }
                drop(w);
                std::process::exit(77);
            };
            let got = SIGNALS.iter().find(|s| Some(s.1) == status.signal());
            assert!(got.is_some_and(|s| want.contains(&s.0)), "{arg} {status}");
        }
    }
}

//! Times the starts of programs against each other: one process for each start, in turn.
//!
//! ```text
//! rustc -O tools/bench/startup/starts.rs -o starts
//! starts <cases file> <rounds> [cold] [raw]    a table on stdout, one line for each case
//! ```
//!
//! A line of the cases file has parts with a tab between them: `name`, `base name` (the case that this
//! one is divided by; `-`: none), `run` or `serve`, then the command. `run` measures from the start
//! of the process to its end. `serve` replaces `{port}` in the command by a free port and measures from
//! the start of the process to the first byte of the answer to `GET /`; then it ends the process.
//!
//! Each round starts every case once; round r begins with case r mod n, and every second round runs in
//! the other direction. `cold` empties the file cache of the system before each start (Linux and macOS:
//! `sudo` with no question; Windows: an administrator). Standard output of a program goes nowhere; an
//! exit status other than 0 stops the table.
//!
//! `raw` prints the wall times in place of the table: one line for each case, its name and then the
//! milliseconds of each round, with a tab between them (`g13.mjs` reads this form).
//!
//! The columns are medians: wall time, user and system time, page faults (with no read from the disk,
//! and with one), the largest resident memory. The ratio is the median of the ratios of each round, with
//! its 95% interval.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default)]
struct Use {
    wall: f64,
    user: f64,
    sys: f64,
    minor: f64,
    major: f64,
    rss: f64,
}

struct Case {
    name: String,
    base: String,
    serve: bool,
    cmd: Vec<String>,
    runs: Vec<Use>,
}

#[cfg(unix)]
mod os {
    use super::Use;
    use std::process::Child;

    #[repr(C)]
    #[derive(Default)]
    struct TimeVal {
        sec: i64,
        // Linux: 64 bits. macOS: 32 bits and 32 bits of padding (little endian, padding 0).
        usec: i64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct RUsage {
        user: TimeVal,
        sys: TimeVal,
        maxrss: i64,
        ixrss: i64,
        idrss: i64,
        isrss: i64,
        minflt: i64,
        majflt: i64,
        rest: [i64; 8],
    }

    unsafe extern "C" {
        fn wait4(pid: i32, status: *mut i32, options: i32, usage: *mut RUsage) -> i32;
    }

    pub fn wait(child: &mut Child) -> (i32, Use) {
        let mut status = 0;
        let mut u = RUsage::default();
        // SAFETY: the pid is a child of this process that nobody waited for; both pointers are live.
        while unsafe { wait4(child.id() as i32, &mut status, 0, &mut u) } < 0 {}
        let ms = |t: &TimeVal| t.sec as f64 * 1e3 + (t.usec & 0xffff_ffff) as f64 / 1e3;
        let kib = if cfg!(target_os = "macos") {
            1024.0
        } else {
            1.0
        };
        let used = Use {
            wall: 0.0,
            user: ms(&u.user),
            sys: ms(&u.sys),
            minor: u.minflt as f64,
            major: u.majflt as f64,
            rss: u.maxrss as f64 / kib / 1024.0,
        };
        (status, used)
    }

    pub fn empty_file_cache() {
        let cmd: &[&str] = if cfg!(target_os = "macos") {
            &["-n", "purge"]
        } else {
            &["-n", "sh", "-c", "sync; echo 3 > /proc/sys/vm/drop_caches"]
        };
        let ok = std::process::Command::new("sudo").args(cmd).status();
        assert!(ok.is_ok_and(|s| s.success()), "the file cache");
    }
}

#[cfg(windows)]
mod os {
    use super::Use;
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        faults: u32,
        peak_working_set: usize,
        rest: [usize; 7],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetProcessTimes(
            h: *mut c_void,
            c: *mut u64,
            e: *mut u64,
            k: *mut u64,
            u: *mut u64,
        ) -> i32;
        fn K32GetProcessMemoryInfo(h: *mut c_void, c: *mut Counters, cb: u32) -> i32;
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlAdjustPrivilege(privilege: u32, on: u8, thread: u8, old: *mut u8) -> i32;
        fn NtSetSystemInformation(class: u32, info: *mut c_void, len: u32) -> i32;
    }

    pub fn wait(child: &mut Child) -> (i32, Use) {
        let status = child.wait().expect("the process ends").code().unwrap_or(-1);
        let h = child.as_raw_handle().cast::<c_void>();
        let (mut c, mut e, mut k, mut u) = (0, 0, 0, 0);
        let mut m = Counters::default();
        m.cb = size_of::<Counters>() as u32;
        // SAFETY: the handle lives as long as `child`; every pointer is a live local.
        unsafe {
            GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u);
            K32GetProcessMemoryInfo(h, &mut m, m.cb);
        }
        let used = Use {
            wall: 0.0,
            user: u as f64 / 1e4,
            sys: k as f64 / 1e4,
            minor: f64::from(m.faults),
            major: 0.0,
            rss: m.peak_working_set as f64 / 1024.0 / 1024.0,
        };
        (status, used)
    }

    pub fn empty_file_cache() {
        // SeProfileSingleProcessPrivilege; SystemMemoryListInformation: first the modified pages go to
        // the disk (3), then the standby list goes (4).
        let mut old = 0;
        // SAFETY: the documented forms of both calls, with live locals.
        unsafe {
            RtlAdjustPrivilege(13, 1, 0, &mut old);
            for what in [3u32, 4] {
                let mut what = what;
                let s = NtSetSystemInformation(80, (&raw mut what).cast(), 4);
                assert!(s >= 0, "the file cache: status {s:x}");
            }
        }
    }
}

/// The time to the first byte of the answer to `GET /` on `port`.
fn first_answer(child: &mut Child, port: u16, start: Instant) -> f64 {
    let to = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    loop {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "no answer in 60 s"
        );
        if let Some(s) = child.try_wait().expect("the state of the server") {
            panic!("the server ended: {s}");
        }
        // Windows tries a closed port again for 2 s, so the limit is short: it is the step of the time.
        if let Ok(mut s) = TcpStream::connect_timeout(&to, Duration::from_millis(1)) {
            let _ = s.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
            let mut b = [0; 12];
            if s.read_exact(&mut b).is_ok() {
                let ms = start.elapsed().as_secs_f64() * 1e3;
                assert_eq!(&b, b"HTTP/1.1 200");
                return ms;
            }
        }
        std::thread::sleep(Duration::from_micros(100));
    }
}

fn start(case: &Case) -> Use {
    let port = if case.serve {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a free port");
        l.local_addr().expect("its address").port()
    } else {
        0
    };
    let args: Vec<String> = case.cmd[1..]
        .iter()
        .map(|a| a.replace("{port}", &port.to_string()))
        .collect();
    let mut cmd = Command::new(&case.cmd[0]);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    let t = Instant::now();
    let mut child = cmd
        .spawn()
        .unwrap_or_else(|e| panic!("{}: {e}", case.cmd[0]));
    if case.serve {
        let wall = first_answer(&mut child, port, t);
        let _ = child.kill();
        let (_, u) = os::wait(&mut child);
        return Use { wall, ..u };
    }
    let (status, u) = os::wait(&mut child);
    let wall = t.elapsed().as_secs_f64() * 1e3;
    assert_eq!(status, 0, "{}: exit status", case.name);
    Use { wall, ..u }
}

fn sorted(mut v: Vec<f64>) -> Vec<f64> {
    v.sort_by(f64::total_cmp);
    v
}

fn median(v: Vec<f64>) -> f64 {
    let v = sorted(v);
    let m = v.len() / 2;
    if v.len() % 2 == 1 {
        v[m]
    } else {
        (v[m - 1] + v[m]) / 2.0
    }
}

/// The median and its 95% interval (order statistics, the normal form of the binomial).
fn interval(v: Vec<f64>) -> (f64, f64, f64) {
    let n = v.len() as f64;
    let v = sorted(v);
    let k = ((n - 1.96 * n.sqrt()) / 2.0).floor().max(0.0) as usize;
    (median(v.clone()), v[k], v[v.len() - 1 - k])
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, file, rounds, rest @ ..] = args.as_slice() else {
        eprintln!("usage: starts <cases file> <rounds> [cold] [raw]");
        std::process::exit(2);
    };
    let rounds: usize = rounds.parse().expect("the number of rounds");
    let word = |w: &str| rest.iter().any(|a| a == w);
    let (cold, raw) = (word("cold"), word("raw"));
    let text = std::fs::read_to_string(file).expect("the cases file");
    let mut cases: Vec<Case> = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let p: Vec<String> = l.split('\t').map(str::to_string).collect();
            assert!(p.len() >= 4, "a line of the cases file: {l}");
            Case {
                name: p[0].clone(),
                base: p[1].clone(),
                serve: p[2] == "serve",
                cmd: p[3..].to_vec(),
                runs: Vec::new(),
            }
        })
        .collect();
    let n = cases.len();
    if !cold {
        for c in &cases {
            for _ in 0..3 {
                start(c);
            }
        }
    }
    for r in 0..rounds {
        for i in 0..n {
            let at = if r % 2 == 0 {
                (r + i) % n
            } else {
                (r + n - i) % n
            };
            if cold {
                os::empty_file_cache();
            }
            let u = start(&cases[at]);
            cases[at].runs.push(u);
        }
    }
    if raw {
        for c in &cases {
            let ms: Vec<String> = c.runs.iter().map(|u| format!("{:.4}", u.wall)).collect();
            println!("{}\t{}", c.name, ms.join("\t"));
        }
        return;
    }
    println!(
        "{:<22}{:>9}{:>9}{:>9}{:>9}{:>8}{:>8}{:>9}  ratio to its base (95%)",
        "case", "wall ms", "min ms", "user ms", "sys ms", "faults", "reads", "RSS MiB"
    );
    for c in &cases {
        let of = |f: fn(&Use) -> f64| c.runs.iter().map(f).collect::<Vec<f64>>();
        let mut line = format!(
            "{:<22}{:>9.2}{:>9.2}{:>9.2}{:>9.2}{:>8.0}{:>8.0}{:>9.2}",
            c.name,
            median(of(|u| u.wall)),
            sorted(of(|u| u.wall))[0],
            median(of(|u| u.user)),
            median(of(|u| u.sys)),
            median(of(|u| u.minor)),
            median(of(|u| u.major)),
            median(of(|u| u.rss)),
        );
        if let Some(b) = cases.iter().find(|b| b.name == c.base) {
            let ratios = c.runs.iter().zip(&b.runs).map(|(a, b)| a.wall / b.wall);
            let (m, lo, hi) = interval(ratios.collect());
            line += &format!("  {m:.3} ({lo:.3} to {hi:.3}) of {}", b.name);
        }
        println!("{line}");
    }
}

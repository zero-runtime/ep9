//! The round-trip read harness of the CALL car (the plan's section 7; the Spike B protocol,
//! `docs/measurements/2026-10-22-spike-b-protocol.md`). The orchestrator times it; the lane
//! runs it only untimed (`n=1000`: the results are equal across the arms).
//!
//! ```text
//! cargo run -p ep9_tier --release --example t1_round_trip -- arm=t0|r|k kernel=id|drive n=<N> [limit=<s>]
//!   arm t0     T0 only (no hook)
//!   arm r      T1 form N (the hook of tests/common/t1.rs, the default dispatch)
//!   arm k      T1 form T (Control::Threaded, Dispatch::Sibling; refused on Windows: form N there)
//!   kernel id     drive(n) calls id(i) n times:  s = (s + id(i)) | 0
//!   kernel drive  the same loop with no call:    s = (s + i) | 0
//!   limit      the time guard in seconds (default 600): after it the process exits with 124
//! prints one line: <arm> <kernel> <n> <ns> <result>
//! ```
//!
//! The per-call time is `(t_id - t_drive) / n`. The run warms up first (2 calls of `drive`:
//! the first call of each function is its offer), then times one call of `drive(n)`. Arms r
//! and k check after the warm-up that the hook gave code to each called function (`drive`,
//! and `id` for kernel id) and print the form to stderr; the run checks its result. Each check
//! that fails exits with code 3 and prints no data line, so a read never times T0 code under
//! the label of a T1 arm.

#[cfg(feature = "jit")]
#[allow(dead_code)]
#[path = "../tests/common/t1.rs"]
mod t1;

#[cfg(feature = "jit")]
fn main() {
    use ep9_baseline::Control;
    use ep9_vm::Dispatch;

    let (mut arm, mut kernel, mut n) = (String::from("k"), String::from("id"), 1000u32);
    let mut limit = 600u64;
    for a in std::env::args().skip(1) {
        if let Some(v) = a.strip_prefix("arm=") {
            arm = v.to_owned();
        } else if let Some(v) = a.strip_prefix("kernel=") {
            kernel = v.to_owned();
        } else if let Some(v) = a.strip_prefix("n=") {
            n = v.parse().expect("n=<N>: a u32");
        } else if let Some(v) = a.strip_prefix("limit=") {
            limit = v.parse().expect("limit=<s>: a u64");
        } else {
            panic!("usage: t1_round_trip arm=t0|r|k kernel=id|drive n=<N> [limit=<s>] (not {a:?})");
        }
    }
    // The time guard: the VM queue has no job time limit.
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(limit));
        eprintln!("t1_round_trip: time guard: no result after {limit} s");
        std::process::exit(124);
    });
    /// A failed check: the message, then exit code 3 (no data line).
    fn fail(msg: String) -> ! {
        eprintln!("t1_round_trip: {msg}");
        std::process::exit(3);
    }
    let body = match kernel.as_str() {
        "id" => "s = (s + id(i)) | 0",
        "drive" => "s = (s + i) | 0",
        k => panic!("kernel {k:?}: id or drive"),
    };
    let mut iso = match arm.as_str() {
        "t0" => {
            t1::plan(None);
            t1::t0_isolate()
        }
        "r" => {
            t1::plan(Some(t1::Plan::default()));
            t1::isolate()
        }
        "k" => {
            if t1::control_here(Control::Threaded) != Control::Threaded {
                fail("arm k: this host makes form N, not form T".to_owned());
            }
            t1::plan(Some(t1::Plan {
                control: Control::Threaded,
                ..t1::Plan::default()
            }));
            t1::isolate_with(Dispatch::Sibling)
        }
        a => panic!("arm {a:?}: t0, r or k"),
    };
    let defs = format!(
        "function id(x) {{ return x; }}
         function drive(n) {{ let s = 0; for (let i = 0; i < n; i++) {body}; return s; }}
         drive(2); drive(2);"
    );
    t1::run(&mut iso, &defs).expect("the warm-up runs");
    if arm != "t0" {
        // Each called function got code (the script itself is function 0).
        let offers: Vec<_> = t1::seen()
            .into_iter()
            .filter(|s| s.function_id != 0)
            .collect();
        let need = if kernel == "id" { 2 } else { 1 };
        let code = offers.iter().filter(|s| s.result.is_ok()).count();
        if code < need || code != offers.len() {
            fail(format!(
                "arm {arm}: {code} of {} offers got code, {need} needed: {offers:?}",
                offers.len()
            ));
        }
        let form = if arm == "k" { "form T" } else { "form N" };
        eprintln!("t1_round_trip: arm {arm}: {form} code for {code} functions");
    }
    let call = format!("drive({n});");
    let t = std::time::Instant::now();
    let r = t1::run(&mut iso, &call);
    let ns = t.elapsed().as_nanos();
    t1::plan(None);
    // The loop sums 0 .. n-1 modulo 2^32 (`| 0` keeps an int32): the result as T0 gives it.
    let want = (u64::from(n) * u64::from(n.saturating_sub(1)) / 2) as u32 as i32;
    let r = match r {
        Ok(Some(v)) if v == want => v.to_string(),
        other => fail(format!("arm {arm}: drive({n}) gave {other:?}, not {want}")),
    };
    println!("{arm} {kernel} {n} {ns} {r}");
}

#[cfg(not(feature = "jit"))]
fn main() {
    eprintln!("t1_round_trip needs the jit feature");
}

//! The round-trip read harness of the CALL car (the plan's section 7; the Spike B protocol,
//! `docs/measurements/2026-10-22-spike-b-protocol.md`). The orchestrator times it; the lane
//! runs it only untimed (`n=1000`: the results are equal across the arms).
//!
//! ```text
//! cargo run -p ep9_tier --release --example t1_round_trip -- arm=t0|r|k kernel=id|drive n=<N>
//!   arm t0     T0 only (no hook)
//!   arm r      T1 form N (the hook of tests/common/t1.rs, the default dispatch)
//!   arm k      T1 form T (Control::Threaded, Dispatch::Sibling; form N on Windows)
//!   kernel id     drive(n) calls id(i) n times:  s = (s + id(i)) | 0
//!   kernel drive  the same loop with no call:    s = (s + i) | 0
//! prints one line: <arm> <kernel> <n> <ns> <result>
//! ```
//!
//! The per-call time is `(t_id - t_drive) / n`. The run warms up first (2 calls of `drive`:
//! the first call of each function is its offer), then times one call of `drive(n)`.

#[cfg(feature = "jit")]
#[allow(dead_code)]
#[path = "../tests/common/t1.rs"]
mod t1;

#[cfg(feature = "jit")]
fn main() {
    use ep9_baseline::Control;
    use ep9_vm::Dispatch;

    let (mut arm, mut kernel, mut n) = (String::from("k"), String::from("id"), 1000u32);
    for a in std::env::args().skip(1) {
        if let Some(v) = a.strip_prefix("arm=") {
            arm = v.to_owned();
        } else if let Some(v) = a.strip_prefix("kernel=") {
            kernel = v.to_owned();
        } else if let Some(v) = a.strip_prefix("n=") {
            n = v.parse().expect("n=<N>: a u32");
        } else {
            panic!("usage: t1_round_trip arm=t0|r|k kernel=id|drive n=<N> (not {a:?})");
        }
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
    let call = format!("drive({n});");
    let t = std::time::Instant::now();
    let r = t1::run(&mut iso, &call);
    let ns = t.elapsed().as_nanos();
    t1::plan(None);
    let r = match r {
        Ok(Some(v)) => v.to_string(),
        other => format!("{other:?}"),
    };
    println!("{arm} {kernel} {n} {ns} {r}");
}

#[cfg(not(feature = "jit"))]
fn main() {
    eprintln!("t1_round_trip needs the jit feature");
}

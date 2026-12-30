//! With a maximum that a host set for the memory outside of the GC heap, a large pattern still
//! compiles (also when the cap is lowered mid-compile), and idle RegExp arenas consume none of
//! that budget. (A test of its own process: the maximum holds for all threads.)

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ep9_mem::{Blocks, Limits, set_limits, stats, trim};
use ep9_rx1::{Flags, Outcome, Regex, Scratch, Subject};

fn compile_and_match(source: &[u16]) -> Vec<Option<(usize, usize)>> {
    let regex = Regex::new(source, Flags::empty()).expect("the pattern is good");
    let mut spans = Vec::new();
    for subject in [
        Subject::Latin1(b"xx w12"),
        Subject::Utf16(&[0x6F22, 0x77, 0x33]),
    ] {
        let found = regex.exec(subject, 0, &mut spans, &mut Scratch::default(), &mut || {
            false
        });
        assert_eq!(found, Outcome::Match);
    }
    spans
}

#[test]
fn a_large_pattern_compiles_with_a_maximum() {
    let count = if cfg!(miri) { 300 } else { 40_000 };
    let source: String = (0..count).map(|i| format!("w{i:x}|")).collect();
    let source: Vec<u16> = source.encode_utf16().chain([b'!'.into()]).collect();
    let want = compile_and_match(&source);

    // A warmed idle worker thread must not consume a newly installed 64 KiB host budget.
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let worker_source = source.clone();
    let idle_worker = std::thread::spawn(move || {
        let _ = compile_and_match(&worker_source);
        ready_tx.send(()).unwrap();
        done_rx.recv().unwrap();
    });
    ready_rx.recv().unwrap();

    set_limits(Limits {
        keep_bytes: 0,
        max_bytes: 64 << 10,
        ..Limits::new()
    });
    trim(0);
    let mut budgeted = Vec::<u8, _>::new_in(Blocks);
    assert!(
        budgeted.try_reserve_exact(64 << 10).is_ok(),
        "idle RegExp arenas consumed the 64 KiB host budget"
    );
    drop(budgeted);

    let before = stats().in_use;
    assert_eq!(compile_and_match(&source), want);
    assert_eq!(stats().in_use, before);

    // Zero cap still compiles cleanly.
    set_limits(Limits {
        keep_bytes: 0,
        max_bytes: 0,
        ..Limits::new()
    });
    assert_eq!(compile_and_match(&source), want);
    assert_eq!(stats().in_use, before);

    done_tx.send(()).unwrap();
    idle_worker.join().unwrap();

    // Lowering the host cap while another thread is actively compiling must never abort.
    if !cfg!(miri) {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_toggle = Arc::clone(&stop);
        let toggler = std::thread::spawn(move || {
            let caps = [usize::MAX, 0, 64 << 10, 1 << 20];
            let mut i = 0usize;
            while !stop_toggle.load(Ordering::Relaxed) {
                set_limits(Limits {
                    keep_bytes: 0,
                    max_bytes: caps[i % caps.len()],
                    ..Limits::new()
                });
                i = i.wrapping_add(1);
                std::thread::yield_now();
            }
        });
        for _ in 0..8 {
            assert_eq!(compile_and_match(&source), want);
        }
        stop.store(true, Ordering::Relaxed);
        toggler.join().unwrap();
    }

    set_limits(Limits::new());
    assert_eq!(compile_and_match(&source), want);
}

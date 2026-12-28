//! A thread test for `Kept`: 8 threads allocate, hand over and free 10 million blocks. Then nothing is in use.
//! In a process of its own, because the numbers are for the whole process.

use std::cell::RefCell;
use std::sync::Mutex;

use ep9_mem::{KVec, kvec_from, stats, trim, trim_bytes, trim_unused};

const BLOCKS: usize = if cfg!(miri) { 4_000 } else { 10_000_000 };

/// Serializes process-wide stats assertions across tests in this binary.
static SERIAL: Mutex<()> = Mutex::new(());

#[test]
fn threads() {
    let _guard = SERIAL.lock().unwrap();
    let table: [Mutex<Vec<KVec<u32>>>; 8] = Default::default();
    let before = stats().kept_in_use;
    std::thread::scope(|s| {
        let threads = [0, 1, 2, 3, 4, 5, 6, 7].map(|t| {
            let table = &table;
            s.spawn(move || {
                let mut own = Vec::new();
                for i in 0..BLOCKS / 8 {
                    let n = i % 40 + 1;
                    let mut v = ep9_mem::kvec();
                    v.resize(n, i as u32);
                    own.push(v);
                    if own.len() == 100 {
                        let to = &table[(t + i / 100) % 8];
                        let got =
                            std::mem::replace(&mut *to.lock().unwrap(), std::mem::take(&mut own));
                        for v in got {
                            assert!(v.len() == v[0] as usize % 40 + 1 && v[0] == v[v.len() - 1]);
                        }
                    }
                }
            })
        });
        // The scope does not wait for the end of the thread-local values, which count the last bytes. A join does.
        threads.into_iter().for_each(|t| t.join().unwrap());
    });
    assert!(stats().kept_in_use > before);
    drop(table);
    assert_eq!(stats().kept_in_use, before);
    drop_only_threads();
}

/// Drop-only and shrink-only threads that never allocate through `Kept` must publish their decrements directly
/// instead of discarding them on thread exit.
fn drop_only_threads() {
    let before = stats().kept_in_use;
    let big_len = if cfg!(miri) { 4 << 10 } else { 600 << 10 };
    let (small, mut shrink_small, big) = std::thread::spawn(move || {
        let mut small = Vec::new();
        for i in 0..10u8 {
            let mut v = ep9_mem::kvec();
            v.resize(256, i);
            small.push(v);
        }
        let mut shrink_small = ep9_mem::kvec();
        shrink_small.resize(512, 9u8);
        let mut big = ep9_mem::kvec();
        big.resize(big_len, 3u8);
        (small, shrink_small, big)
    })
    .join()
    .unwrap();
    assert!(stats().kept_in_use >= before + 10 * 256 + 512 + big_len);

    // 10 short-lived drop-only threads, each dropping a small (< 64 KiB) block.
    for v in small {
        std::thread::spawn(move || drop(v)).join().unwrap();
    }
    // A short-lived thread that shrinks a slab block in place and drops it without allocating via `Kept`.
    std::thread::spawn(move || {
        shrink_small.truncate(64);
        shrink_small.shrink_to_fit();
        drop(shrink_small);
    })
    .join()
    .unwrap();
    // A short-lived thread that shrinks a standalone block in place and drops it without allocating via `Kept`.
    std::thread::spawn(move || {
        let mut big = big;
        big.truncate(big_len - (big_len / 10));
        big.shrink_to_fit();
        drop(big);
    })
    .join()
    .unwrap();

    let after = stats();
    assert_eq!(after.kept_in_use, before);
    assert_eq!(after.kept_slabs, 0);
}

#[test]
fn drop_only_threads_and_tls_teardown() {
    let _guard = SERIAL.lock().unwrap();
    let before = (stats().kept_in_use, stats().kept_slabs);
    let rounds = if cfg!(miri) { 4 } else { 20 };
    for _ in 0..rounds {
        let v = std::thread::spawn(|| kvec_from(&[42u8; 4096]))
            .join()
            .unwrap();
        // A thread that never allocated from `Kept` drops the block and exits.
        std::thread::spawn(move || drop(v)).join().unwrap();
    }
    assert_eq!((stats().kept_in_use, stats().kept_slabs), before);

    // A drop-only thread holding a `KVec` in a thread-local variable.
    let v = std::thread::spawn(|| kvec_from(&[7u8; 1024]))
        .join()
        .unwrap();
    std::thread::spawn(move || {
        thread_local! {
            static HOLD: RefCell<Option<KVec<u8>>> = const { RefCell::new(None) };
        }
        HOLD.with(|h| *h.borrow_mut() = Some(v));
    })
    .join()
    .unwrap();
    assert_eq!((stats().kept_in_use, stats().kept_slabs), before);

    // A thread that drops and allocates in a TLS destructor after `Kept`'s own TLS destructor runs.
    std::thread::spawn(|| {
        struct Late(Option<KVec<u8>>);
        impl Drop for Late {
            fn drop(&mut self) {
                self.0.take();
                let mut v = kvec_from(&[9u8; 512]);
                v.push(10);
                drop(v);
            }
        }
        thread_local! {
            static FIRST: RefCell<Option<Late>> = const { RefCell::new(None) };
        }
        FIRST.with(|f| *f.borrow_mut() = Some(Late(None)));
        let v = kvec_from(&[3u8; 2048]);
        FIRST.with(|f| f.borrow_mut().as_mut().unwrap().0 = Some(v));
    })
    .join()
    .unwrap();
    assert_eq!((stats().kept_in_use, stats().kept_slabs), before);
}

#[test]
fn trim_bytes_counts_empty_kept_slab() {
    if cfg!(any(miri, feature = "check")) {
        return;
    }
    let _guard = SERIAL.lock().unwrap();
    let (tb, slabs_after) = std::thread::spawn(|| {
        let mut hold = Vec::new();
        for _ in 0..200 {
            hold.push(kvec_from(&[1u8; 8000]));
        }
        for v in hold {
            drop(v);
        }
        let _ = trim_unused();
        let _ = trim_unused();
        let tb = trim_bytes();
        let _ = trim(0);
        (tb, stats().kept_slabs)
    })
    .join()
    .unwrap();
    assert!(tb >= 2 << 20, "expected trim_bytes >= 2 MiB, got {tb}");
    assert_eq!(slabs_after, 0);
}

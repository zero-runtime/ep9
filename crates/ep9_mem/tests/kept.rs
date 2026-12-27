//! A thread test for `Kept`: 8 threads allocate, hand over and free 10 million blocks. Then nothing is in use.
//! In a process of its own, because the numbers are for the whole process.

use std::sync::Mutex;

use ep9_mem::{KVec, stats};

const BLOCKS: usize = if cfg!(miri) { 4_000 } else { 10_000_000 };

#[test]
fn threads() {
    let table: [Mutex<Vec<KVec<u32>>>; 8] = Default::default();
    let before = stats().kept_in_use;
    std::thread::scope(|s| {
        for t in 0..8 {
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
            });
        }
    });
    assert!(stats().kept_in_use > before);
    drop(table);
    assert_eq!(stats().kept_in_use, before);
}

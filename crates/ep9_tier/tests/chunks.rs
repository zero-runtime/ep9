//! The code of 1 isolate grows by chunks (T1 S6 head 3b; `IsolateTier::reserve`): an object goes
//! to the first chunk with room, a new chunk comes only when none has it, the limit is
//! `CODE_MAX`, and a refusal takes no chunk. This binary has 1 test, so no other test takes or
//! gives back pages of the process range while it counts them.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

mod common;

use std::io::ErrorKind;

use common::const_stub;
use ep9_platform::CodeRange;
use ep9_tier::{CHUNK_LEN, CODE_MAX, IsolateTier};

#[test]
fn the_code_of_an_isolate_grows_by_chunks() {
    let range = CodeRange::process().expect("the process code range");
    let before = range.free_bytes();
    let unwind = const_stub(1).unwind;
    let mut tier = IsolateTier::new().expect("the first chunk");
    let take = |tier: &mut IsolateTier, len: usize| {
        let at = tier.reserve(len, unwind.clone()).map(|r| r.addr());
        let in_chunk = |at| {
            tier.spaces()
                .iter()
                .position(|s| s.chunk_range().contains(&at))
        };
        at.map(|at| in_chunk(at).expect("in a chunk of the isolate"))
            .map_err(|e| e.kind())
    };
    let taken = |chunks: usize| assert_eq!(range.free_bytes(), before - chunks * CHUNK_LEN);
    // Longer than a chunk: refused, and no chunk is taken for it.
    assert_eq!(take(&mut tier, CHUNK_LEN + 1), Err(ErrorKind::OutOfMemory));
    assert_eq!(take(&mut tier, 0), Err(ErrorKind::InvalidInput));
    taken(1);
    // 1 object of more than half a chunk in each chunk; then the next one is refused.
    let (most, big) = (CODE_MAX / CHUNK_LEN, CHUNK_LEN / 2 + 64);
    assert!(most > 1);
    for i in 0..most {
        assert_eq!(take(&mut tier, big), Ok(i));
        taken(i + 1);
    }
    assert_eq!(take(&mut tier, big), Err(ErrorKind::OutOfMemory));
    // The first chunk has room for a small one.
    assert_eq!(take(&mut tier, 64), Ok(0));
    taken(most);
    drop(tier);
    taken(0);
    // With no chunk left in the process range, a full isolate gets a refusal, and a later call
    // tries again.
    let mut tier = IsolateTier::new().expect("the first chunk");
    assert_eq!(take(&mut tier, big), Ok(0));
    let rest: Vec<_> = std::iter::from_fn(|| range.alloc(CHUNK_LEN).ok()).collect();
    assert_eq!(take(&mut tier, big), Err(ErrorKind::OutOfMemory));
    assert_eq!(tier.spaces().len(), 1);
    drop(rest);
    assert_eq!(take(&mut tier, big), Ok(1));
}

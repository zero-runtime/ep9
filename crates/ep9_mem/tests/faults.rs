//! What a debug build finds: a use of a block after its free, a use behind its end, and a second free. Each case
//! runs in a child process, which has to die at that place.
#![cfg(not(any(miri, feature = "check")))]

use std::alloc::{Allocator, Layout};
use std::ptr::NonNull;

use ep9_mem::{Arena, Blocks, HugeBlocks};

const CASE: &str = "EP9_MEM_FAULT_CASE";

fn layout(kib: usize) -> Layout {
    Layout::from_size_align(kib << 10, 16).unwrap()
}

/// A block that was freed just now.
fn freed(a: impl Allocator, layout: Layout) -> NonNull<u8> {
    let block = a.allocate(layout).unwrap().cast::<u8>();
    // SAFETY: the block has these bytes; it is freed once. The cases use it later on purpose.
    unsafe {
        block.write_bytes(1, layout.size());
        a.deallocate(block, layout);
    }
    block
}

fn read(ptr: NonNull<u8>, at: usize) {
    eprintln!("child: before the read");
    // SAFETY: not safe on purpose: the byte has no access, so the process dies here.
    let byte = unsafe { ptr.add(at).read_volatile() };
    eprintln!("child: read {byte:#x}");
}

/// Run in a child process by the tests below.
#[test]
fn child() {
    match std::env::var(CASE).as_deref() {
        Ok("small block") => read(freed(Blocks, layout(64)), 0),
        Ok("small block, last byte") => read(freed(Blocks, layout(100)), (100 << 10) - 1),
        Ok("huge block") => read(freed(HugeBlocks, layout(3 << 10)), 2 << 20),
        Ok("own range") => read(freed(Blocks, layout(65 << 10)), 1 << 20),
        Ok("chunk of an arena") => {
            let mut arena = Arena::new();
            // More than the first chunk has: the last block is in the second one.
            let blocks = [(); 20].map(|()| (&arena).allocate(layout(4)).unwrap());
            arena.reset();
            read(blocks[19].cast(), 0);
        }
        Ok("large block of an arena") => {
            let arena = Arena::new();
            read(freed(&arena, layout(100)), 0);
        }
        Ok("behind a small block") => {
            let block = Blocks.allocate(layout(256)).unwrap();
            read(block.cast(), 256 << 10);
        }
        Ok("a second free") => {
            let block = freed(Blocks, layout(64));
            eprintln!("child: before the read");
            // SAFETY: not safe on purpose: the pool ends the process.
            unsafe { Blocks.deallocate(block, layout(64)) };
            eprintln!("child: read");
        }
        Ok(other) => panic!("no case {other}"),
        Err(_) => {}
    }
}

/// The status of the child and what it wrote.
fn run(case: &str) -> (std::process::ExitStatus, String) {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["child", "--exact", "--nocapture", "--test-threads=1"])
        .env(CASE, case)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(text.contains("child: before the read"), "{case}: {text}");
    assert!(!text.contains("child: read"), "{case}: {text}");
    (out.status, text)
}

fn assert_fault(case: &str) {
    let (status, _) = run(case);
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        let signal = status.signal();
        let fault = [Some(libc::SIGSEGV), Some(libc::SIGBUS)].contains(&signal);
        assert!(fault, "{case}: {status:?}");
    }
    #[cfg(windows)]
    assert_eq!(status.code(), Some(0xC000_0005_u32 as i32), "{case}");
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "a release build keeps freed blocks open"
)]
fn a_freed_block_has_no_access() {
    for case in [
        "small block",
        "small block, last byte",
        "huge block",
        "chunk of an arena",
        "large block of an arena",
    ] {
        assert_fault(case);
    }
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "a release build has no unit behind a block"
)]
fn no_access_behind_a_small_block() {
    assert_fault("behind a small block");
}

/// In every build: the range is gone.
#[test]
fn a_freed_range_is_gone() {
    assert_fault("own range");
}

/// In every build.
#[test]
fn a_second_free_ends_the_process() {
    let (status, text) = run("a second free");
    assert!(!status.success());
    assert!(text.contains("ep9_mem: a block was freed"), "{text}");
}

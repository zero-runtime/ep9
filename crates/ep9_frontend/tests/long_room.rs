//! An eval text of 64 to 256 KB takes its memory in huge pages (`buffers.rs`, `long_room`), on Linux with
//! glibc. One test in a process of its own: only the first thread with such a text gets the room.
//!
//! ```text
//! cargo test -p ep9_frontend --test long_room -- --nocapture
//! ```
#![cfg(all(target_os = "linux", target_env = "gnu"))]

use ep9_bytecode::EvalContext;
use ep9_frontend::{CompileOptions, LazyCompiled, LazyMode, compile_eval_lazy};
use ep9_platform::va::HUGE_PAGE;

/// A library of small functions, of `bytes` bytes or a little more.
fn library(bytes: usize) -> String {
    let mut text = String::from("(function () { var lib = {};\n");
    for i in 0.. {
        if text.len() >= bytes {
            break;
        }
        text.push_str(&format!(
            "lib.f{i} = function (a, b) {{ var c = a * {i} + b; for (var i = 0; i < 3; i++) c += i; return [c, \"s{i}\"]; }};\n"
        ));
    }
    text + "return lib; })()"
}

fn compile(text: &str) -> LazyCompiled {
    let context = EvalContext::default();
    compile_eval_lazy(text, &context, CompileOptions::default(), LazyMode::Auto).unwrap()
}

/// The bytes of the mappings with an advice for huge pages, and of the huge pages in them.
fn advised() -> (usize, usize) {
    let kib = |line: &str| line.split_whitespace().nth(1)?.parse::<usize>().ok();
    let (mut all, mut huge, mut now) = (0, 0, (0, 0));
    for line in std::fs::read_to_string("/proc/self/smaps").unwrap().lines() {
        if line.starts_with("Size:") {
            now.0 = kib(line).unwrap();
        } else if line.starts_with("AnonHugePages:") {
            now.1 = kib(line).unwrap();
        } else if line.starts_with("VmFlags:") && line.split(' ').any(|flag| flag == "hg") {
            all += now.0 << 10;
            huge += now.1 << 10;
        }
    }
    (all, huge)
}

/// The page faults of this thread that needed no read of a file.
fn faults() -> usize {
    let stat = std::fs::read_to_string("/proc/thread-self/stat").unwrap();
    // The fields after the name, from the state on: minflt is the eighth of them.
    let after = stat.rsplit(") ").next().unwrap();
    after.split(' ').nth(7).unwrap().parse().unwrap()
}

/// The system has huge pages for this process now. Its memory can be in pieces, and then it gives none.
fn system_gives_huge_pages() -> bool {
    let before = advised().1;
    let mut block = Vec::<u8>::with_capacity(4 * HUGE_PAGE);
    ep9_platform::advise_huge_room(&mut block);
    block.resize(4 * HUGE_PAGE, 1);
    advised().1 >= before + 3 * HUGE_PAGE
}

/// Compiles `text` on a thread of its own, and gives its page faults.
fn elsewhere(text: String) -> usize {
    let job = move || {
        small_jobs_here();
        let before = faults();
        assert!(compile(&text).lazy);
        faults() - before
    };
    std::thread::spawn(job).join().unwrap()
}

fn small_jobs_here() {
    let bounds = ep9_platform::current_thread_stack_bounds().unwrap();
    ep9_frontend::run_small_jobs_here(bounds.low);
}

#[test]
fn a_long_eval_text_begins_in_a_huge_page() {
    small_jobs_here();
    let long = library(128 << 10);
    // A text that is too long, and a short one, get no room. The short one also fills the tables that a
    // thread keeps. A 300 KiB compile with ~2,800 functions has a >1 MiB `ScopeInfo` table in
    // `HugeParseBlocks`, which advises one 2 MiB pool block (`ep9_mem::stats().huge`); `long_room`
    // itself advises nothing outside the pool.
    elsewhere(library(300 << 10));
    let mut kept = vec![compile(&library(60 << 10))];
    let pool_huge = ep9_mem::stats().huge;
    assert_eq!(advised().0, pool_huge);
    ep9_mem::trim(0);
    assert_eq!(advised(), (pool_huge, 0));

    let before = faults();
    kept.push(compile(&long));
    let first = faults() - before;
    let (all, huge) = advised();
    let (room_all, room_huge) = (all - pool_huge, huge);
    // Another thread gets small pages.
    let small = elsewhere(long.clone());
    println!("advised {room_all} bytes (+ {pool_huge} pool), {room_huge} in huge pages");
    println!("{first} page faults; {small} on another thread");
    assert_eq!(advised().0, all);
    if !ep9_platform::has_huge_pages() {
        assert_eq!((room_all, room_huge), (0, 0));
        return;
    }
    assert!(room_all >= 2 * HUGE_PAGE, "no advice");
    assert!(room_huge >= HUGE_PAGE || !system_gives_huge_pages());

    // The next ones go on in the room, or get a new one.
    let before = faults();
    kept.extend((0..8).map(|i| compile(&format!("{long} + {i}"))));
    println!("8 more: {} page faults, {:?}", faults() - before, advised());
    assert!(kept.iter().all(|made| made.lazy));
}

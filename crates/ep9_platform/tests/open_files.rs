//! The limit of open files goes up to the hard one (`raise_open_file_limit`). Each case is a process
//! of its own, started by `sh` with the limits of the case: the limit belongs to the process.
#![cfg(all(unix, not(miri)))]

use std::fs::File;
use std::process::Command;

/// Runs the test `child` with the limits that `ulimit` sets; what it printed after `open:`.
fn files_open(ulimit: &str) -> usize {
    let me = std::env::current_exe().expect("the path of this test");
    let out = Command::new("sh")
        .args(["-c", &format!("{ulimit} && exec \"$0\" \"$@\"")])
        .arg(me)
        .args(["--exact", "child", "--ignored", "--nocapture"])
        .output()
        .expect("sh starts");
    let text = String::from_utf8_lossy(&out.stdout);
    let count = text.split("open:").nth(1).map(str::trim_start);
    let digits = count.map(|t| {
        t.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
    });
    digits
        .and_then(|d| d.parse().ok())
        .unwrap_or_else(|| panic!("no count in {text}{}", String::from_utf8_lossy(&out.stderr)))
}

/// Not a test of its own: opens up to 600 files after the call.
#[test]
#[ignore = "a part of the_soft_limit_goes_up_to_the_hard_one"]
fn child() {
    ep9_platform::raise_open_file_limit();
    // (a second call changes nothing)
    ep9_platform::raise_open_file_limit();
    let files: Vec<File> = (0..600)
        .map_while(|_| File::open("/dev/null").ok())
        .collect();
    println!("open:{}", files.len());
}

#[test]
fn the_soft_limit_goes_up_to_the_hard_one() {
    assert_eq!(files_open("ulimit -Sn 64"), 600);
    // The hard limit stays what it is.
    let few = files_open("ulimit -Sn 64 && ulimit -Hn 300");
    assert!((250..300).contains(&few), "{few} files of 300");
    // Nothing to raise.
    let few = files_open("ulimit -n 100");
    assert!((50..100).contains(&few), "{few} files of 100");
}

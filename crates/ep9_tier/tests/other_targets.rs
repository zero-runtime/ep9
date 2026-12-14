//! I2 on a target with no T1 code space: `CodeSpace::new` refuses, so no test passes by
//! doing nothing (the T1-INFRA plan, section 3).
#![cfg(all(
    feature = "jit",
    not(any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    ))
))]

#[test]
fn the_code_space_is_unsupported_here() {
    let range = ep9_platform::CodeRange::process().expect("the process code range");
    let chunk = range.alloc(ep9_platform::page_size()).expect("a chunk");
    let free = range.free_bytes();
    let e = ep9_tier::CodeSpace::new(chunk).expect_err("no code space here");
    assert_eq!(e.kind(), std::io::ErrorKind::Unsupported);
    assert!(
        range.free_bytes() > free,
        "the refused chunk went back to the range"
    );
}

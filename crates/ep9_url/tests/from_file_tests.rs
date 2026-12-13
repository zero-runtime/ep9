// Ported for ep9 from ada-url tests/from_file_tests.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! ada's `tests/from_file_tests.cpp` (R38 phase U3): `href_from_file(path)` equals the href of
//! `file://` after `set_pathname(path)`. ada's `long_way` uses `ada::url`; here the one URL type
//! (R38 D-2). The hrefs are also pinned (not in ada). ada's 4th path is in a home folder; a
//! folder under `/srv` stands in.

use ep9_url::{href_from_file, parse};

/// ada's `long_way`: the href of `file://` after `set_pathname(path)`.
fn long_way(path: &[u8]) -> Vec<u8> {
    let mut base = parse(b"file://", None).unwrap();
    base.set_pathname(path);
    base.as_bytes().to_vec()
}

#[test]
fn basics() {
    for (path, href) in [
        ("", "file:///"),
        ("fsfds", "file:///fsfds"),
        (
            "C:\\\\blabala\\fdfds\\back.txt",
            "file:///C://blabala/fdfds/back.txt",
        ),
        ("/srv/user/txt.txt", "file:///srv/user/txt.txt"),
        ("/%2e.bar", "file:///%2e.bar"),
        ("/foo/%2e%2", "file:///foo/%2e%2"),
        ("/foo/..bar", "file:///foo/..bar"),
        ("foo\t%91", "file:///foo%91"),
    ] {
        let got = href_from_file(path.as_bytes()).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&long_way(path.as_bytes())),
            String::from_utf8_lossy(&got),
            "{path:?}"
        );
        assert_eq!(got, href.as_bytes(), "{path:?}");
    }
}

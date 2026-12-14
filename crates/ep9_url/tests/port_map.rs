//! `PORT.md`, the ada-url port map, against the pin `third_party/ada-url.commit` and, when it is
//! there, the git-ignored checkout `third_party/ada-url` (`scripts/sync-ada-url.sh`).
//!
//! ```text
//!  PORT.md rows ──► well formed: a state, a known phase, a status; out rows name no module
//!       │
//!       ├──► the pin of third_party/ada-url.commit is named in PORT.md
//!       │
//!       ├──► src/**/*.rs: each file in a module cell; each `Ported` line of its header names
//!       │    the pin, the tag and a row that names the file and is not `planned`, then the
//!       │    licence line; each `ported` row is named by a `Ported` line of one of its files
//!       │
//!       └──► third_party/ada-url/{include,src}: the same file list; per file the line count
//!            (wc -l) and the git blob hash (SHA-1 of "blob <len>\0" + the bytes)
//! ```
//!
//! CI syncs the checkout and sets `EP9_URL_REQUIRE_ADA=1`: there a missing checkout fails. A local
//! run without it prints a skip line.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The phases of R38 section 12.1, in order.
const PHASES: [&str; 14] = [
    "U0", "U1a", "U1b", "U1c", "U2", "U3", "U4", "U4b", "U5a", "U5b", "U5c", "U6a", "U6b", "U6c",
];

/// The files of ada's `include/` and `src/` at the pin (R38 section 2.2: 62 files).
const ADA_FILES: usize = 62;

/// The tag of the pin (PORT.md: "tag v4.1.1, commit <pin>").
const TAG: &str = "v4.1.1";

/// The licence line after the `Ported` lines of a file header (PORT.md rule 1).
const LICENCE_LINE: &str = "// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in \
                            THIRD-PARTY-LICENSE (entry \"ada-url (MIT)\").";

/// The first line of the module of the `new` row (PORT.md rule 1).
const EP9_LINE: &str = "// ep9 code, not ported from ada-url";

/// One row of the port map.
#[derive(Debug)]
struct Row {
    /// The ada path, or `None` for the row of ep9 code that is not in ada.
    ada: Option<String>,
    lines: Option<usize>,
    blob: Option<String>,
    state: String,
    module: String,
    phase: String,
    status: String,
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn pin() -> String {
    read(&repo().join("third_party/ada-url.commit"))
        .trim()
        .to_string()
}

/// A cell without its backticks; `-` stays `-`.
fn plain(cell: &str) -> String {
    cell.trim().trim_matches('`').to_string()
}

/// The rows of the table under "## The port map".
fn rows() -> Vec<Row> {
    let text = read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("PORT.md"));
    let (_, table) = text
        .split_once("\n## The port map\n")
        .expect("PORT.md has the heading \"## The port map\"");
    let mut out = Vec::new();
    for line in table.lines().filter(|l| l.starts_with('|')).skip(2) {
        let cells: Vec<&str> = line.trim_matches('|').split('|').collect();
        assert_eq!(cells.len(), 8, "8 cells in the row {line}");
        let ada = plain(cells[0]);
        let number = |c: &str| (plain(c) != "-").then(|| plain(c));
        out.push(Row {
            ada: (ada != "(not in ada)").then_some(ada),
            lines: number(cells[1]).map(|n| n.parse().expect("a line count")),
            blob: number(cells[2]),
            state: plain(cells[3]),
            module: cells[4].trim().to_string(),
            phase: plain(cells[5]),
            status: plain(cells[6]),
        });
    }
    out
}

#[test]
fn port_map_names_the_pin() {
    let pin = pin();
    assert_eq!(
        pin.len(),
        40,
        "third_party/ada-url.commit holds one full commit id"
    );
    assert!(
        pin.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    let text = read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("PORT.md"));
    assert!(text.contains(&pin), "PORT.md names the pin {pin}");
}

#[test]
fn port_map_rows_are_well_formed() {
    let rows = rows();
    let ada: Vec<&str> = rows.iter().filter_map(|r| r.ada.as_deref()).collect();
    assert_eq!(ada.len(), ADA_FILES, "one row per ada file");
    let mut sorted = ada.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted, ada, "the ada paths are unique and in git order");
    for r in &rows {
        let what = format!("{r:?}");
        match &r.ada {
            Some(path) => {
                assert!(
                    path.starts_with("include/") || path.starts_with("src/"),
                    "{what}"
                );
                let blob = r.blob.as_deref().unwrap_or_default();
                assert!(
                    blob.len() == 40 && blob.bytes().all(|b| b.is_ascii_hexdigit()),
                    "{what}"
                );
                assert!(r.lines.is_some(), "{what}");
                assert!(matches!(r.state.as_str(), "in" | "part" | "out"), "{what}");
            }
            None => assert_eq!(r.state, "new", "{what}"),
        }
        if r.state == "out" {
            assert_eq!(
                (r.module.as_str(), r.phase.as_str(), r.status.as_str()),
                ("-", "-", "-"),
                "{what}"
            );
            continue;
        }
        assert!(
            r.module.starts_with('`') && r.module.ends_with('`'),
            "{what}"
        );
        for phase in r.phase.split("; ") {
            assert!(PHASES.contains(&phase), "{what}: phase {phase}");
        }
        let phases: Vec<&str> = r.phase.split("; ").collect();
        match r.status.as_str() {
            "planned" | "ported" => {}
            other => {
                // `ported: U1a` lists the first phases of the row, not all of them.
                let done: Vec<&str> = other
                    .strip_prefix("ported: ")
                    .unwrap_or_else(|| panic!("{what}: status {other}"))
                    .split("; ")
                    .collect();
                assert!(
                    done.len() < phases.len() && phases.starts_with(&done),
                    "{what}: the phases of the status are the first phases of the row"
                );
            }
        }
    }
}

/// The module paths of a module cell (`` `a.rs`; `b/*.rs` `` -> `a.rs`, `b/*.rs`).
fn modules(r: &Row) -> Vec<String> {
    r.module.split(';').map(plain).collect()
}

/// Whether a module cell entry names the file `rel` (a path under `src/`); `dir/*.rs` names
/// every file of `dir`.
fn names(entry: &str, rel: &str) -> bool {
    match entry.strip_suffix("*.rs") {
        Some(dir) => rel.starts_with(dir) && rel.ends_with(".rs"),
        None => entry == rel,
    }
}

/// The ada paths of the `Ported` lines at the top of a file, and the line after them.
fn header(text: &str, pin: &str) -> (Vec<String>, Option<String>) {
    let mut paths = Vec::new();
    let mut lines = text.lines();
    let mut after = None;
    for line in lines.by_ref() {
        match line.strip_prefix("// Ported for ep9 from ada-url ") {
            Some(rest) => {
                let tail = format!(" at {pin} ({TAG}).");
                let path = rest
                    .strip_suffix(&tail)
                    .unwrap_or_else(|| panic!("the Ported line names the pin and the tag: {line}"));
                paths.push(path.to_string());
            }
            None => {
                after = Some(line.to_string());
                break;
            }
        }
    }
    (paths, after)
}

#[test]
fn ported_files_name_the_pin() {
    let pin = pin();
    let text = read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("PORT.md"));
    assert!(
        text.contains(&format!("tag {TAG}, commit {pin}")),
        "PORT.md names the tag {TAG} with the pin"
    );
    let rows = rows();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = BTreeSet::new();
    walk(&src, &src, &mut files);
    files.retain(|f| f.ends_with(".rs"));
    // The ada paths each file's header names.
    let mut named: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for rel in &files {
        let rows_of_file: Vec<&Row> = rows
            .iter()
            .filter(|r| modules(r).iter().any(|m| names(m, rel)))
            .collect();
        assert!(
            !rows_of_file.is_empty(),
            "src/{rel} is named in a PORT.md module cell"
        );
        let body = read(&src.join(rel));
        let (paths, after) = header(&body, &pin);
        if !paths.is_empty() {
            assert_eq!(
                after.as_deref(),
                Some(LICENCE_LINE),
                "src/{rel}: the licence line"
            );
        }
        let want: BTreeSet<String> = rows_of_file
            .iter()
            .filter(|r| r.status.starts_with("ported"))
            .filter_map(|r| r.ada.clone())
            .collect();
        let have: BTreeSet<String> = paths.iter().cloned().collect();
        assert_eq!(have.len(), paths.len(), "src/{rel}: no ada path twice");
        // A file names each ported ada file whose row names it; a row of several files is
        // named by at least one of them (checked below), so `have` may hold fewer.
        for path in &have {
            let row = rows
                .iter()
                .find(|r| r.ada.as_deref() == Some(path.as_str()))
                .unwrap_or_else(|| panic!("src/{rel}: {path} is a PORT.md row"));
            assert!(
                matches!(row.state.as_str(), "in" | "part"),
                "src/{rel}: {path} is ported"
            );
            assert!(
                want.contains(path),
                "src/{rel}: the row of {path} names the file and is not planned"
            );
        }
        if rows_of_file.iter().any(|r| r.state == "new") {
            assert!(paths.is_empty(), "src/{rel}: ep9 code names no ada file");
            assert!(
                body.starts_with(EP9_LINE),
                "src/{rel} starts with the ep9 line"
            );
        }
        named.insert(rel.clone(), paths);
    }
    // The rows with Rust code: not `planned`, not out (`-`).
    for r in rows.iter().filter(|r| r.status.starts_with("ported")) {
        let mods = modules(r);
        let files_of_row: Vec<&String> = files
            .iter()
            .filter(|f| mods.iter().any(|m| names(m, f)))
            .collect();
        match &r.ada {
            Some(path) => assert!(
                files_of_row.iter().any(|f| named[*f].contains(path)),
                "{path}: a file of its module cell names it in its header"
            ),
            None => assert!(!files_of_row.is_empty(), "{r:?}: its module exists"),
        }
    }
}

#[test]
fn port_map_matches_the_checkout() {
    let dir = repo().join("third_party/ada-url");
    if !dir.join("include").is_dir() {
        let required = std::env::var("EP9_URL_REQUIRE_ADA").is_ok_and(|v| v == "1");
        assert!(
            !required,
            "EP9_URL_REQUIRE_ADA=1 and no checkout: run scripts/sync-ada-url.sh"
        );
        eprintln!(
            "port_map_matches_the_checkout: skipped (no third_party/ada-url; scripts/sync-ada-url.sh)"
        );
        return;
    }
    let mut files = BTreeSet::new();
    for top in ["include", "src"] {
        walk(&dir, &dir.join(top), &mut files);
    }
    let rows = rows();
    let listed: BTreeSet<String> = rows.iter().filter_map(|r| r.ada.clone()).collect();
    assert_eq!(
        files, listed,
        "the files of the checkout's include/ and src/ = the PORT.md rows"
    );
    for r in &rows {
        let Some(path) = &r.ada else { continue };
        let bytes = std::fs::read(dir.join(path)).expect("read an ada file");
        let lines = bytes.iter().filter(|&&b| b == b'\n').count();
        assert_eq!(Some(lines), r.lines, "{path}: the line count (wc -l)");
        assert_eq!(Some(blob_id(&bytes)), r.blob, "{path}: the git blob hash");
    }
}

/// The files under `dir`, as paths relative to `base` with `/`.
fn walk(base: &Path, dir: &Path, out: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).expect("read a checkout dir") {
        let path = entry.expect("a dir entry").path();
        if path.is_dir() {
            walk(base, &path, out);
        } else {
            let rel = path.strip_prefix(base).expect("a path under the checkout");
            let parts: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            out.insert(parts.join("/"));
        }
    }
}

/// The git blob id of `bytes`: the SHA-1 of "blob <len>\0" + `bytes`, in hex.
fn blob_id(bytes: &[u8]) -> String {
    let mut data = format!("blob {}\0", bytes.len()).into_bytes();
    data.extend_from_slice(bytes);
    sha1(&data).iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-1 (FIPS 180-4), for the blob ids only.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    let (blocks, rest) = msg.as_chunks::<64>();
    assert!(rest.is_empty());
    for block in blocks {
        let mut w = [0u32; 80];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 20];
    for (chunk, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *chunk = word.to_be_bytes();
    }
    out
}

#[test]
fn sha1_known_answers() {
    // The 2 FIPS 180-4 examples (the second one is 56 bytes: its length goes into a second
    // block); git's ids of the empty blob, of "hello\n" and of 100 bytes "a" (2 blocks).
    let hex = |d: [u8; 20]| d.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(
        hex(sha1(b"abc")),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
    assert_eq!(
        hex(sha1(
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
        )),
        "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
    );
    assert_eq!(blob_id(b""), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391");
    assert_eq!(
        blob_id(b"hello\n"),
        "ce013625030ba8dba906f756967f9e9ca394464a"
    );
    assert_eq!(
        blob_id(&[b'a'; 100]),
        "d690765445339443e88fd770dad129c38e3521ff"
    );
}

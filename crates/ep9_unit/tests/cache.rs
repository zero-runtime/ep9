//! The code cache (a1-design.md section 3): the key text and entry goldens, requests, the tree
//! state, store rules, the sweep and the counts. The `inv_` rows are in `invalidation.rs`.
//!
//! - `cache-key.txt`: the key text (version 1) of one sample and its SHA-256.
//! - `cache-entry-v1.hex`: the envelope (version 1) of one sample key around 16 filler bytes.
//!
//! `EP9_BLESS=1 cargo test -p ep9_unit --test cache` rewrites both. A change of either is a new
//! key text version or envelope version (`KEY_TEXT_VERSION`, `ENTRY_VERSION`).

mod a1;
mod common;

use std::fs;
use std::time::{Duration, SystemTime};

use a1::open;
use a1::*;
use common::{check_golden, hexdump};
use ep9_bytecode::sha256::{sha256, to_hex};
use ep9_bytecode::unit_flags;
use ep9_unit::cache::*;

/// The sample of both goldens: build id 00..0f, ABI 7, a strict script, "print(1);\n".
fn sample_key() -> (String, Key) {
    let build: [u8; 16] = core::array::from_fn(|i| i as u8);
    let text = "print(1);\n";
    let flags = unit_flags::STRICT;
    let digest = sha256(text.as_bytes());
    let kt = key_text(&build, 7, Kind::Script, flags, text.len() as u64, &digest);
    let req = Request::new(Kind::Script, flags, text).unwrap();
    (kt, Key::new(&build, 7, &req))
}

#[test]
fn key_text_matches_the_golden_file() {
    let (kt, key) = sample_key();
    assert_eq!(*key.id(), sha256(kt.as_bytes()));
    let lines: Vec<&str> = kt.lines().collect();
    assert_eq!(lines.len(), 7);
    assert!(kt.ends_with('\n') && !kt.ends_with("\n\n"));
    check_golden("cache-key.txt", &format!("{kt}key {}\n", key.hex()));
}

#[test]
fn entry_envelope_matches_the_golden_file() {
    let (_, key) = sample_key();
    let filler: Vec<u8> = (0xa0..0xb0).collect();
    let entry = encode_entry(&key, &filler);
    assert_eq!(entry.len(), ENTRY_HEADER_SIZE + 16);
    assert_eq!(entry[..8], ENTRY_MAGIC);
    check_golden("cache-entry-v1.hex", &hexdump(&entry));
}

/// KR-1, KR-4, KR-6: the 7 lines name the build, the ABI, the kind, the flags, the length and
/// the text digest, and nothing else (no path, time, snapshot, CPU or run-time flag).
#[test]
fn the_key_text_names_the_compile_input_only() {
    let (kt, _) = sample_key();
    let words: Vec<&str> = kt
        .lines()
        .map(|l| l.split(' ').next().unwrap_or(""))
        .collect();
    assert_eq!(
        words,
        [
            "ep9-code-cache-key",
            "build",
            "abi",
            "kind",
            "flags",
            "len",
            "text"
        ]
    );
    assert_eq!(kt.lines().next(), Some("ep9-code-cache-key 1"));
    assert_eq!(KEY_TEXT_VERSION, 1);
    for (i, k) in Kind::ALL.into_iter().enumerate() {
        for (j, l) in Kind::ALL.into_iter().enumerate() {
            assert_eq!(k.name() == l.name(), i == j);
        }
    }
}

#[test]
fn requests_refuse_flags_that_do_not_fit() {
    let t = "1;";
    let s = unit_flags::STRICT;
    assert!(Request::new(Kind::Script, 0, t).is_ok());
    assert!(Request::new(Kind::Script, s, t).is_ok());
    assert!(Request::new(Kind::Completion, 0, t).is_ok());
    assert!(Request::new(Kind::CommonJs, 0, t).is_ok());
    assert!(Request::new(Kind::Module, 1 | s, t).is_ok());
    assert!(
        Request::new(Kind::Script, unit_flags::TYPESCRIPT | 0x200, t).is_ok(),
        "TS with an option bit"
    );
    // KR-2: the eval code kind (2) never reaches the cache.
    for kind in Kind::ALL {
        assert!(matches!(
            Request::new(kind, 2, t),
            Err(BadRequest::KindFlags { .. })
        ));
    }
    assert!(matches!(
        Request::new(Kind::Module, 1, t),
        Err(BadRequest::KindFlags { .. })
    ));
    assert!(matches!(
        Request::new(Kind::Script, 1 | s, t),
        Err(BadRequest::KindFlags { .. })
    ));
    for bad in [
        3,
        0x200,
        unit_flags::TS_RESERVED,
        unit_flags::HAS_SOURCE,
        unit_flags::HAS_HINTS,
        1 << 31,
    ] {
        assert_eq!(
            Request::new(Kind::Script, bad, t),
            Err(BadRequest::Flags(bad))
        );
    }
    let m = Request::js(Kind::Module, false, t).unwrap();
    assert_eq!(m.flags(), 1 | s, "a module is strict");
    assert_eq!(Request::js(Kind::Script, true, t).unwrap().flags(), s);
}

#[test]
fn the_tree_state_line_reader_fails_closed() {
    let c = COMMIT;
    assert_eq!(
        Tree::from_line(&format!("commit {c} clean")),
        Tree::Clean { commit: c.into() }
    );
    assert_eq!(
        Tree::from_line(&format!("ep9 build: commit {} clean\n", c.to_uppercase())),
        Tree::Clean { commit: c.into() }
    );
    assert_eq!(Tree::from_line(&format!("commit {c} dirty")), Tree::Dirty);
    for unknown in [
        "commit unknown".to_string(),
        String::new(),
        format!("commit {c}"),
        format!("commit {c} clean extra"),
        format!("commit {} clean", &c[..39]),
        format!("commit {c}  clean"),
        format!("Commit {c} clean"),
        "commit unknown clean".to_string(),
    ] {
        assert_eq!(Tree::from_line(&unknown), Tree::Unknown, "{unknown:?}");
    }
}

#[test]
fn the_entry_path_is_build_dir_prefix_key() {
    let root = fresh_dir("path");
    let cache = open_in(&root, &default_id_text());
    let id = sha256(default_id_text().as_bytes());
    assert_eq!(cache.build_id()[..], id[..16]);
    let key = cache.key(&script("1;"));
    let hex = key.hex();
    let want = root
        .join("cc1")
        .join(to_hex(&id[..16]))
        .join(&hex[..2])
        .join(format!("{hex}.ep9cc"));
    assert_eq!(cache.entry_path(&key), want);
    assert_eq!(cache.dir(), want.parent().unwrap().parent().unwrap());
    // open makes no directory.
    assert!(!root.join("cc1").exists());
}

/// A hit writes nothing: the file keeps its bytes and its time.
#[test]
fn a_hit_writes_nothing() {
    let cache = open("hit-writes");
    let text = program(1, 200);
    let req = script(&text);
    let key = cache.key(&req);
    let unit = compile(&req).expect("compiles");
    assert!(matches!(cache.lookup(&key, &text), Lookup::Miss));
    assert_eq!(cache.store(&key, &unit), Stored::Written);
    let path = cache.entry_path(&key);
    let old = SystemTime::now() - Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let bytes = fs::read(&path).unwrap();
    for _ in 0..3 {
        let Lookup::Hit(hit) = cache.lookup(&key, &text) else {
            panic!("a hit");
        };
        assert_same_unit(&hit, &unit);
    }
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), old);
    let s = cache.stats();
    assert_eq!((s.hit, s.miss, s.drop(), s.store), (3, 1, 0, 1));
    let line = s.to_string();
    assert!(
        line.starts_with("cache hit 3 miss 1 drop 0 store 1 hash "),
        "{line}"
    );
}

/// The store floor (default 4,096 B) changes what is stored, never a key.
#[test]
fn the_floor_stores_nothing_below_it() {
    let root = fresh_dir("floor");
    let mut c = config(&root);
    c.min_len = DEFAULT_MIN_LEN;
    let cache = open_with_id_text(c, &default_id_text()).unwrap();
    let floor0 = open_in(&root, &default_id_text());
    for (n, stored) in [(100, false), (DEFAULT_MIN_LEN + 10, true)] {
        let text = program(2, n);
        let req = script(&text);
        let key = cache.key(&req);
        assert_eq!(key, floor0.key(&req), "the floor is not in the key");
        let unit = compile(&req).unwrap();
        let want = if text.len() >= DEFAULT_MIN_LEN {
            Stored::Written
        } else {
            Stored::Skipped(Skip::Floor)
        };
        assert_eq!(text.len() >= DEFAULT_MIN_LEN, stored);
        assert_eq!(cache.store(&key, &unit), want);
    }
    assert_eq!(cache.stats().skips, vec![(Skip::Floor, 1)]);
}

/// A store failure turns the cache off for the process; it is never an error exit.
#[test]
fn a_store_failure_turns_the_cache_off() {
    let base = fresh_dir("store-fail");
    // The root is a file: no directory can be made under it.
    let root = base.join("not-a-dir");
    fs::write(&root, b"x").unwrap();
    let cache = open_in(&root, &default_id_text());
    let text = program(3, 50);
    let req = script(&text);
    let key = cache.key(&req);
    let unit = compile(&req).unwrap();
    assert!(matches!(cache.lookup(&key, &text), Lookup::Miss));
    assert_eq!(cache.store(&key, &unit), Stored::Failed);
    assert!(cache.is_off());
    assert!(matches!(cache.lookup(&key, &text), Lookup::Miss));
    assert_eq!(cache.store(&key, &unit), Stored::Skipped(Skip::Off));
    let s = cache.stats();
    assert!(s.off && s.failed == 1 && s.store == 0, "{s}");
    assert!(s.to_string().contains(" store-failed 1 off "), "{s}");
}

/// A torn entry in a directory that cannot be written: the lookup drops it but cannot delete
/// it, and the store fails (the file at the entry path is not this store's bytes), so the cache
/// turns off. Skipped when the directory can still be written (e.g. as root).
#[cfg(unix)]
#[test]
fn a_store_over_a_bad_entry_in_a_read_only_dir_fails() {
    use std::os::unix::fs::PermissionsExt;

    /// Gives the directory its mode back at the end (also on a panic), so it can be removed.
    struct Restore(std::path::PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let cache = open("ro-dir");
    let text = program(6, 200);
    let req = script(&text);
    let key = cache.key(&req);
    let unit = compile(&req).expect("compiles");
    let path = cache.entry_path(&key);
    let dir = path.parent().unwrap().to_path_buf();
    fs::create_dir_all(&dir).unwrap();
    let entry = encode_entry(&key, &stored_unit_bytes(&unit, cache.build_id()));
    let torn = &entry[..entry.len() / 2];
    fs::write(&path, torn).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let _restore = Restore(dir.clone());
    let probe = dir.join("probe.tmp");
    if fs::File::create_new(&probe).is_ok() {
        let _ = fs::remove_file(&probe);
        eprintln!("skipped: a 0o555 directory can still be written here");
        return;
    }
    assert!(matches!(cache.lookup(&key, &text), Lookup::Drop(_)));
    assert_eq!(
        fs::read(&path).unwrap(),
        torn,
        "the drop could not delete it"
    );
    assert_eq!(cache.store(&key, &unit), Stored::Failed);
    assert!(cache.is_off());
    assert_eq!(fs::read(&path).unwrap(), torn, "nothing was written");
    let s = cache.stats();
    assert!(
        s.off && s.failed == 1 && s.store == 0 && s.drop() == 1,
        "{s}"
    );
}

/// A unit that is not the compile of the key's text is never stored (a caller bug).
#[test]
fn a_unit_of_another_text_is_not_stored() {
    let cache = open("mismatch");
    let (a, b) = (program(4, 80), program(5, 80));
    let key_a = cache.key(&script(&a));
    let unit_b = compile(&script(&b)).unwrap();
    assert_eq!(
        cache.store(&key_a, &unit_b),
        Stored::Skipped(Skip::Mismatch)
    );
    let module_key = cache.key(&Request::js(Kind::Module, true, &a).unwrap());
    let unit_a = compile(&script(&a)).unwrap();
    assert_eq!(
        cache.store(&module_key, &unit_a),
        Stored::Skipped(Skip::Mismatch)
    );
    assert!(!cache.entry_path(&key_a).exists());
}

fn set_mtime(path: &std::path::Path, t: SystemTime) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

/// Sweep: build directories not written for 30 days go (not this build's); old temp files go;
/// above the cap the oldest entries go. Files of other names are not touched.
#[test]
fn the_sweep_removes_old_builds_temp_files_and_the_oldest_entries() {
    let root = fresh_dir("sweep");
    let now = SystemTime::now();
    let day = Duration::from_secs(24 * 3600);
    let old_cache = open_in(&root, &id_text("1.98.0"));
    let mid_cache = open_in(&root, &id_text("1.98.5"));
    let cache = open_in(&root, &default_id_text());
    let mut entries = Vec::new();
    for (i, c) in [&old_cache, &mid_cache, &cache, &cache, &cache]
        .into_iter()
        .enumerate()
    {
        let text = program(10 + i as u32, 300);
        let req = script(&text);
        let key = c.key(&req);
        assert_eq!(c.store(&key, &compile(&req).unwrap()), Stored::Written);
        entries.push(c.entry_path(&key));
    }
    // Ages: the old build 31 days, the middle build 29 days, this build's 3 entries 3, 2 and 1
    // days.
    let ages = [31, 29, 3, 2, 1];
    for (path, age) in entries.iter().zip(ages) {
        set_mtime(path, now - day * age);
    }
    // A temp file of a writer that stopped two hours ago, and a foreign file.
    let temp = entries[2].with_extension("1.2.tmp");
    fs::write(&temp, b"half").unwrap();
    set_mtime(&temp, now - Duration::from_secs(7200));
    let foreign = cache.dir().join("README");
    fs::write(&foreign, b"not an entry").unwrap();
    let foreign_top = root.join("cc1").join("notes.txt");
    fs::write(&foreign_top, b"x").unwrap();

    let s = cache.sweep(now);
    assert_eq!(s.builds, 1, "{s:?}");
    assert_eq!(s.files, 1, "the temp file");
    assert!(!old_cache.dir().exists());
    assert!(mid_cache.dir().exists());
    assert!(!temp.exists());
    assert!(foreign.exists() && foreign_top.exists());
    let total: u64 = entries[1..]
        .iter()
        .map(|p| fs::metadata(p).unwrap().len())
        .sum();
    assert_eq!(s.bytes, total);

    // A cap that holds 2 of the 4 entries: the 2 oldest go (29 and 3 days).
    let mut c = config(&root);
    let sizes: Vec<u64> = entries[1..]
        .iter()
        .map(|p| fs::metadata(p).unwrap().len())
        .collect();
    c.max_bytes = sizes[2] + sizes[3];
    let capped = open_with_id_text(c, &default_id_text()).unwrap();
    let s = capped.sweep(now);
    assert_eq!((s.builds, s.files, s.bytes), (0, 2, sizes[2] + sizes[3]));
    assert!(!entries[1].exists() && !entries[2].exists());
    assert!(entries[3].exists() && entries[4].exists());
    // A year on: the middle build's directory has no file left and goes by its own times;
    // this build's directory is never removed for its age.
    let s = capped.sweep(now + day * 365);
    assert_eq!(s.builds, 1);
    assert!(!mid_cache.dir().exists());
    assert!(entries[3].exists() && entries[4].exists());
}

/// The sweep runs once per cache, after the first store.
#[test]
fn the_first_store_sweeps() {
    let root = fresh_dir("first-store");
    let old = open_in(&root, &id_text("1.90.0"));
    let text = program(20, 100);
    let key = old.key(&script(&text));
    assert_eq!(
        old.store(&key, &compile(&script(&text)).unwrap()),
        Stored::Written
    );
    let long_ago = SystemTime::now() - Duration::from_secs(90 * 24 * 3600);
    set_mtime(&old.entry_path(&key), long_ago);
    let cache = open_in(&root, &default_id_text());
    assert!(old.dir().exists());
    let key = cache.key(&script(&text));
    assert_eq!(
        cache.store(&key, &compile(&script(&text)).unwrap()),
        Stored::Written
    );
    assert!(!old.dir().exists(), "the first store swept");
}

#[test]
fn the_user_cache_root_is_absolute() {
    if let Some(p) = user_cache_root() {
        assert!(p.is_absolute(), "{}", p.display());
        assert_eq!(p.file_name().and_then(|n| n.to_str()), Some("ep9"));
    }
}

/// The off reasons have the names that `--load-stats` prints.
#[test]
fn off_reason_names() {
    let names: Vec<&str> = [Off::Dirty, Off::Unknown, Off::Override, Off::CommitDiffers]
        .into_iter()
        .map(Off::name)
        .collect();
    assert_eq!(names, ["dirty", "unknown", "override", "commit differs"]);
    let reasons: Vec<&str> = DropReason::ALL.into_iter().map(DropReason::name).collect();
    let mut sorted = reasons.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), reasons.len(), "unique drop reason names");
}

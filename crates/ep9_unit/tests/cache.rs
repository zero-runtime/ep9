//! The code cache (a1-design.md section 3): the key text and entry goldens, requests, the tree
//! state, store rules, the sweep and the counts. The `inv_` rows are in `invalidation.rs`.
//!
//! - `cache-key.txt`: the key text (version 1) of one sample and its SHA-256.
//! - `cache-entry-v1.hex`: the envelope (version 1) of one sample key around 16 filler bytes.
//!
//! `EP9_BLESS=1 cargo test -p ep9_unit --test cache` rewrites both. A change of either is a new
//! key text version or envelope version (`KEY_TEXT_VERSION`, `ENTRY_VERSION`).

pub(crate) mod a1;
pub(crate) mod common;

use std::path::Path;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, SystemTime};
use std::{fs, io};

use a1::open;
use a1::*;
use common::{check_golden, hexdump};
use ep9_bytecode::sha256::{sha256, to_hex};
use ep9_bytecode::{CompiledUnit, ScopeId, unit_flags};
use ep9_frontend::{FileKind, LazyMode};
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
pub fn a_hit_writes_nothing<F: Folder>() {
    let cache = open("hit-writes").through::<F>();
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

/// The store floor (default 1,024 B) changes what is stored, never a key.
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

/// A store failure ends the stores of the process; it is never an error exit, and a lookup still reads.
pub fn a_store_failure_ends_the_stores<F: Folder>() {
    let base = fresh_dir("store-fail");
    // The root is a file: no directory can be made under it.
    let root = base.join("not-a-dir");
    fs::write(&root, b"x").unwrap();
    let cache = open_in(&root, &default_id_text()).through::<F>();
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
/// stores nothing more; it still reads. Skipped when the directory can still be written (e.g. as root).
#[cfg(unix)]
pub fn a_store_over_a_bad_entry_in_a_read_only_dir_fails<F: Folder>() {
    use std::os::unix::fs::PermissionsExt;

    /// Gives the directory its mode back at the end (also on a panic), so it can be removed.
    struct Restore(std::path::PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let cache = open("ro-dir").through::<F>();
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
    // The directory was filled before it became read-only: its good entries are hits.
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&path, &entry).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    assert!(matches!(cache.lookup(&key, &text), Lookup::Hit(_)));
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

/// The lazy unit of a file (`--lazy-files`) has no code for the functions that nobody called: it is never
/// stored, and an entry that has such a unit is no hit.
#[test]
fn a_unit_with_stubs_is_not_stored() {
    let cache = open("stubs");
    let text = "function f(a) { return a + 1; }\nfunction g(a) { return f(a) + 2; }\ng(1);\n";
    let key = cache.key(&script(text));
    let lazy = ep9_frontend::compile_file_lazy(text, FileKind::Script, LazyMode::Force)
        .expect("a lazy unit");
    assert!(!is_whole(&lazy) && unit_fits_key(&lazy, &key));
    assert_eq!(cache.store(&key, &lazy), Stored::Skipped(Skip::Stubs));
    let whole = compile(&script(text)).unwrap();
    assert!(is_whole(&whole));
    // A fragment of a file that does not name all slots around its function.
    let mut part = (*whole).clone();
    part.places.push((ScopeId(0), ep9_bytecode::kvec().into()));
    assert!(matches!(cache.prepare(&key, &part), Err(Skip::Stubs)));
    assert_eq!(cache.stats().store, 0);
    assert!(!cache.dir().exists());

    let id = cache.build_id();
    let read = |unit: &CompiledUnit| {
        let entry = encode_entry(&key, &stored_unit_bytes(unit, id));
        read_entry(&entry, &key, id, text).err()
    };
    assert_eq!(read(&lazy), Some(DropReason::Stubs));
    assert_eq!(read(&whole), None);
    // `throw undefined` in the text of the program is no stub.
    let text = "function f() { throw undefined; }\ntry { f(); } catch {}\n";
    let key = cache.key(&script(text));
    let unit = compile(&script(text)).unwrap();
    assert_eq!(cache.store(&key, &unit), Stored::Written);
    assert!(matches!(cache.lookup(&key, text), Lookup::Hit(_)));
}

/// What the entry at `path` takes on the disk.
fn size_of(path: &std::path::Path) -> u64 {
    disk_size(fs::metadata(path).unwrap().len())
}

/// Sets the times of the last change and of the last use.
fn set_mtime(path: &std::path::Path, t: SystemTime) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(t).set_accessed(t))
        .unwrap();
}

/// Sweep: build directories not written for 30 days go (not this build's); old temp files go;
/// above the cap the oldest entries go. Files of other names are not touched.
pub fn the_sweep_removes_old_builds_temp_files_and_the_oldest_entries<F: Folder>() {
    let root = fresh_dir("sweep");
    let now = SystemTime::now();
    let day = Duration::from_secs(24 * 3600);
    let old_cache = open_in(&root, &id_text("1.98.0")).through::<F>();
    let mid_cache = open_in(&root, &id_text("1.98.5")).through::<F>();
    let cache = open_in(&root, &default_id_text()).through::<F>();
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
    let total: u64 = entries[1..].iter().map(|p| size_of(p)).sum();
    assert_eq!(s.bytes, total);

    // A cap that holds 2 of the 4 entries: the 2 oldest go (29 and 3 days).
    let mut c = config(&root);
    let sizes: Vec<u64> = entries[1..].iter().map(|p| size_of(p)).collect();
    c.max_bytes = sizes[2] + sizes[3];
    let capped = open_with_id_text(c, &default_id_text())
        .unwrap()
        .through::<F>();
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

/// The log of a cache directory: its records (seconds, bytes).
fn log_of(root: &std::path::Path) -> Vec<(u64, u64)> {
    let bytes = fs::read(root.join("cc1").join("log")).unwrap();
    let (records, rest) = bytes.as_chunks::<16>();
    assert!(rest.is_empty());
    let word = |b: &[u8]| u64::from_le_bytes(b.try_into().unwrap());
    let record = |r: &[u8; 16]| (word(&r[..8]), word(&r[8..]));
    records.iter().map(record).collect()
}

fn write_log(root: &std::path::Path, records: &[(u64, u64)]) {
    let words = records.iter().flat_map(|&(t, n)| [t, n]);
    let bytes: Vec<u8> = words.flat_map(u64::to_le_bytes).collect();
    fs::write(root.join("cc1").join("log"), bytes).unwrap();
}

fn now_in_seconds() -> u64 {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    now.unwrap().as_secs()
}

/// Stores the program `seed` in `cache`; the path and the size of its entry.
pub fn store_one<F: Folder>(cache: &Cache<F>, seed: u32) -> (std::path::PathBuf, u64) {
    let text = program(seed, 400);
    let req = script(&text);
    let key = cache.key(&req);
    assert_eq!(cache.store(&key, &compile(&req).unwrap()), Stored::Written);
    let path = cache.entry_path(&key);
    let len = size_of(&path);
    (path, len)
}

/// The log has the bytes of each store, and a store sweeps only if the log says so: it is new, a day old,
/// damaged, full, or its sum is over the cap.
pub fn a_store_sweeps_when_the_log_says_so<F: Folder>() {
    let root = fresh_dir("log");
    let old = open_in(&root, &id_text("1.90.0")).through::<F>();
    let (old_entry, old_len) = store_one(&old, 20);
    let long_ago = SystemTime::now() - Duration::from_secs(90 * 24 * 3600);
    // The first store of a directory swept it, and the log has what was left.
    let log = log_of(&root);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].1, old_len);
    assert!(now_in_seconds() - log[0].0 < 100);
    set_mtime(&old_entry, long_ago);

    let cache = open_in(&root, &default_id_text()).through::<F>();
    let (_, len) = store_one(&cache, 21);
    assert_eq!(log_of(&root).len(), 2, "one record more, no sweep");
    assert_eq!(log_of(&root)[1].1, len);
    assert!(old.dir().exists());
    let mut n = 22;
    // Another process can read the old entry in between (on macOS the search index does): then the time of its
    // last use is now, and a sweep leaves it. So the log says whether a sweep ran, not the old build.
    let read_by_another = || {
        let used = fs::metadata(&old_entry).and_then(|m| m.accessed());
        used.is_ok_and(|t| t > long_ago + Duration::from_secs(3600))
    };
    let mut swept = |records: &[(u64, u64)], tail: &[u8]| {
        // The old build is there again.
        fs::create_dir_all(old_entry.parent().unwrap()).unwrap();
        fs::write(&old_entry, b"an entry").unwrap();
        set_mtime(&old_entry, long_ago);
        write_log(&root, records);
        let path = root.join("cc1").join("log");
        let mut bytes = fs::read(&path).unwrap();
        bytes.extend_from_slice(tail);
        fs::write(&path, &bytes).unwrap();
        n += 1;
        let (_, len) = store_one(&cache, n);
        let after = fs::read(&path).unwrap();
        let last = u64::from_le_bytes(*after.last_chunk().unwrap());
        let sizes = files_below(&root).into_iter();
        let entries = sizes.filter(|p| p.extension().is_some_and(|e| e == "ep9cc"));
        let sum = entries.map(|p| size_of(&p)).sum::<u64>();
        assert_ne!(sum, len, "more than one entry");
        // A sweep makes a new log: one record, the bytes that are left.
        if after.len() == 16 && last == sum {
            assert!(!old.dir().exists() || read_by_another(), "the old build");
            return true;
        }
        // No sweep: the old log and one record more, the bytes of this store.
        assert!(after.starts_with(&bytes) && after.len() == bytes.len() + 16);
        assert_eq!(last, len);
        assert!(old_entry.exists());
        false
    };
    let now = now_in_seconds();
    let day = 24 * 3600;
    assert!(!swept(&[(now, 5)], b""));
    assert!(!swept(&[(now - day + 100, 5), (now, 5)], b""));
    assert!(swept(&[(now - day - 100, 5)], b""), "a day");
    assert!(
        swept(&[(now + 2 * day, 5)], b""),
        "a time that does not come yet"
    );
    assert!(swept(&[], b""), "a new log");
    assert!(swept(&[(now, 5)], b"torn"), "a record that is cut");
    assert!(swept(&[(now, 1); 4095], b""), "full");
    assert!(!swept(&[(now, 1); 4094], b""));
    assert!(swept(&[(now, u64::MAX), (now, 9)], b""), "over the cap");
}

fn files_below(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for e in fs::read_dir(dir).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            found.extend(files_below(&e.path()));
        } else {
            found.push(e.path());
        }
    }
    found
}

/// Over the cap, a store takes the entries that nobody used for the longest time out, down to 3/4 of the
/// cap, so that the next stores have room without a sweep.
pub fn a_full_folder_loses_its_oldest_entries<F: Folder>() {
    let root = fresh_dir("full");
    let cache = open_in(&root, &default_id_text()).through::<F>();
    let mut entries: Vec<_> = (0..10).map(|n| store_one(&cache, 40 + n)).collect();
    let now = SystemTime::now();
    for (i, (path, _)) in entries.iter().enumerate() {
        set_mtime(path, now - Duration::from_secs(1000 - i as u64));
    }
    // The first one was used just now.
    let file = fs::File::options().write(true).open(&entries[0].0).unwrap();
    file.set_times(fs::FileTimes::new().set_accessed(now))
        .unwrap();
    drop(file);
    let mut c = config(&root);
    let sum: u64 = entries.iter().map(|e| e.1).sum();
    c.max_bytes = sum;
    let cache = open_with_id_text(c, &default_id_text())
        .unwrap()
        .through::<F>();
    entries.push(store_one(&cache, 60));
    let left: Vec<bool> = entries.iter().map(|e| e.0.exists()).collect();
    let bytes = entries
        .iter()
        .filter(|e| e.0.exists())
        .map(|e| e.1)
        .sum::<u64>();
    assert!(bytes <= sum / 4 * 3 && bytes > sum / 2, "{bytes} of {sum}");
    assert!(left[0] && left[10], "used, and new: {left:?}");
    let first = left[1..].iter().position(|there| *there).unwrap();
    assert!(
        first > 0 && left[1 + first..].iter().all(|there| *there),
        "{left:?}"
    );
    assert_eq!(log_of(&root), [(log_of(&root)[0].0, bytes)]);
}

/// One process sweeps at a time: with the lock taken, a store adds its record and goes on.
pub fn a_store_does_not_wait_for_the_sweep_of_another_process<F: Folder>() {
    let root = fresh_dir("lock");
    let cache = open_in(&root, &default_id_text()).through::<F>();
    store_one(&cache, 70);
    let lock = root.join("cc1").join("lock");
    assert!(!lock.exists(), "the first store swept, and is done");
    fs::write(&lock, b"").unwrap();
    write_log(&root, &[(1, 5)]);
    store_one(&cache, 71);
    assert_eq!(log_of(&root).len(), 2, "no sweep");
    assert!(lock.exists());
    // That process was killed.
    set_mtime(&lock, SystemTime::now() - Duration::from_secs(700));
    store_one(&cache, 72);
    assert_eq!(log_of(&root).len(), 1, "a sweep");
    assert!(!lock.exists());
}

/// `prepare` and `write` on other threads, then one `settle`, are a `store`.
pub fn a_store_in_parts<F: Folder>() {
    let root = fresh_dir("parts");
    let cache = open_in(&root, &default_id_text()).through::<F>();
    let texts: Vec<String> = (0..8).map(|n| program(80 + n, 300)).collect();
    let mut sum = 0;
    std::thread::scope(|s| {
        let threads: Vec<_> = texts
            .iter()
            .map(|text| {
                let cache = &cache;
                s.spawn(move || {
                    let req = script(text);
                    let key = cache.key(&req);
                    let entry = cache.prepare(&key, &compile(&req).unwrap()).ok().unwrap();
                    assert_eq!(entry.key(), &key);
                    assert_eq!(cache.write(&entry), Stored::Written);
                    disk_size(entry.bytes().len() as u64)
                })
            })
            .collect();
        for t in threads {
            sum += t.join().unwrap();
        }
    });
    assert!(!root.join("cc1").join("log").exists());
    assert_eq!(cache.settle().unwrap().bytes, sum);
    assert_eq!(cache.settle(), None, "nothing new");
    for text in &texts {
        let key = cache.key(&script(text));
        assert!(matches!(cache.lookup(&key, text), Lookup::Hit(_)));
    }
}

/// A TypeScript unit: its text is not that of the file, so its entry holds it.
#[test]
fn a_typescript_unit_comes_back_with_its_text() {
    use ep9_bytecode::TsFlags;
    use ep9_frontend::{CompileOptions, Goal};
    let cache = open("ts");
    let text =
        "enum E { A = 1 }\nfunction f<T>(a: T): T { return a; }\nexport const e: E = f(E.A);\n";
    let flags = TsFlags::DEFAULT;
    let unit =
        ep9_frontend::compile_typescript(text, Goal::Module, flags, CompileOptions::default());
    let unit = unit.unwrap();
    let own = unit.source.clone().unwrap();
    assert!(own.len() == text.len() && *own != *text);
    let mut bits = unit_flags::TYPESCRIPT | unit_flags::STRICT | 1;
    if flags.use_define_for_class_fields {
        bits |= unit_flags::TS_USE_DEFINE_FOR_CLASS_FIELDS;
    }
    let req = Request::new(Kind::Module, bits, text).unwrap();
    let key = cache.key(&req);
    assert_eq!(cache.store(&key, &unit), Stored::Written);
    let Lookup::Hit(hit) = cache.lookup(&key, text) else {
        panic!("a hit");
    };
    assert_same_unit(&hit, &unit);
    assert_eq!(hit.source.as_deref(), Some(&*own));
    // The same bytes with no text inside, and a JavaScript entry with one: each is a drop.
    let build = cache.build_id();
    let bare = encode_entry(&key, &stored_unit_bytes(&unit, build));
    assert_eq!(
        read_entry(&bare, &key, build, text).err(),
        Some(DropReason::SourceInside)
    );
    let js = program(90, 100);
    let req = script(&js);
    let (key, unit) = (cache.key(&req), compile(&req).unwrap());
    let full = encode_entry(&key, &unit.to_bytes_for(build, true));
    assert_eq!(
        read_entry(&full, &key, build, &js).err(),
        Some(DropReason::SourceInside)
    );
}

/// Unix: who may write into the directories and the files ([`Config::owner`]).
#[cfg(unix)]
pub fn only_the_files_of_the_user_are_read<F: Folder>() {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let root = fresh_dir("owner");
    let me = fs::metadata(&root).unwrap().uid();
    let open_as = |owner: u32| {
        let mut c = config(&root);
        c.owner = Some(owner);
        open_with_id_text(c, &default_id_text())
            .unwrap()
            .through::<F>()
    };
    let cache = open_as(me);
    cache.check_folder().unwrap();
    let (path, _) = store_one(&cache, 100);
    cache.check_folder().unwrap();
    let text = program(100, 400);
    let key = cache.key(&script(&text));
    let hit = |cache: &Cache<F>| matches!(cache.lookup(&key, &text), Lookup::Hit(_));
    assert!(hit(&cache));
    let mode =
        |p: &std::path::Path, m| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
    for (m, good) in [(0o644, true), (0o620, false), (0o602, false), (0o600, true)] {
        mode(&path, m);
        assert_eq!(hit(&cache), good, "{m:o}");
    }
    for (dir, m) in [
        (root.clone(), 0o775),
        (root.join("cc1"), 0o1777),
        (cache.dir().to_path_buf(), 0o702),
    ] {
        mode(&dir, m);
        let why = cache.check_folder().unwrap_err();
        assert!(matches!(why, BadFolder::Unsafe(_)));
        assert!(
            why.to_string().starts_with(&dir.display().to_string()),
            "{why}"
        );
        mode(&dir, 0o700);
        cache.check_folder().unwrap();
    }
    // Another user (root may read what this user stored only if this user is root).
    if me != 0 {
        let other = open_as(me + 1);
        let why = other.check_folder().unwrap_err().to_string();
        assert!(why.ends_with("it belongs to another user"), "{why}");
        assert!(!hit(&other));
        // Its store does not write into this directory.
        let text = program(101, 400);
        let req = script(&text);
        assert_eq!(
            other.store(&other.key(&req), &compile(&req).unwrap()),
            Stored::Failed
        );
    }
}

/// The sweep never follows a link: a linked build directory, a linked 2-hex directory and a
/// linked `cc1` are passed over, so no file outside the cache tree is removed.
#[cfg(unix)]
pub fn the_sweep_never_follows_links<F: Folder>() {
    use std::os::unix::fs::symlink;

    let base = fresh_dir("sweep-links");
    let now = SystemTime::now();
    let later = now + Duration::from_secs(365 * 24 * 3600);
    let two_hours_ago = now - Duration::from_secs(7200);
    // Outside the cache: a 2-hex directory with an old temp file and an entry.
    let outside = base.join("outside");
    let outside_ab = outside.join("ab");
    fs::create_dir_all(&outside_ab).unwrap();
    let old_temp = outside_ab.join("x.tmp");
    let entry = outside_ab.join("y.ep9cc");
    fs::write(&old_temp, b"keep").unwrap();
    fs::write(&entry, b"keep").unwrap();
    set_mtime(&old_temp, two_hours_ago);
    let root = base.join("root");
    let cache = open_in(&root, &default_id_text()).through::<F>();
    let text = program(30, 100);
    let key = cache.key(&script(&text));
    assert_eq!(
        cache.store(&key, &compile(&script(&text)).unwrap()),
        Stored::Written
    );
    // A linked build directory, and a linked 2-hex directory in this build's directory.
    symlink(&outside, root.join("cc1").join("f".repeat(32))).unwrap();
    symlink(&outside_ab, cache.dir().join("cd")).unwrap();
    let mut c = config(&root);
    c.max_bytes = 0;
    let capped = open_with_id_text(c, &default_id_text())
        .unwrap()
        .through::<F>();
    let s = capped.sweep(later);
    assert!(old_temp.exists() && entry.exists(), "{s:?}");
    assert!(!cache.entry_path(&key).exists(), "this build's entry goes");
    assert_eq!((s.files, s.bytes), (1, 0));

    // A root whose `cc1` is a link: no sweep at all.
    let outside2 = base.join("outside2");
    let build2 = outside2.join("0".repeat(32));
    fs::create_dir_all(build2.join("ab")).unwrap();
    let z = build2.join("ab").join("z.tmp");
    fs::write(&z, b"keep").unwrap();
    set_mtime(&z, two_hours_ago);
    let root2 = base.join("root2");
    fs::create_dir_all(&root2).unwrap();
    symlink(&outside2, root2.join("cc1")).unwrap();
    let mut c = config(&root2);
    c.max_bytes = 0;
    let linked = open_with_id_text(c, &default_id_text())
        .unwrap()
        .through::<F>();
    assert_eq!(linked.sweep(later), Swept::default());
    assert!(z.exists() && build2.exists());
}

/// The size pass never removes a temp file younger than an hour: its writer may still rename
/// it.
pub fn the_sweep_keeps_young_temp_files<F: Folder>() {
    let root = fresh_dir("sweep-young-temp");
    let cache = open_in(&root, &default_id_text()).through::<F>();
    let text = program(31, 100);
    let key = cache.key(&script(&text));
    assert_eq!(
        cache.store(&key, &compile(&script(&text)).unwrap()),
        Stored::Written
    );
    let path = cache.entry_path(&key);
    let temp = path.with_extension("7.8.tmp");
    fs::write(&temp, vec![0u8; 4096]).unwrap();
    set_mtime(&path, SystemTime::now() - Duration::from_secs(100));
    // The log of a sweep that was cut off in front of its rename.
    let logs = ["log.7.8.tmp", "log.7.9.tmp"].map(|name| root.join("cc1").join(name));
    for log in &logs {
        fs::write(log, [0u8; 16]).unwrap();
    }
    set_mtime(&logs[0], SystemTime::now() - Duration::from_secs(3700));
    let mut c = config(&root);
    c.max_bytes = 0;
    let capped = open_with_id_text(c, &default_id_text())
        .unwrap()
        .through::<F>();
    let s = capped.sweep(SystemTime::now());
    assert!(!path.exists(), "the entry goes");
    assert!(temp.exists(), "a young temp file stays");
    assert!(!logs[0].exists() && logs[1].exists());
    assert_eq!((s.files, s.bytes), (2, 0));
}

/// An entry that somebody has just stored stays, also over the cap: two processes that sweep at once do not take
/// each other's entries out.
pub fn a_fresh_entry_stays_in_a_sweep<F: Folder>() {
    let root = fresh_dir("sweep-fresh");
    let cache = open_in(&root, &default_id_text()).through::<F>();
    let (old, _) = store_one(&cache, 120);
    let (fresh, len) = store_one(&cache, 121);
    let now = SystemTime::now();
    set_mtime(&old, now - Duration::from_secs(100));
    let mut c = config(&root);
    c.max_bytes = 1 << 20;
    let capped = open_with_id_text(c, &default_id_text())
        .unwrap()
        .through::<F>();
    // The sum is over the cap: another process stored a lot.
    write_log(&root, &[(now_in_seconds(), 2 << 20)]);
    let (new, new_len) = store_one(&capped, 122);
    assert!(old.exists(), "the folder is not over the cap");
    assert_eq!(log_of(&root)[0].1, size_of(&old) + len + new_len);
    c = config(&root);
    c.max_bytes = 0;
    let s = open_with_id_text(c, &default_id_text())
        .unwrap()
        .through::<F>()
        .sweep(SystemTime::now());
    assert!(!old.exists() && fresh.exists() && new.exists());
    assert_eq!((s.files, s.bytes, s.whole), (1, len + new_len, true));
}

/// The end of a program does not wait for a sweep of a large folder: each sweep then reads a part, and takes out the
/// share of it that is too much, until the folder is small enough. No fresh entry goes.
pub fn a_sweep_that_is_cut_off_does_a_part_of_the_work<F: Folder>() {
    let root = fresh_dir("sweep-part");
    let cache = open_in(&root, &default_id_text()).through::<F>();
    let (fresh, _) = store_one(&cache, 130);
    let now = SystemTime::now();
    let dir = cache.dir().to_path_buf();
    for part in 0..256 {
        let part = dir.join(format!("{part:02x}"));
        fs::create_dir_all(&part).unwrap();
        for i in 0..8 {
            let path = part.join(format!("{i}.ep9cc"));
            fs::write(&path, b"an entry").unwrap();
            set_mtime(&path, now - Duration::from_secs(1000 + i));
        }
    }
    let count = || files_below(&dir).len() as u64;
    let mut c = config(&root);
    c.max_bytes = 4096 * 1950;
    let mut left = count();
    assert_eq!(left, 2049);
    write_log(&root, &[(now_in_seconds(), left * 4096)]);
    let (mut parts, mut stored) = (0, vec![fresh]);
    while left > 1950 {
        // A run at its end, whose time is over.
        let run = open_with_id_text(c.clone(), &default_id_text())
            .unwrap()
            .through::<F>();
        let text = program(1000 + parts, 400);
        let req = script(&text);
        let key = run.key(&req);
        let entry = run.prepare(&key, &compile(&req).unwrap()).ok().unwrap();
        assert!(run.begin());
        assert_eq!(run.write(&entry), Stored::Written);
        run.hurry(Duration::ZERO);
        let s = run.settle().unwrap();
        stored.push(run.entry_path(&key));
        assert!(!s.whole && (1..=8).contains(&s.files), "{s:?}");
        assert_eq!(count(), left + 1 - s.files, "smaller each time: {s:?}");
        left = count();
        // The log knows it.
        assert_eq!(log_of(&root), [(log_of(&root)[0].0, left * 4096)]);
        assert!(!root.join("cc1").join("lock").exists());
        parts += 1;
    }
    assert!(parts > 9, "{parts}");
    // With time it goes to 3/4 of the cap at once.
    write_log(&root, &[(now_in_seconds(), 4096 * 1951)]);
    let run = open_with_id_text(c, &default_id_text())
        .unwrap()
        .through::<F>();
    stored.push(store_one(&run, 131).0);
    assert_eq!(count(), 1462);
    assert!(stored.iter().all(|path| path.exists()));
}

/// A disk that stands still in the middle of a sweep: [`Paths`], but the removal number [`STUCK_AT`] of an entry waits
/// until [`STUCK`] says go. And a folder with the file [`IGNORED`] in it is on a volume that ignores its owners.
pub struct Stuck(Paths);

const IGNORED: &str = "owners-ignored";

static STUCK: (Mutex<(u32, bool)>, Condvar) = (Mutex::new((0, false)), Condvar::new());
const STUCK_AT: u32 = 3;

impl Folder for Stuck {
    fn open(path: &Path) -> io::Result<Stuck> {
        Paths::open(path).map(Stuck)
    }
    fn folder(&self, name: &str) -> io::Result<Stuck> {
        self.0.folder(name).map(Stuck)
    }
    fn make_folder(&self, name: &str) -> io::Result<()> {
        self.0.make_folder(name)
    }
    fn facts(&self) -> io::Result<Facts> {
        self.0.facts()
    }
    fn facts_of(&self, name: &str) -> io::Result<Facts> {
        self.0.facts_of(name)
    }
    fn is_at(&self, path: &Path) -> bool {
        self.0.is_at(path)
    }
    fn keeps_owners(&self) -> bool {
        self.0.facts_of(IGNORED).is_err()
    }
    fn keeps_owners_at(path: &Path) -> bool {
        !path.join(IGNORED).exists()
    }
    fn file(&self, name: &str, open: Open) -> io::Result<fs::File> {
        self.0.file(name, open)
    }
    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        self.0.rename(from, to)
    }
    fn remove_file(&self, name: &str) -> io::Result<()> {
        if name.ends_with(".ep9cc") {
            let (state, wake) = &STUCK;
            let mut state = state.lock().unwrap();
            state.0 += 1;
            wake.notify_all();
            if state.0 == STUCK_AT {
                drop(wake.wait_while(state, |s| !s.1).unwrap());
            }
        }
        self.0.remove_file(name)
    }
    fn remove_folder(&self, name: &str) -> io::Result<()> {
        self.0.remove_folder(name)
    }
    fn names(&self) -> io::Result<Vec<(String, bool)>> {
        self.0.names()
    }
    fn files(&self) -> io::Result<Vec<(String, Facts)>> {
        self.0.files()
    }
}

/// The program ends while the disk stands still in its sweep: the lock goes back, and the next process sweeps. The
/// sweep that was left takes nothing more of the other one away, also not its lock.
#[test]
fn a_sweep_that_is_left_gives_its_lock_back() {
    let root = fresh_dir("sweep-left");
    let first = open_in(&root, &default_id_text());
    let (path, len) = store_one(&first, 150);
    let hour = SystemTime::now() - Duration::from_secs(3600);
    set_mtime(&path, hour);
    for n in 151..160 {
        set_mtime(&store_one(&first, n).0, hour);
    }
    let count = || files_below(first.dir()).len() as u64;
    assert_eq!(count(), 10);
    let lock = root.join("cc1").join("lock");
    let mut c = config(&root);
    c.max_bytes = 6 * len;
    write_log(&root, &[(now_in_seconds(), 10 * len)]);
    let run = open_with_id_text(c.clone(), &default_id_text()).unwrap();
    let run = run.through::<Stuck>();
    // (Also if this test fails: the scope waits for its thread.)
    struct GoOn;
    impl Drop for GoOn {
        fn drop(&mut self) {
            STUCK.0.lock().unwrap().1 = true;
            STUCK.1.notify_all();
        }
    }
    std::thread::scope(|threads| {
        let (state, wake) = &STUCK;
        let go_on = GoOn;
        threads.spawn(|| store_one(&run, 160));
        let at = wake.wait_while(state.lock().unwrap(), |s| s.0 < STUCK_AT);
        drop(at.unwrap());
        assert!(lock.exists(), "it sweeps");
        assert_eq!(count(), 9, "10, and 1 new, and 2 are gone");
        run.hurry(Duration::ZERO);
        run.leave();
        assert!(!lock.exists());
        // The log has the old sum: the next process that stores goes on.
        let next = open_with_id_text(c.clone(), &default_id_text()).unwrap();
        store_one(&next, 161);
        assert!(!lock.exists());
        assert!(count() < 7, "{}", count());
        // Another process sweeps when the disk goes on.
        fs::write(&lock, b"").unwrap();
        drop(go_on);
    });
    assert!(lock.exists(), "the lock of the other process");
    // After its end is over no sweep begins: nobody would give its lock back.
    fs::remove_file(&lock).unwrap();
    write_log(&root, &[(now_in_seconds(), 100 * len)]);
    store_one(&run, 162);
    assert!(!lock.exists());
}

/// Unix: each folder of the cache is on a volume that says who owns a file, and a link to the root too.
#[cfg(unix)]
#[test]
fn a_volume_that_ignores_owners_has_no_cache() {
    use std::os::unix::fs::{MetadataExt as _, symlink};
    let base = fresh_dir("no-owners");
    let me = fs::metadata(&base).unwrap().uid();
    let open_at = |root: &str, owner: Option<u32>| {
        let mut c = config(&base.join(root));
        c.owner = owner;
        let cache = open_with_id_text(c, &default_id_text()).unwrap();
        cache.through::<Stuck>()
    };
    let why = |root: &str| {
        let r = open_at(root, Some(me)).check_folder();
        r.map_err(|why| why.to_string())
    };
    let cache = open_at("root", Some(me));
    store_one(&cache, 170);
    fs::create_dir(base.join("links")).unwrap();
    symlink(base.join("root"), base.join("links").join("link")).unwrap();
    assert_eq!((why("root"), why("links/link")), (Ok(()), Ok(())));
    let want = "its volume ignores the owners of files";
    for folder in [
        base.join("root"),
        base.join("root").join("cc1"),
        cache.dir().into(),
    ] {
        fs::write(folder.join(IGNORED), "").unwrap();
        for root in ["root", "links/link"] {
            let why = why(root).unwrap_err();
            assert!(why.ends_with(want), "{why}");
            assert!(root == "links/link" || why.starts_with(&*folder.to_string_lossy()));
            assert!(!open_at(root, Some(me)).begin());
        }
        assert!(open_at("root", None).check_folder().is_ok(), "nobody looks");
        fs::remove_file(folder.join(IGNORED)).unwrap();
    }
    fs::write(base.join("links").join(IGNORED), "").unwrap();
    assert!(why("links/link").unwrap_err().ends_with(want));
    assert_eq!(why("root"), Ok(()));
}

/// Unix: only a file of this user with one name is an entry or a log. A link counts for nothing, also one of this
/// user to a right entry: another user can put a link to such a file too.
#[cfg(unix)]
pub fn a_link_or_a_second_name_is_no_entry_and_no_log<F: Folder>() {
    use std::os::unix::fs::{MetadataExt as _, symlink};
    let root = fresh_dir("links");
    let mut c = config(&root);
    c.owner = Some(fs::metadata(&root).unwrap().uid());
    let cache = open_with_id_text(c, &default_id_text())
        .unwrap()
        .through::<F>();
    let (path, _) = store_one(&cache, 140);
    let text = program(140, 400);
    let key = cache.key(&script(&text));
    let hit = || matches!(cache.lookup(&key, &text), Lookup::Hit(_));
    assert!(hit());
    let (part, outside) = (path.parent().unwrap(), root.join("outside"));
    // A link to the entry, by its file and by its folder.
    fs::rename(&path, &outside).unwrap();
    symlink(&outside, &path).unwrap();
    assert!(!hit());
    fs::remove_file(&path).unwrap();
    // A second name of the entry.
    fs::hard_link(&outside, &path).unwrap();
    assert!(!hit());
    fs::remove_file(&outside).unwrap();
    assert!(hit());
    if !is_by_path::<F>() {
        let moved = root.join("moved");
        fs::rename(part, &moved).unwrap();
        symlink(&moved, part).unwrap();
        assert!(!hit());
        fs::remove_file(part).unwrap();
        fs::rename(&moved, part).unwrap();
        assert!(hit());
    }
    // The log: the file behind the link, or with the second name, gets nothing, and a new log takes the place.
    let log = root.join("cc1").join("log");
    let notes = root.join("notes.txt");
    for (n, hard) in [(141, false), (142, true)] {
        fs::write(&notes, b"notes of this user").unwrap();
        fs::remove_file(&log).unwrap();
        if hard {
            fs::hard_link(&notes, &log).unwrap();
        } else {
            symlink(&notes, &log).unwrap();
        }
        store_one(&cache, n);
        assert_eq!(fs::read(&notes).unwrap(), b"notes of this user");
        assert!(fs::symlink_metadata(&log).unwrap().is_file());
        assert_eq!(log_of(&root).len(), 1);
    }
}

/// Whether `F` is [`Paths`]: there each step of a path can be a link.
#[cfg(unix)]
pub fn is_by_path<F: Folder>() -> bool {
    std::any::type_name::<F>() == std::any::type_name::<Paths>()
}

/// Unix: the root can be a link that this user or root made, and no other one. A slash at its end hides none.
#[cfg(unix)]
pub fn the_root_can_be_a_link_of_this_user<F: Folder>() {
    use std::os::unix::fs::{MetadataExt as _, symlink};
    let base = fresh_dir("root-link");
    let me = fs::metadata(&base).unwrap().uid();
    let open_at = |root: &str, owner: u32| {
        let mut c = config(&base.join(root));
        c.owner = Some(owner);
        open_with_id_text(c, &default_id_text())
            .unwrap()
            .through::<F>()
    };
    // (It leads to a folder that is not there yet.)
    symlink("real", base.join("one")).unwrap();
    symlink(base.join("one"), base.join("two")).unwrap();
    for (n, root) in ["two", "two/", "one/.", "real//"].into_iter().enumerate() {
        let cache = open_at(root, me);
        cache.check_folder().unwrap();
        let (path, _) = store_one(&cache, 150 + n as u32);
        assert!(
            path.canonicalize()
                .unwrap()
                .starts_with(base.join("real").canonicalize().unwrap())
        );
        if me != 0 {
            let why = open_at(root, me + 1).check_folder().unwrap_err();
            let want = if root == "real//" {
                "it belongs to another user"
            } else {
                "a link of another user"
            };
            assert!(why.to_string().ends_with(want), "{root}: {why}");
        }
    }
    symlink("circle", base.join("circle")).unwrap();
    let why = open_at("circle", me).check_folder().unwrap_err();
    assert!(matches!(why, BadFolder::NoFolder(..)), "{why}");
}

/// An entry that cannot fit under the size cap is not stored: else the sweep of the first
/// store would remove it right after the store gave `Written`.
pub fn an_entry_larger_than_the_cap_is_not_stored<F: Folder>() {
    let root = fresh_dir("cap-entry");
    let text = program(32, 2000);
    let req = script(&text);
    let unit = compile(&req).unwrap();
    let bound = unit_size_bound(&unit);
    let header = ENTRY_HEADER_SIZE as u64;
    for max_bytes in [100, bound + header - 1] {
        let mut c = config(&root);
        c.max_bytes = max_bytes;
        let small = open_with_id_text(c, &default_id_text())
            .unwrap()
            .through::<F>();
        let key = small.key(&req);
        assert_eq!(
            small.store(&key, &unit),
            Stored::Skipped(Skip::Size),
            "cap {max_bytes}"
        );
        assert!(!small.entry_path(&key).exists());
    }
    let mut c = config(&root);
    c.max_bytes = bound + header;
    let fits = open_with_id_text(c, &default_id_text())
        .unwrap()
        .through::<F>();
    let key = fits.key(&req);
    assert_eq!(fits.store(&key, &unit), Stored::Written);
    assert!(fits.entry_path(&key).exists(), "the sweep keeps it");
}

/// A store never removes a temp file that it did not make. On a name that exists (a writer in
/// another pid space, or a stopped writer whose pid came back) it takes the next name.
pub fn a_store_never_removes_a_temp_file_it_did_not_make<F: Folder>() {
    let cache = open("temp-clash").through::<F>();
    let text = program(33, 100);
    let req = script(&text);
    let key = cache.key(&req);
    let dir = cache.entry_path(&key).parent().unwrap().to_path_buf();
    fs::create_dir_all(&dir).unwrap();
    // The first 48 temp names of this process for this key: the counter is process-wide, and
    // this test binary makes fewer stores than that.
    let pid = std::process::id();
    let planted: Vec<_> = (0..48)
        .map(|n| dir.join(format!("{}.{pid}.{n}.tmp", key.hex())))
        .collect();
    for p in &planted {
        fs::write(p, b"another writer").unwrap();
    }
    assert_eq!(cache.store(&key, &compile(&req).unwrap()), Stored::Written);
    for p in &planted {
        assert_eq!(fs::read(p).unwrap(), b"another writer", "{}", p.display());
    }
    assert!(matches!(cache.lookup(&key, &text), Lookup::Hit(_)));
}

/// The cache makes its directories with mode 0o700 and its entries with mode 0o600: an entry
/// holds the string literals of the user's source.
#[cfg(unix)]
pub fn new_cache_dirs_and_entries_are_private<F: Folder>() {
    use std::os::unix::fs::PermissionsExt;

    let root = fresh_dir("private");
    let cache = open_in(&root, &default_id_text()).through::<F>();
    let text = program(34, 100);
    let key = cache.key(&script(&text));
    assert_eq!(
        cache.store(&key, &compile(&script(&text)).unwrap()),
        Stored::Written
    );
    let path = cache.entry_path(&key);
    let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let dirs = [
        root.join("cc1"),
        cache.dir().to_path_buf(),
        path.parent().unwrap().to_path_buf(),
    ];
    for d in &dirs {
        assert_eq!(mode(d) & 0o077, 0, "{}: {:o}", d.display(), mode(d));
    }
    assert_eq!(mode(&path) & 0o077, 0, "{:o}", mode(&path));
}

/// A lookup never reads a file longer than an entry can be: it drops it by length.
pub fn a_lookup_drops_a_file_over_the_entry_size_unread<F: Folder>() {
    let root = fresh_dir("oversize");
    let mut c = config(&root);
    c.max_unit_len = 4096;
    let cache = open_with_id_text(c, &default_id_text())
        .unwrap()
        .through::<F>();
    let text = program(35, 100);
    let key = cache.key(&script(&text));
    let path = cache.entry_path(&key);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    // A sparse file one byte over the largest entry (the envelope and 4,096 bytes).
    let f = fs::File::create(&path).unwrap();
    f.set_len(ENTRY_HEADER_SIZE as u64 + 4096 + 1).unwrap();
    drop(f);
    assert!(matches!(
        cache.lookup(&key, &text),
        Lookup::Drop(DropReason::Length)
    ));
    assert!(!path.exists());
}

/// A lookup reads only a regular file: a FIFO, or a link to a device, at the entry path is a
/// miss at once (a read would block, or never end). The store after it puts the entry in its
/// place.
#[cfg(unix)]
pub fn a_lookup_of_a_fifo_or_a_device_is_a_miss<F: Folder + 'static>() {
    use std::sync::{Arc, mpsc};

    let cache = Arc::new(open("fifo").through::<F>());
    let text = program(36, 100);
    let req = script(&text);
    let key = cache.key(&req);
    let unit = compile(&req).unwrap();
    let path = cache.entry_path(&key);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let fifo = std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .is_ok_and(|s| s.success());
    if fifo {
        // No writer ever opens the FIFO: a read of it would block for ever.
        let (tx, rx) = mpsc::channel();
        let (c, t) = (Arc::clone(&cache), text.clone());
        std::thread::spawn(move || {
            let _ = tx.send(matches!(c.lookup(&key, &t), Lookup::Miss));
        });
        let miss = rx
            .recv_timeout(Duration::from_secs(30))
            .expect("the lookup of a FIFO blocked");
        assert!(miss, "a FIFO is a miss");
        fs::remove_file(&path).unwrap();
    } else {
        eprintln!("no mkfifo here: the FIFO part is skipped");
    }
    std::os::unix::fs::symlink("/dev/null", &path).unwrap();
    assert!(matches!(cache.lookup(&key, &text), Lookup::Miss));
    assert_eq!(cache.store(&key, &unit), Stored::Written);
    assert!(fs::symlink_metadata(&path).unwrap().is_file());
    assert!(matches!(cache.lookup(&key, &text), Lookup::Hit(_)));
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

/// The tests of the folder with the form `$F` of [`Folder`]; `$at` is the path of this file as a module.
/// (`crates/ep9_cli/tests/store.rs` runs them with the open folders of the binary.)
macro_rules! folder_tests {
    ($at:path, $F:ty) => {
        folder_tests! { @ $at, $F:
            a_hit_writes_nothing
            a_store_failure_ends_the_stores
            the_sweep_removes_old_builds_temp_files_and_the_oldest_entries
            a_store_sweeps_when_the_log_says_so
            a_full_folder_loses_its_oldest_entries
            a_store_does_not_wait_for_the_sweep_of_another_process
            a_store_in_parts
            the_sweep_keeps_young_temp_files
            an_entry_larger_than_the_cap_is_not_stored
            a_store_never_removes_a_temp_file_it_did_not_make
            a_lookup_drops_a_file_over_the_entry_size_unread
            a_fresh_entry_stays_in_a_sweep
            a_sweep_that_is_cut_off_does_a_part_of_the_work
        }
        #[cfg(unix)]
        folder_tests! { @ $at, $F:
            a_store_over_a_bad_entry_in_a_read_only_dir_fails
            only_the_files_of_the_user_are_read
            the_sweep_never_follows_links
            new_cache_dirs_and_entries_are_private
            a_lookup_of_a_fifo_or_a_device_is_a_miss
            a_link_or_a_second_name_is_no_entry_and_no_log
            the_root_can_be_a_link_of_this_user
        }
    };
    (@ $at:path, $F:ty: $($name:ident)*) => {$(
        #[test]
        fn $name() {
            use $at as tests;
            tests::$name::<$F>();
        }
    )*};
}

mod by_path {
    folder_tests!(super, ep9_unit::cache::Paths);
}

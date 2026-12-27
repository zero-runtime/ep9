//! The store of the code cache with the open folders of the binary (`src/code_cache/files.rs`): the tests of
//! `crates/ep9_unit/tests/cache.rs`, which run by path there, and what only open folders can do.
#![cfg(unix)]

#[path = "../src/code_cache/files.rs"]
mod files;
#[macro_use]
#[path = "../../ep9_unit/tests/cache.rs"]
mod cache;

mod by_handle {
    folder_tests!(crate::cache, crate::files::Handle);
}

use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use cache::a1::{self, default_id_text};
use ep9_bytecode::VerifiedUnit;
use ep9_unit::cache::{BadFolder, Cache, Key, Lookup, Stored, open_with_id_text};
use files::Handle;

/// A program and its unit.
struct Code {
    text: String,
    key: Key,
    unit: VerifiedUnit,
}

impl Code {
    fn new(cache: &Cache<Handle>, seed: u32) -> Code {
        let text = a1::program(seed, 2000);
        let request = a1::script(&text);
        let (key, unit) = (cache.key(&request), a1::compile(&request).unwrap());
        Code { text, key, unit }
    }

    fn hits(&self, cache: &Cache<Handle>) -> bool {
        matches!(cache.lookup(&self.key, &self.text), Lookup::Hit(_))
    }

    /// A run that stores it.
    fn store(&self, cache: &Cache<Handle>) -> Stored {
        cache.store(&self.key, &self.unit)
    }
}

/// A cache in `root` that looks who owns the files.
fn open(root: &Path) -> Cache<Handle> {
    let mut c = a1::config(root);
    c.owner = files::user();
    open_with_id_text(c, &default_id_text()).unwrap().through()
}

/// All files below `dir` with their bytes.
fn all(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for e in fs::read_dir(dir).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            found.extend(all(&e.path()));
        } else {
            found.push((e.path(), fs::read(e.path()).unwrap()));
        }
    }
    found.sort();
    found
}

#[test]
fn the_user_owns_the_files_of_the_process() {
    let dir = a1::fresh_dir("user");
    assert_eq!(files::user(), Some(fs::metadata(dir).unwrap().uid()));
}

/// A program can run for days: the folder that was right at its start can be cleaned away meanwhile, and another
/// one can take its place. No lookup reads that one, and nothing is written into it, before it passed all checks.
#[test]
fn a_folder_in_the_place_of_the_checked_one_is_not_used() {
    let dir = a1::fresh_dir("swap");
    let (mine, theirs) = (dir.join("a/cc1"), dir.join("b/cc1"));
    let (cache, other) = (open(&dir.join("a")), open(&dir.join("b")));
    let (one, two) = (Code::new(&cache, 91), Code::new(&cache, 92));
    assert_eq!(
        (one.store(&cache), one.store(&other)),
        (Stored::Written, Stored::Written)
    );
    assert!(one.hits(&cache) && one.hits(&other));

    // It is only gone: a miss, and the next store makes it again.
    fs::remove_dir_all(&mine).unwrap();
    assert!(!one.hits(&cache));
    assert_eq!(one.store(&cache), Stored::Written);
    assert!(one.hits(&cache) && mine.join("log").exists());

    // The same between two writes of a batch.
    let entry = cache.prepare(&two.key, &two.unit).ok().unwrap();
    assert!(cache.begin());
    fs::remove_dir_all(&mine).unwrap();
    assert_eq!(cache.write(&entry), Stored::Written);
    assert!(two.hits(&cache) && !one.hits(&cache));
    assert!(!cache.is_settled());

    // Data of this user in its place, with a right entry for this program: by a link, or as a folder that others can
    // write. The bytes of the log that are still to come go nowhere.
    let before = all(&theirs);
    for link in [true, false] {
        fs::remove_dir_all(&mine).unwrap();
        if link {
            symlink(&theirs, &mine).unwrap();
        } else {
            fs::rename(&theirs, &mine).unwrap();
            fs::set_permissions(&mine, fs::Permissions::from_mode(0o777)).unwrap();
        }
        assert!(!one.hits(&cache), "{link}");
        assert_eq!(cache.settle(), None);
        // (A cache of its own for the store: one that fails ends the stores.)
        let late = open(&dir.join("a"));
        assert!(matches!(late.check_folder(), Err(BadFolder::Unsafe(_))));
        assert!(!one.hits(&late));
        assert_eq!(two.store(&late), Stored::Failed);
        if link {
            assert_eq!(all(&theirs), before);
            fs::remove_file(&mine).unwrap();
            assert_eq!(one.store(&cache), Stored::Written);
        } else {
            assert_eq!(all(&mine).len(), before.len());
        }
    }
    // The store asks again too, and stores nothing.
    assert_eq!(two.store(&cache), Stored::Failed);
    assert!(!one.hits(&cache) && !two.hits(&cache));

    // A right folder: the next cache takes it.
    fs::set_permissions(&mine, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(one.hits(&open(&dir.join("a"))));
}

/// A new folder can get the number of one that is gone. The open folder keeps its number, so no new one is taken for
/// it: also a folder with an entry for this program, made at once, is not read.
#[test]
fn a_new_folder_with_an_old_number_is_not_used() {
    let dir = a1::fresh_dir("numbers");
    let (cache, other) = (open(&dir.join("a")), open(&dir.join("b")));
    let code = Code::new(&cache, 93);
    assert_eq!(code.store(&other), Stored::Written);
    let (path, bytes) = (cache.entry_path(&code.key), other.entry_path(&code.key));
    let bytes = fs::read(bytes).unwrap();
    for _ in 0..50 {
        assert_eq!(code.store(&cache), Stored::Written);
        assert!(code.hits(&cache));
        fs::remove_dir_all(dir.join("a")).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert!(!code.hits(&cache));
        fs::remove_dir_all(dir.join("a")).unwrap();
    }
}

/// The folder has its place, but another one above it has a new name: the open one goes on, and the next store
/// looks at the path.
#[test]
fn a_folder_that_moved_is_left() {
    let dir = a1::fresh_dir("moved");
    let cache = open(&dir.join("a"));
    let (one, two) = (Code::new(&cache, 94), Code::new(&cache, 95));
    assert_eq!(one.store(&cache), Stored::Written);
    fs::rename(dir.join("a"), dir.join("b")).unwrap();
    assert!(one.hits(&cache), "it is the folder that was checked");
    assert_eq!(two.store(&cache), Stored::Written);
    assert!(cache.entry_path(&two.key).exists());
    assert!(two.hits(&cache) && !one.hits(&cache));
    assert!(!two.hits(&open(&dir.join("b"))) && one.hits(&open(&dir.join("b"))));
}

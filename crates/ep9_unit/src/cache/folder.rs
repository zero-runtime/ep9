//! How the cache reaches its files: an open folder ([`Folder`]), and the check of who can write into it (module
//! doc of [`super`], "Trust").
//!
//! This crate makes no calls of the system of its own (`deny(unsafe_code)`), and std has no open folder. So the
//! binary gives one on Linux and macOS (`crates/ep9_cli/src/code_cache/files.rs`). [`Paths`] is the form with
//! std only: for Windows, and for the tests of this crate.

use core::fmt;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::STORE_DIR;

/// What has a name in a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// A regular file.
    File,
    /// A folder.
    Folder,
    /// A link, a pipe, a device.
    Other,
}

/// What the system says about a file or a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    /// Its kind.
    pub what: What,
    /// The user id of its owner (Unix, as the next 2).
    pub owner: u32,
    /// Its rights.
    pub mode: u32,
    /// How many names it has.
    pub links: u64,
    /// Its bytes.
    pub len: u64,
    /// The time of its last use, where the file system keeps it.
    pub used: SystemTime,
    /// The time of its last change.
    pub written: SystemTime,
}

impl From<&fs::Metadata> for Facts {
    fn from(md: &fs::Metadata) -> Facts {
        #[cfg(unix)]
        let (owner, mode, links) = {
            use std::os::unix::fs::MetadataExt as _;
            (md.uid(), md.mode(), md.nlink())
        };
        #[cfg(not(unix))]
        let (owner, mode, links) = (0, 0, 1);
        let written = md.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        Facts {
            what: what(md.file_type()),
            owner,
            mode,
            links,
            len: md.len(),
            used: md.accessed().unwrap_or(written),
            written,
        }
    }
}

fn what(kind: fs::FileType) -> What {
    if kind.is_file() {
        What::File
    } else if kind.is_dir() {
        What::Folder
    } else {
        What::Other
    }
}

/// How [`Folder::file`] opens a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    /// To read. The open of a pipe or a device does not wait.
    Read,
    /// To write at its end. A file that is not there is made.
    Append,
    /// A new one, to write. An error if the name is there.
    New,
}

/// An open folder. Each name is one name in it, and a link in the place of a file or a folder does not open:
/// on Linux and macOS it stays the folder that was opened, whatever somebody puts at its path.
///
/// What it makes is for this user only: 0o700 and 0o600.
pub trait Folder: Sized + Send + Sync {
    /// Opens the folder `path`.
    fn open(path: &Path) -> io::Result<Self>;
    /// Opens the folder `name` in this one. ([`Paths`] asks the system for nothing here: [`Folder::facts`] does.)
    fn folder(&self, name: &str) -> io::Result<Self>;
    /// Makes the folder `name` in this one.
    fn make_folder(&self, name: &str) -> io::Result<()>;
    /// The facts of this folder.
    fn facts(&self) -> io::Result<Facts>;
    /// The facts of `name` itself, not of what a link names.
    fn facts_of(&self, name: &str) -> io::Result<Facts>;
    /// Whether `path` leads to this folder now.
    fn is_at(&self, path: &Path) -> bool;
    /// Whether the volume of this folder says who owns a file. macOS can mount one with its owners ignored: there each
    /// user is told that he owns all of it.
    fn keeps_owners(&self) -> bool;
    /// The same for the volume that has the folder `path`.
    fn keeps_owners_at(path: &Path) -> bool;
    /// Opens the file `name`.
    fn file(&self, name: &str, open: Open) -> io::Result<fs::File>;
    /// Opens the file `name` in the folder `folder` of this one, to read. (The step of each hit.)
    fn file_in(&self, folder: &str, name: &str) -> io::Result<fs::File> {
        self.folder(folder)?.file(name, Open::Read)
    }
    /// Gives the file `from` the name `to`. The file that had the name goes away.
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    /// Takes away the file or the link `name`.
    fn remove_file(&self, name: &str) -> io::Result<()>;
    /// Takes away the empty folder `name`.
    fn remove_folder(&self, name: &str) -> io::Result<()>;
    /// The names in this folder that are UTF-8, and which ones are folders (a link is none).
    fn names(&self) -> io::Result<Vec<(String, bool)>>;
    /// The regular files in this folder.
    fn files(&self) -> io::Result<Vec<(String, Facts)>>;
}

/// A folder by its path, with std only. Between two calls another program can put another folder there, if it
/// can write into the one above.
#[derive(Debug)]
pub struct Paths(PathBuf);

impl Folder for Paths {
    fn open(path: &Path) -> io::Result<Paths> {
        // (Windows: nobody looks at the maker of a link, so it is followed here.)
        let md = if cfg!(unix) {
            fs::symlink_metadata(path)?
        } else {
            fs::metadata(path)?
        };
        if md.is_dir() {
            Ok(Paths(path.to_path_buf()))
        } else {
            Err(ErrorKind::NotADirectory.into())
        }
    }

    fn folder(&self, name: &str) -> io::Result<Paths> {
        Ok(Paths(self.0.join(name)))
    }

    fn make_folder(&self, name: &str) -> io::Result<()> {
        private_folders().create(self.0.join(name))
    }

    fn facts(&self) -> io::Result<Facts> {
        fs::symlink_metadata(&self.0).map(|md| Facts::from(&md))
    }

    fn facts_of(&self, name: &str) -> io::Result<Facts> {
        fs::symlink_metadata(self.0.join(name)).map(|md| Facts::from(&md))
    }

    fn is_at(&self, path: &Path) -> bool {
        path == self.0 && fs::symlink_metadata(path).is_ok_and(|md| md.is_dir())
    }

    // (std cannot ask this. Only the tests of this crate look at owners by a path.)
    fn keeps_owners(&self) -> bool {
        true
    }

    fn keeps_owners_at(_path: &Path) -> bool {
        true
    }

    fn file(&self, name: &str, open: Open) -> io::Result<fs::File> {
        let path = self.0.join(name);
        if open != Open::New {
            // Before the open: that of a pipe waits for the other end.
            let md = if cfg!(unix) {
                fs::symlink_metadata(&path)
            } else {
                fs::metadata(&path)
            };
            match md {
                Ok(md) if !md.is_file() => return Err(ErrorKind::InvalidInput.into()),
                Err(e) if open == Open::Read => return Err(e),
                _ => {}
            }
        }
        let mut options = fs::OpenOptions::new();
        match open {
            Open::Read => options.read(true),
            Open::Append => options.append(true).create(true),
            Open::New => options.write(true).create_new(true),
        };
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(path)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        fs::rename(self.0.join(from), self.0.join(to))
    }

    fn remove_file(&self, name: &str) -> io::Result<()> {
        fs::remove_file(self.0.join(name))
    }

    fn remove_folder(&self, name: &str) -> io::Result<()> {
        fs::remove_dir(self.0.join(name))
    }

    fn names(&self) -> io::Result<Vec<(String, bool)>> {
        let entry = |e: fs::DirEntry| {
            let name = e.file_name().into_string().ok()?;
            Some((name, e.file_type().ok()?.is_dir()))
        };
        Ok(fs::read_dir(&self.0)?.flatten().filter_map(entry).collect())
    }

    fn files(&self) -> io::Result<Vec<(String, Facts)>> {
        // (Of the file itself, never of what a link names. It is no call of the system on Windows.)
        let entry = |e: fs::DirEntry| {
            let facts = Facts::from(&e.metadata().ok()?);
            let name = e.file_name().into_string().ok()?;
            (facts.what == What::File).then_some((name, facts))
        };
        Ok(fs::read_dir(&self.0)?.flatten().filter_map(entry).collect())
    }
}

/// A builder of folders for this user only (Unix): an entry holds the string literals of the user's source.
fn private_folders() -> fs::DirBuilder {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut b = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b
}

// ---- the folders of the cache ----------------------------------------------------------------

/// Why the folder of the cache is not used; the text names the folder.
#[derive(Debug)]
pub enum BadFolder {
    /// The root is no folder, or the system does not let this process open or make one.
    NoFolder(String, io::Error),
    /// Somebody else can write into it, or something else has the name of a folder of the cache (module doc
    /// of [`super`], "Trust").
    Unsafe(String),
}

impl fmt::Display for BadFolder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFolder(name, why) => write!(f, "{name}: {why}"),
            Self::Unsafe(why) => f.write_str(why),
        }
    }
}

/// The folders of the cache, open and checked.
pub(super) struct Place<F> {
    /// `<root>/cc1`.
    pub(super) store: F,
    /// `<root>/cc1/<build id>`.
    pub(super) build: F,
}

/// Who asks for the folders, and for which ones.
#[derive(Clone, Copy)]
pub(super) struct Asked<'a> {
    pub(super) root: &'a Path,
    /// The name of the folder of the build.
    pub(super) build: &'a str,
    /// The user (`None`: nobody looks who can write).
    pub(super) owner: Option<u32>,
    /// Makes the folders that are not there.
    pub(super) make: bool,
}

/// So many links one after the other lead to the root.
const MOST_LINKS: usize = 8;

impl Asked<'_> {
    /// Opens the root, the store in it and the folder of the build in that one, and checks each open one.
    /// `None`: one is not there.
    pub(super) fn open<F: Folder>(self) -> Result<Option<Place<F>>, BadFolder> {
        let Some(root) = self.root::<F>()? else {
            return Ok(None);
        };
        let path = self.root.join(STORE_DIR);
        let Some(store) = self.below(&root, STORE_DIR, &path)? else {
            return Ok(None);
        };
        let build = self.below(&store, self.build, &path.join(self.build))?;
        Ok(build.map(|build| Place { store, build }))
    }

    /// The root can be a link, if this user or root made it: that one leads where they want.
    fn root<F: Folder>(self) -> Result<Option<F>, BadFolder> {
        // (With a slash at its end the path of a link leads through it, and nobody would see the link.)
        let mut path: PathBuf = self.root.components().collect();
        let mut made = false;
        for _ in 0..MOST_LINKS {
            let bad = |e| BadFolder::NoFolder(path.display().to_string(), e);
            let error = match F::open(&path).and_then(with_facts) {
                Ok((folder, facts)) => {
                    let name = path.display();
                    return self.checked(folder, &facts, &name, true).map(Some);
                }
                Err(e) if e.kind() == ErrorKind::NotFound && !self.make => return Ok(None),
                Err(e) if e.kind() == ErrorKind::NotFound && !made => {
                    made = true;
                    private_folders()
                        .recursive(true)
                        .create(&path)
                        .map_err(bad)?;
                    continue;
                }
                Err(e) => e,
            };
            let link = fs::symlink_metadata(&path).ok();
            let Some(link) = link.filter(|md| md.is_symlink()) else {
                return Err(bad(error));
            };
            let above = path.parent().filter(|above| *above != Path::new(""));
            if self.owner.is_some() && !F::keeps_owners_at(above.unwrap_or(Path::new("."))) {
                let name = path.display();
                return Err(BadFolder::Unsafe(format!(
                    "{name}: a link, and {NO_OWNERS}"
                )));
            }
            if !is_of(&Facts::from(&link), self.owner) {
                let name = path.display();
                return Err(BadFolder::Unsafe(format!("{name}: a link of another user")));
            }
            let to = fs::read_link(&path).map_err(bad)?;
            path = path.with_file_name(to).components().collect();
        }
        let name = path.display().to_string();
        Err(BadFolder::NoFolder(
            name,
            io::Error::other("too many links"),
        ))
    }

    /// The folder `name` in `above`; its path is only for the text of an error.
    fn below<F: Folder>(self, above: &F, name: &str, path: &Path) -> Result<Option<F>, BadFolder> {
        let mut made = false;
        loop {
            let bad = |e| BadFolder::NoFolder(path.display().to_string(), e);
            match above.folder(name).and_then(with_facts) {
                Ok((folder, facts)) => {
                    return self
                        .checked(folder, &facts, &path.display(), false)
                        .map(Some);
                }
                Err(e) if e.kind() == ErrorKind::NotFound && !self.make => return Ok(None),
                Err(e) if e.kind() == ErrorKind::NotFound && !made => {
                    made = true;
                    match above.make_folder(name) {
                        // (Another process was faster.)
                        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(bad(e)),
                        _ => {}
                    }
                }
                Err(e) => {
                    let there = above.facts_of(name);
                    return Err(match there {
                        Ok(facts) if facts.what != What::Folder => not_a_folder(&path.display()),
                        _ => bad(e),
                    });
                }
            }
        }
    }

    fn checked<F: Folder>(
        self,
        folder: F,
        facts: &Facts,
        name: &dyn fmt::Display,
        is_root: bool,
    ) -> Result<F, BadFolder> {
        if facts.what != What::Folder {
            return Err(not_a_folder(name));
        }
        // (Each of the 3 can be the place where a volume is mounted.)
        if self.owner.is_some() && !folder.keeps_owners() {
            return Err(BadFolder::Unsafe(format!("{name}: {NO_OWNERS}")));
        }
        only_ours(facts, self.owner, is_root)
            .map(|()| folder)
            .map_err(|why| BadFolder::Unsafe(format!("{name}: {why}")))
    }
}

fn with_facts<F: Folder>(folder: F) -> io::Result<(F, Facts)> {
    let facts = folder.facts()?;
    Ok((folder, facts))
}

const NO_OWNERS: &str = "its volume ignores the owners of files";

fn not_a_folder(name: &dyn fmt::Display) -> BadFolder {
    BadFolder::Unsafe(format!("{name}: not a directory"))
}

/// Whether the user `owner` or root made it.
fn is_of(facts: &Facts, owner: Option<u32>) -> bool {
    owner.is_none_or(|owner| facts.owner == owner || facts.owner == 0)
}

/// Whether nobody but the user `owner` and root can write into a folder. `sticky`: one where everybody can make
/// files, but nobody can move those of others (`/tmp`), is right too.
pub(super) fn only_ours(
    facts: &Facts,
    owner: Option<u32>,
    sticky: bool,
) -> Result<(), &'static str> {
    if owner.is_none() {
        return Ok(());
    }
    if !is_of(facts, owner) {
        return Err("it belongs to another user");
    }
    if facts.mode & 0o022 != 0 && !(sticky && facts.mode & 0o1000 != 0) {
        return Err("other users can write into it");
    }
    Ok(())
}

/// The facts of an open file, if it is one that the cache reads or writes: a regular one of the user `owner`, which nobody
/// else can write and which has no second name in another folder. (No name: another process has just put a new
/// one in its place.)
pub(super) fn own_file(file: &fs::File, owner: Option<u32>) -> Option<Facts> {
    let facts = Facts::from(&file.metadata().ok()?);
    let own = |owner| facts.owner == owner && facts.mode & 0o022 == 0 && facts.links <= 1;
    (facts.what == What::File && owner.is_none_or(own)).then_some(facts)
}

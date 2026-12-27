//! How the code cache reaches its files on Linux and macOS: by open folders and never by a path
//! (`ep9_unit::cache`, "Trust"). The calls of the system are in `ep9_os::folder`, which `ep9_rt` hands on.

use std::ffi::OsStr;
use std::fs::File;
use std::io::Result;
use std::path::Path;

use ep9_rt::load::effective_uid;
use ep9_rt::load::folder::{self, Info, Kind, Room};
use ep9_unit::cache::{Facts, Folder, Open, What};

/// An open folder.
pub struct Handle(folder::Folder);

/// The user of the process: the owner of the files that it makes.
pub fn user() -> Option<u32> {
    Some(effective_uid())
}

const S_IFMT: u32 = 0o170_000;
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;

fn facts(info: &Info) -> Facts {
    Facts {
        what: match info.mode & S_IFMT {
            S_IFREG => What::File,
            S_IFDIR => What::Folder,
            _ => What::Other,
        },
        owner: info.owner,
        mode: info.mode,
        links: info.links,
        len: info.len,
        used: info.accessed,
        written: info.modified,
    }
}

impl Handle {
    /// The names in the folder, with their kinds where it says them. (By a handle of its own: a handle gives its
    /// names once.)
    fn list(&self) -> Result<Vec<folder::Entry>> {
        let mut folder = self.0.folder(OsStr::new("."))?;
        let (mut room, mut names) = (Room::default(), Vec::new());
        while folder.read(&mut room, &mut names)? {}
        Ok(names)
    }
}

impl Folder for Handle {
    fn open(path: &Path) -> Result<Handle> {
        folder::Folder::open(path).map(Handle)
    }

    fn folder(&self, name: &str) -> Result<Handle> {
        self.0.folder(OsStr::new(name)).map(Handle)
    }

    fn make_folder(&self, name: &str) -> Result<()> {
        self.0.make_folder(OsStr::new(name))
    }

    fn facts(&self) -> Result<Facts> {
        self.0.info().map(|info| facts(&info))
    }

    fn facts_of(&self, name: &str) -> Result<Facts> {
        self.0.info_of(OsStr::new(name)).map(|info| facts(&info))
    }

    fn is_at(&self, path: &Path) -> bool {
        // (The number of a folder stays its own while the handle is open, also when the folder is gone.)
        let there = std::fs::metadata(path).map(|md| Info::from(&md).id);
        there.is_ok_and(|there| self.0.id().is_ok_and(|id| id == there))
    }

    fn keeps_owners(&self) -> bool {
        self.0.keeps_owners().unwrap_or(false)
    }

    fn keeps_owners_at(path: &Path) -> bool {
        folder::keeps_owners(path).unwrap_or(false)
    }

    fn file(&self, name: &str, open: Open) -> Result<File> {
        let open = match open {
            Open::Read => folder::Open::Read,
            Open::Append => folder::Open::Append,
            Open::New => folder::Open::New,
        };
        self.0.file(OsStr::new(name), open)
    }

    fn file_in(&self, folder: &str, name: &str) -> Result<File> {
        self.0.file_in(OsStr::new(folder), OsStr::new(name))
    }

    fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.0.rename(OsStr::new(from), OsStr::new(to))
    }

    fn remove_file(&self, name: &str) -> Result<()> {
        self.0.remove_file(OsStr::new(name))
    }

    fn remove_folder(&self, name: &str) -> Result<()> {
        self.0.remove_folder(OsStr::new(name))
    }

    fn names(&self) -> Result<Vec<(String, bool)>> {
        let is_folder = |name: &str| self.facts_of(name).is_ok_and(|f| f.what == What::Folder);
        let entry = |(name, kind): folder::Entry| {
            let name = name.into_string().ok()?;
            let folder = kind == Kind::Folder || (kind == Kind::Unknown && is_folder(&name));
            Some((name, folder))
        };
        Ok(self.list()?.into_iter().filter_map(entry).collect())
    }

    fn files(&self) -> Result<Vec<(String, Facts)>> {
        let entry = |(name, kind): folder::Entry| {
            if kind == Kind::Folder {
                return None;
            }
            let name = name.into_string().ok()?;
            let facts = self.facts_of(&name).ok()?;
            (facts.what == What::File).then_some((name, facts))
        };
        Ok(self.list()?.into_iter().filter_map(entry).collect())
    }
}

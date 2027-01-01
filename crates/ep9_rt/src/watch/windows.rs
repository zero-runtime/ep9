//! ReadDirectoryChangesW for files and folders, with one thread for the loop.

use std::collections::HashMap;
use std::io::Result;
use std::path::Path;

use ep9_os::watch::Folders;

use super::Event;
use super::mail::Mail;
use crate::loop_::{Loop, Signal};

#[derive(Default)]
pub(super) struct System {
    folders: Option<Folders>,
    /// The number of what a watcher watches, and its events.
    boxes: HashMap<u32, (u64, Mail)>,
}

impl System {
    pub(super) fn add(
        &mut self,
        _lp: &Loop,
        (id, _): (u32, u32),
        path: &Path,
        recursive: bool,
        signal: &Signal,
    ) -> Result<()> {
        let folders = match &self.folders {
            Some(folders) => folders,
            None => self.folders.insert(Folders::new()?),
        };
        let mail = Mail::default();
        let number = folders.add(path, recursive, mail.tell(signal))?;
        self.boxes.insert(id, (number, mail));
        Ok(())
    }

    pub(super) fn close(&mut self, id: u32) {
        if let Some((number, _)) = self.boxes.remove(&id)
            && let Some(folders) = &self.folders
        {
            folders.remove(number);
        }
    }

    pub(super) fn next_of(&mut self, id: u32) -> Option<Event> {
        let (_, mail) = self.boxes.get(&id)?;
        Some(Event {
            id,
            node: 0,
            what: mail.take()?.map(|e| (e.kind, e.name)),
        })
    }
}

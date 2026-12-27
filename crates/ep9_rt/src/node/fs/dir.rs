//! The open folders of `fs.opendir` (the class `Dir` of `lib/fs_dir.js`). Rust data only (rule G-1):
//! `state.rs` `Shared` holds them by number, and its drop closes what a program left open.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::ReadDir;

use ep9_vm::{Args, Cx, JsResult, Local};

use super::super::{k_of, shared};
use super::error::{throw_uv, uv, uv_of};
use super::{Entry, NameForm, int, kind_of, names_and_kinds, path_of};

/// The open folders by their numbers, from 1 on.
#[derive(Default)]
pub(crate) struct Dirs(RefCell<BTreeMap<i32, ReadDir>>);

/// `m.openDir(path, named)`: the number of the folder. `named`: the error names the path (node's
/// binding does so for the callback and the promise only).
pub(super) fn host_open_dir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    // (libuv on Windows: the empty path is the current folder)
    let here = cfg!(windows) && path.given.is_empty();
    let rt = shared(cx)?;
    let at = if here { &rt.proc.cwd } else { &path.at };
    match std::fs::read_dir(at) {
        Ok(dir) => {
            let mut dirs = rt.dirs.0.borrow_mut();
            let id = dirs
                .last_key_value()
                .map_or(1, |(id, _)| id.wrapping_add(1));
            dirs.insert(id, dir);
            Ok(Local::int32(id))
        }
        Err(e) => {
            // (libuv on Windows looks at the kind of the path)
            let file = cfg!(windows) && path.at.is_file();
            let uv = if file { uv("ENOTDIR") } else { uv_of(&e) };
            if args.get(1).as_bool() == Some(true) {
                return Err(path.fail_uv(cx, uv, "opendir"));
            }
            Err(throw_uv(cx, uv, "opendir", None))
        }
    }
}

/// `m.readDir(id, count, raw)`: the next names and kinds in turn, at most `count` names, in the order
/// of the system; undefined at the end. `raw`: a name is a Buffer.
pub(super) fn host_read_dir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let count = usize::try_from(int(args.get(1))).unwrap_or(1);
    let rt = shared(cx)?;
    let none: Vec<Entry> = Vec::new();
    let next = match rt.dirs.0.borrow_mut().get_mut(&int(args.get(0))) {
        Some(dir) => dir
            .take(count)
            .map(|entry| {
                let entry = entry?;
                Ok((entry.file_name(), kind_of(entry.file_type()?)))
            })
            .collect::<std::io::Result<Vec<Entry>>>(),
        None => Ok(none),
    };
    match next {
        Ok(entries) if entries.is_empty() => Ok(Local::undefined()),
        Ok(entries) => {
            let raw = args.get(2).as_bool() == Some(true);
            let form = if raw { NameForm::Bytes } else { NameForm::Text };
            let k = k_of(cx, &args)?;
            names_and_kinds(cx, k.into(), &entries, true, form)
        }
        Err(e) => Err(throw_uv(cx, uv_of(&e), "readdir", None)),
    }
}

/// `m.closeDir(id)`.
pub(super) fn host_close_dir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let old = shared(cx)?.dirs.0.borrow_mut().remove(&int(args.get(0)));
    drop(old);
    Ok(Local::undefined())
}

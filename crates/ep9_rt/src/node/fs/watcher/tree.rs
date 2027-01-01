//! The watcher of a whole tree on Linux, where the system watches one folder at a time (ported from Node.js
//! v24.22.1 `lib/internal/fs/recursive_watch.js`; MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  start ─► scan the root: watch the folder, then list it ─► each folder below it the same way
//!           (first the watch: what comes while the list is made is an event)
//!  an event of a folder ─► a name that is not known: it is new ─► 'rename', and a folder is scanned
//!                          a known one ─► gone: 'rename', forgotten   a folder: scanned   a file: 'change'
//!  a symbolic link      ─► what it leads to is watched too: 'rename' of the link
//! ```
//!
//! node has an FSWatcher for each folder. Here one watcher of the loop has all folders of a tree, each with a number
//! ([`crate::watch::Event::node`]), and [`Tree`] knows the names. No borrow of it lives across a call into JS: each
//! step asks for the tree again, and it is gone once the program has closed the watcher.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs::FileType;
use std::io::{Error, ErrorKind};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use ep9_os::watch::Kind;
use ep9_vm::{
    Args, Cx, HostFn, HostKey, HostTable, IntrinsicId, JsObject, JsResult, Local, WellKnownSymbol,
};

use super::super::error::throw_uv;
use super::{
    EMITTER, FRONT, FsPath, Held, START, TREE, TREE_KEY, checks, emit, front, ignore_matcher,
    ignores, kind_text, off_abort, on_abort, scope, shared, slots, start_error, uv_of,
};
use crate::watch::Event;

const FILE: &str = "node:internal/fs/recursive_watch";

/// A path below the root, as bytes: `sub/file`. The root is empty.
type Relative = Box<[u8]>;

struct Entry {
    is_link: bool,
    /// The number of its watch; 0: none.
    node: u32,
}

/// What a tree has.
pub(crate) struct Tree {
    root: PathBuf,
    /// The root is a folder, not a file.
    is_folder: bool,
    /// Each path below the root that was told, or was there at the start.
    entries: BTreeMap<Relative, Entry>,
    /// The watch of the root; 0: none.
    node: u32,
    /// The path of each watch.
    nodes: HashMap<u32, Relative>,
    last: u32,
}

/// The trees of a runtime by the ids of their watchers (`Shared::trees`).
pub(crate) type Trees = RefCell<HashMap<u32, Tree>>;

impl Tree {
    /// The number of the watch of `name`; `None`: it is not known.
    fn watch_of(&mut self, name: &[u8]) -> Option<&mut u32> {
        match name.is_empty() {
            true => Some(&mut self.node),
            false => self.entries.get_mut(name).map(|e| &mut e.node),
        }
    }

    /// Forgets `name` and all below it: the watches to end.
    fn forget(&mut self, name: &[u8]) -> Vec<u32> {
        let mut nodes = Vec::new();
        if name.is_empty() {
            self.entries.clear();
            nodes.extend(self.nodes.keys());
            self.nodes.clear();
            self.node = 0;
            return nodes;
        }
        nodes.extend(self.entries.remove(name).map(|e| e.node));
        let below: Relative = [name, b"/"].concat().into();
        while let Some((name, _)) = self.entries.range(below.clone()..).next() {
            if !name.starts_with(&below) {
                break;
            }
            let name = name.clone();
            nodes.extend(self.entries.remove(&name).map(|e| e.node));
        }
        nodes.retain(|node| *node != 0);
        for node in &nodes {
            self.nodes.remove(node);
        }
        nodes
    }
}

/// The name `child` in the folder `folder`.
fn below(folder: &[u8], child: &OsStr) -> Relative {
    match folder.is_empty() {
        true => child.as_bytes().into(),
        false => [folder, b"/", child.as_bytes()].concat().into(),
    }
}

// ---- the watcher ---------------------------------------------------------------------------------

/// The private field of the JS object.
const T_ID: u64 = 0;
const T_PERSISTENT: u64 = 1;
const T_THROWS: u64 = 2;
const T_SIGNAL: u64 = 3;
const T_MATCHER: u64 = 4;
const T_CLOSED: u64 = 5;
const T_SLOTS: usize = 6;

/// The root of the watcher (`Watches`): these items.
#[derive(Clone, Copy)]
struct TreeOf<'s> {
    object: Local<'s>,
    state: Local<'s>,
    data: Local<'s>,
}

fn table(t: &mut HostTable) {
    t.file(FILE);
    t.class("FSWatcher", 0, constructor);
    t.method("close", 0, close);
    t.method(HostKey::Item(START as u32), 1, start)
        .named("[kFSWatchStart]");
    t.method("ref", 0, set_ref::<true>);
    t.method("unref", 0, set_ref::<false>);
    t.method(WellKnownSymbol::ASYNC_ITERATOR, 0, iterator);
}

fn class_of<'s>(cx: &mut Cx<'s>, data: Local<'s>) -> JsResult<Local<'s>> {
    let [class] = slots(cx, data, TREE)?;
    if !class.is_undefined() {
        return Ok(class);
    }
    let [emitter] = slots(cx, data, EMITTER)?;
    let key = cx.new_private_name("#options");
    front::put_slot(cx, data, TREE_KEY, key.value());
    let class = cx.new_host_class(table, data, emitter.as_function())?;
    front::put_slot(cx, data, TREE, class);
    Ok(class.into())
}

/// `new FSWatcher(options)`, then its start.
pub(super) fn start_new<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s>,
    options: Local<'s>,
    path: Local<'s>,
) -> JsResult<Local<'s>> {
    let class = class_of(cx, data)?;
    let watcher = cx.construct(class, &[options], class)?;
    let [start] = slots(cx, data, START)?;
    let start = cx.to_property_key(start)?;
    let start = cx.get(watcher, start)?;
    cx.call(start, watcher, &[path])?;
    Ok(watcher.into())
}

fn constructor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    if !nt.is_object() {
        let msg = "Class constructor FSWatcher cannot be invoked without 'new'";
        return Err(cx.throw_type_error(msg));
    }
    let [front_rec] = slots(cx, data, FRONT)?;
    let object = cx.construct_super(args.callee(), &[], nt)?;
    let options = args.get(0);
    let mut values = [Local::undefined(); 6];
    if !options.is_undefined() {
        const NAMES: [&str; 6] = [
            "persistent",
            "recursive",
            "signal",
            "encoding",
            "ignore",
            "throwIfNoEntry",
        ];
        for (name, v) in NAMES.iter().zip(&mut values) {
            *v = cx.get_v(options, *name)?;
        }
    }
    let [persistent, recursive, signal, encoding, ignore, throws] = values;
    for (v, name) in [
        (recursive, "options.recursive"),
        (persistent, "options.persistent"),
    ] {
        if !v.is_undefined_or_null() {
            checks::boolean(cx, front_rec, v, name)?;
        }
    }
    if !signal.is_undefined_or_null() {
        checks::abort_signal_opt(cx, front_rec, signal)?;
    }
    let throws = match throws.is_undefined_or_null() {
        true => true,
        false => checks::boolean(cx, front_rec, throws, "options.throwIfNoEntry")?,
    };
    if !encoding.is_undefined_or_null() && !encoding.is_string() {
        let name = "options.encoding";
        return Err(checks::invalid_arg_value(cx, front_rec, name, encoding, ""));
    }
    let matcher = ignore_matcher(cx, data, ignore)?;
    // (each folder has a watcher of `fs.watch` in node: undefined is true there, null is not)
    let persistent = persistent.is_undefined() || persistent.as_bool() == Some(true);
    let state = cx.new_record(&[
        Local::undefined(),
        Local::boolean(persistent),
        Local::boolean(throws),
        signal,
        matcher,
        Local::boolean(false),
    ]);
    debug_assert_eq!(cx.get(state, "length")?.as_int32(), Some(T_SLOTS as i32));
    let [key] = slots(cx, data, TREE_KEY)?;
    if let Some(key) = cx.as_key(key) {
        cx.private_define(object, key, state);
    }
    Ok(object.into())
}

impl<'s> TreeOf<'s> {
    /// The receiver of a method.
    fn of(cx: &mut Cx<'s>, args: &Args<'s>, this: Local<'s>) -> JsResult<TreeOf<'s>> {
        let data = cx.closure_data(args.callee());
        let [key] = slots(cx, data, TREE_KEY)?;
        match cx.as_key(key).and_then(|key| cx.private_get(this, key)) {
            Some(state) => Ok(TreeOf {
                object: this,
                state,
                data,
            }),
            None => {
                let msg = "Cannot read private member #closed from an object whose class did not declare it";
                Err(cx.throw_type_error(msg))
            }
        }
    }

    fn flag(&self, cx: &mut Cx<'s>, at: u64) -> JsResult<bool> {
        let [v] = slots(cx, self.state, at)?;
        Ok(v.as_bool() == Some(true))
    }

    /// The id of the watcher; `None`: not started, or closed.
    fn id(&self, cx: &mut Cx<'s>) -> JsResult<Option<u32>> {
        let [id] = slots(cx, self.state, T_ID)?;
        Ok(id.as_number().map(|id| id as u32))
    }

    /// `f` on the tree; `None`: the watcher is closed.
    fn with<R>(&self, cx: &mut Cx<'s>, f: impl FnOnce(&mut Tree) -> R) -> JsResult<Option<R>> {
        let Some(id) = self.id(cx)? else {
            return Ok(None);
        };
        Ok(shared(cx)?.trees.borrow_mut().get_mut(&id).map(f))
    }

    fn emit(&self, cx: &mut Cx<'s>, kind: Kind, name: &[u8]) -> JsResult<()> {
        let kind = kind_text(cx, kind);
        let name = cx.new_string(&String::from_utf8_lossy(name))?;
        emit(cx, self.object, "change", &[kind, name.into()])
    }

    fn ignores(&self, cx: &mut Cx<'s>, name: &[u8]) -> JsResult<bool> {
        let [matcher] = slots(cx, self.state, T_MATCHER)?;
        ignores(cx, matcher, &String::from_utf8_lossy(name))
    }

    /// node's `#forget`
    fn forget(&self, cx: &mut Cx<'s>, name: &[u8]) -> JsResult<()> {
        let nodes = self.with(cx, |tree| tree.forget(name))?.unwrap_or_default();
        if let Some(id) = self.id(cx)? {
            let rt = shared(cx)?;
            for node in nodes {
                rt.watches.remove(&rt.lp, id, node);
            }
        }
        Ok(())
    }

    /// node's `#watch`: false if the path has gone, or the watcher is closed.
    fn watch(&self, cx: &mut Cx<'s>, name: &[u8]) -> JsResult<bool> {
        let Some(id) = self.id(cx)? else {
            return Ok(false);
        };
        let Some((path, node)) = self.with(cx, |tree| {
            let has = tree.watch_of(name).is_some_and(|node| *node != 0);
            if !has {
                tree.last += 1;
            }
            (tree.at(name), (!has).then_some(tree.last))
        })?
        else {
            return Ok(false);
        };
        let Some(node) = node else {
            return Ok(true);
        };
        let rt = shared(cx)?;
        if let Err(e) = rt.watches.add(&rt.lp, id, node, &path, false) {
            let gone = e.kind() == ErrorKind::NotFound;
            if gone && (!name.is_empty() || !self.flag(cx, T_THROWS)?) {
                return Ok(false);
            }
            let path = cx.new_string(&path.to_string_lossy())?;
            let e = start_error(cx, uv_of(&e), path.into())?;
            return Err(cx.throw(e));
        }
        self.with(cx, |tree| {
            if let Some(at) = tree.watch_of(name) {
                *at = node;
            }
            tree.nodes.insert(node, name.into());
        })?;
        Ok(true)
    }

    /// The error `e` of `syscall`, a value.
    fn error(cx: &mut Cx<'s>, e: &Error, syscall: &str, path: &Path) -> JsResult<Local<'s>> {
        let t = throw_uv(cx, uv_of(e), syscall, Some(&path.to_string_lossy()));
        cx.catch_exception(t)
    }

    /// node's `#scanFolder`: watches the folder, then takes in what is new there.
    fn scan(&self, cx: &mut Cx<'s>, folder: &[u8], initial: bool) -> JsResult<()> {
        if !self.watch(cx, folder)? {
            return self.forget(cx, folder);
        }
        let Some(path) = self.with(cx, |tree| tree.at(folder))? else {
            return Ok(());
        };
        let list = match list(&path) {
            Ok(list) => list,
            Err(e) => {
                let gone = e.kind() == ErrorKind::NotFound;
                if !gone && e.kind() != ErrorKind::NotADirectory {
                    let e = Self::error(cx, &e, "scandir", &path)?;
                    return emit(cx, self.object, "error", &[e]);
                }
                if folder.is_empty() && initial && (!gone || self.flag(cx, T_THROWS)?) {
                    let e = Self::error(cx, &e, "scandir", &path)?;
                    return Err(cx.throw(e));
                }
                if !initial {
                    self.emit(cx, Kind::Rename, folder)?;
                }
                return self.forget(cx, folder);
            }
        };
        for (name, kind) in list {
            cx.poll_interrupt()?;
            let file = below(folder, &name);
            let Some(known) = self.with(cx, |tree| tree.entries.contains_key(&file))? else {
                break;
            };
            if !known && !self.ignores(cx, &file)? {
                self.add(cx, file, kind, initial)?;
            }
        }
        Ok(())
    }

    /// node's `#addEntry`
    fn add(&self, cx: &mut Cx<'s>, file: Relative, kind: FileType, initial: bool) -> JsResult<()> {
        let entry = Entry {
            is_link: kind.is_symlink(),
            node: 0,
        };
        self.with(cx, |tree| tree.entries.insert(file.clone(), entry))?;
        if !initial {
            self.emit(cx, Kind::Rename, &file)?;
        }
        if kind.is_symlink() {
            if !self.watch(cx, &file)? {
                self.forget(cx, &file)?;
            }
        } else if kind.is_dir() {
            self.scan(cx, &file, initial)?;
        }
        Ok(())
    }

    /// `statSync(file, { throwIfNoEntry: false })`, or `lstatSync` with `link`.
    fn stat(cx: &mut Cx<'s>, path: &Path, link: bool) -> JsResult<Option<FileType>> {
        let (r, syscall) = match link {
            true => (std::fs::symlink_metadata(path), "lstat"),
            false => (std::fs::metadata(path), "stat"),
        };
        match r {
            Ok(m) => Ok(Some(m.file_type())),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                Ok(None)
            }
            Err(e) => {
                let e = Self::error(cx, &e, syscall, path)?;
                Err(cx.throw(e))
            }
        }
    }

    /// node's `#onFolderEvent`
    fn folder_event(&self, cx: &mut Cx<'s>, folder: &[u8], name: &OsStr) -> JsResult<()> {
        // (the name of the root folder `/` itself)
        if name.is_empty() {
            return Ok(());
        }
        let file = below(folder, name);
        let Some((path, known)) = self.with(cx, |tree| {
            (tree.at(&file), tree.entries.contains_key(&file))
        })?
        else {
            return Ok(());
        };
        if known {
            return self.entry_event(cx, &file, &path);
        }
        if self.ignores(cx, &file)? {
            return Ok(());
        }
        if let Some(kind) = Self::stat(cx, &path, true)? {
            return self.add(cx, file, kind, false);
        }
        if folder.is_empty()
            && let Some(root) = self.with(cx, |tree| tree.root.clone())?
            && Self::stat(cx, &root, false)?.is_none()
        {
            self.emit(cx, Kind::Rename, folder)?;
            self.forget(cx, folder)?;
        }
        Ok(())
    }

    /// node's `#onEntryEvent`: something happened to a known entry.
    fn entry_event(&self, cx: &mut Cx<'s>, file: &[u8], path: &Path) -> JsResult<()> {
        let Some(kind) = Self::stat(cx, path, false)? else {
            self.emit(cx, Kind::Rename, file)?;
            return self.forget(cx, file);
        };
        let is_link = self.with(cx, |tree| tree.entries.get(file).is_some_and(|e| e.is_link))?;
        match is_link {
            Some(true) => self.emit(cx, Kind::Rename, file),
            _ if kind.is_dir() => self.scan(cx, file, false),
            _ => self.emit(cx, Kind::Change, file),
        }
    }

    /// node's `[kFSWatchStart]`
    fn start(&self, cx: &mut Cx<'s>, root: PathBuf) -> JsResult<()> {
        // (a second call: node looks at the tree again and finds nothing new)
        if self.id(cx)?.is_some() {
            return Ok(());
        }
        let throws = self.flag(cx, T_THROWS)?;
        let kind = match std::fs::metadata(&root) {
            Ok(m) => m.file_type(),
            Err(e) if e.kind() == ErrorKind::NotFound && !throws => return Ok(()),
            Err(e) => {
                let e = Self::error(cx, &e, "stat", &root)?;
                return Err(cx.throw(e));
            }
        };
        let rt = shared(cx)?;
        let persistent = self.flag(cx, T_PERSISTENT)?;
        let record = cx.new_record(&[self.object, self.state, self.data]);
        let record = cx.new_global(record);
        let Some(id) = rt.watches.open(&rt.lp, record, persistent) else {
            cx.drop_global(record);
            return Ok(());
        };
        let is_folder = kind.is_dir();
        let tree = Tree {
            root,
            is_folder,
            entries: BTreeMap::new(),
            node: 0,
            nodes: HashMap::new(),
            last: 0,
        };
        rt.trees.borrow_mut().insert(id, tree);
        front::put_slot(cx, self.state, T_ID, Local::number(id.into()));
        front::put_slot(cx, self.state, T_CLOSED, Local::boolean(false));
        scope::hold(cx, Held::Handle(id), "FSEVENTWRAP", self.object)?;
        match is_folder {
            true => self.scan(cx, b"", true),
            // (a file: the watch of the root, whose events have its name)
            false => self.watch(cx, b"").map(drop),
        }
    }

    fn close(&self, cx: &mut Cx<'s>) -> JsResult<()> {
        if self.flag(cx, T_CLOSED)? {
            return Ok(());
        }
        front::put_slot(cx, self.state, T_CLOSED, Local::boolean(true));
        if let Some(id) = self.id(cx)? {
            front::put_slot(cx, self.state, T_ID, Local::undefined());
            shared(cx)?.trees.borrow_mut().remove(&id);
            super::end(cx, id)?;
        }
        emit(cx, self.object, "close", &[])
    }
}

impl Tree {
    /// The path of `name`.
    fn at(&self, name: &[u8]) -> PathBuf {
        match name.is_empty() {
            true => self.root.clone(),
            false => self.root.join(OsStr::from_bytes(name)),
        }
    }
}

/// The names in a folder in the order of their bytes, as libuv has them.
fn list(path: &Path) -> std::io::Result<Vec<(OsString, FileType)>> {
    let mut list = Vec::new();
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        match entry.file_type() {
            Ok(kind) => list.push((entry.file_name(), kind)),
            // (it went since)
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    list.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(list)
}

/// One event of a tree.
pub(super) fn watched<'s>(cx: &mut Cx<'s>, root: Local<'s>, event: Event) -> JsResult<()> {
    let [object, state, data] = slots(cx, root, 0)?;
    let watcher = TreeOf {
        object,
        state,
        data,
    };
    let Ok((_, Some(name))) = event.what else {
        return Ok(());
    };
    let found = watcher.with(cx, |tree| {
        let path = tree.nodes.get(&event.node)?.clone();
        let is_link = tree.entries.get(&path).is_some_and(|e| e.is_link);
        Some((path, is_link))
    })?;
    let Some(Some((path, is_link))) = found else {
        return Ok(());
    };
    if is_link {
        return watcher.emit(cx, Kind::Rename, &path);
    }
    if path.is_empty()
        && let Some((root, false)) = watcher.with(cx, |tree| (tree.root.clone(), tree.is_folder))?
    {
        // (node's `#watchRootFile`)
        if TreeOf::stat(cx, &root, false)?.is_none() {
            watcher.emit(cx, Kind::Rename, b"")?;
            return watcher.forget(cx, b"");
        }
        // (its own name: `name` is that of the first path that watched this file)
        return watcher.emit(cx, Kind::Change, ep9_os::watch::name_of(&root).as_bytes());
    }
    watcher.folder_event(cx, &path, &name)
}

fn start<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let watcher = TreeOf::of(cx, &args, this)?;
    let [front_rec] = slots(cx, watcher.data, FRONT)?;
    let given = checks::given_path(cx, front_rec, args.get(0), "path")?;
    if matches!(given, checks::Given::Bytes(_)) {
        // (`path.resolve(filename)`)
        let v = args.get(0);
        return Err(checks::invalid_arg_type(
            cx,
            front_rec,
            "paths[0]",
            &["string"],
            v,
        ));
    }
    let name = given.name(cx)?;
    let root = FsPath::light(cx, name)?.resolved();
    let root = match root.as_os_str().is_empty() {
        // (`path.resolve('')`)
        true => FsPath::light(cx, ".".into())?.resolved(),
        false => root,
    };
    let shown = cx.new_string(&root.to_string_lossy())?;
    if let Err(t) = watcher.start(cx, root) {
        let e = cx.catch_exception(t)?;
        cx.put(e, "filename", shown)?;
        watcher.close(cx)?;
        return Err(cx.throw(e));
    }
    Ok(Local::undefined())
}

fn close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    TreeOf::of(cx, &args, this)?.close(cx)?;
    Ok(Local::undefined())
}

fn set_ref<'s, const ON: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(id) = TreeOf::of(cx, &args, this)?.id(cx)? {
        let rt = shared(cx)?;
        rt.watches.set_ref(&rt.lp, id, ON);
    }
    Ok(Local::undefined())
}

// ---- the async iterator --------------------------------------------------------------------------

/// `watcher[Symbol.asyncIterator]()`: each `next()` waits for one `change`.
fn iterator<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let watcher = TreeOf::of(cx, &args, this)?;
    let parts = cx.new_record(&[this, watcher.state, watcher.data]);
    let out = cx.new_object();
    let members: [(&str, HostFn); 2] = [("next", next), ("return", leave)];
    for (name, f) in members {
        let f = cx.new_builtin_closure(f, name, 0, parts);
        cx.create_data_property_or_throw(out, name, f)?;
    }
    let own = cx.new_builtin_closure(itself, "[Symbol.asyncIterator]", 0, parts);
    let symbol = cx.well_known_symbol(WellKnownSymbol::ASYNC_ITERATOR);
    cx.create_data_property_or_throw(out, symbol, own)?;
    Ok(out.into())
}

fn itself<'s>(
    _cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(this)
}

fn of_parts<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<TreeOf<'s>> {
    let parts = cx.closure_data(args.callee());
    let [object, state, data] = slots(cx, parts, 0)?;
    Ok(TreeOf {
        object,
        state,
        data,
    })
}

/// `{ __proto__: null, done: true }`, or with `value`
fn result<'s>(cx: &mut Cx<'s>, value: Option<Local<'s>>) -> JsResult<Local<'s, JsObject>> {
    let out = cx.new_object_with_proto(Local::null());
    match value {
        Some(value) => cx.create_data_property_or_throw(out, "value", value)?,
        None => cx.create_data_property_or_throw(out, "done", Local::boolean(true))?,
    }
    Ok(out)
}

fn leave<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    of_parts(cx, &args)?.close(cx)?;
    Ok(result(cx, None)?.into())
}

/// The items of the record behind the functions of one `next()`: the watcher (3), the 2 functions of the promise, the
/// listener of the signal.
const N_RESOLVE: u64 = 3;
const N_ON_ABORT: u64 = 5;

fn next<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let watcher = of_parts(cx, &args)?;
    if watcher.flag(cx, T_CLOSED)? {
        return Ok(result(cx, None)?.into());
    }
    let class: Local<'s, JsObject> = cx.intrinsic(IntrinsicId::Promise);
    let made = cx.new_promise_capability(class)?;
    let TreeOf {
        object,
        state,
        data,
    } = watcher;
    let parts = cx.new_record(&[
        object,
        state,
        data,
        made.resolve,
        made.reject,
        Local::undefined(),
    ]);
    let [signal] = slots(cx, state, T_SIGNAL)?;
    if !signal.is_undefined_or_null() {
        let f = cx.new_builtin_closure(cancelled, "onAbort", 0, parts);
        let aborted = cx.get_v(signal, "aborted")?;
        if cx.to_boolean(aborted) {
            cx.call(f, Local::undefined(), &[])?;
            return Ok(made.promise.into());
        }
        let [front_rec] = slots(cx, data, FRONT)?;
        on_abort(cx, front_rec, signal, f.into(), true)?;
        front::put_slot(cx, parts.into(), N_ON_ABORT, f);
    }
    let once = cx.get_v(object, "once")?;
    let change = cx.key("change").value();
    let f = cx.new_builtin_closure(changed, "", 2, parts);
    cx.call(once, object, &[change, f.into()])?;
    Ok(made.promise.into())
}

fn cancelled<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let watcher = of_parts(cx, &args)?;
    watcher.close(cx)?;
    let parts = cx.closure_data(args.callee());
    let [_, reject] = slots(cx, parts, N_RESOLVE)?;
    let [front_rec] = slots(cx, watcher.data, FRONT)?;
    let [signal] = slots(cx, watcher.state, T_SIGNAL)?;
    let e = checks::abort_error(cx, front_rec, signal)?;
    cx.call(reject, Local::undefined(), &[e])
}

fn changed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = cx.closure_data(args.callee());
    let [_, state] = slots(cx, parts, 0)?;
    let [resolve, _, f] = slots(cx, parts, N_RESOLVE)?;
    if !f.is_undefined() {
        let [signal] = slots(cx, state, T_SIGNAL)?;
        off_abort(cx, signal, f)?;
    }
    let event = cx.new_object();
    for (name, v) in [("eventType", args.get(0)), ("filename", args.get(1))] {
        cx.create_data_property_or_throw(event, name, v)?;
    }
    let value = result(cx, Some(event.into()))?;
    cx.call(resolve, Local::undefined(), &[value.into()])
}

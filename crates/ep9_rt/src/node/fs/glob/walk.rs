//! `fs.globSync`, `fs.glob` and `fs.promises.glob`: a port of node's lib/internal/fs/glob.js (v24.22.1, MIT:
//! `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  a queue of paths, each with its patterns and the places where they go on; the last one comes first
//!     item ─► [`Walk::visit`]: the entries of its folder against the patterns ─► names found, and new items
//!
//!  globSync          ─► visit, visit, ..                 what [`Disk`] does not know yet it reads at once
//!  glob(.., cb)      ─► a job of the pool reads the folders of the next items ─► visit .. ─► the next job ─► cb
//!  promises.glob     ─► lib/fs_glob.ts (an async generator) ─► `more()`: the same, up to the first names found
//! ```
//!
//! A [`Walk`] is Rust data. The JS values that it needs (the function `exclude`, the RegExps) stand in a record
//! ([`HeldDir`]), which the callers pass along.

// (an index of a list of this file comes from a search or from the length of the same list)
#![allow(clippy::indexing_slicing)]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, WeakId};

use super::super::super::{pool, run_lib_ts, shared};
use super::super::{KIND_FOLDER, KIND_LINK, checks, front, kind_of, rows, stats};
use super::{Cache, Compiled, Piece, Rules, compile, is_hidden, matches};
use crate::keep;
use crate::loop_::Task;
use crate::node::{path, path_win32};
use crate::web::slots;

/// How many folders one job of the pool reads at most.
const AT_ONCE: usize = 16;

// ---- the disk ------------------------------------------------------------------------------------

/// An entry of a folder: its name and its kind (`kind_of`).
#[derive(Clone)]
struct Row {
    name: String,
    kind: i32,
}

/// What the walk knows of the disk (node's class Cache). The keys are paths.
#[derive(Default)]
struct Disk {
    cwd: PathBuf,
    /// The kinds of `lstat`; `None`: there is no such file.
    kinds: HashMap<String, Option<i32>>,
    rows: HashMap<String, Rc<[Row]>>,
    /// With `followSymlinks`: whether the end of a link is a folder, and the real paths.
    folders: HashMap<String, bool>,
    reals: HashMap<String, Option<Rc<str>>>,
}

fn kind_at(at: &Path) -> Option<i32> {
    let info = std::fs::symlink_metadata(at).ok()?;
    Some(kind_of(info.file_type()))
}

fn rows_at(at: &Path) -> Vec<Row> {
    let rows = rows(at, true).unwrap_or_default();
    let row = |(name, kind): super::super::Entry| Row {
        name: name
            .into_string()
            .unwrap_or_else(|name| name.to_string_lossy().into_owned()),
        kind,
    };
    rows.into_iter().map(row).collect()
}

fn is_folder_at(at: &Path) -> bool {
    std::fs::metadata(at).is_ok_and(|info| info.is_dir())
}

fn real_at(at: &Path) -> Option<String> {
    let real = crate::module::plain(std::fs::canonicalize(at).ok()?);
    Some(real.to_string_lossy().into_owned())
}

impl Disk {
    fn kind(&mut self, path: &str) -> Option<i32> {
        if let Some(kind) = self.kinds.get(path) {
            return *kind;
        }
        let kind = kind_at(&self.cwd.join(path));
        self.kinds.insert(path.to_owned(), kind);
        kind
    }

    fn rows(&mut self, path: &str) -> Rc<[Row]> {
        if let Some(rows) = self.rows.get(path) {
            return Rc::clone(rows);
        }
        let rows: Rc<[Row]> = rows_at(&self.cwd.join(path)).into();
        self.rows.insert(path.to_owned(), Rc::clone(&rows));
        rows
    }

    fn is_folder(&mut self, path: &str) -> bool {
        if let Some(is) = self.folders.get(path) {
            return *is;
        }
        let is = is_folder_at(&self.cwd.join(path));
        self.folders.insert(path.to_owned(), is);
        is
    }

    fn real(&mut self, path: &str) -> Option<Rc<str>> {
        if let Some(real) = self.reals.get(path) {
            return real.clone();
        }
        let real: Option<Rc<str>> = real_at(&self.cwd.join(path)).map(Into::into);
        self.reals.insert(path.to_owned(), real.clone());
        real
    }

    fn take(&mut self, news: News) {
        self.kinds.extend(news.kinds);
        let rows = news.rows.into_iter();
        self.rows
            .extend(rows.map(|(path, rows)| (path, rows.into())));
        self.folders.extend(news.folders);
        let reals = news.reals.into_iter();
        self.reals
            .extend(reals.map(|(path, real)| (path, real.map(Into::into))));
    }
}

/// What a job of the pool reads for an item.
struct Ask {
    path: String,
    /// Its kind, if the walk knows it.
    kind: Option<i32>,
    /// Names in it that the patterns have as texts.
    names: Vec<String>,
    /// Its entries too.
    rows: bool,
}

/// What a job read, for [`Disk`].
#[derive(Default)]
struct News {
    kinds: Vec<(String, Option<i32>)>,
    rows: Vec<(String, Vec<Row>)>,
    folders: Vec<(String, bool)>,
    reals: Vec<(String, Option<String>)>,
}

fn read(asks: Vec<Ask>, follow: bool) -> News {
    let mut news = News::default();
    for ask in asks {
        let at = Path::new(&ask.path);
        let mut kind = ask.kind;
        if kind.is_none() {
            kind = kind_at(at);
            news.kinds.push((ask.path.clone(), kind));
        }
        let mut is_folder = matches!(kind, Some(KIND_FOLDER | KIND_LINK));
        if follow && kind == Some(KIND_LINK) {
            is_folder = is_folder_at(at);
            news.folders.push((ask.path.clone(), is_folder));
        }
        if !is_folder {
            continue;
        }
        for name in &ask.names {
            let path = join(&ask.path, name);
            let kind = kind_at(Path::new(&path));
            news.kinds.push((path, kind));
        }
        if follow {
            news.reals.push((ask.path.clone(), real_at(at)));
        }
        if ask.rows {
            let rows = rows_at(at);
            let links = rows.iter().filter(|row| follow && row.kind == KIND_LINK);
            for link in links {
                let path = join(&ask.path, &link.name);
                let is_folder = is_folder_at(Path::new(&path));
                news.folders.push((path, is_folder));
            }
            news.rows.push((ask.path, rows));
        }
    }
    news
}

// ---- paths ---------------------------------------------------------------------------------------

/// `path.join(path, name)`; `path` is `options.cwd`, or a path that this function gave.
fn join(path: &str, name: &str) -> String {
    if cfg!(windows) {
        return path_win32::join(&[path.to_owned(), name.to_owned()]);
    }
    let out = match path {
        path if name.is_empty() => return path::normalize_str(path),
        "." => name.to_owned(),
        path if path.ends_with('/') => [path, name].concat(),
        path => [path, "/", name].concat(),
    };
    // (the name of an entry needs no more)
    if matches!(name, "" | "." | "..") || name.contains('/') {
        return path::normalize_str(&out);
    }
    out
}

/// `path.resolve(root, path)`; `root` is absolute.
fn resolve(cx: &mut Cx<'_>, root: &str, path: &str) -> JsResult<String> {
    if path == "." {
        return Ok(root.to_owned());
    }
    if cfg!(windows) {
        let parts = [root.to_owned(), path.to_owned()];
        return path::with_cwd(cx, |c| path_win32::resolve(&parts, c));
    }
    Ok(path::resolve_str(&[root.to_owned(), path.to_owned()], ""))
}

fn base_and_folder(path: &str) -> (String, String) {
    match cfg!(windows) {
        true => (path_win32::basename(path, None), path_win32::dirname(path)),
        false => (path::basename_str(path, None), path::dirname_str(path)),
    }
}

// ---- the walk ------------------------------------------------------------------------------------

/// The places of a pattern where a path goes on, in the order in which they came: some numbers, each one time.
#[derive(Clone, Default)]
struct Places(Vec<u32>);

impl Places {
    fn one(at: usize) -> Places {
        Places(vec![at as u32])
    }

    fn add(&mut self, at: usize) {
        if !self.has(at) {
            self.0.push(at as u32);
        }
    }

    fn has(&self, at: usize) -> bool {
        self.0.contains(&(at as u32))
    }

    fn iter(&self) -> impl Iterator<Item = usize> {
        self.0.iter().map(|at| *at as usize)
    }
}

/// The real paths of the folders above, with `followSymlinks`.
struct Above {
    real: Rc<str>,
    next: Chain,
}
type Chain = Option<Rc<Above>>;

/// node's class Pattern: a list of the patterns ([`Walk::lists`]) and where it goes on.
#[derive(Clone)]
struct ListJob {
    list: usize,
    places: Places,
    /// The places that came over a link.
    links: Places,
    above: Chain,
}

impl ListJob {
    fn next(&self, places: Places) -> ListJob {
        ListJob {
            list: self.list,
            places,
            links: Places::default(),
            above: self.above.clone(),
        }
    }
}

struct Item {
    path: Rc<str>,
    wants: Vec<ListJob>,
}

/// A list of the patterns.
struct List {
    parts: Rc<[Piece]>,
    /// The rest of the list from each place on, as a number: two lists with the same rest have the same one.
    rests: Vec<u32>,
}

impl List {
    /// `pattern.at(index)`
    fn at(&self, at: usize) -> Option<&Piece> {
        self.parts.get(at)
    }

    fn text(&self, at: usize) -> Option<&str> {
        match self.parts.get(at) {
            Some(Piece::Text(text)) => Some(text),
            _ => None,
        }
    }

    fn is_stars(&self, at: usize) -> bool {
        self.parts.get(at) == Some(&Piece::Stars)
    }

    /// `pattern.test(index, name)`
    fn hits<'s>(
        &self,
        cx: &mut Cx<'s>,
        held: HeldDir<'s>,
        at: usize,
        name: &str,
    ) -> JsResult<bool> {
        match self.parts.get(at) {
            Some(part) => part.hits(cx, held.exps, name),
            None => Ok(false),
        }
    }
}

/// A name that was found, and its kind if the walk knows it.
struct FoundPath {
    path: Rc<str>,
    kind: Option<i32>,
}

pub(super) struct Walk {
    /// `options.cwd` as it was given, and as an absolute path.
    given_root: String,
    root: String,
    lists: Vec<Rc<List>>,
    /// The patterns of `options.exclude`.
    outs: Vec<Compiled>,
    types: bool,
    follow: bool,
    /// `fs.globSync`: an entry has the path that it gets from the root as given.
    is_sync: bool,
    disk: Disk,
    /// The rests of lists that were tried at a path.
    seen: HashMap<Rc<str>, Vec<u32>>,
    results: HashSet<Rc<str>>,
    found: Vec<FoundPath>,
    queue: Vec<Item>,
    /// The items of the folder that is read now, in their order.
    news: Vec<Item>,
    news_at: HashMap<Rc<str>, usize>,
}

/// The JS values of a walk.
#[derive(Clone, Copy)]
struct HeldDir<'s> {
    /// A function, or undefined.
    exclude: Local<'s>,
    exps: Local<'s, JsArray>,
    /// The record of the class Dirent.
    dirent: Local<'s>,
}

impl<'s> HeldDir<'s> {
    fn of(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<HeldDir<'s>> {
        let [exclude, exps, dirent] = slots(cx, record, 0)?;
        match exps.as_array() {
            Some(exps) => Ok(HeldDir {
                exclude,
                exps,
                dirent,
            }),
            None => Err(cx.throw_type_error("ep9_rt: a glob with no record")),
        }
    }

    fn record(self, cx: &mut Cx<'s>) -> Local<'s> {
        cx.new_record(&[self.exclude, self.exps.into(), self.dirent])
            .into()
    }

    /// The object of the class Dirent for the path `full`.
    fn entry(self, cx: &mut Cx<'s>, full: &str, kind: i32) -> JsResult<Local<'s>> {
        let (name, folder) = base_and_folder(full);
        let (name, folder) = (cx.new_string(&name)?, cx.new_string(&folder)?);
        stats::entry(
            cx,
            self.dirent,
            name.into(),
            Local::int32(kind),
            folder.into(),
        )
    }
}

/// `validateStringArray(v, name)`, and the texts.
fn texts<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    list: Local<'s, JsObject>,
    name: &str,
) -> JsResult<Vec<String>> {
    let mut out = Vec::new();
    for i in 0..checks::array_loop_len(cx, list)? {
        cx.poll_interrupt()?;
        let v = cx.get_index(list, i)?;
        if !v.is_string() {
            let name = format!("{name}[{i}]");
            return Err(checks::invalid_arg_type(cx, record, &name, &["string"], v));
        }
        out.push(cx.to_rust_string(v)?);
    }
    Ok(out)
}

impl Walk {
    /// `new Glob(pattern, options)`. `record`: the one of `node:fs`.
    fn new<'s>(
        cx: &mut Cx<'s>,
        record: Local<'s>,
        pattern: Local<'s>,
        options: Local<'s>,
        is_sync: bool,
    ) -> JsResult<(Walk, HeldDir<'s>)> {
        let none = Local::undefined();
        let [mut exclude, mut cwd, mut follow, mut types] = [none; 4];
        if !options.is_undefined() {
            let options = checks::object(cx, record, options, "options")?;
            exclude = cx.get(options, "exclude")?;
            cwd = cx.get(options, "cwd")?;
            follow = cx.get(options, "followSymlinks")?;
            types = cx.get(options, "withFileTypes")?;
        }
        let given_root = if cwd.is_undefined_or_null() {
            ".".to_owned()
        } else {
            let cwd = checks::path_if_url(cx, record, cwd)?;
            if !cwd.is_string() {
                return Err(checks::invalid_arg_type(
                    cx,
                    record,
                    "paths[0]",
                    &["string"],
                    cwd,
                ));
            }
            cx.to_rust_string(cwd)?
        };
        let follow = match follow.is_undefined_or_null() {
            true => false,
            false => checks::boolean(cx, record, follow, "options.followSymlinks")?,
        };
        let root = path::resolve_one(cx, &given_root, cfg!(windows))?;
        let given_root = join(&given_root, "");
        let exps = cx.new_record(&[]);
        let mut held = HeldDir {
            exclude: none,
            exps,
            dirent: front::dirent_record(cx, record)?,
        };
        let mut outs = Vec::new();
        if !exclude.is_undefined_or_null() {
            let list = match exclude.as_object() {
                Some(list) if cx.is_array_or_throw(exclude)? => Some(list),
                _ => None,
            };
            if let Some(list) = list {
                let rules = Rules {
                    magic_only: false,
                    ..Rules::USUAL
                };
                for text in texts(cx, record, list, "options.exclude")? {
                    let text = resolve(cx, &root, &text)?;
                    outs.push(compile(cx, &text, rules, exps)?);
                }
            } else if exclude.is_callable() {
                held.exclude = exclude;
            } else {
                let expected = ["string[]", "function"];
                let name = "options.exclude";
                return Err(checks::invalid_arg_type(
                    cx, record, name, &expected, exclude,
                ));
            }
        }
        let patterns = if let Some(list) = pattern.as_object().filter(|_| !pattern.is_callable()) {
            if !cx.is_array_or_throw(pattern)? {
                return Err(checks::invalid_arg_type(
                    cx,
                    record,
                    "patterns",
                    &["Array"],
                    pattern,
                ));
            }
            texts(cx, record, list, "patterns")?
        } else if pattern.is_null() {
            return Err(checks::invalid_arg_type(
                cx,
                record,
                "patterns",
                &["Array"],
                pattern,
            ));
        } else if pattern.is_string() {
            vec![cx.to_rust_string(pattern)?]
        } else {
            return Err(checks::invalid_arg_type(
                cx,
                record,
                "patterns",
                &["string"],
                pattern,
            ));
        };
        let mut walk = Walk {
            given_root,
            root,
            lists: Vec::new(),
            outs,
            types: cx.to_boolean(types),
            follow,
            is_sync,
            disk: Disk {
                cwd: shared(cx)?.proc.cwd.clone(),
                ..Disk::default()
            },
            seen: HashMap::new(),
            results: HashSet::new(),
            found: Vec::new(),
            queue: Vec::new(),
            news: Vec::new(),
            news_at: HashMap::new(),
        };
        let mut rests = Rests::default();
        for pattern in patterns {
            let compiled = compile(cx, &pattern, Rules::USUAL, exps)?;
            for parts in compiled.lists {
                let rests = rests.of(&parts);
                walk.lists.push(Rc::new(List { parts, rests }));
            }
        }
        let want = |list: usize| ListJob {
            list,
            places: Places::one(0),
            links: Places::default(),
            above: None,
        };
        walk.queue.push(Item {
            path: ".".into(),
            wants: (0..walk.lists.len()).map(want).collect(),
        });
        Ok((walk, held))
    }

    fn full(&self, cx: &mut Cx<'_>, path: &str) -> JsResult<String> {
        resolve(cx, &self.root, path)
    }

    /// `#isExcluded(path)`
    fn is_out<'s>(&self, cx: &mut Cx<'s>, held: HeldDir<'s>, path: &str) -> JsResult<bool> {
        for out in &self.outs {
            if matches(cx, out, held.exps, path)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `cache.add(path, pattern)`: false if all of it is new.
    fn was_seen(&mut self, path: &Rc<str>, want: &ListJob) -> bool {
        let rests = &self.lists[want.list].rests;
        let seen = self.seen.entry(Rc::clone(path)).or_default();
        let mut old = false;
        for at in want.places.iter() {
            let rest = rests.get(at).or(rests.last()).copied().unwrap_or(0);
            if seen.contains(&rest) {
                old = true;
            } else {
                seen.push(rest);
            }
        }
        old
    }

    /// `cache.seen(path, pattern, index)`
    fn has_seen(&self, path: &str, list: &List, at: usize) -> bool {
        let rest = list.rests.get(at).or(list.rests.last()).copied();
        let seen = self.seen.get(path);
        seen.is_some_and(|seen| rest.is_some_and(|rest| seen.contains(&rest)))
    }

    /// `results.add(path)`
    fn add<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        held: HeldDir<'s>,
        path: &Rc<str>,
        kind: Option<i32>,
    ) -> JsResult<()> {
        if self.results.contains(path) {
            return Ok(());
        }
        if !self.outs.is_empty() {
            let full = self.full(cx, path)?;
            if self.is_out(cx, held, &full)? {
                return Ok(());
            }
        }
        self.results.insert(Rc::clone(path));
        self.found.push(FoundPath {
            path: Rc::clone(path),
            kind,
        });
        Ok(())
    }

    /// `#addSubpattern(path, pattern)`
    fn go_on<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        held: HeldDir<'s>,
        path: Rc<str>,
        want: ListJob,
    ) -> JsResult<()> {
        if !self.outs.is_empty() {
            if self.is_out(cx, held, &path)? {
                return Ok(());
            }
            // (a folder has a pattern that ends with a `/` too)
            let mut full = self.full(cx, &path)?;
            full.push('/');
            if self.is_out(cx, held, &full)? {
                full.pop();
                if self.disk.kind(&full) == Some(KIND_FOLDER) {
                    return Ok(());
                }
            }
        }
        if !held.exclude.is_undefined() {
            let shown = if self.types {
                // (from the folder of the process, also with a `cwd`: as node does)
                match self.disk.kind(&path) {
                    Some(kind) => Some(held.entry(cx, &path, kind)?),
                    None => None,
                }
            } else {
                Some(cx.new_string(&path)?.into())
            };
            if let Some(shown) = shown
                && is_true(cx, held.exclude, shown)?
            {
                return Ok(());
            }
        }
        self.push(path, want);
        Ok(())
    }

    fn push(&mut self, path: Rc<str>, want: ListJob) {
        if let Some(at) = self.news_at.get(&path) {
            self.news[*at].wants.push(want);
            return;
        }
        self.news_at.insert(Rc::clone(&path), self.news.len());
        self.news.push(Item {
            path,
            wants: vec![want],
        });
    }

    /// What [`Walk::visit`] of the item needs of the disk; `None`: nothing that is not here.
    fn ask(&self, cx: &mut Cx<'_>, item: &Item) -> JsResult<Option<Ask>> {
        let path = self.full(cx, &item.path)?;
        let kind = self.disk.kinds.get(&path).copied();
        if kind.is_some_and(|kind| !matches!(kind, Some(KIND_FOLDER | KIND_LINK))) {
            return Ok(None);
        }
        // (a link to no folder)
        if self.disk.folders.get(&path) == Some(&false) {
            return Ok(None);
        }
        let (mut names, mut rows) = (Vec::new(), false);
        for want in &item.wants {
            let list = &self.lists[want.list];
            let last = list.parts.len() - 1;
            let only = match want.places.0[..] {
                [only] => list.text(only as usize),
                _ => None,
            };
            names.extend(only);
            rows |= only.is_none();
            names.extend(list.text(last).filter(|_| want.places.has(last)));
        }
        let has_kind = |path: String| self.disk.kinds.contains_key(&path);
        let has_rows = !rows || self.disk.rows.contains_key(&path);
        if kind.is_some() && has_rows && names.iter().all(|name| has_kind(join(&path, name))) {
            return Ok(None);
        }
        Ok(Some(Ask {
            names: names.into_iter().map(str::to_owned).collect(),
            rows: !has_rows,
            kind: kind.flatten(),
            path,
        }))
    }

    /// The last item of the queue against its folder.
    fn visit<'s>(&mut self, cx: &mut Cx<'s>, held: HeldDir<'s>) -> JsResult<()> {
        let Some(item) = self.queue.pop() else {
            return Ok(());
        };
        for want in item.wants {
            cx.poll_interrupt()?;
            self.visit_want(cx, held, &item.path, want)?;
        }
        self.queue.append(&mut self.news);
        self.news_at.clear();
        Ok(())
    }

    /// `#addSubpatterns(path, pattern)`
    fn visit_want<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        held: HeldDir<'s>,
        path: &Rc<str>,
        want: ListJob,
    ) -> JsResult<()> {
        if self.was_seen(path, &want) {
            return Ok(());
        }
        let list = Rc::clone(&self.lists[want.list]);
        let full = self.full(cx, path)?;
        let kind = self.disk.kind(&full);
        let last = list.parts.len() - 1;
        let is_folder = match kind {
            Some(KIND_FOLDER) => true,
            Some(KIND_LINK) if self.follow => self.disk.is_folder(&full),
            Some(KIND_LINK) => want.places.iter().any(|at| !want.links.has(at)),
            _ => false,
        };
        let is_end = list.text(last) == Some("");
        let is_last = want.places.has(last)
            || is_end
                && is_folder
                && last > 0
                && want.places.has(last - 1)
                && list.is_stars(last - 1);
        if self.is_out(cx, held, &full)? {
            return Ok(());
        }
        if want.places.has(0) {
            let start = match list.text(0) {
                Some(drive) if cfg!(windows) && drive.ends_with(':') => Some(format!("{drive}\\")),
                Some("") => Some("/".to_owned()),
                Some("..") => Some("../".to_owned()),
                Some(".") => Some(".".to_owned()),
                _ => None,
            };
            if let Some(start) = start {
                return self.go_on(cx, held, start.into(), want.next(Places::one(1)));
            }
        }
        if is_last && let Some(name) = list.text(last) {
            let kind = self.disk.kind(&join(&full, name));
            if kind.is_some() && (is_folder || !name.is_empty()) {
                let found: Rc<str> = join(path, name).into();
                self.add(cx, held, &found, kind)?;
            }
            if want.places.0.len() == 1 && want.places.has(last) {
                return Ok(());
            }
        } else if is_last && list.is_stars(last) {
            // (`.` only for a pattern that starts with it, and for `**` alone)
            let has_dot = list.text(0) == Some(".") || last == 0 && kind.is_some();
            if &**path != "." || has_dot {
                self.add(cx, held, path, kind)?;
            }
        }
        if !is_folder {
            return Ok(());
        }
        let mut above = want.above.clone();
        if self.follow
            && let Some(real) = self.disk.real(&full)
        {
            let mut folder = &above;
            while let Some(one) = folder {
                // (a link to a folder above)
                if one.real == real {
                    return Ok(());
                }
                folder = &one.next;
            }
            above = Some(Rc::new(Above { real, next: above }));
        }
        let only = match want.places.0[..] {
            [only] => list.text(only as usize),
            _ => None,
        };
        let rows: Rc<[Row]> = match only {
            Some(name) => match self.disk.kind(&join(&full, name)) {
                Some(kind) => Rc::new([Row {
                    name: name.to_owned(),
                    kind,
                }]),
                None => return Ok(()),
            },
            None => self.disk.rows(&full),
        };
        let folder = Folder {
            path,
            full: &full,
            list: &list,
            want: &want,
            is_last,
        };
        for row in &*rows {
            self.visit_row(cx, held, &folder, row, &above)?;
        }
        Ok(())
    }

    /// One entry of the folder.
    fn visit_row<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        held: HeldDir<'s>,
        folder: &Folder<'_>,
        row: &Row,
        above: &Chain,
    ) -> JsResult<()> {
        let Folder {
            path,
            full,
            list,
            want,
            is_last,
        } = *folder;
        let last = list.parts.len() - 1;
        let name = row.name.as_str();
        // (most entries have no use for their paths)
        let place = |place: &mut Option<Rc<str>>| {
            Rc::clone(place.get_or_insert_with(|| join(path, name).into()))
        };
        let mut at_place: Option<Rc<str>> = None;
        let is_link = row.kind == KIND_LINK;
        let is_folder = row.kind == KIND_FOLDER
            || self.follow && is_link && self.disk.is_folder(&join(full, name));
        let (mut next, mut links) = (Places::default(), Places::default());
        for at in want.places.iter() {
            let Some(part) = list.at(at) else {
                continue;
            };
            let over_link = !self.follow && want.links.has(at);
            match part {
                Piece::Stars => {
                    let is_hit = list.hits(cx, held, at + 1, name)?;
                    if is_hidden(name) {
                        let after = (at + 1..).find(|i| !list.is_stars(*i)).unwrap_or(at + 1);
                        if !list.hits(cx, held, after, name)? {
                            continue;
                        }
                    }
                    if !held.exclude.is_undefined() {
                        let shown = match self.types {
                            true => held.entry(cx, &join(full, name), row.kind)?,
                            false => cx.new_string(name)?.into(),
                        };
                        if is_true(cx, held.exclude, shown)? {
                            continue;
                        }
                    }
                    if !over_link && is_folder {
                        next.add(at);
                    } else if !over_link && at == last {
                        let found = place(&mut at_place);
                        self.add(cx, held, &found, Some(row.kind))?;
                    }
                    if is_hit && at + 1 == last && !is_last {
                        let found = place(&mut at_place);
                        self.add(cx, held, &found, Some(row.kind))?;
                    } else if is_hit && is_folder {
                        // (`**/b/c` at `a/b`: `c` is next)
                        next.add(at + 2);
                    }
                    if (is_hit || list.text(0) == Some(".")) && is_folder && !over_link {
                        next.add(at + 1);
                    }
                    if !self.follow && is_link {
                        links.add(at);
                    }
                    if is_folder && list.text(at + 1) == Some("..") {
                        self.go_up(cx, held, folder, at + 1)?;
                    }
                }
                Piece::Text(text) => {
                    if text == name && at != last {
                        next.add(at + 1);
                    } else if text == "." && list.hits(cx, held, at + 1, name)? {
                        if at + 1 == last {
                            let found = place(&mut at_place);
                            self.add(cx, held, &found, Some(row.kind))?;
                        } else {
                            next.add(at + 2);
                        }
                    }
                }
                Piece::Usual(_) | Piece::RegExp(..) => {
                    if (at == last || is_folder) && part.hits(cx, held.exps, name)? {
                        if at == last {
                            let found = place(&mut at_place);
                            self.add(cx, held, &found, Some(row.kind))?;
                        } else {
                            next.add(at + 1);
                        }
                    }
                }
            }
        }
        if next.0.is_empty() {
            return Ok(());
        }
        self.disk.kinds.insert(join(full, name), Some(row.kind));
        let want = ListJob {
            list: want.list,
            places: next,
            links,
            above: above.clone(),
        };
        let path = place(&mut at_place);
        self.go_on(cx, held, path, want)
    }

    /// `**/..` at an entry that is a folder: this folder and the one above it are next, or results.
    fn go_up<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        held: HeldDir<'s>,
        folder: &Folder<'_>,
        up: usize,
    ) -> JsResult<()> {
        let Folder {
            path, list, want, ..
        } = *folder;
        let above: Rc<str> = join(path, "..").into();
        if up + 1 < list.parts.len() {
            for path in [path, &above] {
                if !self.news_at.contains_key(path) && !self.has_seen(path, list, up + 1) {
                    self.push(Rc::clone(path), want.next(Places::one(up + 1)));
                }
            }
            return Ok(());
        }
        let here = want.next(Places::one(up));
        for path in [path, &above] {
            if !self.has_seen(path, list, up) {
                self.was_seen(path, &here);
                let kind = match self.types {
                    true => {
                        let full = self.full(cx, path)?;
                        self.disk.kind(&full)
                    }
                    false => None,
                };
                self.add(cx, held, path, kind)?;
            }
        }
        Ok(())
    }

    /// The names that were found since the last call, as an array.
    fn give<'s>(&mut self, cx: &mut Cx<'s>, held: HeldDir<'s>) -> JsResult<Local<'s, JsArray>> {
        let out = cx.new_array();
        for (i, found) in (0..).zip(std::mem::take(&mut self.found)) {
            let v = if !self.types {
                cx.new_string(&found.path)?.into()
            } else {
                let at = if !self.is_sync {
                    self.full(cx, &found.path)?
                } else if is_absolute(&found.path) {
                    found.path.to_string()
                } else {
                    join(&self.given_root, &found.path)
                };
                let kind = match found.kind {
                    Some(kind) => Some(kind),
                    None => self.disk.kind(&at),
                };
                match kind {
                    Some(kind) => held.entry(cx, &at, kind)?,
                    None => Local::null(),
                }
            };
            cx.create_data_property_index_or_throw(out, i, v)?;
        }
        Ok(out)
    }
}

fn is_absolute(path: &str) -> bool {
    if cfg!(windows) {
        path_win32::is_absolute(path)
    } else {
        path.starts_with('/')
    }
}

/// What [`Walk::visit_row`] needs of its folder.
#[derive(Clone, Copy)]
struct Folder<'a> {
    path: &'a Rc<str>,
    full: &'a str,
    list: &'a List,
    want: &'a ListJob,
    is_last: bool,
}

fn is_true<'s>(cx: &mut Cx<'s>, f: Local<'s>, v: Local<'s>) -> JsResult<bool> {
    let answer = cx.call(f, Local::undefined(), &[v])?;
    Ok(cx.to_boolean(answer))
}

/// A number for each list of parts that is the end of a pattern.
#[derive(Default)]
struct Rests(HashMap<String, u32>);

impl Rests {
    /// The numbers for the rests of `parts` from each place on; the last one is for the empty rest.
    fn of(&mut self, parts: &[Piece]) -> Vec<u32> {
        let mut key = String::new();
        let mut out = vec![self.number("")];
        for (i, part) in parts.iter().enumerate().rev() {
            let text = match part {
                Piece::Text(text) => text.clone(),
                Piece::RegExp(_, glob) => format!("\0{glob}"),
                other => format!("\0{other:?}"),
            };
            key = if i + 1 == parts.len() {
                text
            } else {
                format!("{text}/{key}")
            };
            out.push(self.number(&key));
        }
        out.reverse();
        out
    }

    fn number(&mut self, key: &str) -> u32 {
        let next = self.0.len() as u32;
        *self.0.entry(key.to_owned()).or_insert(next)
    }
}

// ---- the walks that wait -------------------------------------------------------------------------

/// The data of the patterns and of the walks of a runtime.
#[derive(Default)]
pub(crate) struct State {
    pub(super) cache: Cache,
    /// The walks of `fs.glob` and `fs.promises.glob`, by number.
    walks: std::cell::RefCell<HashMap<u32, Waiting>>,
    /// At this count the next new walk looks for those that nobody has any more.
    sweep_at: std::cell::Cell<usize>,
}

struct Waiting {
    walk: Walk,
    /// The function `more` of an async generator; the walk ends with it. None: of `fs.glob`.
    owner: Option<WeakId>,
    news: Arc<Mutex<News>>,
}

enum NextStep<'s> {
    /// The names, as there is nothing more to read, or as some are enough.
    Names(Local<'s, JsArray>),
    Read(Vec<Ask>),
}

impl Waiting {
    /// Goes on as far as the disk is known.
    fn next<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        held: HeldDir<'s>,
        some: bool,
        must_wait: bool,
    ) -> JsResult<NextStep<'s>> {
        let news = std::mem::take(&mut *self.news.lock().unwrap_or_else(PoisonError::into_inner));
        let walk = &mut self.walk;
        walk.disk.take(news);
        loop {
            let is_enough = some && !walk.found.is_empty();
            let Some(item) = walk.queue.last().filter(|_| !is_enough) else {
                return match must_wait {
                    true => Ok(NextStep::Read(Vec::new())),
                    false => walk.give(cx, held).map(NextStep::Names),
                };
            };
            if walk.ask(cx, item)?.is_none() {
                walk.visit(cx, held)?;
                continue;
            }
            let mut asks = Vec::new();
            for item in walk.queue.iter().rev().take(AT_ONCE) {
                asks.extend(walk.ask(cx, item)?);
            }
            return Ok(NextStep::Read(asks));
        }
    }
}

/// The least count of walks that makes a look for dead ones.
const FIRST_SWEEP: usize = 16;

fn sweep(cx: &mut Cx<'_>, rt: &crate::state::Shared) {
    let mut walks = rt.globs.walks.borrow_mut();
    if walks.len() < rt.globs.sweep_at.get().max(FIRST_SWEEP) {
        return;
    }
    walks.retain(|_, waiting| {
        let Some(owner) = waiting.owner else {
            return true;
        };
        let lives = cx.weak_value(owner).is_some();
        if !lives {
            cx.drop_weak(owner);
        }
        lives
    });
    rt.globs.sweep_at.set(walks.len() * 2);
}

/// Who gets the names: the items of the record of a job.
mod job {
    /// The number of the walk, and the record of a `HeldDir`.
    pub(super) const ID: u64 = 0;
    /// The function of `fs.glob`, or the promise of `more()`.
    pub(super) const TO: u64 = 2;
}

/// Goes on with the walk of `data` (the record of [`job`]); if it has to read, a job of the pool does that, and `data`
/// waits for it. `some`: not all names at once.
fn go<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    data: Local<'s>,
    some: bool,
    must_wait: bool,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let [id, held] = slots(cx, data, job::ID)?;
    let held = HeldDir::of(cx, held)?;
    let (rt, id) = (shared(cx)?, cx.to_uint32(id)?);
    // (`exclude` can start another walk: this one is out of the table meanwhile)
    let Some(mut waiting) = rt.globs.walks.borrow_mut().remove(&id) else {
        return Ok(Some(cx.new_array()));
    };
    let next = waiting.next(cx, held, some, must_wait);
    let (follow, place) = (waiting.walk.follow, Arc::clone(&waiting.news));
    if next.is_err() || matches!(next, Ok(NextStep::Names(_))) && waiting.walk.queue.is_empty() {
        if let Some(owner) = waiting.owner {
            cx.drop_weak(owner);
        }
    } else {
        rt.globs.walks.borrow_mut().insert(id, waiting);
    }
    let asks = match next? {
        NextStep::Names(names) => return Ok(Some(names)),
        NextStep::Read(asks) => asks,
    };
    let op = rt.lp.next_id();
    let finish = cx.new_builtin_closure(finish, "", 2, record);
    let entry = cx.new_record(&[finish.into(), data]);
    let k = checks::keep(cx, record)?;
    keep::store(cx, k, op, "FSREQPROMISE", entry)?;
    rt.lp.begin_op(op);
    let waker = rt.lp.waker();
    pool::run(Box::new(move || {
        let news = read(asks, follow);
        *place.lock().unwrap_or_else(PoisonError::into_inner) = news;
        waker.post(Task::Completion { op, result: Ok(0) });
    }));
    Ok(None)
}

/// The job of the record `args.get(0)` ended. With `args.get(1)` the program ends: nobody gets the names.
fn finish<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let (record, data) = (cx.closure_data(args.callee()), args.get(0));
    if args.get(1).as_bool() == Some(true) {
        return Ok(none);
    }
    let [to] = slots(cx, data, job::TO)?;
    let is_call = to.is_callable();
    let (error, names) = match go(cx, record, data, !is_call, false) {
        Ok(None) => return Ok(none),
        Ok(Some(names)) => (None, names.into()),
        Err(t) => (Some(cx.catch_exception(t)?), none),
    };
    match (to.as_object(), error) {
        (_, Some(error)) if is_call => cx.call(to, none, &[error]),
        (_, None) if is_call => cx.call(to, none, &[Local::null(), names]),
        (Some(promise), Some(error)) => {
            cx.reject_promise(promise, error);
            Ok(none)
        }
        (Some(promise), None) => {
            let names = some_or_none(cx, names)?;
            cx.resolve_pending(promise, names)?;
            Ok(none)
        }
        (None, _) => Ok(none),
    }
}

/// The names for the generator; undefined: there are no more.
fn some_or_none<'s>(cx: &mut Cx<'s>, names: Local<'s>) -> JsResult<Local<'s>> {
    let count = cx.get_v(names, "length")?;
    Ok(if count.as_number() == Some(0.0) {
        Local::undefined()
    } else {
        names
    })
}

// ---- the functions -------------------------------------------------------------------------------

/// `fs.globSync(pattern, options)`
pub(in super::super) fn glob_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (mut walk, held) = Walk::new(cx, record, args.get(0), args.get(1), true)?;
    while !walk.queue.is_empty() {
        walk.visit(cx, held)?;
    }
    walk.give(cx, held).map(Into::into)
}

/// The files that a run of `node:test` takes (`createTestFileList`): those of `patterns` below `cwd`, with no look into
/// a folder with the name `node_modules`. The bool: a pattern has magic (`hasMagic`).
pub(in crate::node) fn test_files<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    patterns: Local<'s>,
    cwd: &str,
) -> JsResult<(Local<'s>, bool)> {
    super::super::super::get(cx, k, "node:fs")?;
    let record = keep::mods_get(cx, k, super::super::FS_RECORD)?.unwrap_or(Local::undefined());
    let options = cx.new_object();
    let cwd: Local<'s> = cx.new_string(cwd)?.into();
    let skip = cx.new_builtin_closure(is_modules, "exclude", 1, Local::undefined());
    for (name, v) in [("cwd", cwd), ("exclude", skip.into())] {
        cx.create_data_property_or_throw(options, name, v)?;
    }
    let (mut walk, held) = Walk::new(cx, record, patterns, options.into(), true)?;
    let is_text = |part: &Piece| matches!(part, Piece::Text(_));
    let has_magic = walk.lists.iter().any(|l| !l.parts.iter().all(is_text));
    while !walk.queue.is_empty() {
        cx.poll_interrupt()?;
        walk.visit(cx, held)?;
    }
    Ok((walk.give(cx, held)?.into(), has_magic))
}

/// `(name) => name === 'node_modules'`
fn is_modules<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = cx.key("node_modules").value();
    Ok(Local::boolean(cx.is_strictly_equal(args.get(0), name)))
}

/// `fs.glob(pattern, options, callback)`
pub(in super::super) fn glob_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (mut options, mut cb) = (args.get(1), args.get(2));
    if options.is_callable() {
        (options, cb) = (Local::undefined(), options);
    }
    checks::function(cx, record, cb, "cb")?;
    let (walk, held) = Walk::new(cx, record, args.get(0), options, false)?;
    let id = put(cx, walk, None)?;
    let held = held.record(cx);
    let data = cx.new_record(&[Local::number(f64::from(id)), held, cb]);
    go(cx, record, data.into(), false, true)?;
    Ok(Local::undefined())
}

/// Puts a walk in the table; its number.
fn put<'s>(cx: &mut Cx<'s>, walk: Walk, owner: Option<Local<'s>>) -> JsResult<u32> {
    let rt = shared(cx)?;
    sweep(cx, &rt);
    let waiting = Waiting {
        walk,
        owner: owner.map(|owner| cx.new_weak(owner, 0)),
        news: Arc::default(),
    };
    let id = rt.lp.next_id();
    rt.globs.walks.borrow_mut().insert(id, waiting);
    Ok(id)
}

const FILE: &str = "node:internal/fs/glob";
const GLOB_TS: &str = include_str!("../../lib/fs_glob.ts");

/// `fs.promises.glob(pattern, options)`: an async generator.
pub(in super::super) fn glob_promise<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let [mut make] = slots(cx, record, front::GLOB)?;
    if make.is_undefined() {
        let host = cx.new_object();
        cx.define_host_members(host, generator_host, record)?;
        let factory = run_lib_ts(cx, FILE, GLOB_TS)?;
        make = cx.call(factory, Local::undefined(), &[host.into()])?;
        front::put_slot(cx, record, front::GLOB, make);
    }
    cx.call(make, Local::undefined(), &[args.get(0), args.get(1)])
}

fn generator_host(t: &mut HostTable) {
    t.file(FILE);
    t.method("start", 2, start);
}

/// `start(pattern, options)` of the generator: the function `more`.
fn start<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (walk, held) = Walk::new(cx, record, args.get(0), args.get(1), false)?;
    let held = held.record(cx);
    let data = cx.new_record(&[Local::undefined(), held, record]);
    let more = cx.new_builtin_closure(more, "more", 0, data);
    let id = put(cx, walk, Some(more.into()))?;
    front::put_slot(cx, data.into(), job::ID, Local::number(f64::from(id)));
    Ok(more.into())
}

/// `more()`: the next names, or a promise of them; undefined at the end.
fn more<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [id, held, record] = slots(cx, data, job::ID)?;
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    // (the job has the function too: its walk lives as long as it)
    let job = cx.new_record(&[id, held, promise.into(), args.callee().into()]);
    match go(cx, record, job.into(), true, false)? {
        Some(names) => some_or_none(cx, names.into()),
        None => Ok(promise.into()),
    }
}

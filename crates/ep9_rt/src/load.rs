//! Where the code of a module file comes from: the bytecode units of a binary, the compile counts
//! and the `--load-stats` text (R40 W3-3).
//!
//! ```text
//!  the text of an ES module FILE (the entry in runtime.rs, the load hook in module/mod.rs)
//!    ask(path, text) ─► the unit source of the run ([`UnitSource`]; RuntimeOptions::units)
//!         not listed ─────────────► None: the compile of before, no line
//!         Asked { outcome, unit } ─► take(): one stats line, at most one warning for the file,
//!                                    then the unit, or None: the compile of before
//! ```
//!
//! `ep9_rt` opens no unit: it has no edge to `ep9_unit` (H40 rule A-2; rt-guards DEPS). The binary
//! gives the opener as a plain function pointer, so the front and the options stay plain data; the
//! body of `ep9 run --unit-dir` is in `crates/ep9_cli/src/units.rs`. Never asked: a CommonJS text
//! (its compile is of the wrapper text with a completion value: no unit has that form), the
//! facades, the boot script, the entry wrapper, `node:vm`, eval and `-e` text.
//!
//! The second source of a unit is the code cache on disk ([`CodeCache`]), for each text of a file, of a
//! CommonJS module too. The binary gives it in the same way (`crates/ep9_cli/src/code_cache.rs`); it is
//! off until a flag, an env var or `module.enableCompileCache()` switches it on:
//!
//! ```text
//!  the text of a file, as the front end gets it ─► file_code(name, code, compile)
//!    off ─► compile
//!    on  ─► look(code) ─ hit ─► the unit
//!                      └ miss ─► compile ─► `name` is a regular file? ─► keep(code, unit)
//! ```
//!
//! That one question keeps every text out of the folder that is no file: a `data:` URL, a virtual module
//! of a hook, a pipe. Eval, the Function family, `node:vm`, `-e` and the texts of the binary do not come
//! here at all. What a hook, or `module._compile`, gives for a file is stored under the key of what it gave.
//!
//! The counts and the names are plain data in a thread-local (no JS value, rule G-1). The bare
//! engine of `ep9 <file>` uses the same counts and the same text.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::Entry as Place;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

use ep9_bytecode::{TsFlags, UnitString, VerifiedUnit};
use ep9_frontend::CodegenError;

use crate::error::RtError;
use crate::options::{Entry, RuntimeOptions};
use crate::runtime::read_entry;
use crate::state::{self, Out};

// ---- the unit source -----------------------------------------------------------------------------

/// The bytecode units of a run. It answers for the files of its index only. `Send`: it is opened
/// beside the start of the isolate (`Ahead`).
pub trait UnitSource: Send {
    /// How many files the index has.
    fn files(&self) -> usize;

    /// The name that the index gives the file `path` (a [`real_path`]); `None`: not listed.
    fn name(&self, path: &Path) -> Option<&str>;

    /// Opens the unit of the file `path` (a [`real_path`]) for `text`, the text that the file has
    /// now, as an ES module; `None`: not listed. It runs no JS and never panics.
    fn open(&self, path: &Path, text: &str) -> Option<Asked>;
}

/// Opens a unit folder. An error is the reason of the one warning line: the run then compiles
/// every file.
pub type OpenUnits = fn(&Path) -> Result<Box<dyn UnitSource>, String>;

/// `RuntimeOptions::units`: the unit folder of a run and what opens it.
#[derive(Clone, Debug)]
pub struct UnitFolder {
    /// The folder as the caller names it; a relative one starts as a relative entry path does.
    pub dir: PathBuf,
    pub open: OpenUnits,
}

/// What became of a unit that was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The unit runs.
    Load,
    /// The unit runs; it has no native part, so a difference of a native contract drops nothing.
    NativeNa,
    /// The unit runs; its native part is not used.
    Bytecode,
    /// A unit of another engine build or bytecode ABI.
    Source,
    /// A damaged unit: no part of it is used.
    LoadError,
    /// The text of the file, or the flags (also those of its tsconfig.json), are not those of the unit.
    Stale,
    /// The index names the file, but there is no unit.
    Missing,
    /// The index names the file, but it runs as CommonJS or as a classic script.
    NotAModule,
}

impl Outcome {
    /// The word of the stats lines and the warnings.
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Load => "load",
            Outcome::NativeNa => "native-n/a",
            Outcome::Bytecode => "bytecode",
            Outcome::Source => "source",
            Outcome::LoadError => "load-error",
            Outcome::Stale => "stale",
            Outcome::Missing => "missing",
            Outcome::NotAModule => "not-a-module",
        }
    }

    /// Every part of the unit is used: no warning.
    pub fn is_full(self) -> bool {
        matches!(self, Outcome::Load | Outcome::NativeNa)
    }
}

/// The answer for one file.
#[derive(Debug)]
pub struct Asked {
    /// The file as the index names it.
    pub file: String,
    pub outcome: Outcome,
    /// Why the unit, or its native part, is not used; empty for a full load.
    pub reason: String,
    /// The unit, for the outcomes that run it.
    pub unit: Option<VerifiedUnit>,
    /// The native code of the unit, in a run that takes it. It waits here until the unit runs
    /// (`Asked::take`).
    pub native: Option<ep9_vm::UnitCode>,
}

impl Asked {
    /// The warning for the file shown as `file`; `None` when every part of the unit is used.
    pub fn warning(&self, file: &str) -> Option<String> {
        let (outcome, reason) = (self.outcome.name(), &self.reason);
        if self.outcome.is_full() {
            None
        } else if self.unit.is_some() {
            Some(format!(
                "warning: {file}: native part of the unit not used ({outcome}: {reason})"
            ))
        } else {
            Some(format!(
                "warning: {file}: bytecode unit not used ({outcome}: {reason}); compiled from its text"
            ))
        }
    }

    /// True when the unit can be used and has an `import` or `export` entry. The text then has a
    /// static `import` or `export` statement (BytecodeGen writes the entries for those only), so it
    /// is an ES module by node's syntax detection too: it never compiles as CommonJS.
    pub(crate) fn proves_module(&self) -> bool {
        self.unit.as_ref().is_some_and(proves_module)
    }

    /// True when the unit can be used.
    pub(crate) fn has_unit(&self) -> bool {
        self.unit.is_some()
    }

    /// Reports the answer (a stats line, a warning); gives the unit if it can be used. The thread that
    /// loads the unit calls it: the native code waits there for that load.
    pub(crate) fn take(self) -> Option<VerifiedUnit> {
        if let Some(rt) = state::current() {
            rt.units.report(&self, &rt.out);
        }
        if let Some(code) = self.native {
            code.offer();
        }
        self.unit
    }

    /// [`Asked::take`] for a TypeScript file whose project has the options `types()` (`None`: a file with
    /// no types). They change the code of class fields: a unit of other options is stale.
    pub(crate) fn take_for(
        mut self,
        types: impl FnOnce() -> Option<TsFlags>,
    ) -> Option<VerifiedUnit> {
        if let Some(unit) = &self.unit
            && unit.unit().header.typescript != types()
        {
            self.outcome = Outcome::Stale;
            self.reason = "the unit was made with other TypeScript options".to_string();
            self.unit = None;
        }
        self.take()
    }

    /// The same file, but it runs as CommonJS or as a classic script: reported, no unit.
    pub(crate) fn refuse(self) {
        not_a_module(self.file).take();
    }
}

fn proves_module(unit: &VerifiedUnit) -> bool {
    unit.unit().module_records.as_ref().is_some_and(|m| {
        !(m.requested_modules.is_empty()
            && m.import_entries.is_empty()
            && m.local_export_entries.is_empty()
            && m.indirect_export_entries.is_empty()
            && m.star_export_entries.is_empty())
    })
}

fn not_a_module(file: String) -> Asked {
    Asked {
        file,
        outcome: Outcome::NotAModule,
        reason: "the file does not run as an ES module".to_string(),
        unit: None,
        native: None,
    }
}

/// The unit source of a run, for the 2 threads of [`Ahead`].
type Source = Arc<Mutex<Box<dyn UnitSource>>>;

/// The units of a run opened ahead of the loader, on the thread that started the isolate thread and
/// has nothing else to do:
///
/// ```text
///  main thread      the folder ─► the TS files of the runtime ([`HostUnits`]) ─┐
///                     ─► the entry's unit ─────────────────────────────────────┼─┐
///                     ─► the units of its static imports ──────────────────────┼─┼───────────────┐┐┐
///  isolate thread   the isolate ─► its globals run the files of the runtime ───┘ │               │││
///                     ─► turn 0 ─────────────────────────────────────────────────┘ ─► the modules ┘┘┘
/// ```
///
/// It changes no answer, and reports nothing: the isolate thread does that at the place of before. The
/// loader reads the text of each module but the entry itself, when it loads it, and takes a unit from
/// here only if that text is the one that the unit was opened for ([`Walk::opened`]).
pub(crate) struct Ahead {
    folder: Result<Source, String>,
    entry: Option<EntryFile>,
    /// The units of the static imports.
    walk: Arc<Walk>,
}

/// The entry file of a run. It is read once, also when the read fails or gives no text: a file that
/// was opened before the run (`/dev/fd/0`) can stand at its end after that.
pub(crate) struct EntryFile {
    /// What [`read_entry`] gave.
    pub(crate) text: Result<String, RtError>,
    /// The [`real_path`] of the file.
    pub(crate) real: Option<PathBuf>,
    /// The answer for the file as an ES module; not reported yet.
    pub(crate) asked: Option<Asked>,
}

/// The files that the other thread opens units for: the static imports of the entry, and theirs, in
/// the order of the loader. Each unit is opened once, by the thread that comes to its file first.
#[derive(Default)]
struct Walk {
    files: Mutex<Files>,
    /// For the isolate thread: a file is no longer [`Import::Coming`].
    came: Condvar,
}

#[derive(Default)]
struct Files {
    by_path: HashMap<PathBuf, Import>,
    /// The isolate thread waits at [`Walk::came`].
    waits: bool,
    /// The other thread opens no more units; then only the units that nobody took are kept.
    ended: bool,
}

/// What became of a file of the walk.
enum Import {
    /// The other thread comes to it.
    Coming,
    /// Its unit, opened for the text `text`; not reported yet.
    Open { text: String, asked: Box<Asked> },
    /// No unit comes from the other thread: there is none, the isolate thread has it, or it came first.
    Gone,
}

/// What the thread that started the isolate thread does for a run.
pub(crate) struct AheadWork {
    /// The entry is a file: the runtime needs the units of [`HostUnits::open_for_start`].
    file: bool,
    serve_main: bool,
    /// For a run with a unit folder.
    files: Option<FileWork>,
}

/// What [`Ahead`] does for a run.
struct FileWork {
    units: UnitFolder,
    entry: Option<PathBuf>,
    runtime: SyncSender<Ahead>,
}

impl Ahead {
    /// The work for a run with `opts`, and what its runtime gets from it if it has a unit folder.
    pub(crate) fn plan(opts: &RuntimeOptions) -> (AheadWork, Option<Receiver<Ahead>>) {
        let mut entry = match &opts.entry {
            Entry::File(path) | Entry::Module(path) => Some(path.clone()),
            Entry::Script(_) | Entry::Eval { .. } | Entry::Stdin | Entry::Tests => None,
        };
        let mut work = AheadWork {
            file: entry.is_some(),
            serve_main: opts.port.is_some(),
            files: None,
        };
        let Some(mut units) = opts.units.clone() else {
            return (work, None);
        };
        // As `Runtime::new` and `Runtime::entry_path` do it.
        if let Some(cwd) = &opts.cwd {
            let cwd = std::path::absolute(cwd).unwrap_or_else(|_| cwd.clone());
            units.dir = cwd.join(units.dir);
            entry = entry.map(|path| cwd.join(path));
        }
        let (runtime, ahead) = std::sync::mpsc::sync_channel(1);
        work.files = Some(FileWork {
            units,
            entry,
            runtime,
        });
        (work, Some(ahead))
    }
}

impl AheadWork {
    pub(crate) fn run(self) {
        // The hashes of the units run before the first isolate of the process is there.
        ep9_vm::prepare_process();
        let host = move || {
            if let Some(units) = HOST_UNITS.get() {
                units.open_for_start(self.file, self.serve_main);
            }
        };
        match self.files {
            Some(files) => files.run(host),
            None => host(),
        }
    }
}

/// The most files, and the most bytes of the entry, of a program whose units take the main thread
/// about 1 ms: that is when the runtime comes to the entry.
const FEW_FILES: usize = 64;
const SMALL_ENTRY: usize = 128 << 10;

impl FileWork {
    /// Opens the units and gives them to the runtime. It ends early if nobody takes them. `host` opens
    /// the units of the runtime itself: only before a small program, because the runtime waits for the
    /// files of a big one, and has the time for its own units.
    fn run(self, host: impl FnOnce()) {
        let folder = (self.units.open)(&self.units.dir).map(|f| Arc::new(Mutex::new(f)));
        let source = folder.as_ref().ok().map(Arc::clone);
        let few = source.as_ref().is_none_or(|s| lock(s).files() <= FEW_FILES);
        // Nothing is read from a pipe here: the runtime says first that the folder does not open.
        let regular = |path: &PathBuf| std::fs::metadata(path).is_ok_and(|m| m.is_file());
        let entry = self.entry.filter(regular);
        let entry = entry.map(|path| (read_entry(&path), path));
        let small = |(text, _): &(Result<String, RtError>, _)| {
            text.as_ref().map_or(0, String::len) <= SMALL_ENTRY
        };
        if few && entry.as_ref().is_none_or(small) {
            host();
        }
        let entry = entry.map(|(text, path)| {
            let real = real_path(&path).ok();
            let asked = match (&source, &real, &text) {
                (Some(source), Some(real), Ok(text)) => lock(source).open(real, text),
                _ => None,
            };
            EntryFile { text, real, asked }
        });
        let walk = Arc::new(Walk::default());
        let _end = EndOfWalk(&walk);
        let mut next = VecDeque::new();
        if let Some(EntryFile {
            real: Some(real),
            asked,
            ..
        }) = &entry
        {
            let imports = imports(real, asked.as_ref());
            walk.note(real.clone(), Import::Gone, imports, &mut next);
        }
        let ahead = Ahead {
            folder,
            entry,
            walk: Arc::clone(&walk),
        };
        let (Ok(()), Some(source)) = (self.runtime.send(ahead), source) else {
            return;
        };
        while let Some(path) = next.pop_front() {
            // The run ended.
            if Arc::strong_count(&walk) == 1 {
                return;
            }
            // The loader compiles a file with no unit, and finds the error of a bad one.
            let listed = lock(&source).name(&path).is_some();
            let text = listed.then(|| read_text(&path)).flatten();
            let opened = text.and_then(|text| {
                let asked = Box::new(lock(&source).open(&path, &text)?);
                Some((imports(&path, Some(&asked)), Import::Open { text, asked }))
            });
            let (imports, file) = opened.unwrap_or((Vec::new(), Import::Gone));
            walk.note(path, file, imports, &mut next);
        }
    }
}

impl Walk {
    /// The other thread has `file` for `path`. Each of the `imports` of the file that nobody came to is
    /// one of the `next` ones: from now on the isolate thread waits for it.
    fn note(
        &self,
        path: PathBuf,
        file: Import,
        imports: Vec<PathBuf>,
        next: &mut VecDeque<PathBuf>,
    ) {
        let mut files = lock(&self.files);
        files.by_path.insert(path, file);
        for path in imports {
            if let Place::Vacant(place) = files.by_path.entry(path) {
                next.push_back(place.key().clone());
                place.insert(Import::Coming);
            }
        }
        // A wake is a call of the system, so not one for each file.
        if files.waits {
            self.came.notify_all();
        }
    }

    /// The answer for the file `path` with the text `text`, if the other thread has it or comes to it.
    /// `None`: the isolate thread opens the unit itself. It does not wait for a file that the other thread
    /// does not know (a package name, a link) or passed over: that file can be the one that ends the run.
    fn opened(&self, path: &Path, text: &str) -> Option<Asked> {
        let coming = |f: &mut Files| {
            f.waits = matches!(f.by_path.get(path), Some(Import::Coming));
            f.waits
        };
        let files = self.came.wait_while(lock(&self.files), coming);
        let mut files = files.unwrap_or_else(PoisonError::into_inner);
        let file = if files.ended {
            files.by_path.remove(path)
        } else {
            files.by_path.insert(path.to_path_buf(), Import::Gone)
        };
        match file {
            Some(Import::Open { text: read, asked }) if read == text => Some(*asked),
            _ => None,
        }
    }
}

/// Ends the walk, also after a panic: nobody waits any more.
struct EndOfWalk<'a>(&'a Walk);

impl Drop for EndOfWalk<'_> {
    fn drop(&mut self) {
        let mut files = lock(&self.0.files);
        files.ended = true;
        files
            .by_path
            .retain(|_, f| matches!(f, Import::Open { .. }));
        drop(files);
        self.0.came.notify_all();
    }
}

/// The value of `mutex`, also after a panic on the other thread (then the process ends).
fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The text of the regular file `path`. A link gives none: the loader asks for the real path.
fn read_text(path: &Path) -> Option<String> {
    let regular = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
    regular.then(|| std::fs::read_to_string(path).ok())?
}

/// The files that the module file `path` with the unit of `asked` imports by a plain relative name,
/// by the text of the name. The loader finds the real files; a path that is another one is not asked
/// for.
fn imports(path: &Path, asked: Option<&Asked>) -> Vec<PathBuf> {
    let unit = asked.and_then(|a| a.unit.as_ref()).map(VerifiedUnit::unit);
    let records = unit.and_then(|u| u.module_records.as_ref());
    let (Some(unit), Some(records), Some(dir)) = (unit, records, path.parent()) else {
        return Vec::new();
    };
    let modules = records.requested_modules.iter();
    let modules = modules.filter(|m| m.attributes.is_empty());
    modules
        .filter_map(|m| match unit.string(m.specifier) {
            UnitString::Latin1(name) => {
                crate::module::by_text(dir, std::str::from_utf8(name).ok()?)
            }
            UnitString::Utf16(_) => None,
        })
        .collect()
}

/// Is `path` a TypeScript file? A unit source needs it: the source of a TypeScript unit is not the text
/// of its file.
pub fn is_typescript(path: &Path) -> bool {
    path.to_str().is_some_and(crate::module::is_typescript)
}

/// The canonical path of `path` in the form of the module names: no link in it and, on Windows, no
/// `\\?\` prefix. The keys of a unit source have this form.
pub fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(crate::module::plain)
}

/// Asks the unit source of the runtime for the unit of the ES module file `path` with the text
/// `text`. The answer is not reported before [`Asked::take`] or [`Asked::refuse`].
pub(crate) fn ask(path: &Path, text: &str) -> Option<Asked> {
    let rt = state::current()?;
    let walk = rt.units.walk.borrow().clone();
    if let Some(asked) = walk.and_then(|w| w.opened(path, text)) {
        return Some(asked);
    }
    let source = rt.units.source.borrow();
    lock(source.as_ref()?).open(path, text)
}

/// Reports the file `path` if the index names it: it runs as CommonJS or as a classic script.
pub(crate) fn refuse(path: &Path) {
    let Some(rt) = state::current() else {
        return;
    };
    let name = match &*rt.units.source.borrow() {
        Some(source) => lock(source).name(path).map(str::to_string),
        None => None,
    };
    if let Some(name) = name {
        not_a_module(name).take();
    }
}

// ---- the code cache ------------------------------------------------------------------------------

/// Open folders and the user of the process, for the code cache of the binary: `ep9_os` has this crate as its
/// only user.
#[cfg(unix)]
pub use ep9_os::{folder, ids::effective_uid};

/// How the front end compiles the text of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Script {
        strict: bool,
    },
    Module,
    /// The text is the wrapper text (`module/cjs.rs`), compiled with its completion value.
    CommonJs,
}

/// The whole input of the compile of a file: two equal values give equal units.
#[derive(Clone, Copy, Debug)]
pub struct FileCode<'a> {
    pub form: Form,
    /// The flags of a TypeScript text.
    pub types: Option<TsFlags>,
    /// The text that the front end gets.
    pub text: &'a str,
}

/// The answer of [`CodeCache::look`].
#[derive(Debug)]
pub enum Look {
    Hit(Box<VerifiedUnit>),
    /// Compile it. With the SHA-256 of the text, [`CodeCache::keep`] wants the unit; with none, the text
    /// is too short for an entry.
    Miss(Option<[u8; 32]>),
}

/// The code cache of the binary, for all threads of the process. Its errors change no result: a run
/// with a folder that cannot be read or written is a run with no cache.
pub trait CodeCache: Sync {
    /// Whether it is on. Each compile of a file asks.
    fn is_on(&self) -> bool;

    fn look(&self, code: &FileCode<'_>) -> Look;

    /// Whether [`CodeCache::keep`] can store something: not after a store that failed.
    fn stores(&self) -> bool;

    /// Counts a file that is compiled. `short`: its text is too short for an entry.
    fn missed(&self, short: bool);

    /// Stores `unit`, the compile of `code`, whose text has the SHA-256 `text`, now or later.
    fn keep(&self, code: &FileCode<'_>, text: &[u8; 32], unit: &VerifiedUnit);

    /// Waits until each unit of [`CodeCache::keep`] is in the folder. (Also asked for with the cache off.)
    fn flush(&self);

    /// [`CodeCache::flush`] at the end of a run. It waits a short time too for what else the cache has to do.
    fn finish(&self);

    /// `module.enableCompileCache()`: switches the cache on, with its folder in `dir`.
    fn enable(&self, dir: &Path) -> Enabled;

    /// The folder of the entries, if the cache is on.
    fn folder(&self) -> Option<PathBuf>;

    /// Its lines of the `--load-stats` block; none if nobody asked for a cache.
    fn stats(&self) -> Vec<String>;
}

/// The results of [`CodeCache::enable`], as `module.constants.compileCacheStatus`.
#[derive(Debug)]
pub enum Enabled {
    Failed(EnableError),
    Now,
    Already,
    Disabled(&'static str),
}

/// Why the folder cannot be used.
#[derive(Debug)]
pub enum EnableError {
    Io(std::io::Error),
    /// Not a folder that only this user can write.
    Unsafe(String),
}

static CODE_CACHE: OnceLock<&'static dyn CodeCache> = OnceLock::new();

/// Gives the process its code cache, before the first runtime; a second call changes nothing.
pub fn set_code_cache(cache: &'static dyn CodeCache) {
    let _ = CODE_CACHE.set(cache);
}

/// The code cache of the binary, on or off. `None`: the binary has none (`ep9rt`).
pub(crate) fn code_cache() -> Option<&'static dyn CodeCache> {
    CODE_CACHE.get().copied()
}

/// Whether the code cache is on: [`file_code`] then wants the absolute path of the file as its name.
#[inline]
pub fn code_cache_is_on() -> bool {
    code_cache().is_some_and(CodeCache::is_on)
}

/// The unit of the file `name`: from the code cache, or from `compile`, which is counted.
#[cold]
pub fn file_code(
    name: &str,
    code: FileCode<'_>,
    compile: impl FnOnce() -> Result<VerifiedUnit, CodegenError>,
) -> Result<VerifiedUnit, CodegenError> {
    match code_cache().filter(|c| c.is_on()) {
        Some(cache) => match cache.look(&code) {
            Look::Hit(unit) => Ok(*unit),
            Look::Miss(text) => compile_and_keep(cache, name, &code, text, compile),
        },
        None => {
            count(Compile::File);
            compile()
        }
    }
}

/// Why a file is not a CommonJS module.
pub(crate) enum NotCommonJs {
    Error(CodegenError),
    /// The code cache has its text as an ES module with an import or an export.
    Module(Box<VerifiedUnit>),
}

impl From<CodegenError> for NotCommonJs {
    fn from(e: CodegenError) -> NotCommonJs {
        NotCommonJs::Error(e)
    }
}

/// [`file_code`] of a file that is the CommonJS module `code`, or else the ES module `module`: a file
/// that was found to be an ES module once needs no compile that fails.
#[cold]
pub(crate) fn detected_code(
    name: &str,
    code: FileCode<'_>,
    module: FileCode<'_>,
    compile: impl FnOnce() -> Result<VerifiedUnit, CodegenError>,
) -> Result<VerifiedUnit, NotCommonJs> {
    let Some(cache) = code_cache().filter(|c| c.is_on()) else {
        return Ok(file_code(name, code, compile)?);
    };
    match cache.look(&code) {
        Look::Hit(unit) => Ok(*unit),
        Look::Miss(text) => match cache.look(&module) {
            Look::Hit(unit) if proves_module(&unit) => Err(NotCommonJs::Module(unit)),
            _ => Ok(compile_and_keep(cache, name, &code, text, compile)?),
        },
    }
}

fn compile_and_keep(
    cache: &'static dyn CodeCache,
    name: &str,
    code: &FileCode<'_>,
    text: Option<[u8; 32]>,
    compile: impl FnOnce() -> Result<VerifiedUnit, CodegenError>,
) -> Result<VerifiedUnit, CodegenError> {
    count(Compile::File);
    cache.missed(text.is_none());
    let stores = |_: &[u8; 32]| cache.stores() && is_regular_file(&crate::module::file_of(name));
    let text = text.filter(stores);
    // An entry has the code of every function (`--lazy-files`).
    let unit = ep9_frontend::compile_whole_if(|| text.is_some(), compile)?;
    if let Some(text) = text {
        cache.keep(code, &text, &unit);
    }
    Ok(unit)
}

/// Is `name`, the name of a module, the path of a regular file? The texts of other names stay out of the
/// code cache: a program can keep them from every file with a purpose.
fn is_regular_file(name: &str) -> bool {
    let path = Path::new(name);
    path.is_absolute() && !is_device(path) && std::fs::metadata(path).is_ok_and(|m| m.is_file())
}

/// Is `path` a name of the system for something that is open (`/dev/stdin`, `/proc/self/fd/0`)? Behind it
/// can be a regular file too, if the shell opened one.
pub(crate) fn is_device(path: &Path) -> bool {
    cfg!(unix) && ["/dev", "/proc"].iter().any(|dir| path.starts_with(dir))
}

/// The end of the program, not of a worker: waits until its units are in the code cache.
pub fn finish_code_cache() {
    if let Some(cache) = code_cache() {
        cache.finish();
    }
}

// ---- the counts ----------------------------------------------------------------------------------

/// What a run of the front end reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compile {
    /// The text of a file: a compile, and each syntax check of node's detection.
    File,
    /// A string of the program: eval, the Function family, a run-time script, `node:vm`, `-e`.
    Text,
    /// A text inside the binary: the boot script, the entry wrapper, the facades, and the lazy
    /// TypeScript async-generator helpers of the runtime.
    Host,
}

/// The front-end runs of this thread since [`reset`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub files: u64,
    pub strings: u64,
    pub host: u64,
}

struct Log {
    counts: Counts,
    /// Each unit asked for: the name and the outcome, each pair once (a second realm asks again).
    units: Vec<(String, Outcome)>,
    /// [`note_native`].
    native: Native,
}

/// The native code of the units of a run: the functions that got it, the bytes of text that are mapped, the
/// functions whose code T0 or Rust went into (0: none ran); the functions that got optimized code, the loops that
/// went on in it, the failed checks that left it, the functions that lost it for good. All 0 in an ep9 that runs no
/// unit code.
type Native = (u64, u64, u64, [u64; 4]);

thread_local! {
    static LOG: RefCell<Log> = const {
        RefCell::new(Log { counts: Counts { files: 0, strings: 0, host: 0 }, units: Vec::new(), native: (0, 0, 0, [0; 4]) })
    };
}

/// Sets the counts of this thread to 0 (the start of a run).
pub fn reset() {
    LOG.with(|l| {
        let mut l = l.borrow_mut();
        l.counts = Counts::default();
        l.units.clear();
        l.native = (0, 0, 0, [0; 4]);
    });
}

/// The counts of this thread.
pub fn counts() -> Counts {
    LOG.with(|l| l.borrow().counts)
}

/// Counts one run of the front end; call it before the run.
pub fn count(what: Compile) {
    let files = LOG.with(|l| {
        let c = &mut l.borrow_mut().counts;
        match what {
            Compile::File => c.files += 1,
            Compile::Text => c.strings += 1,
            Compile::Host => c.host += 1,
        }
        c.files
    });
    if what == Compile::File
        && let Some(rt) = state::current()
    {
        rt.units.late_line(&rt.out, || compiles_line(files));
    }
}

/// Notes the outcome of the unit `name`; false when this pair is noted already.
pub fn note(name: &str, outcome: Outcome) -> bool {
    LOG.with(|l| {
        let units = &mut l.borrow_mut().units;
        let new = !units.iter().any(|(n, o)| n == name && *o == outcome);
        if new {
            units.push((name.to_string(), outcome));
        }
        new
    })
}

/// Notes the counts of `ep9_vm::Cx::unit_code_counts` for the stats text.
pub fn note_native(counts: &[(&'static str, u64)]) {
    let of = |name| counts.iter().find(|(n, _)| *n == name).map_or(0, |c| c.1);
    let opt = [of("opt"), of("opt-loops"), of("exits"), of("pinned")];
    LOG.with(|l| l.borrow_mut().native = (of("installed"), of("mapped-bytes"), of("entered"), opt));
}

fn compiles_line(n: u64) -> String {
    format!("load-stats: compiles {n}")
}

fn units_line(n: usize) -> String {
    format!("load-stats: units {n}")
}

fn unit_line(name: &str, outcome: Outcome) -> String {
    format!("load-stats: unit {} {name}", outcome.name())
}

/// The `--load-stats` block of this thread, with no newline at its end. The text is stable: one
/// `load-stats: <key> <value>` per line, no times; a reader takes the last value of a key. `host`:
/// with the count of the texts inside the binary (the runtime only: the bare engine has none). The
/// lines of the native code only in a run that has some.
pub fn stats_text(host: bool) -> String {
    LOG.with(|l| {
        let l = l.borrow();
        let mut lines = vec![
            compiles_line(l.counts.files),
            format!("load-stats: string-compiles {}", l.counts.strings),
        ];
        if host {
            lines.push(format!("load-stats: host-compiles {}", l.counts.host));
        }
        lines.push(units_line(l.units.len()));
        lines.extend(l.units.iter().map(|(n, o)| unit_line(n, *o)));
        if let Some(cache) = code_cache() {
            lines.extend(cache.stats());
        }
        let (functions, bytes, entered, [opt, loops, exits, pinned]) = l.native;
        if l.native != (0, 0, 0, [0; 4]) {
            lines.push(format!("load-stats: native-functions {functions}"));
            lines.push(format!("load-stats: native-bytes {bytes}"));
            lines.push(format!("load-stats: native-entered {entered}"));
            lines.push(format!("load-stats: native-opt {opt}"));
            lines.push(format!("load-stats: native-loops {loops}"));
            lines.push(format!("load-stats: native-exits {exits}"));
            lines.push(format!("load-stats: native-pinned {pinned}"));
        }
        lines.join("\n")
    })
}

// ---- the state of a runtime ----------------------------------------------------------------------

/// The unit source and the stats state of one runtime (`state.rs`, `Shared::units`).
#[derive(Default)]
pub(crate) struct Units {
    source: RefCell<Option<Source>>,
    /// What the other thread opens.
    walk: RefCell<Option<Arc<Walk>>>,
    /// The files that have their warning.
    warned: RefCell<Vec<String>>,
    /// `RuntimeOptions::load_stats`.
    stats: bool,
    /// The counts that the last block showed; `None` before the first one.
    shown: Cell<Option<(Counts, usize, Native)>>,
    /// The lines of the code cache in that block.
    shown_cache: RefCell<Vec<String>>,
}

impl Units {
    pub(crate) fn new(stats: bool) -> Units {
        Units {
            stats,
            ..Units::default()
        }
    }

    /// Takes the unit folder `dir`: the one of `ahead`, or opened now with `open`. A folder that does
    /// not open gives one warning; the run then compiles every file.
    pub(crate) fn open(
        &self,
        open: OpenUnits,
        dir: &Path,
        ahead: Option<Ahead>,
        out: &Out,
    ) -> Option<EntryFile> {
        let (folder, entry) = match ahead {
            Some(ahead) => {
                *self.walk.borrow_mut() = Some(ahead.walk);
                (ahead.folder, ahead.entry)
            }
            None => (open(dir).map(|f| Arc::new(Mutex::new(f))), None),
        };
        match folder {
            Ok(source) => *self.source.borrow_mut() = Some(source),
            Err(reason) => out.error_line(&format!(
                "warning: {}: bytecode units not used ({reason}); every file is compiled from its text",
                dir.display()
            )),
        }
        entry
    }

    /// The stats line and the warning of one answer.
    fn report(&self, asked: &Asked, out: &Out) {
        if note(&asked.file, asked.outcome) {
            let units = LOG.with(|l| l.borrow().units.len());
            self.late_line(out, || {
                format!(
                    "{}\n{}",
                    units_line(units),
                    unit_line(&asked.file, asked.outcome)
                )
            });
        }
        if let Some(line) = asked.warning(&asked.file) {
            let mut warned = self.warned.borrow_mut();
            if !warned.contains(&asked.file) {
                warned.push(asked.file.clone());
                out.error_line(&line);
            }
        }
    }

    /// A stats line of something that came after the first block goes out at once: a server ends by
    /// a signal, so it never gets to a last block.
    fn late_line(&self, out: &Out, line: impl FnOnce() -> String) {
        if self.stats && self.shown.get().is_some() {
            out.error_line(&line());
        }
    }

    /// Prints the stats block, if it is on and something changed since the last one.
    pub(crate) fn print_stats(&self, out: &Out) {
        if !self.stats {
            return;
        }
        let now = LOG.with(|l| {
            let l = l.borrow();
            (l.counts, l.units.len(), l.native)
        });
        let cache = code_cache().map(CodeCache::stats).unwrap_or_default();
        let cache_changed = *self.shown_cache.borrow() != cache;
        self.shown_cache.replace(cache);
        if self.shown.replace(Some(now)) != Some(now) || cache_changed {
            out.error_line(&stats_text(true));
        }
    }
}

// ---- the TS files of the runtime as units --------------------------------------------------------

/// Compilation goal of a [`HostUnit`]. All remaining runtime library files are TypeScript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKind {
    /// Strict TypeScript script with a completion value (`*.ts`).
    TsScript,
    /// TypeScript ES module (`*.mts`).
    TsModule,
}

impl HostKind {
    pub(crate) const fn code_kind(self) -> ep9_bytecode::CodeKind {
        match self {
            Self::TsScript => ep9_bytecode::CodeKind::Script,
            Self::TsModule => ep9_bytecode::CodeKind::Module,
        }
    }
}

/// One TS file of the runtime that the build of the binary compiled (`node::run_lib_ts` and
/// `runtime.rs` run it).
#[derive(Debug)]
pub struct HostUnit {
    /// The length of its text in bytes.
    pub source_len: usize,
    /// The compilation goal the unit was compiled with (`*.ts` or `*.mts`).
    pub kind: HostKind,
    /// Binding digest ([`host_ts_digest`]) over the raw `.ts`/`.mts` source text and `bytes` when
    /// `bytes` holds the unit's stripped JS source section (because erasing types changed the text,
    /// so the unit's `source_hash` is of the stripped text rather than the raw text). `None` when
    /// `bytes` has no source section and `source_hash` is of the raw text (a `.ts`/`.mts` file
    /// with no erased types, such as `entry.mts`).
    pub raw_hash: Option<[u8; 32]>,
    /// The unit as `CompiledUnit::to_bytes` writes it: with no source inside when `raw_hash` is
    /// `None`, and with the stripped source inside when `raw_hash` is `Some`.
    pub bytes: &'static [u8],
}

/// SHA-256 binding a raw TypeScript source text to its serialized `CompiledUnit` bytes so a
/// directory entry cannot be paired with another unit of the same source length.
pub fn host_ts_digest(raw: &[u8], unit_bytes: &[u8]) -> [u8; 32] {
    let mut h = ep9_bytecode::sha256::Sha256::new();
    h.update(b"ep9-host-ts-v1\0");
    h.update(&(raw.len() as u64).to_le_bytes());
    h.update(raw);
    h.update(unit_bytes);
    h.finish()
}

/// A verified host unit cached after first open. For a stripped TypeScript unit (`raw_hash` is
/// `Some`), `raw_source` keeps the verified raw text so warm lookups compare bytes directly
/// without re-hashing `HostUnit::bytes`.
struct OpenedHostUnit {
    unit: VerifiedUnit,
    raw_source: Option<Box<str>>,
}

/// The compiled TS files of the runtime. All runtimes of the process share them: a unit
/// never changes, so its bytes are decoded, hashed and verified once, at its first use.
///
/// ```text
///  the thread that started the first isolate thread ([`AheadWork`]) ─┐ each unit: the thread that comes
///  the isolate thread, then each worker                             ─┘ first opens it, and another one
///                                                                      waits only while it is half done
/// ```
struct HostUnits(Vec<(HostUnit, Mutex<Option<OpenedHostUnit>>)>);

static HOST_UNITS: OnceLock<HostUnits> = OnceLock::new();

/// Gives the process the compiled TS files of the runtime, before the first runtime; a
/// second call changes nothing. A binary that never calls it (`ep9rt`) compiles the texts.
pub fn set_host_units(units: Vec<HostUnit>) {
    let _ = HOST_UNITS.set(HostUnits::new(units));
}

/// The unit of the embedded text `source` compiled with `kind`, equal to the one that a compile
/// gives; `None`: compile it. The unit passed every check of a unit from outside: its content hash
/// and structure, its TypeScript flag and code kind, the source hash against `source` (or its
/// binding raw-source digest for a stripped TypeScript file), and the verifier.
pub(crate) fn host_unit(source: &str, kind: HostKind) -> Option<VerifiedUnit> {
    HOST_UNITS.get()?.open(source, kind)
}

impl HostUnits {
    fn new(units: Vec<HostUnit>) -> HostUnits {
        HostUnits(units.into_iter().map(|u| (u, Mutex::default())).collect())
    }

    /// [`host_unit`] in this table.
    fn open(&self, source: &str, kind: HostKind) -> Option<VerifiedUnit> {
        // More than one file can have this length.
        let matches = |(u, _): &&(HostUnit, _)| u.source_len == source.len() && u.kind == kind;
        self.0.iter().filter(matches).find_map(|(u, opened)| {
            let mut opened = lock(opened);
            match &*opened {
                Some(entry) => {
                    let same = if u.raw_hash.is_some() {
                        entry.raw_source.as_deref() == Some(source)
                    } else {
                        entry.unit.source.as_deref() == Some(source)
                    };
                    same.then(|| entry.unit.clone())
                }
                None => {
                    if let Some(want) = u.raw_hash
                        && host_ts_digest(source.as_bytes(), u.bytes) != want
                    {
                        return None;
                    }
                    let mut unit = ep9_bytecode::decode_unit(u.bytes).ok()?;
                    if unit.header.typescript.is_none() || unit.header.code_kind != kind.code_kind()
                    {
                        return None;
                    }
                    match u.raw_hash {
                        Some(_) => {
                            if unit.source.as_deref().map(str::len) != Some(u.source_len) {
                                return None;
                            }
                        }
                        None => {
                            if unit.source.is_some() {
                                return None;
                            }
                            unit.source = Some(source.into());
                        }
                    }
                    let verified = ep9_bytecode::verify(unit).ok()?;
                    let raw_source = u.raw_hash.is_some().then(|| source.into());
                    *opened = Some(OpenedHostUnit {
                        unit: verified.clone(),
                        raw_source,
                    });
                    Some(verified)
                }
            }
        })
    }

    /// Opens the units that the first runtime needs, in the order in which it asks for them. `file`: the
    /// entry is a file, so the boot script and the entry wrapper may run; `serve_main`: which wrapper.
    fn open_for_start(&self, file: bool, serve_main: bool) {
        if file {
            self.open(crate::runtime::BOOT_SOURCE, HostKind::TsScript);
            self.open(crate::module::wrap_source(serve_main), HostKind::TsModule);
        }
    }
}

/// The unit of the embedded text `source`: [`host_unit`], or else `compile`, which is counted.
pub(crate) fn host_code<E>(
    source: &str,
    kind: HostKind,
    compile: impl FnOnce(&str) -> Result<VerifiedUnit, E>,
) -> Result<VerifiedUnit, E> {
    if let Some(unit) = host_unit(source, kind) {
        return Ok(unit);
    }
    count(Compile::Host);
    compile(source)
}

#[cfg(test)]
mod tests;

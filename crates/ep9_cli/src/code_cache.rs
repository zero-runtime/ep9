//! The code cache of the `ep9` binary: `--code-cache`, `EP9_CODE_CACHE`, `NODE_COMPILE_CACHE` and
//! `module.enableCompileCache()`. The store is `ep9_unit::cache` (the key, the entry, its checks, the
//! size of the folder); the texts come from `ep9_rt::load` ([`CodeCache`]). OFF by default.
//!
//! ```text
//!  who switches it (the first line that says something)
//!    --no-code-cache                off, and the program cannot switch it on
//!    --code-cache[=<folder>]        on
//!    EP9_CODE_CACHE                 a word for no or for yes, or a folder (as the 2 flags)
//!    NODE_DISABLE_COMPILE_CACHE     off, as in node          (`ep9 run` only, as the next 2)
//!    NODE_COMPILE_CACHE=<folder>    on, as in node
//!    module.enableCompileCache()    on, by the program
//!
//!  a run                                          the thread "ep9-code-cache"
//!    a file ─► look ─► hit: the unit
//!                 └► miss: compile ─► keep: the bytes of the entry ─► writes it (temp file, rename)
//!    the end, flushCompileCache() ─► writes what still waits, waits for the entries of the thread
//!    the end ─► waits 50 ms more for the log and the sweep of the folder, then gives its lock back
//! ```
//!
//! The thread is there so that the program does not wait for the disk, and so that a server, which a
//! signal ends, leaves its entries too. It starts with the first unit that is kept: a run whose files
//! are all in the cache has none, and writes nothing.
//!
//! No error of the cache is an error of the run: it goes on as a run with no cache, with the same output
//! and exit status. `--load-stats` says what happened.
//!
//! Who can write into the folder can run code as the user of ep9. `ep9_unit::cache` ("Trust") has the
//! checks, and `crates/ep9_rt/README.md` ("The code cache") the threat model.

use std::collections::{BTreeSet, VecDeque};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ep9_bytecode::{ABI_VERSION, TsFlags, VerifiedUnit, unit_flags};
use ep9_rt::load::{self, CodeCache, EnableError, Enabled, FileCode, Form, Look};
use ep9_unit::cache::{self, BadFolder, Config, Entry, Key, Kind, Lookup, Off, Request, Tree};

#[cfg(unix)]
mod files;
#[cfg(not(unix))]
mod files {
    /// On Windows by path.
    pub use ep9_unit::cache::Paths as Handle;

    /// (There a user has no number.)
    pub fn user() -> Option<u32> {
        None
    }
}

type Cache = cache::Cache<files::Handle>;

/// The usage lines (after those of the other flags, for both forms of `ep9`).
pub const USAGE: &str = "
Code cache (default: off): the bytecode of the files that a run compiles, for the next run:
  --code-cache[=<dir>] use the folder <dir> (default: the cache folder of the user). Who can write
                       into it can run code as you: ep9 takes no folder that others can write
  --no-code-cache      no code cache, whatever the environment and the program say
  EP9_CODE_CACHE       the same as an env var: on, off or a folder (yes, true, 1 and no, false, 0,
                       none are such words, not folders). `ep9 run` also knows node's
                       NODE_COMPILE_CACHE, NODE_DISABLE_COMPILE_CACHE, module.enableCompileCache()
";

/// The most bytes that wait for the thread. What comes above it is not stored in this run.
const MOST_WAITING: usize = 256 << 20;

/// The thread takes a pause of this length before it writes, so that it wakes once for many files.
const PAUSE: Duration = Duration::from_millis(5);

/// At most so often the thread writes the log of the folder (`Cache::settle`), and so long after the last entry
/// it does it at the latest: a signal can end the run.
const QUIET: Duration = Duration::from_secs(1);

/// What the command line says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Flag {
    /// Nothing: the environment, then the program.
    #[default]
    NotGiven,
    Off,
    /// On, in the folder of the user.
    On,
    Folder(PathBuf),
}

impl Flag {
    /// Takes `arg` if it is a flag of the code cache; the last one wins.
    pub fn take(&mut self, arg: &str) -> Option<Result<(), String>> {
        *self = match arg {
            "--no-code-cache" => Flag::Off,
            "--code-cache" => Flag::On,
            _ => match arg.strip_prefix("--code-cache=")? {
                "" => return Some(Err("--code-cache= needs a folder name".into())),
                dir => Flag::Folder(dir.into()),
            },
        };
        Some(Ok(()))
    }

    /// The value of `EP9_CODE_CACHE`.
    fn of_env(value: &OsStr) -> Flag {
        // (`EP9_CODE_CACHE=false` is no folder of this name.)
        let word = value.to_str().map(|v| v.trim().to_ascii_lowercase());
        match word.as_deref() {
            Some("") => Flag::NotGiven,
            Some("off" | "0" | "no" | "false" | "none") => Flag::Off,
            Some("on" | "1" | "yes" | "true") => Flag::On,
            _ => Flag::Folder(value.into()),
        }
    }
}

/// The code cache of the process.
struct State {
    /// [`NOT_ASKED`], [`OFF`] or [`ON`].
    on: AtomicU8,
    /// Set before `on`.
    cache: OnceLock<Cache>,
    /// Held while the cache is switched on.
    switch: Mutex<Switch>,
    /// The files that were compiled because they had no entry.
    misses: AtomicU64,
    /// Those with a text under the floor: nobody looked for them.
    short: AtomicU64,
    queue: Mutex<Queue>,
    /// For the thread: an entry waits, or somebody waits for the end.
    work: Condvar,
    /// For those who wait: the thread wrote its entry.
    written: Condvar,
}

/// Nobody looked at the flag and the environment yet. In the bare engine the first compile of a file does,
/// so `ep9 -e` does not pay for it.
const NOT_ASKED: u8 = 0;
const OFF: u8 = 1;
const ON: u8 = 2;

struct Switch {
    /// What [`set_up`] got, until somebody looks at it.
    given: Option<(Flag, bool)>,
    /// Why the program may not switch it on.
    denied: Option<&'static str>,
    /// Somebody asked for it, but it is off: why.
    off: Option<String>,
}

struct Queue {
    /// The keys of this run: a second realm or thread compiles a file again.
    seen: BTreeSet<[u8; 32]>,
    waiting: VecDeque<Entry>,
    /// The bytes in `waiting`.
    bytes: usize,
    /// The entries that somebody writes now.
    writes: usize,
    /// The thread writes the log and sweeps.
    settles: bool,
    /// How many wait for the end of the writes.
    hurry: usize,
    /// The run is at its end: the log is next.
    ends: bool,
    /// The thread is there.
    thread: bool,
    /// It waits for work, with no end.
    sleeps: bool,
}

static STATE: State = State {
    on: AtomicU8::new(NOT_ASKED),
    cache: OnceLock::new(),
    switch: Mutex::new(Switch {
        given: None,
        denied: None,
        off: None,
    }),
    misses: AtomicU64::new(0),
    short: AtomicU64::new(0),
    queue: Mutex::new(Queue {
        seen: BTreeSet::new(),
        waiting: VecDeque::new(),
        bytes: 0,
        writes: 0,
        settles: false,
        hurry: 0,
        ends: false,
        thread: false,
        sleeps: false,
    }),
    work: Condvar::new(),
    written: Condvar::new(),
};

/// The code cache of a run, before its first compile. `node`: the env vars and the function of node
/// count too (`ep9 run`).
pub fn set_up(flag: Flag, node: bool) {
    lock(&STATE.switch).given = Some((flag, node));
    load::set_code_cache(&STATE);
    if node {
        // Now: a program can go to another folder (`process.chdir`), and the name can be a relative one.
        STATE.first_look();
    }
}

impl Switch {
    /// The folder of the cache, if the flag or the environment switches it on.
    fn folder_of(&mut self, flag: Flag, node: bool) -> Option<PathBuf> {
        let var = |name: &str| std::env::var_os(name);
        let flag = match flag {
            Flag::NotGiven => var("EP9_CODE_CACHE").map_or(Flag::NotGiven, |v| Flag::of_env(&v)),
            flag => flag,
        };
        match flag {
            Flag::Folder(dir) => Some(dir),
            Flag::On => {
                let dir = cache::user_cache_root();
                if dir.is_none() {
                    self.off = Some("this user has no cache folder".into());
                }
                dir
            }
            Flag::Off => {
                self.denied = Some("Disabled by --no-code-cache or EP9_CODE_CACHE");
                None
            }
            Flag::NotGiven if !node => None,
            // (The program reads NODE_DISABLE_COMPILE_CACHE itself: it can change its environment.)
            Flag::NotGiven => var("NODE_COMPILE_CACHE")
                .filter(|dir| !dir.is_empty() && var("NODE_DISABLE_COMPILE_CACHE").is_none())
                .map(PathBuf::from),
        }
    }
}

/// Why a cache is not used.
enum NotOn {
    /// This binary may have none (`ep9_unit::cache`, KR-7).
    Build(Off),
    Folder(BadFolder),
}

impl State {
    /// Looks at what the command line and the environment say; whether the cache is on.
    #[cold]
    fn first_look(&self) -> bool {
        let mut switch = lock(&self.switch);
        if let Some((flag, node)) = switch.given.take() {
            if let Some(dir) = switch.folder_of(flag, node) {
                self.switch_on(&mut switch, &dir);
            }
            // (Not over an ON.)
            let _ = self
                .on
                .compare_exchange(NOT_ASKED, OFF, Ordering::Release, Ordering::Relaxed);
        }
        self.on.load(Ordering::Acquire) == ON
    }

    /// Switches the cache on, for a flag or an env var.
    fn switch_on(&self, switch: &mut Switch, dir: &Path) {
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        // Only the first store makes the folder.
        match open(dir, false) {
            Ok(cache) => self.start(cache),
            Err(why) => {
                switch.off = Some(match why {
                    NotOn::Build(off) => off.to_string(),
                    NotOn::Folder(why) => why.to_string(),
                });
            }
        }
    }

    fn start(&self, cache: Cache) {
        let _ = self.cache.set(cache);
        self.on.store(ON, Ordering::Release);
    }

    /// The cache and the key of `code`, or `None` for a text that is not stored.
    fn key(&self, code: &FileCode<'_>) -> Option<(&Cache, Key)> {
        let cache = self.cache.get()?;
        if code.text.len() < cache.min_len() {
            return None;
        }
        let (kind, flags) = kind_and_flags(code);
        let request = Request::new(kind, flags, code.text).ok()?;
        Some((cache, cache.key(&request)))
    }

    /// Writes entries until none waits.
    fn write_out<'a>(
        &'a self,
        cache: &Cache,
        mut queue: MutexGuard<'a, Queue>,
    ) -> MutexGuard<'a, Queue> {
        let mut begun = false;
        while let Some(entry) = queue.waiting.pop_front() {
            queue.bytes -= entry.bytes().len();
            queue.writes += 1;
            drop(queue);
            if !begun && !cache.is_off() {
                // (If there is no folder, the write says so.)
                cache.begin();
                begun = true;
            }
            cache.write(&entry);
            drop(entry);
            queue = lock(&self.queue);
            queue.writes -= 1;
        }
        if queue.writes == 0 && queue.hurry > 0 {
            self.written.notify_all();
        }
        queue
    }

    /// The thread.
    fn write_behind(&self) {
        let Some(cache) = self.cache.get() else {
            return;
        };
        let mut settled: Option<Instant> = None;
        let mut queue = lock(&self.queue);
        loop {
            queue = self.write_out(cache, queue);
            // The first time at once: a run that a signal ends soon has its bytes in the log then.
            let quiet = settled.is_none_or(|at| at.elapsed() >= QUIET);
            if (quiet || queue.ends) && !cache.is_settled() {
                queue.settles = true;
                drop(queue);
                cache.settle();
                settled = Some(Instant::now());
                queue = lock(&self.queue);
                queue.settles = false;
                if queue.hurry > 0 {
                    self.written.notify_all();
                }
                if !queue.waiting.is_empty() {
                    continue;
                }
            }
            queue.sleeps = true;
            let idle = |q: &mut Queue| q.waiting.is_empty() && !(q.ends && !cache.is_settled());
            queue = if cache.is_settled() {
                let wait = self.work.wait_while(queue, idle);
                wait.unwrap_or_else(PoisonError::into_inner)
            } else {
                // (The log does not have the last entries yet.)
                let wait = self.work.wait_timeout_while(queue, QUIET, idle);
                wait.unwrap_or_else(PoisonError::into_inner).0
            };
            queue.sleeps = false;
            if !queue.waiting.is_empty() {
                let wait = self.work.wait_timeout_while(queue, PAUSE, |q| q.hurry == 0);
                queue = wait.unwrap_or_else(PoisonError::into_inner).0;
            }
        }
    }

    /// Writes what waits, and waits for the entries that the thread writes now.
    fn wait_for_entries<'a>(&'a self, cache: &Cache) -> MutexGuard<'a, Queue> {
        let mut queue = lock(&self.queue);
        queue.hurry += 1;
        self.work.notify_one();
        queue = self.write_out(cache, queue);
        let wait = self
            .written
            .wait_while(queue, |q| q.writes > 0 || !q.waiting.is_empty());
        queue = wait.unwrap_or_else(PoisonError::into_inner);
        queue.hurry -= 1;
        queue
    }
}

impl CodeCache for State {
    fn is_on(&self) -> bool {
        match self.on.load(Ordering::Acquire) {
            NOT_ASKED => self.first_look(),
            on => on == ON,
        }
    }

    fn look(&self, code: &FileCode<'_>) -> Look {
        let Some((cache, key)) = self.key(code) else {
            return Look::Miss(None);
        };
        match cache.lookup(&key, code.text) {
            Lookup::Hit(unit) => Look::Hit(unit),
            Lookup::Miss | Lookup::Drop(_) => Look::Miss(Some(*key.text_digest())),
        }
    }

    fn stores(&self) -> bool {
        self.cache.get().is_some_and(|c| !c.is_off())
    }

    fn missed(&self, short: bool) {
        let count = if short { &self.short } else { &self.misses };
        count.fetch_add(1, Ordering::Relaxed);
    }

    fn keep(&self, code: &FileCode<'_>, text: &[u8; 32], unit: &VerifiedUnit) {
        let Some(cache) = self.cache.get().filter(|c| !c.is_off()) else {
            return;
        };
        let (kind, flags) = kind_and_flags(code);
        let len = code.text.len() as u64;
        let key = Key::from_digest(cache.build_id(), ABI_VERSION, kind, flags, len, *text);
        if !lock(&self.queue).seen.insert(*key.id()) {
            return;
        }
        let Ok(entry) = cache.prepare(&key, unit) else {
            return;
        };
        let mut queue = lock(&self.queue);
        if queue.bytes + entry.bytes().len() > MOST_WAITING {
            return;
        }
        queue.bytes += entry.bytes().len();
        queue.waiting.push_back(entry);
        if !queue.thread {
            let thread = std::thread::Builder::new().name("ep9-code-cache".into());
            queue.thread = thread.spawn(|| STATE.write_behind()).is_ok();
        } else if queue.sleeps {
            // (Once for each sleep.)
            queue.sleeps = false;
            drop(queue);
            self.work.notify_one();
        }
    }

    fn flush(&self) {
        // (The thread writes the log, soon.)
        if let Some(cache) = self.cache.get() {
            drop(self.wait_for_entries(cache));
        }
    }

    fn finish(&self) {
        let Some(cache) = self.cache.get() else {
            return;
        };
        let mut queue = self.wait_for_entries(cache);
        if cache.is_settled() && !queue.settles {
            return;
        }
        // A sweep of a large folder takes longer than a program may wait: it does a part of its work now, and the
        // next run that stores goes on. If the disk is too slow for that too, the end of the process cuts it off.
        cache.hurry(cache::END_WAIT);
        if !queue.thread {
            drop(queue);
            cache.settle();
            return;
        }
        queue.ends = true;
        queue.hurry += 1;
        self.work.notify_one();
        let busy = |q: &mut Queue| q.settles || !cache.is_settled();
        let wait = self
            .written
            .wait_timeout_while(queue, cache::END_WAIT, busy);
        let (mut queue, time) = wait.unwrap_or_else(PoisonError::into_inner);
        queue.hurry -= 1;
        drop(queue);
        if time.timed_out() {
            cache.leave();
        }
    }

    fn enable(&self, dir: &Path) -> Enabled {
        if self.is_on() {
            return Enabled::Already;
        }
        let mut switch = lock(&self.switch);
        if self.is_on() {
            return Enabled::Already;
        }
        if let Some(why) = switch.denied {
            return Enabled::Disabled(why);
        }
        match open(dir.to_path_buf(), true) {
            Ok(cache) => {
                switch.off = None;
                self.start(cache);
                Enabled::Now
            }
            Err(NotOn::Build(off)) => {
                switch.off = Some(off.to_string());
                Enabled::Disabled(match off {
                    Off::Override => "This ep9 was built with a build id of its own",
                    Off::Dirty | Off::Unknown | Off::CommitDiffers => {
                        "This ep9 was not built from a clean checkout"
                    }
                })
            }
            Err(NotOn::Folder(why)) => Enabled::Failed(match why {
                BadFolder::NoFolder(_, e) => EnableError::Io(e),
                BadFolder::Unsafe(why) => EnableError::Unsafe(why),
            }),
        }
    }

    fn folder(&self) -> Option<PathBuf> {
        let on = self.is_on();
        let cache = self.cache.get().filter(|_| on)?;
        Some(cache.dir().to_path_buf())
    }

    fn stats(&self) -> Vec<String> {
        let line = |key: &str, n: u64| format!("load-stats: cache-{key} {n}");
        let on = self.is_on();
        if let Some(cache) = self.cache.get().filter(|_| on) {
            let stats = cache.stats();
            let mut lines = vec![
                line("hit", stats.hit),
                line("miss", self.misses.load(Ordering::Relaxed)),
                line("short", self.short.load(Ordering::Relaxed)),
                line("store", stats.store),
                line("drop", stats.drop()),
            ];
            let drops = stats.drops.iter();
            lines.extend(drops.map(|(why, n)| line(&format!("drop-{}", why.name()), *n)));
            if stats.off {
                lines.push("load-stats: cache-store-failed 1".into());
            }
            return lines;
        }
        let off = lock(&self.switch).off.clone();
        off.map(|why| format!("load-stats: cache-off {why}"))
            .into_iter()
            .collect()
    }
}

/// Opens the cache in the folder `root`. `make`: makes the folder now.
fn open(root: PathBuf, make: bool) -> Result<Cache, NotOn> {
    let mut config = Config::new(root, Tree::from_line(env!("EP9_FRESHNESS")));
    config.owner = files::user();
    // For the tests, and for measurements of the floor. It changes no key.
    let floor = std::env::var_os("EP9_CODE_CACHE_MIN");
    if let Some(n) = floor.and_then(|v| v.to_str()?.parse().ok()) {
        config.min_len = n;
    }
    let cache: Cache = cache::open(config).map_err(NotOn::Build)?.through();
    let opened = if make {
        cache.make_folder()
    } else {
        cache.check_folder()
    };
    opened.map(|()| cache).map_err(NotOn::Folder)
}

fn kind_and_flags(code: &FileCode<'_>) -> (Kind, u32) {
    let (kind, strict) = match code.form {
        Form::Script { strict } => (Kind::Script, strict),
        Form::Module => (Kind::Module, true),
        Form::CommonJs => (Kind::CommonJs, false),
    };
    let strict = if strict { unit_flags::STRICT } else { 0 };
    let types = code.types.map_or(0, type_flags);
    (kind, kind.code_kind() as u32 | strict | types)
}

fn type_flags(types: TsFlags) -> u32 {
    let TsFlags {
        use_define_for_class_fields,
        experimental_decorators,
        emit_decorator_metadata,
    } = types;
    let bit = |set: bool, bit: u32| if set { bit } else { 0 };
    unit_flags::TYPESCRIPT
        | bit(
            use_define_for_class_fields,
            unit_flags::TS_USE_DEFINE_FOR_CLASS_FIELDS,
        )
        | bit(
            experimental_decorators,
            unit_flags::TS_EXPERIMENTAL_DECORATORS,
        )
        | bit(
            emit_decorator_metadata,
            unit_flags::TS_EMIT_DECORATOR_METADATA,
        )
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_flag_wins() {
        let mut flag = Flag::default();
        assert!(flag.take("--code").is_none() && flag.take("--code-caches").is_none());
        assert_eq!(flag, Flag::NotGiven);
        for (arg, want) in [
            ("--code-cache", Flag::On),
            ("--code-cache=a b", Flag::Folder("a b".into())),
            ("--no-code-cache", Flag::Off),
        ] {
            assert_eq!(flag.take(arg), Some(Ok(())));
            assert_eq!(flag, want);
        }
        assert!(flag.take("--code-cache=").is_some_and(|r| r.is_err()));
    }

    #[test]
    fn the_values_of_the_env_var() {
        for (value, want) in [
            ("", Flag::NotGiven),
            ("off", Flag::Off),
            ("0", Flag::Off),
            ("False", Flag::Off),
            ("no ", Flag::Off),
            ("NONE", Flag::Off),
            ("on", Flag::On),
            ("1", Flag::On),
            ("TRUE", Flag::On),
            ("yes", Flag::On),
            ("./on", Flag::Folder("./on".into())),
            ("/x/y", Flag::Folder("/x/y".into())),
        ] {
            assert_eq!(Flag::of_env(OsStr::new(value)), want, "{value:?}");
        }
    }

    /// Two inputs of the front end that can give two units have two keys.
    #[test]
    fn each_input_of_a_compile_is_in_the_key() {
        let mut inputs = vec![
            (Form::Script { strict: false }, None),
            (Form::Script { strict: true }, None),
            (Form::Module, None),
            (Form::CommonJs, None),
        ];
        for bits in 0..8 {
            let types = TsFlags {
                use_define_for_class_fields: bits & 1 != 0,
                experimental_decorators: bits & 2 != 0,
                emit_decorator_metadata: bits & 4 != 0,
            };
            inputs.push((Form::Module, Some(types)));
            inputs.push((Form::CommonJs, Some(types)));
        }
        let mut keys = BTreeSet::new();
        for (form, types) in &inputs {
            let (form, types) = (*form, *types);
            let (kind, flags) = kind_and_flags(&FileCode {
                form,
                types,
                text: "x;",
            });
            let request = Request::new(kind, flags, "x;").expect("a request");
            keys.insert(*Key::new(&[0; 16], ABI_VERSION, &request).id());
        }
        assert_eq!(keys.len(), inputs.len());
    }
}

//! Node's command line: a port of its option parser (`src/node_options-inl.h` and the checks of
//! `src/node_options.cc`, 24.22.1, MIT license, in `THIRD-PARTY-LICENSE`), over the table `cli/flags.rs`.
//!
//! ```text
//!  NODE_OPTIONS ─┐                       ┌─► node's option      a value of NodeOptions
//!  the arguments ┴─► one at a time: name ─┼─► node's engine      taken, does nothing
//!                                        ├─► an option of ep9   the front of the binary (cli.rs)
//!                                        └─► none of them       "<program>: bad option: --x", status 9
//! ```
//!
//! Who has this command line: see [`is_node`]. `ep9 run` takes the same options next to its own.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::io::IsTerminal as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use super::flags::{ALIASES, ENGINE, FLAGS, Flag, Kind};
use super::{Front, parse_with};
use crate::node::TestOptions;
use crate::node::worker::exec_argv;
use crate::options::{Entry, EntryKind, RuntimeOptions};

/// node's status for a command line that it does not take (`ExitCode::kInvalidCommandLineArgument`).
const EXIT_BAD_LINE: u8 = 9;
/// The same for `--security-revert` and `--disable-proto` (`ExitCode::kInvalidCommandLineArgument2`).
const EXIT_BAD_VALUE: u8 = 12;
const BAD_PROTO: &str = "invalid mode passed to --disable-proto";

/// The variable that a program of this runtime gives to the processes that it starts. So a shell between the two
/// (`exec('"' + process.execPath + '" -e 1')`, a script of package.json) loses nothing. A program does not see
/// it in its own `process.env`.
pub const CHILD_ENV: &str = "EP9_AS_NODE";

/// Whether this process has node's command line: a program of the runtime started it ([`CHILD_ENV`]; tools start
/// `process.execPath` with the arguments of node), or its program name is `node` (a link with this name).
pub fn is_node(program: Option<&OsStr>) -> bool {
    std::env::var_os(CHILD_ENV).is_some() || named_node(program)
}

/// Whether the first argument is never a command of ep9: a program of the runtime started the process
/// ([`CHILD_ENV`]), `fork()` gave it a channel (`NODE_CHANNEL_FD`), or its program name is `node`.
pub fn is_only_node(program: Option<&OsStr>) -> bool {
    is_node(program) || std::env::var_os("NODE_CHANNEL_FD").is_some()
}

fn named_node(program: Option<&OsStr>) -> bool {
    let name = program.and_then(|p| std::path::Path::new(p).file_name()?.to_str());
    name.is_some_and(|n| n == "node" || (cfg!(windows) && n.eq_ignore_ascii_case("node.exe")))
}

/// The front's reader of an option of ep9: `None` if it is none.
type OwnFlag<'a> =
    dyn FnMut(&str, &mut std::slice::Iter<'_, String>) -> Option<Result<(), String>> + 'a;

/// The value of an option.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Setting {
    On(bool),
    Text(String),
    List(Vec<String>),
}

/// The options of node that a run has, from `NODE_OPTIONS` and the command line, and how the process started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeOptions {
    set: Vec<(&'static str, Setting)>,
    /// `process.execArgv`.
    pub(crate) exec_argv: Vec<String>,
    /// The name of the program as its parent gave it, if the process has node's command line.
    pub(crate) argv0: Option<String>,
    /// The variables of `--env-file`, in order.
    pub(crate) env_file: Vec<(String, String)>,
    /// The arguments that an alias wrote and that are not read yet.
    written: VecDeque<String>,
}

/// What [`NodeOptions::step`] found.
enum Step {
    /// An option of node, with its value.
    Taken,
    /// The end of the options: `--`, or an argument that is none.
    End,
    /// No option of node.
    Other(String),
}

fn flag(name: &str) -> Option<&'static Flag> {
    let i = FLAGS.binary_search_by(|f| f.0.cmp(name)).ok()?;
    FLAGS.get(i)
}

fn alias(name: &str) -> Option<&'static [&'static str]> {
    ALIASES
        .iter()
        .find(|(from, _)| *from == name)
        .map(|(_, to)| *to)
}

/// Whether `arg` is an option of node's engine that is in no table of node.
fn of_engine(arg: &str) -> bool {
    let name = arg.split_once('=').map_or(arg, |(name, _)| name);
    let Some(name) = name.strip_prefix("--") else {
        return false;
    };
    let name = name.replace('_', "-");
    let has = |n: &str| ENGINE.contains(&n) || n == "jitless";
    has(&name)
        || name
            .strip_prefix("no")
            .is_some_and(|n| has(n.strip_prefix('-').unwrap_or(n)))
}

/// Every name that `process.allowedNodeEnvironmentFlags` has.
pub(crate) fn allowed_in_env() -> Vec<String> {
    let mut out = Vec::new();
    for (name, kind, env, _) in FLAGS {
        if *env && !name.starts_with('[') {
            out.push((*name).to_owned());
            if *kind == Kind::Switch {
                out.push(format!("--no-{}", name.trim_start_matches('-')));
            }
        }
    }
    fn accepted(to: &str, from: &str) -> bool {
        if !to.starts_with('-') || to == "--" {
            return true;
        }
        match alias(to) {
            Some(more) if to != from => more.iter().all(|m| *m == to || accepted(m, to)),
            _ => flag(to).is_some_and(|f| f.2),
        }
    }
    for (from, to) in ALIASES {
        if to.iter().all(|t| accepted(t, from)) {
            let name = from.strip_suffix(" <arg>").unwrap_or(from);
            out.push(name.strip_suffix('=').unwrap_or(name).to_owned());
        }
    }
    out
}

impl NodeOptions {
    fn value(&self, name: &str) -> Option<&Setting> {
        self.set.iter().find(|(n, _)| *n == name).map(|(_, v)| v)
    }

    /// Whether the switch `name` is on.
    pub(crate) fn on(&self, name: &str) -> bool {
        match self.value(name) {
            Some(Setting::On(on)) => *on,
            Some(_) => true,
            None => flag(name).is_some_and(|f| f.3),
        }
    }

    /// The text of `name`, if the line has it.
    pub(crate) fn text(&self, name: &str) -> Option<&str> {
        match self.value(name) {
            Some(Setting::Text(text)) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn whole(&self, name: &str) -> Option<i64> {
        // (C's `atoll`: the digits at the start)
        let text = self.text(name)?.trim_start();
        let digits = text.strip_prefix('-').unwrap_or(text);
        let end = digits
            .bytes()
            .position(|b| !b.is_ascii_digit())
            .unwrap_or(digits.len());
        let n: i64 = digits.get(..end)?.parse().unwrap_or(0);
        Some(if text.starts_with('-') { -n } else { n })
    }

    /// Each text of the list `name`.
    pub(crate) fn list(&self, name: &str) -> &[String] {
        match self.value(name) {
            Some(Setting::List(list)) => list,
            _ => &[],
        }
    }

    /// Each option that the run has, as one word (node: `GetOptionsAsFlags`), without those of the code of `-e`: a
    /// process that runs a file gets them.
    pub(crate) fn as_flags(&self) -> Vec<String> {
        let mut all = Vec::new();
        for (name, value) in &self.set {
            let Some(&(_, kind, _, is_on)) = flag(name) else {
                continue;
            };
            if name.starts_with('[')
                || matches!(kind, Kind::Nothing | Kind::Engine)
                || matches!(*name, "--eval" | "--print" | "--interactive")
            {
                continue;
            }
            match value {
                Setting::On(on) if *on == is_on => {}
                Setting::On(true) => all.push((*name).to_owned()),
                Setting::On(false) => all.push(format!("--no-{}", name.trim_start_matches('-'))),
                Setting::Text(text) if text.is_empty() => {}
                Setting::Text(text) => all.push(format!("{name}={text}")),
                Setting::List(list) => all.extend(list.iter().map(|v| format!("{name}={v}"))),
            }
        }
        all
    }

    /// Sets a boolean option from the CLI so it overrides any earlier `NODE_OPTIONS` value.
    pub(super) fn set_switch(&mut self, name: &'static str, on: bool) {
        self.put(name, Setting::On(on));
    }

    fn put(&mut self, name: &'static str, value: Setting) {
        match self.set.iter_mut().find(|(n, _)| *n == name) {
            Some((_, old)) => match (old, value) {
                (Setting::List(old), Setting::List(more)) => old.extend(more),
                (old, value) => *old = value,
            },
            None => self.set.push((name, value)),
        }
    }

    /// Node's `Implies`.
    fn implied(&mut self, name: &str, on: bool) {
        let (to, value) = match (name, on) {
            ("--inspect-brk" | "--inspect-brk-node" | "--inspect-wait", true) => ("--inspect", on),
            ("--experimental-require-module", true) => ("--require-module", on),
            ("--trace-env-js-stack" | "--trace-env-native-stack", true) => ("--trace-env", on),
            ("--watch-path", true) => ("--watch", on),
            ("--experimental-transform-types", true) => {
                self.put("--enable-source-maps", Setting::On(true));
                ("--strip-types", on)
            }
            ("--report-signal", true) => ("--report-on-signal", on),
            ("--build-snapshot-config", true) => ("--build-snapshot", on),
            _ => return,
        };
        self.put(to, Setting::On(value));
    }

    fn pop(&mut self, args: &mut VecDeque<String>, env: bool) -> Option<String> {
        if let Some(arg) = self.written.pop_front() {
            return Some(arg);
        }
        let arg = args.pop_front()?;
        if !env && arg != "--" {
            self.exec_argv.push(arg.clone());
        }
        Some(arg)
    }

    fn peek<'a>(&'a self, args: &'a VecDeque<String>) -> Option<&'a str> {
        self.written.front().or(args.front()).map(String::as_str)
    }

    /// Reads one option from the front of `args` (`OptionsParser::Parse`).
    fn step(&mut self, args: &mut VecDeque<String>, env: bool) -> Result<Step, String> {
        let is_option = |a: &str| a.len() > 1 && a.starts_with('-');
        if !self.peek(args).is_some_and(is_option) {
            return Ok(Step::End);
        }
        let Some(arg) = self.pop(args, env) else {
            return Ok(Step::End);
        };
        let not_allowed = |name: &str| format!("{name} is not allowed in NODE_OPTIONS");
        if arg == "--" {
            return if env {
                Err(not_allowed("--"))
            } else {
                Ok(Step::End)
            };
        }
        let (given, inline) = match arg.split_once('=') {
            Some((name, value)) if arg.starts_with("--") => (name, Some(value)),
            _ => (arg.as_str(), None),
        };
        let original = match inline {
            Some(_) => format!("{given}="),
            None => given.to_owned(),
        };
        let mut name = match given.get(2..) {
            Some(rest) => format!("{}{}", &given[..2], rest.replace('_', "-")),
            None => given.to_owned(),
        };
        let mut off = false;
        if let Some(rest) = name.strip_prefix("--no-") {
            name = format!("--{rest}");
            off = true;
        }
        loop {
            let next_is_text = || {
                self.peek(args)
                    .is_some_and(|a| !a.is_empty() && !a.starts_with('-'))
            };
            let more = alias(&name)
                .or_else(|| inline.and_then(|_| alias(&format!("{name}="))))
                .or_else(|| next_is_text().then(|| alias(&format!("{name} <arg>")))?);
            let Some([first, rest @ ..]) = more else {
                break;
            };
            for a in rest.iter().rev() {
                self.written.push_front((*a).to_owned());
            }
            if *first == name {
                break;
            }
            name = (*first).to_owned();
        }
        let found = flag(&name);
        if env && !found.is_some_and(|f| f.2) {
            return Err(not_allowed(&original));
        }
        let Some(&(name, kind, _, _)) = found else {
            return if of_engine(&arg) {
                Ok(Step::Taken)
            } else {
                Ok(Step::Other(arg))
            };
        };
        if off && !matches!(kind, Kind::Switch | Kind::Engine) {
            return Err(format!(
                "{arg} is an invalid negation because it is not a boolean option"
            ));
        }
        self.implied(name, !off);
        let value = match kind {
            Kind::Nothing => return Ok(Step::Taken),
            Kind::Switch => Setting::On(!off),
            Kind::Engine => match inline {
                Some(text) => Setting::Text(text.to_owned()),
                None => Setting::On(!off),
            },
            Kind::Whole | Kind::Text | Kind::Address | Kind::List => {
                let missing = || format!("{original} requires an argument");
                let text = match inline {
                    Some("") if name != "--run" => return Err(missing()),
                    Some(text) => text.to_owned(),
                    None => {
                        let Some(text) = self.pop(args, env) else {
                            return Err(missing());
                        };
                        if text.starts_with('-') {
                            return Err(missing());
                        }
                        // (`\-42`: a text with a `-` at its start)
                        match text.strip_prefix('\\') {
                            Some(rest) if rest.starts_with('-') => rest.to_owned(),
                            _ => text,
                        }
                    }
                };
                if kind == Kind::List {
                    Setting::List(vec![text])
                } else {
                    Setting::Text(text)
                }
            }
        };
        self.put(name, value);
        Ok(Step::Taken)
    }

    /// Reads the one option at the front of `args` for `ep9 run`: how many arguments it took, `None` if it is none
    /// of node.
    pub(super) fn take(&mut self, args: &[String]) -> Result<Option<usize>, String> {
        let mut rest: VecDeque<String> = args.iter().cloned().collect();
        let had = self.exec_argv.len();
        loop {
            match self.step(&mut rest, false)? {
                Step::Taken if self.written.is_empty() => {
                    return Ok(Some(args.len() - rest.len()));
                }
                Step::Taken => {}
                Step::End | Step::Other(_) => {
                    self.exec_argv.truncate(had);
                    return Ok(None);
                }
            }
        }
    }

    /// The options of a worker with its own `execArgv` or `env` (`Worker::New` of src/node_worker.cc).
    /// `worker/exec_argv.rs` has validated both. Per-process options always stay as in the parent process.
    pub(crate) fn of_worker(&self, args: &[String], env: &[(String, String)]) -> NodeOptions {
        let of_process = |name: &str| {
            exec_argv::is_of_process(name) || flag(name).is_some_and(|f| f.1 == Kind::Engine)
        };
        let mut node = NodeOptions {
            argv0: self.argv0.clone(),
            ..NodeOptions::default()
        };
        for (var, flag_name) in [
            ("NODE_PENDING_DEPRECATION", "--pending-deprecation"),
            ("NODE_PRESERVE_SYMLINKS", "--preserve-symlinks"),
            ("NODE_PRESERVE_SYMLINKS_MAIN", "--preserve-symlinks-main"),
            ("NODE_USE_ENV_PROXY", "--use-env-proxy"),
            ("NODE_USE_SYSTEM_CA", "--use-system-ca"),
        ] {
            if env.iter().any(|(name, value)| name == var && value == "1") {
                node.put(flag_name, Setting::On(true));
            }
        }
        if let Some((_, file)) = env
            .iter()
            .find(|(name, value)| name == "NODE_REDIRECT_WARNINGS" && !value.is_empty())
        {
            node.put("--redirect-warnings", Setting::Text(file.clone()));
        }
        if let Some((_, text)) = env.iter().find(|(name, _)| name == "NODE_OPTIONS") {
            let _ = node.read_env(text);
        }
        let mut rest: VecDeque<String> = args.iter().cloned().collect();
        while let Ok(Step::Taken | Step::Other(_)) = node.step(&mut rest, false) {}
        node.set.retain(|(name, _)| !of_process(name));
        for (name, val) in &self.set {
            if of_process(name) {
                node.set.push((*name, val.clone()));
            }
        }
        node
    }

    /// Reads `NODE_OPTIONS`.
    fn read_env(&mut self, text: &str) -> Result<(), String> {
        let mut args = words(text)?;
        while !args.is_empty() || !self.written.is_empty() {
            match self.step(&mut args, true)? {
                Step::Taken => {}
                // (node: an argument that is no option ends the parse, and is not used)
                Step::End => break,
                Step::Other(arg) => return Err(format!("bad option: {arg}")),
            }
        }
        Ok(())
    }

    /// The variables that stand for an option, then `NODE_OPTIONS`.
    pub(super) fn take_env(&mut self, files: &[String]) -> Result<(), Vec<String>> {
        let set = |name: &str| std::env::var_os(name).is_some_and(|v| v == "1");
        for (name, flag) in [
            ("NODE_PENDING_DEPRECATION", "--pending-deprecation"),
            ("NODE_PRESERVE_SYMLINKS", "--preserve-symlinks"),
            ("NODE_PRESERVE_SYMLINKS_MAIN", "--preserve-symlinks-main"),
            ("NODE_USE_SYSTEM_CA", "--use-system-ca"),
        ] {
            if set(name) {
                self.put(flag, Setting::On(true));
            }
        }
        let text = |name: &str| {
            let v = std::env::var_os(name)?;
            Some(v.to_string_lossy().into_owned()).filter(|v| !v.is_empty())
        };
        if let Some(file) = text("NODE_REDIRECT_WARNINGS") {
            self.put("--redirect-warnings", Setting::Text(file));
        }
        self.read_env_files(files)?;
        let in_file = self.env_file.iter().find(|(n, _)| n == "NODE_OPTIONS");
        let options = match text("NODE_OPTIONS") {
            Some(text) => Some(text),
            None => in_file.map(|(_, v)| v.clone()),
        };
        match options {
            Some(text) => self.read_env(&text).map_err(|e| vec![e]),
            None => Ok(()),
        }
    }

    /// The files of `--env-file`: node reads them before the rest of the line.
    fn read_env_files(&mut self, args: &[String]) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if arg == "--" {
                break;
            }
            let (name, inline) = match arg.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (arg.as_str(), None),
            };
            let optional = match name {
                "--env-file" => false,
                "--env-file-if-exists" => true,
                _ => continue,
            };
            let Some(file) = inline.or_else(|| args.next().map(String::as_str)) else {
                break;
            };
            match std::fs::read(file) {
                Ok(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    let pairs = crate::node::dotenv::pairs(&text);
                    self.env_file.extend(pairs);
                }
                Err(_) if optional => {
                    eprintln!("{file} not found. Continuing without it.");
                }
                Err(_) => errors.push(format!("{file}: not found")),
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// `EnvironmentOptions::CheckOptions`: what does not go together, and values that are none.
    pub(super) fn check(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let mut no = |text: &str| errors.push(text.to_owned());
        let eval = self.text("--eval").is_some();
        if self.text("--input-type").is_some_and(|t| {
            !matches!(
                t,
                "commonjs" | "module" | "commonjs-typescript" | "module-typescript"
            )
        }) {
            no(
                "--input-type must be \"module\",\"commonjs\", \"module-typescript\" or \"commonjs-typescript\"",
            );
        }
        if self.on("--test") {
            if self
                .text("--test-isolation")
                .is_some_and(|v| !matches!(v, "none" | "process"))
            {
                no("invalid value for --test-isolation");
            }
            for (other, is_there) in [
                ("--check", self.on("--check")),
                ("--eval", eval),
                ("--interactive", self.on("--interactive")),
            ] {
                if is_there {
                    no(&format!("either --test or {other} can be used, not both"));
                }
            }
            if !self.list("--watch-path").is_empty() {
                no("--watch-path cannot be used in combination with --test");
            }
        }
        if self.on("--check") && eval {
            no("either --check or --eval can be used, not both");
        }
        if self.text("--unhandled-rejections").is_some_and(|m| {
            !matches!(
                m,
                "warn-with-error-code" | "throw" | "strict" | "warn" | "none"
            )
        }) {
            no("invalid value for --unhandled-rejections");
        }
        if self.on("--tls-min-v1.3") && self.on("--tls-max-v1.2") {
            no("either --tls-min-v1.3 or --tls-max-v1.2 can be used, not both");
        }
        if self.on("--use-openssl-ca") && self.on("--use-bundled-ca") {
            no("either --use-openssl-ca or --use-bundled-ca can be used, not both");
        }
        if self.on("--use-openssl-ca") && self.on("--use-system-ca") {
            no("either --use-openssl-ca or --use-system-ca can be used, not both");
        }
        if self
            .whole("--heapsnapshot-near-heap-limit")
            .is_some_and(|n| n < 0)
        {
            no("--heapsnapshot-near-heap-limit must not be negative");
        }
        if self
            .text("--trace-require-module")
            .is_some_and(|m| !matches!(m, "all" | "no-node-modules"))
        {
            no("invalid value for --trace-require-module");
        }
        for (what, parts) in [
            ("--cpu-prof", ["-name", "-dir", "-interval"]),
            ("--heap-prof", ["-name", "-dir", "-interval"]),
        ] {
            for part in parts {
                let name = format!("{what}{part}");
                if !self.on(what) && self.value(&name).is_some() {
                    no(&format!("{name} must be used with {what}"));
                }
            }
        }
        if self
            .text("--disable-proto")
            .is_some_and(|m| !matches!(m, "delete" | "throw"))
        {
            no(BAD_PROTO);
        }
        // What this runtime does not have and what a program must not believe to be there.
        for name in [
            "--build-snapshot",
            "--experimental-sea-config",
            "--permission",
            "--permission-audit",
            "--prof-process",
            "--run",
            "--watch",
        ] {
            if self.value(name).is_some_and(|v| *v != Setting::On(false)) {
                no(&format!("ep9 does not have {name} yet"));
            }
        }
        errors
    }

    /// `--eval`'s code and its goal.
    fn eval_entry(&self) -> Option<Entry> {
        self.text("--eval").map(|code| Entry::Eval {
            code: code.to_owned(),
            kind: self.input_kind(),
        })
    }

    /// `-e code`, with the code as it is.
    pub(super) fn eval(&mut self, arg: &str, code: &str) {
        self.exec_argv.extend([arg.to_owned(), code.to_owned()]);
        self.put("--eval", Setting::Text(code.to_owned()));
    }

    pub(super) fn has_eval(&self) -> bool {
        self.text("--eval").is_some()
    }

    /// The goal of a text that is no file.
    pub(crate) fn input_kind(&self) -> EntryKind {
        match self.text("--input-type") {
            Some("module" | "module-typescript") => EntryKind::Module,
            Some(_) => EntryKind::CommonJs,
            None => EntryKind::Auto,
        }
    }

    /// May a text that is no file have types?
    pub(crate) fn takes_types(&self) -> bool {
        self.on("--strip-types")
            && !matches!(self.text("--input-type"), Some("module" | "commonjs"))
    }

    /// The entry of a line whose other arguments are `args`; takes the file from them.
    pub(super) fn entry(&self, args: &mut Vec<String>) -> Option<Entry> {
        if let Some(eval) = self.eval_entry() {
            return Some(eval);
        }
        if self.on("--test") {
            return Some(Entry::Tests);
        }
        match args.first() {
            // (node: an empty name is none, and it stays in process.argv)
            Some(file) if file != "-" && !file.is_empty() => {
                Some(Entry::File(PathBuf::from(args.remove(0))))
            }
            Some(_) => Some(Entry::Stdin),
            None if std::io::stdin().is_terminal() => None,
            None => Some(Entry::Stdin),
        }
    }

    /// What of the options a [`RuntimeOptions`] has a place for.
    pub(super) fn apply(self, front: &Front, opts: &mut RuntimeOptions) {
        if self.value("--enable-source-maps").is_some() {
            opts.source_maps = self.on("--enable-source-maps");
        }
        if !self.on("--addons") {
            opts.addons = false;
        }
        if front.addons
            && self
                .value("--force-node-api-uncaught-exceptions-policy")
                .is_some()
        {
            opts.addon_errors = self.on("--force-node-api-uncaught-exceptions-policy");
        }
        opts.tests = TestOptions::of(&self);
        opts.node = Arc::new(self);
    }
}

/// The arguments in the text of `NODE_OPTIONS` (`ParseNodeOptionsEnvVar`).
fn words(text: &str) -> Result<VecDeque<String>, String> {
    let mut out: VecDeque<String> = VecDeque::new();
    let (mut quoted, mut fresh) = (false, true);
    let mut chars = text.chars();
    while let Some(mut c) = chars.next() {
        match c {
            '\\' if quoted => {
                c = chars
                    .next()
                    .ok_or("invalid value for NODE_OPTIONS (invalid escape)\n")?;
            }
            ' ' if !quoted => {
                fresh = true;
                continue;
            }
            '"' => {
                quoted = !quoted;
                continue;
            }
            _ => {}
        }
        match out.back_mut() {
            Some(last) if !fresh => last.push(c),
            _ => out.push_back(String::from(c)),
        }
        fresh = false;
    }
    if quoted {
        return Err("invalid value for NODE_OPTIONS (unterminated string)\n".into());
    }
    Ok(out)
}

/// The options of a process with node's command line: `program` is its first argument, `argv` the rest. `own`
/// takes the options of the binary, as in [`parse_with`]. `Err`: nothing runs (the texts are written).
pub fn parse_node(
    front: &Front,
    program: &str,
    argv: &[String],
    mut own: impl FnMut(&str, &mut std::slice::Iter<'_, String>) -> Option<Result<(), String>>,
) -> Result<RuntimeOptions, ExitCode> {
    let fail = |errors: &[String]| {
        for e in errors {
            eprintln!("{program}: {e}");
        }
        ExitCode::from(match errors {
            [e] if e == BAD_PROTO => EXIT_BAD_VALUE,
            _ => EXIT_BAD_LINE,
        })
    };
    let mut node = NodeOptions {
        argv0: Some(program.to_owned()),
        ..NodeOptions::default()
    };
    node.take_env(argv).map_err(|e| fail(&e))?;
    let mut args: VecDeque<String> = argv.iter().cloned().collect();
    // The options of the binary, which `parse_with` reads behind this loop: each one is one argument.
    let mut mine: Vec<String> = Vec::new();
    let mut errors = Vec::new();
    // (an option of this binary that is none gives an error there)
    let is_mine = |arg: &str, own: &mut OwnFlag<'_>| {
        let line = [arg.to_owned(), "-e".to_owned(), String::new()];
        arg.starts_with("--") && parse_own(front, &line, own).is_ok_and(|o| o.is_some())
    };
    loop {
        let had = node.exec_argv.len();
        match node.step(&mut args, false) {
            Ok(Step::Taken) => {}
            Ok(Step::End) => break,
            Ok(Step::Other(arg)) if is_mine(&arg, &mut own) => {
                node.exec_argv.truncate(had);
                mine.push(arg);
            }
            Ok(Step::Other(arg)) => errors.push(format!("bad option: {arg}")),
            Err(e) => {
                errors.push(e);
                break;
            }
        }
    }
    if errors.is_empty() {
        errors = node.check();
    }
    if !errors.is_empty() {
        return Err(fail(&errors));
    }
    // (this version of node has no repair that can be taken back)
    if let Some(cve) = node.list("--security-revert").first() {
        eprintln!("{program}: Error: Attempt to revert an unknown CVE [{cve}]");
        return Err(ExitCode::from(EXIT_BAD_VALUE));
    }
    if node.on("--version") {
        println!("{}", crate::node::process::NODE_VERSION_V);
        return Err(ExitCode::SUCCESS);
    }
    if node.on("--help") {
        print!("{}", help());
        return Err(ExitCode::SUCCESS);
    }
    if node.on("--v8-options") {
        for name in ENGINE {
            println!("  --{name} (taken, does nothing)");
        }
        return Err(ExitCode::SUCCESS);
    }
    for name in [
        "--allow-fs-read",
        "--allow-fs-write",
        "--allow-addons",
        "--allow-child-process",
        "--allow-inspector",
        "--allow-wasi",
        "--allow-worker",
    ] {
        if node.value(name).is_some() {
            eprintln!("TypeError [ERR_MISSING_OPTION]: --permission is required");
            return Err(ExitCode::FAILURE);
        }
    }
    let mut args: Vec<String> = args.into();
    if node.on("--interactive") {
        return Err(fail(&["ep9 has no REPL for node's -i yet".to_owned()]));
    }
    let Some(entry) = node.entry(&mut args) else {
        return Err(fail(&[
            "ep9 has no REPL yet: give a file, -e or -p".to_owned()
        ]));
    };
    // node's addresses of a debugger go to the flags of `inspect/`.
    if let Some(port) = node.text("--inspect-port") {
        mine.push(format!("--inspect-port={port}"));
    }
    if node.on("--inspect-brk") {
        mine.push("--inspect-brk".to_owned());
    } else if node.on("--inspect") {
        mine.push("--inspect".to_owned());
    }
    mine.extend(["-e".to_owned(), String::new()]);
    let mut opts = match parse_own(front, &mine, &mut own) {
        Ok(Some(opts)) => opts,
        Ok(None) => return Err(ExitCode::SUCCESS),
        Err(e) => return Err(fail(&[e])),
    };
    let forced = match &opts.entry {
        Entry::Eval { kind, .. } => *kind,
        _ => EntryKind::Auto,
    };
    opts.entry = match (entry, forced) {
        (entry, EntryKind::Auto) => entry,
        (Entry::Eval { code, .. }, kind) => Entry::Eval { code, kind },
        (Entry::File(file), EntryKind::Module) => Entry::Module(file),
        (Entry::File(file), EntryKind::Script) => Entry::Script(file),
        (entry, _) => entry,
    };
    opts.argv = args;
    // (the rule for a default export with a `fetch` function is one of `ep9 run`)
    if !mine.iter().any(|a| a.starts_with("--port")) {
        opts.port = None;
    }
    node.apply(front, &mut opts);
    Ok(opts)
}

fn parse_own(
    front: &Front,
    line: &[String],
    own: &mut OwnFlag<'_>,
) -> Result<Option<RuntimeOptions>, String> {
    parse_with(front, line, own)
}

/// The text of `--help`: the names of the options. What they do is in node's manual.
fn help() -> String {
    let on = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let forced = std::env::var_os("FORCE_COLOR").map(|v| v != "0");
    let plain = on("NO_COLOR").is_some() || on("NODE_DISABLE_COLORS").is_some();
    let colors = forced.unwrap_or(!plain && std::io::stdout().is_terminal());
    let paint = |open: &str, close: &str, text: &str| match colors {
        true => format!("\x1b[{open}m{text}\x1b[{close}m"),
        false => text.to_owned(),
    };
    let bold = |text: &str| paint("1", "22", text);
    let name = |color: &str, text: &str| bold(&paint(color, "39", text));
    let mut out = format!(
        "{}\n\n{}\n",
        bold("Usage: node [options] [ script.js ] [arguments]"),
        bold("Options:")
    );
    let mut line = |color: &str, text: &str, rest: &str| {
        out.push_str(&format!("  {}{rest}\n", name(color, text)));
    };
    line(
        "32",
        "-",
        "  script read from stdin (default if no file name is provided)",
    );
    line("32", "--", "  indicate the end of node options");
    for (flag, kind, _, on) in FLAGS {
        if flag.starts_with('[') || matches!(kind, Kind::Nothing) {
            continue;
        }
        let short = ALIASES
            .iter()
            .find(|(from, to)| from.len() == 2 && *to == [*flag]);
        let shown = match (short, on) {
            (Some((short, _)), _) => format!("{short}, {flag}"),
            (None, true) => format!("--no-{}", flag.trim_start_matches('-')),
            (None, false) => (*flag).to_owned(),
        };
        let value = match kind {
            Kind::Whole | Kind::Text | Kind::List => "=...",
            Kind::Address => "=[host:]port",
            _ => "",
        };
        line("32", &shown, value);
    }
    let _ = line;
    out.push_str(&format!("\n{}\n", bold("Environment variables:")));
    for var in [
        "FORCE_COLOR",
        "NO_COLOR",
        "NODE_DEBUG",
        "NODE_DISABLE_COLORS",
        "NODE_NO_WARNINGS",
        "NODE_OPTIONS",
        "NODE_PATH",
        "NODE_PENDING_DEPRECATION",
        "NODE_PRESERVE_SYMLINKS",
        "NODE_REDIRECT_WARNINGS",
        "TZ",
        "UV_THREADPOOL_SIZE",
    ] {
        out.push_str(&format!("  {}\n", name("35", var)));
    }
    let url = paint("4", "24", &paint("34", "39", "https://nodejs.org/"));
    out.push_str(&format!("\nDocumentation can be found at {url}\n"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<(NodeOptions, Vec<String>), String> {
        let mut node = NodeOptions::default();
        let mut args: VecDeque<String> = args.iter().map(ToString::to_string).collect();
        loop {
            match node.step(&mut args, false)? {
                Step::Taken => {}
                Step::End => return Ok((node, args.into())),
                Step::Other(arg) => return Err(format!("bad option: {arg}")),
            }
        }
    }

    #[test]
    fn the_tables_are_in_order() {
        assert!(FLAGS.windows(2).all(|w| w[0].0 < w[1].0));
        for (_, to) in ALIASES {
            for name in *to {
                let known = alias(name).is_some() || flag(name).is_some();
                assert!(known || !name.starts_with('-') || *name == "--", "{name}");
            }
        }
    }

    #[test]
    fn a_line_reads_as_in_node() {
        let (n, rest) = read(&["--no-warnings", "-p", "1 + 1", "a", "-b"]).unwrap();
        assert!(!n.on("--warnings") && n.on("--print"));
        assert_eq!(n.text("--eval"), Some("1 + 1"));
        assert_eq!(n.exec_argv, ["--no-warnings", "-p", "1 + 1"]);
        assert_eq!(rest, ["a", "-b"]);
        let (n, _) = read(&["-pe", "\\-42"]).unwrap();
        assert_eq!(n.text("--eval"), Some("-42"));
        let (n, rest) = read(&["--print", "--eval=-42"]).unwrap();
        assert!(n.on("--print") && rest.is_empty());
        assert_eq!(n.text("--eval"), Some("-42"));
        let (n, rest) = read(&["-r", "a", "--require=b", "--", "--x"]).unwrap();
        assert_eq!(n.list("--require"), ["a", "b"]);
        assert_eq!(rest, ["--x"]);
        let (n, _) = read(&["--inspect-brk=0", "--max_http_header_size=5"]).unwrap();
        assert_eq!(n.text("--inspect-port"), Some("0"));
        assert!(n.on("--inspect") && n.on("--inspect-brk"));
        assert_eq!(n.whole("--max-http-header-size"), Some(5));
        assert!(read(&["--max-old-space-size=8192", "--no-opt", "a.js"]).is_ok());
    }

    #[test]
    fn the_options_as_flags() {
        let line = [
            "--no-warnings",
            "-r",
            "a",
            "--require=b",
            "--addons",
            "--test-timeout",
            "5",
            "-e",
            "1",
        ];
        let (n, _) = read(&line).unwrap();
        assert_eq!(
            n.as_flags(),
            [
                "--no-warnings",
                "--require=a",
                "--require=b",
                "--test-timeout=5"
            ]
        );
    }

    #[test]
    fn the_errors_are_those_of_node() {
        let bad = |args: &[&str]| read(args).unwrap_err();
        assert_eq!(bad(&["--cheese"]), "bad option: --cheese");
        assert_eq!(bad(&["-e"]), "-e requires an argument");
        assert_eq!(bad(&["--eval"]), "--eval requires an argument");
        assert_eq!(
            bad(&["--inspect-port="]),
            "--inspect-port= requires an argument"
        );
        assert_eq!(bad(&["-e", "-p"]), "-e requires an argument");
        assert_eq!(
            bad(&["--no-max-http-header-size"]),
            "--no-max-http-header-size is an invalid negation because it is not a boolean option"
        );
        let env = |text: &str| NodeOptions::default().read_env(text).unwrap_err();
        for name in [
            "--version",
            "-v",
            "-pe",
            "--check",
            "--expose_internals",
            "--",
        ] {
            assert_eq!(env(name), format!("{name} is not allowed in NODE_OPTIONS"));
        }
        assert!(env("--title \"a").contains("unterminated"));
    }

    #[test]
    fn node_options_has_quotes() {
        let mut n = NodeOptions::default();
        n.read_env("--title \"a \\\" b\" --no-deprecation").unwrap();
        assert_eq!(n.text("--title"), Some("a \" b"));
        assert!(!n.on("--deprecation") && n.exec_argv.is_empty());
    }

    #[test]
    fn the_names_for_the_environment() {
        let all = allowed_in_env();
        for name in [
            "--inspect-brk",
            "-r",
            "--perf-basic-prof",
            "--no-warnings",
            "--loader",
        ] {
            assert!(all.iter().any(|n| n == name), "{name}");
        }
        for name in ["-e", "-p", "--eval", "--test", "--expose-internals"] {
            assert!(!all.iter().any(|n| n == name), "{name}");
        }
    }

    #[test]
    fn tls_ca_conflicts_and_cli_overrides_env() {
        let (n, _) = read(&["--use-openssl-ca", "--use-system-ca"]).unwrap();
        assert_eq!(
            n.check(),
            ["either --use-openssl-ca or --use-system-ca can be used, not both"]
        );

        let mut n = NodeOptions::default();
        n.read_env("--use-openssl-ca --tls-cipher-list=OLD")
            .unwrap();
        let mut args: VecDeque<String> = [
            "--no-use-openssl-ca",
            "--use-system-ca",
            "--tls-cipher-list=NEW",
        ]
        .into_iter()
        .map(ToString::to_string)
        .collect();
        while !matches!(n.step(&mut args, false).unwrap(), Step::End) {}
        assert!(n.check().is_empty());
        assert!(!n.on("--use-openssl-ca"));
        assert!(n.on("--use-system-ca"));
        assert_eq!(n.text("--tls-cipher-list"), Some("NEW"));

        let mut n = NodeOptions::default();
        n.set_switch("--use-system-ca", true);
        let mut args: VecDeque<String> = ["--no-use-system-ca"]
            .into_iter()
            .map(ToString::to_string)
            .collect();
        assert!(matches!(n.step(&mut args, false).unwrap(), Step::Taken));
        assert!(!n.on("--use-system-ca"));
    }

    #[test]
    fn ep9_own_flags_do_not_leak_into_exec_argv() {
        let front = super::super::tests::front("ep9 run", None);
        let argv: Vec<String> = [
            "--lazy-files=force",
            "--no-warnings",
            "--tier=baseline",
            "-e",
            "1",
        ]
        .into_iter()
        .map(ToString::to_string)
        .collect();
        let opts = parse_node(&front, "node", &argv, |a, _| {
            a.starts_with("--tier=").then_some(Ok(()))
        })
        .expect("parses");
        assert_eq!(opts.node.exec_argv, ["--no-warnings", "-e", "1"]);
    }
}

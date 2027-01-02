//! What a run is told: the flags of the command line ([`TestOptions`]) and the settings of one tree of tests
//! ([`Config`]; node's `parseCommandLine` in `lib/internal/test_runner/utils.js`).

use ep9_vm::{Cx, IntrinsicId, JsResult, Local};

use super::tree::{arg_value, tag_filter, tell_tags};
use super::{Item, V, calls, caught, cwd, item, none, push, show, with};
use crate::node::errors::validate;

/// The flags of the test runner as they stand on the command line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TestOptions {
    /// `--test`: run test files.
    pub test: bool,
    pub only: bool,
    pub force_exit: bool,
    pub update_snapshots: bool,
    pub coverage: bool,
    pub module_mocks: bool,
    pub randomize: bool,
    pub random_seed: Option<f64>,
    /// `--test-isolation=none`.
    pub no_isolation: bool,
    pub name_patterns: Vec<String>,
    pub skip_patterns: Vec<String>,
    pub reporters: Vec<String>,
    pub destinations: Vec<String>,
    pub tag_filters: Vec<String>,
    pub concurrency: Option<f64>,
    pub timeout: Option<f64>,
    pub shard: Option<String>,
    pub global_setup: Option<String>,
    pub rerun_failures: Option<String>,
    /// The flags before the first file, for the child processes of `run()`.
    pub flags: Vec<String>,
    /// What stands before them in the command of a child process: `run` of `ep9 run`.
    pub command: Vec<String>,
}

/// The flags that a child process of `run()` does not get. True: a value can follow as an argument of its own.
const NOT_FOR_CHILDREN: [(&str, bool); 10] = [
    ("--test", false),
    ("--experimental-config-file", false),
    ("--experimental-default-config-file", false),
    ("--experimental-test-coverage", false),
    ("--test-randomize", false),
    ("--watch", false),
    ("--experimental-test-tag-filter", true),
    ("--test-reporter", true),
    ("--test-reporter-destination", true),
    ("--test-random-seed", true),
];

/// The number of a flag as node reads it (`strtoull` of C): the digits at the start, 0 if there are none, and a
/// number below 0 from the top of 64 bits.
fn number(v: &str) -> f64 {
    let v = v.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let (below, v) = match v.strip_prefix('-') {
        Some(v) => (true, v),
        None => (false, v.strip_prefix('+').unwrap_or(v)),
    };
    let mut digits = v.bytes().take_while(u8::is_ascii_digit);
    let n = digits.try_fold(0u64, |n, d| {
        n.checked_mul(10)?.checked_add(u64::from(d - b'0'))
    });
    match n {
        Some(n) if below => n.wrapping_neg() as f64,
        n => n.unwrap_or(u64::MAX) as f64,
    }
}

impl TestOptions {
    /// Takes the flag `arg`, and its value from `rest` if it stands there. `None`: it is no flag of the test runner.
    pub fn take(
        &mut self,
        arg: &str,
        rest: &mut std::slice::Iter<'_, String>,
    ) -> Option<Result<(), String>> {
        let (name, mut given) = match arg.split_once('=') {
            Some((name, v)) => (name, Some(v.to_string())),
            None => (arg, None),
        };
        let name = name.replace('_', "-");
        let (word, on) = match name.strip_prefix("--no-") {
            Some(word) => (format!("--{word}"), false),
            None => (name.clone(), true),
        };
        let switch = match word.as_str() {
            "--test" => Some(&mut self.test),
            "--test-only" => Some(&mut self.only),
            "--test-force-exit" => Some(&mut self.force_exit),
            "--test-update-snapshots" => Some(&mut self.update_snapshots),
            "--experimental-test-coverage" => Some(&mut self.coverage),
            "--experimental-test-module-mocks" => Some(&mut self.module_mocks),
            "--test-randomize" => Some(&mut self.randomize),
            _ => None,
        };
        if let Some(switch) = switch {
            *switch = on;
            return Some(Ok(()));
        }
        if name == "--experimental-test-snapshots" {
            return Some(Ok(()));
        }
        let known = name.starts_with("--test-") || name.starts_with("--experimental-test-");
        if !known || !on {
            return None;
        }
        if given.is_none() {
            // (`\-x` is the value `-x`)
            let next = rest.next().filter(|v| !v.starts_with('-'));
            given = next.map(|v| {
                v.strip_prefix('\\')
                    .filter(|v| v.starts_with('-'))
                    .unwrap_or(v)
                    .to_string()
            });
        } else if given.as_deref() == Some("") {
            given = None;
        }
        let Some(v) = given else {
            return Some(Err(format!("{arg} requires an argument")));
        };
        Some(self.set(&name, v))
    }

    fn set(&mut self, name: &str, v: String) -> Result<(), String> {
        match name {
            "--test-name-pattern" => self.name_patterns.push(v),
            "--test-skip-pattern" => self.skip_patterns.push(v),
            "--test-reporter" => self.reporters.push(v),
            "--test-reporter-destination" => self.destinations.push(v),
            "--experimental-test-tag-filter" => self.tag_filters.push(v),
            "--test-shard" => self.shard = Some(v),
            "--test-global-setup" => self.global_setup = Some(v),
            "--test-rerun-failures" => self.rerun_failures = Some(v),
            "--test-concurrency" => self.concurrency = Some(number(&v)),
            "--test-timeout" => self.timeout = Some(number(&v)),
            "--test-random-seed" => self.random_seed = Some(number(&v)),
            "--test-isolation" | "--experimental-test-isolation" => {
                self.no_isolation = match v.as_str() {
                    "none" => true,
                    "process" => false,
                    _ => return Err("invalid value for --test-isolation".into()),
                };
            }
            "--test-coverage-include"
            | "--test-coverage-exclude"
            | "--test-coverage-lines"
            | "--test-coverage-branches"
            | "--test-coverage-functions" => {}
            _ => return Err(format!("unknown flag {name:?}")),
        }
        Ok(())
    }

    /// The command of a child process of `run()`, and the flags that it gets too.
    pub(super) fn for_children(&self) -> Vec<String> {
        let mut out = self.command.clone();
        let mut rest = self.flags.iter();
        while let Some(flag) = rest.next() {
            let (name, has_value) = match flag.split_once('=') {
                Some((name, _)) => (name, true),
                None => (flag.as_str(), false),
            };
            match NOT_FOR_CHILDREN.iter().find(|(f, _)| *f == name) {
                Some((_, takes_value)) => {
                    if *takes_value && !has_value {
                        rest.next();
                    }
                }
                None => out.push(flag.clone()),
            }
        }
        out
    }
}

/// The settings of one tree of tests.
#[derive(Clone, Debug, Default)]
pub(super) struct Config {
    pub(super) is_test_runner: bool,
    pub(super) cwd: String,
    pub(super) only: bool,
    /// Isolation "process", or a child process of a run: `only` counts only if the command line says so.
    pub(super) only_by_flag: bool,
    /// `None`: no end.
    pub(super) timeout: Option<f64>,
    pub(super) concurrency: Option<f64>,
    pub(super) force_exit: bool,
    pub(super) update_snapshots: bool,
    pub(super) coverage: bool,
    pub(super) no_isolation: bool,
    pub(super) randomize: bool,
    pub(super) seed: u32,
    pub(super) tag_filters: Option<Vec<String>>,
    pub(super) reporters: Vec<String>,
    pub(super) destinations: Vec<String>,
    pub(super) shard: Option<(f64, f64)>,
    pub(super) global_setup: Option<String>,
    pub(super) rerun: Option<String>,
}

/// `os.availableParallelism()`.
pub(super) fn parallelism() -> f64 {
    std::thread::available_parallelism().map_or(1.0, |n| n.get() as f64)
}

/// The next number of node's `createSeededGenerator` (Mulberry32), from 0 to below 1.
pub(super) fn random(state: &mut u32) -> f64 {
    *state = state.wrapping_add(0x6D2B_79F5);
    let s = *state;
    let mut v = (s ^ (s >> 15)).wrapping_mul(1 | s);
    v ^= v.wrapping_add((v ^ (v >> 7)).wrapping_mul(61 | v));
    f64::from(v ^ (v >> 14)) / 4_294_967_296.0
}

/// `createRandomSeed()`.
pub(super) fn new_seed(cx: &mut Cx<'_>) -> JsResult<u32> {
    let math = cx.global();
    let math = cx.get(math, "Math")?;
    let v = super::invoke(cx, math, "random", &[])?;
    Ok((v.as_number().unwrap_or(0.0) * 4_294_967_296.0) as u32)
}

/// A number as JS writes it.
pub(super) fn number_text(cx: &mut Cx<'_>, n: f64) -> JsResult<String> {
    show(cx, Local::number(n))
}

/// `process.env[name]`.
pub(super) fn env_text(cx: &mut Cx<'_>, name: &str) -> JsResult<Option<String>> {
    let process = item(cx, Item::Process)?;
    let env = calls::read(cx, process, "env")?;
    if !env.is_object() {
        return Ok(None);
    }
    let v = calls::read(cx, env, name)?;
    super::text_of(cx, v)
}

/// Whether this process runs one file of a run, and tells it all in the format of `v8.serialize`.
pub(super) fn is_child(cx: &mut Cx<'_>) -> JsResult<bool> {
    Ok(env_text(cx, "NODE_TEST_CONTEXT")?.as_deref() == Some("child-v8"))
}

/// `convertStringToRegExp(str, name)`: `/source/flags`, or the source alone.
pub(super) fn regexp<'s>(cx: &mut Cx<'s>, v: V<'s>, name: &str) -> JsResult<V<'s>> {
    let text = show(cx, v)?;
    let parts = text
        .strip_prefix('/')
        .filter(|_| !text.contains(['\n', '\r', '\u{2028}', '\u{2029}']))
        .and_then(|t| t.rsplit_once('/'))
        .filter(|(_, flags)| flags.bytes().all(|b| b.is_ascii_lowercase()));
    let (source, flags) = parts.unwrap_or((&text, ""));
    let (source, flags) = (calls::text(cx, source)?, calls::text(cx, flags)?);
    let class = cx.intrinsic(IntrinsicId::RegExp);
    let made = calls::construct(cx, class.into(), &[source, flags]);
    match caught(cx, made)? {
        Ok(re) => Ok(re),
        Err(e) => {
            let message = match e.is_undefined_or_null() {
                true => none(),
                false => calls::read(cx, e, "message")?,
            };
            let mut reason = "is an invalid regular expression.".to_string();
            if cx.to_boolean(message) {
                let message = show(cx, message)?;
                reason.push(' ');
                reason.push_str(&message);
            }
            Err(arg_value(cx, name, v, &reason))
        }
    }
}

/// The patterns of a flag as a list of RegExps; undefined: none.
pub(super) fn patterns<'s>(cx: &mut Cx<'s>, texts: &[String], name: &str) -> JsResult<V<'s>> {
    if texts.is_empty() {
        return Ok(none());
    }
    let list = cx.new_record(&[]);
    for text in texts {
        let text = calls::text(cx, text)?;
        let re = regexp(cx, text, name)?;
        push(cx, list.into(), re)?;
    }
    Ok(list.into())
}

pub(super) fn options() -> TestOptions {
    with(|s| s.options.clone())
}

/// `parseCommandLine()`.
pub(super) fn command_line(cx: &mut Cx<'_>) -> JsResult<Config> {
    let o = options();
    let context = env_text(cx, "NODE_TEST_CONTEXT")?;
    let mut config = Config {
        is_test_runner: o.test,
        cwd: cwd(cx)?,
        timeout: o.timeout.filter(|t| *t != 0.0),
        force_exit: o.force_exit,
        update_snapshots: o.update_snapshots,
        coverage: o.coverage,
        randomize: o.randomize || o.random_seed.is_some(),
        rerun: o.rerun_failures.clone().filter(|p| !p.is_empty()),
        ..Config::default()
    };
    match context.as_deref() {
        Some("child-v8") => {
            config.reporters = vec!["v8-serializer".into()];
            config.destinations = vec!["stdout".into()];
        }
        Some("child") => {
            config.reporters = vec!["tap".into()];
            config.destinations = vec!["stdout".into()];
        }
        _ => {
            config.reporters = o.reporters.clone();
            config.destinations = o.destinations.clone();
            config.global_setup = o.global_setup.clone().filter(|p| !p.is_empty());
            if config.reporters.is_empty() && config.destinations.is_empty() {
                config.reporters.push("spec".into());
            }
            if config.reporters.len() == 1 && config.destinations.is_empty() {
                config.destinations.push("stdout".into());
            }
            if config.reporters.len() != config.destinations.len() {
                let list = calls::texts(cx, &mut config.reporters.iter().map(String::as_str))?;
                let why = "must match the number of specified '--test-reporter-destination'";
                return Err(arg_value(cx, "--test-reporter", list.into(), why));
            }
        }
    }
    if !o.tag_filters.is_empty() {
        tell_tags(cx)?;
        let mut all = Vec::new();
        for (i, tag) in o.tag_filters.iter().enumerate() {
            let tag = calls::text(cx, tag)?;
            let name = format!("--experimental-test-tag-filter[{i}]");
            all.push(tag_filter(cx, tag, &name)?);
        }
        config.tag_filters = Some(all);
    }
    config.only = o.only;
    config.only_by_flag = context.is_some_and(|c| !c.is_empty());
    if o.test {
        config.no_isolation = o.no_isolation;
        config.only_by_flag |= !o.no_isolation;
        if !o.no_isolation {
            config.only = false;
            config.concurrency = o.concurrency.filter(|n| *n != 0.0);
        }
        if let Some(text) = o.shard.as_deref().filter(|t| !t.is_empty()) {
            config.shard = Some(shard(cx, text)?);
        }
    }
    if let Some(seed) = o.random_seed {
        let v = Local::number(seed);
        validate::integer(cx, v, "--test-random-seed".into(), (0.0, 4_294_967_295.0))?;
        config.seed = seed as u32;
    }
    Ok(config)
}

/// `--test-shard=<index>/<total>`.
fn shard(cx: &mut Cx<'_>, text: &str) -> JsResult<(f64, f64)> {
    let digits = |t: &str| match !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        true => t.parse::<f64>().ok(),
        false => None,
    };
    let both = text
        .split_once('/')
        .and_then(|(i, n)| digits(i).zip(digits(n)));
    match both {
        Some(both) => Ok(both),
        None => {
            let v = calls::text(cx, text)?;
            let why = "must be in the form of <index>/<total>";
            Err(arg_value(cx, "--test-shard", v, why))
        }
    }
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "a test")]
mod tests {
    use super::*;

    fn take(args: &[&str]) -> Result<TestOptions, String> {
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        let mut o = TestOptions::default();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            o.take(arg, &mut it).ok_or("no flag of the runner")??;
        }
        o.flags = args.clone();
        Ok(o)
    }

    #[test]
    fn numbers_are_read_as_node_reads_them() {
        let read = [
            "5",
            "a",
            "",
            "5x",
            "2.5",
            "1e3",
            " 7",
            "+8",
            "-1",
            "99999999999999999999",
        ];
        let want = [
            5.0,
            0.0,
            0.0,
            5.0,
            2.0,
            1.0,
            7.0,
            8.0,
            u64::MAX as f64,
            u64::MAX as f64,
        ];
        assert_eq!(read.map(number), want);
    }

    #[test]
    fn flags_take_their_value_from_both_places() {
        let o = take(&[
            "--test",
            "--test-timeout",
            "50",
            "--test_name_pattern=a",
            "--test-only",
        ]);
        let o = o.expect("good flags");
        assert!(o.test && o.only);
        assert_eq!(o.timeout, Some(50.0));
        assert_eq!(o.name_patterns, ["a"]);
        assert!(take(&["--test-timeout"]).is_err());
        let none = take(&["--test-name-pattern="]);
        assert_eq!(
            none,
            Err("--test-name-pattern= requires an argument".into())
        );
        assert!(take(&["--test-name-pattern", "--test"]).is_err());
        let o = take(&["--test-name-pattern", "\\-a", "--test-name-pattern=-b"]);
        assert_eq!(o.expect("good flags").name_patterns, ["-a", "-b"]);
        assert!(take(&["--test-nothing=1"]).is_err());
        assert!(take(&["--test-isolation=some"]).is_err());
    }

    #[test]
    fn a_child_process_gets_no_reporter() {
        let o = take(&[
            "--test",
            "--test-reporter",
            "tap",
            "--test-only",
            "--test-reporter=dot",
        ]);
        let mut o = o.expect("good flags");
        o.command = vec!["run".into()];
        assert_eq!(o.for_children(), ["run", "--test-only"]);
    }

    /// The first numbers of node's generator for the seed 42.
    #[test]
    fn the_random_numbers_are_those_of_node() {
        let mut state = 42;
        assert!((random(&mut state) - 0.601_103_751_920_163_6).abs() < 1e-15);
        assert!((random(&mut state) - 0.448_290_558_997_541_67).abs() < 1e-15);
    }
}

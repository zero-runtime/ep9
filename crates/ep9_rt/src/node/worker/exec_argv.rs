//! The check of `execArgv` and of `NODE_OPTIONS` of a new Worker: the options that a worker of node may have, from the
//! tables of node's src/node_options.cc (v24.22.1, MIT). An option of the whole process (`--title`) and an unknown one
//! are refused, as in `Worker::New` of src/node_worker.cc. `NodeOptions::of_worker` reads the values.

/// Options with no value of their own (a flag of V8 may have one).
const FLAGS: &str = "\
abort-on-uncaught-exception addons allow-addons allow-child-process allow-inspector allow-openssl-store \
allow-wasi allow-worker async-context-frame build-snapshot check cpu-prof debug debug-brk deprecation \
disable-sigusr1 disallow-code-generation-from-strings enable-etw-stack-walking enable-source-maps \
entry-url experimental-abortcontroller experimental-addon-modules experimental-detect-module \
experimental-eventsource experimental-fetch experimental-global-customevent \
experimental-global-navigator experimental-global-webcrypto experimental-import-meta-resolve \
experimental-import-text experimental-inspector-network-resource experimental-json-modules \
experimental-modules experimental-network-inspection experimental-print-required-tla experimental-quic \
experimental-repl-await experimental-report experimental-require-module experimental-shadow-realm \
experimental-specifier-resolution experimental-sqlite experimental-storage-inspection \
experimental-stream-iter experimental-test-coverage experimental-test-module-mocks \
experimental-test-snapshots experimental-top-level-await experimental-transform-types \
experimental-vm-modules experimental-wasi-unstable-preview1 experimental-wasm-modules \
experimental-websocket experimental-webstorage experimental-worker experimental-worker-inspection \
expose-gc expose-internals extra-info-on-fatal-exception force-async-hooks-checks force-context-aware \
force-node-api-uncaught-exceptions-policy frozen-intrinsics global-search-paths harmony-shadow-realm \
heap-prof http-parser insecure-http-parser inspect inspect-brk inspect-brk-node inspect-wait interactive \
interpreted-frames-native-stack jitless max-heap-size max-old-space-size max-semi-space-size \
napi-modules network-family-autoselection pending-deprecation perf-basic-prof \
perf-basic-prof-only-functions perf-prof perf-prof-unwinding-info permission permission-audit \
preserve-symlinks preserve-symlinks-main print prof prof-process report-exclude-env \
report-exclude-network report-on-signal report-uncaught-exception require-module strip-types test \
test-force-exit test-only test-randomize test-udp-no-try-send test-update-snapshots throw-deprecation \
tls-max-v1.2 tls-max-v1.3 tls-min-v1.0 tls-min-v1.1 tls-min-v1.2 tls-min-v1.3 trace-deprecation \
trace-env trace-env-js-stack trace-env-native-stack trace-exit trace-promises trace-sync-io trace-tls \
trace-uncaught trace-warnings track-heap-objects use-env-proxy use-system-ca verify-base-objects \
warnings watch watch-preserve-output";

/// Options that need a value.
const VALUES: &str = "\
allow-fs-read allow-fs-write build-snapshot-config conditions cpu-prof-dir cpu-prof-interval \
cpu-prof-name diagnostic-dir disable-warning dns-result-order env-file env-file-if-exists eval \
experimental-config-file experimental-loader experimental-package-map experimental-test-tag-filter \
heap-prof-dir heap-prof-interval heap-prof-name heapsnapshot-near-heap-limit heapsnapshot-signal import \
input-type inspect-port inspect-publish-uid localstorage-file max-http-header-size \
max-old-space-size-percentage network-family-autoselection-attempt-timeout redirect-warnings \
report-signal require stack-trace-limit test-concurrency test-coverage-branches test-coverage-exclude \
test-coverage-functions test-coverage-include test-coverage-lines test-global-setup test-isolation \
test-name-pattern test-random-seed test-reporter test-reporter-destination test-rerun-failures \
test-shard test-skip-pattern test-timeout tls-keylog trace-require-module unhandled-rejections \
watch-kill-signal watch-path";

/// Those of both lists that NODE_OPTIONS may not have.
const NOT_IN_ENV: &str = "\
build-snapshot build-snapshot-config check debug debug-brk env-file env-file-if-exists eval \
experimental-config-file experimental-inspector-network-resource experimental-network-inspection \
experimental-storage-inspection experimental-test-coverage experimental-test-module-mocks \
experimental-test-snapshots experimental-test-tag-filter experimental-worker-inspection expose-internals \
harmony-shadow-realm inspect-brk-node interactive print prof prof-process test test-concurrency \
test-force-exit test-timeout test-udp-no-try-send test-update-snapshots";

/// Options of the whole process that NODE_OPTIONS may have: a worker takes them only with the text of its parent.
const PROCESS: &str = "\
debug-arraybuffer-allocations disable-proto disable-wasm-trap-handler enable-fips \
enable-fips-indicator-events force-fips icu-data-dir node-memory-debug node-snapshot openssl-config \
openssl-legacy-provider openssl-shared-config report-compact report-dir report-filename \
report-on-fatalerror secure-heap secure-heap-min snapshot-blob title tls-cipher-list \
trace-event-categories trace-event-file-pattern trace-sigint use-bundled-ca use-largepages \
use-openssl-ca v8-pool-size zero-fill-buffers";

/// Those of [`FLAGS`] that are of V8: `execArgv` may not have them.
const OF_V8: &str = "\
abort-on-uncaught-exception disallow-code-generation-from-strings enable-etw-stack-walking expose-gc \
harmony-shadow-realm interpreted-frames-native-stack jitless max-heap-size max-old-space-size \
max-semi-space-size perf-basic-prof perf-basic-prof-only-functions perf-prof perf-prof-unwinding-info prof";

/// Other names of options.
const ALIASES: [(&str, &str); 14] = [
    ("-C", "--conditions"),
    ("-r", "--require"),
    ("-c", "--check"),
    ("-e", "--eval"),
    ("-i", "--interactive"),
    ("-p", "--print"),
    ("--debug-port", "--inspect-port"),
    (
        "--enable-network-family-autoselection",
        "--network-family-autoselection",
    ),
    ("--loader", "--experimental-loader"),
    (
        "--es-module-specifier-resolution",
        "--experimental-specifier-resolution",
    ),
    (
        "--experimental-default-config-file",
        "--experimental-config-file",
    ),
    ("--experimental-test-isolation", "--test-isolation"),
    ("--experimental-strip-types", "--strip-types"),
    ("--report-directory", "--report-dir"),
];

/// The flags that take a host and a port behind `=`.
const WITH_PORT: [&str; 4] = [
    "--inspect",
    "--inspect-brk",
    "--inspect-brk-node",
    "--inspect-wait",
];

fn has(list: &str, name: &str) -> bool {
    list.split(' ').any(|n| n == name)
}

/// Whether the option `name` is one of the whole process: a worker has it as its parent does.
pub(crate) fn is_of_process(name: &str) -> bool {
    let plain = name.strip_prefix("--").unwrap_or(name);
    plain == "stack-trace-limit" || has(PROCESS, plain) || has(OF_V8, plain)
}

/// What node's parser says about the options of a worker.
#[cfg(test)]
#[derive(Default)]
struct Parsed {
    /// What is wrong; empty: nothing.
    bad: Vec<String>,
    /// The options: the texts before the first one that is none (`process.execArgv`).
    taken: Vec<String>,
}

/// Where options come from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum From {
    ExecArgv,
    /// `NODE_OPTIONS`; `own`: with the text of the parent, which may have options of the whole process.
    Env {
        own: bool,
    },
}

/// Validates worker `env` (`NODE_USE_SYSTEM_CA`, `NODE_OPTIONS`) and `execArgv` together,
/// matching `Worker::New` in `src/node_worker.cc`.
pub(super) fn validate(
    exec_argv: &[String],
    node_options: Option<&str>,
    has_exec_argv: bool,
    has_env: bool,
    env_system_ca: bool,
    parent_openssl_ca: bool,
) -> Result<Vec<String>, (&'static str, Vec<String>)> {
    if !has_exec_argv && !has_env {
        return Ok(exec_argv.to_vec());
    }
    let mut values: Vec<(String, Option<String>)> = Vec::new();
    if env_system_ca {
        values.push(("use-system-ca".to_owned(), Some(String::new())));
    }
    if let Some(text) = node_options {
        match split(text) {
            Ok(args) => {
                let own = std::env::var("NODE_OPTIONS").is_ok_and(|own| own == text);
                let (_, errors, _) =
                    parse_into(&args, From::Env { own }, &mut values, parent_openssl_ca);
                if has_env && !errors.is_empty() {
                    return Err(("invalid NODE_OPTIONS env variable", errors));
                }
            }
            Err(e) => {
                if has_env {
                    return Err(("invalid NODE_OPTIONS env variable", vec![e]));
                }
            }
        }
    }
    let (taken, errors, unknown) =
        parse_into(exec_argv, From::ExecArgv, &mut values, parent_openssl_ca);
    if !errors.is_empty() {
        return Err(("invalid execArgv flags", errors));
    }
    if has_exec_argv && !unknown.is_empty() {
        return Err(("invalid execArgv flags", unknown));
    }
    Ok(taken)
}

/// `execArgv` alone (for tests).
#[cfg(test)]
fn parse(args: &[String]) -> Parsed {
    parse_from(args, From::ExecArgv)
}

/// node's `OptionsParser::Parse` for a worker.
#[cfg(test)]
fn parse_from(args: &[String], from: From) -> Parsed {
    let mut values = Vec::new();
    let (taken, errors, unknown) = parse_into(args, from, &mut values, false);
    let of_program = if from != From::ExecArgv {
        Vec::new()
    } else {
        unknown
    };
    Parsed {
        bad: if errors.is_empty() {
            of_program
        } else {
            errors
        },
        taken,
    }
}

/// node's `OptionsParser::Parse` accumulating parsed options into `values`.
fn parse_into(
    args: &[String],
    from: From,
    values: &mut Vec<(String, Option<String>)>,
    parent_openssl_ca: bool,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut taken = Vec::new();
    // the options that only V8 or nobody knows, and the errors of the parser
    let (mut unknown, mut errors) = (Vec::new(), Vec::new());
    let in_env = from != From::ExecArgv;
    let mut it = args.iter();
    // (the second half of `-pe`)
    let mut then: Option<&str> = None;
    while errors.is_empty() {
        let arg = match then.take() {
            Some(arg) => arg.to_owned(),
            None => match it.as_slice().first() {
                Some(arg) if arg.len() > 1 && arg.starts_with('-') => {
                    it.next();
                    if arg != "--" {
                        taken.push(arg.clone());
                    }
                    arg.clone()
                }
                _ => break,
            },
        };
        if arg == "--" {
            if in_env {
                errors.push("-- is not allowed in NODE_OPTIONS".to_owned());
            }
            break;
        }
        let (given, mut value) = match arg.split_once('=') {
            Some((name, value)) if arg.starts_with("--") => (name, Some(value.to_owned())),
            _ => (arg.as_str(), None),
        };
        let original = if value.is_some() {
            format!("{given}=")
        } else {
            given.to_owned()
        };
        let mut name = match given.strip_prefix("--") {
            Some(rest) => format!("--{}", rest.replace('_', "-")),
            None => given.to_owned(),
        };
        let is_negation = name.starts_with("--no-");
        if is_negation {
            name.replace_range(2..5, "");
        }
        let has_word = it
            .as_slice()
            .first()
            .is_some_and(|a| !a.is_empty() && !a.starts_with('-'));
        if name == "-pe" || matches!(name.as_str(), "-p" | "--print") && has_word {
            (name, then) = ("--print".to_owned(), Some("--eval"));
        } else if let Some((_, full)) = ALIASES.iter().find(|(alias, _)| *alias == name) {
            name = (*full).to_owned();
        }
        let plain = name.strip_prefix("--").unwrap_or(&name);
        let takes = has(VALUES, plain);
        let known = takes || has(FLAGS, plain);
        if in_env && (!known || has(NOT_IN_ENV, plain)) {
            if from == (From::Env { own: true }) && has(PROCESS, plain) {
                continue;
            }
            errors.push(format!("{original} is not allowed in NODE_OPTIONS"));
            break;
        }
        if !known || has(OF_V8, plain) {
            unknown.push(arg);
            continue;
        }
        if plain == "experimental-shadow-realm" && !is_negation {
            unknown.push("--harmony-shadow-realm".to_owned());
        }
        if takes && is_negation {
            let why = "is an invalid negation because it is not a boolean option";
            errors.push(format!("{arg} {why}"));
            break;
        }
        if takes {
            // (a value behind `=` may begin with `-`)
            value = match value {
                Some(value) => Some(value).filter(|v| !v.is_empty()),
                None => {
                    let next = it.next().inspect(|next| taken.push((*next).clone()));
                    let next = next.filter(|v| !v.starts_with('-'));
                    next.map(|v| match v.strip_prefix('\\') {
                        Some(rest) if rest.starts_with('-') => rest.to_owned(),
                        _ => v.clone(),
                    })
                }
            };
            if value.is_none() {
                errors.push(format!("{original} requires an argument"));
                break;
            }
            if plain == "stack-trace-limit" {
                unknown.push(arg.clone());
            }
        }
        let port = value
            .as_deref()
            .filter(|_| plain == "inspect-port" || WITH_PORT.contains(&name.as_str()));
        if port.is_some_and(is_bad_port) {
            errors.push("must be 0 or in range 1024 to 65535.".to_owned());
        }
        values.push((
            plain.to_owned(),
            if is_negation {
                None
            } else {
                Some(value.unwrap_or_default())
            },
        ));
    }
    check(values, &mut errors, parent_openssl_ca);
    (taken, errors, unknown)
}

/// node's `SplitHostPort`: a number that is no port for a program.
fn is_bad_port(text: &str) -> bool {
    let port = match text.rsplit_once(':') {
        _ if text.starts_with('[') && text.ends_with(']') => return false,
        Some((_, port)) => port,
        None if text.bytes().all(|b| b.is_ascii_digit()) => text,
        None => return false,
    };
    let digits = port.bytes().take_while(u8::is_ascii_digit).count();
    match port.get(..digits).unwrap_or_default() {
        "" => false,
        digits => !matches!(digits.parse::<u16>(), Ok(0 | 1024..)),
    }
}

/// `EnvironmentOptions::CheckOptions`, without the options of the test runner and of `--watch`.
fn check(values: &[(String, Option<String>)], errors: &mut Vec<String>, parent_openssl_ca: bool) {
    let value = |name: &str| {
        let last = values.iter().rev().find(|(n, _)| n == name);
        last.and_then(|(_, v)| v.as_deref())
    };
    let is_on = |name: &str| value(name).is_some();
    let one_of =
        |name: &str, all: &[&str]| value(name).is_none_or(|v| v.is_empty() || all.contains(&v));
    let mut bad = |text: &str| errors.push(text.to_owned());
    if !one_of(
        "input-type",
        &[
            "commonjs",
            "module",
            "commonjs-typescript",
            "module-typescript",
        ],
    ) {
        bad(
            "--input-type must be \"module\",\"commonjs\", \"module-typescript\" or \
             \"commonjs-typescript\"",
        );
    }
    if is_on("check") && is_on("eval") {
        bad("either --check or --eval can be used, not both");
    }
    let ways = ["warn-with-error-code", "throw", "strict", "warn", "none"];
    if !one_of("unhandled-rejections", &ways) {
        bad("invalid value for --unhandled-rejections");
    }
    if is_on("tls-min-v1.3") && is_on("tls-max-v1.2") {
        bad("either --tls-min-v1.3 or --tls-max-v1.2 can be used, not both");
    }
    if parent_openssl_ca && is_on("use-system-ca") {
        bad("either --use-openssl-ca or --use-system-ca can be used, not both");
    }
    if value("heapsnapshot-near-heap-limit").is_some_and(|v| v.starts_with('-') && v != "-0") {
        bad("--heapsnapshot-near-heap-limit must not be negative");
    }
    if !one_of("trace-require-module", &["all", "no-node-modules"]) {
        bad("invalid value for --trace-require-module");
    }
    for kind in ["cpu-prof", "heap-prof"] {
        for part in ["name", "dir", "interval"] {
            if is_on(&format!("{kind}-{part}")) && !is_on(kind) {
                bad(&format!("--{kind}-{part} must be used with --{kind}"));
            }
        }
    }
}

/// node's `ParseNodeOptionsEnvVar`: words with blanks between them; `"` holds one together.
fn split(text: &str) -> Result<Vec<String>, String> {
    let mut words: Vec<String> = Vec::new();
    let (mut quoted, mut starts) = (false, true);
    let mut chars = text.chars();
    while let Some(mut c) = chars.next() {
        match c {
            '\\' if quoted => match chars.next() {
                Some(next) => c = next,
                None => return Err("invalid value for NODE_OPTIONS (invalid escape)\n".into()),
            },
            ' ' if !quoted => {
                starts = true;
                continue;
            }
            '"' => {
                quoted = !quoted;
                continue;
            }
            _ => {}
        }
        if starts {
            words.push(String::new());
            starts = false;
        }
        if let Some(word) = words.last_mut() {
            word.push(c);
        }
    }
    match quoted {
        true => Err("invalid value for NODE_OPTIONS (unterminated string)\n".into()),
        false => Ok(words),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn list(args: &[&str]) -> Vec<String> {
        args.iter()
            .map(ToString::to_string)
            .collect::<Vec<String>>()
    }

    /// Each row: the options, what is wrong in `execArgv`, and in `NODE_OPTIONS` (the words of node 24.22.1).
    #[test]
    fn the_options_of_a_worker() {
        let arg = |name: &str| format!("{name} requires an argument");
        let env = |name: &str| format!("{name} is not allowed in NODE_OPTIONS");
        let rows: [(&[&str], &str, &str); 24] = [
            (
                &[
                    "--no-warnings",
                    "--trace_warnings",
                    "--conditions=a",
                    "-r",
                    "./x.js",
                ],
                "",
                "",
            ),
            (&["--no-addons", "-C", "a", "b", "--foo"], "", ""),
            (&["", "--foo"], "", ""),
            (&["--", "--foo"], "", &env("--")),
            (&["--max-old-space-size=40"], "--max-old-space-size=40", ""),
            (&["--stack-trace-limit=5"], "--stack-trace-limit=5", ""),
            (
                &["--foo", "--title=blah"],
                "--foo, --title=blah",
                &env("--foo"),
            ),
            (&["--title=blah"], "--title=blah", &env("--title=")),
            (
                &["--foo", "--redirect-warnings"],
                &arg("--redirect-warnings"),
                &env("--foo"),
            ),
            (&["--require="], &arg("--require="), &arg("--require=")),
            (&["--require", "-x"], &arg("--require"), &arg("--require")),
            (&["--expose-internals"], "", &env("--expose-internals")),
            (&["-pe"], &arg("--eval"), &env("-pe")),
            (&["-pe", "1"], "", &env("-pe")),
            (&["-p", "1"], "", &env("-p")),
            (&["-p"], "", &env("-p")),
            (
                &["--no-require", "x"],
                "--no-require is an invalid negation because it is not a boolean option",
                "--no-require is an invalid negation because it is not a boolean option",
            ),
            (
                &["--inspect=1"],
                "must be 0 or in range 1024 to 65535.",
                "must be 0 or in range 1024 to 65535.",
            ),
            (&["--inspect=a:b"], "", ""),
            (
                &["--unhandled-rejections=x"],
                "invalid value for --unhandled-rejections",
                "invalid value for --unhandled-rejections",
            ),
            (
                &["--cpu-prof-name=x"],
                "--cpu-prof-name must be used with --cpu-prof",
                "--cpu-prof-name must be used with --cpu-prof",
            ),
            (
                &["--check", "--eval", "1"],
                "either --check or --eval can be used, not both",
                &env("--check"),
            ),
            (
                &["--debug-port=1"],
                "must be 0 or in range 1024 to 65535.",
                "must be 0 or in range 1024 to 65535.",
            ),
            (&["--loader", "./x"], "", ""),
        ];
        for (args, exec, of_env) in rows {
            let args = list(args);
            assert_eq!(parse(&args).bad.join(", "), exec, "execArgv {args:?}");
            let from = From::Env { own: false };
            assert_eq!(
                parse_from(&args, from).bad.join(", "),
                of_env,
                "NODE_OPTIONS {args:?}"
            );
        }
        let own = From::Env { own: true };
        assert_eq!(parse_from(&list(&["--title=blah"]), own).bad, list(&[]));
        let taken = parse(&list(&["--no-warnings", "-r", "x", "file", "--foo"])).taken;
        assert_eq!(taken, list(&["--no-warnings", "-r", "x"]));
        assert_eq!(
            split(r#"--a="b c" --d\e "\"f""#),
            Ok(list(&["--a=b c", r"--d\e", "\"f"]))
        );
    }

    #[test]
    fn combined_worker_options_validation() {
        assert_eq!(
            validate(
                &list(&["--tls-max-v1.2"]),
                Some("--tls-min-v1.3"),
                true,
                true,
                false,
                false,
            ),
            Err((
                "invalid execArgv flags",
                list(&["either --tls-min-v1.3 or --tls-max-v1.2 can be used, not both"]),
            ))
        );
        assert!(
            validate(
                &list(&["--no-tls-min-v1.3", "--tls-max-v1.2"]),
                Some("--tls-min-v1.3"),
                true,
                true,
                false,
                false,
            )
            .is_ok()
        );
        assert_eq!(
            validate(&list(&["--use-system-ca"]), None, true, false, false, true,),
            Err((
                "invalid execArgv flags",
                list(&["either --use-openssl-ca or --use-system-ca can be used, not both"]),
            ))
        );
        assert_eq!(
            validate(&list(&[]), None, false, true, true, true),
            Err((
                "invalid execArgv flags",
                list(&["either --use-openssl-ca or --use-system-ca can be used, not both"]),
            ))
        );
        assert!(validate(&list(&["--no-use-system-ca"]), None, true, true, true, true,).is_ok());
        assert_eq!(
            validate(
                &list(&["--no-use-system-ca"]),
                Some("--use-system-ca"),
                true,
                true,
                false,
                true,
            ),
            Err((
                "invalid NODE_OPTIONS env variable",
                list(&["either --use-openssl-ca or --use-system-ca can be used, not both"]),
            ))
        );
        // Inherited parent CLI --tls-min-v1.3 conflicts with worker env.NODE_OPTIONS=--tls-max-v1.2.
        assert_eq!(
            validate(
                &list(&["--tls-min-v1.3"]),
                Some("--tls-max-v1.2"),
                false,
                true,
                false,
                false,
            ),
            Err((
                "invalid execArgv flags",
                list(&["either --tls-min-v1.3 or --tls-max-v1.2 can be used, not both"]),
            ))
        );
    }

    #[test]
    fn of_worker_env_and_precedence() {
        let front = crate::cli::Front {
            program: "node",
            exec: ep9_vm::ExecOptions::default(),
            default_port: None,
            units: None,
            addons: false,
            extra_usage: "",
            after_run: None,
        };
        let parent = crate::cli::parse_node(
            &front,
            "node",
            &list(&["--tls-cipher-list=NEW_CIPHER", "-e", ""]),
            |_, _| None,
        )
        .expect("parse parent")
        .node;
        let pair = |k: &str, v: &str| (k.to_owned(), v.to_owned());

        // NODE_USE_SYSTEM_CA=1 turns on --use-system-ca; --no-use-system-ca overrides it.
        let w1 = parent.of_worker(&[], &[pair("NODE_USE_SYSTEM_CA", "1")]);
        assert!(w1.on("--use-system-ca"));
        let w2 = parent.of_worker(
            &list(&["--no-use-system-ca"]),
            &[pair("NODE_USE_SYSTEM_CA", "1")],
        );
        assert!(!w2.on("--use-system-ca"));

        // NODE_OPTIONS without execArgv takes effect (--no-warnings, --tls-min-v1.3).
        let w3 = parent.of_worker(&[], &[pair("NODE_OPTIONS", "--no-warnings --tls-min-v1.3")]);
        assert!(!w3.on("--warnings"));
        assert!(w3.on("--tls-min-v1.3"));

        // Inherited NODE_OPTIONS does not overwrite parent's explicit per-process CLI flag.
        let w4 = parent.of_worker(&[], &[pair("NODE_OPTIONS", "--tls-cipher-list=OLD_CIPHER")]);
        assert_eq!(w4.text("--tls-cipher-list"), Some("NEW_CIPHER"));
    }
}

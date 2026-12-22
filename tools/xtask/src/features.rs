//! `cargo xtask feature-matrix` (H27, docs/plan/08-repo.md section 7): build, clippy
//! `-D warnings` and test for each feature set, one package at a time, never with
//! `--workspace` (a workspace build unifies features and would hide a jitless leak):
//!
//! | Set | Packages and flags |
//! |---|---|
//! | default (`jit`) | `-p ep9_cli` |
//! | jitless | `-p ep9_cli --no-default-features` |
//! | aot | `-p ep9_unit --features aot` |
//! | ep9c | `--manifest-path crates/ep9c/Cargo.toml --target-dir target` |
//!
//! `ep9c` (A1 PR-B; a1-design.md 4.2, route A2-H27Q4) is its own workspace with `aot` on by
//! default, so its set names its manifest and the root target dir (the freshness line counts
//! every untracked file under `crates` that git does not ignore; with this and the `.gitignore`
//! line, no `crates/ep9c/target/` makes the line dirty). The `aot` set stays: the `ep9c`
//! workspace does not run the `ep9_unit` tests, and the `aot`-only tests of `ep9_unit` have no
//! other CI run. 4 sets x 3 steps = 12 cells.
//!
//! Each set runs `cargo build`, `cargo clippy --all-targets -- -D warnings` and `cargo test`,
//! all with `--locked`. Every command runs even after a failure, so one run shows every broken
//! cell; the summary lists PASS or FAIL per cell. Exit 0 when all pass, 1 when any fails, 2 on
//! a usage error or when cargo cannot start.
//!
//! CI runs this as several jobs for each target ([`SLOW_TEST`]): `--slow only` runs the one long
//! test of `ep9_cli` and `--slow skip` runs all the rest. libtest reads the same text as the name
//! to run and as the name to skip, so the two forms together run each test of a set once, a new
//! test too. The rule `matrix` of .github/scripts/ci-guard.mjs checks that the rows of ci.yml
//! hold every set in both forms.

use std::ffi::OsString;
use std::process::Command;

const USAGE: &str = "\
usage: cargo xtask feature-matrix [options]
  --set NAME        default, jitless, aot or ep9c; repeat for more (default: all four)
  --step NAME       build, clippy or test; repeat for more (default: all three)
  --slow skip|only  skip: leave the long GC-stress test of ep9_cli out of the test step;
                    only: run just that test (sets default and jitless, no build or clippy step)
  --target TRIPLE   pass --target to every command (a cross target allows build and clippy
                    only, since its tests cannot run here)
  --dry-run         print the commands, run nothing";

/// The feature sets: name and the package flags (`ep9c`: its own workspace, built into the root
/// target dir).
pub(crate) const SETS: [(&str, &[&str]); 4] = [
    ("default", &["-p", "ep9_cli"]),
    ("jitless", &["-p", "ep9_cli", "--no-default-features"]),
    ("aot", &["-p", "ep9_unit", "--features", "aot"]),
    (
        "ep9c",
        &[
            "--manifest-path",
            "crates/ep9c/Cargo.toml",
            "--target-dir",
            "target",
        ],
    ),
];

/// The sets that build `ep9_cli`: their test step has the [`SLOW_TEST`].
const SLOW_SETS: [&str; 2] = ["default", "jitless"];

/// The one long test of `ep9_cli` (tests/e2e.rs): every e2e program under `--gc-stress` in an
/// engine at opt-level 0. It takes 11 to 21 min on a 4-CPU runner, 3 of 4 minutes of its set.
const SLOW_TEST: &str = "programs_pass_under_gc_stress";

/// `--slow`: which part of the test step runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slow {
    Skip,
    Only,
}

/// The steps, in run order.
pub(crate) const STEPS: [&str; 3] = ["build", "clippy", "test"];

#[derive(Debug)]
struct Opts {
    sets: Vec<&'static str>,
    steps: Vec<&'static str>,
    target: Option<String>,
    slow: Option<Slow>,
    dry_run: bool,
}

fn pick(all: &[&'static str], name: &str, what: &str) -> Result<&'static str, String> {
    all.iter()
        .find(|n| **n == name)
        .copied()
        .ok_or_else(|| format!("unknown {what} {name:?}\n{USAGE}"))
}

fn parse_opts(args: &[String]) -> Result<Opts, String> {
    let set_names: Vec<&'static str> = SETS.iter().map(|(n, _)| *n).collect();
    let mut o = Opts {
        sets: Vec::new(),
        steps: Vec::new(),
        target: None,
        slow: None,
        dry_run: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{a} needs a value\n{USAGE}"))
        };
        match a.as_str() {
            "--set" => add(&mut o.sets, pick(&set_names, &val()?, "set")?),
            "--step" => add(&mut o.steps, pick(&STEPS, &val()?, "step")?),
            "--target" => o.target = Some(val()?),
            "--slow" => {
                o.slow = Some(match val()?.as_str() {
                    "skip" => Slow::Skip,
                    "only" => Slow::Only,
                    v => return Err(format!("--slow is skip or only, not {v:?}\n{USAGE}")),
                });
            }
            "--dry-run" => o.dry_run = true,
            "-h" | "--help" => return Err(USAGE.into()),
            _ => return Err(format!("unknown option {a}\n{USAGE}")),
        }
    }
    if o.slow == Some(Slow::Only) {
        // No quiet change of what the caller named: a set without the test, or another step.
        if o.sets.is_empty() || o.sets.iter().any(|s| !SLOW_SETS.contains(s)) {
            return Err(format!(
                "--slow only needs --set {}\n{USAGE}",
                SLOW_SETS.join(" or --set ")
            ));
        }
        if o.steps.iter().any(|s| *s != "test") {
            return Err(format!("--slow only runs the step test only\n{USAGE}"));
        }
        o.steps = vec!["test"];
    }
    if o.sets.is_empty() {
        o.sets = set_names;
    }
    if o.steps.is_empty() {
        o.steps = STEPS.to_vec();
    }
    Ok(o)
}

/// The test filter of `--slow` for one cell: nothing for the other steps, and for the sets
/// without `ep9_cli`, which run whole.
fn slow_args(set: &str, step: &str, slow: Option<Slow>) -> &'static [&'static str] {
    match slow {
        Some(Slow::Skip) if step == "test" && SLOW_SETS.contains(&set) => {
            &["--", "--skip", SLOW_TEST]
        }
        Some(Slow::Only) if step == "test" => &["--", SLOW_TEST],
        _ => &[],
    }
}

fn add(list: &mut Vec<&'static str>, name: &'static str) {
    if !list.contains(&name) {
        list.push(name);
    }
}

/// The cargo arguments of one cell.
pub(crate) fn cargo_args(set: &str, step: &str, target: Option<&str>) -> Vec<String> {
    let flags = SETS
        .iter()
        .find(|(n, _)| *n == set)
        .map(|(_, f)| *f)
        .expect("known set");
    let mut a = vec![step.to_string(), "--locked".to_string()];
    a.extend(flags.iter().map(|s| s.to_string()));
    if let Some(t) = target {
        a.extend(["--target".to_string(), t.to_string()]);
    }
    if step == "clippy" {
        a.extend(["--all-targets", "--", "-D", "warnings"].map(String::from));
    }
    a
}

pub fn main(args: &[String]) -> Result<bool, String> {
    let o = parse_opts(args)?;
    if let Some(t) = &o.target
        && o.steps.contains(&"test")
        && *t != crate::disasm::host_triple()?
    {
        return Err(format!(
            "tests cannot run for {t} on this host; pass --step build --step clippy\n{USAGE}"
        ));
    }
    // `cargo xtask` runs under cargo, which sets CARGO to itself (the pinned toolchain).
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let mut results = Vec::new();
    for set in &o.sets {
        for step in &o.steps {
            let mut args = cargo_args(set, step, o.target.as_deref());
            args.extend(slow_args(set, step, o.slow).iter().map(|s| s.to_string()));
            println!("feature-matrix: {set} {step}: cargo {}", args.join(" "));
            if o.dry_run {
                continue;
            }
            let status = Command::new(&cargo)
                .args(&args)
                .current_dir(crate::disasm::repo_root())
                .status()
                .map_err(|e| format!("cannot run {cargo:?}: {e}"))?;
            results.push((*set, *step, status.success()));
        }
    }
    println!();
    for (set, step, ok) in &results {
        println!(
            "feature-matrix {}: {set} {step}",
            if *ok { "PASS" } else { "FAIL" }
        );
    }
    Ok(results.iter().all(|(_, _, ok)| *ok))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// The per-package rule of one cell (H27 Rules: per package, never `--workspace`). Every set
    /// but `ep9c` names its package with `-p`, as the 9 cells of the first 3 sets always did. The
    /// set `ep9c` (its own workspace of one package, H27-Q4) names one manifest, exactly
    /// `crates/ep9c/Cargo.toml` (a token that begins with `--manifest-path` or `-m` counts as
    /// one), and no token that begins with `-p` or `--package` (`-p`, `-p<pkg>`, `-p=<pkg>`,
    /// `--package`, `--package=<pkg>`). The rule does not look inside a short cluster such as
    /// `-qp <pkg>`, but the 3 `ep9c` cells (build, test, clippy) are pinned in full
    /// (`the_ep9c_set_builds_its_manifest_into_the_root_target_dir`), so any other added token
    /// fails that pin. No cell has `--workspace` or `--all`.
    fn one_package(set: &str, a: &[String]) -> bool {
        let package = if set == "ep9c" {
            let manifests = a
                .iter()
                .filter(|s| s.starts_with("--manifest-path") || s.starts_with("-m"));
            let at = a.iter().position(|s| s == "--manifest-path");
            manifests.count() == 1
                && at
                    .and_then(|i| a.get(i + 1))
                    .is_some_and(|p| p == "crates/ep9c/Cargo.toml")
                && !a
                    .iter()
                    .any(|s| s.starts_with("-p") || s.starts_with("--package"))
        } else {
            a.contains(&"-p".to_string())
        };
        package && !a.iter().any(|s| s == "--workspace" || s == "--all")
    }

    #[test]
    fn default_run_is_twelve_cells_per_package_never_workspace() {
        let o = parse_opts(&[]).unwrap();
        assert_eq!(o.sets, ["default", "jitless", "aot", "ep9c"]);
        assert_eq!(o.steps, ["build", "clippy", "test"]);
        let mut n = 0;
        for set in &o.sets {
            for step in &o.steps {
                let a = cargo_args(set, step, None);
                n += 1;
                assert_eq!(a[0], *step);
                assert!(a.contains(&"--locked".to_string()));
                assert!(one_package(set, &a), "{set} {step}: {a:?}");
            }
        }
        assert_eq!(n, 12);
    }

    /// `--manifest-path` is a one-package form only in the set `ep9c`, and only with its own
    /// manifest: the `ep9c` cell fails in another set, and in the set `ep9c` another manifest
    /// (the root one builds every member), a second manifest (a token that begins with
    /// `--manifest-path` or `-m` counts as one), a token that begins with `-p` or `--package`
    /// (`-p`, `-p<pkg>`, `-p=<pkg>`, `--package`, `--package=<pkg>`), `--workspace` or `--all`
    /// fails. The rule does not look inside a short cluster such as `-qp <pkg>`, but the 3 `ep9c`
    /// cells (build, test, clippy) are pinned in full
    /// (`the_ep9c_set_builds_its_manifest_into_the_root_target_dir`), so any other added token
    /// fails that pin.
    #[test]
    fn a_manifest_path_cell_outside_the_ep9c_set_fails() {
        let ep9c = cargo_args("ep9c", "build", None);
        assert!(one_package("ep9c", &ep9c));
        for set in ["default", "jitless", "aot"] {
            assert!(!one_package(set, &ep9c), "{set}");
        }
        let root = args(&["build", "--locked", "--manifest-path", "Cargo.toml"]);
        assert!(!one_package("ep9c", &root));
        let root_eq = args(&["build", "--locked", "--manifest-path=Cargo.toml"]);
        assert!(!one_package("ep9c", &root_eq));
        for extra in [
            "--manifest-path=Cargo.toml",
            "-m",
            "-mCargo.toml",
            "-p",
            "-pep9c",
            "-p=ep9c",
            "--package",
            "--package=ep9c",
            "--workspace",
            "--all",
        ] {
            let mut b = ep9c.clone();
            b.push(extra.to_string());
            assert!(!one_package("ep9c", &b), "{extra}");
        }
        for extra in [["--package", "ep9c"], ["-p", "ep9c"], ["-m", "Cargo.toml"]] {
            let mut b = ep9c.clone();
            b.extend(args(&extra));
            assert!(!one_package("ep9c", &b), "{extra:?}");
        }
        let ws = args(&["build", "--locked", "-p", "ep9_cli", "--workspace"]);
        assert!(!one_package("default", &ws));
    }

    /// The fourth set (A1 PR-B): the ep9c manifest, the root target dir, and no feature flag
    /// (its default features are `aot`, H27-Q1); the dry run prints those commands.
    #[test]
    fn the_ep9c_set_builds_its_manifest_into_the_root_target_dir() {
        assert_eq!(
            cargo_args("ep9c", "build", None).join(" "),
            "build --locked --manifest-path crates/ep9c/Cargo.toml --target-dir target"
        );
        assert_eq!(
            cargo_args("ep9c", "test", None).join(" "),
            "test --locked --manifest-path crates/ep9c/Cargo.toml --target-dir target"
        );
        assert_eq!(
            cargo_args("ep9c", "clippy", None).join(" "),
            "clippy --locked --manifest-path crates/ep9c/Cargo.toml --target-dir target \
             --all-targets -- -D warnings"
        );
        let o = parse_opts(&args(&["--set", "ep9c", "--dry-run"])).unwrap();
        assert_eq!(o.sets, ["ep9c"]);
        for step in STEPS {
            let a = cargo_args("ep9c", step, None);
            let at = a
                .iter()
                .position(|s| s == "--target-dir")
                .expect("--target-dir");
            assert_eq!(a[at + 1], "target");
            assert!(!a.iter().any(|s| s.starts_with("--features") || s == "-p"));
        }
        assert_eq!(main(&args(&["--set", "ep9c", "--dry-run"])), Ok(true));
    }

    #[test]
    fn the_three_sets() {
        assert_eq!(
            cargo_args("default", "build", None).join(" "),
            "build --locked -p ep9_cli"
        );
        assert_eq!(
            cargo_args("jitless", "test", None).join(" "),
            "test --locked -p ep9_cli --no-default-features"
        );
        assert_eq!(
            cargo_args("aot", "clippy", Some("x86_64-pc-windows-msvc")).join(" "),
            "clippy --locked -p ep9_unit --features aot --target x86_64-pc-windows-msvc \
             --all-targets -- -D warnings"
        );
    }

    #[test]
    fn options() {
        let o = parse_opts(&args(&[
            "--set",
            "aot",
            "--step",
            "test",
            "--set",
            "jitless",
            "--set",
            "aot",
            "--dry-run",
        ]))
        .unwrap();
        assert_eq!(o.sets, ["aot", "jitless"]);
        assert_eq!(o.steps, ["test"]);
        assert!(o.dry_run);
        assert!(parse_opts(&args(&["--set", "jit"])).is_err());
        assert!(parse_opts(&args(&["--step", "fmt"])).is_err());
        assert!(parse_opts(&args(&["--set"])).is_err());
        assert!(parse_opts(&args(&["--workspace"])).is_err());
    }

    /// `--slow skip` and `--slow only` give the same text to `--skip` and as the filter, so the
    /// two runs of a set are its tests, each once. The sets without `ep9_cli` run whole.
    #[test]
    fn the_two_slow_forms_split_the_ep9_cli_tests() {
        for set in SLOW_SETS {
            assert!(
                SETS.iter()
                    .any(|(n, f)| *n == set && f.starts_with(&["-p", "ep9_cli"]))
            );
            assert_eq!(
                slow_args(set, "test", Some(Slow::Skip)),
                ["--", "--skip", SLOW_TEST]
            );
            assert_eq!(slow_args(set, "test", Some(Slow::Only)), ["--", SLOW_TEST]);
            assert!(slow_args(set, "test", None).is_empty());
            for step in ["build", "clippy"] {
                assert!(slow_args(set, step, Some(Slow::Skip)).is_empty());
            }
        }
        for (set, flags) in SETS {
            if !SLOW_SETS.contains(&set) {
                assert!(!flags.contains(&"ep9_cli"), "{set}");
                assert!(slow_args(set, "test", Some(Slow::Skip)).is_empty());
            }
        }
        let e2e = include_str!("../../../crates/ep9_cli/tests/e2e.rs");
        assert_eq!(e2e.matches(&format!("fn {SLOW_TEST}()")).count(), 1);
    }

    #[test]
    fn slow_only_names_its_set_and_runs_the_test_step() {
        let o = parse_opts(&args(&["--slow", "only", "--set", "jitless"])).unwrap();
        assert_eq!(
            (&o.sets[..], &o.steps[..]),
            (&["jitless"][..], &["test"][..])
        );
        let o = parse_opts(&args(&["--slow", "skip"])).unwrap();
        assert_eq!((o.sets.len(), o.steps.len()), (SETS.len(), STEPS.len()));
        for bad in [
            &["--slow", "only"][..],
            &["--slow", "only", "--set", "aot"],
            &["--slow", "only", "--set", "default", "--step", "clippy"],
            &["--slow", "no"],
            &["--slow"],
        ] {
            assert!(parse_opts(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_cross_target_cannot_run_tests() {
        let e = main(&args(&[
            "--target",
            "riscv64gc-unknown-none-elf",
            "--dry-run",
        ]))
        .unwrap_err();
        assert!(e.contains("tests cannot run"), "{e}");
        let ok = main(&args(&[
            "--target",
            "riscv64gc-unknown-none-elf",
            "--step",
            "build",
            "--dry-run",
        ]));
        assert_eq!(ok, Ok(true));
    }
}

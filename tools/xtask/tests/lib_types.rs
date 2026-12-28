//! Integration tests for `cargo xtask lib-types` using a tiny compiled fake `ep9-typecheck`
//! (`tests/lib_types/fake.rs`) against self-contained temporary fixture trees (so adding new
//! TypeScript files to the live repository in later lanes does not break these tests).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

const EXE: &str = std::env::consts::EXE_SUFFIX;

fn tmp_root() -> &'static Path {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
}

fn fake_typecheck() -> &'static Path {
    static FAKE: OnceLock<PathBuf> = OnceLock::new();
    FAKE.get_or_init(|| {
        let made = tmp_root().join(format!("fake_ep9_typecheck_{}{EXE}", std::process::id()));
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let out = Command::new(rustc)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["--edition=2024", "tests/lib_types/fake.rs", "-o"])
            .arg(&made)
            .output()
            .expect("rustc starts");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stable = tmp_root().join(format!("fake_ep9_typecheck{EXE}"));
        match std::fs::rename(&made, &stable) {
            Ok(()) => stable,
            Err(_) => made,
        }
    })
}

/// Self-contained fixture repo with the 3 required startup files + `lib/host.d.ts`, isolated from
/// future TS libraries added to the real repository.
fn fixture_repo() -> &'static Path {
    static FIXTURE: OnceLock<PathBuf> = OnceLock::new();
    FIXTURE.get_or_init(|| {
        let dir = tmp_root().join(format!("lib_types_fixture_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("crates/ep9_rt/src");
        std::fs::create_dir_all(src.join("module/lib")).expect("mkdir module/lib");
        std::fs::create_dir_all(src.join("lib")).expect("mkdir lib");
        std::fs::write(src.join("tsconfig.lib.json"), "{}\n").expect("write tsconfig");
        std::fs::write(
            src.join("lib/host.d.ts"),
            "declare const EP9_RT_KEY: unique symbol;\n\
             interface Ep9Keep { readonly serveMain: (ns: object) => void; }\n\
             type Ep9Global = typeof globalThis & { readonly [EP9_RT_KEY]: Ep9Keep };\n\
             declare module \"[ep9rt entry]\" { export {}; }\n",
        )
        .expect("write host.d.ts");
        std::fs::write(
            src.join("module/lib/boot.ts"),
            "(function (s: string): Promise<object> { return import(s); })\n",
        )
        .expect("write boot.ts");
        std::fs::write(
            src.join("module/lib/entry.mts"),
            "import \"[ep9rt entry]\";\n",
        )
        .expect("write entry.mts");
        std::fs::write(
            src.join("module/lib/entry_serve.mts"),
            "import * as ns from \"[ep9rt entry]\"; \
             (globalThis as Ep9Global)[Symbol.for(\"ep9.rt\") as typeof EP9_RT_KEY].serveMain(ns);\n",
        )
        .expect("write entry_serve.mts");
        dir
    })
}

fn run_lib_types(stats: &str, stderr: &str, fake_exit: u8) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["lib-types", "--root"])
        .arg(fixture_repo())
        .arg("--typecheck")
        .arg(fake_typecheck())
        .env("FAKE_STATS", stats)
        .env("FAKE_STDERR", stderr)
        .env("FAKE_EXIT", fake_exit.to_string())
        .output()
        .expect("xtask runs")
}

fn clean_stats_for_start_files() -> &'static str {
    r#"{
      "tsrs": "0000000000000000000000000000000000000000",
      "files": [
        {"path":"lib/host.d.ts","has_type_errors":false,"value_nodes":0,"any":0,"unknown":0,"error":0,"dynamic_access":0,"own_class_receiver":0,"records":0,"merged":0,"panics":0},
        {"path":"module/lib/boot.ts","has_type_errors":false,"value_nodes":2,"any":0,"unknown":0,"error":0,"dynamic_access":0,"own_class_receiver":0,"records":3,"merged":0,"panics":0},
        {"path":"module/lib/entry.mts","has_type_errors":false,"value_nodes":0,"any":0,"unknown":0,"error":0,"dynamic_access":0,"own_class_receiver":0,"records":0,"merged":0,"panics":0},
        {"path":"module/lib/entry_serve.mts","has_type_errors":false,"value_nodes":9,"any":0,"unknown":0,"error":0,"dynamic_access":2,"own_class_receiver":0,"records":13,"merged":0,"panics":0}
      ]
    }"#
}

#[test]
fn clean_run_exits_zero() {
    let out = run_lib_types(clean_stats_for_start_files(), "", 0);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout={stdout}\nstderr={stderr}"
    );
    assert!(stdout.contains("lib-types: ok"), "{stdout}");
    assert!(stdout.contains("0 type errors, 0/11 any"), "{stdout}");
}

#[test]
fn type_error_exits_one_and_surfaces_diagnostic() {
    let bad = clean_stats_for_start_files().replacen(
        r#""path":"module/lib/boot.ts","has_type_errors":false"#,
        r#""path":"module/lib/boot.ts","has_type_errors":true"#,
        1,
    );
    let out = run_lib_types(
        &bad,
        "ep9-typecheck: TS2322 module/lib/boot.ts: bad type\n",
        0,
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("TS2322 module/lib/boot.ts"), "{stderr}");
    assert!(
        stderr.contains("lib-types: FAIL module/lib/boot.ts: has type errors"),
        "{stderr}"
    );
}

#[test]
fn nonzero_any_share_exits_one() {
    let bad = clean_stats_for_start_files().replacen(
        r#""path":"module/lib/boot.ts","has_type_errors":false,"value_nodes":2,"any":0"#,
        r#""path":"module/lib/boot.ts","has_type_errors":false,"value_nodes":2,"any":1"#,
        1,
    );
    let out = run_lib_types(&bad, "", 0);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("any share > 0 (1/2 value nodes"),
        "{stderr}"
    );
}

#[test]
fn missing_lib_file_from_stats_exits_one() {
    let partial = r#"{
      "tsrs": "0000000000000000000000000000000000000000",
      "files": [
        {"path":"module/lib/boot.ts","has_type_errors":false,"value_nodes":2,"any":0,"unknown":0,"error":0,"panics":0}
      ]
    }"#;
    let out = run_lib_types(partial, "", 0);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("module/lib/entry.mts: missing"), "{stderr}");
    assert!(
        stderr.contains("module/lib/entry_serve.mts: missing"),
        "{stderr}"
    );
}

#[test]
fn missing_or_failing_typecheck_binary_exits_two() {
    let missing = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["lib-types", "--root"])
        .arg(fixture_repo())
        .arg("--typecheck")
        .arg(tmp_root().join("no_such_ep9_typecheck_bin"))
        .output()
        .expect("xtask runs");
    assert_eq!(missing.status.code(), Some(2));

    let failed = run_lib_types("", "ep9-typecheck: no config\n", 1);
    assert_eq!(failed.status.code(), Some(2));
}

#[test]
fn missing_required_startup_file_exits_one() {
    let dir = tmp_root().join(format!("missing_start_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let src = dir.join("crates/ep9_rt/src");
    std::fs::create_dir_all(src.join("module/lib")).expect("mkdir module/lib");
    std::fs::create_dir_all(src.join("lib")).expect("mkdir lib");
    std::fs::write(src.join("tsconfig.lib.json"), "{}\n").expect("write tsconfig");
    std::fs::write(src.join("lib/host.d.ts"), "").expect("write host.d.ts");
    std::fs::write(
        src.join("module/lib/boot.ts"),
        "(function (s: string): Promise<object> { return import(s); })\n",
    )
    .expect("write boot.ts");
    std::fs::write(src.join("module/lib/entry_serve.mts"), "export {};\n")
        .expect("write entry_serve.mts");
    // Deliberately omit `module/lib/entry.mts`.
    let stats = r#"{
      "tsrs": "0000000000000000000000000000000000000000",
      "files": [
        {"path":"lib/host.d.ts","has_type_errors":false,"value_nodes":0,"any":0,"unknown":0,"error":0,"panics":0},
        {"path":"module/lib/boot.ts","has_type_errors":false,"value_nodes":2,"any":0,"unknown":0,"error":0,"panics":0},
        {"path":"module/lib/entry_serve.mts","has_type_errors":false,"value_nodes":0,"any":0,"unknown":0,"error":0,"panics":0}
      ]
    }"#;
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["lib-types", "--root"])
        .arg(&dir)
        .arg("--typecheck")
        .arg(fake_typecheck())
        .env("FAKE_STATS", stats)
        .env("FAKE_EXIT", "0")
        .output()
        .expect("xtask runs");
    let _ = std::fs::remove_dir_all(&dir);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("module/lib/entry.mts: required startup TypeScript file is missing"),
        "{stderr}"
    );
}

#[test]
fn explicit_any_casts_fail_even_when_oracle_stats_report_zero_any() {
    for (tag, source) in [
        (
            "as_any",
            "export function bad(s: string): number { return s as any; }\n",
        ),
        (
            "nbsp_as_any",
            "export function bad(s: string): number { return s as\u{00A0}any; }\n",
        ),
        (
            "cond_any",
            "export function bad(s: string): number { return s as (string extends string ? any : never); }\n",
        ),
        ("rest_tuple_any", "export type Args = [string, ...any[]];\n"),
    ] {
        let dir = tmp_root().join(format!("any_cast_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("module/lib")).expect("mkdir");
        std::fs::write(dir.join("tsconfig.json"), "{}\n").expect("write tsconfig");
        std::fs::write(dir.join("module/lib/cast.ts"), source).expect("write cast.ts");
        // Mirrors real ep9-typecheck output where `AsExpression` is omitted from R13 `VALUE_KINDS`.
        let stats = r#"{
          "tsrs": "0000000000000000000000000000000000000000",
          "files": [
            {"path":"module/lib/cast.ts","has_type_errors":false,"value_nodes":1,"any":0,"unknown":0,"error":0,"panics":0}
          ]
        }"#;
        let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["lib-types", "--tsconfig"])
            .arg(dir.join("tsconfig.json"))
            .arg("--typecheck")
            .arg(fake_typecheck())
            .env("FAKE_STATS", stats)
            .env("FAKE_EXIT", "0")
            .output()
            .expect("xtask runs");
        let _ = std::fs::remove_dir_all(&dir);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{tag}: {stderr}");
        assert!(
            stderr.contains("explicit `any` type or cast is forbidden"),
            "{tag}: {stderr}"
        );
    }
}

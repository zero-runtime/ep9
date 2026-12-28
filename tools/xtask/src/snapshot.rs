//! `cargo xtask snapshot [cargo build flags]`: the program with its startup snapshot inside
//! (`ep9_vm::Snapshot`), in 2 builds of `ep9`:
//!
//! ```text
//! cargo build -p ep9_cli --bin ep9 <flags>    EP9_SNAPSHOT_FILE is empty: no snapshot inside
//! ep9 snapshot build <target>/startup.snapshot
//! ep9 snapshot build <a second file>          the same bytes, or the task fails
//! cargo build ... again                       EP9_SNAPSHOT_FILE names the file (ep9_cli/build.rs)
//! ep9 snapshot check                          the bytes inside are what this program makes
//! ```
//!
//! The program must run on this host, so there is no build for another target. A plain
//! `cargo build` gives a program with no snapshot, which makes its realms itself.

use std::path::{Path, PathBuf};
use std::process::Command;

/// One build of `ep9` with `EP9_SNAPSHOT_FILE=<snapshot>`; the path of the program.
fn build(flags: &[String], snapshot: &Path) -> Result<PathBuf, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut cmd = Command::new(cargo);
    cmd.args(["build", "-p", "ep9_cli", "--bin", "ep9"])
        .args(["--message-format=json-render-diagnostics"])
        .args(flags)
        .env("EP9_SNAPSHOT_FILE", snapshot)
        .stderr(std::process::Stdio::inherit());
    let out = cmd.output().map_err(|e| format!("cargo build: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo build: {}", out.status));
    }
    program(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| "cargo named no program".into())
}

/// The program in the JSON lines of cargo: the last `"executable"` that is a path.
fn program(json: &str) -> Option<PathBuf> {
    let key = "\"executable\":\"";
    let line = json.lines().rfind(|l| l.contains(key))?;
    let rest = &line[line.find(key)? + key.len()..];
    let path = &rest[..rest.find('"')?];
    Some(PathBuf::from(path.replace("\\\\", "\\")))
}

fn ep9(program: &Path, args: &[&std::ffi::OsStr]) -> Result<bool, String> {
    let status = Command::new(program).arg("snapshot").args(args).status();
    let status = status.map_err(|e| format!("{}: {e}", program.display()))?;
    Ok(status.success())
}

pub fn main(args: &[String]) -> Result<bool, String> {
    if args
        .iter()
        .any(|a| a == "--target" || a.starts_with("--target="))
    {
        return Err("the program must run on this host: no --target".into());
    }
    let first = build(args, Path::new(""))?;
    let dir = first.parent().ok_or("a program with no folder")?;
    let (file, again) = (dir.join("startup.snapshot"), dir.join("startup-2.snapshot"));
    for f in [&file, &again] {
        if !ep9(&first, &["build".as_ref(), f.as_os_str()])? {
            return Ok(false);
        }
    }
    let read = |f: &Path| std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()));
    let bytes = read(&file)?;
    if bytes != read(&again)? {
        eprintln!("xtask snapshot: two runs of one program gave different snapshots");
        return Ok(false);
    }
    let _ = std::fs::remove_file(&again);
    let second = build(args, &file)?;
    if !ep9(&second, &["check".as_ref()])? {
        return Ok(false);
    }
    println!("{}: {} bytes of snapshot", second.display(), bytes.len());
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_the_last_executable() {
        let json = r#"{"reason":"compiler-artifact","executable":null}
{"reason":"compiler-artifact","executable":"/t/debug/ep9","fresh":false}
{"reason":"build-finished","success":true}"#;
        assert_eq!(program(json), Some("/t/debug/ep9".into()));
        let windows = r#"{"executable":"D:\\a\\ep9.exe"}"#;
        assert_eq!(program(windows), Some(r"D:\a\ep9.exe".into()));
        assert_eq!(program(r#"{"executable":null}"#), None);
    }
}

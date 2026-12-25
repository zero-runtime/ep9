//! The limit of open files of a program: `ep9` raises the soft limit to the hard one at its start, as
//! node does (`ep9_platform::raise_open_file_limit`). `sh` starts each program with the limits of a
//! usual shell: 256 on macOS, 1,024 on Linux.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::Command;

/// Runs `ep9 run` on the program `src` after the `ulimit` commands `limits`; stdout.
fn run(name: &str, limits: &str, src: &str) -> String {
    let file = std::env::temp_dir().join(format!("ep9_{name}_{}.js", std::process::id()));
    std::fs::write(&file, src).expect("a program in the folder for temporary files");
    let out = Command::new("sh")
        .args(["-c", &format!("{limits} && exec \"$0\" run \"$1\"")])
        .arg(env!("CARGO_BIN_EXE_ep9"))
        .arg(&file)
        .env_remove("EP9_RT_TRACE")
        .output()
        .expect("sh starts");
    let _ = std::fs::remove_file(&file);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{name}: {:?} {stderr}", out.status);
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// 2,000 callbacks and 2,000 promises that read a file, all begun at once: the counts of those that
/// ended with the text, with EMFILE and with another error.
const READS: &str = "\
    const fs = require('fs');\n\
    const n = 2000, size = fs.statSync(__filename).size;\n\
    let ok = 0, full = 0, other = 0;\n\
    const end = (e, v) => {\n\
      if (!e && v.length === size) ok++; else if (e?.code === 'EMFILE') full++; else other++;\n\
      if (ok + full + other === 2 * n) console.log(ok, full, other, fs.readFileSync(__filename).length === size);\n\
    };\n\
    for (let i = 0; i < n; i++) fs.readFile(__filename, end);\n\
    for (let i = 0; i < n; i++) fs.promises.readFile(__filename, 'utf8').then((v) => end(null, v), end);\n";

#[test]
fn many_reads_at_once() {
    assert_eq!(run("reads", "ulimit -Sn 256", READS), "4000 0 0 true");
}

/// At the hard limit the rest gets EMFILE, as in node: no callback is lost, and later reads work.
#[test]
fn the_hard_limit_gives_an_error() {
    let out = run("hard", "ulimit -n 256", READS);
    let counts: Vec<&str> = out.split(' ').collect();
    let [ok, full, "0", "true"] = counts[..] else {
        panic!("{out}");
    };
    let (ok, full): (usize, usize) = (ok.parse().expect("a count"), full.parse().expect("a count"));
    assert!(ok > 100 && full > 100 && ok + full == 4000, "{out}");
}

/// A removal holds one open file for each level.
#[test]
fn a_deep_folder_goes_away() {
    let dir: PathBuf = std::env::temp_dir().join(format!("ep9_deep_{}", std::process::id()));
    let src = format!(
        "const fs = require('fs'); const dir = {:?};\n\
         fs.mkdirSync(dir + '/d'.repeat(300), {{ recursive: true }});\n\
         fs.rmSync(dir, {{ recursive: true }}); console.log(fs.existsSync(dir));\n",
        dir.to_str().expect("UTF-8")
    );
    assert_eq!(run("deep", "ulimit -Sn 256", &src), "false");
}

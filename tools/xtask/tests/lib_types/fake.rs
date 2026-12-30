//! Minimal fake `ep9-typecheck` binary for `tools/xtask/tests/lib_types.rs` (cross-platform).
//! Reads `<tsconfig> --out <out.ep9h> --stats <stats.json>`, writes `FAKE_STATS` to `--stats`,
//! prints `FAKE_STDERR` to stderr, and exits with `FAKE_EXIT` (default 0).

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut out = None;
    let mut stats = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out = it.next().cloned(),
            "--stats" => stats = it.next().cloned(),
            _ => {}
        }
    }
    if let Ok(err) = std::env::var("FAKE_STDERR")
        && !err.is_empty()
    {
        eprint!("{err}");
    }
    let code: u8 = std::env::var("FAKE_EXIT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if code != 0 {
        return ExitCode::from(code);
    }
    if let Some(p) = out {
        std::fs::write(&p, b"EP9H0001").expect("write fake .ep9h");
    }
    if let Some(p) = stats {
        let text = std::env::var("FAKE_STATS").unwrap_or_else(|_| r#"{"tsrs":"fake","files":[]}"#.into());
        std::fs::write(&p, text).expect("write fake stats");
    }
    ExitCode::SUCCESS
}

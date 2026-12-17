//! `ep9 run <file>`: the runtime `ep9_rt` in the `ep9` binary (H40 stage 6).
//!
//! The command line is the one of the dev binary `ep9rt`: both call [`ep9_rt::cli`]. The only
//! difference is the default port: an ES module file whose default export has a `fetch` function
//! is served on 127.0.0.1 at `--port`, else at the env var `PORT`, else at 3000 (R40 MD-8). Any
//! other program is a plain run.

use std::ffi::OsStr;
use std::process::ExitCode;

use ep9_rt::cli::{self, Front};
use ep9_vm::ExecOptions;

/// The port with no `--port` and no `PORT`.
const PORT: u16 = 3000;

/// How the program executes. `ep9_rt` reads no mode name (H40 rule 6): this is the one place that
/// picks the options of `ep9 run`.
fn exec_options() -> ExecOptions {
    ExecOptions::default()
}

/// The port of a run with no `--port`; `env` is the env var `PORT`. ASCII white space at its ends
/// does not count (cmd.exe keeps the space of `set PORT=8080 && ep9 run app.mjs`; node takes it
/// too). A value that is not a whole number from 0 to 65535 counts as not set, so a `PORT` for
/// another program stops no run.
fn default_port(env: Option<&OsStr>) -> u16 {
    env.and_then(OsStr::to_str)
        .map(str::trim_ascii)
        .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(PORT)
}

/// `ep9 run <argv>`. A program that ran ends the process ([`cli::main`]).
pub fn main(argv: &[String]) -> ExitCode {
    let front = Front {
        program: "ep9 run",
        exec: exec_options(),
        default_port: Some(default_port(std::env::var_os("PORT").as_deref())),
        units: Some(crate::units::open_folder),
    };
    cli::main(&front, argv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_port() {
        assert_eq!(default_port(None), 3000);
        for bad in [
            "", " ", "x", "8080x", "80 80", "65536", "+1", "-1", "1.5", "0x50",
        ] {
            assert_eq!(default_port(Some(OsStr::new(bad))), 3000, "{bad:?}");
        }
        for (v, want) in [
            ("0", 0),
            ("8080", 8080),
            ("65535", 65535),
            ("8080 ", 8080),
            (" 0\r\n", 0),
        ] {
            assert_eq!(default_port(Some(OsStr::new(v))), want, "{v:?}");
        }
    }
}

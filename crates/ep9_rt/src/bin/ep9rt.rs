#![forbid(unsafe_code)]
//! `ep9rt`: the dev binary of `ep9_rt`, the command line of [`ep9_rt::cli`] with no default port.
//! `ep9 run` (`crates/ep9_cli/src/runtime.rs`) is the same front in the `ep9` binary.

use std::process::ExitCode;

use ep9_rt::cli::{self, Front};
use ep9_vm::ExecOptions;

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let front = Front {
        program: "ep9rt",
        exec: ExecOptions::default(),
        default_port: None,
        units: None,
        addons: false,
        extra_usage: "",
        after_run: None,
    };
    cli::main(&front, &argv)
}

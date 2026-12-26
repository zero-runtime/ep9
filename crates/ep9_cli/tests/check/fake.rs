//! A type checker for `tests/check.rs`, which compiles this file with rustc. It says what it got and writes
//! `a.js` beside `a.ts` as tsrs does; then its last argument says what it does.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

#[cfg(unix)]
unsafe extern "C" {
    fn raise(signal: i32) -> i32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetConsoleCtrlHandler(handler: Option<extern "system" fn(u32) -> i32>, add: i32) -> i32;
}

/// Takes its time after a Ctrl-Break, then ends the program with 7.
#[cfg(windows)]
extern "system" fn slow_end(_event: u32) -> i32 {
    std::thread::sleep(Duration::from_millis(700));
    println!("the end");
    std::process::exit(7)
}

/// As tsrs reads `--noEmit [true | false]`: the last one counts.
fn no_emit(args: &[OsString]) -> bool {
    let mut no_emit = false;
    for (n, arg) in args.iter().enumerate() {
        if arg.to_string_lossy().trim_start_matches('-').to_lowercase() == "noemit" {
            no_emit = args.get(n + 1).is_none_or(|value| value != "false");
        }
    }
    no_emit
}

fn wait() -> ! {
    println!("ready {}", std::process::id());
    std::io::stdout().flush().unwrap();
    std::thread::sleep(Duration::from_secs(90));
    println!("nobody ended this program");
    std::process::exit(1)
}

fn main() {
    let mut args = std::env::args_os();
    println!("program {:?}", args.next().unwrap());
    println!("folder {:?}", std::env::current_dir().unwrap());
    let args: Vec<_> = args.collect();
    for arg in &args {
        println!("argument {arg:?}");
    }
    if !no_emit(&args) && Path::new("a.ts").exists() {
        std::fs::write("a.js", "made by tsrs").unwrap();
    }
    let last = args.last().and_then(|a| a.to_str()).unwrap_or("");
    let (what, number) = last.split_once('=').unwrap_or((last, "0"));
    let number: i64 = number.parse().unwrap_or(0);
    match what {
        "--status" => std::process::exit(number as i32),
        "--copy" => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text).unwrap();
            print!("stdin {text}");
            eprintln!("this is stderr");
        }
        "--wait" => wait(),
        // SAFETY: a call with a number, in a program with one thread.
        #[cfg(unix)]
        "--raise" => unsafe {
            raise(number as i32);
        },
        #[cfg(windows)]
        "--slow-end" => {
            // SAFETY: the handler is a function of this program.
            unsafe { SetConsoleCtrlHandler(Some(slow_end), 1) };
            wait()
        }
        _ => {}
    }
}

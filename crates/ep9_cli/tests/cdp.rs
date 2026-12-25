//! M4 exit 5: `ep9 --inspect` and `ep9 --inspect-brk` with the clients of node. The scripted sessions
//! of `tools/cdp` must give the transcripts of node 24.22.1, in T0 and with every function in T1
//! (`--force-tier=baseline`), and `node inspect` must work as with node. node: `EP9_NODE` or `node` on
//! PATH; no node: the tests print "skip".

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

const EP9: &str = env!("CARGO_BIN_EXE_ep9");
#[cfg(feature = "jit")]
const T1: &str = "--force-tier=baseline";

fn node() -> Option<String> {
    let node = std::env::var("EP9_NODE").unwrap_or_else(|_| "node".into());
    if Command::new(&node).arg("--version").output().is_err() {
        eprintln!("skip: node is not installed (set EP9_NODE to its path)");
        return None;
    }
    Some(node)
}

fn repo() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Runs scripts of `tools/cdp` against ep9 with `flags`.
fn sessions(flags: &str, variant: Option<&str>, scripts: &[&str]) {
    let Some(node) = node() else { return };
    let mut c = Command::new(node);
    c.current_dir(repo()).args(["tools/cdp/cdp.mjs", "run"]);
    c.args(["--launch", &format!("{EP9} {flags} {{target}}")]);
    if let Some(v) = variant {
        c.args(["--variant", v]);
    }
    c.args(
        scripts
            .iter()
            .map(|s| format!("tools/cdp/scripts/{s}.json")),
    );
    let out = c.output().expect("run node");
    let text = String::from_utf8_lossy(&out.stdout);
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{flags}\n{text}\n{errors}");
    assert_eq!(text.matches("PASS ").count(), scripts.len(), "{text}");
}

/// No `--variant`: these transcripts are those of node, also the writes of `r18-local-write`.
const EXIT_5: [&str; 3] = ["session", "r18-local-write", "r18-interrupt-eval"];

#[test]
fn the_sessions_of_exit_5() {
    sessions("--inspect-brk=0", None, &EXIT_5);
}

#[test]
#[cfg(feature = "jit")]
fn the_sessions_of_exit_5_in_t1() {
    sessions(&format!("{T1} --inspect-brk=0"), None, &EXIT_5);
}

#[test]
fn a_client_that_comes_in_a_running_loop() {
    sessions("--inspect=0", Some("written"), &["attach-running"]);
}

#[test]
#[cfg(feature = "jit")]
fn a_client_that_comes_in_a_running_loop_in_t1() {
    let flags = format!("{T1} --inspect=0");
    sessions(&flags, Some("written"), &["attach-running"]);
}

/// An answer and a pause within 1 s each while the program is in builtins or their callbacks.
#[test]
fn a_client_of_a_program_that_is_busy_in_builtins() {
    sessions("--inspect=0", None, &["busy-builtins"]);
}

#[test]
#[cfg(feature = "jit")]
fn a_client_of_a_program_that_is_busy_in_builtins_in_t1() {
    for flag in ["--tier=baseline", T1] {
        sessions(&format!("{flag} --inspect=0"), None, &["busy-builtins"]);
    }
}

/// A child that does not outlive its test.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `node inspect HOST:PORT` with its terminal.
struct Client {
    child: Running,
    output: Receiver<Vec<u8>>,
}

impl Client {
    /// What it writes up to a prompt after `text`.
    fn until(&self, text: &str) -> String {
        const PROMPT: &str = "debug> ";
        let mut all = String::new();
        loop {
            // (the client writes control characters around its prompt)
            all.retain(|c| c != '\u{8}');
            if let Some((_, rest)) = all.split_once(text)
                && rest.trim_end_matches(' ').ends_with(PROMPT.trim_end())
            {
                return all;
            }
            match self.output.recv_timeout(Duration::from_secs(60)) {
                Ok(bytes) => all.push_str(&String::from_utf8_lossy(&bytes)),
                Err(e) => panic!("no {text:?} ({e}) in:\n{all}"),
            }
        }
    }

    fn ask(&mut self, command: &str, answer: &str) -> String {
        let to = self.child.0.stdin.as_mut().unwrap();
        writeln!(to, "{command}").unwrap();
        self.until(answer)
    }
}

fn inspect_client(flags: &[&str]) {
    let Some(node) = node() else { return };
    let target = repo().join("tools/cdp/fixtures/session.js");
    let mut ep9 = Running(
        Command::new(EP9)
            .args(flags)
            .arg("--inspect-brk=0")
            .arg(target)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run ep9"),
    );
    let mut errors = BufReader::new(ep9.0.stderr.take().unwrap());
    let mut line = String::new();
    errors.read_line(&mut line).unwrap();
    let address = line
        .strip_prefix("Debugger listening on ws://")
        .and_then(|l| l.split_once('/'))
        .unwrap_or_else(|| panic!("{line}"))
        .0;

    let mut child = Running(
        Command::new(node)
            .args(["inspect", address])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("run node inspect"),
    );
    let mut stdout = child.0.stdout.take().unwrap();
    let (to, output) = channel();
    std::thread::spawn(move || {
        let mut buffer = [0; 4096];
        while let Ok(n) = stdout.read(&mut buffer)
            && n > 0
            && to.send(buffer[..n].to_vec()).is_ok()
        {}
    });
    let mut c = Client { child, output };
    let start = c.until("Break on start in ");
    assert!(
        start.contains(r#">12 console.log("result", outer(1));"#),
        "{start}"
    );
    c.ask("sb(8)", "> 8   let y = 0;");
    c.ask("cont", "break in ");
    let frames = c.ask("backtrace", "#1 (anonymous)");
    assert!(frames.contains("#0 outer "), "{frames}");
    c.ask("exec('x + 1')", "2\n");
    c.ask(
        "exec('({ a: [1, 2], m: new Map() })')",
        "{ a: Array(2), m: Map(0) }",
    );
    c.ask("next", "> 9   y = add(x, 2);");
    c.ask("step", "> 3   const sum = a + b;");
    c.ask("exec('[a, b]')", "[ 1, 2 ]");
    c.ask("out", ">10   return x + y;");
    let to = c.child.0.stdin.as_mut().unwrap();
    writeln!(to, "cont").unwrap();
    // The program ended, and waits for the client.
    let mut lines = errors.lines().map(|l| l.unwrap());
    assert_eq!(lines.next().unwrap(), "Debugger attached.");
    assert_eq!(
        lines.next().unwrap(),
        "Waiting for the debugger to disconnect..."
    );
    writeln!(to, ".exit").unwrap();
    assert!(ep9.0.wait().unwrap().success());
    let mut out = String::new();
    let stdout = ep9.0.stdout.as_mut().unwrap();
    stdout.read_to_string(&mut out).unwrap();
    assert_eq!(out, "result 4\n");
}

#[test]
fn the_inspect_client_of_node() {
    inspect_client(&[]);
}

#[test]
#[cfg(feature = "jit")]
fn the_inspect_client_of_node_in_t1() {
    inspect_client(&[T1]);
}

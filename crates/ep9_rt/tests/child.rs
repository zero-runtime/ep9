//! node:child_process from outside: `terminate()` ends a blocking call that waits for a child, what a
//! child gets from the parent of the program, a child that ignores its signal or is stopped, what is
//! written when the program ends, and what stays open after a child.

use std::process::{Command, Stdio as Pipe};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use ep9_rt::{Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

/// Runs `code` as `-e` code on a thread, and terminates its isolate 100 ms after the output starts with
/// "wait". Gives the exit status, the output and the time from the termination to the end.
fn terminated(code: String) -> (u8, String, Duration) {
    let (to, from) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let buf = Arc::new(Mutex::new(Vec::new()));
            let mut rt = Runtime::new(RuntimeOptions {
                entry: Entry::Eval {
                    code,
                    kind: EntryKind::Auto,
                },
                stdio: Stdio::Capture(Arc::clone(&buf)),
                ..RuntimeOptions::default()
            })
            .unwrap();
            let handle = rt.isolate().terminate_handle();
            let seen = Arc::clone(&buf);
            let other = std::thread::spawn(move || {
                let start = Instant::now();
                while !seen.lock().unwrap().starts_with(b"wait")
                    && start.elapsed() < Duration::from_secs(30)
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                std::thread::sleep(Duration::from_millis(100));
                handle.terminate();
                Instant::now()
            });
            let status = rt.run_main();
            let end = Instant::now();
            let took = end.saturating_duration_since(other.join().unwrap());
            let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
            let _ = to.send((status, out, took));
        })
        .unwrap();
    from.recv_timeout(Duration::from_secs(60))
        .expect("the run ends")
}

/// The child would run without an end; in the second form it also writes without an end.
#[test]
fn a_termination_ends_a_blocking_call_and_its_child() {
    let bin = env!("CARGO_BIN_EXE_ep9rt");
    for child in [
        "setInterval(() => {}, 1000)",
        "for (;;) console.log('more')",
    ] {
        let (status, out, took) = terminated(format!(
            "const {{ spawnSync }} = require('node:child_process');\n\
             print('wait');\n\
             try {{ spawnSync({bin:?}, ['-e', {child:?}], {{ maxBuffer: Infinity }}); print('after'); }}\n\
             catch (e) {{ print('caught', e); }} finally {{ print('finally'); }}\n"
        ));
        // No line after the call, no catch, no finally.
        assert_eq!(
            (status, out.trim_end()),
            (1, "wait\nUncaught execution terminated")
        );
        assert!(took < Duration::from_secs(10), "{took:?}");
    }
}

/// The output of a program ends with the program: a child that it leaves behind does not hold the pipe.
#[test]
fn a_child_left_behind_holds_no_pipe_of_the_parent() {
    let start = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
        .args(["-e", "const { spawn } = require('child_process');\n\
             spawn(process.execPath, ['-e', 'setTimeout(() => {}, 60000)'], { detached: true, stdio: 'ignore' }).unref();\n\
             console.log('left');"])
        .stdin(Pipe::null())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim_end(),
        "left",
        "{out:?}"
    );
    assert!(
        start.elapsed() < Duration::from_secs(45),
        "{:?}",
        start.elapsed()
    );
}

/// A descriptor that the parent of the program left open is not open in a child of the program.
#[cfg(unix)]
#[test]
fn a_child_gets_no_descriptor_of_the_parent() {
    let code = "const { spawnSync, spawn } = require('child_process');\n\
        const test = ['-c', 'for i in 5 8; do test -e /dev/fd/$i && echo open $i; done; echo end'];\n\
        console.log(spawnSync('sh', test).stdout.toString().trim());\n\
        spawn('sh', test).stdout.on('data', (d) => console.log(d.toString().trim()));";
    let out = Command::new("/bin/sh")
        .args(["-c", "exec \"$0\" -e \"$1\" 5</dev/null 8</dev/null"])
        .args([env!("CARGO_BIN_EXE_ep9rt"), code])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "end\nend\n",
        "{out:?}"
    );
}

/// What the program itself has open is not open in its child: here a read of stdin that waits, a write to
/// stderr that waits, a file, a message port, and the pipes of another child.
#[cfg(unix)]
#[test]
fn a_child_gets_no_descriptor_of_the_program() {
    let code = "const { spawnSync, spawn } = require('child_process');\n\
        const { port1 } = new MessageChannel();\n\
        port1.on('message', () => {});\n\
        const fd = require('fs').openSync(process.execPath);\n\
        process.stdin.on('data', () => {});\n\
        process.stderr.write('x'.repeat(300000));\n\
        const other = spawn('cat');\n\
        const test = ['-c', 'i=3; while [ $i -lt 40 ]; do test -e /dev/fd/$i && echo open $i; i=$((i+1)); done; echo end'];\n\
        console.log(spawnSync('sh', test).stdout.toString().trim());\n\
        spawn('sh', test).stdout.on('data', (d) => { console.log(d.toString().trim(), fd > 2); process.exit(0); });";
    let mut child = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
        .args(["-e", code])
        .stdin(Pipe::piped())
        .stdout(Pipe::piped())
        .stderr(Pipe::piped())
        .spawn()
        .unwrap();
    // (stdin stays open until the end: the read waits)
    let stdin = child.stdin.take();
    let mut first = [0; 4];
    let mut out = child.stdout.take().unwrap();
    std::io::Read::read_exact(&mut out, &mut first).unwrap();
    let rest = child.wait_with_output().unwrap();
    drop(stdin);
    let mut text = String::from_utf8_lossy(&first).into_owned();
    std::io::Read::read_to_string(&mut out, &mut text).unwrap();
    assert_eq!(text, "end\nend true\n");
    assert_eq!(rest.stderr.len(), 300_000);
}

/// A child that ignores the signal of a blocking call ends at its next output, as in node: the pipes
/// close with the signal. Without that the call would wait for the end of the child (status 5).
#[cfg(unix)]
#[test]
fn a_child_that_ignores_the_signal_loses_its_pipe() {
    let code = "const { spawnSync } = require('child_process');\n\
        const args = ['-c', `trap '' TERM; i=0; while [ $i -lt 3000000 ]; do echo x; i=$((i+1)); done; exit 5`];\n\
        for (const options of [{ timeout: 300, maxBuffer: Infinity }, { maxBuffer: 1000 }]) {\n\
          const r = spawnSync('sh', args, options);\n\
          console.log(r.error.code, r.status, r.signal);\n\
        }";
    let out = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
        .args(["-e", code])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "ETIMEDOUT null SIGPIPE\nENOBUFS null SIGPIPE\n",
        "{out:?}"
    );
}

/// The output of `code`, which writes nothing to stderr.
fn output(code: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
        .args(["-e", code])
        .stdin(Pipe::null())
        .output()
        .unwrap();
    assert!(out.stderr.is_empty(), "{out:?}");
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}

/// The parent of the program ignores SIGCHLD, and a program gets that from its parent: the system then
/// throws the status of each child away. Node sets the signal to its default; without that each child
/// has "ended" with an error, or with the exit code 0.
#[cfg(unix)]
#[test]
fn an_ignored_sigchld_changes_no_exit_code() {
    let code = "const { spawnSync, spawn, exec, execSync } = require('child_process');\n\
        console.log(spawnSync('sh', ['-c', 'exit 3']).status);\n\
        try { execSync('exit 4'); console.log('no error'); } catch (e) { console.log(e.status); }\n\
        spawn('sh', ['-c', 'exit 5']).on('exit', (code, signal) => {\n\
          console.log(code, signal);\n\
          exec('exit 6', (e) => console.log(e && e.code));\n\
        });";
    let out = Command::new("perl")
        .args(["-e", "$SIG{CHLD} = 'IGNORE'; exec @ARGV"])
        .args([env!("CARGO_BIN_EXE_ep9rt"), "-e", code])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "3\n4\n5 null\n6\n",
        "{out:?}"
    );
}

/// What a pipe takes without a wait is written in the call: the child gets it also if the program ends
/// right after it, on each of the 3 ways.
#[test]
fn bytes_for_a_child_are_not_lost_at_the_end() {
    let folder = std::env::temp_dir().join(format!("ep9-child-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let program = if cfg!(windows) {
        "'cmd', ['/d', '/s', '/c', 'findstr \"^\" > out.txt'], { windowsVerbatimArguments: true, "
    } else {
        "'sh', ['-c', 'cat > out.txt'], { "
    };
    for end in [
        "c.stdin.write(text); process.exit(0);",
        "c.stdin.end(text); process.exit(0);",
        "c.stdin.end(text); throw new Error('mine');",
    ] {
        let code = format!(
            "const c = require('child_process').spawn({program}stdio: ['pipe', 'ignore', 'ignore'] }});\n\
             const text = 'a line for the child\\n'.repeat(200); {end}"
        );
        for _ in 0..8 {
            let file = folder.join("out.txt");
            let _ = std::fs::remove_file(&file);
            let out = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
                .args(["-e", &code])
                .current_dir(&folder)
                .output()
                .unwrap();
            // (the child is there for a while after the program)
            let start = Instant::now();
            let text = loop {
                let text = std::fs::read_to_string(&file).unwrap_or_default();
                if text.lines().count() == 200 || start.elapsed() > Duration::from_secs(10) {
                    break text;
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            assert_eq!(text.lines().count(), 200, "{end} {out:?}");
        }
    }
    // (Windows: the child can have the file for a moment)
    std::thread::sleep(Duration::from_millis(50));
    let _ = std::fs::remove_dir_all(&folder);
}

/// A child that is stopped has not ended.
#[cfg(unix)]
#[test]
fn a_stopped_child_goes_on() {
    let out = output(
        "const c = require('child_process').spawn('sh', ['-c', 'sleep 0.2; exit 3'], { stdio: 'ignore' });\n\
         c.on('exit', (code, signal) => console.log('exit', code, signal));\n\
         setTimeout(() => console.log(c.kill('SIGSTOP')), 50);\n\
         setTimeout(() => console.log(c.exitCode, c.signalCode, c.kill('SIGCONT')), 800);",
    );
    assert_eq!(out, "true\nnull null true\nexit 3 null\n");
}

/// No descriptor and no thread stays for a pipe that a process holds which a child left behind: after the
/// signal of a blocking call, and after `destroy` of a stream.
#[cfg(unix)]
#[test]
fn a_pipe_that_another_process_holds_is_closed() {
    let threads = if cfg!(target_os = "linux") {
        "fs.readdirSync('/proc/self/task').length"
    } else {
        "0"
    };
    // (the loop opens its own descriptors for the first handle, so the first round comes before the count;
    // and a shell gives a program behind `&` its own stdin only by another number)
    let out = output(&format!(
        "const {{ spawnSync, spawn }} = require('child_process'), fs = require('fs');\n\
         const count = () => [fs.readdirSync('/dev/fd').length, {threads}];\n\
         const input = 'x'.repeat(1e6);\n\
         const round = (n, done) => {{\n\
           for (let i = 0; i < n; i++) {{\n\
             const r = spawnSync('sh', ['-c', 'exec 3<&0; sleep 20 <&3 & wait'], {{ timeout: 30, input }});\n\
             if (r.error.code !== 'ETIMEDOUT') console.log(r);\n\
           }}\n\
           let open = n;\n\
           for (let i = 0; i < n; i++) {{\n\
             const c = spawn('sh', ['-c', 'exec 3<&0; sleep 20 <&3 & exit 0']);\n\
             c.stdin.on('error', () => {{}});\n\
             if (i % 2) c.stdin.write(input);\n\
             c.on('exit', () => {{ for (const s of c.stdio) s.destroy(); }});\n\
             c.on('close', () => {{ if (--open === 0) setTimeout(done, 500); }});\n\
           }}\n\
         }};\n\
         round(1, () => {{\n\
           const before = count();\n\
           round(10, () => {{\n\
             const after = count();\n\
             console.log(after[0] - before[0], after[1] - before[1]);\n\
           }});\n\
         }});"
    ));
    assert_eq!(out, "0 0\n");
}

/// `destroy()` of stdin gives up a write that waits, so it does not keep the program alive.
#[test]
fn a_destroyed_stdin_does_not_hold_the_program() {
    let start = Instant::now();
    let out = output(
        "const c = require('child_process').spawn(process.execPath, ['-e', 'setTimeout(() => {}, 60000)'],\n\
           { stdio: ['pipe', 'ignore', 'ignore'] });\n\
         c.stdin.on('error', () => {});\n\
         c.stdin.write(Buffer.alloc(5e6), (e) => console.log(e.code));\n\
         setTimeout(() => { c.stdin.destroy(); c.unref(); }, 100);\n\
         process.on('exit', () => c.kill('SIGKILL'));",
    );
    assert_eq!(out, "ECANCELED\n");
    assert!(start.elapsed() < Duration::from_secs(45));
}

/// The names of the environment come in the order of the object; an index comes first there. The last one tells an ep9
/// that it has node's command line (`src/cli/node.rs`).
#[cfg(unix)]
#[test]
fn the_order_of_the_environment() {
    let out = output(
        "const env = { Z: 1, A: 2, m: 'x=y', 7: 'seven', E: '', N: undefined, B: 'b' };\n\
         console.log(require('child_process').spawnSync('/usr/bin/env', { env }).stdout.toString());",
    );
    assert_eq!(out, "7=seven\nZ=1\nA=2\nm=x=y\nE=\nB=b\nEP9_AS_NODE=1\n\n");
}

/// Failed `spawn()` (e.g. ENOTDIR) must not leak stdio pipe FDs or active resources.
#[cfg(unix)]
#[test]
fn failed_spawn_does_not_leak_fds_or_handles() {
    let out = output(
        "const cp = require('node:child_process'), fs = require('node:fs');\n\
         const fds = () => fs.readdirSync('/dev/fd').length;\n\
         try { cp.spawn(process.execPath, [], { cwd: '/dev/null/not-a-dir' }); } catch {}\n\
         const f0 = fds(), a0 = process.getActiveResourcesInfo().length;\n\
         for (let i = 0; i < 20; i++) {\n\
           try { cp.spawn(process.execPath, [], { cwd: '/dev/null/not-a-dir' }); } catch {}\n\
         }\n\
         console.log(fds() - f0, process.getActiveResourcesInfo().length - a0);",
    );
    assert_eq!(out, "0 0\n");
}

/// Passing a net.Socket with `fd === -1` as stdio throws EINVAL and leaks 0 FDs.
#[cfg(unix)]
#[test]
fn stdio_wrap_negative_fd_does_not_leak() {
    let out = output(
        "const cp = require('node:child_process'), net = require('node:net'), fs = require('node:fs');\n\
         const fds = () => fs.readdirSync('/dev/fd').length;\n\
         const w = new net.Socket(); w.connect(1, '127.0.0.1'); w.on('error', () => {}); w.destroy();\n\
         w.on('close', () => setTimeout(() => {\n\
           const f0 = fds();\n\
           let codes = [], closed = 0;\n\
           for (let i = 0; i < 10; i++) {\n\
             const s = new net.Socket(); s.connect(1, '127.0.0.1'); s.on('error', () => {});\n\
             try { cp.spawn(process.execPath, ['-e', '0'], { stdio: ['ignore', 'ignore', 'ignore', s] }); codes.push('SPAWNED'); }\n\
             catch (e) { codes.push(e.code); }\n\
             s.on('close', () => {\n\
               if (++closed === 10) setTimeout(() => console.log(codes.every((c) => c === 'EINVAL'), fds() - f0), 50);\n\
             });\n\
             s.destroy();\n\
           }\n\
         }, 50));",
    );
    assert_eq!(out, "true 0\n");
}

/// After a SyntaxError on a multi-line JSON IPC chunk, subsequent valid JSON lines are parsed cleanly
/// instead of desynchronizing, and unclaimed SCM_RIGHTS handles are closed when the channel ends.
#[cfg(unix)]
#[test]
fn ipc_recovers_after_multiline_syntax_error_and_closes_unclaimed_handles() {
    let out = output(
        "const cp = require('node:child_process'), net = require('node:net'), fs = require('node:fs');\n\
         const errs = [], msgs = [];\n\
         process.on('uncaughtException', (e) => errs.push(e.name));\n\
         const c = cp.spawn(process.execPath, ['-e', `\n\
           const fs = require('node:fs');\n\
           fs.writeSync(3, 'bad\\\\n{\"ok\":1}\\\\n');\n\
           setTimeout(() => { process.send({ ok: 2 }); setTimeout(() => process.exit(0), 30); }, 30);\n\
         `], { stdio: ['ignore', 'ignore', 'ignore', 'ipc'] });\n\
         c.on('message', (m) => msgs.push(m));\n\
         c.on('close', () => {\n\
           console.log('desync', errs.join(','), JSON.stringify(msgs));\n\
           const fds = () => fs.readdirSync('/dev/fd').length;\n\
           let cli;\n\
           const srv = net.createServer((sock) => {\n\
             const f0 = fds();\n\
             const k = cp.spawn(process.execPath, ['-e', 'process.exit(0)'], { stdio: ['ignore', 'ignore', 'ignore', 'ipc'] });\n\
             k.on('error', () => {});\n\
             k.on('close', () => setTimeout(() => {\n\
               const ok = fds() - f0 <= 0;\n\
               sock.destroy();\n\
               if (cli) cli.destroy();\n\
               srv.close();\n\
               console.log('mid_die', ok);\n\
             }, 60));\n\
             setTimeout(() => { try { k.send('h', sock, { keepOpen: false }, () => {}); } catch {} }, 10);\n\
           });\n\
           srv.listen(0, '127.0.0.1', () => {\n\
             cli = net.connect(srv.address().port, '127.0.0.1');\n\
             cli.on('error', () => {});\n\
           });\n\
         });",
    );
    assert_eq!(
        out,
        "desync SyntaxError [{\"ok\":1},{\"ok\":2}]\nmid_die true\n"
    );
}

/// Windows: a second signal finds no process, as in node (a child is a process until its end was seen on
/// the other systems); a dot at the end of a name is no extension; a name of the environment is not empty;
/// libuv's names of 2 errors; no name of a batch file starts it; and x.com is not x.com.exe.
#[cfg(windows)]
#[test]
fn details_of_windows() {
    let out = output(
        "const { spawn, spawnSync } = require('child_process'), fs = require('fs');\n\
         console.log(spawnSync('cmd.', ['/d', '/c', 'exit 3']).status);\n\
         console.log(spawnSync('cmd', ['/d', '/c', 'exit 3'], { env: { '': 'x', a: 1 } }).error.code);\n\
         const file = require('path').join(require('os').tmpdir(), `ep9-no-program-${process.pid}.exe`);\n\
         fs.writeFileSync(file, '');\n\
         console.log(spawnSync(file).error.code);\n\
         fs.unlinkSync(file);\n\
         const batch = file.replace('.exe', '.bat');\n\
         fs.writeFileSync(batch, '');\n\
         for (const end of ['', '\\\\x\\\\..', '/x/..', '\\\\ \\\\..'])\n\
           console.log(spawnSync(batch + end, ['a\"&echo no&\"']).error?.code);\n\
         fs.unlinkSync(batch);\n\
         console.log(spawnSync(batch).error.code);\n\
         const com = file.replace('.exe', '.com');\n\
         for (const [to, from] of [[com, 'whoami'], [com + '.exe', 'hostname']])\n\
           fs.writeFileSync(to, fs.readFileSync(`C:/Windows/System32/${from}.exe`));\n\
         const run = (f) => { const r = spawnSync(f); console.log(r.status, r.stdout?.includes('\\\\')); };\n\
         run(com), run(com + '.exe');\n\
         fs.unlinkSync(com + '.exe');\n\
         run('\\\\\\\\?\\\\' + com);\n\
         fs.unlinkSync(com);\n\
         const c = spawn(process.execPath, ['-e', 'setTimeout(() => {}, 60000)']);\n\
         console.log(c.kill(0), c.kill(), c.kill(), c.killed);\n\
         c.on('exit', (code, signal) => console.log(code, signal));\n\
         c.stdin.on('error', (e) => console.log(e.code, e.syscall));\n\
         c.on('close', () => console.log('close'));",
    );
    assert_eq!(
        out,
        "3\nEINVAL\nEFTYPE\nEINVAL\nEINVAL\nEINVAL\nEINVAL\nEINVAL\n0 true\n0 false\n0 true\ntrue true false true\nnull SIGTERM\nclose\n"
    );
}

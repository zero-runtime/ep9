// node:child_process: spawn, exec, execFile and the events of a ChildProcess.
// node: 24.22.1
// stress-every: 1000
'use strict';
const cp = require('child_process');
const path = require('path');
const { promisify } = require('util');
const helper = path.join(__dirname, 'lib', 'child.js');
// (the program `ep9` takes the file after `run`)
const program = /ep9(\.exe)?$/.test(process.execPath) ? ['run', helper] : [helper];
const start = (args, options) => cp.spawn(process.execPath, [...program, ...args], options);
const clean = (text) => text.replaceAll(process.execPath, 'EXE').replaceAll(program.join(' '), 'HELPER').replaceAll('\r', '');
const text = (stream) => { let all = ''; stream.setEncoding('utf8').on('data', (part) => { all += part; }); return () => all; };
const closed = (child) => new Promise((done) => { child.on('close', (...args) => done(args)); });
const waited = (child) => new Promise((done) => { child.stdout.once('data', done); });

(async () => {
  {
    // The order of the events.
    const events = [];
    const child = start(['both', 3]);
    console.log(typeof child.pid, child.spawnargs.length - program.length, child.exitCode, child.signalCode, child.killed, child.connected, Object.keys(child).join());
    for (const name of ['spawn', 'exit', 'close', 'error']) child.on(name, (...args) => events.push([name, ...args]));
    for (const name of ['stdin', 'stdout', 'stderr']) {
      const s = child[name];
      console.log(name, s.constructor.name, s.readable, s.writable, s.readableHighWaterMark === s.writableHighWaterMark, s.allowHalfOpen, child.stdio.indexOf(s));
      s.on('close', () => events.push([name]));
    }
    const [out, err] = [text(child.stdout), text(child.stderr)];
    await closed(child);
    // (node: the 'close' of stdin comes before or after the one of the child)
    console.log(events[0], events.filter(([name]) => name !== 'stdin').length, events.filter(([name]) => name === 'exit' || name === 'close'), clean(out()), clean(err()), child.exitCode, child._handle);
    const index = (name) => events.findIndex((e) => e[0] === name);
    console.log(index('exit') < index('close'), child.kill(), child.killed, child.stdin.destroyed);
  }
  {
    // Bytes in both directions, more than a pipe holds.
    const child = start(['count']);
    const out = text(child.stdout);
    const big = Buffer.alloc(3e6, 'abc');
    console.log(child.stdin.write(big), child.stdin.write('x'), child.stdin.writableLength);
    child.stdin.end(() => console.log('stdin is out', child.stdin.bytesWritten));
    console.log(await closed(child), out());
  }
  {
    // A stream that stops, and one that nobody reads.
    const child = start(['bytes', 1e6]);
    let n = 0;
    child.stdout.on('data', (part) => { n += part.length; child.stdout.pause(); setImmediate(() => child.stdout.resume()); });
    await closed(child);
    console.log(n, child.stdout.bytesRead);
    console.log(await closed(start(['bytes', 1000])));
    let all = 0;
    for await (const part of start(['bytes', 3e5, 'err']).stderr) all += part.length;
    console.log(all);
  }
  {
    // A character in two parts.
    const child = start(['parts']);
    const parts = [];
    child.stdout.setEncoding('utf8').on('data', (part) => parts.push(part));
    await closed(child);
    console.log(parts.join(''), parts.length);
  }
  {
    // Signals.
    const child = start(['sleep', 60000]);
    await waited(child);
    console.log(child.kill(0), child.kill(), child.killed, await closed(child), child.exitCode, child.signalCode);
    const hung = start(['sleep', 60000]); hung.kill('SIGHUP'); await closed(hung);
    console.log(hung.signalCode === (process.platform === 'win32' ? 'SIGKILL' : 'SIGHUP'));
    const other = start(['sleep', 60000], { timeout: 1000, killSignal: 'SIGKILL' });
    console.log(await closed(other));
    const stop = new AbortController();
    const last = start(['sleep', 60000], { signal: stop.signal });
    last.on('error', (e) => console.log(e.name, e.code, e.cause, last.killed));
    await waited(last);
    stop.abort('why');
    console.log(await closed(last));
    const early = start(['sleep', 60000], { signal: AbortSignal.abort('before') });
    early.on('error', (e) => console.log(e.name, e.cause));
    console.log(await closed(early));
  }
  {
    // A program that is not there: the error comes later, and the streams end.
    const events = [];
    const child = cp.spawn('ep9-no-such-program', ['a']);
    console.log(child.pid, child.stdin.writable, child.kill());
    for (const name of ['spawn', 'exit', 'close']) child.on(name, (...args) => events.push([name, typeof args[0], args[1]]));
    child.on('error', (e) => events.push([e.message, e.code, e.syscall, e.path, e.spawnargs.join(), Object.keys(e).join()]));
    child.stdout.on('end', () => events.push('end of stdout'));
    child.stdout.resume();
    await closed(child);
    console.log(events);
    const none = cp.spawn('ep9-no-such-program', { stdio: 'ignore' });
    none.on('error', (e) => console.log(e.code, none.stdin, none.stdio));
    await closed(none);
    try { cp.spawn(process.execPath, { stdio: ['pipe', 98] }); } catch (e) { console.log(e.message, e.code, Object.keys(e).join()); }
  }
  {
    // exec and execFile.
    const exec = (...args) => new Promise((done) => { cp.exec(...args, (e, out, err) => done([e && [e.name, clean(e.message), e.code, e.killed, e.signal, clean(e.cmd), Object.keys(e).join()], out, err])); });
    const file = (args, options) => new Promise((done) => { cp.execFile(process.execPath, [...program, ...args], options, (e, out, err) => done([e && [e.name, clean(e.message), e.code, e.killed, e.signal, clean(e.cmd), Object.keys(e).join()], typeof out === 'string' && out.length < 99 ? clean(out) : [out.constructor.name, out.length], typeof err === 'string' ? clean(err) : err.length])); });
    console.log((await exec('echo hi'))[1].trim(), await exec('exit 5'));
    console.log(await file(['both', 0], {}), await file(['both', 6], {}));
    console.log(await file(['bytes', 1e6], { maxBuffer: 500 }), await file(['bytes', 1e6, 'err'], { maxBuffer: 500 }));
    console.log(await file(['bytes', 2000], { encoding: 'buffer' }), await file(['bytes', 1e6], { maxBuffer: Infinity }));
    // (only the error: a slow machine may not start the child in that time)
    console.log((await file(['sleep', 60000], { timeout: 1500 }))[0]);
    const all = await Promise.all(Array.from({ length: 12 }, (_, i) => file(['args', i], {})));
    console.log(all.map(([, out]) => JSON.parse(out)[0]).join());
    const later = promisify(cp.execFile)(process.execPath, [...program, 'both', 0]);
    console.log(later instanceof Promise, later.child instanceof cp.ChildProcess, (await later).stdout.trim());
    await promisify(cp.exec)('exit 3').catch((e) => console.log(e.code, JSON.stringify([e.stdout, e.stderr])));
    // A negative code gets the name of its error.
    const negative = (code) => new Promise((done) => { const child = cp.execFile(process.execPath, [...program, 'both', 0], (e) => done(e.code)); child.emit('close', code, null); });
    console.log(await negative(-12345), await negative(-1) === (process.platform === 'win32' ? 'Unknown system error -1' : 'EPERM'));
    cp.execFile('ep9-no-such-program', (e, out, err) => console.log(e.code, e.cmd, [out, err]));
  }
  {
    // A child that the program does not wait for.
    const child = start(['sleep', 60000], { stdio: 'ignore' });
    child.unref(); child.ref(); child.unref();
    const other = start(['sleep', 60000]);
    other.unref(); other.stdout.unref(); other.stderr.unref();
    process.on('exit', () => console.log('end', child.exitCode, child.kill(), other.kill('SIGKILL')));
  }
})();

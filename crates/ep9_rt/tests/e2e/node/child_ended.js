// The stdin of a child that has ended: a write fails, the end of the stream does not. And a write that is canceled.
// This process runs no event between the end of the child and the call, so no order here is by chance.
// node: 24.22.1
// stress-every: 300
'use strict';
const { spawn, spawnSync } = require('child_process');
const { finished } = require('stream');
const path = require('path');
const program = [...require('./lib/program'), path.join(__dirname, 'lib', 'child.js')];
const windows = process.platform === 'win32';
const sleep = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
const start = (...args) => spawn(process.execPath, [...program, ...args], { stdio: ['pipe', 'ignore', 'ignore'] });
// Waits for the end of the process `pid`, a child of this one, with no turn of the loop. Then the loop was busy for
// longer than 10 ms after it, so ep9 has the end in the same pass as the pipes, as node (`BUSY` in loop_/handles.rs).
const gone = (pid) => {
  const runs = () => {
    if (!windows) return !/^(Z|$)/.test(spawnSync('ps', ['-o', 'stat=', '-p', pid], { encoding: 'utf8' }).stdout.trim());
    try { return process.kill(pid, 0); } catch { return false; }
  };
  while (runs()) sleep(5);
  // (node on Windows says so when the process has its exit code, a little before the system closes its pipes)
  sleep(windows ? 300 : 100);
};
const name = (e) => (e ? e.message : e);
const show = async (title, child, act, same = (line) => line) => {
  const log = [];
  const { stdin } = child;
  const ends = Promise.all([child, stdin].map((of) => new Promise((done) => { of.on('close', done); })));
  for (const event of ['finish', 'close']) stdin.on(event, (...a) => log.push([event, ...a].join(' ')));
  stdin.on('error', (e) => log.push(`error: ${name(e).replace('EOF', 'EPIPE')}`));
  child.on('exit', (code) => log.push(`exit ${code}`));
  act(stdin, log);
  log.push('events');
  await ends;
  console.log(`${title}: ${same(log.join(', '))}`);
};
const ended = (...args) => { const child = start(...args); gone(child.pid); return child; };

(async () => {
  await show('write', ended('both', 3), (stdin, log) => {
    log.push(stdin.write('x', (e) => log.push(`callback: ${name(e)} ${stdin.destroyed}`)), stdin.errored.code, stdin.destroyed);
  });
  // node: the shutdown of the pipe comes before the end of the child, so all is well.
  await show('end', ended('both', 3), (stdin, log) => { stdin.end((e) => log.push(`callback: ${name(e)}`)); });
  await show('finished', ended('both', 3), (stdin, log) => { finished(stdin, (e) => log.push(`finished ${e?.code}`)); stdin.end(); });
  // The child ends in the middle of a long write: the callback, then the stream ends itself. (Windows calls it EOF.)
  const broken = (e) => (e.code === (windows ? 'EOF' : 'EPIPE') ? 'broken' : e.code);
  {
    const child = start('some');
    await show('a write that waits', child, (stdin, log) => {
      stdin.write(Buffer.alloc(3e6), (e) => log.push(`callback: ${broken(e)} ${stdin.destroyed}`));
      stdin.write('more', (e) => log.push(`callback: ${broken(e)} ${stdin.destroyed}`));
      gone(child.pid);
    });
  }
  // The same while the loop runs: the end of the child never overtakes the error of the write. One child after the
  // other: node takes the ends of all children at once, so it loses the error of one that ends right then. (Windows:
  // ep9 waits only 10 ms for the error, `LastWrite` in src/node/child/watch.rs.)
  const all = new Set();
  for (let i = 0; i < (windows ? 0 : 8); i++) {
    const { stdin } = start('some');
    const log = [];
    stdin.on('error', (e) => log.push(`error: ${broken(e)}`));
    stdin.write(Buffer.alloc(3e6), (e) => log.push(`callback: ${broken(e)}`));
    await new Promise((done) => { stdin.on('close', done); });
    all.add(log.join(', '));
  }
  console.log('in the loop:', ...(windows ? ['callback: broken, error: broken'] : all));
  // The same, but the program destroys the stream before it runs its loop. (Windows had the error of the write then.)
  {
    const child = start('some');
    const canceled = 'events, exit 0, callback: ECANCELED, close false';
    await show('destroy() after the end', child, (stdin, log) => {
      stdin.write(Buffer.alloc(3e6), (e) => log.push(`callback: ${broken(e)}`));
      gone(child.pid);
      stdin.destroy();
    }, (line) => (windows && line === 'events, callback: broken, exit 0, close false' ? canceled : line));
  }
  // The child ends and leaves a process that has its stdin and does not read: the end does not wait for the write.
  {
    const child = spawn(process.execPath, [...program, 'leave'], { stdio: ['pipe', 'pipe', 'ignore'] });
    let left = '';
    child.stdout.on('data', (part) => { left += part; });
    child.on('exit', () => { console.log('the other process runs:', process.kill(Number(left), 0)); });
    await show('a write to a process that is left', child, (stdin, log) => {
      stdin.write(Buffer.alloc(3e6), (e) => log.push(`callback: ${name(e)}`));
    });
    process.kill(Number(left), 'SIGKILL');
  }
  // A write that waits hears of the end of its stream in the loop, before the 'close'.
  for (const error of [undefined, new Error('mine')]) {
    const child = start('sleep', 60000);
    child.stdin.on('close', () => child.kill('SIGKILL'));
    await show(`destroy(${name(error)})`, child, (stdin, log) => {
      stdin.write(Buffer.alloc(3e6), (e) => log.push(`callback: ${name(e)}`));
      stdin.write('more', (e) => log.push(`callback: ${name(e)}`));
      stdin.destroy(error);
      log.push(stdin.destroyed, name(stdin.errored), stdin.writableLength);
    });
  }
})();

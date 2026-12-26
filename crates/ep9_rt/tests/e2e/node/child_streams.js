// node:child_process together with process.stdin, process.stdout, process.stderr and process.env, on both sides.
// node: 24.22.1
// stress-every: 400
'use strict';
const { spawn, spawnSync } = require('child_process');
const fs = require('fs');
const path = require('path');
const helper = path.join(__dirname, 'lib', 'child.js');
const program = /ep9(\.exe)?$/.test(process.execPath) ? ['run', helper] : [helper];
const start = (args, options) => spawn(process.execPath, [...program, ...args], options);
const run = (args, options) => spawnSync(process.execPath, [...program, ...args], { encoding: 'utf8', ...options });
const end = (child) => new Promise((done) => { child.on('close', (...how) => done(how)); });

(async () => {
  // process.stdin.setEncoding: the parts of a character come one after the other.
  {
    const child = start(['decode'], { stdio: ['pipe', 'inherit', 'inherit'] });
    for (const byte of Buffer.from('é€𝒳!')) {
      child.stdin.write(Buffer.from([byte]));
      await new Promise((next) => { setTimeout(next, 5); });
    }
    child.stdin.end();
    console.log(await end(child));
  }
  // The streams of this process as the streams of a child, also beside numbers and names.
  console.log('one');
  console.log(run(['both', 0], { stdio: [process.stdin, process.stdout, 'pipe'] }).stderr);
  process.stdout.write('two\n');
  console.log(run(['both', 0], { stdio: ['ignore', process.stdout, process.stderr] }).output);
  console.log(await end(start(['both', 3], { stdio: ['ignore', process.stdout, 'ignore'] })));
  // From one child through another one to the output of this process.
  {
    const from = start(['parts']);
    const to = start(['through'], { stdio: ['pipe', 'pipe', 'inherit'] });
    from.stdout.pipe(to.stdin);
    to.stdout.pipe(process.stdout, { end: false });
    console.log('', await Promise.all([end(from), end(to)]));
  }
  // A long write of the child to a reader that is late: nothing is lost, and its callback comes.
  for (const exit of ['', 'exit']) {
    const child = start(['stream', 1.5e6, exit]);
    let n = 0;
    let err = '';
    child.stderr.on('data', (part) => { err += part; });
    child.stdout.on('data', (part) => { n += part.length; }).pause();
    setTimeout(() => child.stdout.resume(), 100);
    console.log(await end(child), n, err);
  }
  // A listener that throws does not stop the events of a child.
  {
    const seen = [];
    const caught = (e) => seen.push(e);
    process.on('uncaughtException', caught);
    const child = start(['both', 2]);
    let parts = 0;
    child.stdout.on('data', () => { parts++; throw 'data'; });
    child.stderr.on('data', () => { parts++; throw 'data'; });
    const how = await end(child);
    console.log(seen.length === parts, new Set(seen), how);
    process.off('uncaughtException', caught);
  }
  // process.loadEnvFile and process.env: what a child gets (Windows: a name has no case).
  {
    const file = path.join(process.env.TMPDIR || process.env.TEMP || '/tmp', `ep9-env-${process.pid}`);
    fs.writeFileSync(file, 'EP9_ONE=1\nep9_two="a b"\nEP9_Three=file\n');
    process.env.EP9_THREE = 'mine';
    process.loadEnvFile(file);
    fs.unlinkSync(file);
    const windows = process.platform === 'win32';
    console.log(run(['env', 'EP9_ONE', 'ep9_two', 'EP9_THREE']).stdout.trim());
    console.log(run(['env', 'EP9_TWO', 'EP9_Three']).stdout.trim() === JSON.stringify(windows ? ['a b', 'mine'] : [null, 'file']));
    delete process.env.EP9_ONE;
    console.log(run(['env', 'EP9_ONE']).stdout.trim());
    if (windows) console.log(!!process.env.SystemRoot && process.env.systemroot === process.env.SYSTEMROOT, process.env.path === process.env.PATH);
    else console.log(true, true);
  }
  // But node calls no 'close' if the listener of 'exit' throws.
  process.on('uncaughtException', (e) => console.log('caught', e));
  start(['both', 4]).on('exit', (code) => { throw code; }).on('close', () => console.log('close'));
})();

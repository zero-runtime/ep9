// The child process of the programs child_*.js: `argv[2]` says what it does.
'use strict';
const fs = require('fs');
const [mode, ...args] = process.argv.slice(2);
const wait = (ms) => new Promise((done) => { setTimeout(done, ms); });
const modes = {
  args: () => console.log(JSON.stringify(args)),
  env: () => console.log(JSON.stringify(args.map((key) => process.env[key] ?? null))),
  cwd: () => console.log(process.cwd()),
  // stdin to stdout.
  cat: () => fs.writeSync(1, `<${fs.readFileSync(0)}>`),
  // The count of the bytes of stdin.
  count: () => console.log(fs.readFileSync(0).length),
  later: () => fs.readFile(0, (e, bytes) => console.log(e, bytes.length)),
  // A part of stdin, then the end.
  some: () => { fs.readSync(0, Buffer.alloc(1000)); },
  // The end, but a process that it has started keeps its stdin and does not read. The number of that one to stdout.
  leave: () => {
    const { spawn } = require('child_process');
    const args = [...require('./program'), __filename, 'sleep', 60000];
    const child = spawn(process.execPath, args, { stdio: ['inherit', 'ignore', 'ignore'], detached: true });
    fs.writeSync(1, String(child.pid));
    child.unref();
  },
  // `n` bytes to stdout, or to stderr.
  bytes: ([n, to]) => {
    const part = Buffer.alloc(1 << 14, 'x');
    for (let left = +n; left > 0; left -= part.length) fs.writeSync(to === 'err' ? 2 : 1, part.subarray(0, left));
  },
  // Small parts without an end.
  flood: () => { const part = Buffer.alloc(64, 'x'); for (;;) fs.writeSync(1, part); },
  both: ([code]) => { console.log('to out'); console.error('to err'); process.exitCode = +code; },
  sleep: async ([ms]) => { console.log('ready'); await wait(+ms); console.log('woke'); },
  // One text in two parts, cut inside a character.
  parts: async () => { fs.writeSync(1, Buffer.from([0x61, 0xc3])); await wait(60); fs.writeSync(1, Buffer.from([0xa9, 0x62])); },
  // process.stdin as text, its parts cut anywhere.
  decode: () => {
    let all = '';
    process.stdin.setEncoding('utf8').on('data', (part) => { all += part; }).on('end', () => console.log(typeof all, all.length, all));
  },
  through: () => process.stdin.pipe(process.stdout),
  // `n` bytes in one write of the stream, then the end: with process.exit() in the callback or without it.
  stream: ([n, exit]) => {
    process.stdout.write('x'.repeat(+n), () => { process.stderr.write('done'); if (exit) process.exit(6); });
  },
};
modes[mode](args);

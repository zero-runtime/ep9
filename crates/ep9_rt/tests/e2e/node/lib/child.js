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
  // `n` bytes to stdout, or to stderr.
  bytes: ([n, to]) => {
    const part = Buffer.alloc(1 << 14, 'x');
    for (let left = +n; left > 0; left -= part.length) fs.writeSync(to === 'err' ? 2 : 1, part.subarray(0, left));
  },
  both: ([code]) => { console.log('to out'); console.error('to err'); process.exitCode = +code; },
  sleep: async ([ms]) => { console.log('ready'); await wait(+ms); console.log('woke'); },
  // One text in two parts, cut inside a character.
  parts: async () => { fs.writeSync(1, Buffer.from([0x61, 0xc3])); await wait(60); fs.writeSync(1, Buffer.from([0xa9, 0x62])); },
};
modes[mode](args);

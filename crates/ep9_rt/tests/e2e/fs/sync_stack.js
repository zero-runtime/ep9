// The lines of node:fs in the stack of an error of a sync function: the function that the program called.
// node: 24.22.1
// stress-every: 20
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const none = path.join(os.tmpdir(), 'ep9-fs-none', 'a');
const nul = 'a\0b';
const lines = (f) => {
  try { f(); } catch (err) {
    // (node has the lines of helpers and of inner calls too, and the place in its file)
    const own = err.stack.split('\n').filter((l) => /^ +at Object\.\w+ \(node:fs[:)]/.test(l)).map((l) => /Object\.(\w+)/.exec(l)[1]);
    const at = err.stack.split('\n').filter((l) => l.includes(path.basename(__filename))).length > 0;
    return `${err.code} ${own.at(-1)} ${at}`;
  }
  return 'no error';
};
const T = {
  openSync: [[none], [nul], [1], ['a', 'no']],
  closeSync: [[1e6], ['a']],
  readSync: [[1e6, Buffer.alloc(1)], [0], [0, Buffer.alloc(1), 5]],
  writeSync: [[1e6, 'a'], [1e6, Buffer.alloc(1)], [1, 5]],
  readFileSync: [[none], [none, 'utf8'], [none, 'latin1'], [nul, 'utf8'], [1e6], [none, 5]],
  writeFileSync: [[none, 'a'], [none, Buffer.alloc(1)], [none, 5], [none, 'a', 5]],
  appendFileSync: [[none, 'a'], [none, Buffer.alloc(1)]],
  statSync: [[none], [nul], []],
  lstatSync: [[none], [nul]],
  fstatSync: [[1e6]],
  readdirSync: [[none], [none, { withFileTypes: true }], [none, { recursive: true }], [nul]],
  mkdirSync: [[none], [nul]],
  rmSync: [[none], [nul, { force: true, recursive: true }], [none, 5]],
  unlinkSync: [[none], [nul]],
  realpathSync: [[none], [nul]],
};
for (const [name, calls] of Object.entries(T)) for (const [i, args] of calls.entries()) console.log(name, i, lines(() => fs[name](...args)));

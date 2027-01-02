// stress-every: 11
'use strict';
// How a program with tests ends: an exit, a throw, a rejection, an end of the time, an abort, things behind the end.
const { spawnSync } = require('node:child_process');
const path = require('node:path');
const program = require('../node/lib/program');

const file = path.join(__dirname, 'lib', 'ends.js');
for (const way of require(file)) {
  const { status, stdout, stderr } = spawnSync(process.execPath, [...program, file, way], { cwd: __dirname, encoding: 'utf8' });
  const text = stdout
    .replaceAll(__dirname, 'DIR')
    .replaceAll('\\', '/')
    .replace(/\(\d+(\.\d+)?ms\)/g, '(ms)')
    .replace(/duration_ms .*/g, 'duration_ms')
    .split('\n')
    .filter((line) => !/^\s*(at |$)/.test(line))
    .join('\n');
  print(`===== ${way}: ${status}\n${text}\n${/Error: .*/.exec(stderr)?.[0] ?? '-'}`);
}

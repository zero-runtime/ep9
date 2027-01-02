// stress-every: 11
'use strict';
// Snapshots: made with the flag, compared, changed, with other serializers and another path.
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const program = require('../node/lib/program');

// (on Windows the folder can have another case than its true name)
const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'snapshots-')));
const file = path.join(dir, 'snap.js');
fs.copyFileSync(path.join(__dirname, 'lib', 'snapshots.js'), file);
const slashes = (text) => text.replaceAll('\\\\', '/').replaceAll('\\', '/');

const run = (mode, ...flags) => {
  const { status, stdout } = spawnSync(process.execPath, [...program, ...flags, file, mode, dir], { encoding: 'utf8', cwd: dir });
  const text = slashes(stdout)
    .replaceAll(slashes(dir), 'DIR')
    .replace(/\(\d+(\.\d+)?ms\)/g, '(ms)')
    .replace(/duration_ms .*/g, 'duration_ms')
    .replace(/errno: -\d+/g, 'errno')
    .split('\n')
    .filter((line) => !/^\s*(at |\.\.\. |$)/.test(line) && !/^\s*\}?,?\s*$/.test(line))
    .join('\n');
  print(`===== ${mode} ${flags}: ${status}\n${text}`);
};
const update = '--test-update-snapshots';
const read = (name) => print(`----- ${name}\n${fs.readFileSync(path.join(dir, name), 'utf8')}`);

run('plain');
run('plain', update);
print(fs.readdirSync(dir));
read('file.json');
read('snap.js.snapshot');
run('plain');
run('changed');
run('serializers', update);
read('snap.js.snapshot');
run('path', update);
print(fs.existsSync(path.join(dir, 'own.snapshot')));
run('no text');
run('no path');
fs.rmSync(dir, { recursive: true });

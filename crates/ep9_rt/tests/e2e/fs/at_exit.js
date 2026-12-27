// An async call of node:fs, and the program ends right behind it (process.exit, an uncaught error, the end of the
// event `exit`): the call is made, and its callback does not run.
// node: 24.22.1
// stress-every: 12
'use strict';
const fs = require('fs'), path = require('path'), { spawnSync } = require('child_process');
const never = () => fs.writeSync(1, 'A CALLBACK RAN\n');
const calls = {
  unlink: (p) => fs.unlink(p('f'), never),
  rename: (p) => fs.rename(p('f'), p('g'), never),
  mkdir: (p) => fs.mkdir(p('d'), never),
  rmdir: (p) => fs.rmdir(p('e'), never),
  write: (p) => fs.write(fs.openSync(p('w'), 'w'), 'text', never),
  writev: (p) => fs.writev(fs.openSync(p('w'), 'w'), [Buffer.from('a'), Buffer.from('b')], never),
  'writeFile of a path': (p) => fs.writeFile(p('f'), 'new', never),
  'writeFile of a number': (p) => fs.writeFile(fs.openSync(p('w'), 'w'), 'text', never),
  copyFile: (p) => fs.copyFile(p('f'), p('c'), never),
  ftruncate: (p) => fs.ftruncate(fs.openSync(p('f'), 'r+'), 1, never),
  'promises.unlink': (p) => { fs.promises.unlink(p('f')).then(never); },
  'promises.rm': (p) => { fs.promises.rm(p('e'), { recursive: true }).then(never); },
  'an error': (p) => fs.unlink(p('none'), never),
  'in the event': (p) => process.on('exit', () => fs.unlink(p('f'), never)),
};
if (process.argv[2] === 'child') {
  const [, , , how, dir] = process.argv;
  for (const k in calls) calls[k]((name) => path.join(dir, k, name));
  if (how === 'exit') process.exit();
  if (how === 'throw') throw new Error('the end');
} else {
  const { dir, p, say, tree } = require('./lib/kit')('fs at exit');
  const run = /ep9(\.exe)?$/.test(process.execPath) ? ['run', __filename] : [__filename];
  for (const how of ['exit', 'throw']) {
    for (const k in calls) {
      fs.mkdirSync(p(k, 'e'), { recursive: true });
      fs.writeFileSync(p(k, 'f'), 'old');
    }
    spawnSync(process.execPath, [...run, 'child', how, dir], { stdio: ['ignore', 'inherit', 'ignore'] });
    for (const k in calls) {
      say(how, k, tree(p(k)).join(' '));
      fs.rmSync(p(k), { recursive: true });
    }
  }
  fs.write(1, 'the last call\n', never);
  process.exit();
}

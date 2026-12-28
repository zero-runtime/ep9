// `process.exit()` and an uncaught error.
'use strict';
const { spawnSync } = require('child_process');
const { start } = require('./build/Release/late.node');
if (process.argv[2] === undefined) {
  for (const how of ['exit', 'throw']) {
    const r = spawnSync(process.execPath, [__filename, how], { encoding: 'utf8' });
    console.log(how, r.status, JSON.stringify(r.stdout));
  }
} else {
  start();
  process.on('exit', (code) => console.log('exit', code));
  if (process.argv[2] === 'exit') process.exit(3);
  throw new Error('no');
}

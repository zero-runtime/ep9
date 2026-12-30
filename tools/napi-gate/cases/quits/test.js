'use strict';
// The end at once: each async work comes to its end first.
const { spawnSync } = require('child_process');
if (process.argv[2] === undefined) {
  for (const how of ['exit', 'throw']) {
    const r = spawnSync(process.execPath, [__filename, how], { encoding: 'utf8', timeout: 20000 });
    console.log(how, r.status, r.signal, r.stdout.split(/\r?\n/).join('|'));
  }
} else {
  require('./build/Release/quits.node').start();
  setTimeout(() => { if (process.argv[2] === 'exit') process.exit(3); throw new Error('no'); }, 30);
}

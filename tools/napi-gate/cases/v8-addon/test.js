'use strict';
// An addon for the C++ interface of V8: an error that the program can catch.
const { spawnSync } = require('child_process');
if (process.argv[2] === undefined) {
  const r = spawnSync(process.execPath, [__filename, 'load'], { encoding: 'utf8' });
  console.log(r.status, r.signal, r.stdout.trim());
  console.error(r.stderr.trim().slice(0, 600));
} else {
  try { require('./build/Release/v8.node'); } catch (e) { console.error(e.code, e.message); }
  console.log('the program goes on without it');
}

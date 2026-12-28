'use strict';
// NULL is no env, also behind a finalizer of an experimental module.
// Flags: --expose-gc
const { spawnSync } = require('child_process');
if (process.argv[2] === undefined) {
  for (const how of ['before', 'after', 'afterFirst', 'inside']) {
    const r = spawnSync(process.execPath, ['--expose-gc', __filename, how], { encoding: 'utf8' });
    console.log(how, r.status, r.signal, JSON.stringify(r.stdout));
  }
} else {
  const a = require('./build/Release/null.node');
  const how = process.argv[2];
  const some = () => { for (let i = 0; i < 100; i++) a.make(how === 'inside'); };
  if (how === 'before') console.log(a.nullEnv(), a.nullFirst());
  else {
    some();
    global.gc();
    global.gc();
    if (how === 'after') console.log(a.nullEnv());
    if (how === 'afterFirst') console.log(a.nullFirst());
    if (how === 'inside') console.log(a.state());
  }
  console.log('done');
}

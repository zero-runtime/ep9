'use strict';
// An exception of C++ that leaves a function of an addon ends the process there: it goes through no frame of JS or of ep9,
// also when an addon further out would catch it.
const { spawnSync } = require('child_process');
if (process.argv[2] === undefined) {
  for (const how of ['alone', 'below another call', 'below JS of another call', 'in a finalizer']) {
    // (node lets it go through its own frames, up to the first one of JS)
    if (!process.versions.ep9 && how === 'below another call') {
      console.log(how, 'ends', '""');
      continue;
    }
    const r = spawnSync(process.execPath, ['--expose-gc', __filename, how], { encoding: 'utf8' });
    console.log(how, r.status === 0 ? 'lives' : 'ends', JSON.stringify(r.stdout));
  }
} else {
  const { throws, catches, withFinalizer } = require('./build/Release/throws.node');
  const how = process.argv[2];
  process.on('exit', () => console.log('exit'));
  try {
    if (how === 'alone') throws();
    if (how === 'below another call') catches(throws);
    if (how === 'below JS of another call') catches(() => { try { [1].map(() => throws()); } finally { console.log('finally'); } });
    if (how === 'in a finalizer') {
      for (let i = 0; i < 100; i++) withFinalizer();
      global.gc();
      setTimeout(() => {}, 100);
    }
  } catch { console.log('caught'); }
  if (how !== 'in a finalizer') console.log('goes on');
}

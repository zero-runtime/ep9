// fs.watchFile: a change, a file that is not there, unwatchFile, a second listener.
// node: 24.22.1
// stress-every: 12
'use strict';
const fs = require('fs');
const { p, say, t } = require('./lib/kit')('fs watch_file');
(async () => {
  const f = p('f'); fs.writeFileSync(f, '1');
  await new Promise((r) => { const w = fs.watchFile(f, { interval: 20 }, (now, old) => { say('change', now.size, old.size); fs.unwatchFile(f); r(); }); say(w.constructor.name, fs.watchFile(f, () => say('taken away')) === w); fs.unwatchFile(f, () => {}); w.removeAllListeners('change'); fs.unwatchFile(f); fs.watchFile(f, { interval: 20 }, (now, old) => { say('change', now.size, old.size); fs.unwatchFile(f); r(); }); setTimeout(() => fs.writeFileSync(f, '22'), 60); });
  await new Promise((r) => { const none = p('zz'); fs.watchFile(none, { interval: 20, bigint: true }, (now, old) => { say('not there', now.size, old.mtimeMs, now.isFile()); fs.unwatchFile(none); r(); }); });
  // (an interval that no timer of JS has)
  process.on('warning', (w) => say('warning', w.name)); fs.watchFile(f, { interval: 3e9 }, () => {}); await new Promise((r) => setTimeout(r, 30)); fs.unwatchFile(f);
  t('no listener', () => fs.watchFile(f, { interval: 20 })); t('no path', () => fs.watchFile()); fs.watchFile(f, { interval: 20, persistent: false }, () => {}); say('the end');
})();

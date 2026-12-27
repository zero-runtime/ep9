// The option `maxRetries` of rm: a removal that the system refuses now is tried again after `retryDelay`, and
// ends when the reason is gone (macOS: a file with the mark `uchg`; Windows: the current folder).
// node: 24.22.1
// stress-every: 4
'use strict';
const fs = require('fs'), { execFileSync } = require('child_process');
const { p, pr, say } = require('./lib/kit')('fs rm retry');
const hold = {
  darwin: () => { execFileSync('chflags', ['uchg', p('d', 'f')]); return () => execFileSync('chflags', ['nouchg', p('d', 'f')]); },
  win32: () => { const old = process.cwd(); process.chdir(p('d')); return () => process.chdir(old); },
}[process.platform];
const fresh = () => { fs.mkdirSync(p('d'), { recursive: true }); fs.writeFileSync(p('d', 'f'), ''); return hold?.(); };
(async () => {
  let free = fresh();
  if (hold) {
    const codes = [];
    await fs.promises.rm(p('d'), { recursive: true }).catch((e) => codes.push(e.code));
    const start = Date.now();
    await fs.promises.rm(p('d'), { recursive: true, maxRetries: 2, retryDelay: 20 }).catch((e) => codes.push(e.code));
    // (the waits are 20 and 40 ms)
    if (codes.length !== 2 || codes[0] !== codes[1] || Date.now() - start < 55) say('bad', codes, Date.now() - start);
  }
  setTimeout(() => free?.(), 60);
  await pr('promise', () => fs.promises.rm(p('d'), { recursive: true, maxRetries: 9, retryDelay: 20 }).then(() => fs.existsSync(p('d'))));
  free = fresh();
  setTimeout(() => free?.(), 60);
  await new Promise((r) => fs.rm(p('d'), { recursive: true, maxRetries: 9, retryDelay: 20 }, (e) => { say('callback', e, fs.existsSync(p('d'))); r(); }));
})();

// Replaced members on node:fs (both data values and getters), security guard on rm with lying lstat,
// Buffer.prototype.toString override, and late-added option keys.
// node: 24.22.1
// stress-every: 40
'use strict';
const fs = require('node:fs');
const fsp = require('node:fs/promises');
const { p, say } = require('./lib/kit')('fs async replaced');

fs.writeFileSync(p('f'), 'hello');

(async () => {
  // 1. Replaced fs.open / fs.write / fs.fsync / fs.close called by fs.writeFile (data AND getter!).
  for (const asGetter of [false, true]) {
    for (const member of ['open', 'write', 'fsync', 'close']) {
      const origDesc = Object.getOwnPropertyDescriptor(fs, member);
      const orig = origDesc.value;
      let calls = 0;
      const wrapped = function (...args) {
        calls++;
        return Reflect.apply(orig, this, args);
      };
      if (asGetter) {
        Object.defineProperty(fs, member, {
          configurable: true,
          enumerable: true,
          get() { return wrapped; },
        });
      } else {
        fs[member] = wrapped;
      }
      try {
        await new Promise((r, j) => fs.writeFile(p('wf'), 'hi', { flush: true }, (e) => e ? j(e) : r()));
      } finally {
        Object.defineProperty(fs, member, origDesc);
      }
      say('writeFile replaced', member, asGetter ? 'getter' : 'data', calls);
    }
  }

  // 2. Replaced fs.writeFile called by fs.appendFile (data and getter).
  for (const asGetter of [false, true]) {
    const origDesc = Object.getOwnPropertyDescriptor(fs, 'writeFile');
    let calls = 0;
    const wrapped = function (...args) {
      calls++;
      return Reflect.apply(origDesc.value, this, args);
    };
    if (asGetter) {
      Object.defineProperty(fs, 'writeFile', { configurable: true, enumerable: true, get() { return wrapped; } });
    } else {
      fs.writeFile = wrapped;
    }
    try {
      await new Promise((r, j) => fs.appendFile(p('af'), 'x', (e) => e ? j(e) : r()));
    } finally {
      Object.defineProperty(fs, 'writeFile', origDesc);
    }
    say('appendFile replaced writeFile', asGetter ? 'getter' : 'data', calls);
  }

  // 3. Replaced fs.open / fs.close called by fs.truncate; replaced fs.openSync / ftruncateSync / closeSync by truncateSync.
  {
    const log = [];
    const origOpen = fs.open, origClose = fs.close;
    fs.open = function (...a) { log.push('open'); return origOpen.apply(this, a); };
    fs.close = function (...a) { log.push('close'); return origClose.apply(this, a); };
    try {
      await new Promise((r, j) => fs.truncate(p('f'), 3, (e) => e ? j(e) : r()));
    } finally {
      fs.open = origOpen;
      fs.close = origClose;
    }
    say('truncate replaced', log.join(), fs.readFileSync(p('f'), 'utf8'));

    const slog = [];
    const o1 = fs.openSync, o2 = fs.ftruncateSync, o3 = fs.closeSync;
    fs.openSync = function (...a) { slog.push('openSync'); return o1.apply(this, a); };
    fs.ftruncateSync = function (...a) { slog.push('ftruncateSync'); return o2.apply(this, a); };
    fs.closeSync = function (...a) { slog.push('closeSync'); return o3.apply(this, a); };
    try {
      fs.truncateSync(p('f'), 2);
    } finally {
      fs.openSync = o1; fs.ftruncateSync = o2; fs.closeSync = o3;
    }
    say('truncateSync replaced', slog.join(), fs.readFileSync(p('f'), 'utf8'));
  }

  // 4. Replaced fs.access called by fs.exists; replaced fs.exists called by promisify(fs.exists).
  {
    const util = require('node:util');
    const pExists = util.promisify(fs.exists);
    const origAccess = fs.access;
    let hits = 0, argLen = 0;
    fs.access = function (...a) { hits++; argLen = a.length; a[a.length - 1](null); };
    let r1;
    try {
      r1 = await new Promise((r) => fs.exists(p('nope'), r));
    } finally {
      fs.access = origAccess;
    }
    say('exists replaced access', r1, hits, argLen);

    const origExists = fs.exists;
    let ehits = 0;
    fs.exists = function (path, cb) { ehits++; cb(true); };
    let r2;
    try {
      r2 = await pExists(p('nope'));
    } finally {
      fs.exists = origExists;
    }
    say('promisify(exists) replaced exists', r2, ehits);
  }

  // 5. Replaced fs.lstat returning isDirectory()=true on a file fails with ERR_FS_EISDIR and keeps file.
  {
    fs.writeFileSync(p('keepfile'), 'precious');
    const origLstat = fs.lstat;
    let lhits = 0;
    fs.lstat = (path, cb) => { lhits++; cb(null, { isDirectory: () => true }); };
    let cbErr, pErr;
    try {
      cbErr = await new Promise((r) => fs.rm(p('keepfile'), (e) => r(e)));
      pErr = await fsp.rm(p('keepfile')).then(() => null, (e) => e);
    } finally {
      fs.lstat = origLstat;
    }
    say('rm replaced lstat cb', cbErr?.code, fs.existsSync(p('keepfile')), lhits);
    say('rm replaced lstat promise', pErr?.code, fs.existsSync(p('keepfile')));
  }

  // 6. Buffer.prototype.toString override (never print while prototype is mutated!).
  {
    fs.writeFileSync(p('ts'), 'AB');
    const origToString = Buffer.prototype.toString;
    const recorded = [];
    Buffer.prototype.toString = function (enc) {
      recorded.push(enc);
      return 'CUSTOM:' + origToString.call(this, enc);
    };
    let r1, r2, r3, r4;
    try {
      r1 = await fsp.readFile(p('ts'), 'utf8');
      r2 = await fsp.readFile(p('ts'), 'hex');
      r3 = await new Promise((r, j) => fs.readFile(p('ts'), 'utf8', (e, v) => e ? j(e) : r(v)));
      r4 = await new Promise((r, j) => fs.readFile(p('ts'), 'latin1', (e, v) => e ? j(e) : r(v)));
    } finally {
      Buffer.prototype.toString = origToString;
    }
    say('toString override', r1, r2, r3, r4, recorded.join());
  }

  // 7. Late-added option key via getter on options object (before & after read order).
  {
    fs.writeFileSync(p('late'), 'XY');
    const opts1 = {
      get flag() {
        opts1.encoding = 'hex';
        return 'r';
      },
    };
    const out1 = await new Promise((r, j) => fs.readFile(p('late'), opts1, (e, v) => e ? j(e) : r(v)));
    say('late encoding after read', out1);

    const opts2 = {
      get encoding() {
        opts2.flag = 'wx';
        return 'utf8';
      },
    };
    const out2 = await new Promise((r) => fs.readFile(p('late'), opts2, (e) => r(e?.code)));
    say('late flag before read', out2);
  }
})();

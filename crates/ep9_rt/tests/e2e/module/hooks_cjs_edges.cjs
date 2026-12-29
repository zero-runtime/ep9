// stress-every: 20
// node: 24.22.1
// CJS-focused edge cases for Module.registerHooks(): require & require.resolve chaining,
// Proxy/getter options & return values, nextLoad URL remapping, binary source decoding in CJS,
// re-entrant register/deregister during require, throwing hooks, and builtin hook overrides.
'use strict';
const Module = require('node:module');
const { registerHooks, createRequire } = Module;
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { pathToFileURL } = require('node:url');

const dir = fs.mkdtempSync(path.join(fs.realpathSync.native(os.tmpdir()), 'ep9-hooks-cjs-'));
const clean = (s) => String(s)
  .replaceAll('\\\\?\\', '')
  .replaceAll(pathToFileURL(dir).href, '<url>')
  .replaceAll(dir, '<dir>')
  .replaceAll('\\', '/');
const attempt = (label, fn) => {
  try {
    print(label, 'OK', clean(fn()));
  } catch (e) {
    print(label, 'ERR', e.name, e.code, clean(e.message).split('\n')[0]);
  }
};

try {
  const fA = path.join(dir, 'a.cjs');
  const fB = path.join(dir, 'b.cjs');
  const fJson = path.join(dir, 'j.json');
  fs.writeFileSync(fA, 'module.exports = "from-A";');
  fs.writeFileSync(fB, 'module.exports = "from-B";');
  fs.writeFileSync(fJson, '{"k":"from-json"}');
  const req = createRequire(path.join(dir, 'entry.cjs'));

  // 1. nextLoad remapping URL to a different file on disk, plus binary Buffer/ArrayBuffer/DataView/SAB sources.
  const sab = new SharedArrayBuffer(19);
  new Uint8Array(sab).set(new TextEncoder().encode('module.exports=303;'));
  const h1 = registerHooks({
    resolve(spec, ctx, next) {
      if (spec.startsWith('cjsbin:')) {
        return { url: spec, format: spec.endsWith('json') ? 'json' : 'commonjs', shortCircuit: true };
      }
      return next(spec, ctx);
    },
    load(u, ctx, next) {
      if (u === pathToFileURL(fA).href) {
        return next(pathToFileURL(fB).href, ctx);
      }
      if (u === 'cjsbin:ab') {
        return { format: 'commonjs', source: new TextEncoder().encode('module.exports=101;').buffer, shortCircuit: true };
      }
      if (u === 'cjsbin:dv') {
        return { format: 'commonjs', source: new DataView(new TextEncoder().encode('module.exports=202;').buffer), shortCircuit: true };
      }
      if (u === 'cjsbin:sab') {
        return { format: 'commonjs', source: sab, shortCircuit: true };
      }
      if (u === 'cjsbin:bom-json') {
        const bytes = new Uint8Array([0xEF, 0xBB, 0xBF, ...new TextEncoder().encode('{"ok":404}')]);
        return { format: 'json', source: bytes, shortCircuit: true };
      }
      return next(u, ctx);
    },
  });
  print('remap-load', req('./a.cjs'));
  print('cjs-bin', req('cjsbin:ab'), req('cjsbin:dv'), req('cjsbin:sab'), req('cjsbin:bom-json').ok);
  h1.deregister();

  // 2. Proxy options passed to require.resolve() with active resolve hook.
  const optLog = [];
  const optsProxy = new Proxy({ paths: [dir] }, {
    get(t, p, r) {
      optLog.push(String(p));
      return Reflect.get(t, p, r);
    },
  });
  const h2 = registerHooks({
    resolve(spec, ctx, next) {
      return next(spec, ctx);
    },
  });
  print('resolve-proxy', clean(req.resolve('./b.cjs', optsProxy)), optLog.join(','));
  h2.deregister();

  // 3. Re-entrant deregister & register inside CJS require hook.
  const reLog = [];
  let hA, hB, hC;
  hA = registerHooks({
    resolve(s, c, n) {
      reLog.push('A:' + s);
      return { url: 're:' + s, format: 'commonjs', shortCircuit: true };
    },
    load(u, c, n) {
      reLog.push('LA:' + u);
      return { format: 'commonjs', source: `module.exports = ${JSON.stringify(u)};`, shortCircuit: true };
    },
  });
  hB = registerHooks({
    resolve(s, c, n) {
      reLog.push('B:' + s);
      if (s === 'one') {
        hA.deregister();
        hC = registerHooks({
          resolve(s2, c2, n2) {
            reLog.push('C:' + s2);
            return { url: 'C:' + s2, format: 'commonjs', shortCircuit: true };
          },
          load(u2, c2, n2) {
            reLog.push('LC:' + u2);
            return { format: 'commonjs', source: `module.exports = ${JSON.stringify(u2)};`, shortCircuit: true };
          },
        });
      }
      return n(s, c);
    },
  });
  const r1 = req('one');
  hB.deregister();
  const r2 = req('two');
  hC.deregister();
  print('cjs-reentrant', r1, r2, reLog.join(','));

  // 4. Throwing hook cleans up require.cache so a retry succeeds cleanly.
  let shouldThrow = true;
  const hThrow = registerHooks({
    resolve(s, c, n) {
      if (s === 'flaky:mod') return { url: 'flaky:mod', format: 'commonjs', shortCircuit: true };
      return n(s, c);
    },
    load(u, c, n) {
      if (u === 'flaky:mod') {
        if (shouldThrow) {
          shouldThrow = false;
          throw new RangeError('load-boom');
        }
        return { format: 'commonjs', source: 'module.exports = "recovered";', shortCircuit: true };
      }
      return n(u, c);
    },
  });
  attempt('flaky-1', () => req('flaky:mod'));
  attempt('flaky-2', () => req('flaky:mod'));
  hThrow.deregister();

  // 5. Builtin override returning non-builtin format vs builtin format in CJS.
  const hBuiltin = registerHooks({
    load(u, c, n) {
      if (u === 'node:dns') {
        return { format: 'commonjs', source: 'exports.custom = 999;', shortCircuit: true };
      }
      return n(u, c);
    },
  });
  print('builtin-override', req('dns').custom, req('node:dns').custom);
  hBuiltin.deregister();
  print('builtin-cached', req('node:dns').custom, typeof req('node:dns').lookup);
  delete require.cache['dns'];
  print('builtin-restored', typeof req('node:dns').lookup);
} finally {
  fs.rmSync(dir, { recursive: true, force: true });
}

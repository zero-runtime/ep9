// stress-every: 20
// node: 24.22.1
// Edge cases for Module.registerHooks(): descriptor/class shapes, Proxy & getter read orders,
// re-entrant register/deregister, shortCircuit & catching next(), context merging, binary source
// decoding, data: MIME variants, import.meta.resolve, monkey-patch isolation, vm & worker_threads.
import Module, { registerHooks, createRequire } from 'node:module';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import url from 'node:url';
import vm from 'node:vm';
import { Worker } from 'node:worker_threads';

const dir = fs.mkdtempSync(path.join(fs.realpathSync.native(os.tmpdir()), 'ep9-hooks-edges-'));
const clean = (s) => String(s)
  .replaceAll('\\\\?\\', '')
  .replaceAll(url.pathToFileURL(dir).href, '<url>')
  .replaceAll(dir, '<dir>')
  .replaceAll('\\', '/');

const attempt = async (label, fn) => {
  try {
    print(label, 'OK', clean(await fn()));
  } catch (e) {
    print(label, 'ERR', e.name, e.code, clean(e.message).split('\n')[0]);
  }
};

try {
  // 1. registerHooks() argument read order, primitives, falsy hooks, `new registerHooks`, ModuleHooks shape.
  const regLog = [];
  await attempt('reg-getter-order', () => registerHooks({
    get resolve() { regLog.push('get-resolve'); return 123; },
    get load() { regLog.push('get-load'); return 456; },
  }));
  print('reg-getter-log', regLog.join(','));

  const hPrim = registerHooks(42);
  hPrim.deregister();
  const hFalsy = registerHooks({ resolve: false, load: 0 });
  hFalsy.deregister();
  const hNew = new registerHooks({ resolve: (s, c, n) => n(s, c) });
  const hProto = Object.getPrototypeOf(hNew);
  const hDescs = Object.getOwnPropertyDescriptors(hNew);
  print('hook-shape',
    Object.isFrozen(hNew),
    Object.keys(hNew).join(','),
    Reflect.ownKeys(hNew).length,
    typeof Reflect.ownKeys(hNew)[2],
    hDescs.resolve.writable, hDescs.resolve.enumerable, hDescs.resolve.configurable,
    hProto.constructor.name, hProto.constructor.length,
    hNew.deregister.name, hNew.deregister.length,
    hPrim.resolve, hPrim.load, hFalsy.resolve, hFalsy.load,
  );
  // deregister on wrong `this`
  hNew.deregister.call({});
  await attempt('dereg-null', () => hNew.deregister.call(null));
  await attempt('dereg-undef', () => hNew.deregister.call(undefined));
  hNew.deregister();

  // Direct `new ModuleHooks(r, l)` via constructor
  let directHits = 0;
  const hDirect = new hProto.constructor((s, c, n) => { directHits++; return n(s, c); }, undefined);
  import.meta.resolve('node:path');
  hDirect.deregister();
  import.meta.resolve('node:path');
  print('direct-ctor', directHits);

  // 2. Proxy returned from resolve/load: exact property read order and throwing getters.
  const proxyLog = [];
  const hProxy = registerHooks({
    resolve(s, c, n) {
      if (s === 'proxy:ok') {
        return new Proxy({}, {
          get(_, p) {
            proxyLog.push('r:' + String(p));
            if (p === 'shortCircuit') return true;
            if (p === 'url') return 'proxy:ok';
            if (p === 'format') return 'commonjs';
            if (p === 'importAttributes') return undefined;
          },
        });
      }
      if (s === 'proxy:throw-sc') {
        return { get shortCircuit() { throw new RangeError('boom-sc'); } };
      }
      if (s === 'proxy:throw-url') {
        return { shortCircuit: true, get url() { throw new RangeError('boom-url'); } };
      }
      if (s === 'proxy:bad-ctor') {
        return {
          shortCircuit: true,
          url: { get constructor() { throw new RangeError('boom-ctor'); } },
        };
      }
      return n(s, c);
    },
    load(u, c, n) {
      if (u === 'proxy:ok') {
        return new Proxy({}, {
          get(_, p) {
            proxyLog.push('l:' + String(p));
            if (p === 'shortCircuit') return true;
            if (p === 'source') return 'module.exports = 77;';
            if (p === 'format') return 'commonjs';
          },
        });
      }
      return n(u, c);
    },
  });
  const req = createRequire(path.join(dir, 'entry.cjs'));
  print('proxy-val', req('proxy:ok'), proxyLog.join(','));
  await attempt('proxy-throw-sc', () => req('proxy:throw-sc'));
  await attempt('proxy-throw-url', () => req('proxy:throw-url'));
  await attempt('proxy-bad-ctor', () => req('proxy:bad-ctor'));
  hProxy.deregister();

  // 3. Catching next() throw (no shortCircuit needed), multiple next() calls, context merging,
  // and returning undefined/null/primitive after next vs without next.
  const ctxLog = [];
  const ctxSym = Symbol('ctx-extra');
  const hMerge1 = registerHooks({
    resolve(s, c, n) {
      if (s === 'merge:test') {
        ctxLog.push(['inner', c.extra, c[ctxSym], c.hidden].join(':'));
        return { url: 'virtual:merge', shortCircuit: true };
      }
      return n(s, c);
    },
    load(u, c, n) {
      if (u === 'virtual:merge') return { format: 'module', source: 'export default 99;', shortCircuit: true };
      if (u === 'virtual:caught') return { format: 'module', source: 'export default 101;', shortCircuit: true };
      return n(u, c);
    },
  });
  const hMerge2 = registerHooks({
    resolve(s, c, n) {
      if (s === 'merge:test') {
        const extra = { extra: 42, [ctxSym]: 'yes' };
        Object.defineProperty(extra, 'hidden', { value: 'no', enumerable: false });
        const r = n(s, extra);
        ctxLog.push(['outer-after', c.extra, c[ctxSym], c.hidden].join(':'));
        return r;
      }
      if (s === 'catch:next') {
        try { n('definitely-missing-module-xyz', c); } catch {}
        return { url: 'virtual:caught' }; // no shortCircuit: next() was called
      }
      if (s === 'multi:next') {
        n('node:path', c);
        return n('node:os', c);
      }
      if (s === 'ret:undef-after') { n('node:path', c); return undefined; }
      if (s === 'ret:null-after') { n('node:path', c); return null; }
      if (s === 'ret:prim-no') return 42;
      if (s === 'ret:prim-after') { n('node:path', c); return 42; }
      return n(s, c);
    },
  });
  print('merge-res', (await import('merge:test')).default, ctxLog.join('|'));
  print('catch-next', (await import('catch:next')).default);
  print('multi-next', typeof (await import('multi:next')).platform);
  await attempt('ret-undef-after', () => import('ret:undef-after'));
  await attempt('ret-null-after', () => import('ret:null-after'));
  await attempt('ret-prim-no', () => import('ret:prim-no'));
  await attempt('ret-prim-after', () => import('ret:prim-after'));
  hMerge1.deregister();
  hMerge2.deregister();

  // 4. Frozen load result (strict assignment on decode), null/undefined load returns.
  for (const [label, loadFn] of [
    ['load-frozen-buf', () => Object.freeze({ format: 'module', source: new TextEncoder().encode('export default 1;'), shortCircuit: true })],
    ['load-undef-after', (u, c, n) => { n(u, c); return undefined; }],
    ['load-null-no', () => null],
    ['load-prim-after', (u, c, n) => { n(u, c); return 7; }],
  ]) {
    const hh = registerHooks({ load: loadFn });
    await attempt(label, () => import('data:text/javascript,export default 1//' + label));
    hh.deregister();
  }

  // 5. Re-entrant registerHooks and deregister inside a hook.
  const reLog = [];
  let hInner, hOuter, hLate;
  hInner = registerHooks({
    resolve(s, c, n) {
      reLog.push('inner:' + s);
      return { url: 're:' + s, shortCircuit: true };
    },
    load(u, c, n) {
      reLog.push('load-inner:' + u);
      return { format: 'module', source: `export default ${JSON.stringify(u)};`, shortCircuit: true };
    },
  });
  hOuter = registerHooks({
    resolve(s, c, n) {
      reLog.push('outer:' + s);
      if (s === 'first') {
        // Deregister inner AND register late during in-flight chain: current chain keeps snapshot!
        hInner.deregister();
        hLate = registerHooks({
          resolve(s2, c2, n2) {
            reLog.push('late:' + s2);
            return { url: 'late:' + s2, shortCircuit: true };
          },
          load(u2, c2, n2) {
            reLog.push('load-late:' + u2);
            return { format: 'module', source: `export default ${JSON.stringify(u2)};`, shortCircuit: true };
          },
        });
      }
      return n(s, c);
    },
  });
  const re1 = (await import('first')).default;
  hOuter.deregister();
  const re2 = (await import('second')).default;
  hLate.deregister();
  print('reentrant', re1, re2, reLog.join(','));

  // 6. Binary source decoding: ArrayBuffer, SharedArrayBuffer, DataView, subview Uint8Array, BOM & invalid UTF-8.
  const enc = (s) => new TextEncoder().encode(s);
  const sab = new SharedArrayBuffer(18);
  new Uint8Array(sab).set(enc('export default 12;'));
  const badUtf8 = new Uint8Array([
    0xEF, 0xBB, 0xBF, // UTF-8 BOM (stripped by TextDecoder)
    ...enc('export default "a'),
    0xFF, // invalid byte -> U+FFFD
    ...enc('b";'),
  ]);
  const hBin = registerHooks({
    resolve(s, c, n) { return s.startsWith('bin:') ? { url: s, shortCircuit: true } : n(s, c); },
    load(u, c, n) {
      if (u === 'bin:ab') return { format: 'module', source: enc('export default 11;').buffer, shortCircuit: true };
      if (u === 'bin:sab') return { format: 'module', source: sab, shortCircuit: true };
      if (u === 'bin:dv') return { format: 'module', source: new DataView(enc('export default 13;').buffer), shortCircuit: true };
      if (u === 'bin:sub') return { format: 'module', source: new Uint8Array(enc('XXexport default 14;YY').buffer, 2, 18), shortCircuit: true };
      if (u === 'bin:bom') return { format: 'module', source: badUtf8, shortCircuit: true };
      return n(u, c);
    },
  });
  const binOut = [];
  for (const u of ['bin:ab', 'bin:sab', 'bin:dv', 'bin:sub', 'bin:bom']) {
    binOut.push((await import(u)).default);
  }
  print('bin-sources', binOut.slice(0, 4).join(','), binOut[4].length, binOut[4].charCodeAt(1).toString(16));
  hBin.deregister();

  // 7. data: URL MIME variants & bad base64 & resolve-only vs load-hook behavior.
  const hDataLoad = registerHooks({ load: (u, c, n) => n(u, c) });
  for (const [label, u, opts] of [
    ['data-upper', 'data:TEXT/JAVASCRIPT;charset=utf-8,export default 21', undefined],
    ['data-utf8', 'data:application/javascript; charset=utf8 ,export default 22', undefined],
    ['data-json', 'data:application/json,{"v":23}', { with: { type: 'json' } }],
    ['data-plain', 'data:text/plain,hello', undefined],
    ['data-bad-b64', 'data:text/javascript;base64,!!!', undefined],
  ]) {
    await attempt(label, async () => JSON.stringify((await import(u, opts)).default));
  }
  hDataLoad.deregister();
  const hDataResOnly = registerHooks({ resolve: (s, c, n) => n(s, c) });
  await attempt('data-plain-resonly', () => import('data:text/plain,hello2'));
  hDataResOnly.deregister();

  // 8. import.meta.resolve edge cases (parentURL / conditions errors, custom error).
  const hMeta = registerHooks({
    resolve(s, c, n) {
      if (s === 'meta:bad-parent') return n('node:path', { parentURL: 123 });
      if (s === 'meta:bad-conds') return n('./x.mjs', { conditions: 'not-array' });
      if (s === 'meta:custom-err') throw new RangeError('meta-boom');
      return n(s, c);
    },
  });
  await attempt('meta-bad-parent', () => import.meta.resolve('meta:bad-parent'));
  await attempt('meta-bad-conds', () => import.meta.resolve('meta:bad-conds'));
  await attempt('meta-custom-err', () => import.meta.resolve('meta:custom-err'));
  hMeta.deregister();

  // 9. Monkey-patch isolation: url / globalThis.URL / TextDecoder / JSON.parse / Buffer.from /
  // Object.assign / Array.prototype.{findIndex,splice} do NOT break hooks, while fs.readFileSync IS called.
  const diskMjs = path.join(dir, 'disk.mjs');
  const diskJson = path.join(dir, 'disk.json');
  const diskCjs = path.join(dir, 'disk.cjs');
  fs.writeFileSync(diskMjs, 'import d from "./disk.json" with { type: "json" }; export const v = d.n + 1;');
  fs.writeFileSync(diskJson, '{"n": 40}');
  fs.writeFileSync(diskCjs, 'module.exports = 55;');

  const orig = {
    gURL: globalThis.URL, uURL: url.URL, p2u: url.pathToFileURL, u2p: url.fileURLToPath,
    td: globalThis.TextDecoder, json: JSON.parse, bufFrom: Buffer.from, assign: Object.assign,
    findIdx: Array.prototype.findIndex, splice: Array.prototype.splice, read: fs.readFileSync,
  };
  let mpReads = 0;
  let mpUnexpected = 0;
  const trip = (f) => (...a) => { mpUnexpected++; return f(...a); };
  globalThis.URL = class extends orig.gURL { constructor(...a) { mpUnexpected++; super(...a); } };
  url.URL = class extends orig.uURL { constructor(...a) { mpUnexpected++; super(...a); } };
  url.pathToFileURL = trip(orig.p2u);
  url.fileURLToPath = trip(orig.u2p);
  globalThis.TextDecoder = class extends orig.td { constructor(...a) { mpUnexpected++; super(...a); } };
  JSON.parse = trip(orig.json);
  Buffer.from = trip(orig.bufFrom);
  Object.assign = trip(orig.assign);
  Array.prototype.findIndex = function (...a) { mpUnexpected++; return orig.findIdx.apply(this, a); };
  Array.prototype.splice = function (...a) { mpUnexpected++; return orig.splice.apply(this, a); };
  fs.readFileSync = (...a) => { mpReads++; return orig.read(...a); };

  let mpVal;
  try {
    const hMp = registerHooks({
      resolve(s, c, n) { return n(s, { ...c, extra: 1 }); },
      load(u, c, n) { return n(u, c); },
    });
    const m1 = await import(orig.p2u(diskMjs).href);
    const m2 = req(diskCjs);
    hMp.deregister();
    mpVal = [m1.v, m2];
  } finally {
    globalThis.URL = orig.gURL;
    url.URL = orig.uURL;
    url.pathToFileURL = orig.p2u;
    url.fileURLToPath = orig.u2p;
    globalThis.TextDecoder = orig.td;
    JSON.parse = orig.json;
    Buffer.from = orig.bufFrom;
    Object.assign = orig.assign;
    Array.prototype.findIndex = orig.findIdx;
    Array.prototype.splice = orig.splice;
    fs.readFileSync = orig.read;
  }
  print('monkey-patch', mpVal.join(','), mpReads, mpUnexpected);

  // 10. vm.runInThisContext + worker_threads isolation with registerHooks.
  const hVm = registerHooks({
    resolve(s, c, n) { return s === 'vm:mod' ? { url: 'vm:mod', shortCircuit: true } : n(s, c); },
    load(u, c, n) { return u === 'vm:mod' ? { format: 'module', source: 'export const ok = 123;', shortCircuit: true } : n(u, c); },
  });
  const vmNs = await vm.runInThisContext('import("vm:mod")', {
    filename: path.join(dir, 'vm.js'),
    importModuleDynamically: vm.constants.USE_MAIN_CONTEXT_DEFAULT_LOADER,
  });
  print('vm-hook', vmNs.ok);
  hVm.deregister();

  const workerResult = await new Promise((resolve, reject) => {
    const w = new Worker(`
      const { parentPort } = require('node:worker_threads');
      const { registerHooks } = require('node:module');
      const h = registerHooks({
        resolve(s, c, n) { return s === 'w:mod' ? { url: 'w:mod', format: 'commonjs', shortCircuit: true } : n(s, c); },
        load(u, c, n) { return u === 'w:mod' ? { format: 'commonjs', source: 'module.exports = "from-worker";', shortCircuit: true } : n(u, c); },
      });
      const v = require('w:mod');
      h.deregister();
      parentPort.postMessage(v);
    `, { eval: true });
    w.once('message', resolve);
    w.once('error', reject);
  });
  // 11. Codex round-1 regressions:
  // (a) ESM conditions Proxy iterator + non-string object with toString(),
  // (b) boxed String with percent-escaped file URL passed to nextLoad,
  // (c) patched path.isAbsolute does not poison hook URL conversion,
  // (d) UTF-16-backed string storage for ERR_MODULE_NOT_FOUND recovery and format.
  fs.mkdirSync(path.join(dir, 'node_modules', 'condpkg'), { recursive: true });
  fs.writeFileSync(path.join(dir, 'node_modules', 'condpkg', 'package.json'), JSON.stringify({
    name: 'condpkg',
    exports: { '.': { 'my-cond': './mine.mjs', 'import': './imp.mjs' } },
  }));
  fs.writeFileSync(path.join(dir, 'node_modules', 'condpkg', 'mine.mjs'), 'export default "mine";');
  fs.writeFileSync(path.join(dir, 'node_modules', 'condpkg', 'imp.mjs'), 'export default "imp";');
  const condEntry = path.join(dir, 'cond-entry.mjs');
  fs.writeFileSync(condEntry, 'import v from "condpkg"; export default v;');
  const condEntryUrl = url.pathToFileURL(condEntry).href;

  const hCondProxy = registerHooks({
    resolve(s, c, n) {
      if (s === 'condpkg') {
        const p = new Proxy(['import'], {
          get(t, k, r) {
            if (k === Symbol.iterator) return function* () { yield 'my-cond'; };
            return Reflect.get(t, k, r);
          },
        });
        return n(s, { ...c, conditions: p });
      }
      return n(s, c);
    },
  });
  const condProxyRes = (await import(condEntryUrl + '?p1')).default;
  hCondProxy.deregister();

  const hCondObj = registerHooks({
    resolve(s, c, n) {
      if (s === 'condpkg') {
        return n(s, { ...c, conditions: [{ toString() { return 'my-cond'; } }, 'import'] });
      }
      return n(s, c);
    },
  });
  const condObjRes = (await import(condEntryUrl + '?p2')).default;
  hCondObj.deregister();
  print('cond-iter', condProxyRes, condObjRes);

  const escFile = path.join(dir, 'has space.mjs');
  fs.writeFileSync(escFile, 'export default 314;');
  const escUrl = url.pathToFileURL(escFile).href;
  const hBoxedEsc = registerHooks({
    resolve(s, c, n) { return s === 'v:boxed-esc' ? { url: escUrl, shortCircuit: true } : n(s, c); },
    load(u, c, n) { return u === escUrl ? n(Object(u), c) : n(u, c); },
  });
  print('boxed-esc', (await import('v:boxed-esc')).default);
  hBoxedEsc.deregister();

  const relCjs = path.join(dir, 'rel-abs.cjs');
  fs.writeFileSync(relCjs, 'module.exports = 88;');
  const reqAbs = createRequire(path.join(dir, 'abs-entry.cjs'));
  const origIsAbs = path.isAbsolute;
  let absSeen = [];
  path.isAbsolute = () => false;
  const hAbs = registerHooks({
    resolve(s, c, n) {
      const r = n(s, c);
      if (s === './rel-abs.cjs') absSeen.push(c.parentURL.startsWith('file://'), r.url.startsWith('file://'));
      return r;
    },
  });
  try {
    reqAbs('./rel-abs.cjs');
    path.isAbsolute = origIsAbs;
    delete reqAbs.cache[relCjs];
    reqAbs('./rel-abs.cjs');
  } finally {
    path.isAbsolute = origIsAbs;
    hAbs.deregister();
  }
  print('patched-isabs', absSeen.join(','));

  const utf16Code = ('\u{1F600}ERR_MODULE_NOT_FOUND').slice(2);
  const utf16Fmt = ('\u{1F600}commonjs').slice(2);
  const hUtf16 = registerHooks({
    resolve(s, c, n) {
      if (s === 'v:utf16-recover') {
        const e = new Error('nf');
        e.code = utf16Code;
        e.url = 'file:///recovered-utf16';
        throw e;
      }
      if (s === 'v:utf16-cjs') return { url: 'v:utf16-cjs', format: utf16Fmt, shortCircuit: true };
      return n(s, c);
    },
    load(u, c, n) {
      if (u === 'v:utf16-cjs') return { format: utf16Fmt, source: 'exports.k = 9;', shortCircuit: true };
      return n(u, c);
    },
  });
  print('utf16-eq', import.meta.resolve('v:utf16-recover'), (await import('v:utf16-cjs')).k);
  hUtf16.deregister();

  // 12. Codex round-2 regressions:
  // (a) Deregistering last hook must not revive stale warmed built-in over cached redirected CJS,
  // (b) Boxed String('node:...') forwarded to nextLoad preserves String.prototype.startsWith exemption.
  const fakeDns = path.join(dir, 'fake-dns.cjs');
  fs.writeFileSync(fakeDns, 'module.exports = { fakeDns: true };');
  const reqDns = createRequire(path.join(dir, 'dns-entry.cjs'));
  const origDns = reqDns('dns');
  const hDns = registerHooks({
    resolve(s, c, n) {
      if (s === 'dns') return { url: url.pathToFileURL(fakeDns).href, format: 'commonjs', shortCircuit: true };
      return n(s, c);
    },
  });
  const hookedDns = reqDns('dns');
  hDns.deregister();
  const afterDns = reqDns('dns');
  print('dereg-builtin', Boolean(origDns.lookup), Boolean(hookedDns.fakeDns), afterDns === hookedDns, afterDns === origDns);

  let boxedHits = 0;
  const hBoxedBuiltin = registerHooks({
    load(u, c, n) {
      if (u === 'node:querystring' || u === 'node:fs') {
        boxedHits++;
        return n(new String(u), c);
      }
      return n(u, c);
    },
  });
  const boxedQs = await import('node:querystring');
  const boxedFs = reqDns('node:fs');
  hBoxedBuiltin.deregister();
  print('boxed-builtin', boxedHits, typeof boxedQs.parse, typeof boxedFs.readFileSync);

  // 13. Codex round-3 regression: inherited resolve getter deregistering a later hook mid-chain.
  let hGetter2;
  let getterCalls = 0;
  const savedResolve = new WeakMap();
  Object.defineProperty(Object.prototype, 'resolve', {
    configurable: true,
    get() {
      getterCalls++;
      if (getterCalls === 1 && hGetter2) hGetter2.deregister();
      return savedResolve.get(this);
    },
    set(v) { savedResolve.set(this, v); },
  });
  let getterOut;
  try {
    const hGetter1 = registerHooks({
      resolve(s, c, n) { return s === 'v:getter-dereg' ? { url: 'v:getter-dereg', shortCircuit: true } : n(s, c); },
    });
    hGetter2 = registerHooks({ resolve(s, c, n) { return n(s, c); } });
    getterOut = import.meta.resolve('v:getter-dereg');
    hGetter1.deregister();
  } finally {
    delete Object.prototype.resolve;
  }
  print('getter-dereg', getterOut, getterCalls);

  // 14. Codex round-4 regression: malformed non-string URLs forwarded to CJS nextLoad do not
  // coerce to relative filenames (e.g. `123` -> `"123"`).
  const badCjsFile = path.join(dir, 'cjs-url-target.cjs');
  fs.writeFileSync(badCjsFile, 'module.exports = 55;');
  const badCjsUrl = url.pathToFileURL(badCjsFile).href;
  for (const [label, arg] of [
    ['cjs-load-null', null],
    ['cjs-load-obj', {}],
    ['cjs-load-boxed-file', new String(badCjsUrl)],
    ['cjs-load-url-inst', new URL(badCjsUrl)],
  ]) {
    const hh = registerHooks({
      resolve(s, c, n) { return s === 'v:' + label ? { url: 'v:' + label, format: 'commonjs', shortCircuit: true } : n(s, c); },
      load(_u, c, n) { return n(arg, c); },
    });
    await attempt(label, () => reqDns('v:' + label));
    hh.deregister();
  }
  const origReadForNum = fs.readFileSync;
  let numReadArg = '';
  fs.readFileSync = (p, ...rest) => {
    numReadArg = typeof p + ':' + String(p);
    throw new RangeError('spy-stop');
  };
  const hNum = registerHooks({
    resolve(s, c, n) { return s === 'v:cjs-load-num' ? { url: 'v:cjs-load-num', format: 'commonjs', shortCircuit: true } : n(s, c); },
    load(_u, c, n) { return n(123, c); },
  });
  try {
    await attempt('cjs-load-num', () => reqDns('v:cjs-load-num'));
  } finally {
    fs.readFileSync = origReadForNum;
    hNum.deregister();
  }
  print('cjs-load-num-arg', numReadArg);

  // 15. Codex round-5 regressions:
  // (a) Proxy importAttributes runs all descriptor traps before reading values,
  // (b) ESM specifier coercion happens before consuming custom conditions iterator.
  const r5Log = [];
  const hAttrProxy = registerHooks({
    resolve(s, c, n) {
      if (s === 'v:attr-desc-throw') {
        const attrs = new Proxy({}, {
          ownKeys() { return ['first', 'second']; },
          getOwnPropertyDescriptor(t, k) {
            if (k === 'second') throw new RangeError('second-desc-boom');
            return { enumerable: true, configurable: true, value: 'x' };
          },
          get(t, k) { r5Log.push('get:' + String(k)); return 'x'; },
        });
        return { url: 'data:text/javascript,export default 1;', format: 'module', importAttributes: attrs, shortCircuit: true };
      }
      return n(s, c);
    },
  });
  await attempt('attr-desc-throw', () => import('v:attr-desc-throw'));
  hAttrProxy.deregister();
  print('attr-desc-log', r5Log.join(','));

  const condOrderLog = [];
  const hCondOrder = registerHooks({
    resolve(s, c, n) {
      if (s === 'v:cond-order') {
        const spec = { [Symbol.toPrimitive]() { condOrderLog.push('spec'); return 'condpkg'; } };
        const conds = new Proxy(['import'], {
          get(t, k, r) {
            if (k === Symbol.iterator) return function* () { condOrderLog.push('iter'); yield 'my-cond'; };
            return Reflect.get(t, k, r);
          },
        });
        return n(spec, { ...c, parentURL: condEntryUrl, conditions: conds });
      }
      return n(s, c);
    },
  });
  const condOrderRes = (await import('v:cond-order')).default;
  hCondOrder.deregister();
  print('cond-order', condOrderRes, condOrderLog[0], condOrderLog.includes('iter'));

  print('worker-hook', workerResult);
} finally {
  fs.rmSync(dir, { recursive: true, force: true });
}

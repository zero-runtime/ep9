// stress-every: 12
// node: 24.22.1
// Edge cases for `_findPath` live path reads & oversized length, wildcard `*` expansion limit,
// `format: null` through CJS resolve/load hooks, and `TextDecoder` global isolation on `registerHooks`.
'use strict';
const origArrayJoin = Array.prototype.join;
Array.prototype.join = function () { throw new Error('cold-join-patched'); };
const Module = require('node:module');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { pathToFileURL } = require('node:url');

let coldJoinOut = 'NO-THROW';
try {
  Module._resolveFilename(path.join(os.tmpdir(), 'ep9-cold-missing-xyz.js'), { filename: 'cold-parent.js' });
} catch (e) {
  coldJoinOut = e.name + ':' + (e.code || '') + ':' + origArrayJoin.call(e.requireStack, ',');
} finally {
  Array.prototype.join = origArrayJoin;
}
print('cold-patched-join', coldJoinOut);

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-codex-edges-'));
const realDir = fs.realpathSync.native(dir).replaceAll('\\\\?\\', '');
const clean = (s) => String(s)
  .replaceAll('\\\\?\\', '')
  .replaceAll(realDir, '<tmp>')
  .replaceAll(dir, '<tmp>')
  .replaceAll('\\', '/');

try {
  // 1a. `_findPath` live read: getter on `paths[0]` returns `null` during join, then `d2` during search.
  // Cache key uses Array.prototype.join (null -> ""), NOT literal "null".
  const d1 = path.join(dir, 'd1');
  const d2 = path.join(dir, 'd2');
  fs.mkdirSync(d1);
  fs.mkdirSync(d2);
  fs.writeFileSync(path.join(d1, 't.js'), 'module.exports = "from-d1";');
  fs.writeFileSync(path.join(d2, 't.js'), 'module.exports = "from-d2";');
  let reads = 0;
  const mutPaths = {
    length: 1,
    get 0() {
      reads++;
      return reads === 1 ? null : d2;
    },
  };
  const found = Module._findPath('./t.js', mutPaths);
  const literalNull = Module._findPath('./t.js', ['null']);
  print('findPath-live', clean(found), reads, literalNull);

  // 1b. `_findPath` oversized length throws TypeError (never OOM-aborts).
  try {
    Module._findPath('./t.js', { length: 1e12 });
    print('findPath-huge', 'NO-THROW');
  } catch (e) {
    print('findPath-huge', e.name);
  }

  // 1c. `trySelfParentPath` throwing `process.cwd` (call, Symbol, or getter) does not leak a pending exception,
  // and `_preloadModules` restores `isPreloading` if a `process.cwd` getter throws.
  const origCwdDesc = Object.getOwnPropertyDescriptor(process, 'cwd');
  process.cwd = () => { throw new Error('boom-cwd'); };
  const absT = path.join(d1, 't.js');
  const resolvedAfterThrow = Module._resolveFilename(absT, { id: '<repl>' });
  process.cwd = () => Symbol('bad-cwd');
  const resolvedAfterSym = Module._resolveFilename(absT, { id: '<repl>' });
  Object.defineProperty(process, 'cwd', {
    configurable: true,
    get() { throw new Error('boom-cwd-getter'); },
  });
  const resolvedAfterGetter = Module._resolveFilename(absT, { id: '<repl>' });
  let preloadErr = 'NONE';
  try {
    Module._preloadModules(['nonexistent']);
  } catch (e) {
    preloadErr = e.message;
  }
  Object.defineProperty(process, 'cwd', origCwdDesc);
  print('repl-cwd-throw', clean(resolvedAfterThrow), clean(resolvedAfterSym), clean(resolvedAfterGetter), preloadErr, module.isPreloading);

  // 1d. Custom `Module._stat` returning `null` or BigInt for missing/dir paths.
  const origStat = Module._stat;
  Module._stat = (p) => {
    const rc = origStat(p);
    return rc < 0 ? null : rc;
  };
  for (const k of Object.keys(Module._pathCache)) delete Module._pathCache[k];
  const statNullFound = Module._findPath('./t', [d1]);
  Module._stat = (p) => {
    const rc = origStat(p);
    return rc === 1 ? 1n : rc;
  };
  for (const k of Object.keys(Module._pathCache)) delete Module._pathCache[k];
  const statBigIntDir = Module._findPath('./d1', [dir]);
  Module._stat = origStat;
  print('stat-null-fallback', clean(statNullFound), statBigIntDir);

  // 1e. `new Module` respects inherited setters on `Module.prototype`, including ones installed
  // during a patched `path.dirname`.
  const setterLog = [];
  Object.defineProperty(Module.prototype, 'path', {
    configurable: true,
    set(v) { setterLog.push('path:' + v); },
    get() { return 'getter-path'; },
  });
  const mWithSetter = new Module('/a/b.js');
  delete Module.prototype.path;
  const origDirname = path.dirname;
  path.dirname = (p) => {
    Object.defineProperty(Module.prototype, 'id', {
      configurable: true,
      set(v) { setterLog.push('BAD-id:' + v); },
    });
    Object.defineProperty(Module.prototype, 'path', {
      configurable: true,
      set(v) { setterLog.push('mid-path:' + v); },
    });
    return origDirname(p);
  };
  let mMid;
  try {
    mMid = new Module('/c/d.js');
  } finally {
    path.dirname = origDirname;
    delete Module.prototype.id;
    delete Module.prototype.path;
  }
  print('ctor-setters', setterLog.join(','), mWithSetter.id, Object.hasOwn(mWithSetter, 'path'), mMid.id, Object.hasOwn(mMid, 'path'));

  // 1f. `Module._preloadModules` re-reads `requests.length` on each iteration.
  const preLog = [];
  globalThis.__ep9PreLog = preLog;
  const preA = path.join(dir, 'pre-a.js');
  const preB = path.join(dir, 'pre-b.js');
  const preC = path.join(dir, 'pre-c.js');
  fs.writeFileSync(preA, 'globalThis.__ep9PreLog.push("A"); globalThis.__ep9PreReqs.pop(); globalThis.__ep9PreReqs.push(' + JSON.stringify(preC) + ');');
  fs.writeFileSync(preB, 'globalThis.__ep9PreLog.push("B");');
  fs.writeFileSync(preC, 'globalThis.__ep9PreLog.push("C");');
  const preReqs = [preA, preB];
  globalThis.__ep9PreReqs = preReqs;
  Module._preloadModules(preReqs);
  delete globalThis.__ep9PreLog;
  delete globalThis.__ep9PreReqs;
  print('preload-dynamic', preLog.join(','));

  // 2. Wildcard `*` expansion exceeding VM string limit throws catchable RangeError.
  const bigDir = path.join(dir, 'node_modules', 'bigstar');
  fs.mkdirSync(bigDir, { recursive: true });
  fs.writeFileSync(
    path.join(bigDir, 'package.json'),
    JSON.stringify({ name: 'bigstar', exports: { './*': './' + '*'.repeat(30000) } }),
  );
  const reqBig = Module.createRequire(path.join(dir, 'app.js'));
  const origLoad = Module._load;
  Module._load = function () { return Reflect.apply(origLoad, this, arguments); };
  try {
    reqBig.resolve('bigstar/' + 'a'.repeat(30000));
    print('bigstar', 'NO-THROW');
  } catch (e) {
    print('bigstar', e.name);
  }
  Module._load = origLoad;

  // 3 & 4. `registerHooks` ignores a getter on `globalThis.TextDecoder`, preserves `format: null`,
  // and JSON load hooks preserve lone UTF-16 surrogates (even with a leading BOM).
  const tdDesc = Object.getOwnPropertyDescriptor(globalThis, 'TextDecoder');
  let tdGetterCalled = 0;
  Object.defineProperty(globalThis, 'TextDecoder', {
    configurable: true,
    get() {
      tdGetterCalled++;
      return tdDesc.value;
    },
  });
  let seenFmt = 'NOT-CALLED';
  const seenSurrogates = [];
  const hook = Module.registerHooks({
    resolve(specifier, context, next) {
      if (specifier === 'virtual-null-fmt') {
        return {
          url: pathToFileURL(path.join(dir, 'virtual-null.js')).href,
          format: null,
          shortCircuit: true,
        };
      }
      if (specifier === 'virtual-surrogate-json') {
        return {
          url: pathToFileURL(path.join(dir, 'surrogate.json')).href,
          format: 'json',
          shortCircuit: true,
        };
      }
      if (specifier === '\uD800' || specifier === '\uD801') {
        const hex = specifier.charCodeAt(0).toString(16);
        seenSurrogates.push(hex);
        return {
          url: pathToFileURL(path.join(dir, 'sur-' + hex + '.js')).href,
          format: 'commonjs',
          shortCircuit: true,
        };
      }
      return next(specifier, context);
    },
    load(url, context, next) {
      if (url.endsWith('/virtual-null.js')) {
        seenFmt = context.format === null ? 'null' : String(context.format);
        return {
          format: 'commonjs',
          source: 'module.exports = "null-fmt-ok";',
          shortCircuit: true,
        };
      }
      if (url.endsWith('/surrogate.json')) {
        return {
          format: 'json',
          source: '\uFEFF{"v":"\uD800"}',
          shortCircuit: true,
        };
      }
      if (url.endsWith('/sur-d800.js')) {
        return { format: 'commonjs', source: 'module.exports = "d800";', shortCircuit: true };
      }
      if (url.endsWith('/sur-d801.js')) {
        return { format: 'commonjs', source: 'module.exports = "d801";', shortCircuit: true };
      }
      return next(url, context);
    },
  });
  Object.defineProperty(globalThis, 'TextDecoder', tdDesc);
  const loaded = require('virtual-null-fmt');
  const jsonLoaded = require('virtual-surrogate-json');
  const s1 = require('\uD800');
  const s2 = require('\uD801');
  const s1Again = require('\uD800');
  hook.deregister();
  print('hook-null-fmt', loaded, seenFmt, tdGetterCalled);
  print('hook-json-surrogate', jsonLoaded.v.length, jsonLoaded.v.charCodeAt(0).toString(16));
  print('hook-surrogate-req', s1, s2, s1Again, seenSurrogates.join(','));

  // 5. `Reflect.construct(Module, ['x'], F)` with `F.prototype = null` uses `Object.prototype`.
  function NullProtoCtor() {}
  NullProtoCtor.prototype = null;
  const nullProtoMod = Reflect.construct(Module, ['x'], NullProtoCtor);
  print('ctor-null-proto', Object.getPrototypeOf(nullProtoMod) === Object.prototype, nullProtoMod instanceof Module);

  // 6. Distinct lone-surrogate virtual filenames do not collapse in `Module._cache` or `require.resolve`.
  const origRF = Module._resolveFilename;
  const origJsExt = Module._extensions['.js'];
  try {
    Module._resolveFilename = function (req, parent, isMain, opts) {
      if (req === 'v-d800') return '\uD800.js';
      if (req === 'v-d801') return '\uD801.js';
      return origRF.call(this, req, parent, isMain, opts);
    };
    Module._extensions['.js'] = function (m, filename) {
      if (filename === '\uD800.js') { m.exports = 'exp-d800'; return; }
      if (filename === '\uD801.js') { m.exports = 'exp-d801'; return; }
      return origJsExt.call(this, m, filename);
    };
    const r0 = require.resolve('v-d800');
    const r1 = require.resolve('v-d801');
    const e0 = require('v-d800');
    const e1 = require('v-d801');
    const e0Again = require('v-d800');
    print('virtual-surrogate-cache', r0.charCodeAt(0).toString(16), r1.charCodeAt(0).toString(16), e0, e1, e0Again);
  } finally {
    Module._resolveFilename = origRF;
    Module._extensions['.js'] = origJsExt;
    delete Module._cache['\uD800.js'];
    delete Module._cache['\uD801.js'];
  }

  // 7. `Module._preloadModules` reads `parent.require` BEFORE evaluating `requests[i]`.
  const origProtoReq = Module.prototype.require;
  const orderLog = [];
  try {
    Module.prototype.require = function (id) {
      orderLog.push('orig:' + id);
    };
    const reqsOrder = [undefined, 'second'];
    Object.defineProperty(reqsOrder, 0, {
      configurable: true,
      get() {
        Module.prototype.require = function (id) {
          orderLog.push('patched:' + id);
        };
        return 'first';
      },
    });
    Module._preloadModules(reqsOrder);
  } finally {
    Module.prototype.require = origProtoReq;
  }
  print('preload-eval-order', orderLog.join(','));

  // 8. `Module._resolveFilename` stops when `options.paths` is truncated by `_nodeModulePaths`.
  const pkgBase = path.join(dir, 'trunc-pkg');
  const pkgTarget = path.join(pkgBase, 'node_modules', 'tiny-trunc');
  fs.mkdirSync(pkgTarget, { recursive: true });
  fs.writeFileSync(path.join(pkgTarget, 'index.js'), 'module.exports = 1;');
  const origNmp = Module._nodeModulePaths;
  const truncPaths = [pkgBase, path.join(dir, 'should-never-visit')];
  let nmpCalls = 0;
  try {
    Module._nodeModulePaths = function (from) {
      nmpCalls++;
      truncPaths.length = 1;
      return origNmp.call(this, from);
    };
    const truncResolved = Module._resolveFilename('tiny-trunc', null, false, { paths: truncPaths });
    print('resolve-trunc-paths', clean(truncResolved), nmpCalls);
  } finally {
    Module._nodeModulePaths = origNmp;
  }

  // 9. Second-reader audit regressions (B1-B16).
  // B1: constructing `Module._extensions['.js' | '.json']`.
  const extJs = path.join(dir, 'ext-b1.js');
  const extJson = path.join(dir, 'ext-b1.json');
  fs.writeFileSync(extJs, 'module.exports = 41;');
  fs.writeFileSync(extJson, '{"v":42}');
  const mJs1 = new Module(extJs);
  const rJs1 = new Module._extensions['.js'](mJs1, extJs);
  const mJs2 = new Module(extJs);
  const rJs2 = Reflect.construct(Module._extensions['.js'], [mJs2, extJs]);
  const mJson1 = new Module(extJson);
  const rJson1 = new Module._extensions['.json'](mJson1, extJson);
  print('b1-ext-construct', rJs1 instanceof Module._extensions['.js'], mJs1.exports, rJs2 instanceof Module._extensions['.js'], mJs2.exports, rJson1 instanceof Module._extensions['.json'], mJson1.exports.v);

  // B2: `_preloadModules` leaves `isPreloading === true` when `parent.require` throws (reset via `[]`).
  const preBefore = module.isPreloading;
  let preThrowCode = 'NONE';
  try { Module._preloadModules(['definitely-missing-b2-preload']); } catch (e) { preThrowCode = e.code; }
  const preAfterThrow = module.isPreloading;
  Module._preloadModules([]);
  print('b2-preload-flag', preBefore, preThrowCode, preAfterThrow, module.isPreloading);

  // B3: frozen & prototype-mutated `Module._pathCache`.
  const origPC = Module._pathCache;
  let frozenPCErr = 'NONE';
  try {
    Module._pathCache = Object.freeze(Object.create(null));
    Module._findPath('./t.js', [d1]);
  } catch (e) {
    frozenPCErr = e.name;
  } finally {
    Module._pathCache = origPC;
  }
  const protoPC = Object.create(null);
  protoPC['./proto-hit-b3\0' + d1] = extJs;
  Module._pathCache = Object.create(protoPC);
  const protoHit = Module._findPath('./proto-hit-b3', [d1]);
  Module._pathCache = origPC;
  print('b3-path-cache', frozenPCErr, clean(protoHit));

  // B4: `parse_exports_request` backtracking on `@scope`, `@scope/.pkg`, `@/pkg`.
  const b4Dir = path.join(dir, 'b4');
  fs.mkdirSync(path.join(b4Dir, 'node_modules', '@scope'), { recursive: true });
  fs.mkdirSync(path.join(b4Dir, 'node_modules', '@'), { recursive: true });
  fs.writeFileSync(path.join(b4Dir, 'node_modules', '@scope', 'package.json'), JSON.stringify({ name: '@scope', exports: { '.': './main.js', './.pkg': './dot.js' } }));
  fs.writeFileSync(path.join(b4Dir, 'node_modules', '@scope', 'main.js'), 'module.exports = "at-scope";');
  fs.writeFileSync(path.join(b4Dir, 'node_modules', '@scope', 'dot.js'), 'module.exports = "at-scope-dot";');
  fs.writeFileSync(path.join(b4Dir, 'node_modules', '@', 'package.json'), JSON.stringify({ name: '@', exports: { './pkg': './p.js' } }));
  fs.writeFileSync(path.join(b4Dir, 'node_modules', '@', 'p.js'), 'module.exports = "at-slash-pkg";');
  const reqB4 = Module.createRequire(path.join(b4Dir, 'app.js'));
  print('b4-at-exports', reqB4('@scope'), reqB4('@scope/.pkg'), reqB4('@/pkg'));

  // B5: function options are not plain objects.
  let ccFnErr = 'NONE';
  try { Module.enableCompileCache(() => {}); } catch (e) { ccFnErr = e.code; }
  const fnOpts = () => {};
  fnOpts.paths = 123;
  let rfFnErr = 'NONE';
  try { Module._resolveFilename('missing-b5', null, false, fnOpts); } catch (e) { rfFnErr = e.code; }
  print('b5-fn-options', ccFnErr, rfFnErr);

  // B6: strict `delete Module._cache[filename]` cleanup on throw.
  const b6NonCfg = path.join(dir, 'b6-noncfg.cjs');
  fs.writeFileSync(b6NonCfg, 'Object.defineProperty(require.cache, __filename, { configurable: false }); throw new Error("orig");');
  let b6Err1 = 'NONE';
  try { Module._load(b6NonCfg, module, false); } catch (e) { b6Err1 = e.name; }
  const b6NullCache = path.join(dir, 'b6-nullcache.cjs');
  fs.writeFileSync(b6NullCache, 'require("node:module")._cache = null; throw new Error("orig2");');
  const origCacheB6 = Module._cache;
  let b6Err2 = 'NONE';
  try { Module._load(b6NullCache, module, false); } catch (e) { b6Err2 = e.name; } finally { Module._cache = origCacheB6; }
  print('b6-cache-cleanup', b6Err1, b6Err2);

  // B7: `get_require_stack` preserves `undefined` for `{}` parent and lone surrogates in message.
  try {
    Module._resolveFilename('missing-b7', {});
    print('b7-reqstack', 'NO-THROW');
  } catch (e) {
    print('b7-reqstack', e.code, e.requireStack.length, typeof e.requireStack[0], JSON.stringify(e.message));
  }
  try {
    Module._resolveFilename('missing-b7-sur', { filename: '\uD800-parent.js' });
  } catch (e) {
    const line = e.message.split('\n- ')[1] || '';
    print('b7-reqstack-surrogate', line.charCodeAt(0).toString(16), e.requireStack[0].charCodeAt(0).toString(16));
  }

  // B8 & B9 & B15: type checks on `_findPath`, `_resolveLookupPaths`, `_readPackage`, `load`.
  const catchCode = (fn) => { try { fn(); return 'OK'; } catch (e) { return e.name + ':' + (e.code || '') + ':' + e.message.split('\n')[0]; } };
  print('b8-findPath', catchCode(() => Module._findPath(123, [dir])), catchCode(() => Module._findPath(null, [dir])));
  print('b9-rlp', catchCode(() => Module._resolveLookupPaths(null, null)), catchCode(() => Module._resolveLookupPaths(undefined, null)));
  print('b15-readPkg-load', catchCode(() => Module._readPackage(123)), catchCode(() => new Module('x').load(123)));

  // B10 & Codex F1: `require.resolve` nullish (`undefined`/`null`/omitted -> `{}`) vs falsy (`false`/`0`/`""`).
  print('b10-resolve-opts',
    catchCode(() => require.resolve('node:nope')).split(':').slice(0, 2).join(':'),
    catchCode(() => require.resolve('node:nope', undefined)).split(':').slice(0, 2).join(':'),
    catchCode(() => require.resolve('node:nope', null)).split(':').slice(0, 2).join(':'),
    catchCode(() => require.resolve('node:nope', false)),
    catchCode(() => require.resolve('node:nope', 0)),
    catchCode(() => require.resolve('node:nope', '')),
    catchCode(() => require.resolve('node:nope', {})).split(':').slice(0, 2).join(':'));

  // B11: `_resolveFilename` `options.paths` dedup uses `SameValueZero` (preserves lone surrogates, 1 vs '1', Symbol).
  const origRlpB11 = Module._resolveLookupPaths;
  const origFpB11 = Module._findPath;
  const symB11 = Symbol('p');
  let seenB11 = [];
  try {
    Module._resolveLookupPaths = () => ['\uD800', '\uD801', 1, '1', symB11, 1, '\uD800'];
    Module._findPath = (req, paths) => { seenB11 = paths; return extJs; };
    Module._resolveFilename('dedup-b11', null, false, { paths: [dir] });
  } finally {
    Module._resolveLookupPaths = origRlpB11;
    Module._findPath = origFpB11;
  }
  print('b11-dedup', seenB11.length, seenB11[0].charCodeAt(0).toString(16), seenB11[1].charCodeAt(0).toString(16), typeof seenB11[2], typeof seenB11[3], seenB11[4] === symB11);

  // B12: `Module.call(existingMod, 'id')` clears stale `parent`.
  const pB12 = new Module('p-b12');
  const mB12 = new Module('c-b12', pB12);
  const hadP = mB12.parent === pB12;
  Module.call(mB12, 'reinit-b12');
  print('b12-reinit-parent', hadP, mB12.parent === undefined);

  // B13 & Codex F3/F4: `Module.runMain(esm)` leaves main untouched, `Module._load(esm, null, true)`
  // clears `process.mainModule` while setting `Module.prototype.require.main`, and `isMain` defines
  // `require.main` without calling an existing getter.
  const esmB13 = path.join(dir, 'main-b13.mjs');
  const esmB13b = path.join(dir, 'main-b13b.mjs');
  const cjsB13 = path.join(dir, 'main-b13.cjs');
  fs.writeFileSync(esmB13, 'export const ok = 1;');
  fs.writeFileSync(esmB13b, 'export const ok = 2;');
  fs.writeFileSync(cjsB13, 'module.exports = 3;');
  const mainBefore = Module.prototype.require.main;
  Module.runMain(esmB13);
  const afterRunMain = [mainBefore === module, Module.prototype.require.main === mainBefore, process.mainModule === mainBefore];
  let mainGetterCalls = 0;
  Object.defineProperty(Module.prototype.require, 'main', {
    configurable: true,
    get() { mainGetterCalls++; throw new Error('boom-main-get'); },
  });
  Module._load(cjsB13, null, true);
  const afterLoadCjs = [mainGetterCalls, Module.prototype.require.main && clean(Module.prototype.require.main.filename) === '<tmp>/main-b13.cjs'];
  Module._load(esmB13b, null, true);
  const afterLoadEsm = [process.mainModule === undefined, Module.prototype.require.main && clean(Module.prototype.require.main.filename) === '<tmp>/main-b13b.mjs'];
  // Reentrant defineProperty trap on `Module.prototype.require`: sees new `process.mainModule`.
  const cjsB13c = path.join(dir, 'main-b13c.cjs');
  const cjsB13d = path.join(dir, 'main-b13d.cjs');
  fs.writeFileSync(cjsB13c, 'module.exports = 4;');
  fs.writeFileSync(cjsB13d, 'module.exports = 5;');
  const origProtoReqB13 = Module.prototype.require;
  let trapSawNewMain = false;
  let trapSawOrigId = false;
  Module.prototype.require = new Proxy(origProtoReqB13, {
    defineProperty(t, k, d) {
      if (k === 'main') {
        trapSawNewMain = process.mainModule === d.value;
        trapSawOrigId = clean(d.value.id) === '<tmp>/main-b13c.cjs';
      }
      return Reflect.defineProperty(t, k, d);
    },
  });
  let primReqErr = 'NONE';
  try {
    Module._load(cjsB13c, null, true);
    Module.prototype.require = 42;
    try { Module._load(cjsB13d, null, true); } catch (e) { primReqErr = e.name; }
  } finally {
    Module.prototype.require = origProtoReqB13;
  }
  // `runMain` resolves via `Module._findPath` before choosing ESM vs CJS, propagates `_findPath` throws,
  // and honors package `"type": "module"` for extensionless entries.
  const origFpB13 = Module._findPath;
  const origLoadB13 = Module._load;
  let aliasLoadCalls = 0;
  let throwLoadCalls = 0;
  let fpThrowMsg = 'NONE';
  Module._findPath = (req, paths, isMain) => req.endsWith('alias-esm-b13') ? esmB13 : origFpB13.call(Module, req, paths, isMain);
  Module._load = function () { aliasLoadCalls++; return origLoadB13.apply(this, arguments); };
  try {
    Module.runMain(path.join(dir, 'alias-esm-b13'));
    Module._findPath = () => { throw new Error('boom-fp-b13'); };
    Module._load = function () { throwLoadCalls++; return origLoadB13.apply(this, arguments); };
    try { Module.runMain(cjsB13c); } catch (e) { fpThrowMsg = e.message; }
  } finally {
    Module._findPath = origFpB13;
    Module._load = origLoadB13;
  }
  const typeModDir = path.join(dir, 'b13-type-mod');
  fs.mkdirSync(typeModDir);
  fs.writeFileSync(path.join(typeModDir, 'package.json'), JSON.stringify({ type: 'module' }));
  const noextEsm = path.join(typeModDir, 'binentry');
  fs.writeFileSync(noextEsm, 'export const v = 1;');
  let noextLoadCalls = 0;
  Module._load = function () { noextLoadCalls++; return origLoadB13.apply(this, arguments); };
  try {
    Module.runMain(noextEsm);
  } finally {
    Module._load = origLoadB13;
  }
  Object.defineProperty(Module.prototype.require, 'main', { value: mainBefore, writable: true, enumerable: true, configurable: true });
  process.mainModule = mainBefore;
  print('b13-runMain-esm', ...afterRunMain, ...afterLoadCjs, ...afterLoadEsm, trapSawNewMain, trapSawOrigId, primReqErr, aliasLoadCalls, fpThrowMsg, throwLoadCalls, noextLoadCalls);

  // B14, B16 & Codex F2: `int_load_source` preserves `format: null`, resolve-only `format: false`
  // throws `ERR_UNKNOWN_MODULE_FORMAT`, and hook error classes have no `at new NodeError` frame.
  const reexpA = path.join(dir, 'reexp-b14-a.cjs');
  const reexpB = path.join(dir, 'reexp-b14-b.cjs');
  const reexpF2A = path.join(dir, 'reexp-f2-a.cjs');
  const reexpF2B = path.join(dir, 'reexp-f2-b.cjs');
  fs.writeFileSync(reexpA, 'module.exports = { ...require("./reexp-b14-b.cjs") };');
  fs.writeFileSync(reexpB, 'exports.v = 1;');
  fs.writeFileSync(reexpF2A, 'module.exports = { ...require("./reexp-f2-b.cjs") };');
  fs.writeFileSync(reexpF2B, 'exports.v = 2;');
  const b14Fmts = [];
  const hookB14 = Module.registerHooks({
    resolve(spec, ctx, next) {
      if (spec === 'virtual-b14-a') return { url: pathToFileURL(reexpA).href, format: 'commonjs', shortCircuit: true };
      if (spec === './reexp-b14-b.cjs') return { url: pathToFileURL(reexpB).href, format: null, shortCircuit: true };
      if (spec === 'bad-fmt-b16') return { url: pathToFileURL(path.join(dir, 'bad-b16.js')).href, format: 'bogus-fmt', shortCircuit: true };
      return next(spec, ctx);
    },
    load(url, ctx, next) {
      if (url.endsWith('/reexp-b14-b.cjs')) {
        b14Fmts.push(ctx.format === null ? 'null' : String(ctx.format));
        return { format: 'commonjs', source: 'exports.v = 888;', shortCircuit: true };
      }
      if (url.endsWith('/bad-b16.js')) {
        return { format: 'bogus-fmt', source: 'export default 1;', shortCircuit: true };
      }
      return next(url, ctx);
    },
  });
  import('virtual-b14-a').then(async (ns) => {
    let b16Out = 'NO-THROW';
    try {
      await import('bad-fmt-b16');
    } catch (e) {
      const topLine = String(e.stack || '').split('\n')[1] || '';
      b16Out = e.name + ':' + e.code + ':' + topLine.includes('new NodeError');
    }
    hookB14.deregister();
    const hookF2 = Module.registerHooks({
      resolve(spec, ctx, next) {
        if (spec === 'virtual-f2-a') return { url: pathToFileURL(reexpF2A).href, format: 'commonjs', shortCircuit: true };
        if (spec === './reexp-f2-b.cjs') return { url: pathToFileURL(reexpF2B).href, format: false, shortCircuit: true };
        return next(spec, ctx);
      },
    });
    let f2Out = 'NO-THROW';
    try {
      await import('virtual-f2-a');
    } catch (e) {
      f2Out = e.name + ':' + e.code;
    } finally {
      hookF2.deregister();
    }
    print('b14-reexport-null-fmt', ns.v, b14Fmts.join(','));
    print('b16-hook-stack', b16Out, f2Out);
    fs.rmSync(dir, { recursive: true, force: true });
  }, (err) => {
    hookB14.deregister();
    fs.rmSync(dir, { recursive: true, force: true });
    throw err;
  });
} catch (err) {
  fs.rmSync(dir, { recursive: true, force: true });
  throw err;
}

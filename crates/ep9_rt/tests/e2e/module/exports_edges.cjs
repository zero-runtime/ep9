// stress-every: 12
// node: 24.22.1
// Deep `exports` / `imports` / `findPackageJSON` resolution edge cases through the CJS loader chain
// (`resolve.rs`): fallback arrays, `null` blocking, `*` pattern specificity, `#imports`, invalid
// target/subpath segments, mixed/numeric keys, and self-referencing packages.
'use strict';
const Module = require('node:module');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-mod-edges-'));
const realDir = fs.realpathSync.native(dir).replaceAll('\\\\?\\', '');
const clean = (s) => String(s)
  .replaceAll('\\\\?\\', '')
  .replaceAll(realDir, '<tmp>')
  .replaceAll(dir, '<tmp>')
  .replaceAll('\\', '/');
const write = (rel, content) => {
  const full = path.join(dir, rel);
  fs.mkdirSync(path.dirname(full), { recursive: true });
  fs.writeFileSync(full, content);
  return full;
};
const attempt = (what, f) => {
  try {
    print(what, clean(f()));
  } catch (e) {
    print(what, e.name, e.code, clean(e.message).split('\n')[0]);
  }
};

try {
  // Package with conditional exports, fallbacks, null block, patterns, and `#imports`.
  write('node_modules/p1/package.json', JSON.stringify({
    name: 'p1',
    exports: {
      '.': { require: './cjs.js', default: './def.js' },
      './blocked': { require: null, default: './def.js' },
      './fallback': ['invalid-target', './missing.js', './fb.js'],
      './pat/*': './wide/*.js',
      './pat/sub/*': './narrow/*.js',
      './pat/sub/*.x': './exact/*.js',
      './bad-dot': './../outside.js',
      './bad-nm': './node_modules/x.js',
      './bad-enc': './%2e%2e/x.js',
    },
    imports: {
      '#exact': './cjs.js',
      '#pat/*': './wide/*.js',
      '#fb': ['./nope.js', './fb.js'],
      '#ext': 'p2',
    },
  }));
  write('node_modules/p1/cjs.js', 'module.exports = "cjs";');
  write('node_modules/p1/def.js', 'module.exports = "def";');
  write('node_modules/p1/fb.js', 'module.exports = "fb";');
  write('node_modules/p1/wide/a.js', 'module.exports = "wide";');
  write('node_modules/p1/narrow/a.js', 'module.exports = "narrow";');
  write('node_modules/p1/exact/a.js', 'module.exports = "exact";');
  write('node_modules/p1/entry.js', 'module.exports = require("#exact");');

  // Package 2 for `#imports` external package target.
  write('node_modules/p2/package.json', JSON.stringify({
    name: 'p2',
    exports: { '.': './index.js' },
  }));
  write('node_modules/p2/index.js', 'module.exports = "p2";');

  // Mixed-keys exports package (invalid config).
  write('node_modules/mixed/package.json', JSON.stringify({
    name: 'mixed',
    exports: { '.': './a.js', require: './a.js' },
  }));
  write('node_modules/mixed/a.js', 'module.exports = 1;');

  // Numeric-key exports package (invalid config).
  write('node_modules/numkey/package.json', JSON.stringify({
    name: 'numkey',
    exports: { '0': './a.js' },
  }));
  write('node_modules/numkey/a.js', 'module.exports = 1;');

  // Self-referencing package with exports.
  write('selfpkg/package.json', JSON.stringify({
    name: 'selfpkg',
    exports: { '.': './index.js', './sub': './sub.js' },
  }));
  const selfIndex = write('selfpkg/index.js', 'module.exports = "self-index";');
  write('selfpkg/sub.js', 'module.exports = "self-sub";');

  const req = Module.createRequire(path.join(dir, 'app.js'));
  // Force the JS-visible CJS loader path (`resolve.rs`) by wrapping `_load`.
  const origLoad = Module._load;
  Module._load = function () { return Reflect.apply(origLoad, this, arguments); };

  attempt('cond', () => req.resolve('p1'));
  attempt('blocked', () => req.resolve('p1/blocked'));
  attempt('fallback', () => req.resolve('p1/fallback'));
  attempt('pat-wide', () => req.resolve('p1/pat/a'));
  attempt('pat-narrow', () => req.resolve('p1/pat/sub/a'));
  attempt('pat-exact', () => req.resolve('p1/pat/sub/a.x'));
  attempt('not-exported', () => req.resolve('p1/nope'));
  attempt('bad-dot', () => req.resolve('p1/bad-dot'));
  attempt('bad-nm', () => req.resolve('p1/bad-nm'));
  attempt('bad-enc', () => req.resolve('p1/bad-enc'));
  attempt('mixed', () => req.resolve('mixed'));
  attempt('numkey', () => req.resolve('numkey'));

  const p1Req = Module.createRequire(path.join(dir, 'node_modules', 'p1', 'entry.js'));
  attempt('imp-exact', () => p1Req.resolve('#exact'));
  attempt('imp-pat', () => p1Req.resolve('#pat/a'));
  attempt('imp-fb', () => p1Req.resolve('#fb'));
  attempt('imp-ext', () => p1Req.resolve('#ext'));
  attempt('imp-missing', () => p1Req.resolve('#none'));
  attempt('imp-hash', () => p1Req.resolve('#'));
  attempt('imp-slash', () => p1Req.resolve('#a/'));

  const selfReq = Module.createRequire(selfIndex);
  attempt('self-root', () => selfReq.resolve('selfpkg'));
  attempt('self-sub', () => selfReq.resolve('selfpkg/sub'));
  attempt('self-miss', () => selfReq.resolve('selfpkg/nope'));

  attempt('findPkg-p1', () => Module.findPackageJSON('p1', path.join(dir, 'app.js')));
  attempt('findPkg-self', () => Module.findPackageJSON('selfpkg', selfIndex));
  attempt('findPkg-rel', () => Module.findPackageJSON('./sub.js', selfIndex));

  Module._load = origLoad;
} finally {
  fs.rmSync(dir, { recursive: true, force: true });
}

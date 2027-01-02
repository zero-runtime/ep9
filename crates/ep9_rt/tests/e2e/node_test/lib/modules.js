'use strict';
// `mock.module`: `../modules.js` runs this with the flag of node.
const { mock } = require('node:test');
const path = require('node:path');
const { pathToFileURL } = require('node:url');

const at = (name) => path.join(__dirname, 'parts', name);
const url = (name) => pathToFileURL(at(name)).href;
const say = async (f) => {
  try {
    console.log(await f());
  } catch (e) {
    console.log(e.name, e.code, e.message.replaceAll(__dirname, 'DIR').replaceAll('\\', '/'));
  }
};

(async () => {
  const a = () => require('./parts/a.cjs');
  console.log(a().name(), require('./parts/b.js')());
  const first = mock.module('./parts/a.cjs', { exports: { name: () => 'mocked a' } });
  console.log(a().name(), require('./parts/b.js')(), require(at('a.cjs')) === a());
  await say(() => mock.module('./parts/a.cjs'));
  first.restore();
  console.log(a().name(), require('./parts/b.js')());

  // `cache`: each `require` makes a new one, or all have the same.
  const fresh = mock.module(at('a.cjs'), { exports: { default: { z: 1 } } });
  console.log(a(), a() === a());
  fresh.restore();
  const kept = mock.module(at('a.cjs'), { cache: true, exports: { default: { z: 1 } } });
  console.log(a() === a(), (await import('./parts/a.cjs')).default);
  kept.restore();

  // ES modules, also those that another one imports.
  const c = mock.module(url('c.mjs'), { exports: { c: () => 'mocked c' } });
  console.log((await import('./parts/d.mjs?1')).d(), (await import('./parts/c.mjs')).c());
  c.restore();
  console.log((await import('./parts/d.mjs?2')).d(), (await import('./parts/c.mjs')).c());
  const d = mock.module(new URL(url('d.mjs')), { exports: { default: 'the default', d: () => 'mocked d', more: 2 } });
  const names = await import('./parts/d.mjs');
  console.log(Object.keys(names), names.default, names.d(), names.more);
  d.restore();

  // Built-in modules.
  const fs = mock.module('node:fs', { exports: { readFileSync: () => 'mocked' } });
  console.log(require('fs').readFileSync('x'), require('node:fs').readFileSync('x'), Object.keys(require('fs')));
  console.log((await import('node:fs')).readFileSync('x'));
  fs.restore();
  console.log(typeof require('fs').writeFileSync);

  await say(() => mock.module('./parts/nothing.js'));
  await say(() => mock.module('./parts'));
  await say(() => mock.module('a-package-that-is-not-there'));
  await say(() => mock.module(1));
  await say(() => mock.module('./parts/a.cjs', 1));
  await say(() => mock.module('./parts/a.cjs', { cache: 1 }));
  await say(() => mock.module('./parts/a.cjs', { exports: 1 }));
  mock.module('./parts/a.cjs', { exports: { name: () => 'again' } });
  console.log(a().name());
  mock.reset();
  console.log(a().name());
})();

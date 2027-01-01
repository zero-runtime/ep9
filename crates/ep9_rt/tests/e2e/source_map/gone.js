// node-flag: --expose-gc
// stress-every: 400
// The maps of modules that are gone go too, under each of their names.
'use strict';
const fs = require('node:fs'); const os = require('node:os'); const path = require('node:path'); const { findSourceMap } = require('node:module');
// (`native`: the long name of a folder on Windows, as the loader gives it)
const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-gone-')));
process.setSourceMapsEnabled(true);
const map = Buffer.from(JSON.stringify({ version: 3, sources: ['a.ts'], names: [], mappings: 'AAAA' })).toString('base64');
const load = (i) => {
  const f = path.join(dir, `m${i}.js`);
  fs.writeFileSync(f, `exports.f = 1;\n//# sourceURL=/gone${i}.js\n//# sourceMappingURL=data:application/json;base64,${map}`);
  require(f); if (i) { delete require.cache[f]; module.children.length = 0; }
};
(async () => {
  for (let i = 0; i < 60; i++) load(i);
  for (let i = 0; i < 5; i++) { globalThis.gc(); await new Promise((ok) => setTimeout(ok, 1)); }
  let byPath = 0, byUrl = 0;
  for (let i = 1; i < 60; i++) { byPath += findSourceMap(path.join(dir, `m${i}.js`)) !== undefined; byUrl += findSourceMap(`/gone${i}.js`) !== undefined; }
  print(byPath < 20, byUrl < 20, findSourceMap(path.join(dir, 'm0.js')) !== undefined, findSourceMap('/gone0.js') !== undefined);
  fs.rmSync(dir, { recursive: true });
})();

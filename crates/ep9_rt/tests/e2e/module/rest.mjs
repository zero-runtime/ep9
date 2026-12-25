// stress-every: 7
// The rest of node:module: the ES module exports, syncBuiltinESMExports, SourceMap, the settings.
import * as ns from 'node:module';
import Module, { Module as Named, isBuiltin, builtinModules, SourceMap, syncBuiltinESMExports, findSourceMap,
  getSourceMapsSupport, setSourceMapsSupport, constants, enableCompileCache, getCompileCacheDir, flushCompileCache,
  createRequire } from 'node:module';
import fs, { existsSync } from 'node:fs';
import * as fsNs from 'fs';
const attempt = (what, f) => {
  try {
    print(what, JSON.stringify(f()));
  } catch (e) {
    print(what, e.name, e.code, e.message);
  }
};

print(Object.keys(ns).join());
print(Module === Named, ns.default === Module, isBuiltin('fs'), builtinModules === Module.builtinModules);
print(createRequire(import.meta.url)('module') === Module);

// A change of a built-in module reaches its ES module exports.
const { existsSync: old } = fs;
fs.existsSync = () => 'changed';
print(existsSync === old, fsNs.existsSync === old);
syncBuiltinESMExports();
print(existsSync(), fsNs.existsSync());
fs.existsSync = old;
syncBuiltinESMExports();
print(existsSync === old, (await import('node:fs')).existsSync === old);

// Source maps.
const payload = {
  version: 3,
  file: 'out.js',
  sources: ['a.ts', 'b.ts'],
  names: ['x', 'y'],
  sourceRoot: 'src/',
  mappings: 'AAAA,IAAIA,CAAC;ACAL,GAAGC',
};
const map = new SourceMap(payload, { lineLengths: [10, 20] });
print(Object.keys(map).join(), map.constructor.name, JSON.stringify(map.payload) === JSON.stringify(payload), map.payload === payload);
print(JSON.stringify(map.lineLengths));
for (const [line, column] of [[0, 0], [0, 4], [0, 5], [0, 100], [1, 0], [1, 3], [5, 0]]) {
  print('findEntry', line, column, JSON.stringify(map.findEntry(line, column)));
}
print('findOrigin', JSON.stringify(map.findOrigin(1, 5)), JSON.stringify(map.findOrigin(2, 4)), JSON.stringify(map.findOrigin(0, 0)));
const sections = new SourceMap({ version: 3, sections: [
  { offset: { line: 0, column: 0 }, map: payload },
  { offset: { line: 10, column: 0 }, map: { ...payload, sources: ['c.ts', 'd.ts'] } },
] });
print('sections', JSON.stringify(sections.findEntry(10, 4)));
attempt('no payload', () => new SourceMap());
attempt('payload 1', () => new SourceMap(1));
attempt('findSourceMap', () => String(findSourceMap('x')));
attempt('support', () => [getSourceMapsSupport(), setSourceMapsSupport(false, { nodeModules: true }), getSourceMapsSupport()]);
attempt('support', () => setSourceMapsSupport());
attempt('support', () => setSourceMapsSupport({}));
attempt('support', () => setSourceMapsSupport(false, { nodeModules: 1 }));
attempt('support', () => setSourceMapsSupport(false, 1));

// The compile cache: the answer is one of the 4 of node.
print(Object.values(constants.compileCacheStatus).includes(enableCompileCache().status), flushCompileCache());
print(['string', 'undefined'].includes(typeof getCompileCacheDir()));

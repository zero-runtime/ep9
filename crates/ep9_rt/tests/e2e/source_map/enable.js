// stress-every: 40
// process.setSourceMapsEnabled, module.setSourceMapsSupport, findSourceMap and the text of `stack`.
'use strict';
const module_ = require('node:module');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { findSourceMap, getSourceMapsSupport, setSourceMapsSupport, SourceMap } = module_;

const here = __dirname + path.sep;
const plain = (s) => String(s).replaceAll(pathToFileURL(here).href, 'URL/').replaceAll(here, '').replaceAll(process.cwd() + path.sep, 'CWD/').replaceAll('\\', '/');
const stack = (e, n = 3) => plain(e.stack).split('\n').slice(0, n + 1).join('\n');
const thrown = (f) => { try { f(); } catch (e) { return e; } return new Error('nothing'); };
const file = (name) => path.join(__dirname, 'maps', name);

const early = require('./maps/early.js');
print(process.sourceMapsEnabled, JSON.stringify(getSourceMapsSupport()), getSourceMapsSupport() === getSourceMapsSupport());
print(stack(thrown(() => early.visit(new early.Shop('early'))), 2));
process.setSourceMapsEnabled(true);
print(process.sourceMapsEnabled, JSON.stringify(getSourceMapsSupport()), Object.isFrozen(getSourceMapsSupport()), Object.getPrototypeOf(getSourceMapsSupport()));
print('loaded before:', findSourceMap(file('early.js')), stack(thrown(() => early.visit(new early.Shop('early'))), 1));

const shop = require('./maps/shop.js');
const closed = thrown(() => shop.visit(new shop.Shop('A')));
print(stack(closed));
print(stack(thrown(() => new shop.Shop())));
print(stack(thrown(() => Reflect.construct(shop.Shop, ['']))));
const map = findSourceMap(file('shop.js'));
print(map instanceof SourceMap, map === findSourceMap(file('shop.js')), map === findSourceMap(pathToFileURL(file('shop.js')).href), map === findSourceMap(path.relative('', file('shop.js'))));
print(plain(JSON.stringify(map.payload)), JSON.stringify(map.lineLengths));
print(plain(JSON.stringify(map.findEntry(1, 16))), plain(JSON.stringify(map.findOrigin(2, 17))));
print(stack(thrown(() => require('./maps/inline.js').visit(new shop.Shop('B')))));
print(plain(findSourceMap(file('inline.js')).payload.sources));

for (const name of ['no_file.js', 'bad_json.js', 'bad_kind.js']) {
  const m = require(`./maps/${name}`);
  print(name, findSourceMap(file(name)), stack(thrown(() => m.visit(new m.Shop('bad'))), 1));
}
print(stack(thrown(require('./maps/text.js')), 1), findSourceMap(file('text.js')));
for (const v of [undefined, null, 5, '', 'node:fs', 'nothing.js', 'http://a/b', '\0']) print(findSourceMap(v));

// Code from strings: a sourceURL names it.
const inline = require('node:fs').readFileSync(file('inline.js'), 'utf8');
const url = /sourceMappingURL=(\S+)/.exec(inline)[1];
const body = 'throw new Error("generated")';
const generated = (name, code = body) => `${code}\n//# sourceMappingURL=${url}\n//# sourceURL=${name}`;
print(stack(thrown(() => (0, eval)(generated('one.js'))), 1));
print(plain(findSourceMap('one.js').payload.sources) === '', plain(findSourceMap('one.js').payload.sources).endsWith('inline/shop.ts'));
// (a file URL needs a drive on Windows)
const drive = process.platform === 'win32' ? 'C:/' : '';
const two = `file:///${drive}gen/two.js`;
print(`${stack(thrown(() => (0, eval)(generated(two))), 1)} ${findSourceMap(two).payload.sources}`.replaceAll(`///${drive}`, '///').replaceAll(drive || '/', '/'));
print(stack(thrown(new Function(generated('/gen/three.js'))), 1).split('\n')[0], findSourceMap('/gen/three.js') !== undefined);
(0, eval)(`0\n//# sourceMappingURL=${url}`);
(0, eval)('0\n//# sourceURL=four.js');
print(findSourceMap('four.js'));

// The function of the program, and node's own function that it can call.
const own = Error.prepareStackTrace;
Error.prepareStackTrace = (e, sites) => [plain(sites[0].getFileName()), sites[0].getLineNumber(), sites[0].getColumnNumber(), plain(sites[0]), plain(own(e, sites)).split('\n').slice(0, 3).join('\n')].join(' | ');
print(thrown(() => shop.visit(new shop.Shop('C'))).stack);
Error.prepareStackTrace = undefined;
print(stack(thrown(() => shop.visit(new shop.Shop('D'))), 2));
Error.prepareStackTrace = own;
const named = thrown(() => Buffer.from(5));
print(named.stack.split('\n')[0]);
const o = {};
Error.captureStackTrace(o);
print(stack(o, 1));

// Two files with one sourceURL: the first one keeps its map.
require('./maps/twin_a.js');
const twin = findSourceMap(file('twin_a.js'));
require('./maps/twin_b.js');
print(findSourceMap('/twin.js') === twin, findSourceMap(file('twin_a.js')) === twin);

// With an option off the packages below node_modules have no maps.
setSourceMapsSupport(true);
print(JSON.stringify(getSourceMapsSupport()));
const pack = require('./maps/node_modules/pack');
print(findSourceMap(file('node_modules/pack/index.js')), stack(thrown(() => pack.visit(new pack.Shop('E'))), 1));
setSourceMapsSupport(false, { nodeModules: true });
print(process.sourceMapsEnabled, JSON.stringify(getSourceMapsSupport()));
print(stack(thrown(() => shop.visit(new shop.Shop('F'))), 1), '|', stack(closed, 1));
for (const call of [() => process.setSourceMapsEnabled(), () => process.setSourceMapsEnabled(1), () => setSourceMapsSupport('x'), () => setSourceMapsSupport(true, 5), () => setSourceMapsSupport(true, { nodeModules: 1 }), () => setSourceMapsSupport(true, { generatedCode: null })]) {
  const e = thrown(call);
  print(e.name, e.code, e.message);
}

process.setSourceMapsEnabled(true);
new shop.Shop('G').wait('me').catch((e) => {
  print(stack(e));
  // The URLs of a script.
  const { Script } = require('node:vm');
  const script = new Script(generated('s.js', '1'));
  print(script.sourceURL, script.sourceMapURL === url, findSourceMap('s.js'), new Script('1').sourceMapURL);
  const of = (o) => JSON.stringify([Object.keys(o), Object.getOwnPropertyDescriptor(o, 'sourceMapURL'), o.sourceURL, o.runInThisContext()]);
  class Mine extends Script {}
  print(of(new Script('1')), of(new Script('2 //# sourceURL=u')), of(new Mine('3\n//# sourceMappingURL=m')));
  print(new Mine('4') instanceof Mine, Object.keys(new Script('5', { cachedData: Buffer.alloc(1) })).join());
  // The script that vm.runInThisContext makes for a method of the program.
  const run = Script.prototype.runInThisContext;
  Script.prototype.runInThisContext = function (options) { print(Object.keys(this).join(), this.sourceURL); return run.call(this, options); };
  print(require('node:vm').runInThisContext('1 + 1 //# sourceURL=no\n//# sourceURL=t.js'));
  Script.prototype.runInThisContext = run;
});

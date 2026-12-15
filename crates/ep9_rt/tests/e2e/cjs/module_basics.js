// The module object, exports, the require cache, JSON, a top-level return, a hashbang, a BOM and
// the directory rules of require (lane L5 stage 2, design 7.3, rules R10).
const a = require('./lib/a.js');
const a2 = require('./lib/a');
print('a', a.name, a === a2, require.cache[require.resolve('./lib/a')].exports === a);
print('child saw loaded', a.loadedSeen);
print('this is exports', this === module.exports, this === exports);
// The node driver loads this file with require(), so require.main is not this module there
// (tests/modules.rs checks require.main and module.id of an ep9rt entry).
print('main', typeof require.main, module.loaded);
print('names', typeof __filename, __filename.endsWith('module_basics.js'), __dirname.endsWith('cjs'));
print('module keys', Object.keys(module).slice(0, 5).join());
const f = require('./lib/replace.js');
print('replaced', typeof f, f());
const j = require('./lib/data.json');
print('json', j.list.join(), j === require('./lib/data'));
print('return', require('./lib/early_return.js').before, require('./lib/early_return.js').after);
print('hashbang', require('./lib/hashbang.js'));
print('bom', require('./lib/bom.js'));
print('dir', require('./lib/dir').where, require('./lib/withmain').where);
print('resolve', require.resolve('./lib/dir').endsWith('index.js'));
setTimeout(() => print('later', module.loaded), 0);

// stress-every: 10
// What node keeps between two loads with hooks: the nearest package.json of a folder. One that comes later is not
// seen, one that is gone still counts, a bad one is read again. And a file name that is not normal.
'use strict';
const Module = require('node:module');
const fs = require('node:fs');
const path = require('node:path');
const dir = path.join(fs.realpathSync.native(require('node:os').tmpdir()), `ep9 kept_packages ${process.pid}`);
fs.rmSync(dir, { recursive: true, force: true });
const file = (name) => path.join(dir, name);
const write = (name, text) => {
  fs.mkdirSync(path.dirname(file(name)), { recursive: true });
  fs.writeFileSync(file(name), text);
};
const attempt = (what, f) => {
  try {
    print(what, JSON.stringify(f()));
  } catch (e) {
    print(what, e.name, e.code);
  }
};
const self = '{ "name": "self", "exports": { ".": "./x.js", "./*": "./*" } }';
write('late/x.js', "exports.x = 'late';");
write('late/y.js', "exports.y = require('self/x.js').x;");
write('bad/z.js', "exports.z = require('self').x;");
write('bad/package.json', '{ nope');
write('gone/package.json', self);
write('gone/x.js', "exports.x = 'gone';");
write('gone/y.js', "exports.y = require('self/x.js').x;");
write('gone/deep/er/z.js', "exports.z = require('self').x;");
let urls = [];
const hook = Module.registerHooks({
  resolve(specifier, context, next) {
    const result = next(specifier, context);
    urls.push(result.url.split('/').pop());
    return result;
  },
});
attempt('no package', () => require(file('late/y.js')));
write('late/package.json', self);
attempt('a package that comes later', () => require(file('late/y.js')));
attempt('a bad package', () => require(file('bad/z.js')));
write('bad/package.json', '{}');
attempt('a repaired one', () => require(file('bad/z.js')));
write('bad/package.json', self);
write('bad/x.js', "exports.x = 'bad';");
attempt('a changed one', () => require(file('bad/z.js')));
attempt('self', () => require(file('gone/y.js')));
fs.unlinkSync(file('gone/package.json'));
delete require.cache[file('gone/y.js')];
attempt('a package that is gone', () => require(file('gone/y.js')));
attempt('the folder below it', () => require(file('gone/deep/er/z.js')));
print(urls.join());

// Another text for the same file, and a name that is no path.
const { _resolveFilename } = Module;
const odd = path.join(dir, 'gone') + path.sep + '..' + path.sep + 'gone' + path.sep + 'x.js';
Module._resolveFilename = (request, ...rest) => (request === 'odd' ? odd : _resolveFilename(request, ...rest));
urls = [];
for (let i = 0; i < 3; i++) {
  attempt('odd', () => [require('odd') === require(file('gone/x.js')), require.resolve('odd') === file('gone/x.js')]);
}
print(urls.join());
hook.deregister();
Module._resolveFilename = _resolveFilename;
fs.rmSync(dir, { recursive: true, force: true });

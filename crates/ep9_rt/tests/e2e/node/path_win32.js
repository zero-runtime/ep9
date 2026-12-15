// node:path, the win32 rules (lane L5 stage 3): path.win32 on every platform (node:path itself
// on Windows). Every case here is free of the cwd, so node prints the same on every platform.
const path = require('node:path');
const w = path.win32;
print(w === require('path/win32'), w.win32 === w, w.posix === path.posix, path.posix.win32 === w);
print(require('path') === (process.platform === 'win32' ? w : path.posix), JSON.stringify([w.sep, w.delimiter]));
const show = (v) => JSON.stringify(v);
for (const p of ['C:\\a\\b\\c.txt', 'c:/a/b/', 'C:', 'C:\\', 'C:x.js', '\\\\srv\\share', '\\\\srv\\share\\d\\f.md', '//srv/share/x',
  '\\a\\b', 'a\\b\\', '', '.', '..', 'x.tar.gz', '.bashrc', '\\\\?\\C:\\long\\p.txt', 'a/b\\c']) {
  print(show(p), show([w.dirname(p), w.basename(p), w.extname(p), w.isAbsolute(p)]));
  print(' parse', show(w.parse(p)));
}
print(show([w.basename('C:\\a\\b.js', '.js'), w.basename('a\\b.js\\', '.js'), w.basename('C:b.js', 'b.js')]));
for (const p of ['C:\\a\\..\\b\\.\\c\\', 'C:a\\..\\..', 'c:/x//y', '\\\\srv\\share', '\\\\srv\\share\\a\\..\\..', 'a\\..\\..\\b',
  '/a/./b', 'C:\\..', 'foo:bar', 'x:\\y', 'CON', 'NULL', '\\\\.\\pipe\\x', '\\\\?\\COM1:\\x', './', '\\\\']) {
  print('normalize', show(p), show(w.normalize(p)));
}
print('join', show([w.join('C:\\a', 'b', '..\\c'), w.join('//srv', 'share'), w.join('/', '/a'), w.join('', ''), w.join('a', 'COM1:x', 'b/c')]));
print('resolve', show([w.resolve('C:\\a', 'b', '..\\c'), w.resolve('D:\\x', 'C:\\y', 'z'), w.resolve('C:\\a', 'c:b'),
  w.resolve('\\\\srv\\sh\\a', '..\\..\\b'), w.resolve('C:\\a', 'D:\\b', '..')]));
print('relative', show([w.relative('C:\\a\\b', 'C:\\a\\c\\d'), w.relative('C:\\A\\b', 'c:\\a\\B'), w.relative('C:\\', 'C:\\x'),
  w.relative('C:\\x\\y', 'C:\\'), w.relative('C:\\a', 'D:\\a'), w.relative('\\\\s\\sh\\a', '\\\\s\\sh\\b\\c'), w.relative('C:\\foo', 'C:\\foobar')]));
print('namespaced', show([w.toNamespacedPath('C:\\a\\..\\b'), w.toNamespacedPath('\\\\srv\\sh\\x'), w.toNamespacedPath('\\\\?\\C:\\a'),
  w.toNamespacedPath(''), w.toNamespacedPath(5)]));
print('format', show([w.format({ root: 'C:\\', dir: 'C:\\a', base: 'f.txt' }), w.format({ root: 'C:\\', name: 'f', ext: 'md' }), w.format({ dir: 'a', name: 'b' })]));
try {
  w.join('a', 5);
} catch (e) {
  print(e.name, e.code);
}
import('node:path/win32').then((m) => print('import', m.default === w, m.join === w.join, m.sep));

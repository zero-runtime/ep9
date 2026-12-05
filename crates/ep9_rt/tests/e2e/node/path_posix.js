// node:path, the posix rules (lane L5 stage 3): path.posix, which is node:path off Windows.
const path = require('node:path').posix;
print(path === require('path/posix'), path.posix === path, path.sep, path.delimiter);
for (const p of ['/a/b/c.txt', 'a/b/', '/', '', '.', '..', 'x.tar.gz', '.bashrc', 'a/.b.c', '//x//y//']) {
  print(JSON.stringify(p), JSON.stringify([path.dirname(p), path.basename(p), path.extname(p)]));
  print(' parse', JSON.stringify(path.parse(p)));
}
print(path.basename('/a/b.js', '.js'), path.basename('/a/b.js', 'b.js'), path.basename('c.md/', '.md'));
print(path.normalize('/a//b/../c/./d/'), path.normalize('a/../../b'), path.normalize(''), path.normalize('./'));
print(path.join('/a', 'b', '../c', './d'), path.join(''), path.join('a', '', 'b/'), path.join('/', '..'));
print(path.resolve('/a/b', './c'), path.resolve('/a', '/b', 'c'), path.resolve('/x/', '..', 'y/'));
// The posix cwd: process.cwd() with no drive and with / for \ (the same text off Windows).
const cwd = process.cwd().replace(/^[A-Za-z]:/, '').replace(/\\/g, '/');
print(path.resolve('rel') === path.join(cwd, 'rel'), path.resolve() === cwd);
print(path.relative('/a/b/c', '/a/d'), path.relative('/a', '/a/b/c'), JSON.stringify(path.relative('/a', '/a')));
print(path.isAbsolute('/x'), path.isAbsolute('x'), path.isAbsolute(''));
print(path.format({ root: '/', dir: '/srv/data', base: 'f.txt' }), path.format({ name: 'f', ext: 'md' }));
print(path.format({ root: '/', name: 'f', ext: '.txt' }), path.toNamespacedPath('/a'));
try {
  path.join('a', 5);
} catch (e) {
  print(e.name, e.code);
}

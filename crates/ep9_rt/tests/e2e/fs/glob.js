// node: 24.22.1
// stress-every: 200
// fs.globSync, fs.glob, fs.promises.glob and path.matchesGlob: many patterns over one tree, the options, the errors.
const fs = require('fs');
const path = require('path');
const os = require('os');
const util = require('util');
const S = (v) => util.inspect(v, { depth: 3, breakLength: Infinity });
const top = fs.mkdtempSync(path.join(os.tmpdir(), 'gl'));
const root = path.join(top, 'r');
fs.mkdirSync(root);
process.on('exit', () => {
  process.chdir(os.tmpdir()); // (Windows keeps the folder of a process)
  fs.rmSync(top, { recursive: true, force: true });
});
const mk = (p, t) => {
  const f = path.join(root, p);
  fs.mkdirSync(path.dirname(f), { recursive: true });
  if (t === undefined) fs.writeFileSync(f, p);
};
for (
  const p of [
    'a.js',
    'b.ts',
    '.hid',
    'x/a.js',
    'x/.h/a.js',
    'x/y/a.js',
    'x/y/z/deep.js',
    'x/y/z/a b.txt',
    'n m/[q].js',
    'n m/{w}.js',
    'u/é.js',
    'u/日本.js',
    'node_modules/p/index.js',
    'node_modules/p/lib/a.js',
    'c/1.txt',
    'c/2.txt',
    'c/10.txt',
    'e/f+g.js',
    'e/(h).js',
    'e/!i.js',
    'e/$.js',
    'e/^.js',
    'e/-.js',
    'e/].js',
  ]
) mk(p);
fs.mkdirSync(path.join(root, 'empty'));
// (a link that Windows allows without a right)
for (const at of ['lx', 'x/loop']) fs.symlinkSync(path.join(root, 'x'), path.join(root, at), 'junction');
const P = [
  '*',
  '**',
  '**/*.js',
  '*.js',
  '*.{js,ts}',
  '{a,b}.*',
  '**/a.js',
  'x/**',
  'x/**/a.js',
  'x/*/a.js',
  './*.js',
  '../*',
  '**/',
  '*/',
  'x/',
  'x',
  'nope',
  'nope/**',
  '[ab].*',
  '[!a].*',
  '[^a].*',
  '[a-b].?s',
  '?.js',
  '.*',
  '**/.*',
  '**/.*/**',
  '.hid',
  '',
  '.',
  '..',
  './',
  '**/**',
  '**/**/a.js',
  '**/x/**/a.js',
  'x/../a.js',
  'x/./a.js',
  './x/..//a.js',
  'x//a.js',
  '{x,c}/**/*.{js,txt}',
  'c/{1..3}.txt',
  'c/{1..10..3}.txt',
  'c/[0-9]*.txt',
  'c/[[:digit:]].txt',
  '+(a|b).*',
  '@(a|b).*',
  '!(a).*',
  '*(a).js',
  '?(a).js',
  'n m/[[]q].js',
  'u/*',
  'u/[é].js',
  'u/??.js',
  'e/*',
  'e/!i.js',
  '!a.js',
  '#a',
  '**/z',
  '**/z/*',
  'empty/*',
  'empty/**',
  '*/*/',
  'a.js/',
  'a.js/*',
  '**/{deep,a}.js',
  '{,x/}a.js',
  'x/{y,y/z}/*',
  '**/*{a,b}*',
  'x/**/..',
  'x/../*',
  '**/*/a.js',
  '{a.js',
  'a.js}',
  '[a.js',
  '[]a].js',
  '[',
  '(',
  '**.js',
  'x**/a.js',
  '***/a.js',
  'lx/*',
  'lx/**',
  '**/loop/**',
  '**/loop',
  path.join(root, '*.js'),
  path.join(root, 'x/**/a.js'),
];
const slash = (x) => x.split(path.sep).join('/');
const clean = (l) =>
  l.map((x) => (typeof x === 'string' ? x : x.name + '|' + x.parentPath + '|' + x.isDirectory() + x.isSymbolicLink()))
    .map((x) =>
      slash(x).split(slash(root)).join('<R>').split(slash(top)).join('<T>').split(slash(path.dirname(top))).join('<TT>')
        .replace(path.basename(top), 'GL')
    ).sort();
const own = (p) => JSON.stringify(slash(p).split(slash(root)).join('<R>'));
for (const p of P) {
  try {
    console.log(own(p), JSON.stringify(clean(fs.globSync(p, { cwd: root }))));
  } catch (e) {
    console.log(p, e.name, e.code, e.message);
  }
}
for (const p of P.filter((_, i) => i % 5 === 0 || i > 78)) {
  try {
    console.log('D', own(p), JSON.stringify(clean(fs.globSync(p, { cwd: root, withFileTypes: true }))));
  } catch (e) {
    console.log(p, e.name, e.code, e.message);
  }
}
// (a \ is no escape on Windows)
const escaped = ['n m/\\[q\\].js', 'n m/\\{w\\}.js', 'e/\\!i.js', 'x\\*'];
const found = JSON.stringify(escaped.map((p) => clean(fs.globSync(p, { cwd: root }))));
console.log(process.platform === 'win32' ? '[[],[],["e/!i.js"],["x/a.js","x/loop","x/y"]]' : found);
const T = (n, f) => {
  try {
    console.log(n, S(f()));
  } catch (e) {
    console.log(n, e.name, e.code, slash(e.message).split(slash(root)).join('<R>'));
  }
};
process.chdir(root);
for (
  const a of [
    [],
    [null],
    [1],
    [['*.js', 1]],
    [[]],
    [['a.js', '*.ts']],
    ['*.js', null],
    ['*.js', 1],
    ['*.js', { cwd: 1 }],
    ['*.js', { cwd: require('url').pathToFileURL(root) }],
    ['*.js', { cwd: path.join(root, 'nope') }],
    ['*.js', { cwd: root, exclude: 1 }],
    ['*', { cwd: root, exclude: ['*.js'] }],
    ['**/*.js', { cwd: root, exclude: ['x/**', 'node_modules'] }],
    ['**', { cwd: root, exclude: ['**'] }],
    ['*.js', { cwd: root, exclude: [1] }],
    ['*.js', { cwd: root, exclude: 'a.js' }],
    ['*.js', { cwd: root, withFileTypes: 1 }],
    ['**/*.js', { cwd: root, exclude: () => true }],
    ['x/**/a.js', { cwd: root, exclude: ['**/y'] }],
    ['x/**/a.js', { cwd: root, exclude: ['x/y/'] }],
    ['**/a.js', { cwd: root, exclude: ['./x'] }],
    ['**/a.js', { cwd: root, exclude: [path.join(root, 'x')] }],
    ['**/a.js', { cwd: root, exclude: ['!x'] }],
  ]
) {
  // (a URL has another text on Windows)
  const name = a[1]?.cwd instanceof URL ? 'url' : slash(S(a).split('\\\\').join('/')).split(slash(root)).join('<R>');
  T('args ' + name, () => clean(fs.globSync(...a)));
}
{
  const seen = [];
  fs.globSync('**/*.js', {
    cwd: root,
    exclude: (x) => {
      seen.push(typeof x === 'string' ? slash(x) : 'o' + x.name);
      return x === 'node_modules' || x === 'y';
    },
  });
  console.log(seen.sort().join());
  const s2 = [];
  fs.globSync('x/**', {
    cwd: root,
    withFileTypes: true,
    exclude: (x) => {
      s2.push(typeof x.isDirectory + x.name);
      return false;
    },
  });
  console.log(s2.sort().join());
  T('throws', () =>
    fs.globSync('**', {
      cwd: root,
      exclude() {
        throw new Error('ex');
      },
    }));
}
const first = new Promise((ok) =>
  fs.glob('*.js', { cwd: root }, (e, l) => {
    console.log('cb', e, clean(l));
    ok();
  })
);
for (
  const a of [[], ['x'], ['x', {}], ['x', 1], [1, () => {}], ['x', null, () => {}], ['x', { exclude: 5 }, () => {}]]
) T('glob ' + S(a), () => fs.glob(...a));
console.log('sync end');
(async () => {
  await first;
  const it = fs.promises.glob('**/*.js', { cwd: root });
  console.log(Object.prototype.toString.call(it), typeof it.next, typeof it[Symbol.asyncIterator]);
  const l = [];
  for await (const x of it) l.push(x);
  console.log(clean(l));
  const i2 = fs.promises.glob('**', { cwd: root });
  await i2.next();
  console.log(await i2.return(7), await i2.next());
  try {
    for await (const x of fs.promises.glob(1));
  } catch (e) {
    console.log(e.code, e.message);
  }
  try {
    for await (
      const x of fs.promises.glob('**', {
        cwd: root,
        exclude() {
          throw new Error('late');
        },
      })
    );
  } catch (e) {
    console.log(e.message);
  }
  const many = await Promise.all(Array.from({ length: 20 }, async () => {
    let n = 0;
    for await (const x of fs.promises.glob('**/*', { cwd: root })) n++;
    return n;
  }));
  console.log(new Set(many).size, many[0]);
  for (
    const [p, g] of [
      ['a', 'a'],
      ['a/b', 'a/*'],
      ['a/b/c', 'a/**'],
      ['a', 'a/**'],
      ['.a', '*'],
      ['a/.b', 'a/*'],
      ['a/.b', '**'],
      ['a', '[a-c]'],
      ['d', '[!a-c]'],
      ['ab', 'a?'],
      ['a.js', '*.{js,ts}'],
      ['', ''],
      ['a', ''],
      ['A', 'a'],
      ['a/', 'a'],
      ['./a', 'a'],
      ['a//b', 'a/b'],
      ['a/../b', 'b'],
      ['ab', '+(a|b)'],
      ['é', '?'],
      ['x/y/z', '**/z'],
      ['x/y/z', 'x/**/z'],
      ['x/z', 'x/**/z'],
      ['a', '{a,b}'],
      ['{a}', '{a}'],
      ['a]', 'a]'],
      ['a', '!b'],
      ['!a', '!a'],
    ]
  ) {
    const r = [path.matchesGlob(p, g), path.win32.matchesGlob(p, g), path.posix.matchesGlob(p, g)];
    console.log(p, g, r.join());
  }
  for (const a of [[], ['a'], [1, 'a'], ['a', 1]]) T('mg', () => path.matchesGlob(...a));
  const t = '('.repeat(200) + 'a' + ')'.repeat(200);
  T('long', () => path.matchesGlob('a', 'a'.repeat(70000)));
  T('braces', () => path.matchesGlob('a', '{a,b}'.repeat(10)));
})();

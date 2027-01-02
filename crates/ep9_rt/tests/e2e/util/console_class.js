// node: 24.22.1
// stress-every: 20
// The class Console: its arguments, its members, its streams and their errors.
const { Console } = require('console');
const { Writable } = require('stream');
const util = require('util');
const mk = () => {
  const c = [];
  const w = new Writable({
    write(b, e, cb) {
      c.push(String(b));
      cb();
    },
  });
  w.c = c;
  return w;
};
const T = (n, f) => {
  try {
    const r = f();
    console.log(n, r);
  } catch (e) {
    console.log(n, e.name, e.code, e.message);
  }
};
for (
  const a of [
    [],
    [null],
    [{}],
    [{ stdout: 1 }],
    [{ stdout: {} }],
    [{ stdout: mk(), stderr: {} }],
    [{ stdout: mk(), inspectOptions: 1 }],
    [{ stdout: mk(), inspectOptions: { colors: 1 } }],
    [{ stdout: mk(), inspectOptions: null }],
    [{ stdout: mk(), colorMode: 'x' }],
    [{ stdout: mk(), colorMode: true, inspectOptions: { colors: true } }],
    [{ stdout: mk(), groupIndentation: -1 }],
    [{ stdout: mk(), groupIndentation: 1001 }],
    [{ stdout: mk(), groupIndentation: 'x' }],
    [{ stdout: mk(), groupIndentation: 1.5 }],
    [{ stdout: mk(), ignoreErrors: 'x' }],
  ]
) {
  T('new ' + Object.keys(a[0] ?? {}), () => {
    new Console(...a);
    return 'ok';
  });
}
T('no new', () => Console({ stdout: mk() }) instanceof Console);
T(
  'inst',
  () => [console instanceof Console, {} instanceof Console, Console.name, Console.length, console.Console === Console],
);
const o = mk(), e = mk();
const c = new Console({ stdout: o, stderr: e, groupIndentation: 3, inspectOptions: { depth: 0, colors: false } });
c.log('a%s %d %i %f %j %o %O %c %%', 'x', 1, 2.5, 3.5, { a: 1 }, { b: { c: 1 } }, { b: { c: 1 } }, 'css', 'rest', {
  z: { y: 1 },
});
c.log();
c.log('%s');
c.error(new Error('boom').message);
c.warn({ a: { b: 1 } });
c.info(1n, Symbol('s'));
c.debug([1, [2, [3]]]);
c.group('G', 1);
c.log('x\ny');
c.groupCollapsed();
c.log('deep');
c.dir({ a: { b: { c: 1 } } }, { depth: 3 });
c.groupEnd();
c.warn('w\nz');
c.groupEnd();
c.groupEnd();
c.log('out');
c.table([{ a: 1, b: 'x' }, { a: 2, c: true }]);
c.table([[1, 2], [3, 4]]);
c.table([{ a: 1, b: 2 }], ['b']);
c.table(new Map([['k', { v: 1 }], ['l', 2]]));
c.table(new Set([1, 'two']));
c.table(5);
c.table([]);
c.table({ r: { x: 1 }, s: 5 });
c.table([1, 'é']);
c.table(new Map([[1, 2]]).entries());
c.table(new Set([3]).values());
T('table bad', () => c.table([1], 'x'));
T('table bad2', () => c.table([1], null));
c.table([{ a: { b: 1 } }]);
c.table([Object.create(null)]);
c.table([undefined, null, () => 1]);
c.table(new Uint8Array(2));
c.table(null);
c.assert(true, 'no');
c.assert(false, 'yes %s', 1);
c.assert(false);
c.assert(0, { a: 1 });
c.assert(false, undefined);
c.assert();
c.count();
c.count();
c.count('x');
c.count(undefined);
c.count(null);
c.count({});
c.countReset();
c.count();
c.countReset('nope');
T('sym', () => c.count(Symbol('q')));
c.dirxml({ a: { b: 1 } }, 2);
c.trace('T %d', 1);
e.c.push(e.c.pop().split('\n')[0] + '\n');
c.time();
c.time();
c.timeEnd();
c.timeEnd();
c.timeLog('zz');
c.time('a');
c.timeLog('a', 1, { b: 1 });
c.timeEnd('a');
const fix = (s) => s.replace(/\(node:\d+\)/g, '(node:P)').replace(/[\d.]+(ms|s)\b/g, 'N$1');
console.log(fix(o.c.join('')));
console.log('ERR', fix(e.c.join('')));
T('keys', () => Object.keys(c).sort().join());
T('proto', () => Object.getOwnPropertyNames(Console.prototype).sort().join());
T('global keys', () => Object.keys(console).join());
T('tag', () => Object.prototype.toString.call(c) + Object.prototype.toString.call(console));
T(
  'props',
  () => [
    Object.getOwnPropertyDescriptor(c, '_stdout')?.enumerable,
    c._stdout === o,
    c._stderr === e,
    c._ignoreErrors,
    c._times.size,
    c[Object.getOwnPropertySymbols(c)[0]] !== undefined,
    Object.getOwnPropertySymbols(c).map(String),
  ],
);
class Sub extends Console {
  hello() {
    this.log('hello');
  }
}
const so = mk();
const s = new Sub(so);
s.hello();
const { log } = s;
log('unbound');
s.log = 5;
T('sub', () => [s instanceof Sub, s instanceof Console, so.c]);
// errors of the stream
{
  const w = new Writable({
    write(b, e, cb) {
      cb(new Error('bad'));
    },
  });
  const q = new Console({ stdout: w });
  q.log('x');
  w.on('error', (e) => console.log('seen', e.message));
  const w2 = new Writable({
    write() {
      throw new Error('thrown');
    },
  });
  T('ig', () => new Console(w2).log('x'));
  T('noig', () => new Console({ stdout: w2, ignoreErrors: false }).log('x'));
  const bad = {
    write() {
      throw new Error('w3');
    },
    on() {},
    once() {},
    removeListener() {},
  };
  T('dumb', () => new Console(bad).log('x'));
  T('dumb2', () => new Console({ stdout: bad, ignoreErrors: false }).log('x'));
  T('dumb3', () =>
    new Console({
      stdout: {
        write() {
          return true;
        },
      },
    }).log('x'));
}
{
  const m = new Console({ stdout: mk(), inspectOptions: new Map([]) });
  T('map', () => m.log({ a: 1 }));
  const so = mk(), se = mk();
  const k = new Console({
    stdout: so,
    stderr: se,
    inspectOptions: new Map([[so, { depth: 0 }], [se, { compact: 1 }]]),
  });
  k.log({ a: { b: 1 } });
  k.error({ a: { b: 1 } });
  console.log(so.c, se.c);
}
{
  const so = mk();
  so.isTTY = true;
  so.getColorDepth = () => 8;
  const k = new Console(so);
  k.log({ a: 1 }, 'x');
  k.log('%o', 'z');
  const k2 = new Console({ stdout: so, colorMode: false });
  k2.log({ a: 1 });
  const k3 = new Console({ stdout: mk(), colorMode: true });
  k3.log({ a: 1 });
  console.log(so.c, k3._stdout.c);
  so.columns = 80;
  process.env.TERM = 'xterm'; // (without it there may be no clear)
  k.clear();
  k.dir({ a: 1 });
  k.table([{ a: 1 }]);
  console.log(so.c);
}
T('profile', () => [console.profile(), console.profileEnd(), console.timeStamp()]);
{
  const c2 = new Console({ stdout: mk(), stderr: mk() });
  const ks = Object.keys(c2);
  const pd = Object.getOwnPropertyDescriptor(c2, 'log');
  console.log(
    ks.length,
    pd.enumerable,
    pd.writable,
    c2.log.name,
    c2.log.length,
    Console.prototype.log?.name,
    c2.error === c2.warn,
    c2.log === c2.info,
  );
}

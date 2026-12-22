// URLPattern (research 38 phase U6c, review round 1): an argument that is not given is not read.
// node's C++ binding reads args[i], and an index past the end is undefined with no lookup, so an
// accessor '0', '1' or '2' on Object.prototype never runs for the constructor, exec or test,
// and the brand check ("Illegal invocation") comes first. The results are kept in a Map and
// printed once the accessors are gone, so the test code itself reads no index while they are
// there.
'use strict';
const P = URLPattern;
const p0 = new P({ pathname: '/a/:x' });
const out = new Map();
let hits = '';
let n = 0;
const KEYS = ['0', '1', '2'];
function arm(mode) {
  hits = '';
  for (const k of KEYS) {
    Object.defineProperty(Object.prototype, k, {
      configurable: true,
      get() {
        hits += k;
        if (mode === 'throw') throw new Error('getter ' + k);
        return 'GOT' + k;
      },
      // A write of an index key defines an own data property, so only reads reach the getter.
      set(v) {
        Object.defineProperty(this, k, { value: v, writable: true, enumerable: true, configurable: true });
      },
    });
  }
}
function disarm() {
  for (const k of KEYS) delete Object.prototype[k];
}
function run(label, f) {
  let s;
  try {
    const v = f();
    if (v === null || typeof v !== 'object') s = 'ok ' + String(v);
    else if (v instanceof P) s = 'ok URLPattern ' + v.pathname;
    else s = 'ok object';
  } catch (e) {
    s = 'threw ' + (e && e.name) + ' ' + (e && e.message);
  }
  out.set(n++, label + ': ' + s + ' | reads "' + hits + '"');
}
class Sub extends P {}
for (const mode of ['throw', 'value']) {
  out.set(n++, '--- getters that ' + mode);
  arm(mode); run('new P()', () => new P());
  arm(mode); run('new P(init)', () => new P({ pathname: '/y' }));
  arm(mode); run('new P(s, base)', () => new P('/x', 'https://e.example'));
  arm(mode); run('new Sub()', () => new Sub());
  arm(mode); run('Reflect.construct(P, [], Object)', () => Reflect.construct(P, [], Object));
  arm(mode); run('p.test()', () => p0.test());
  arm(mode); run('p.exec()', () => p0.exec());
  arm(mode); run('p.test(url)', () => p0.test('https://e.example/a/1'));
  arm(mode); run('p.exec(url)', () => p0.exec('https://e.example/a/1'));
  arm(mode); run('test.call({})', () => P.prototype.test.call({}));
  arm(mode); run('exec.call({})', () => P.prototype.exec.call({}));
  arm(mode); run('test.call(undefined)', () => P.prototype.test.call(undefined));
  arm(mode); run('exec.call(1, "x")', () => P.prototype.exec.call(1, 'x'));
  disarm();
}
// Arguments that are numbers: the array of a call is one of doubles when a number is no int32.
out.set(n++, '--- numbers');
hits = '';
const NUMBERS = [[1], [1.5], [NaN], [-0], [Infinity], [2 ** 40], [1, 2.5], [1.5, 1], [1.5, 2.5], [1.5, 2.5, 3.5],
  [0.5, 1, 2, 3], [undefined, 1.5], [{}, 1.5], ['https://e.example/', undefined, 1.5], [1.5, 'https://e.example/']];
for (const args of NUMBERS) {
  const names = args.map((a) => (Object.is(a, -0) ? '-0' : typeof a === 'object' ? '{}' : String(a)));
  run('new P(' + names.join(', ') + ')', () => new P(...args));
}
run('new P(1.5), no spread', () => new P(1.5));
run('new P(1.5, 2.5, 3.5), no spread', () => new P(1.5, 2.5, 3.5));
run('new Sub(0.5)', () => new Sub(0.5));
run('Reflect.construct(P, [0.5])', () => Reflect.construct(P, [0.5]));
for (const [, line] of out) print(line);
print('length', P.length, P.prototype.exec.length, P.prototype.test.length);
print('explicit undefined', new P({ pathname: '/x' }, undefined).pathname, p0.test('https://e.example/a/1', undefined),
  p0.exec(undefined, undefined));

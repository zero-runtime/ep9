// util.promisify: the callback form, util.promisify.custom, the copied properties, and the
// custom forms of setTimeout and setImmediate.
const util = require('util');
function cbStyle(a, b, cb) {
  setImmediate(() => cb(null, a + b));
}
cbStyle.extra = 'kept';
const p = util.promisify(cbStyle);
console.log(p.name, p.length, p.extra, Object.getPrototypeOf(p) === Function.prototype);
console.log(util.promisify(cbStyle) !== p, util.promisify(p) === p);
console.log(p[util.promisify.custom] === p);
p(1, 2).then((v) => console.log('sum', v));
const failing = util.promisify((cb) => cb(new Error('failed')));
failing().catch((e) => console.log('rejected', e.message));
const falsy = util.promisify((cb) => cb(0, 'v'));
falsy().then((v) => console.log('falsy error is no error', v));
const multi = util.promisify((cb) => cb(null, 'a', 'b'));
multi().then((v) => console.log('first value', v));
function withCustom() {}
withCustom[util.promisify.custom] = () => Promise.resolve('custom');
const pc = util.promisify(withCustom);
console.log(pc === withCustom[util.promisify.custom]);
pc().then((v) => console.log(v));
const badCustom = () => {};
badCustom[util.promisify.custom] = 1;
for (const bad of [undefined, null, 1, 'f', {}, badCustom]) {
  try {
    util.promisify(bad);
  } catch (e) {
    console.log(e.code, e.message);
  }
}
async function returnsPromise(cb) {
  cb(null, 'ok');
}
util.promisify(returnsPromise)().then((v) => console.log('returned promise', v));
class C {
  constructor() {
    this.v = 5;
  }
  m(cb) {
    cb(null, this.v);
  }
}
const c = new C();
c.pm = util.promisify(c.m);
c.pm().then((v) => console.log('this kept', v));
const sleep = util.promisify(setTimeout);
console.log(sleep === setTimeout[util.promisify.custom], typeof sleep);
const d = Object.getOwnPropertyDescriptor(setTimeout, util.promisify.custom);
console.log(typeof d.get, d.enumerable, d.configurable);
// The timer forms run after the callbacks above (a timer of 20 ms, then an immediate).
setTimeout(async () => {
  console.log(await sleep(20, 'slept'));
  console.log(await util.promisify(setImmediate)('immediate'));
  console.log(await sleep());
  for (const args of [['x'], [1, 'v', { ref: 1 }], [1, 'v', null], [1, 'v', { signal: {} }]]) {
    await sleep(...args).catch((e) => console.log(e.code, e.message));
  }
}, 20);

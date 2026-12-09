// util.callbackify: the callback runs on the next tick with (null, value) or the reason; a
// falsy reason is wrapped in ERR_FALSY_VALUE_REJECTION.
const util = require('util');
async function ok(a) {
  return a * 2;
}
const cbOk = util.callbackify(ok);
console.log(cbOk.name, cbOk.length);
cbOk(21, (err, v) => console.log('ok', err, v));
const cbFail = util.callbackify(async () => {
  throw new Error('nope');
});
cbFail((err) => console.log('fail', err.message));
for (const reason of [null, undefined, 0, false, '']) {
  util.callbackify(() => Promise.reject(reason))((err) => {
    console.log('falsy', JSON.stringify(reason), err instanceof Error, err.code, err.message, err.reason, Object.keys(err));
  });
}
const thisCb = util.callbackify(async function () {
  return this.v;
});
thisCb.call({ v: 'this kept' }, (err, v) => console.log(v));
function named(a, b) {
  return Promise.resolve(a + b);
}
Object.defineProperty(named, 'name', { value: 7 });
const cbNamed = util.callbackify(named);
console.log(cbNamed.name, cbNamed.length);
for (const bad of [undefined, 1, {}]) {
  try {
    util.callbackify(bad);
  } catch (e) {
    console.log(e.code, e.message);
  }
}
try {
  cbOk(1, 'not a function');
} catch (e) {
  console.log(e.code, e.message);
}
console.log('sync end');
process.nextTick(() => console.log('tick before callbacks?'));

// stress-every: 1000
// A delay that is not in 1..2**31-1 (also NaN, a negative, undefined) is 1, and a string is a
// number; all of these are delay 1, so they run in the order they were set. A callback that is
// not a function is a TypeError.
const delays = [-5, NaN, Infinity, undefined, 0, '1', null, true];
delays.forEach((d, i) => setTimeout(() => print('t', i, String(d)), d));
for (const f of ['code', 1, undefined, {}]) {
  try {
    setTimeout(f, 1);
    print('no error for', typeof f);
  } catch (e) {
    print(e instanceof TypeError, e.name);
  }
}
try {
  setImmediate(null);
} catch (e) {
  print('setImmediate', e.name);
}
try {
  queueMicrotask(42);
} catch (e) {
  print('queueMicrotask', e.name);
}

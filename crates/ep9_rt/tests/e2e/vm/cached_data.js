// node: 24.22.1
// stress-every: 20
// The cachedData of vm.Script and of vm.compileFunction: made, taken back, refused.
const vm = require('vm');
const e1 = (f) => {
  try {
    return f();
  } catch (e) {
    return `${e.name} ${e.code} ${e.message}`;
  }
};
const source = '(function outer() { return function inner() { return 42; } })()()';
const s = new vm.Script(source, { filename: 'a.js' });
const d = s.createCachedData();
console.log(Buffer.isBuffer(d), d.length > 0);
const s2 = new vm.Script(source, { filename: 'a.js', cachedData: d });
console.log(s2.cachedDataRejected, s2.runInThisContext());
for (const c of [Buffer.alloc(0), Buffer.from('garbage'), d.subarray(0, d.length >> 1)]) {
  console.log(
    c.constructor.name,
    e1(() => {
      const s = new vm.Script(source + ' + ' + c.length, { cachedData: c });
      return [s.cachedDataRejected, s.runInThisContext() > 42 || c.length === 0].join();
    }),
  );
}
for (const c of [new Uint8Array(d), new DataView(d.buffer, d.byteOffset, d.length)]) {
  console.log(
    c.constructor.name,
    e1(() => {
      const s = new vm.Script(source, { cachedData: c });
      return [s.cachedDataRejected, s.runInThisContext()].join();
    }),
  );
}

const f = vm.compileFunction('return a + b', ['a', 'b'], { produceCachedData: true });
console.log(f(1, 2), f.cachedDataProduced, Buffer.isBuffer(f.cachedData), Object.keys(f));
const f2 = vm.compileFunction('return a + b', ['a', 'b'], { cachedData: f.cachedData });
console.log(f2(1, 2), f2.cachedDataRejected);
const p = new vm.Script('1', { produceCachedData: true });
console.log(
  Object.keys(p),
  p.cachedDataProduced,
  p.cachedData.constructor.name,
  new vm.Script('1\n//# sourceMappingURL=abc').sourceMapURL,
);

// stress-every: 1000
// The delays that node changes to 1, with its warnings: one for each delay that is too large, one in all
// for a negative number and for NaN.
process.removeAllListeners('warning');
process.on('warning', (w) => print(w.name, JSON.stringify(w.message)));
const f = () => {};
for (const ms of [0, 0.5, undefined, null, '', false, true, '2', [], [3], 1.5, 2 ** 31 - 1, 2 ** 31, 2 ** 31, 1e21,
  Infinity, -1, -0, -5, -Infinity, NaN, 'x', {}, () => {}]) {
  const t = setTimeout(f, ms);
  const i = setInterval(f, ms);
  print(String(ms), t._idleTimeout, t._repeat, i._idleTimeout, i._repeat);
  clearTimeout(t);
  clearTimeout(i);
}
for (const ms of [1n, Symbol('s'), { valueOf() { throw new Error('valueOf'); } }]) {
  for (const set of [setTimeout, setInterval]) {
    try {
      set(f, ms);
      print('no error');
    } catch (e) {
      print(e.name, e.message);
    }
  }
}
for (const g of ['text', null, undefined, {}, 5]) {
  for (const set of [setTimeout, setInterval, setImmediate]) {
    try {
      set(g, { valueOf: () => print('never') });
      print('no error');
    } catch (e) {
      print(e.name, e.code, e.message);
    }
  }
}

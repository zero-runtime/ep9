// A hole in an array pattern takes one step of the iterator (next, done) and does not read `value`.
const log = [];
const steps = (n) => ({
  [Symbol.iterator]() {
    let i = 0;
    return {
      next() {
        const k = ++i;
        return { get done() { log.push('done' + k); return k > n; }, get value() { log.push('value' + k); return k; } };
      },
      return() { log.push('return'); return {}; },
    };
  },
});
const show = (name) => { print(name, log.join(' ')); log.length = 0; };
let v, w;
[, , ...v] = steps(3); show('rest');
print(v.join());
[, v] = steps(3); show('second');
[, ...v] = steps(1); show('empty rest');
const [, , ...x] = steps(3); show('const');
[v, , w] = steps(3); show('middle');
print(v, w);
[,] = steps(1); show('one hole');
[, , ,] = steps(1); show('more holes than steps');
[] = steps(1); show('no element');
(([, a]) => print(a))(steps(2)); show('parameter');
for (const [, b] of [steps(2)]) print(b);
show('for-of');
try {
  [,] = { [Symbol.iterator]: () => ({ next: () => 1 }) };
} catch (e) { print(e.name); }
try {
  [, v] = { [Symbol.iterator]: () => ({ next() { throw new Error('next'); }, return() { print('no return'); } }) };
} catch (e) { print(e.message); }
print([...function* () { const [, , c] = [1, 2, 3]; yield c; }()].join());

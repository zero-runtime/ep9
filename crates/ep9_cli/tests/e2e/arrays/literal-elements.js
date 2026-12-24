// stress-every: 101
// The computed elements of an array literal: each kind of value, after each kind that the site saw
// before, with constants, holes, spreads and nested literals around them. Then with an accessor and a
// read-only element on Array.prototype: a literal defines its elements and asks no prototype.
let out = '', log = '';
const V = [1, -0, 0.5, NaN, 2147483648, 'a', '', null, undefined, true, 7n, Symbol.iterator, { x: 1 }, [1, 2], () => 1];
function show(x) {
  if (Array.isArray(x)) return '[' + Array.from({ length: x.length }, (_, i) => (i in x ? show(x[i]) : '')).join() + ']';
  if (Object.is(x, -0)) return '-0';
  if (typeof x === 'bigint') return x + 'n';
  return typeof x === 'object' && x ? '{' + Object.keys(x) + '}' : typeof x === 'function' ? 'f' : String(x);
}
const SITES = [
  () => (a, b) => [a, b], () => (a, b) => [1, a, 2, b, 3], () => (a, b) => [0.5, a, 1.5, b], () => (a, b) => ['s', a, , b, ,],
  () => (a, b) => [, a], () => (a, b) => [[a], [b, a], [[b]]], () => (a, b) => [...[a, b], a, b], () => (a, b) => [a, ...[b, b], , a],
  () => (a, b) => [a, [b], { y: a }], () => (a, b) => [a = b, a, b = 1, b], () => (a, b) => [a, b, a, b, a, b, a, b, a, b, a, b, a, b, a, b, a, b, a, b],
  () => (a, b) => [(log += 'x', a), (log += 'y', b)], () => (a, b) => [a, b].length, () => (a, b) => [a, b].concat([b, a]),
  () => (a, b) => { const r = []; for (let i = 0; i < 3; i++) r.push([i, a, i + 0.5, b]); return r; },
];
function run(title) {
  let h = 0, first = '';
  for (const make of SITES) for (const warm of [[1, 2], [0.5, 1], ['a', null]]) {
    // A new function for each kind that it sees first.
    const f = make();
    for (let i = 0; i < 3; i++) f(...warm);
    for (const a of V) for (const b of [-0, 0.5, 'b', undefined, 3]) {
      const s = show(f(a, b));
      if (a === 1 && b === -0) first += s + ' ';
      for (let i = 0; i < s.length; i++) h = (Math.imul(h, 31) + s.charCodeAt(i)) | 0;
    }
  }
  out += title + ' ' + h + ' ' + log.length + '\n' + first + '\n';
}
run('plain');
// What the new arrays are: extensible, writable, with a right length.
for (const f of [(a, b) => [a, b], (a, b) => [a, 1, , b]]) {
  const r = f({}, 0.5);
  out += JSON.stringify(Object.getOwnPropertyDescriptors(r)) + r.push(1) + r.length + (2 in r) + '\n';
}
let sets = 0;
Object.defineProperty(Array.prototype, 1, { set(v) { sets++; }, get() { return 'inherited'; }, configurable: true });
Object.defineProperty(Array.prototype, 3, { value: 'fixed', writable: false, configurable: true });
const two = (a, b) => [a, b], four = (a, b) => [a, , b, a], hole = (a) => [a, , a];
const before = [two(1, 2), two('a', 'b'), four(1, 2), hole(0.5), two(null, undefined)];
delete Array.prototype[1];
delete Array.prototype[3];
out += before.map(show).join(' ') + ' ' + sets + '\n';
run('after an accessor on the prototype');
print(out.trimEnd());

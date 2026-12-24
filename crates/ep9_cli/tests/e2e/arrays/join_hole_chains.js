// stress-every: 9973
// join and toLocaleString over long runs of holes, for objects whose next element is not known or is
// hard to find: each object of the prototype chain counts. A look for the next element at each index
// would make these runs take minutes.
const { join, toLocaleString } = Array.prototype;
const N = 12000;
function show(name, o) {
  for (const f of [join, toLocaleString]) {
    const s = f.call(o);
    print(name, s.length, s.replace(/,{4,}/g, (m) => '<' + m.length + '>').slice(0, 120));
  }
}
const holes = (a = []) => { a.length = N; a[7] = 'a'; a[N - 3] = 'z'; return a; };
// Holes in a store that has room for each index.
const store = (a = [], keep = () => false) => {
  for (let i = 0; i < N; i++) a[i] = i;
  for (let i = 0; i < N; i++) if (!keep(i)) delete a[i];
  return a;
};
const named = (o, count) => { for (let i = 0; i < count; i++) o['name' + i] = i; return o; };
const under = (o, proto) => Object.setPrototypeOf(o, proto);

// Objects on the chain with a [[Get]] of their own.
let gets = 0;
const proxy = new Proxy([], { get(t, k, r) { gets++; return k === '300' ? 'P' : Reflect.get(t, k, r); } });
show('proxy', under(holes(), proxy));
print('gets', gets);
show('proxy, store', under(store(), new Proxy([], {})));
show('String', under(holes(), new String('string')));
show('String, store', under(store(), new String('string')));
show('typed array', under(holes(), new Uint8Array([1, 2, 3])));
show('arguments', under(holes(), (function () { return arguments; })('x', 'y')));
show('String far up', under(holes(), under([], under({}, new String('ab')))));

// Long chains.
for (const levels of [1, 6, 9, 40]) {
  let C = Array;
  for (let i = 0; i < levels; i++) C = class extends C {};
  show(levels + ' classes', holes(new C()));
  C.prototype[400] = 'proto';
  show(levels + ' classes, an index on the last', holes(new C()));
}
let deep = { 500: 'deep' };
for (let i = 0; i < 30; i++) deep = Object.create(deep);
show('30 objects', under({ length: N, 2: 'x' }, deep));

// Index keys among the names, and many names.
const accessor = (o, i) => Object.defineProperty(o, i, { get() { return 'g' + (this.length - N); }, enumerable: true });
show('accessor', accessor({ length: N }, 5));
show('10000 names, accessor', accessor(named({ length: N }, 10000), 5));
show('10000 names', named({ length: N, 9: 'x' }, 10000));
show('far index', { length: N, 9000: 'far' });
show('names on the prototype', under(holes(), accessor(named({}, 5000), 900)));

// The search finds an element that has no text, or finds little, again and again.
show('many short runs', named(store({ length: N }, (i) => i % 5000 === 0), 3000));
show('undefined elements', under(store(), new Array(N).fill(undefined)));
show('undefined and null', new Array(N).fill(undefined, 0, 9000).fill(null, 9000));
show('holes in the prototype', under(store([], (i) => i % 7000 === 0), store([], (i) => i === 123)));
const sparse = [];
for (let i = 0; i < 300; i++) sparse[i * 7000000] = i % 50 ? undefined : i;
sparse.length = N;
sparse[N + 5000000] = 'end';
print('sparse', sparse.join('').length);

// The object changes at the first element with a text.
const cut = holes(under([], new String('')));
cut[100] = { toString() { cut.length = 200; return 'cut'; }, toLocaleString() { cut[N] = 'grown'; return 'late'; } };
show('changes', cut);

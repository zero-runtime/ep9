// URLSearchParams makes its 5 tables (hexTable, isHexTable, unhexTable, noEscape, paramHexTable)
// at their first use (map M4 W7 piece P4a USP; node makes them when its files load, before user
// code runs). Owner policy RT-PRIMORDIALS: a patch that user code makes before that first use
// must not change them. So this program is its own process, and the patches come before the
// first URLSearchParams use:
// - %ArrayIteratorPrototype%.next maps each number to 1 (node makes an Int8Array table from an
//   array literal, which runs the array iterator);
// - Array[Symbol.species] gives a frozen array (node's paramHexTable is a slice of hexTable);
// - index setters on Array.prototype (126, '~') and Object.prototype (32, ' ') keep the value,
//   and their getters give '!' (node writes hexTable into a new Array(256)).
// node's results ignore all of them. The patches are taken back before print (the print of
// node's driver calls Array.prototype.map).
const ArrayIteratorPrototype = Object.getPrototypeOf([][Symbol.iterator]());
const next = ArrayIteratorPrototype.next;
const speciesDesc = Object.getOwnPropertyDescriptor(Array, Symbol.species);
const hits = { next: 0, species: 0, set: 0, get: 0 };

const setters = [[Array.prototype, '126'], [Object.prototype, '32']];
for (let i = 0; i < setters.length; i++) {
  Object.defineProperty(setters[i][0], setters[i][1], {
    get() { hits.get++; return '!'; },
    set(v) { hits.set++; },
    configurable: true,
  });
}
Object.defineProperty(Array, Symbol.species, {
  get() { hits.species++; return function Frozen() { return Object.freeze([]); }; },
  configurable: true,
});
ArrayIteratorPrototype.next = function () {
  const r = Reflect.apply(next, this, []);
  if (typeof r.value === 'number') {
    hits.next++;
    r.value = 1;
  }
  return r;
};

const out = [];
try {
  const a = new URLSearchParams('a=%41%zz&b=%C3%A9&c+d=e~f');
  out.push(a.toString(), a.get('a'), a.get('c d'));
  out.push(new URLSearchParams([['a b', 'c~d é']]).toString());
  out.push(new URLSearchParams('k=%2x%41').get('k'));
  out.push(new URLSearchParams('x=%E4%B8%AD%F0%9F%98%80%zz').get('x'));
  const c = new URLSearchParams();
  c.append('sp ace', "~*-._!'()");
  out.push(c.toString());
} catch (e) {
  out.push(`threw: ${e.constructor.name}`);
}

ArrayIteratorPrototype.next = next;
Object.defineProperty(Array, Symbol.species, speciesDesc);
for (let i = 0; i < setters.length; i++) delete setters[i][0][setters[i][1]];

for (const line of out) print(line);
print('numbers mapped:', hits.next, 'species reads:', hits.species, 'setter calls:', hits.set,
  'getter calls:', hits.get);

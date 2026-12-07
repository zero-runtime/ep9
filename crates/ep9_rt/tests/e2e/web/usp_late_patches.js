// URLSearchParams under patches that user code makes after the bootstrap (map M4 W7 piece P4a
// USP). Each block is a case where ep9 gave another result than node v24.22.1 before:
// 1. An index setter on Array.prototype that keeps the value: node pushes to its arrays (the
//    index writes, then the length), so the length still grows by 2 for a pair.
// 2. The UTF-8 step of the byte path: node does it in C++, so an index setter does not see it.
// 3. The text of ERR_INVALID_ARG_TYPE with an index setter at 0 (node pushes to `types`).
// 4. and 5. A throwing %ArrayIteratorPrototype%.next or Array.prototype[Symbol.iterator]: node's
//    error builders run no array iterator, so each error keeps its code.
// The program keeps its text in a string while a patch is on (no array writes of its own) and
// takes each patch back before print (the print of node's driver calls Array.prototype.map).
let out = '';
function row(name, f) {
  try {
    out += `${name}: ${f()}\n`;
  } catch (e) {
    out += `${name}: threw ${e.constructor.name} ${e.code === undefined ? '-' : e.code} ${e.message}\n`;
  }
}
function setter(key, value) {
  let calls = 0;
  Object.defineProperty(Array.prototype, key, {
    get() { return value; },
    set(v) { calls++; },
    configurable: true,
  });
  return () => {
    delete Array.prototype[key];
    return calls;
  };
}

// 1.
const pairSet = new Set(['a', 'b']);
let done = setter('1', 'G');
let p;
row('append', () => { p = new URLSearchParams(); p.append('a', 'b'); return `${p.size} ${p}`; });
row('set', () => { p = new URLSearchParams(); p.set('a', 'b'); return `${p.size} ${p}`; });
row('set again', () => { p.set('c', 'd'); return `${p.size} ${p}`; });
row('getAll', () => {
  p = new URLSearchParams('a=1&a=2');
  const v = p.getAll('a');
  return `${p.size} ${v[0]} ${v[1]}`;
});
row('sequence of arrays', () => { p = new URLSearchParams([['a', 'b'], ['c', 'd']]); return `${p.size} ${p}`; });
row('sequence of iterables', () => { p = new URLSearchParams([pairSet]); return `${p.size} ${p}`; });
row('record', () => { p = new URLSearchParams({ a: 'b', c: 'd' }); return `${p.size} ${p}`; });
row('record, 2 keys the same as USVString', () => {
  p = new URLSearchParams({ '\uD800': '1', '�': '2', e: '3' });
  return `${p.size} ${p}`;
});
row('parse', () => { p = new URLSearchParams('a=b'); return `${p.size} ${p.get('a')}`; });
row('parse 2', () => { p = new URLSearchParams('a=b&c=d&e'); return `${p.size} ${p}`; });
row('parse %', () => { p = new URLSearchParams('a=%41+b&c=%zz'); return `${p.size} ${p}`; });
out += `setter calls: ${done()}\n`;

// 2.
done = setter('20', 0x21);
row('byte path', () => JSON.stringify(new URLSearchParams('k=abcdefghijklmnopqrstuvwxyz%FF').get('k')));
out += `setter calls: ${done()}\n`;

// 3.
done = setter('0', 'G0');
row('forEach(1)', () => new URLSearchParams().forEach(1));
row('append()', () => new URLSearchParams().append());
out += `setter calls: ${done()}\n`;

// 4. and 5.
const errorRows = () => {
  row('get on {}', () => URLSearchParams.prototype.get.call({}, 'a'));
  row('get()', () => new URLSearchParams().get());
  row('append(a)', () => new URLSearchParams().append('a'));
  row('not iterable', () => new URLSearchParams({ [Symbol.iterator]: 1 }));
  row('next on {}', () => new URLSearchParams().keys().next.call({}));
  row('size on 1', () => Object.getOwnPropertyDescriptor(URLSearchParams.prototype, 'size').get.call(1));
};
const ArrayIteratorPrototype = Object.getPrototypeOf([][Symbol.iterator]());
const next = ArrayIteratorPrototype.next;
ArrayIteratorPrototype.next = function () { throw new Error('patched next'); };
errorRows();
ArrayIteratorPrototype.next = next;
const iterator = Array.prototype[Symbol.iterator];
Array.prototype[Symbol.iterator] = function () { throw new Error('patched @@iterator'); };
errorRows();
Array.prototype[Symbol.iterator] = iterator;

print(out.slice(0, -1));

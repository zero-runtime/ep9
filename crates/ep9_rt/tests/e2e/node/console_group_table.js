// console.group, count, table, dir, dirxml and time: what they write to stdout. (The labels that do
// not exist, the asserts and the traces go to stderr.)
console.group('G', 1);
console.log('a\nb');
console.group();
console.log({ a: 1 });
console.groupEnd();
console.dir([1]);
console.assert(false, 'x\ny');
console.groupEnd();
console.groupEnd();
console.log('out');
console.groupCollapsed('c');
console.count();
console.count('a');
console.count('default');
console.count(undefined);
console.count(null);
console.countReset();
console.count();
console.groupEnd();
console.table([{ a: 1, b: 2 }, { a: 3 }]);
console.table([[1, 2], [3]]);
console.table(5);
console.table('x');
console.table(null);
console.table([]);
console.table({});
console.table([1, 'a', null]);
console.table({ x: { q: 1 }, y: { q: { z: 1 } } });
console.table(new Map([['a', 1], ['b', { c: 1 }]]));
console.table(new Set([1, 'b']));
console.table([{ a: 1, b: 2 }, { a: 3, b: 4 }], ['b']);
console.table([{ name: '日本', v: 'é' }]);
console.table([1, { a: 1 }, [5]]);
console.group('table in a group');
console.table([[1]]);
console.groupEnd();
console.dirxml({ a: 1 }, 2);
console.time('t');
console.log(typeof console.timeStamp());
// The methods need no receiver, and have the names of node.
const { log, group, groupEnd } = console;
group('g');
log('in');
groupEnd();
log(log.name, group.name, console.table.length, group.length, console.count.length, console.time.length);
log(Object.prototype.toString.call(console), String(globalThis), Object.prototype.toString.call(globalThis));
// A lone surrogate is shown by its number inside quotes, in a key and in a boxed string.
console.log(['a\ud800b', '\udc00'], { '\ud801': 1 }, Object('\udfff'), ['\ufffd'], '\ufffd');
// The rows and columns of a table: a list of columns with symbols and absent keys, rows that are
// no objects, typed arrays in a cell.
console.table(new Set([Symbol.iterator, new Uint16Array(200)]));
console.table([5, { b: 1, 1: 2, 0: 3 }], ['b', '1', 'zz', 0, Symbol('q')]);
console.table([1, 2], []);
console.table([[1]], [undefined, null]);
console.table([{ a: new Uint16Array(5), b: { a: 1, b: 2, c: 3 } }]);
try { console.table([], 1); } catch (e) { console.log(String(e), e.code); }
// Column names that are read only when there is a row; a function and a string with a column list.
const np = Object.assign(Object.create(null), { n: [] }); const T = (...a) => { try { console.table(...a); } catch (e) { console.log(String(e)); } };
T([], [np, 5]); T([1], [np, 5]); T([{ a: 1 }], [np]); T(new Map(), [np]); T({ a: 1 }, [Object(Symbol('b')), { toString() { return 'a'; } }]); T(Object.assign(() => {}, { p: { q: [] } }), []); T(() => 1, ['a']); T('%s x', ['a']); T(5, ['a']); T(Symbol('x'), []); T(null, []); T({ a: { b: { c: { d: 1 } } } }, undefined); T(new Proxy([1, 2], {}));

// The list of the columns is checked first, whatever the data is.
const revoked = Proxy.revocable([1], {});
revoked.revoke();
for (const args of [[-0, class {}], [null, 5], ['x', {}], [Symbol('q'), 5], [{}, 5], [[1], revoked.proxy], [[{ a: 1 }], new Proxy(['a'], {})]]) {
  try {
    console.table(...args);
  } catch (e) {
    console.log(String(e));
  }
}

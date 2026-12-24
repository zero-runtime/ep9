// node: 24.22.1
// Texts of very long arrays: an error or a result at once, and no text of the holes in memory. Then
// toLocaleString of arrays with long runs of holes, and every way out of the search for the next one.
function text(name, f) {
  try { print(name, f().length); } catch (e) { print(name, String(e)); }
}
const a = [];
a.length = 2 ** 32 - 1;
text('String', () => String(a));
text('join', () => a.join());
text('toString', () => a.toString());
text('toLocaleString', () => a.toLocaleString());
text('concat', () => [a] + '');
text('template', () => `${a}`);
text('nested toLocaleString', () => [1, a].toLocaleString());
text('empty separator', () => a.join(''));

const locale = Array.prototype.toLocaleString;
text('length 2**32', () => locale.call({ length: 2 ** 32 }));
text('length 1e100', () => locale.call({ length: 1e100 }));
text('length Infinity', () => locale.call({ length: Infinity }));
text('length -1', () => locale.call({ length: -1 }));
text('own error first', () => locale.call({ length: 2 ** 32 - 1, 0: { toLocaleString() { throw new Error('mine'); } } }));

function show(name, s) {
  print(name, s.length, s.replace(/,{4,}/g, (m) => '<' + m.length + '>'));
}
const sparse = (o) => { o[3] = 'a'; o[200] = 'b'; o[201] = null; o[700] = 'c'; return o; };
show('array', sparse([]).toLocaleString());
show('undefined elements', new Array(300).fill(undefined).toLocaleString());
show('ordinary object', locale.call(sparse({ length: 900 })));
show('proxy', locale.call(new Proxy(sparse([]), {})));
const maker = sparse([]);
maker[200] = { toLocaleString() { maker[250] = 'new'; return 'm'; } };
show('an element adds one', maker.toLocaleString());
const cutter = sparse([]);
cutter[200] = { toLocaleString() { cutter.length = 10; return 'cut'; } };
show('an element cuts', cutter.toLocaleString());
const getter = sparse([]);
Object.defineProperty(getter, 450, { get() { getter[460] = 'late'; return 'G'; } });
show('getter', getter.toLocaleString());

// An index key on a prototype: a hole gives its value, and the search goes on over the chain.
Array.prototype[400] = 'P';
show('prototype index', sparse([]).toLocaleString());
show('prototype index, join', sparse([]).join());
Object.prototype[500] = 'O';
show('two prototypes', sparse([]).join());
show('two prototypes, object', Array.prototype.join.call(sparse({ length: 600 })));
delete Array.prototype[400];
Object.defineProperty(Object.prototype, 500, { get() { return this.length; }, configurable: true });
show('getter on a prototype', sparse([]).join());
delete Object.prototype[500];
show('after them', sparse([]).join());
class Sub extends Array {}
Sub.prototype[333] = 'S';
show('subclass', locale.call(sparse(new Sub())));

// stress-every: 11
// join after a long run of elements with no text: the search for the next element, and every way
// out of it. The lengths are past 64 holes, where the search starts.
function show(name, s) {
  let h = 0;
  for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0;
  print(name, s.length, h, s.replace(/,{4,}|-{4,}/g, (m) => '<' + m.length + '>').slice(0, 90));
}
const join = Array.prototype.join;
const sparse = (o) => { o[3] = 'a'; o[200] = 'b'; o[201] = null; o[700] = 'c'; return o; };

show('array', sparse([]).join());
show('empty separator', sparse([]).join(''));
show('long separator', sparse([]).join('--'));
const packed = new Array(300).fill(undefined);
packed[299] = 'z';
show('undefined elements', packed.join());
const far = [];
far[5000000] = 'end';
show('sparse store', far.join('').concat('|'));
const many = [];
for (let i = 0; i < 100; i++) many[i * 3000000] = i;
show('many far elements', many.join(''));
show('ordinary object', join.call(sparse({ length: 900 }), '-'));
show('index in the names', join.call(sparse({ length: 900, x: 1, '01': 'no' }), '-'));

// The prototype has an index key: a hole gives its value.
Array.prototype[400] = 'P';
show('prototype index', sparse([]).join());
delete Array.prototype[400];
show('prototype index gone', sparse([]).join());
class Sub extends Array {}
Sub.prototype[333] = 'S';
show('subclass prototype', join.call(sparse(new Sub())));
show('object prototype', join.call(Object.assign(Object.create({ 500: 'O' }), { length: 600 })));

// Accessors, and steps that change the object while join runs.
const getter = sparse([]);
Object.defineProperty(getter, 450, { get() { getter[460] = 'late'; getter.length = 600; return 'G'; } });
show('getter', getter.join());
const maker = sparse([]);
maker[200] = { toString() { maker[250] = 'new'; return 'm'; } };
show('toString adds', maker.join());
const cutter = sparse([]);
cutter[200] = { toString() { cutter.length = 10; return 'cut'; } };
show('toString cuts', cutter.join());

// Objects with their own [[Get]].
let gets = 0;
const proxy = new Proxy(sparse([]), { get(t, k, r) { gets++; return Reflect.get(t, k, r); } });
show('proxy', join.call(proxy));
print('gets', gets);
show('proxy prototype', join.call(Object.setPrototypeOf(sparse([]), new Proxy([], { get: (t, k) => (k === '500' ? 'T' : undefined) }))));
show('arguments', join.call((function () { arguments.length = 300; arguments[299] = 'last'; return arguments; })(1, 2)));
show('string wrapper', join.call(Object.assign(new String('abc'), { 150: 'q' })));
show('string on the chain', join.call(Object.setPrototypeOf({ length: 200 }, new String('abc'))));
show('typed array', join.call(new Uint8Array(100)));
show('shrunk typed array', join.call(Object.setPrototypeOf({ length: 130 }, new Uint8Array([7, 8]))));

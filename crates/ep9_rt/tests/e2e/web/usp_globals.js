// URLSearchParams is a global from the start (map M4 W7 piece P4a USP): a data property as
// node's (writable, not enumerable, configurable), a class with node's prototype shape (the
// string keys in order, enumerable methods and the size getter, @@iterator === entries,
// @@toStringTag) and node's iterator objects. The symbol rows leave
// Symbol(nodejs.util.inspect.custom) out (test-whatwg-url-custom-searchparams-inspect.js and
// url_inspect.js read the custom inspect methods).
const show = (o, k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  const kind = 'value' in d ? `value ${typeof d.value}` : `get ${d.get && d.get.name} set ${d.set}`;
  print(String(k), kind, 'w', d.writable, 'e', d.enumerable, 'c', d.configurable);
};
const inspectKey = Symbol.for('nodejs.util.inspect.custom');
const symbols = (o) => Object.getOwnPropertySymbols(o).filter((s) => s !== inspectKey).map(String).join(' | ');

const C = URLSearchParams;
show(globalThis, 'URLSearchParams');
print(typeof C, C.name, C.length, Object.keys(globalThis).includes('URLSearchParams'));
print(Object.getPrototypeOf(C) === Function.prototype, Object.getOwnPropertyNames(C).join(' | '));
const p = C.prototype;
print(Object.getOwnPropertyNames(p).join(' | '));
print(symbols(p));
for (const k of [...Object.getOwnPropertyNames(p), Symbol.toStringTag, Symbol.iterator]) show(p, k);
for (const k of Object.getOwnPropertyNames(p)) {
  const d = Object.getOwnPropertyDescriptor(p, k);
  const f = typeof d.value === 'function' ? d.value : d.get;
  print(k, 'name', f.name, 'length', f.length);
}
print(p[Symbol.iterator] === p.entries, p[Symbol.toStringTag]);
print(Object.prototype.toString.call(new C()), Object.prototype.toString.call(p));
try {
  C();
} catch (e) {
  print('call without new:', e.constructor.name, e.message);
}

// The iterator objects: one prototype for the 3 kinds; its prototype is %IteratorPrototype%;
// no constructor; an enumerable next; @@toStringTag 'URLSearchParams Iterator'.
const sp = new C('a=1&b=2');
const it = sp.keys();
const ip = Object.getPrototypeOf(it);
print(ip === Object.getPrototypeOf(sp.values()), ip === Object.getPrototypeOf(sp.entries()));
print(Object.getPrototypeOf(ip) === Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]())));
print(Object.getOwnPropertyNames(ip).join(' | '), '/', symbols(ip));
show(ip, 'next');
show(ip, Symbol.toStringTag);
print(ip.next.name, ip.next.length, Object.prototype.toString.call(it), it[Symbol.iterator]() === it);
print('constructor' in ip, ip.constructor === Object, Object.keys(it).length, Reflect.ownKeys(it).length);
print(JSON.stringify([...it]), JSON.stringify([...sp.values()]), JSON.stringify([...sp]));

// Instances have no own keys (node: private fields); JSON gives {}.
print(Reflect.ownKeys(sp).length, JSON.stringify(sp), sp instanceof C);

// A subclass works and keeps the class's brand.
class Sub extends C {
  extra() { return this.size; }
}
const s = new Sub('x=1&y=2');
print(s.get('x'), String(s), s instanceof C, s.extra(), Object.prototype.toString.call(s));
print(String(new C(s)), new C(s) instanceof Sub);

// The global is a plain data property: a write and a delete work.
const saved = globalThis.URLSearchParams;
globalThis.URLSearchParams = 1;
print('after write', globalThis.URLSearchParams);
delete globalThis.URLSearchParams;
print('after delete', typeof globalThis.URLSearchParams, 'URLSearchParams' in globalThis);
globalThis.URLSearchParams = saved;

// A new vm context has no URLSearchParams (node: the same).
print('vm', require('vm').runInNewContext('typeof URLSearchParams'));

// The fetch globals (R40 W2-1): after a read, node's data properties (writable, not enumerable,
// configurable); the class shapes (names, lengths, the own keys and attributes of the classes
// and prototypes, the toStringTags), the Headers iterator, and the errors of a wrong receiver.
const show = (v) => JSON.stringify(v);
const err = (e) => [e.name, e.code, show(e.message)].join(' ');
const names = ['Headers', 'Request', 'Response'];
for (const n of names) {
  const v = globalThis[n];
  const d = Object.getOwnPropertyDescriptor(globalThis, n);
  print(n, typeof v, v.name, v.length, 'value' in d, d.writable, d.enumerable, d.configurable, d.value === v);
}
print('keys', Object.keys(globalThis).filter((k) => names.includes(k)).length);
// The own keys, less node's util.inspect.custom (a gap of ep9_rt), with their attributes.
const custom = Symbol.for('nodejs.util.inspect.custom');
const keysOf = (o) => Reflect.ownKeys(o).filter((k) => k !== custom);
function describe(label, o) {
  print(label, keysOf(o).map(String).join(','));
  for (const k of keysOf(o)) {
    const d = Object.getOwnPropertyDescriptor(o, k);
    if ('value' in d) {
      const v = d.value;
      const what = typeof v === 'function' ? `function ${v.name} ${v.length}` : typeof v === 'object' ? typeof v : `${typeof v} ${show(v)}`;
      print(' ', String(k), 'data', d.writable, d.enumerable, d.configurable, what);
    } else {
      const g = d.get ? `${d.get.name} ${d.get.length}` : 'none';
      const s = d.set ? `${d.set.name} ${d.set.length}` : 'none';
      print(' ', String(k), 'accessor', d.enumerable, d.configurable, g, s);
    }
  }
}
for (const n of names) {
  describe(n, globalThis[n]);
  describe(`${n}.prototype`, globalThis[n].prototype);
}
print('iterator is entries', Headers.prototype[Symbol.iterator] === Headers.prototype.entries);
const it = new Headers([['a', '1']]).entries();
const IP = Object.getPrototypeOf(it);
const IteratorPrototype = Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]()));
describe('Headers Iterator', IP);
print('iterator proto', Object.getPrototypeOf(IP) === IteratorPrototype);
print('iterator own', Reflect.ownKeys(it).length, Object.prototype.toString.call(it), it[Symbol.iterator]() === it);
print('same iterator proto', Object.getPrototypeOf(new Headers().keys()) === IP);
print('instance own', Reflect.ownKeys(new Headers({ a: '1' })).length, Reflect.ownKeys(new Request('http://a/')).length, Reflect.ownKeys(new Response('x')).length);
print('tags', String(new Headers()), String(new Request('http://a/')), String(new Response()));
// Wrong receivers: node's TypeError "Illegal invocation" (code ERR_INVALID_THIS).
const receivers = [undefined, null, 1, {}];
function tryAll(label, f) {
  for (const self of receivers) {
    try {
      f(self);
      print(label, 'no throw');
    } catch (e) {
      print(label, self === null ? 'null' : typeof self, err(e));
    }
  }
}
for (const m of ['append', 'delete', 'get', 'has', 'set', 'getSetCookie', 'keys', 'values', 'entries', 'forEach']) {
  tryAll(`Headers ${m}`, (self) => Headers.prototype[m].call(self, 'a', 'b'));
}
tryAll('Headers Iterator next', (self) => IP.next.call(self));
for (const [C, list] of [[Request, ['method', 'url', 'headers', 'destination', 'referrer', 'referrerPolicy', 'mode', 'credentials', 'cache', 'redirect', 'integrity', 'keepalive', 'isReloadNavigation', 'isHistoryNavigation', 'body', 'bodyUsed', 'duplex']], [Response, ['type', 'url', 'redirected', 'status', 'ok', 'statusText', 'headers', 'body', 'bodyUsed']]]) {
  for (const k of list) {
    const g = Object.getOwnPropertyDescriptor(C.prototype, k).get;
    tryAll(`${C.name} get ${k}`, (self) => g.call(self));
  }
  tryAll(`${C.name} clone`, (self) => C.prototype.clone.call(self));
}
// The body readers give a rejected promise for a wrong receiver.
(async () => {
  for (const C of [Request, Response]) {
    for (const m of ['arrayBuffer', 'text', 'json', 'bytes']) {
      const p = C.prototype[m].call({});
      try {
        await p;
        print(C.name, m, 'resolved');
      } catch (e) {
        print(C.name, m, p instanceof Promise, err(e));
      }
    }
  }
  // A call with no new.
  for (const n of names) {
    try {
      globalThis[n]();
    } catch (e) {
      print('call', n, e.name);
    }
  }
})();

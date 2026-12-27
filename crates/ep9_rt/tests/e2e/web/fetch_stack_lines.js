// stress-every: 3
// The line of the library in `error.stack`: the function of undici that the program called, as node has
// it, next to the line of the program. (Node shows the helpers of undici above it, and the places in its
// file; a class of undici has the name `_Headers` in a method line.)
const line = (e) => {
  const lines = e.stack.split('\n').filter((l) => l.startsWith('    at '));
  const own = lines.findIndex((l) => !l.includes('node:internal/deps/undici/undici'));
  const lib = lines.slice(0, own).pop();
  return lib && lib.trim().replace(/:\d+:\d+\)$/, ')').replace('at _', 'at ');
};
const t = (name, f) => {
  try { f(); print(name, 'no error'); } catch (e) { print(name, e.name, '|', line(e)); }
};
t('Headers', () => new Headers(5));
t('Headers pair', () => new Headers([['a']]));
t('Headers name', () => new Headers({ 'a b': '1' }));
t('Response', () => new Response('a', { status: 1 }));
t('Response text', () => new Response('a', { statusText: 'a\n' }));
t('Response null body', () => new Response('a', { status: 204 }));
t('Request', () => new Request('/a'));
t('Request method', () => new Request('http://a.b', { method: 'a b' }));
t('Request none', () => new Request());
t('Reflect.construct', () => Reflect.construct(Headers, [5]));
class Sub extends Headers { constructor() { super(5); } }
t('subclass', () => new Sub());
t('subclass, no constructor', () => new (class extends Response {})('a', { status: 1 }));
for (const [name, ...args] of [['get'], ['has'], ['delete'], ['append', 'a'], ['set', 'a'], ['forEach'], ['set', 'a b', '1']]) {
  t(name, () => new Headers()[name](...args));
}
for (const name of ['get', 'has', 'delete', 'append', 'set', 'forEach', 'getSetCookie']) {
  t(`${name}, wrong this`, () => Headers.prototype[name].call({}, 'a', 'b'));
}
for (const name of ['status', 'ok', 'headers', 'body', 'bodyUsed', 'type']) {
  t(`Response ${name}`, () => Object.getOwnPropertyDescriptor(Response.prototype, name).get.call({}));
}
for (const name of ['method', 'url', 'headers', 'body', 'bodyUsed', 'mode', 'duplex']) {
  t(`Request ${name}`, () => Object.getOwnPropertyDescriptor(Request.prototype, name).get.call({}));
}
t('Response.json', () => Response.json(Symbol('a')));
t('Response.json init', () => Response.json(1, { status: 204 }));
t('clone', () => Response.prototype.clone.call({}));
const later = [];
for (const name of ['text', 'json', 'arrayBuffer', 'bytes']) {
  later.push(Response.prototype[name].call({}).catch((e) => print(name, e.name, '|', line(e))));
}
Promise.all(later).then(async () => {
  // Code of the program that a step calls: its line is first, then the one of the library.
  const inner = (f) => {
    try { f(); } catch (e) {
      const lines = e.stack.split('\n').slice(1);
      print(/at (Object\.)?(get )?[a-zA-Z]+ \(/.test(lines[0]), lines.some((l) => /at new Response \(node:internal\/deps\/undici\/undici/.test(l)));
    }
  };
  inner(() => new Response('a', { get status() { throw new Error('q'); } }));
  inner(() => new Response('a', { headers: { a: { toString() { throw new Error('q'); } } } }));
  inner(() => new Response({ toString() { throw new Error('q'); } }));
});

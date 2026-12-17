// The first write of `process`, `console`, `structuredClone` and `DOMException` before any read
// of them (globals_write_first.js has the same case for the 4 event globals). In ep9rt the
// write runs the setter of a lazy global, which takes the keys behind it off the global object
// and adds them again; in node it is a write of a data property (`process`: node's own
// accessor). The keys of user code keep their values and their order.
const g = globalThis;
g.za = 1;
Object.defineProperty(g, 'zb', { get: () => `b${za}`, enumerable: true, configurable: true });
g.zc = { c: 3 };
const c = g.zc;
const user = () => [za, zb, zc === c, zc.c, Object.keys(g).filter((k) => /^z\w$/.test(k)).join('')].join();
const desc = (k) => {
  const d = Object.getOwnPropertyDescriptor(g, k);
  return [String(d.value), d.writable, d.enumerable, d.configurable].join();
};
const keys = Object.getOwnPropertyNames(g).join();
print('before:', user());
process = 'p';
print('process:', process, user());
g.za = 2;
console = { text: 'c', toString: () => 'con' };
print('console:', console.text, desc('console'), user());
g.za = 3;
structuredClone = 's'.repeat(3);
print('structuredClone:', structuredClone, desc('structuredClone'), user());
g.za = 4;
DOMException = undefined;
print('DOMException:', DOMException, desc('DOMException'), user());
print('same keys:', Object.getOwnPropertyNames(g).join() === keys);
print('again:', process, String(console), structuredClone, typeof DOMException);
// The lazy globals that were not written are still right.
print('the others:', typeof Response, typeof Request, new Headers([['a', 'b']]).get('a'), new Event('x').type, user());

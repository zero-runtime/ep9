// URLSearchParams keeps working when user code patches the built-ins that node calls through
// primordials (map M4 W7 piece P4a USP, owner policy RT-PRIMORDIALS): lib/url.js captures them
// when it runs at the bootstrap. Each patch here is one that node's own results ignore too
// (node calls Array.prototype.slice, String.prototype.indexOf / slice / replaceAll,
// Array.prototype.push and Function.prototype.call on its values, so they are not here).
const patches = [
  [String.prototype, 'toWellFormed'], [String.prototype, 'charCodeAt'], [String.prototype, 'toUpperCase'],
  [String.prototype, 'toLowerCase'], [String.prototype, 'endsWith'], [String.prototype, 'includes'],
  [Array.prototype, 'join'], [Array.prototype, 'splice'], [Array.prototype, 'map'],
  [Array.prototype, 'includes'], [Array.prototype, 'indexOf'], [Array, 'isArray'],
  [Map.prototype, 'get'], [Map.prototype, 'set'], [Number.prototype, 'toString'],
  [Reflect, 'ownKeys'], [Reflect, 'getOwnPropertyDescriptor'], [Reflect, 'apply'],
  [Object, 'getPrototypeOf'], [JSON, 'stringify'], [RegExp.prototype, 'exec'], [globalThis, 'decodeURIComponent'],
];
const saved = patches.map(([o, k]) => Object.getOwnPropertyDescriptor(o, k));
const hits = [];
for (const [o, k] of patches) {
  Object.defineProperty(o, k, {
    value() { hits.push(k); throw new Error(`patched ${k} called`); },
    writable: true, configurable: true, enumerable: false,
  });
}

const out = [];
try {
  const sp = new URLSearchParams('?b=%C3%A9+1&a=%zz%41&a=2&c=\uD800');
  sp.append('d', 'x y~é');
  sp.set('e', '1');
  sp.delete('a', '2');
  sp.sort();
  out.push(sp.toString(), sp.get('b'), sp.getAll('a').length, sp.has('c', '�'), sp.size);
  const rec = new URLSearchParams({ 'k\uD800': 1, 'k\uFFFD': 2, z: 3 });
  out.push(rec.toString());
  const pairs = new URLSearchParams([['p', 'q'], new Set(['r', 's'])]);
  out.push(pairs.toString(), new URLSearchParams(pairs).toString());
  const seen = [];
  pairs.forEach((v, k) => { seen[seen.length] = `${k}:${v}`; });
  out.push(seen.length, [...pairs.keys()].length, [...pairs.values()].length, [...pairs.entries()].length);
  const big = new URLSearchParams();
  for (let i = 0; i < 60; i++) big.append(`k${59 - i}`, `${i}`);
  big.sort();
  out.push(big.size, big.toString().length);
  for (const f of [() => sp.forEach(1), () => sp.append('x'), () => new URLSearchParams([[1]]),
    () => URLSearchParams.prototype.get.call({}, 'a'), () => new URLSearchParams({ [Symbol.iterator]: 1 })]) {
    try { f(); } catch (e) { out.push(`${e.code} ${e.message.length}`); }
  }
} catch (e) {
  out.push(`threw: ${e.message}`);
}
patches.forEach(([o, k], i) => Object.defineProperty(o, k, saved[i]));

for (const line of out) print(line);
print('patched built-ins called:', hits.length);

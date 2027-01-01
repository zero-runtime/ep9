// Proxy and Reflect: each trap, a proxy as a prototype, on a hot path, and revoked.
const log = []; const names = ['get', 'set', 'has', 'deleteProperty', 'ownKeys', 'getOwnPropertyDescriptor', 'defineProperty', 'getPrototypeOf', 'setPrototypeOf', 'isExtensible', 'preventExtensions', 'apply', 'construct'];
const handler = Object.fromEntries(names.map((n) => [n, (...a) => { log.push(n + (typeof a[1] === 'string' ? ':' + a[1] : '')); return Reflect[n](...a); }]));
const p = new Proxy({ a: 1, get b() { return this.a + 1; } }, handler);
p.a = 5; p.c = p.b; delete p.a; 'c' in p; Object.keys(p); ({ ...p }); Object.getPrototypeOf(p); Object.setPrototypeOf(p, null); Object.isExtensible(p); Object.preventExtensions(p); for (const k in p) log.push('k ' + k);
console.log(log.join(' ')); log.length = 0;
const f = new Proxy(function F(x) { this && (this.x = x); return x; }, handler); f(1); new f({}); f.call(null, 2); console.log(log.join(' '));
const list = new Proxy([1, 2, 3], { get: (t, k, r) => (k === 'length' ? 2 : Reflect.get(t, k, r)) }); console.log([...list], list.map((x) => x * 2), JSON.stringify(list), Array.isArray(list));
const child = Object.create(new Proxy({}, { get: (t, k) => (typeof k === 'string' ? 'from proto ' + k : undefined), has: () => true })); child.own = 1; console.log(child.own, child.other, 'x' in child);
const frozen = new Proxy(Object.freeze({ v: 1 }), { get: () => 2 }); try { frozen.v; } catch (e) { console.log(e.name); }
const r = Proxy.revocable({}, {}); r.revoke(); try { r.proxy.x; } catch (e) { console.log(e.name); }
function read(o) { return o.v; }
let sum = 0; const plain = { v: 1 }; let calls = 0; const trap = new Proxy({ v: 2 }, { get(t, k) { calls++; return t[k] * 10; } });
for (let i = 0; i < 30000; i++) sum += read(i % 1000 === 999 ? trap : plain); console.log('sum', sum, calls);
const counter = new Proxy({}, { get: (t, k) => t[k] ?? 0 }); for (const w of 'a b a c b a'.split(' ')) counter[w]++; console.log(JSON.stringify(counter));

// stress-every: 5
// A shorter `length` of a sparse array (`pop`, an assignment, defineProperty): the elements at or
// past it go, from the highest one down; one that is not configurable stops the cut.
const make = (n) => { const a = []; a[4000000000] = 'far'; for (let i = 0; i < n; i++) a[i * 3] = i; a.length = 3 * n; return a; };
const text = (f) => { try { return String(f()); } catch (e) { return e.name + ': ' + e.message; } };
const a = make(400);
const popped = []; for (let i = 0; i < 7; i++) popped.push(String(a.pop()));
print(popped.join(), a.length, String(a.at(-1)));
a.length -= 4; print(a.length, a.pop(), a.length);
a.push('x', 'y'); print(a.length, a.pop(), a.pop(), a.length);
a.length = 100; print(a.length, Object.keys(a).length, a.lastIndexOf(33), a[99], String(a[1101]));
Object.defineProperty(a, 60, { configurable: false });
a.length = 61; print(a.length);
print(text(() => { 'use strict'; a.length = 60; }), a.length);
print(text(() => { 'use strict'; a.length = 3; }), a.length);
print(text(() => a.pop()), a.length, Reflect.set(a, 'length', 9), Reflect.defineProperty(a, 'length', { value: 9 }), a.length);
a.length = 5; print(a.length, String(a[60]));
const b = make(400); Object.defineProperty(b, 900, { configurable: false }); b.length = 0; print(b.length, Object.keys(b).length);
Object.defineProperty(b, 'length', { writable: false }); print(text(() => b.pop()), text(() => { 'use strict'; b.length = 2; }), b.length);
// `pop` looks one element up: 20,000 of them on 20,000 elements take no time
const c = make(20000); let s = 0; for (let i = 0; i < 20000; i++) { s += c.pop() ?? 0; } print(s, c.length);

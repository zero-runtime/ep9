// Random programs over a few Arrays, for the elements that go and come at index 0. Each seed is one
// program; its line is a digest of every result, length and element. The line does not depend on the
// engine: tests/array_front.rs compares the ways of this VM, and any other JS engine must print the
// same lines.
//
// FROM, TO: the seeds. PROTO: some programs put an index key on a prototype (that changes the ways of
// every later program in the same realm). LONG: the longest Arrays.
function run(FROM, TO, PROTO, LONG, print) {
  'use strict';
  const NOT_THERE = 7777;
  function program(seed) {
    let x = (seed * 0x9e3779b1 + 0x1234567) >>> 0;
    const rnd = (n) => {
      x ^= x << 13; x >>>= 0;
      x ^= x >>> 17;
      x ^= x << 5; x >>>= 0;
      return x % n;
    };
    let h = 17;
    const mix = (n) => { h = (Math.imul(h, 31) + (n | 0)) | 0; };
    const text = (s) => { mix(s.length); for (let i = 0; i < s.length; i++) mix(s.charCodeAt(i)); };
    const see = (v) => {
      if (typeof v === 'number') { mix(1); if (v === (v | 0)) mix(v); else text(String(v)); }
      else if (typeof v === 'string') { mix(2); text(v); }
      else if (typeof v === 'object' && v !== null) { mix(3); if ('id' in v) mix(v.id); }
      else text(String(v));
    };
    const whole = (a) => {
      mix(a.length);
      for (let i = 0; i < a.length; i++) { if (i in a) see(a[i]); else mix(NOT_THERE); }
      // (what is past the end must not be there)
      for (let i = a.length; i < a.length + 3; i++) if (i in a) text('past the end');
    };
    let next = 0;
    const makers = [
      () => next++,
      () => next++ + 0.5,
      () => 's' + next++,
      () => ({ id: next++ }),
      () => (next++ % 3 === 0 ? 'm' + next : next % 3 === 1 ? next : { id: next }),
    ];
    const kind = rnd(5);
    const one = () => makers[rnd(40) === 0 ? rnd(5) : kind]();
    const sizes = [0, 1, 3, 12, 40, 63, 64, 65, 66, 67, 90, 130, 300, 700, 1000, 1020, 1022, 1023, 1100, 2000, LONG];
    const fresh = () => {
      const n = sizes[rnd(sizes.length)];
      const a = rnd(6) === 0 ? new Array(rnd(2) * n) : [];
      if (a.length) for (let i = 0; i < n; i++) a[i] = makers[kind]();
      else for (let i = 0; i < n; i++) a.push(makers[kind]());
      return a;
    };
    const all = [fresh(), fresh()];
    const iterators = all.map((a) => a[Symbol.iterator]());
    let kept = [];
    const garbage = (n) => { for (let i = 0; i < n; i++) kept.push({ id: i, s: [i] }); if (kept.length > 500) kept = []; };
    const items = () => { const n = rnd(5), l = []; for (let i = 0; i < n; i++) l.push(one()); return l; };
    // Numbers by value, then the others as they stand. (With a comparator that is not consistent the order is
    // the choice of the engine.)
    const order = (p, q) => {
      const m = typeof p === 'number', n = typeof q === 'number';
      return m && n ? p - q : m ? -1 : n ? 1 : 0;
    };
    // An index near the start, near the end, or anywhere.
    const place = (a) => { const w = rnd(4); return w < 2 ? rnd(Math.min(a.length, 6) + 1) : w === 2 ? Math.max(0, a.length - rnd(6)) : rnd(a.length + 1); };
    const again = () => [1, 1, 2, 5, 70, 200][rnd(6)];
    const steps = [
      (a) => { for (let i = again(); i > 0; i--) see(a.shift()); },
      (a) => { for (let i = again(); i > 0; i--) a.push(a.shift()); },
      (a) => { for (let i = again(); i > 0; i--) mix(a.push(one())); },
      (a) => { for (let i = again(); i > 0; i--) mix(a.unshift(one())); },
      (a) => { for (let i = again(); i > 0; i--) { a.unshift(one()); if (i & 1) see(a.pop()); } },
      (a) => { for (let i = again(); i > 0; i--) { a.unshift(one()); a.push(one()); if (i % 3 === 0) see(a.shift()); } },
      (a) => { mix(a.unshift(...items())); },
      (a) => { whole(a.splice(place(a), rnd(5), ...items())); },
      (a) => { for (let i = again(); i > 0; i--) whole(a.splice(rnd(4), 1)); },
      (a) => { for (let i = again(); i > 0; i--) a.splice(rnd(4), 0, one()); },
      (a) => { whole(a.splice(0, rnd(a.length + 1))); },
      (a) => { whole(a.splice(rnd(3), rnd(a.length + 1) >> 1, ...items())); },
      (a) => { for (let i = again(); i > 0; i--) see(a.pop()); },
      (a) => { a.length = rnd(a.length + 1); },
      (a) => { a.length += rnd(4); },
      (a) => { if (a.length) delete a[place(a) % a.length]; },
      (a) => { a[a.length + rnd(3)] = one(); },
      (a) => { if (a.length) a[place(a) % a.length] = one(); },
      // (V8 does not write a single element back, as the spec does: that shows when it is read-only)
      (a) => { if (a.length > 1) a.sort(order); },
      (a) => { a.reverse(); },
      (a) => { let i = 0; for (const v of a) { see(v); if (i++ === 3) see(a.shift()); if (i > 20) break; } },
      (a) => { let i = 0; a.forEach((v) => { if (++i < 9) { see(v); if (i === 2) a.shift(); if (i === 4) a.unshift(one()); } }); },
      (a) => { let i = 0; mix(a.map((v) => { if (i++ === 5) a.splice(0, 70); return v; }).length); },
      (a, k) => { for (let i = rnd(6); i > 0; i--) { const r = iterators[k].next(); if (r.done) { iterators[k] = a[Symbol.iterator](); mix(5); } else see(r.value); } },
      (a) => { mix(a.indexOf(a[a.length >> 1])); mix(a.includes(undefined) ? 1 : 0); },
      (a) => { whole(a.concat(all[0]).slice(-20)); },
      (a, k) => { all[k] = rnd(2) ? a.slice(rnd(9)) : [...a]; },
      (a) => { garbage(rnd(300)); },
    ];
    // Steps after which an Array has some way that its elements cannot move: it is another one then.
    const rare = [
      (a) => { Object.freeze(a); },
      (a) => { Object.seal(a); },
      (a) => { Object.preventExtensions(a); },
      (a) => { if (a.length) Object.defineProperty(a, place(a) % a.length, { get() { return NOT_THERE; }, configurable: rnd(2) === 0 }); },
      (a) => { if (a.length) Object.defineProperty(a, place(a) % a.length, { value: one(), writable: false }); },
      (a) => { Object.defineProperty(a, 'length', { writable: false }); },
      (a) => { a[a.length + 100000] = one(); a.length = 40; },
      (a) => { Object.setPrototypeOf(a, class extends Array {}.prototype); },
    ];
    const attempt = (f, a, k) => { try { f(a, k); } catch (e) { text(e.name); } };
    const own = PROTO && rnd(3) === 0;
    if (own) Object.setPrototypeOf(all[0], { __proto__: Array.prototype, 2: 'from the prototype', 70: 'too' });
    const global = PROTO && rnd(6) === 0;
    if (global) Array.prototype[rnd(5)] = 'everywhere';
    for (let s = 12 + rnd(20); s > 0; s--) {
      const k = rnd(2);
      attempt(steps[rnd(steps.length)], all[k], k);
      if (all[k].length > 2 * LONG + 3000) all[k] = fresh();
      mix(all[k].length);
      see(all[k][0]); see(all[k][all[k].length - 1]); see(all[k][all[k].length >> 1]);
      if (rnd(25) === 0) {
        attempt(rare[rnd(rare.length)], all[k], k);
        for (let i = 3; i > 0; i--) attempt(steps[rnd(20)], all[k], k);
        whole(all[k]);
        all[k] = fresh();
        iterators[k] = all[k][Symbol.iterator]();
      }
    }
    all.forEach(whole);
    if (global) for (let i = 0; i < 5; i++) delete Array.prototype[i];
    return h >>> 0;
  }
  for (let s = FROM; s < TO; s++) print(s + ' ' + program(s));
}

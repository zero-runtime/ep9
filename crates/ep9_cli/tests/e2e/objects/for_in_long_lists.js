// stress-every: 18
// for-in over long lists of keys on a prototype chain: each key once, at its first place, and a key that
// is not enumerable hides those behind it. Lists that are long enough are looked up in hash sets.
const order = new Proxy({}, {
  ownKeys: () => ['b', '1', 'a', '0'],
  getOwnPropertyDescriptor: (t, k) => ({ value: k, enumerable: k !== '1', configurable: true }),
});
// Long lists, twice on the chain, some of the keys not enumerable (so long that hash sets are faster).
{
  const own = {}, up = Object.create({ last: 1, k7: 1, 9: 1 });
  for (let i = 0; i < 480; i++) { up['k' + i] = 1; own['k' + i * 2] = 1; if (i < 30) { up[i] = 1; own[i * 3] = 1; } }
  Object.defineProperty(own, 'k5', { value: 1, enumerable: false });
  Object.defineProperty(up, 'k11', { enumerable: false });
  const r = []; for (const k in Object.setPrototypeOf(own, up)) r.push(k);
  print(r.length, new Set(r).size, r.includes('k5'), r.includes('k11'), r.includes('last'), r.slice(0, 5).join(), r.slice(-5).join());
  const up2 = [], own2 = []; for (let i = 0; i < 1600; i++) { up2[i] = 1; own2[i * 2] = 1; }
  const q = []; for (const k in Object.setPrototypeOf(own2, up2)) q.push(k);
  print(q.length, new Set(q).size, q.slice(-3).join());
  // the keys of a proxy after them: '1' and '0' are seen, 'a' and 'b' are new
  Object.setPrototypeOf(Object.getPrototypeOf(up), order);
  const p = []; for (const k in own) p.push(k);
  print(p.length, new Set(p).size, p.slice(-4).join());
}
// A chain of many short lists: each key is listed one time, at its first place.
{
  let o = { k0: 1, 0: 1 };
  for (let i = 1; i < 40; i++) { o = Object.create(o); for (let j = 0; j < 100; j++) o['k' + (i * 50 + j)] = 1; o[i % 30] = 1; }
  const r = []; for (const k in o) r.push(k);
  print(r.length, new Set(r).size, r.slice(0, 4).join(), r.slice(-4).join());
}

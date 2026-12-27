// Random calls on Headers against a model of undici's steps in plain JS: each list length around the
// sizes that Rust has a form for (8 items of a chunk, 32 pairs of a sort, 256 items of a key search).
let seed = 7;
const rnd = (n) => (seed = (seed * 48271) % 2147483647) % n;
const NAMES = ['a', 'b', 'Accept', 'content-type', 'Content-Length', 'set-cookie', 'Set-Cookie', 'cookie', 'X-Id', 'x-id', 'X-' + 'n'.repeat(62), 'X-' + 'n'.repeat(63), 'zz', 'ETag', '__proto__', 'constructor', '0', '1'];
const VALUES = ['', '1', ' v ', 'text/html', '\u00e9', 'x'.repeat(40), '\t', 'a, b'];
const trim = (v) => v.replace(/^[\t\r\n ]+|[\t\r\n ]+$/g, '');
const cmp = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const join = (n, vs) => vs.join(n === 'cookie' ? '; ' : ', ');
const model = {
  append: (m, n, v) => { m.push([n.toLowerCase(), trim(v)]); },
  set(m, n, v) { n = n.toLowerCase(); const i = m.findIndex((p) => p[0] === n); if (i < 0) m.push([n, trim(v)]); else { m[i][1] = trim(v); for (let j = m.length - 1; j > i; j--) if (m[j][0] === n) m.splice(j, 1); } },
  delete(m, n) { n = n.toLowerCase(); for (let j = m.length - 1; j >= 0; j--) if (m[j][0] === n) m.splice(j, 1); },
  get(m, n) { n = n.toLowerCase(); const vs = m.filter((p) => p[0] === n).map((p) => p[1]); return vs.length ? join(n, vs) : null; },
  all(m) {
    const out = [];
    for (const n of [...new Set(m.map((p) => p[0]))].sort(cmp)) {
      const vs = m.filter((p) => p[0] === n).map((p) => p[1]);
      if (n === 'set-cookie') for (const v of vs) out.push([n, v]); else out.push([n, join(n, vs)]);
    }
    return out;
  },
  // `new Headers(headers)`: with an empty value one pair for each name, its value trimmed again.
  copy(m) {
    if (!m.some((p) => p[1] === '')) return m.map((p) => [...p]);
    const out = [];
    for (const [n, v] of m) { if (n === 'set-cookie') { out.push([n, v]); continue; } if (!out.some((p) => p[0] === n)) out.push([n, trim(model.get(m, n))]); }
    return out;
  },
};
const show = (v) => JSON.stringify(v);
let calls = 0;
function same(h, m, what) {
  const got = show([...h]), want = show(model.all(m));
  if (got !== want) throw new Error(`${what}: ${got.slice(0, 300)} and not ${want.slice(0, 300)}`);
  for (const n of [NAMES[rnd(NAMES.length)], 'N' + rnd(400), 'none']) {
    if (h.get(n) !== model.get(m, n) || h.has(n) !== (model.get(m, n) !== null)) throw new Error(`${what}: get ${n}`);
  }
  if (show(h.getSetCookie()) !== show(m.filter((p) => p[0] === 'set-cookie').map((p) => p[1]))) throw new Error(`${what}: getSetCookie`);
}
for (const size of SIZES) {
  let h = new Headers(), m = [];
  for (let i = 0; i < size; i++) { const n = rnd(3) ? 'N' + rnd(size) : NAMES[rnd(NAMES.length)], v = VALUES[rnd(VALUES.length)]; h.append(n, v); model.append(m, n, v); }
  same(h, m, `append ${size}`);
  const others = [];
  for (let k = 0; k < ROUNDS; k++) {
    calls++;
    const n = rnd(3) ? 'n' + rnd(size + 1) : NAMES[rnd(NAMES.length)], v = VALUES[rnd(VALUES.length)];
    switch (rnd(9)) {
      case 0: case 1: h.append(n, v); model.append(m, n, v); break;
      case 2: case 3: h.set(n, v); model.set(m, n, v); break;
      case 4: h.delete(n); model.delete(m, n); break;
      case 5: { const c = new Headers(h); others.push([h, m.map((p) => [...p])]); m = model.copy(m); h = c; break; }
      case 6: { const r = new Response(null, { headers: h }); others.push([h, m.map((p) => [...p])]); m = model.copy(m); h = rnd(2) ? r.headers : r.clone().headers; break; }
      case 7: { const c = new Headers([...h]); m = model.all(m).map(([a, b]) => [a, trim(b)]); h = c; break; }
      case 8: { const q = new Request('http://a/', { headers: h }); others.push([h, m.map((p) => [...p])]); m = model.copy(m); h = new Request(q).headers; break; }
    }
    same(h, m, `size ${size}, call ${k}`);
  }
  // No change of a copy reached another one.
  for (const [o, p] of others) same(o, p, `size ${size}, a kept one`);
}
print('calls', calls);

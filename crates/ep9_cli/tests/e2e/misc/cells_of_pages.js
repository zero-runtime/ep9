// stress-every: 101
// Texts, arrays and buffers of 2 to 40 KB: each one gets memory that held another one before, and every byte
// must come from the program: a sum over a part of it, and a second run that must give the same.
const bytes = [2040, 8160, 9000, 40032];
const old = [];
let turn = 0;
const text = (s) => {
  let h = s.length;
  for (let i = 0; i < s.length; i += i < 20 || i > s.length - 20 ? 1 : 251) h = (h * 31 + s.charCodeAt(i)) | 0;
  return h;
};
const list = (a) => {
  let h = a.length, holes = 0;
  for (let i = 0; i < a.length; i += i < 12 || i > a.length - 12 ? 1 : 97) {
    if (!(i in a)) holes++;
    h = (h * 31 + (typeof a[i] === 'number' ? Math.round(a[i] * 4) : typeof a[i] === 'string' ? a[i].length : 7)) | 0;
  }
  return h + (holes ? '/' + holes : '');
};
const unit = 'abcdefghijklmnopqrstuvwxyz0123456789';
const make = {
  repeat: (n) => text(unit.repeat(n / 36)),
  // The first part moves the long one by 1 to 70 bytes.
  concat: (n) => { const s = unit.repeat(n / 36); let h = 0; for (const k of [1, 8, 17, 31, 32, 70]) h ^= text('x'.repeat(k) + s); return h; },
  wide: (n) => { const s = 'é€'.repeat(n / 4); return text(s + '!') ^ text('€' + s) ^ text(s.slice(3)); },
  slice: (n) => { const s = unit.repeat(n / 18); return text(s.slice(5, 5 + n) + '.'); },
  join: (n) => text(Array.from({ length: n / 8 }, (_, i) => i % 1000).join(',')),
  json: (n) => { const a = Array.from({ length: n / 8 }, (_, i) => i % 1000); const s = JSON.stringify(a); return text(s) + ' ' + list(JSON.parse(s)); },
  ints: (n) => { const a = Array.from({ length: n / 8 }, (_, i) => i); return [a.slice(1), a.concat([1, 2], a), [...a, 5], a.toReversed()].map(list).join(); },
  doubles: (n) => { const a = Array.from({ length: n / 8 }, (_, i) => i + 0.5); return [a.slice(1), a.concat([1.25], a), a.map((x) => x / 2), [...a]].map(list).join(); },
  mixed: (n) => { const a = Array.from({ length: n / 8 }, (_, i) => (i % 3 ? unit : 0.5)); return [a.slice(2), a.concat(a), [1].concat(a)].map(list).join(); },
  holes: (n) => { const a = [1, 2, 3]; a[n / 8 | 0] = 4; const b = a.slice(); const c = [0.5]; c.length = n >> 3; c.push(1.5); return [a, b, c, c.concat(a)].map(list).join(); },
  push: (n) => { const a = [], b = [0.5]; for (let i = 0; i < n / 8; i++) { a.push(i); b.push(i / 4); } a.push(...b); return list(a) + ',' + list(b); },
  splice: (n) => { const a = Array.from({ length: n / 8 }, (_, i) => i); const b = a.splice(3, a.length - 6); a.unshift(...b); return list(a) + ',' + list(b); },
  buffer: (n) => { const u = new Uint8Array(n), zero = u.join('') === '0'.repeat(n); u.fill(0xAB); const v = new Float64Array(n >> 3), too = v.join('') === '0'.repeat(n >> 3); v.fill(-1.5); return [zero, too, list(u.slice(n >> 1)), new Uint8Array(new ArrayBuffer(n)).join('') === '0'.repeat(n)].join(); },
};
for (const name in make) {
  const out = [];
  for (const n of bytes) {
    const first = make[name](n);
    // Some garbage of the same sizes with other bytes, and some cells that stay for a while.
    for (let i = 0; i < 2; i++) old[turn++ % 7] = [new Uint8Array(n).fill(0xEE), 'z'.repeat(n), new Array(n >> 3).fill(-7)];
    out.push(first + (make[name](n) === first ? '' : ' NOT THE SAME'));
  }
  print(name, out.join(' '));
}
print(old.every(([u, s, a]) => u.join('') === '238'.repeat(u.length) && s === 'z'.repeat(s.length) && a.join('') === '-7'.repeat(a.length)));

// StringDecoder: random bytes in random chunks for each encoding, with `end` in the middle, as one number for each encoding; and
// what the 3 getters give at each step. The generator likes the bytes that start, continue and break characters.
// stress-every: 397
'use strict';
const { StringDecoder } = require('string_decoder');
let seed = 20261227;
const rnd = (n) => { seed = (Math.imul(seed, 1103515245) + 12345) >>> 0; return (seed >>> 8) % n; };
const kinds = [() => 0x41 + rnd(26), () => 0x80 + rnd(64), () => 0xc0 + rnd(32), () => 0xe0 + rnd(16), () => 0xf0 + rnd(16), () => 0xd8 + rnd(8), () => rnd(256)];
const texts = ['\u00e9', '\u20ac', '\u{1f600}', 'abc', '\ud83d', '\ufffd'];
const mix = (h, s) => { for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619); return Math.imul(h ^ s.length, 16777619) >>> 0; };
for (const enc of ['utf8', 'utf16le', 'base64', 'base64url', 'latin1', 'ascii', 'hex']) {
  let h = 2166136261, count = 0, open = 0;
  for (let round = 0; round < 260; round++) {
    const d = new StringDecoder(enc);
    for (let part = 0; part < 6; part++) {
      let bytes = [];
      const n = rnd(4) === 0 ? 0 : rnd(7);
      while (bytes.length < n) { if (rnd(2)) bytes.push(kinds[rnd(kinds.length)]()); else bytes.push(...Buffer.from(texts[rnd(texts.length)], enc === 'utf16le' ? 'utf16le' : 'utf8')); }
      if (rnd(3) === 0) bytes = bytes.slice(0, n);
      if (rnd(90) === 0) bytes = Array.from({ length: 600 }, (_, i) => bytes[i % (bytes.length + 1)] ?? 0x80 + (i % 70));
      const chunk = rnd(5) === 0 ? new DataView(Uint8Array.from([0, ...bytes]).buffer, 1) : rnd(5) === 0 ? Uint8Array.from(bytes) : Buffer.from(bytes);
      const s = rnd(9) === 0 ? d.end(chunk) : d.write(chunk);
      h = mix(h, s); h = mix(h, `${d.lastNeed},${d.lastTotal}`); count++; if (d.lastNeed) { open++; h = mix(h, d.lastChar.toString('hex', 0, d.lastTotal - d.lastNeed)); }
    }
    h = mix(h, d.end()); h = mix(h, `${d.lastNeed},${d.lastTotal}`);
  }
  console.log(enc, count, open, h);
}

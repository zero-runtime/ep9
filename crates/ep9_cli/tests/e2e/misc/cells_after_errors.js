// stress-every: 211
// Freed cells of 2 to 16 KB hold a pattern. Then steps that make such cells stop in the middle with an error,
// and the next cells must show nothing of the pattern, of the stopped step or of any older cell.
const PATTERN = 0xEE, NUMBER = -7.25, UNIT = '\xE9', TOO_LONG = 2 ** 30;
const stop = () => { throw new Error('stop'); };
const ints = [255, 1125, 2100].map((k) => Array.from({ length: k }, (_, i) => i));
const at = (a, get) => Object.defineProperty(a.slice(), a.length >> 1, { get, configurable: true, enumerable: true });
const steps = {
  from: (a, k) => Array.from({ length: k, get 200() { return stop(); } }),
  spread: (a, k) => [...at(a, stop)],
  concat: (a, k) => a.concat(at(a, stop)),
  slice: (a, k) => at(a, stop).slice(1),
  splice: (a, k) => Array.prototype.splice.call({ get length() { return stop(); } }, 0, k),
  map: (a, k) => a.map((x) => (x === 200 ? stop() : x / 2)),
  join: (a, k) => a.concat({ toString: stop }).join('-'),
  replace: (a, k) => 'ab'.repeat(k).replace(/b/g, (_, i) => (i > 400 ? stop() : 'cd')),
  stringify: (a, k) => JSON.stringify([a, { toJSON: stop }]),
  parse: (a, k) => JSON.parse(JSON.stringify(a) + '!'),
  'repeat, too long': (a, k) => 'x'.repeat(8 * k).repeat(TOO_LONG / k),
  'pad, too long': (a, k) => 'x'.repeat(8 * k).padEnd(TOO_LONG, 'yz'),
  'bytes of a getter': (a, k) => new Uint8Array({ length: 8 * k, get 200() { return stop(); } }),
  'bytes, too many': (a, k) => new Uint8Array(8 * k + 2 ** 53),
  'set of a valueOf': (a, k) => new Float64Array(k + 1).set(a.concat({ valueOf: stop })),
};
// The least and the greatest element are 0.
const zeros = (a, n) => a.length === n && a.sort()[0] === 0 && a[n - 1] === 0;
const holes = (a) => Object.keys(a).length === 0 && !a.includes(NUMBER) && !a.includes(UNIT);
const clean = (a, k) => {
  const n = 8 * k, text = 'q'.repeat(n), bad = [];
  if (!zeros(new Uint8Array(n), n)) bad.push('bytes');
  if (!zeros(new Float64Array(k), k)) bad.push('doubles');
  if (!zeros(new Uint8Array(new ArrayBuffer(n).slice(8)), n - 8)) bad.push('buffer');
  if (/[^q]/.test(text) || ('q' + text.slice(1)) !== text || new Array(8).fill('q'.repeat(k)).join('') !== text) bad.push('text');
  const some = [1.5]; some[k - 1] = 2.5;
  if (!holes(new Array(k).slice()) || !holes(some.slice(1, k - 1)) || !holes(some.concat(new Array(k)).slice(k))) bad.push('holes');
  if (!a.slice(1).concat(0).every((x, i) => x === (i + 1) % k)) bad.push('elements');
  return bad.join(' ') || 'clean';
};
for (const name in steps) {
  const out = [];
  for (const a of ints) {
    const k = a.length;
    for (let i = 0; i < 3; i++) [new Uint8Array(8 * k).fill(PATTERN), UNIT.repeat(8 * k), new Array(k).fill(NUMBER), new Array(k).fill(UNIT)];
    let error = 'no error';
    try { steps[name](a, k); } catch (e) { error = e.name + (e.message === 'stop' ? ' stop' : ''); }
    out.push(error + ', ' + clean(a, k));
  }
  print(name + ':', out.join('; '));
}

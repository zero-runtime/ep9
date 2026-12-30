// stress-every: 85
// Array literals with values, holes and spreads (empty ones and full ones) in every order, up to 4
// places, and patterns that read them. A hole after a spread counts for the length, also if nothing
// but empty spreads comes after it.
const PLACES = ['1', '', '...[]', '...[2, 3]', '...[, 4]'];
const run = globalThis.eval;
function show(a) {
  let s = a.length + ':';
  for (let i = 0; i < a.length; i++) s += (i in a ? String(a[i]) : '_') + ' ';
  return s.trimEnd() + (Object.keys(a).some((k) => k >= a.length) ? ' KEYS' : '');
}
let hash = 0, count = 0, fours = 0;
function add(s) {
  for (let i = 0; i < s.length; i++) hash = (Math.imul(hash, 31) + s.charCodeAt(i)) | 0;
  count++;
}
// Of the lists with 4 places every fourth one: any 3 of the 4 places still take every value.
const wanted = (n) => n > 0 && (n < 4 || fours++ % 4 === 0);
function all(places) {
  if (wanted(places.length)) {
    const text = '[' + places.map((p) => p + ',').join('') + ']';
    const a = run('() => ' + text);
    const r = [show(a()), show(a())];
    r.push(run(`(() => { const [p = 'd', q, r = 'e', ...s] = ${text}; return [p, q, r, s.length, s].join('|'); })()`));
    r.push(run(`(() => { let p, q, s; [, p, ...[q = 'f', ...s]] = ${text}; return [p, q, show2(s)].join('|'); })()`));
    r.push(run(`((...a) => a.length + ':' + a.join('|'))(...${text}, 5)`));
    r.push(show(run(`[0, ...${text}, , ...${text}]`)));
    const line = text + ' ' + r.join(' ; ');
    add(line);
    if (places.length < 3 || (places.length === 3 && places[1] === '' && places[0] !== '1')) print(line);
  }
  if (places.length < 4) for (const p of PLACES) all([...places, p]);
}
globalThis.show2 = show;
all([]);
print(count, hash);
// The length is written when the spreads after the hole gave nothing, and it stays when they did.
const e = [], f = [7], g = function* () { yield* e; };
print(show([...f, , ...e]), show([...f, , ...e, ...g()]), show([...e, , ...e, , ...e]), show([...f, , ...f]), show([...e, , ...'', ...new Set(e)]));
// A nested literal, and one that the front end keeps as constants.
print(show([[...f, , ...e].length, [1, , ].length, [, , ].length]), JSON.stringify([[1, , 2, , ], [...f, , ]]));

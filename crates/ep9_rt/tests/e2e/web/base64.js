// atob and btoa (R40 W2-2): the 2 globals, node's forgiving-base64 rules, its 2 DOMException
// texts (InvalidCharacterError, code 5) and the TypeError of a call with no argument.
const show = (v) => JSON.stringify(v);
const err = (e) => [e.name, e.code, e instanceof DOMException, show(e.message)].join(' ');
for (const n of ['atob', 'btoa']) {
  const v = globalThis[n];
  const d = Object.getOwnPropertyDescriptor(globalThis, n);
  print(n, typeof v, v.name, v.length, d.writable, d.enumerable, d.configurable, d.value === v, Object.keys(globalThis).includes(n));
}
const atobCases = [
  '', ' ', 'Y', 'YQ', 'YQ=', 'YQ==', 'YQ===', 'YQ==a', 'YQ=a', 'Yé', 'YWJj', ' YW Jj ',
  '\tYW\nJj\f\r', 'YWJ', 'YWJ=', 'YW=j', 'Y===', '=', '==', '====', 'YQ==YQ==', 'YR==', 'YR',
  'abcde', 'abcdef', 'ab cd e', 'a\u00a0b', 'YQ\u0000', 'Y-_Q', 'Y+/Q', 'YĀQ', 'YQ= =',
  'YQ= ', 'Y Q = =', 'Y\u000bQ', 'A=', 'A==', 'AA=', 'AAA=', 'AAA==', 'AAAA=', 'AAAAA=',
  'AAAAA==', 'AAAAA===', 'AAAAAA==', 'AAAAAAA=', 'abcd!', 'abcde=', 'AAAAAĀ', 'ÿ',
];
for (const c of atobCases) {
  try {
    print('atob', show(c), show(atob(c)));
  } catch (e) {
    print('atob', show(c), err(e));
  }
}
for (const v of [undefined, null, 12, true, { toString() { return 'YQ'; } }]) {
  try {
    print('atob of', String(v), show(atob(v)));
  } catch (e) {
    print('atob of', String(v), err(e));
  }
}
// A two-byte string whose units are all Latin-1 (a slice of a string with U+0100).
print('atob two-byte', show(atob(('Ā' + 'YWJj').slice(1))));
const btoaCases = ['\xff', '', 'a', 'ab', 'abc', 'abcd', '\u0000ÿ', 'é', 'Ā', 'a€b', '\ud800'];
for (const c of btoaCases) {
  try {
    print('btoa', show(c), show(btoa(c)));
  } catch (e) {
    print('btoa', show(c), err(e));
  }
}
for (const v of [undefined, null, 12, { toString() { return 'x'; } }]) {
  print('btoa of', String(v), show(btoa(v)));
}
print('btoa two-byte', show(btoa(('Ā' + 'abc').slice(1))));
for (const f of [atob, btoa]) {
  try {
    f();
  } catch (e) {
    print(f.name + '()', e.name, e.code, show(e.message));
  }
}
let all = '';
for (let i = 0; i < 256; i++) all += String.fromCharCode(i);
const b = btoa(all);
print('round trip', atob(b) === all, b.length, b.slice(0, 12), b.slice(-12));
for (let n = 0; n <= 16; n++) {
  const s = 'A'.repeat(n);
  try {
    print('A x', n, atob(s).length);
  } catch (e) {
    print('A x', n, e.name, show(e.message));
  }
}

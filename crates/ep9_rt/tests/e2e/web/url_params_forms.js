// The parser of URLSearchParams in one host call (web/url_params.rs) next to its JS steps, and the
// getters of URL: node's results for escapes, bad escapes and text that is not ASCII.
const show = (v) => JSON.stringify(v);
const texts = [
  '', '?', '??a', '&', '&&a&&', '=', '==', 'a', 'a=', '=a', 'a=b=c', 'a&b=1&c', '?a=1', 'a=?1',
  'a+b=c+d', '+', '%', '%4', '%41', '%4z=%zz', '%%41', '%4%41', '%+1', '%2B%26%3D=%25', 'a%00b=%0A',
  '%E2%82%AC=%C3%A9', '%E2%82=1', '%ff%fe', '%F0%9F%98%80', '%ED%A0%80', '%C0%80', '%EF%BB%BFa', '\ufeffa=1',
  '\u00e9=1', '\u00e9+a=1', '\u00e9%41=1', '\u20ac=\ud83d\ude00', '\u20ac+%41', '\u20ac%ff', '\ud800=1', '\ud800+%41=\udc00',
  `${'k=v&'.repeat(70)}last`,
];
for (const s of texts) {
  const p = new URLSearchParams(s);
  print(show(s.slice(0, 30)), p.size, show([...p].slice(0, 5)), show(p.toString().slice(0, 60)));
}
for (const v of [undefined, null, 1, true, { toString() { return 'a=1'; } }]) print(String(v), new URLSearchParams(v).toString());

// An index setter of Array.prototype sees the writes of push.
const calls = { __proto__: null, n: 0 };
let row;
Object.defineProperty(Array.prototype, 1, { get() { return 'G'; }, set(v) { calls[calls.n++] = v; }, configurable: true });
try {
  const p = new URLSearchParams('a=%41&c=d');
  row = `${p.size} ${p.get('a')} ${p.get('c')} ${p}`;
} finally {
  delete Array.prototype[1];
}
print('setter', calls.n, calls[0], row);

const urls = [
  'http://h', 'https://u:p@h.example:81/a/b?x=1#frag', 'http://u@h/', 'http://:p@h/', 'file:///a/b', 'x:/y?#', 'x://h', 'web+demo:/.//not-a-host/',
  'mailto:a@b', 'blob:https://h:1/q', 'http://h/?', 'http://h/#', 'http://h/?#', 'http://[::1]:8080/p', 'http://\u00e9.example/\u20ac?\u00e9#\u00e9',
];
const keys = ['origin', 'protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash'];
for (const s of urls) {
  const u = new URL(s);
  print(s, show(keys.map((k) => u[k])), show([...u.searchParams]));
}
const u = new URL('http://h/p?a=1#x');
u.hash = '';
u.port = '99';
u.search = '?b=2+3';
u.pathname = '/q r';
u.username = 'me';
print(u.href, show(keys.map((k) => u[k])), u.searchParams.get('b'));
u.searchParams.append('\ud800', '\u20ac');
print(u.href, u.searchParams.has('\ufffd'), u.searchParams.has('\ud800', '\u20ac'), u.searchParams.getAll('\udc00').length);

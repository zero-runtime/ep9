// stress-every: 37
// URLPattern: each member, subclasses, another new.target, the result objects, changed prototypes, copies.
'use strict';
const vm = require('node:vm');
const { inspect } = require('node:util');

const attempt = (what, f) => {
  try {
    const v = f();
    print(what, typeof v === 'string' ? JSON.stringify(v) : inspect(v, { depth: 4 }));
  } catch (e) {
    print(what, e.name, e.code, e.message);
  }
};
const parts = ['protocol', 'username', 'password', 'hostname', 'port', 'pathname', 'search', 'hash', 'hasRegExpGroups'];
const all = (p) => parts.map((k) => String(p[k])).join(' ');

const inits = [
  [],
  [{ pathname: '/a/:b' }],
  ['http{s}?://:h.example:8080/x/(\\d+)?q=*#:f'],
  ['/r/:s', 'https://u:p@h/'],
  [{ pathname: '/A' }, { ignoreCase: true }],
  ['/A', 'http://h/', { ignoreCase: true }],
  [{ hostname: '(a|b)', baseURL: 'http://h/p' }],
];
const inputs = [[], [{}], ['http://a.example:8080/x/12?q=1#z'], ['/r/v', 'https://h/'], ['http://h/a'], [{ pathname: '/a/c' }], [{ hostname: 'a', pathname: '/p', protocol: 'http' }]];
for (const args of inits) {
  const p = new URLPattern(...args);
  print(all(p), inspect(p), JSON.stringify(p), Object.keys(p).length);
  for (const input of inputs) print(' ', p.test(...input), JSON.stringify(p.exec(...input)));
}

class Sub extends URLPattern {
  #n = 1;
  test(...args) { return `${this.#n++} ${super.test(...args)}`; }
  get hash() { return 'mine'; }
}
const sub = new Sub({ pathname: '/(\\d+)', hash: 'h' });
print(sub.test({ pathname: '/1', hash: 'h' }), sub.test({ pathname: '/x' }), sub.hash, sub instanceof URLPattern, inspect(sub), Object.prototype.toString.call(sub));
function F() {}
const made = Reflect.construct(URLPattern, [{ pathname: '/:a' }], F);
print(Object.getPrototypeOf(made) === F.prototype, URLPattern.prototype.test.call(made, { pathname: '/z' }), Reflect.ownKeys(made).length);
F.prototype = null;
print(Object.getPrototypeOf(Reflect.construct(URLPattern, [], F)) === Object.prototype);

// The result: a null prototype, the keys in order; a change of one result stays there.
const p = new URLPattern({ pathname: '/:a/(\\d+)?' });
for (let i = 0; i < 4; i++) {
  const r = p.exec({ pathname: `/v${i}/${i % 2 ? i : ''}` });
  print(r && [Object.getPrototypeOf(r), Object.keys(r).join(), Object.keys(r.pathname).join(), Object.getPrototypeOf(r.pathname) === Object.prototype, Object.getPrototypeOf(r.pathname.groups), r.pathname.input, r.pathname.groups.a, r.pathname.groups[0]].join());
  if (r) {
    r.more = 1;
    delete r.pathname.groups;
    r.hash = null;
  }
}
for (const key of ['groups', 'input', 'inputs', 'pathname', '0']) Object.defineProperty(Object.prototype, key, { configurable: true, get() { return undefined; }, set() { throw new Error('setter'); } });
const kept = JSON.stringify(new URLPattern('http://h/:x').exec('http://h/a'));
for (const key of ['groups', 'input', 'inputs', 'pathname', '0']) delete Object.prototype[key];
print(kept);

attempt('clone', () => structuredClone(p));
attempt('clone below', () => structuredClone([sub]));
attempt('frozen', () => all(Object.freeze(new URLPattern({ hash: 'x' }))));
attempt('order of reads', () => {
  const seen = [];
  new URLPattern(new Proxy({}, { get(t, k) { seen.push(String(k)); } }), new Proxy({}, { get(t, k) { seen.push(`options ${String(k)}`); } }));
  return seen.join();
});
attempt('new.target first', () => {
  const seen = [];
  try {
    Reflect.construct(URLPattern, [{ get protocol() { seen.push('protocol'); return 'http'; } }], new Proxy(class {}, { get(t, k) { seen.push(String(k)); return t[k]; } }));
  } catch (e) {
    seen.push(e.message);
  }
  return seen;
});
print(vm.runInNewContext('const p = new P({ pathname: "/:x" }); const r = p.exec({ pathname: "/1" }); [typeof URLPattern, p instanceof P, r.pathname.groups.x, r.inputs instanceof Array].join()', { P: URLPattern }));

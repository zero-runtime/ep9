// URLPattern (research 38 phase U6c): the global and the class shape of node v24.22.1 (its
// src/node_url_pattern.cc: a FunctionTemplate with accessors and 2 methods), node's 4 error
// codes, the argument forms of the constructor, exec and test, and the result objects. No input
// is in a K7 class (crates/ep9_url/PORT.md, "The K7 lines"). A groups object of 2 or more named
// groups is printed with its keys sorted: node's order comes from a C++ unordered_map (ep9 gives
// the order of the group names). Not here (ep9 differs by design or by engine): getters and the
// constructor have no own 'arguments' and 'caller' (a V8 API quirk); a getter called with new
// throws; a patch of RegExp.prototype.exec takes no part (research 38 section 7, decision 3:
// node's RegExp objects read it); the engine error of K7 #1309.
'use strict';
const d = (o, k) => {
  const x = Object.getOwnPropertyDescriptor(o, k);
  return x ? [typeof x.value, typeof x.get, typeof x.set, x.writable, x.enumerable, x.configurable].join('/') : 'none';
};
const sorted = (o) => JSON.stringify(Object.fromEntries(Object.entries(o).sort(([a], [b]) => (a < b ? -1 : 1))));
const e = (f) => {
  try {
    const v = f();
    return `ok ${v === null ? 'null' : typeof v}`;
  } catch (err) {
    return `${err.name}|${err.code}|${err.message}|${Object.keys(err).join()}|${err instanceof TypeError}`;
  }
};

print('global', d(globalThis, 'URLPattern'), Object.keys(globalThis).includes('URLPattern'));
print('class', URLPattern.name, URLPattern.length, d(URLPattern, 'prototype'));
print('proto keys', Reflect.ownKeys(URLPattern.prototype).map(String).join());
for (const k of ['protocol', 'username', 'password', 'hostname', 'port', 'pathname', 'search', 'hash', 'hasRegExpGroups']) {
  const g = Object.getOwnPropertyDescriptor(URLPattern.prototype, k).get;
  print(k, d(URLPattern.prototype, k), JSON.stringify(g.name), g.length);
}
for (const k of ['exec', 'test']) {
  const f = URLPattern.prototype[k];
  print(k, d(URLPattern.prototype, k), f.name, f.length, Object.hasOwn(f, 'prototype'), e(() => new f()).split('|')[0]);
}
print('constructor', d(URLPattern.prototype, 'constructor'), URLPattern.prototype.constructor === URLPattern);
print('tag', d(URLPattern.prototype, Symbol.toStringTag), URLPattern.prototype[Symbol.toStringTag]);

// An instance: no own keys; the getters give the component pattern strings.
const p = new URLPattern({ pathname: '/:a/:b', hostname: '{*.}?example.com' });
print('instance', String(p), Reflect.ownKeys(p).length, Object.getPrototypeOf(p) === URLPattern.prototype);
print('getters', p.protocol, p.username, p.password, p.hostname, p.port, p.pathname, p.search, p.hash, p.hasRegExpGroups);
print('regexp groups', new URLPattern({ pathname: '/(\\d+)' }).hasRegExpGroups, new URLPattern('https://*.example.com/:id').hasRegExpGroups);
const empty = new URLPattern();
print('empty', empty.protocol, empty.hostname, empty.pathname, empty.test(), empty.test({}), empty.test('https://a.example/x?y#z'));

// The result: a null prototype, node's key order; each component { groups, input } with an
// ordinary prototype; groups has a new {} as its prototype; the inputs as given.
const r = p.exec('https://a.example.com/x/y');
print('result', Object.getPrototypeOf(r), Object.keys(r).join());
print('component', Object.keys(r.pathname).join(), Object.getPrototypeOf(r.pathname) === Object.prototype);
const gp = Object.getPrototypeOf(r.pathname.groups);
print('groups proto', gp !== Object.prototype, Object.getPrototypeOf(gp) === Object.prototype, Reflect.ownKeys(gp).length,
  gp === Object.getPrototypeOf(r.hostname.groups));
print('pathname', r.pathname.input, sorted(r.pathname.groups));
for (const k of ['protocol', 'username', 'password', 'hostname', 'port', 'search', 'hash']) print(k, JSON.stringify(r[k]));
print('inputs', Array.isArray(r.inputs), JSON.stringify(r.inputs));
print('test', p.test('https://example.com/x/y'), p.test('https://example.com/x'), p.exec('https://b.invalid/x/y'));
const unmatched = new URLPattern({ search: '(a)?(b)' }).exec({ search: 'b' }).search.groups;
print('unmatched group', Object.keys(unmatched).join(), unmatched[0], '0' in unmatched, unmatched[1]);
print('with base', JSON.stringify(new URLPattern('/x', 'https://a.example').exec('/x', 'https://a.example').inputs));
const init = new URLPattern({ pathname: '/x' }).exec({ pathname: '/x', baseURL: 'https://a.example', hash: 5, search: '', username: undefined }).inputs[0];
print('init input', Object.getPrototypeOf(init) === Object.prototype, JSON.stringify(init));
print('wildcard', JSON.stringify(new URLPattern({ pathname: '/files/*' }).exec({ pathname: '/files/a/b.txt' }).pathname));
print('regexp', JSON.stringify(new URLPattern({ pathname: '/(\\d+)/:rest(.*)?' }).exec({ pathname: '/12/' }).pathname.groups['0']));
print('non-ASCII', new URLPattern({ pathname: '/\uD800' }).pathname, new URLPattern({ pathname: '/é' }).pathname,
  new URLPattern({ pathname: '/é/:x' }).exec({ pathname: '/é/€' }).pathname.groups.x);

// ignoreCase: ToBoolean of the option; the regexps of the pathname, search and hash.
print('ignoreCase', new URLPattern({ pathname: '/ab' }, { ignoreCase: 'yes' }).test({ pathname: '/AB' }),
  new URLPattern({ pathname: '/ab' }, { ignoreCase: 0 }).test({ pathname: '/AB' }),
  new URLPattern('https://a.example/AB', 'https://b.example', { ignoreCase: true }).test('https://a.example/ab'),
  new URLPattern({ search: 'q=:v' }, { ignoreCase: true }).exec({ search: 'Q=X' }).search.groups.v);

// node's errors: TypeErrors with an own enumerable code.
print('call', e(() => URLPattern()));
print('call this', e(() => URLPattern.call(Object.create(URLPattern.prototype))));
print('input', e(() => new URLPattern(1)), e(() => new URLPattern(Symbol('s'))), e(() => new URLPattern(true)));
print('2 args', e(() => new URLPattern('/x', 1)), e(() => new URLPattern({}, 1n)));
print('3 args', e(() => new URLPattern('/x', 1, {})), e(() => new URLPattern('https://a.example/x', 'https://a.example', 1)));
print('bad pattern', e(() => new URLPattern('(')), e(() => new URLPattern({ pathname: '/([z-a])' })),
  e(() => new URLPattern({ pathname: '/(\\p{Foo})' })), e(() => new URLPattern({ pathname: '/x' }, 'https://a.example')));
print('null base', e(() => new URLPattern('https://a.example/x', null, undefined)),
  e(() => new URLPattern('https://a.example/x', undefined, null)));
print('defaults', e(() => new URLPattern('https://a.example/x', null)), e(() => new URLPattern('https://a.example/x', undefined)),
  e(() => new URLPattern(null)), e(() => new URLPattern(undefined)), e(() => new URLPattern(() => {})));
print('exec input', e(() => p.exec(1)), e(() => p.test(false)));
print('exec base', e(() => p.exec('https://a.example/x/y', 1)), e(() => p.test('https://a.example/x/y', {})));
print('exec init and base', e(() => p.exec({}, 'https://a.example')), e(() => p.test({}, 'https://a.example')), e(() => p.exec({}, null)));
print('exec null base', e(() => p.test('/x/y', null)), e(() => p.test('https://example.com/x/y', undefined)));
print('receiver', e(() => URLPattern.prototype.exec.call({}, '')), e(() => URLPattern.prototype.test.call(1)),
  e(() => Object.getOwnPropertyDescriptor(URLPattern.prototype, 'pathname').get.call(null)), e(() => URLPattern.prototype.hasRegExpGroups));

// The reads of node's FromJsObject: Get of 9 keys in its order, then ignoreCase; a throw passes.
const order = [];
const spy = new Proxy({}, { get(t, k) { order.push(String(k)); return undefined; } });
new URLPattern(spy, spy);
print('reads', order.join());
print('getter throw', e(() => new URLPattern({ get pathname() { throw new RangeError('boom'); } })),
  e(() => p.test({ get hash() { throw new RangeError('boom2'); } })));
print('string object', new URLPattern(new String('/x')).pathname);

// A subclass and Reflect.construct, as node's FunctionTemplate.
class Sub extends URLPattern {
  constructor(...a) {
    super(...a);
    this.extra = 1;
  }
}
const s = new Sub({ pathname: '/s' });
print('subclass', s instanceof URLPattern, s instanceof Sub, s.pathname, s.test({ pathname: '/s' }), Object.keys(s).join());
const rc = Reflect.construct(URLPattern, [{ pathname: '/rc' }], Object);
print('construct', Object.getPrototypeOf(rc) === Object.prototype, URLPattern.prototype.test.call(rc, { pathname: '/rc' }));

// structuredClone refuses an instance, also inside another value (node: a BaseObject with no
// clone step).
for (const v of [new URLPattern({ pathname: '/c' }), { a: [new Sub()] }]) print('clone', e(() => structuredClone(v)));
print('clone plain', JSON.stringify(structuredClone({ p: Object.create(URLPattern.prototype) })));

// node:url exports the class of the global.
const url = require('url');
print('node:url', url.URLPattern === URLPattern, d(url, 'URLPattern'),
  Object.keys(url).filter((k) => ['URL', 'URLPattern', 'URLSearchParams'].includes(k)).join());

// Routes: most need no RegExp in ep9 (crates/ep9_url, pattern/steps.rs); the 4 before the last do.
const show = (r) => (r === null ? 'null' : [r.protocol, r.hostname, r.pathname, r.search]
  .map((c) => `${c.input} {${Object.keys(c.groups).sort().map((k) => `${k}: ${c.groups[k]}`).join()}}`).join(' '));
for (const [pattern, ...urls] of [
  [{ pathname: '/users/:id' }, '/users/1', '/users/', '/users', '/users/1/', '/users/a%2Fb', '/users/é€', '/USERS/1', '//users/1'],
  [{ pathname: '/a/:b/c/:d' }, '/a/1/c/2', '/a//c/2', '/a/1/c/', '/a/1/c/2?x#y'],
  [{ pathname: '/static/*' }, '/static/', '/static/a//b/', '/static', '/static/../static/x'],
  [{ pathname: '/users/:id?' }, '/users', '/users/', '/users/1', '/users/1/2'],
  [{ pathname: '/files/:path*' }, '/files', '/files/a/b', '/files/a//b', '/files/a/'],
  [{ pathname: '/files/:path+' }, '/files', '/files/a', '/files/a/b/c'],
  [{ pathname: '/:file.json' }, '/a.json', '/.json', '/a/b.json', '/a.json.json'],
  [{ pathname: '/a/*.css' }, '/a/.css', '/a/b/c.css', '/a/css'],
  [{ protocol: 'http{s}?', hostname: '*.example.com', pathname: '/{x/}?' }, '/', '/x/', '/x'],
  [{ hostname: ':sub.example.com', search: 'q=:q' }, '/?q=1&r=2', '/?q=', '/?q'],
  [{ pathname: '/:a-:b' }, '/1-2-3', '/1-'],
  [{ pathname: '/:name.:ext?' }, '/a.b', '/a.', '/a.b.c'],
  [{ pathname: '/*/:id' }, '/a/b/c', '//c', '/c'],
  [{ pathname: '/{:a/}?b' }, '/b', '/x/b'],
  [{ pathname: '/Items/:id', search: 'Q=*' }, '/iTEMS/Ab?q=1', '/items/?q='],
]) {
  const q = new URLPattern(pattern, { ignoreCase: 'search' in pattern });
  for (const url of urls) print('route', q.pathname, url, q.test(`https://a.example.com${url}`), show(q.exec(url, 'https://a.example.com')));
}

// Response (R40 W2-1): the constructor forms, the init (a dictionary or a Response: the HEAD
// form of hono), the defaults, the headers object, the default content types, Response.json,
// clone, and the errors of the init (undici's texts, node v24.22.1).
const show = (v) => JSON.stringify(v);
const err = (e) => [e.name, e.code, show(e.message)].join(' ');
function run(label, f) {
  try {
    print(label, 'gives', show(f()));
  } catch (e) {
    print(label, err(e));
  }
}
// For an error whose text is the engine's (V8's in node): its name only.
function runName(label, f) {
  try {
    print(label, 'gives', show(f()));
  } catch (e) {
    print(label, e.name);
  }
}
const info = (r) => [r.status, show(r.statusText), r.ok, r.type, show(r.url), r.redirected, r.body === null, r.bodyUsed, show([...r.headers])].join(' ');
print('defaults', info(new Response()));
print('null', info(new Response(null)));
print('undefined', info(new Response(undefined)));
print('string', info(new Response('Hi')));
print('empty string', info(new Response('')));
print('status', info(new Response('x', { status: 201, statusText: 'Created' })));
print('headers record', info(new Response('x', { headers: { 'X-A': '1', 'Content-Type': 'text/html' } })));
print('headers pairs', info(new Response('x', { headers: [['set-cookie', 'a'], ['set-cookie', 'b']] })));
print('headers object', info(new Response(null, { headers: new Headers({ b: '2' }) })));
print('content-type kept', info(new Response('x', { headers: { 'content-type': 'a/b' } })));
print('bytes', info(new Response(new Uint8Array([104, 105]))));
print('array buffer', info(new Response(new ArrayBuffer(2))));
print('data view', info(new Response(new DataView(new ArrayBuffer(3)))));
print('search params', info(new Response(new URLSearchParams('a=1&b=2'))));
print('number', info(new Response(5)));
print('object', info(new Response({ toString() { return 'obj'; } })));
print('array', info(new Response([1, 2])));
print('shared buffer', info(new Response(new SharedArrayBuffer(2))));
// The headers object: one per response, made from the list.
const r = new Response('a', { headers: { a: '1' } });
const h = r.headers;
print('same headers', h === r.headers, Object.prototype.toString.call(h));
h.append('b', '2');
print('headers change', show([...r.headers]));
// The init read order: headers, status, statusText (sorted keys), each read once.
const reads = [];
const init = {};
for (const k of ['statusText', 'status', 'headers', 'other']) {
  Object.defineProperty(init, k, { get() { reads.push(k); return k === 'status' ? 202 : k === 'statusText' ? 'OK' : k === 'headers' ? { k: 'v' } : 1; } });
}
print('read order', info(new Response('x', init)), show(reads));
// A Response as the init (the HEAD form): status, statusText and headers come along.
const res404 = new Response('Not Found', { status: 404, statusText: 'Nope', headers: { 'X-Id': '7' } });
print('HEAD form', info(new Response(null, res404)));
print('copy form', info(new Response('other', res404)));
// Status conversions.
for (const s of ['201', 200.7, 299.999, 1000, 199, 600, -1, 65736, NaN, Infinity, null, true, '0x12c', 300]) {
  run(`status ${String(s)}`, () => new Response(null, { status: s }).status);
}
run('status 204 with a body', () => new Response('x', { status: 204 }));
run('status 204 with null', () => new Response(null, { status: 204 }).status);
for (const st of [101, 205, 304]) run(`status ${st} with a body`, () => new Response('', { status: st }));
run('status 103', () => new Response('x', { status: 103 }));
for (const t of ['ok', 'a\tb', 'é', '\x7f', 'a\nb', 'Ā', '\x00']) {
  run(`statusText ${show(t)}`, () => new Response(null, { statusText: t }).statusText);
}
run('statusText symbol', () => new Response(null, { statusText: Symbol('s') }));
run('statusText object', () => new Response(null, { statusText: { toString() { return 'Fine'; } } }).statusText);
// The init: not an object, null, a function.
for (const i of [5, 'x', true]) run(`init ${typeof i}`, () => new Response(null, i));
run('init null', () => new Response(null, null).status);
run('init function', () => { const f = () => {}; f.status = 203; return new Response(null, f).status; });
// The errors of the headers of the init (undici's prefix and argument names).
run('init headers bad name', () => new Response(null, { headers: { 'a b': '1' } }));
run('init headers bad pair', () => new Response(null, { headers: [['a']] }));
run('init headers not iterable', () => new Response(null, { headers: [5] }));
run('init headers symbol', () => new Response(null, { headers: { a: Symbol('s') } }));
run('init headers wide', () => new Response(null, { headers: { a: 'Ā' } }));
run('init headers number', () => new Response(null, { headers: 5 }));
run('body symbol', () => new Response(Symbol('b')));
// The order of the checks: status range, then statusText, then the headers, then the body.
run('status and statusText bad', () => new Response(null, { status: 99, statusText: '\n' }));
run('statusText and headers bad', () => new Response(null, { statusText: '\n', headers: { 'a b': '1' } }));
run('headers bad and 204 body', () => new Response('x', { status: 204, headers: { 'a b': '1' } }));
// Response.json.
const j = Response.json({ a: [1, 'é'] }, { status: 202, headers: { 'X-J': '1' } });
print('json', info(j));
print('json defaults', info(Response.json(null)));
print('json own type', info(Response.json(1, { headers: { 'Content-Type': 'text/x' } })));
run('json undefined', () => Response.json(undefined));
run('json no argument', () => Response.json());
run('json function', () => Response.json(() => 1));
runName('json bigint', () => Response.json(1n));
runName('json cycle', () => { const o = {}; o.o = o; return Response.json(o); });
runName('json init null', () => Response.json('x', null).status);
run('json status 204', () => Response.json('x', { status: 204 }));
run('json init number', () => Response.json('x', 5));
// clone: a new object with a copy of the headers.
const c1 = new Response('abc', { status: 203, statusText: 'S', headers: { a: '1' } });
const c2 = c1.clone();
print('clone', info(c2), c1.headers === c2.headers, c2 instanceof Response);
c2.headers.set('a', '2');
print('clone headers apart', c1.headers.get('a'), c2.headers.get('a'));
print('clone of null body', info(new Response(null, { status: 404 }).clone()));
// toString tags and constructors.
print(Object.prototype.toString.call(c1), c1.constructor === Response, Object.getPrototypeOf(c1) === Response.prototype);
class R2 extends Response {
  extra() { return this.status; }
}
print('subclass', new R2('x', { status: 299 }).extra(), new R2() instanceof Response);
try {
  Response();
} catch (e) {
  print('call', e.name);
}

// stress-every: 7
// The fetch classes of the main realm, called by code of a node:vm context: each function finds its own
// state, and gives objects of the main realm.
const vm = require('vm');
const p = new URLSearchParams({ a: 'b' });
const h = new Headers({ a: '1', c: '2' });
const box = { Q: Request, R: Response, H: Headers, p, h, q: new Request('http://a/', { method: 'POST', body: 'text' }), print, out: {} };
vm.createContext(box);
const run = (code) => vm.runInContext(code, box);
const t = (name, code) => {
  let r;
  try { r = run(code); } catch (e) { r = `${e.name}: ${e.message}, of main ${e instanceof Error}`; }
  print(name, String(r));
};
t('get', `h.get('a')`);
t('set', `h.set('d', '3'); h.append('d', '4'); h.has('d') + h.get('d')`);
t('iteration', `[...h].join(';')`);
t('forEach', `const seen = []; h.forEach((v, k) => seen.push(k, v)); seen.join()`);
t('new Headers of a record', `new H({ x: 'y' }).get('x')`);
t('new Headers of a list', `new H([['x', 'y'], ['x', 'z']]).get('x')`);
t('new Headers of a Map', `new H(new Map([['m', 'n']])).get('m')`);
t('new Headers of a Headers', `new H(h).get('c')`);
t('no Headers', `new H(5)`);
t('no name', `h.get('')`);
t('no receiver', `H.prototype.get.call({}, 'a')`);
t('a member of the main realm', `Object.getPrototypeOf(h.entries).constructor === Function`);
box.isMain = (o, c) => [o instanceof c, Object.getPrototypeOf(o) === c.prototype].join();
t('new Request', `isMain(out.q = new Q('http://a/', { body: p, method: 'POST' }), Q) + out.q.headers.get('content-type')`);
t('new Response', `isMain(out.r = new R(p, { status: 201, headers: { b: 'c' } }), R) + out.r.status + out.r.headers.get('b')`);
t('Response as the init', `new R(null, new R(null, { status: 202, statusText: 'S', headers: h })).statusText`);
t('Response.json', `isMain(out.j = R.json({ a: [1] }), R) + out.j.headers.get('content-type')`);
t('a subclass of the context', `class My extends R { get twice() { return this.status * 2; } } out.my = new My('m', { status: 203 }); isMain(out.my, R) + out.my.twice`);
t('clone', `isMain(out.c = q.clone(), Q) + out.c.method`);
t('a promise', `out.promise = out.r.text(); isMain(out.promise, Promise)`);
print('of the main realm', out0(box.out.promise));
function out0(v) { return v instanceof Promise; }
run(`(async () => {
  print('text', await out.promise, await out.q.text(), await out.c.text(), await out.my.text(), JSON.stringify(await out.j.json()));
  try { await out.r.text(); } catch (e) { print(e.name, e.message); }
})()`);

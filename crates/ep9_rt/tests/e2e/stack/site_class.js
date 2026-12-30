// node: 24.22.1
// stress-every: 20
// The class CallSite (V8 makes it), its receivers, and node's default Error.prepareStackTrace called by a program.
const own = (label, o) => {
  for (const k of Reflect.ownKeys(o)) {
    const d = Object.getOwnPropertyDescriptor(o, k);
    const what = typeof d.value === 'function' ? `${d.value.name}/${d.value.length}` : typeof d.value;
    print(label, k, what, d.writable, d.enumerable, d.configurable);
  }
};
const attempt = (label, f) => {
  try {
    print(label, String(f()));
  } catch (e) {
    print(label, `${e.name}: ${e.message}`);
  }
};
const defaultPrepare = Error.prepareStackTrace;
let sites;
Error.prepareStackTrace = (e, list) => { sites = list; };
function f() { return new Error('m'); }
void f().stack;
Error.prepareStackTrace = defaultPrepare;

const site = sites[0];
const proto = Object.getPrototypeOf(site);
const CallSite = proto.constructor;
own('prototype', proto);
own('class', CallSite);
print(Object.getPrototypeOf(proto) === Object.prototype, Reflect.ownKeys(site).length, Object.isExtensible(site), Object.isExtensible(proto));
print(Array.isArray(sites), Object.getPrototypeOf(sites) === Array.prototype, sites.every((s) => Object.getPrototypeOf(s) === proto));
print(Object.prototype.toString.call(site), JSON.stringify(site), String(CallSite));
attempt('a call', () => CallSite());
attempt('new', () => new CallSite());
attempt('new with arguments', () => new CallSite({}, 0));
attempt('Reflect.construct', () => Reflect.construct(Object, [], CallSite) instanceof CallSite);

for (const name of Reflect.ownKeys(proto).filter((k) => k !== 'constructor')) {
  for (const v of [undefined, null, 1, 'a', Symbol('q'), {}, [], new String('a'), proto, () => 0, 1n, Object.create(site), new Proxy(site, {}), Object.create(null)]) {
    attempt(name, () => proto[name].call(v));
  }
}
attempt('new of a method', () => new proto.getFileName());
attempt('a write', () => { 'use strict'; site.toString = 1; });
attempt('a delete', () => { 'use strict'; delete proto.toString; });
attempt('an own property', () => { site.x = 1; return site.getFunctionName() + site.x; });
attempt('a property of the prototype', () => { proto.extra = 5; return sites[1].extra; });
attempt('a frozen site', () => Object.freeze(sites[1]).getLineNumber() === sites[1].getLineNumber());

attempt('no sites', () => defaultPrepare(new Error('q'), []));
attempt('other values', () => defaultPrepare(new Error('q'), [1, 'b', null, undefined, { toString() { return 'c'; } }]));
attempt('no error', () => defaultPrepare({ name: 'N', message: 'M' }, []));
attempt('no name', () => defaultPrepare({}, []));
for (const v of [undefined, null, 1, 'a', Symbol('q')]) attempt('no object', () => defaultPrepare(v, []));
attempt('no list', () => defaultPrepare(new Error('q')));
attempt('null for a list', () => defaultPrepare(new Error('q'), null));
attempt('a list with a length', () => defaultPrepare(new Error('q'), { length: 2, 0: 'x' }));
attempt('a list with no length', () => defaultPrepare(new Error('q'), {}));
{
  const list = ['a'];
  list.push(list, 'b');
  attempt('a list in itself', () => defaultPrepare(new Error('q'), list));
}
{
  let coded;
  try {
    require('fs').readFileSync(5.5);
  } catch (e) {
    coded = e;
  }
  attempt('an error of node', () => defaultPrepare(coded, []));
  attempt('its heir', () => defaultPrepare(Object.create(coded), []));
  attempt('its proxy', () => defaultPrepare(new Proxy(coded, {}), []));
  const { join } = Array.prototype;
  Array.prototype.join = () => 'a method of the program';
  const text = defaultPrepare(new Error('q'), ['x', 'y']);
  Array.prototype.join = join;
  print('a replaced join', text);
}
{
  const log = [];
  const part = (name) => ({ toString() { log.push(name); return name; } });
  const error = new Proxy({ name: part('N'), message: part('M') }, {
    get(o, k) { log.push(`get ${String(k)}`); return o[k]; },
    has(o, k) { log.push(`has ${String(k)}`); return false; },
  });
  const list = new Proxy([1, 2], { get(o, k) { log.push(`list ${String(k)}`); return o[k]; } });
  attempt('the order', () => defaultPrepare(error, list));
  print(log.join('; '));
}
// A setter for an index on Array.prototype does not get the sites.
{
  Object.defineProperty(Array.prototype, 0, { set() { print('a setter ran'); }, configurable: true });
  let n;
  Error.prepareStackTrace = (e, list) => { n = Object.hasOwn(list, 0); };
  void f().stack;
  Error.prepareStackTrace = defaultPrepare;
  delete Array.prototype[0];
  print('own sites', n);
}
// Cross-realm CallSite methods: a CallSite of a vm context works with the main realm's prototype, and back.
{
  const vm = require('node:vm');
  let ctxSites;
  Error.prepareStackTrace = (e, list) => { ctxSites = list; };
  vm.runInNewContext('new Error("c").stack', {}, 'ctx.js');
  Error.prepareStackTrace = defaultPrepare;
  const ctxProto = Object.getPrototypeOf(ctxSites[0]);
  print('cross-realm', proto === ctxProto, proto.getFileName.call(ctxSites[0]), ctxProto.getFunctionName.call(site));
}

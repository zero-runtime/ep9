// A read of `stack` while the text of another error is made: V8's own first line, with the name as it is now and
// the own `message`, for which no getter runs. A getter runs once for one read.
const line = (s) => (typeof s === 'string' ? JSON.stringify(s.split('\n    at ')[0]) : typeof s);
let reads = 0;
const once = (f) => (reads++ > 1 ? 'LIMIT' : f());
const getter = (o, name, get) => Object.defineProperty(o, name, { get });
function show(name, f) {
  reads = 0;
  let r;
  try { r = line(f()); } catch (e) { r = `threw ${line(String(e?.message))}`; }
  print(name.padEnd(44), reads, r);
}
const reader = (inner) => getter(new Error('outer'), 'message', () => inner.stack.split('\n    at ')[0]).stack;
show('a message that reads its own stack', () => new (class R extends Error { get message() { return once(() => line(this.stack)); } })('made').stack);
show('a name that reads its own stack', () => getter(new Error('made'), 'name', function () { return once(() => line(this.stack)); }).stack);
show('a new name', () => reader(Object.assign(new Error('inner'), { name: 'N' })));
show('a name that throws', () => reader(getter(new Error('inner'), 'name', () => { reads++; throw new RangeError('no'); })));
show('a getter in the prototype of a plain object', () => {
  const o = Object.create({ get message() { return once(() => 'read'); } });
  Error.captureStackTrace(o);
  return reader(o);
});
show('no more than one level', () => {
  let e = new Error('0');
  for (let i = 1; i < 10; i++) {
    const inner = e;
    e = getter(new Error(String(i)), 'message', () => once(() => `${i} ${typeof inner.stack}`));
  }
  return e.stack;
});
show('prepareStackTrace that reads another error', () => {
  Error.prepareStackTrace = (e) => `P ${line(new RangeError(`in ${e.message}`).stack)}`;
  try { return new Error('q').stack; } finally { Error.prepareStackTrace = undefined; }
});
// The frames are the ones of the first read, whatever a getter does with the same `stack`.
const places = (s) => s.split('\n').filter((l) => l.includes('nested_read.js')).length > 1;
show('frames: a message that reads its own stack', () => String(places(new (class R extends Error { get message() { return once(() => line(this.stack)); } })().stack)));
show('frames: a message that writes its own stack', () => { const e = new Error('q'); getter(e, 'message', () => { e.stack = 'own'; return 'm'; }); return String(places(e.stack)); });

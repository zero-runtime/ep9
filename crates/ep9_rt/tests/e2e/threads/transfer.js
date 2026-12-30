// stress-every: 8
// The transfer list of postMessage: its forms, the errors in node's order, ArrayBuffers, ports.
const { receiveMessageOnPort } = require('worker_threads');
const log = console.log;
const { port1, port2 } = new MessageChannel();
const t = (name, f) => { try { log(name, '->', f()); } catch (e) { log(name, '-> throws', e.name, e.code, e.message); } };
const ab = () => new ArrayBuffer(8);
const bad = { [Symbol.iterator]() { return { next() { return 1; } }; } };
for (const [name, list] of Object.entries({
  number: 5, string: 'x', true: true, zero: 0, null: null, object: {}, function: () => {}, 'transfer 5': { transfer: 5 }, 'transfer null': { transfer: null }, 'transfer undefined': { transfer: undefined }, 'transfer set': { transfer: new Set([ab()]) },
  '[5]': [5], '[{}]': [{}], 'a hole': [, ab()], 'the source': [port1], 'a set': new Set([ab()]), 'iterator 5': { [Symbol.iterator]: 5 }, 'iterator gives 5': { [Symbol.iterator]() { return 5; } }, 'next 1': { [Symbol.iterator]() { return { next: 1 }; } }, 'result 1': bad, 'transfer result 1': { transfer: bad },
  view: [new Uint8Array(4)], shared: [new SharedArrayBuffer(4)], weak: [new WeakMap()], proxy: [new Proxy({}, {})], channel: [new MessageChannel()], url: [new URL('http://a/')],
})) t(name, () => port1.postMessage(1, list));
t('a list that throws', () => port1.postMessage(1, { get transfer() { throw new RangeError('get'); } }));
t('an array with a getter', () => port1.postMessage(1, Object.defineProperty([1], 0, { get() { throw new RangeError('entry'); } })));
{
  const a = ab(), view = new Uint8Array(a, 2, 3);
  view.set([1, 2, 3]);
  t('twice', () => port1.postMessage(a, [a, a]));
  t('a buffer and a view of it', () => port1.postMessage({ a, view }, [a]));
  log(a.byteLength, a.detached, view.length);
  t('again', () => port1.postMessage(a, [a]));
  t('a detached buffer', () => port1.postMessage(a));
  t('not in the value', () => { const b = ab(); return [port1.postMessage('no b', [b]), b.detached].join(); });
  t('an error after the checks', () => { const b = ab(); try { port1.postMessage(() => {}, [b]); } catch (e) { return `${e.message} ${b.detached}`; } });
  t('detached by a getter', () => { const b = ab(); return port1.postMessage({ get x() { b.transfer(); return 1; } }, [b]); });
}
{
  const q = new MessageChannel(), r = new MessageChannel();
  t('a port not in the list', () => port1.postMessage(q.port1));
  t('a port twice', () => port1.postMessage(1, [q.port1, q.port1]));
  t('two ports and a buffer', () => port1.postMessage({ p: q.port1, list: [q.port1, r.port2], b: 5 }, [ab(), q.port1, r.port2]));
  t('moved: transfer', () => port1.postMessage(q.port1, [q.port1]));
  t('moved: clone', () => port1.postMessage(q.port1));
  t('moved: postMessage', () => q.port1.postMessage(1));
  t('moved: a value with no clone', () => q.port1.postMessage(() => {}));
  t('moved: hasRef, start, close', () => [q.port1.hasRef(), q.port1.start(), q.port1.close()].join());
}
let m;
while ((m = receiveMessageOnPort(port2))) {
  const v = m.message;
  if (v?.p) log('ports', v.p instanceof MessagePort, v.p === v.list[0], v.list[1] instanceof MessagePort, v.b);
  else if (v?.view) log('buffer', [...v.view].join(), v.view.byteOffset, v.view.buffer === v.a, v.a.byteLength);
  else log('value', v);
}
// structuredClone moves ports too.
{
  const q = new MessageChannel();
  t('structuredClone, not in the list', () => structuredClone(q.port1));
  t('structuredClone of a channel', () => structuredClone(q));
  const p = structuredClone({ p: q.port1 }, { transfer: [q.port1] }).p;
  log(p instanceof MessagePort, p === q.port1, p.postMessage('through'), receiveMessageOnPort(q.port2));
  t('structuredClone twice', () => structuredClone(1, { transfer: [p, p] }));
  t('structuredClone of a closed one', () => structuredClone(q.port1, { transfer: [q.port1] }));
}

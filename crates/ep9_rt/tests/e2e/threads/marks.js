// stress-every: 7
// markAsUntransferable, isMarkedAsUntransferable, markAsUncloneable.
const { markAsUntransferable, isMarkedAsUntransferable, markAsUncloneable, receiveMessageOnPort } = require('worker_threads');
const log = console.log;
const t = (name, f) => { try { log(name, '->', f()); } catch (e) { log(name, '-> throws', e.name, e.code, e.message); } };
const { port1, port2 } = new MessageChannel();
{
  const ab = new ArrayBuffer(4), other = new ArrayBuffer(4), q = new MessageChannel();
  t('nothing is marked', () => [ab, null, undefined, 5, 'x', {}].map((v) => isMarkedAsUntransferable(v)).join());
  t('mark', () => markAsUntransferable(ab));
  t('mark no object', () => [5, 'x', null, undefined, Symbol('s')].map((v) => markAsUntransferable(v)).join());
  t('marked', () => [ab, other, Object.create(ab), new Uint8Array(ab), 5].map((v) => isMarkedAsUntransferable(v)).join());
  t('postMessage', () => port1.postMessage(ab, [ab]));
  t('structuredClone', () => structuredClone(ab, { transfer: [ab] }));
  t('a copy', () => structuredClone(ab).byteLength + ab.byteLength);
  t('another one', () => structuredClone(other, { transfer: [other] }).byteLength);
  for (const move of ['transfer', 'transferToFixedLength']) {
    t(`${move}()`, () => { try { ab[move](); } catch (e) { return e.name + ' ' + ab.byteLength; } });
  }
  t('the pool of Buffer', () => isMarkedAsUntransferable(Buffer.from('x').buffer));
  markAsUntransferable(q.port1);
  t('a port', () => port1.postMessage(1, [q.port1]));
  t('a port not in the list', () => port1.postMessage(q.port1));
  const frozen = Object.freeze({ a: 1 });
  markAsUntransferable(frozen);
  t('a frozen object', () => [isMarkedAsUntransferable(frozen), structuredClone(frozen).a].join());
}
{
  class P { x = 1; }
  const o = { a: 1 }, p = new P(), q = new MessageChannel();
  const all = { o, p, error: new TypeError('e'), dom: new DOMException('d'), array: [1], map: new Map([[1, 2]]), date: new Date(0), buffer: new ArrayBuffer(4), fn: () => {}, port: q.port1 };
  for (const [name, v] of Object.entries(all)) {
    t(`mark ${name}`, () => markAsUncloneable(v));
    t(`clone ${name}`, () => { const c = structuredClone(v); return c.constructor.name; });
    t(`transfer ${name}`, () => { structuredClone(1, { transfer: [v] }); return 'ok'; });
  }
  t('inside', () => structuredClone([{ o }]));
  t('an heir', () => structuredClone(Object.create(o)).a);
  t('postMessage', () => port1.postMessage(o));
  t('no object', () => [5, null, undefined].map((v) => markAsUncloneable(v)).join());
  t('a URL', () => structuredClone(new URL('http://a/')));
  t('nothing was sent', () => receiveMessageOnPort(port2));
}

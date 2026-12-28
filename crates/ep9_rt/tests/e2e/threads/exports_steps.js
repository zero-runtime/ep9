// Twin test for node:worker_threads exports (lane sr-workers): export keys/descriptors/lengths/constructibility,
// postMessageToThread sync vs microtask rejection order, moveMessagePortToContext validation, LockManager shape.
const wt = require('node:worker_threads');
const vm = require('node:vm');

// 1. Export shape, descriptors, constructibility.
{
  const isCtor = (f) => {
    try { Reflect.construct(Object, [], f); return 'C'; } catch { return 'm'; }
  };
  for (const k of Reflect.ownKeys(wt)) {
    const d = Object.getOwnPropertyDescriptor(wt, k);
    const v = d.value;
    const desc = (d.writable ? 'w' : '-') + (d.enumerable ? 'e' : '-') + (d.configurable ? 'c' : '-');
    const info = typeof v === 'function' ? `fn:${v.name}/${v.length}/${isCtor(v)}` : typeof v;
    print('export', String(k), desc, info);
  }
  // Constructible helpers can be called with `new`.
  const o = {};
  print('new mark', typeof new wt.markAsUncloneable(o), typeof new wt.markAsUntransferable(o), typeof new wt.isMarkedAsUntransferable(o));
  print('new env', typeof new wt.setEnvironmentData('k', 1), typeof new wt.getEnvironmentData('k'));
  wt.setEnvironmentData('k', undefined);
}

// 2. LockManager shape & descriptors.
{
  const proto = Object.getPrototypeOf(wt.locks);
  print('locks tag', Object.prototype.toString.call(wt.locks));
  print('locks own', Reflect.ownKeys(wt.locks).length);
  print('LockManager proto', Reflect.ownKeys(proto).map(String).join(','));
  for (const k of Reflect.ownKeys(proto)) {
    const d = Object.getOwnPropertyDescriptor(proto, k);
    const desc = (d.writable ? 'w' : '-') + (d.enumerable ? 'e' : '-') + (d.configurable ? 'c' : '-');
    const v = d.value;
    print('LockManager', String(k), desc, typeof v === 'function' ? `${v.name}/${v.length}` : JSON.stringify(v));
  }
  try {
    proto.constructor();
    print('LockManager no-new: ok');
  } catch (e) {
    print('LockManager no-new:', e.name, e.message);
  }
}

// 3. moveMessagePortToContext argument checks (exact errors & 0 helper frames in node:worker_threads).
{
  const ch = new MessageChannel();
  const closed = new MessageChannel();
  closed.port1.close();
  const ctx = vm.createContext({});
  const cases = [
    ['not port', [{}]],
    ['null port', [null]],
    ['closed port', [closed.port1, ctx]],
    ['null ctx', [ch.port1, null]],
    ['prim ctx', [ch.port1, 5]],
    ['fn ctx', [ch.port1, () => {}]],
    ['plain obj ctx', [ch.port1, {}]],
  ];
  for (const [label, a] of cases) {
    try {
      wt.moveMessagePortToContext(...a);
      print('move', label, 'no throw');
    } catch (e) {
      const helpers = e.stack.split('\n').filter((l) => l.includes('(node:worker_threads') && !l.includes('moveMessagePortToContext')).length;
      print('move', label, e.name, e.code, e.message, 'helpers=' + helpers);
    }
  }
  ch.port1.close();
  ch.port2.close();
  closed.port2.close();
}

// 4. postMessageToThread sync vs microtask rejection order.
(async () => {
  const order = [];
  const pSync = wt.postMessageToThread(0, 'hi');
  pSync.catch((e) => order.push('sync:' + e.code));
  const pBadTimeout = wt.postMessageToThread(1, 'hi', -5);
  pBadTimeout.catch((e) => order.push('timeout:' + e.code));
  const pAsync = wt.postMessageToThread(99, 'hi');
  pAsync.catch((e) => order.push('async:' + e.code));
  Promise.resolve().then(() => order.push('tick1'));
  await Promise.allSettled([pSync, pBadTimeout, pAsync]);
  await Promise.resolve();
  print('pmt order:', order.join(','));
})();

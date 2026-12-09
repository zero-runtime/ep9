// node:events with an EventTarget (map M4 W6 piece P2 EVT): once, on (the async iterator),
// getEventListeners, listenerCount, setMaxListeners, getMaxListeners, addAbortListener, and the
// AbortError of an aborted signal (an object with `aborted`: AbortSignal comes in map M4 W7).
const events = require('events');
const { once, on, getEventListeners, getMaxListeners, setMaxListeners, listenerCount, addAbortListener, EventEmitter } = events;
print('exports', typeof once, typeof on, typeof getEventListeners, typeof getMaxListeners, typeof setMaxListeners, typeof addAbortListener);
const k = EventEmitter.kMaxEventTargetListeners;
const kd = Object.getOwnPropertyDescriptor(EventEmitter, 'kMaxEventTargetListeners');
print('symbols', typeof k, String(k), kd.writable, kd.enumerable, kd.configurable, String(EventEmitter.kMaxEventTargetListenersWarned));

const t = new EventTarget();
const f1 = () => {};
const f2 = { handleEvent() {} };
t.addEventListener('a', f1);
t.addEventListener('a', f2);
t.addEventListener('a', f1, true);
const ls = getEventListeners(t, 'a');
print('getEventListeners', ls.length, ls[0] === f1, ls[1] === f2, ls[2] === f1, getEventListeners(t, 'none').length);
print('listenerCount', listenerCount(t, 'a'), listenerCount(t, 'none'), EventEmitter.listenerCount(t, 'a'));
const ee = new EventEmitter();
ee.on('a', f1);
print('emitter', getEventListeners(ee, 'a').length, listenerCount(ee, 'a'));

print('max default', getMaxListeners(t), getMaxListeners(ee), t[k]);
setMaxListeners(3, t, ee);
print('max set', getMaxListeners(t), getMaxListeners(ee), t[EventEmitter.kMaxEventTargetListenersWarned]);
setMaxListeners(0, t);
print('max 0', getMaxListeners(t));
const before = EventEmitter.defaultMaxListeners;
setMaxListeners(20);
print('default max', EventEmitter.defaultMaxListeners, getMaxListeners(new EventTarget()), getMaxListeners(new EventEmitter()));
EventEmitter.defaultMaxListeners = before;
setMaxListeners();
print('default max reset', EventEmitter.defaultMaxListeners);

(async () => {
  const o = new EventTarget();
  setTimeout(() => o.dispatchEvent(new CustomEvent('ready', { detail: 7 })), 1);
  const [ev] = await once(o, 'ready');
  print('once', ev.type, ev.detail, ev instanceof CustomEvent, listenerCount(o, 'ready'));

  // once does not listen for 'error' on an EventTarget
  const oe = new EventTarget();
  const p = once(oe, 'x');
  print('once error listeners', listenerCount(oe, 'error'), listenerCount(oe, 'x'));
  oe.dispatchEvent(new Event('x'));
  await p;

  // an aborted signal rejects at once with AbortError
  try {
    await once(o, 'never', { signal: { aborted: true, reason: 'why' } });
  } catch (e) {
    print('once aborted', e.name, e.code, e.message, e.cause);
  }
  // a signal that aborts later
  const sig = new EventTarget();
  sig.aborted = false;
  sig.reason = 'later';
  const p2 = once(o, 'never', { signal: sig });
  print('signal listeners', listenerCount(sig, 'abort'), listenerCount(o, 'never'));
  sig.dispatchEvent(new Event('abort'));
  try {
    await p2;
  } catch (e) {
    print('once abort later', e.name, e.cause, listenerCount(o, 'never'), listenerCount(sig, 'abort'));
  }
  for (const bad of [1, null, 'x']) {
    try {
      await once(o, 'x', bad);
    } catch (e) {
      print('once options', e.code, e.message);
    }
  }
  try {
    await once(o, 'x', { signal: 1 });
  } catch (e) {
    print('once signal', e.code, e.message);
  }

  // on: an async iterator of the events
  const it = new EventTarget();
  const iter = on(it, 'tick');
  print('on listeners', listenerCount(it, 'tick'), listenerCount(it, 'error'));
  it.dispatchEvent(new CustomEvent('tick', { detail: 1 }));
  it.dispatchEvent(new CustomEvent('tick', { detail: 2 }));
  setTimeout(() => it.dispatchEvent(new CustomEvent('tick', { detail: 3 })), 1);
  const seen = [];
  for await (const [e] of iter) {
    seen.push(e.detail);
    if (seen.length === 3) break;
  }
  print('on', seen.join(','), listenerCount(it, 'tick'));
  print('on proto', Object.getPrototypeOf(Object.getPrototypeOf(iter)) === Object.getPrototypeOf(Object.getPrototypeOf(Object.getPrototypeOf((async function* () {})()))));
  const wm = iter[Symbol.for('nodejs.watermarkData')];
  print('watermark', wm.size, wm.low, wm.high === Number.MAX_SAFE_INTEGER, wm.isPaused);
  const it2 = on(new EventTarget(), 'x', { close: ['end'] });
  print('on return', JSON.stringify(await it2.return()), JSON.stringify(await it2.next()));
  try {
    on(it, 'x', { highWaterMark: 0 });
  } catch (e) {
    print('on watermark', e.code, e.message);
  }
  try {
    on(it, 'x', { signal: { aborted: true } });
  } catch (e) {
    print('on aborted', e.name, e.code);
  }
  try {
    iter.throw('x');
  } catch (e) {
    print('on throw', e.code, e.message);
  }
  // on with an EventEmitter and an error event
  const em = new EventEmitter();
  const it3 = on(em, 'data');
  em.emit('data', 'a', 'b');
  em.emit('error', new Error('bad'));
  print('emitter next', JSON.stringify(await it3.next()));
  try {
    await it3.next();
  } catch (e) {
    print('emitter error', e.message, em.listenerCount('data'), em.listenerCount('error'));
  }

  // addAbortListener
  const as = new EventTarget();
  as.aborted = false;
  const disposable = addAbortListener(as, () => print('abort listener ran'));
  print('addAbortListener', typeof disposable[Symbol.dispose], listenerCount(as, 'abort'));
  as.dispatchEvent(new Event('abort'));
  as.dispatchEvent(new Event('abort'));
  const as2 = new EventTarget();
  as2.aborted = false;
  addAbortListener(as2, () => print('not run'))[Symbol.dispose]();
  as2.dispatchEvent(new Event('abort'));
  addAbortListener({ aborted: true }, () => print('aborted: runs in a microtask'));
  print('after addAbortListener');
  await null;
  for (const [s, l] of [[undefined, () => {}], [1, () => {}], [as, 1]]) {
    try {
      addAbortListener(s, l);
    } catch (e) {
      print('addAbortListener check', e.code, e.message);
    }
  }
})();

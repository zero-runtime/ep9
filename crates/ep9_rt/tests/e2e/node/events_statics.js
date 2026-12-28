// stress-every: 7
// The static functions of node:events: `once`, `on` and its iterator, `addAbortListener`, the ones for the listeners.
// Order of the property reads, of the promise jobs, and each way out, as node says.
'use strict';

const util = require('util');
const EventEmitter = require('events');
const {
  addAbortListener, getEventListeners, getMaxListeners, listenerCount, on, once, setMaxListeners,
} = EventEmitter;
const kWatermarkData = Symbol.for('nodejs.watermarkData');

const text = (v) => (typeof v === 'string' ? v : util.inspect(v, { depth: 3, breakLength: Infinity }));
const say = (...values) => console.log(...values.map(text));
const tick = () => new Promise((resolve) => setImmediate(resolve));

function failure(e) {
  const cause = e?.cause === undefined ? '' : ` cause ${e.cause?.message ?? text(e.cause)}`;
  return `${e?.name} ${e?.code} ${String(e?.message).split('\n')[0]}${cause}`;
}
function attempt(name, f) {
  try {
    say(name, f());
  } catch (e) {
    say(name, failure(e));
  }
}
async function settled(name, f) {
  try {
    say(name, await f());
  } catch (e) {
    say(name, e instanceof Error ? failure(e) : e);
  }
}

function own(o) {
  return Reflect.ownKeys(o).map((k) => {
    const d = Object.getOwnPropertyDescriptor(o, k);
    const f = d.value ?? d.get;
    const flags = `${d.writable ? 'w' : ''}${d.enumerable ? 'e' : ''}${d.configurable ? 'c' : ''}`;
    return `${String(k)} ${flags}${typeof f === 'function' ? ` ${f.name}/${f.length}` : ''}`;
  }).join(', ');
}
function traced(o, log) {
  return new Proxy(o, {
    get(target, k) {
      log.push(String(k));
      return target[k];
    },
    has(target, k) {
      log.push(`has ${String(k)}`);
      return k in target;
    },
  });
}

async function testOnce() {
  {
    const e = new EventEmitter();
    const p = once(e, 'a');
    say('once', own(p), e.eventNames(), e.listenerCount('a'), e.listenerCount('error'));
    e.emit('a', 1, 2, 3, 4, 5, 6);
    say(await p, e.eventNames());
  }
  {
    const e = new EventEmitter();
    const p = once(e, 'a');
    e.emit('error', new Error('no'));
    await settled('error first', () => p);
    say(e.eventNames());
    const q = once(e, 'error');
    e.emit('error', 5);
    await settled('once error', () => q);
  }
  // The jobs between the event and the reaction.
  for (const start of [
    () => {
      const e = new EventEmitter();
      const p = once(e, 'a');
      e.emit('a');
      return p;
    },
    () => once(new EventEmitter(), 'a', 5),
  ]) {
    const order = [];
    const p = start().then(() => order.push('done'), () => order.push('failed'));
    let q = Promise.resolve();
    for (let i = 0; i < 8; i++) q = q.then(() => order.push(i));
    await p;
    await q;
    say('jobs', order.join());
  }
  for (const options of [null, 5, [], () => 0, { signal: 1 }, { signal: null }, { signal: {} }, { signal: { aborted: false } }]) {
    await settled('options', () => Promise.race([once(new EventEmitter(), 'a', options), tick().then(() => 'waits')]));
  }
  {
    const control = new AbortController();
    const { signal } = control;
    const e = new EventEmitter();
    const p = once(e, 'a', { signal });
    say('signal', getEventListeners(signal, 'abort').map((f) => f.name));
    control.abort('why');
    await settled('aborted', () => p);
    say(e.eventNames(), getEventListeners(signal, 'abort').length);
    await settled('aborted before', () => once(e, 'a', { signal }));
  }
  {
    const { signal } = new AbortController();
    const e = new EventEmitter();
    const p = once(e, 'a', { signal });
    e.emit('a', 7);
    say(await p, getEventListeners(signal, 'abort').length);
  }
  {
    const target = new EventTarget();
    const p = once(target, 'a');
    const event = new Event('a');
    target.dispatchEvent(event);
    const values = await p;
    say('a target', values.length, values[0] === event, getEventListeners(target, 'a').length);
  }
  for (const target of [{}, undefined, null, 5]) await settled('no emitter', () => once(target, 'a'));
  await settled('own methods', () => {
    const log = [];
    const p = once({
      on() {
        log.push('on');
      },
      once(name, f) {
        log.push(name);
        if (name === 'a') f(1);
      },
    }, 'a');
    return Promise.all([p, log]);
  });
  attempt('new once', () => new once(new EventEmitter(), 'a'));
  const log = [];
  once(new EventEmitter(), 'a', traced({}, log));
  say('reads', log);
}

async function testOn() {
  attempt('new on', () => typeof new on(new EventEmitter(), 'a').next);
  {
    const e = new EventEmitter();
    const it = on(e, 'a');
    const above = Object.getPrototypeOf(Object.getPrototypeOf(async function* () {}).prototype);
    say('on', own(it), Object.getPrototypeOf(it) === Object.getPrototypeOf(above));
    say(it[Symbol.asyncIterator]() === it, e.eventNames(), e.listeners('a')[0].name, e.listeners('error')[0].name);
    const marks = it[kWatermarkData];
    say(own(marks), marks.size, marks.low, marks.high, marks.isPaused, Object.getPrototypeOf(marks) === Object.prototype);
    e.emit('a', 1, 2);
    e.emit('a');
    say(marks.size, await it.next(), await it.next(), marks.size);
    const [p, q] = [it.next(), it.next()];
    e.emit('a', 'x');
    say(await p);
    say(await it.return(), await q, await it.next(), e.eventNames());
    say(await it.return());
  }
  {
    const e = new EventEmitter();
    const it = on(e, 'a');
    e.emit('a', 1);
    e.emit('error', new Error('later'));
    say(e.eventNames(), await it.next());
    await settled('the error is next', () => it.next());
    say(await it.next());
  }
  {
    const e = new EventEmitter();
    const it = on(e, 'a');
    const [p, q] = [it.next(), it.next()];
    e.emit('error', new Error('now'));
    await settled('the first that waits', () => p);
    say(await q);
  }
  {
    const it = on(new EventEmitter(), 'a');
    attempt('throw 1', () => it.throw(1));
    attempt('throw nothing', () => it.throw());
    attempt('throw', () => it.throw(new Error('thrown')));
    await settled('then', () => it.next());
    say(await it.next());
  }
  {
    const e = new EventEmitter();
    const log = [];
    e.pause = () => log.push('pause');
    e.resume = () => log.push('resume');
    const it = on(e, 'a', { highWaterMark: 2, lowWaterMark: 1 });
    for (let i = 0; i < 5; i++) e.emit('a', i);
    log.push(it[kWatermarkData].isPaused);
    for (let i = 0; i < 5; i++) log.push((await it.next()).value[0]);
    say('marks', log);
    const other = new EventEmitter();
    on(other, 'a', { highWaterMark: 1 });
    other.emit('a');
    attempt('no pause', () => other.emit('a'));
  }
  for (const options of [
    null, 5, { highWaterMark: 0 }, { highWaterMark: 1.5 }, { lowWatermark: 'x' }, { highWatermark: NaN },
    { highWaterMark: null }, { lowWaterMark: Infinity }, { highWatermark: 3 }, { close: 5 }, { close: [] },
    { close: 'ab' }, { signal: 5 },
  ]) {
    attempt('options', () => {
      const e = new EventEmitter();
      const it = on(e, 'a', options);
      return [e.eventNames(), it[kWatermarkData].high];
    });
  }
  {
    const e = new EventEmitter();
    const it = on(e, 'a', { close: ['end', 'close'] });
    say('close', e.eventNames(), e.listeners('end')[0].name, e.listeners('end')[0].length);
    e.emit('a', 1);
    e.emit('end');
    say(await it.next(), await it.next(), e.eventNames());
  }
  {
    const control = new AbortController();
    const { signal } = control;
    const e = new EventEmitter();
    const it = on(e, 'a', { signal });
    const p = it.next();
    say('signal', getEventListeners(signal, 'abort').map((f) => f.name));
    control.abort(new Error('stop'));
    await settled('aborted', () => p);
    say(await it.next(), getEventListeners(signal, 'abort').length);
    attempt('aborted before', () => on(e, 'a', { signal }));
  }
  for (const options of [{}, { highWaterMark: 5, lowWatermark: 2, close: ['q'] }]) {
    const log = [];
    on(new EventEmitter(), 'a', traced(options, log));
    say('reads', log);
  }
  {
    // More events than one part of the list holds, with takes between them.
    const e = new EventEmitter();
    const it = on(e, 'a');
    let [sent, seen, right] = [0, 0, 0];
    for (const [more, take] of [[3000, 2500], [500, 900], [10, 110]]) {
      for (let i = 0; i < more; i++) e.emit('a', sent++);
      for (let i = 0; i < take; i++) right += (await it.next()).value[0] === seen++;
    }
    say('many', sent, seen, right, it[kWatermarkData].size);
  }
  {
    const target = new EventTarget();
    const it = on(target, 'a');
    target.dispatchEvent(new Event('a'));
    const { value, done } = await it.next();
    await it.return();
    say('a target', value.length, value[0].type, done, getEventListeners(target, 'a').length);
  }
  for (const target of [{}, undefined, null]) attempt('no emitter', () => on(target, 'a'));
  {
    const { next, return: end } = on(new EventEmitter(), 'a');
    const p = next();
    say('no receiver', await end(), await p);
  }
}

async function testAbortListener() {
  const control = new AbortController();
  const { signal } = control;
  let n = 0;
  const disposable = addAbortListener(signal, () => n++);
  say(own(disposable), Object.getPrototypeOf(disposable), getEventListeners(signal, 'abort').length);
  disposable[Symbol.dispose]();
  say(getEventListeners(signal, 'abort').length);
  addAbortListener(signal, (event) => {
    n += 10;
    say(event.type);
  });
  control.abort();
  say(n);
  const late = addAbortListener(signal, (...args) => {
    n += 100 + args.length;
  });
  say(n);
  await null;
  say(n, late[Symbol.dispose]());
  for (const args of [[], [5], [null], [{}], [signal], [signal, 5]]) {
    attempt('arguments', () => addAbortListener(...args));
  }
  const seen = [];
  const like = {
    aborted: false,
    addEventListener(name, f, options) {
      seen.push(options);
      say(name, typeof f, Object.isFrozen(options), Object.getPrototypeOf(options), Reflect.ownKeys(options));
    },
    removeEventListener(...args) {
      say('removed', args.length, args[0]);
    },
  };
  addAbortListener(like, () => 0)[Symbol.dispose]();
  addAbortListener(like, () => 0);
  say(seen[0] === seen[1]);
}

function testListeners() {
  const e = new EventEmitter();
  const target = new EventTarget();
  setMaxListeners(3, e, target);
  say('max', getMaxListeners(e), getMaxListeners(target), EventEmitter.defaultMaxListeners);
  attempt('a bad target', () => setMaxListeners(3, {}));
  attempt('a bad count', () => setMaxListeners(-1));
  attempt('NaN', () => setMaxListeners(NaN));
  setMaxListeners(12);
  say(EventEmitter.defaultMaxListeners, getMaxListeners(new EventEmitter()));
  setMaxListeners();
  say(EventEmitter.defaultMaxListeners);
  setMaxListeners(10);
  for (const v of [undefined, null, 5, {}, 'x']) {
    attempt('getMaxListeners', () => getMaxListeners(v));
    attempt('getEventListeners', () => getEventListeners(v, 'a'));
    attempt('listenerCount', () => listenerCount(v, 'a'));
  }
  const f = () => 0;
  target.addEventListener('a', f);
  target.addEventListener('a', { handleEvent() {} });
  target.addEventListener('a', () => 1, { once: true });
  say(getEventListeners(target, 'a').length, getEventListeners(target, 'a')[0] === f);
  say(listenerCount(target, 'a'), listenerCount(target, 'b'), getEventListeners(target, 'b'));
  say(listenerCount({ listenerCount: (name) => name + 1 }, 'z'), getEventListeners({ listeners: (name) => [name] }, 'z'));
}

(async () => {
  await testOnce();
  await testOn();
  await testAbortListener();
  testListeners();
})();

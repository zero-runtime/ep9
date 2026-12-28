// stress-every: 7
// The order of the reads, sets and traps of each operation, with receivers and listeners that log.
const EventEmitter = require('events');
const { once, on, getEventListeners, setMaxListeners, getMaxListeners, listenerCount, addAbortListener } = EventEmitter;
let log = [];
const show = (k) => typeof k === 'symbol' ? `@${k.description}` : String(k);
const watch = (o, name, deep) => new Proxy(o, {
  get(t, k, r) { log.push(`get ${name}.${show(k)}`); const v = Reflect.get(t, k, r); return deep?.[k] ? watch(v, `${name}.${show(k)}`) : v; },
  set(t, k, v, r) { log.push(`set ${name}.${show(k)}`); return Reflect.set(t, k, v, r); },
  has(t, k) { log.push(`has ${name}.${show(k)}`); return Reflect.has(t, k); },
  deleteProperty(t, k) { log.push(`delete ${name}.${show(k)}`); return Reflect.deleteProperty(t, k); },
  defineProperty(t, k, d) { log.push(`define ${name}.${show(k)} ${Object.keys(d)}`); return Reflect.defineProperty(t, k, d); },
  getOwnPropertyDescriptor(t, k) { log.push(`own ${name}.${show(k)}`); return Reflect.getOwnPropertyDescriptor(t, k); },
  getPrototypeOf(t) { log.push(`proto ${name}`); return Reflect.getPrototypeOf(t); },
  ownKeys(t) { log.push(`keys ${name}`); return Reflect.ownKeys(t); },
  apply(t, th, a) { log.push(`apply ${name} ${a.length}`); return Reflect.apply(t, th, a); },
});
const run = (name, f) => {
  log = []; let r;
  try { r = f(); r = typeof r === 'object' || typeof r === 'function' ? typeof r : String(r); } catch (e) { r = `throws ${e?.name} ${e?.code} ${String(e?.message).split('\n')[0]}`; }
  console.log(`== ${name}: ${r}\n  ${log.join('\n  ')}`);
};
const fn = (name, extra) => watch(Object.assign(function() { log.push(`run ${name}`); }, extra), name);
const make = (setup) => { const e = new EventEmitter(); setup?.(e); return watch(e, 'e', { _events: true }); };
const inner = function inner() {};
const hooks = (e) => { e.on('newListener', () => log.push('newListener')); e.on('removeListener', () => log.push('removeListener')); };

for (const m of ['on', 'addListener', 'prependListener', 'once', 'prependOnceListener']) {
  run(`${m}, first`, () => make()[m]('a', fn('f', { listener: inner })));
  run(`${m}, second`, () => make((e) => e.on('a', inner))[m]('a', fn('f')));
  run(`${m}, third`, () => make((e) => e.on('a', inner).on('a', inner))[m]('a', fn('f')));
  run(`${m}, hooks`, () => make(hooks)[m]('a', fn('f', { listener: inner })));
  run(`${m}, over the limit`, () => { const e = make((e) => e.on('a', inner)); e._maxListeners = 1; return e[m]('a', fn('f')); });
  run(`${m}, bad listener`, () => make()[m]('a', watch({}, 'bad')));
  run(`${m}, bare object`, () => EventEmitter.prototype[m].call(watch({}, 'o'), 'a', fn('f')));
}
for (const m of ['off', 'removeListener']) {
  const f = fn('f', { listener: inner });
  run(`${m}, only one`, () => make((e) => e.on('a', f))[m]('a', f));
  run(`${m}, of two`, () => make((e) => e.on('a', f).on('b', f))[m]('a', f));
  run(`${m}, list of 2`, () => make((e) => e.on('a', inner).on('a', f))[m]('a', f));
  run(`${m}, list of 3`, () => make((e) => e.on('a', inner).on('a', f).on('a', inner))[m]('a', f));
  run(`${m}, first of 3`, () => make((e) => e.on('a', f).on('a', inner).on('a', inner))[m]('a', f));
  run(`${m}, by listener`, () => make((e) => e.once('a', f))[m]('a', f));
  run(`${m}, hooks`, () => make((e) => { hooks(e); e.on('a', f); })[m]('a', f));
  run(`${m}, hooks, list`, () => make((e) => { hooks(e); e.on('a', f).on('a', inner).on('a', inner); })[m]('a', f));
  run(`${m}, none`, () => make((e) => e.on('b', inner))[m]('a', f));
  run(`${m}, bad listener`, () => make()[m]('a', null));
  run(`${m}, bare object`, () => EventEmitter.prototype[m].call(watch({}, 'o'), 'a', f));
}
run('emit, one', () => make((e) => e.on('a', fn('f'))).emit('a', 1));
run('emit, two', () => make((e) => e.on('a', fn('f')).on('a', fn('g'))).emit('a', 1, 2, 3, 4));
run('emit, once', () => make((e) => e.once('a', fn('f'))).emit('a', 1));
run('emit, once, hooks', () => make((e) => { hooks(e); e.once('a', fn('f')); }).emit('a', 1));
run('emit, none', () => make().emit('a'));
run('emit, error', () => make().emit('error', new Error('x')));
run('emit, error, a value', () => make().emit('error', watch({ a: 1 }, 'er')));
run('emit, error, null', () => make().emit('error', null));
run('emit, error, monitor', () => make((e) => e.on(EventEmitter.errorMonitor, fn('m'))).emit('error', 1));
run('emit, error, inspect throws', () => make().emit('error', { [Symbol.for('nodejs.util.inspect.custom')]() { log.push('inspect'); throw new Error('no'); } }));
run('emit, error, no prototype', () => make().emit('error', Object.create(null)));
run('emit, capture', () => { const e = new EventEmitter({ captureRejections: true }); e.on('a', () => watch(Promise.resolve(1), 'p')); return watch(e, 'e').emit('a'); });
run('emit, bare object', () => EventEmitter.prototype.emit.call(watch({}, 'o'), 'a'));
run('listenerCount', () => make((e) => e.on('a', fn('f'))).listenerCount('a'));
run('listenerCount, listener', () => make((e) => e.once('a', inner).on('a', fn('f', { listener: inner }))).listenerCount('a', inner));
run('listenerCount, one, listener', () => make((e) => e.on('a', fn('f', { listener: inner }))).listenerCount('a', inner));
run('listenerCount, static', () => listenerCount(make((e) => e.on('a', fn('f'))), 'a'));
run('listenerCount, static, no method', () => listenerCount(watch({}, 'o'), 'a'));
run('listeners', () => make((e) => e.on('a', fn('f', { listener: inner })).on('a', fn('g'))).listeners('a').length);
run('listeners, one', () => make((e) => e.on('a', fn('f', { listener: inner }))).listeners('a').length);
run('rawListeners', () => make((e) => e.on('a', fn('f')).on('a', fn('g'))).rawListeners('a').length);
run('eventNames', () => make((e) => e.on('a', fn('f')).on('b', fn('g'))).eventNames());
for (const names of [[], ['a'], ['b']]) {
  run(`removeAllListeners ${names}`, () => make((e) => e.on('a', fn('f')).on('a', inner).on('c', inner)).removeAllListeners(...names));
  run(`removeAllListeners ${names}, hooks`, () => make((e) => { hooks(e); e.on('a', fn('f')).on('a', inner).on('c', inner); }).removeAllListeners(...names));
}
run('setMaxListeners', () => make().setMaxListeners(3));
run('setMaxListeners, bad', () => make().setMaxListeners(watch({}, 'n')));
run('getMaxListeners', () => make().getMaxListeners());
run('new', () => new EventEmitter(watch({}, 'opts')));
run('new, capture', () => new EventEmitter(watch({ captureRejections: true }, 'opts')));
run('new, bad capture', () => new EventEmitter(watch({ captureRejections: 1 }, 'opts')));
run('call', () => EventEmitter.call(watch({}, 'o'), watch({ captureRejections: true }, 'opts')));
run('Reflect.construct', () => Reflect.construct(EventEmitter, [], watch(function() {}, 'nt')));
run('static setMaxListeners', () => setMaxListeners(5, watch(new EventEmitter(), 'e'), watch({ setMaxListeners() {} }, 'o')));
run('static setMaxListeners, target', () => setMaxListeners(5, watch(new EventTarget(), 't')));
run('static setMaxListeners, bad', () => setMaxListeners(5, watch({}, 'o')));
run('static getMaxListeners', () => getMaxListeners(watch(new EventEmitter(), 'e')));
run('static getMaxListeners, bad', () => getMaxListeners(watch({}, 'o')));
run('getEventListeners', () => getEventListeners(watch(new EventEmitter().on('a', inner), 'e'), 'a').length);
run('getEventListeners, bad', () => getEventListeners(watch({}, 'o'), 'a'));
run('addAbortListener', () => addAbortListener(new AbortController().signal, watch(inner, 'f')));
run('addAbortListener, bad', () => addAbortListener(watch({}, 's'), inner));
run('addAbortListener, no signal', () => addAbortListener(undefined, inner));
run('addAbortListener, bad listener', () => addAbortListener(new AbortController().signal, 1));
run('defaultMaxListeners, bad', () => { EventEmitter.defaultMaxListeners = -1; });
const opts = (o) => watch(o, 'opts');
run('on', () => on(make(), 'a', opts({ close: ['end'], highWaterMark: 9, lowWaterMark: 2 })));
run('on, old names', () => on(make(), 'a', opts({ close: ['end'], highWatermark: 9, lowWatermark: 2 })));
run('on, bad mark', () => on(make(), 'a', opts({ highWaterMark: 0 })));
run('on, bad options', () => on(make(), 'a', 1));
run('on, bad signal', () => on(make(), 'a', opts({ signal: 1 })));
run('on, aborted', () => on(make(), 'a', opts({ signal: watch(AbortSignal.abort('why'), 's') })));
run('on, bad emitter', () => on(watch({}, 'o'), 'a'));
run('on, target', () => on(watch({ addEventListener() {}, removeEventListener() {} }, 't'), 'a').return() && 1);
run('on, return', () => on(make(), 'a', { close: ['end'] }).return() && 1);
run('on, throw', () => on(make(), 'a').throw(1));
for (const [name, e, o] of [['emitter', make()], ['error', make(), {}], ['target', watch({ addEventListener() {}, removeEventListener() {} }, 't')], ['bad emitter', watch({}, 'o')], ['bad signal', make(), { signal: 1 }], ['aborted', make(), { signal: watch(AbortSignal.abort('why'), 's') }], ['bad options', make(), 1]])
  run(`once, ${name}`, () => { once(e, name === 'error' ? 'error' : 'a', o && typeof o === 'object' ? opts(o) : o).catch((e) => console.log(`once, ${name}: ${e.name} ${e.code} ${e.message}`)); return 1; });

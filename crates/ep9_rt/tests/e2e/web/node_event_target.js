// node-flag: --expose-internals
// The internal parts of node's lib/internal/event_target.js that the later pieces use (map M4
// W6 piece P2 EVT): NodeEventTarget (MessagePort of piece P3 PORT), defineEventHandler,
// kTrustEvent, kResistStopPropagation and kWeakHandler (AbortSignal of map M4 W7),
// kNewListener and kRemoveListener, kCreateEvent, isEventTarget, initEventTarget, and
// createFastMessageEvent of undici. node reads them with --expose-internals; ep9rt from K.
const internals = require('./lib/internals');
const {
  NodeEventTarget, defineEventHandler, kTrustEvent, kResistStopPropagation, kWeakHandler,
  kNewListener, kRemoveListener, kCreateEvent, kEvents, isEventTarget, initEventTarget,
} = internals;
const { listenerCount } = require('events');
// node v26 adds kIsBeingDispatched and kTarget; these are the names of v24.22.1.
const names = ['CustomEvent', 'Event', 'EventTarget', 'NodeEventTarget', 'defineEventHandler',
  'initEventTarget', 'initNodeEventTarget', 'isEventTarget', 'kCreateEvent', 'kEvents',
  'kNewListener', 'kRemoveListener', 'kResistStopPropagation', 'kTrustEvent', 'kWeakHandler'];
print('exports', names.filter((k) => Object.hasOwn(internals, k)).length, names.length);

// NodeEventTarget: the EventEmitter-like methods
const n = new NodeEventTarget();
print('node target', n instanceof EventTarget, isEventTarget(n), String(n), n.getMaxListeners());
const seen = [];
const f = (arg) => seen.push(`f:${arg}`);
n.on('a', f);
n.addListener('a', (arg) => seen.push(`g:${arg}`));
n.once('a', (arg) => seen.push(`once:${arg}`));
print('names', n.eventNames().join(','), n.listenerCount('a'), listenerCount(n, 'a'));
print('emit', n.emit('a', 1), n.emit('a', 2), n.emit('none', 0));
print(seen.join(' '));
n.off('a', f);
n.removeListener('a', f);
print('after off', n.listenerCount('a'));
n.removeAllListeners('a');
print('after removeAll', n.listenerCount('a'), n.eventNames().length);
n.on('b', () => {});
n.on('c', () => {});
n.removeAllListeners();
print('after removeAll()', n.eventNames().length);
print('set max', n.setMaxListeners(3) === n, n.getMaxListeners());
// a Node-style listener gets the value; a plain one gets the event
n.on('d', (v) => print('node style', v));
n.addEventListener('d', (e) => print('dom style', e.type, e.constructor.name));
n.emit('d', 'v');
n.dispatchEvent(new Event('d'));
for (const [name, call] of [
  ['emit', () => n.emit(1)],
  ['on this', () => NodeEventTarget.prototype.on.call({}, 'x', () => {})],
  ['emit this', () => NodeEventTarget.prototype.emit.call(new EventTarget(), 'x')],
  ['set max', () => n.setMaxListeners(-1)],
]) {
  try {
    call();
    print(name, 'no throw');
  } catch (e) {
    print(name, e.name, e.code, e.message);
  }
}

// defineEventHandler: the on<type> property
const t = new EventTarget();
defineEventHandler(t, 'ping');
defineEventHandler(t, 'other', 'pong');
const d = Object.getOwnPropertyDescriptor(t, 'onping');
print('handler desc', typeof d.get, typeof d.set, d.enumerable, d.configurable, t.onping);
const log = [];
t.addEventListener('ping', () => log.push('before'));
t.onping = (e) => log.push(`onping:${e.type}`);
t.addEventListener('ping', () => log.push('after'));
t.dispatchEvent(new Event('ping'));
t.onping = function () {
  log.push(`moved:${this === t}`);
};
t.dispatchEvent(new Event('ping'));
t.onping = null;
t.dispatchEvent(new Event('ping'));
t.onother = () => log.push('onother for pong');
t.dispatchEvent(new Event('pong'));
t.dispatchEvent(new Event('other'));
print('handlers', log.join(' '), t.onping, typeof t.onother);
log.length = 0;
// node v24 calls only a function handler (an object with handleEvent is kept, not called)
t.onping = { handleEvent() { log.push('object handler'); } };
t.dispatchEvent(new Event('ping'));
print('object handler', log.join(' '), typeof t.onping);
log.length = 0;

// kTrustEvent: isTrusted true (node's own events, such as the abort of AbortSignal)
const trusted = new Event('x', { [kTrustEvent]: true });
print('trusted', trusted.isTrusted, new Event('x').isTrusted, new Event('x', { [kTrustEvent]: false }).isTrusted);
const td = Object.getOwnPropertyDescriptor(Event.prototype, 'isTrusted');
print('isTrusted on the prototype', Object.hasOwn(trusted, 'isTrusted'), td.enumerable, td.configurable);

// kResistStopPropagation: the listener runs after stopImmediatePropagation
const r = new EventTarget();
r.addEventListener('s', (e) => {
  log.push('first');
  e.stopImmediatePropagation();
});
r.addEventListener('s', () => log.push('stopped'));
r.addEventListener('s', () => log.push('resists'), { [kResistStopPropagation]: true });
r.dispatchEvent(new Event('s'));
print('resist', log.join(' '));
log.length = 0;

// kWeakHandler: the listener lives while its owner lives; it can be removed by value
const w = new EventTarget();
const owner = {};
const wl = () => log.push('weak');
w.addEventListener('w', wl, { [kWeakHandler]: owner });
w.dispatchEvent(new Event('w'));
w.removeEventListener('w', wl);
w.dispatchEvent(new Event('w'));
print('weak', log.join(' '), listenerCount(w, 'w'));
log.length = 0;

// kNewListener, kRemoveListener and kCreateEvent of a subclass (the hooks of MessagePort)
class Hooked extends NodeEventTarget {
  [kNewListener](size, type, listener, once, capture, passive, weak) {
    log.push(`new:${size}:${type}:${once}:${capture}:${passive}:${weak}`);
    super[kNewListener](size, type, listener, once, capture, passive, weak);
  }
  [kRemoveListener](size, type, listener, capture) {
    log.push(`remove:${size}:${type}:${capture}`);
    super[kRemoveListener](size, type, listener, capture);
  }
  [kCreateEvent](nodeValue, type) {
    log.push(`create:${type}:${nodeValue}`);
    return new CustomEvent(type, { detail: nodeValue });
  }
}
const h = new Hooked();
const hl = (e) => log.push(`got:${e.detail}`);
h.addEventListener('m', hl, { once: true, passive: true });
h.addEventListener('m', () => {}, { capture: true });
h.on('m', (v) => log.push(`node:${v}`));
h.emit('m', 7);
h.removeEventListener('m', hl);
h.removeAllListeners('m');
print('hooks', log.join(' '));
log.length = 0;

// initEventTarget on a plain object of the prototype; kEvents is its map (node's SafeMap)
const o = Object.create(EventTarget.prototype);
initEventTarget(o);
o.addEventListener('k', () => log.push('plain object'));
o.dispatchEvent(new Event('k'));
print('init', log.join(' '), o[kEvents].size, o[kEvents].has('k'));
log.length = 0;

// createFastMessageEvent of undici: no webidl checks, the defaults filled in
const { createFastMessageEvent } = require('./lib/undici');
const init = { data: { a: 1 } };
const fast = createFastMessageEvent('message', init);
print('fast', fast.type, fast.data.a, JSON.stringify(fast.origin), JSON.stringify(fast.lastEventId), fast.source, fast.ports.length, fast instanceof MessageEvent);
print('fast init', init.origin === '', init.ports === fast.ports, Object.isFrozen(fast.ports));
const fast2 = createFastMessageEvent('x', { data: null, ports: 'not checked', bubbles: true });
print('fast unchecked', fast2.ports, fast2.bubbles);

// Keys that a program puts on the prototypes: node's option objects are literals, its listeners and events are
// written with `=`, and its symbols are reachable.
'use strict';
// (each class and the texts of the errors are loaded before a prototype changes)
new EventTarget().dispatchEvent(new CustomEvent('a'));
new AbortController().abort();
new MessageChannel().port1.close();
try { new Event(); } catch {}
const log = [];
const flush = (label) => { print(label, log.splice(0).join(' | ')); };
const tell = (e) => `${e.name} ${e.code} ${e.message}`;
const attempt = (f) => { try { return String(f()); } catch (e) { return tell(e); } };
const f = () => log.push('ran');
/** Runs `run` while `where[key]` is an accessor that says who asked. */
const watched = (label, where, key, value, run) => {
  Object.defineProperty(where, key, {
    configurable: true,
    get() { log.push(`get ${typeof this}`); return value; },
    set(v) { log.push(`set ${typeof v}`); Object.defineProperty(this, key, { value: v, writable: true, configurable: true, enumerable: true }); },
  });
  let r;
  try { r = attempt(run); } finally { delete where[key]; }
  flush(`${label} ${String(key)}: ${r}`);
};

const names = ['once', 'capture', 'passive', 'signal', 'weak', 'resistStopPropagation', 'isNodeStyleListener'];
for (const name of names) {
  watched('true', Object.prototype, name, undefined, () => new EventTarget().addEventListener('a', f, true));
  watched('null', Object.prototype, name, undefined, () => new EventTarget().addEventListener('a', f, null));
  watched('remove', Object.prototype, name, true, () => new EventTarget().removeEventListener('a', f, false));
}
watched('false', Object.prototype, 'signal', 'x', () => new EventTarget().addEventListener('a', f, false));
watched('once', Object.prototype, 'once', true, () => { const t = new EventTarget(); t.addEventListener('a', f, true); t.dispatchEvent(new Event('a')); return t.dispatchEvent(new Event('a')); });
for (const name of ['next', 'previous', 'listener', 'flags', 'callback', 'removed', 'size'])
  watched('listener', Object.prototype, name, 1, () => { const t = new EventTarget(); t.addEventListener('a', f); t.dispatchEvent(new Event('a')); t.removeEventListener('a', f); return t.dispatchEvent(new Event('a')); });
for (const name of ['bubbles', 'cancelable', 'composed', 'detail']) {
  watched('event', Object.prototype, name, 1, () => { const e = new Event('a', {}); return [e.bubbles, e.cancelable, e.composed]; });
  watched('custom', Object.prototype, name, 1, () => { const e = new CustomEvent('a', {}); return [e.bubbles, e.cancelable, e.composed, e.detail]; });
  watched('abort', Object.prototype, name, 1, () => { const c = new AbortController(); let seen; c.signal.onabort = (e) => { seen = [e.bubbles, e.cancelable, e.composed]; }; c.abort(1); return seen; });
}
for (const name of ['aborted', 'reason', 'transferable', 'composite']) {
  watched('abort', Object.prototype, name, undefined, () => AbortSignal.abort(1).aborted);
  watched('any', Object.prototype, name, undefined, () => AbortSignal.any([]).aborted);
  watched('controller', Object.prototype, name, undefined, () => new AbortController().signal.aborted);
}

const symbol = (o, text) => Object.getOwnPropertySymbols(o).find((s) => s.description === text);
const target = new EventTarget(), event = new CustomEvent('a'), source = new AbortController(), any = AbortSignal.any([source.signal]);
for (const text of ['kEvents', 'events.maxEventTargetListeners', 'events.maxEventTargetListenersWarned', 'kHandlers'])
  watched('target', Object.prototype, symbol(target, text), undefined, () => { const t = new EventTarget(); t.addEventListener('a', f); return Object.getOwnPropertySymbols(t).length; });
for (const text of ['type', 'kTarget', 'kIsBeingDispatched', 'kInPassiveListener', 'detail'])
  watched('event', CustomEvent.prototype, symbol(event, text), undefined, () => { const e = new CustomEvent('a', { detail: 1 }); return [e.type, e.detail, Object.getOwnPropertySymbols(e).length]; });
Object.defineProperty(CustomEvent.prototype, symbol(event, 'detail'), { value: 1, configurable: true });
print(attempt(() => new CustomEvent('a')));
delete CustomEvent.prototype[symbol(event, 'detail')];

// Setters that keep the value away from the object: each read and each write of node shows, in its order.
const muted = (label, places, run) => {
  for (const [where, key, value] of places)
    Object.defineProperty(where, key, { configurable: true, get() { log.push(`get ${String(key)}`); return value; }, set(v) { log.push(`set ${String(key)} ${typeof v}`); } });
  let r;
  try { r = attempt(run); } finally { for (const [where, key] of places) delete where[key]; }
  flush(`${label}: ${r}`);
};
const O = Object.prototype, S = AbortSignal.prototype, own = (text) => symbol(source.signal, text);
const names4 = ['aborted', 'reason', 'transferable', 'composite'].map((name) => [O, name]);
const state = ['kEvents', 'events.maxEventTargetListeners', 'kHandlers'].map((text) => [O, own(text)]);
const flags = ['kAborted', 'kReason', 'kComposite'].map((text) => [S, own(text), false]);
for (const [label, run] of [
  ['abort', () => AbortSignal.abort(1).aborted], ['any', () => AbortSignal.any([]).aborted], ['controller', () => new AbortController().signal.aborted],
  ['timeout', () => AbortSignal.timeout(1e6).aborted], ['reason', () => AbortSignal.abort(1).reason], ['throw', () => AbortSignal.abort(1).throwIfAborted()],
]) {
  muted(`${label} names`, [...names4, ...state], run);
  muted(`${label} state`, flags, run);
  muted(`${label} composite`, [[O, own('kComposite')]], run);
}
const steps = () => { const t = new EventTarget(); t.addEventListener('a', f); t.addEventListener('a', print); t.removeEventListener('a', print); t.dispatchEvent(new Event('a')); t.removeEventListener('a', f); return t.dispatchEvent(new Event('a')); };
for (const name of ['next', 'previous', 'listener', 'callback']) muted(name, [[O, name]], steps);
const last = { flags: 0, callback: f, listener: f, next: undefined, same: () => false };
muted('a listener of the program', [[O, 'next', last]], () => { const t = new EventTarget(); t.addEventListener('a', print); return t.dispatchEvent(new Event('a')); });

// Another value in the place of a Map, a Set or a WeakRef.
for (const v of [1, 'x', {}, null]) {
  const t = new EventTarget(), port = new MessageChannel().port1, c = new AbortController(), s = AbortSignal.any([c.signal]);
  t[symbol(target, 'kEvents')] = v;
  print('kEvents', attempt(() => t.dispatchEvent(new Event('a'))), attempt(() => t.addEventListener('a', f)), attempt(() => t.removeEventListener('a', f)));
  port[symbol(target, 'kEvents')] = v;
  print('port', attempt(() => port.listenerCount('a')), attempt(() => port.eventNames()), attempt(() => port.removeAllListeners('a') === port), attempt(() => port.removeAllListeners() === port));
  s[symbol(target, 'kHandlers')] = v;
  print('kHandlers', attempt(() => s.onabort), attempt(() => { s.onabort = f; }));
  s[symbol(any, 'kSourceSignals')] = v;
  print('kSourceSignals', attempt(() => s.aborted), attempt(() => s.addEventListener('abort', f)));
  c.signal[symbol(source.signal, 'kDependantSignals')] = v;
  print('kDependantSignals', attempt(() => AbortSignal.any([c.signal]).aborted), attempt(() => c.abort(2)));
}
// (a weak listener whose function a program holds in an object of its own)
const weak = new EventTarget();
weak.addEventListener('a', print);
const held = weak[symbol(target, 'kEvents')].get('a').next;
held.flags |= 16;
held.callback = { deref() { log.push('deref'); return f; } };
held.listener = { deref() { log.push('same'); return 5; } };
flush(`weak ${attempt(() => weak.dispatchEvent(new Event('a')))} ${attempt(() => weak.removeEventListener('a', f))}`);

// Node's own function as the value where node has a getter, and as the getter where node has a value: a read gives
// or calls it, so it is not the member that node put there.
const swapped = (where, key, change, run) => {
  const d = Object.getOwnPropertyDescriptor(where, key);
  Object.defineProperty(where, key, change(d));
  let r;
  try { r = attempt(run); } finally { Object.defineProperty(where, key, d); }
  flush(`${String(key)}: ${r}`);
};
for (const key of ['type', 'defaultPrevented'])
  swapped(Event.prototype, key, (d) => ({ value: d.get }), () => { const t = new EventTarget(); t.addEventListener('a', (e) => { log.push('ran'); e.preventDefault(); }); return t.dispatchEvent(new Event('a', { cancelable: true })); });
for (const where of [S, EventTarget.prototype]) {
  for (const text of ['kNewListener', 'kRemoveListener']) {
    const { signal } = new AbortController();
    signal.onabort = f;
    swapped(where, symbol(where, text), (d) => ({ get: d.value, set: undefined, configurable: true }), () => { signal.onabort = print; });
  }
}
const { signal } = new AbortController();
signal.onabort = f;
const wrapper = signal[symbol(target, 'kHandlers')].get('abort');
const self = () => { log.push('get'); return self; };
Object.defineProperty(wrapper, 'handler', { configurable: true, get: self, set(v) { log.push(`set ${v.name}`); } });
flush(`handler ${attempt(() => { signal.onabort = f; })}`);

// A getter of the options puts an accessor for a key of an event on the prototype. The fields that node had written
// before that getter are own properties of the event, and only the later ones call the setter.
const keys = ['type', 'kTarget', 'kIsBeingDispatched', 'kInPassiveListener', 'detail'];
const made = (label, text, make) => {
  const key = symbol(event, text);
  const put = () => Object.defineProperty(Event.prototype, key, { configurable: true, get() { return 'proto'; }, set(v) { log.push(`set ${typeof v}`); } });
  let e;
  try { e = attempt(() => { const e = make(put); return `${Reflect.ownKeys(e).map(String).join()} ${attempt(() => e.type)} ${attempt(() => e.detail)}`; }); } finally { delete Event.prototype[key]; }
  flush(`${label} ${text}: ${e}`);
};
class Named extends CustomEvent {}
for (const text of keys) {
  for (const name of ['bubbles', 'detail']) {
    for (const Class of [Event, CustomEvent, Named])
      made(`${Class.name} ${name}`, text, (put) => new Class('a', { get [name]() { log.push(name); put(); return 1; } }));
  }
  // (the read of the symbol kTrustEvent)
  made('Event trust', text, (put) => new Event('a', new Proxy({}, { get(t, k) { if (typeof k === 'symbol') { log.push('trust'); put(); } } })));
}
const constant = (e) => `${Reflect.ownKeys(e).map(String).join()} ${e.type}`;
for (const writable of [true, false]) {
  const key = symbol(event, 'type');
  flush(`${writable} ${attempt(() => constant(new CustomEvent('a', { get detail() { Object.defineProperty(Event.prototype, key, { configurable: true, writable, value: 'data' }); return 1; } })))}`);
  delete Event.prototype[key];
}

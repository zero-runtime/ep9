// stress-every: 300
// EventTarget step by step: the order of the getters and traps of addEventListener, removeEventListener and
// dispatchEvent, the members that a program or a subclass replaces, and what listeners do to the list while it runs.
'use strict';
const { getEventListeners, setMaxListeners, getMaxListeners } = require('events');
const show = (label, f) => {
  try {
    print(label, String(f()));
  } catch (e) {
    print(label, 'throws', e?.name, e?.code, e?.message);
  }
};
const log = [];
const flush = (label) => print(label, log.splice(0).join(' '));
const watch = (name, o) => new Proxy(o, {
  get(t, k, r) { log.push(`${name}.${String(k)}`); return Reflect.get(t, k, r === undefined ? t : t); },
  has(t, k) { log.push(`${String(k)} in ${name}`); return k in t; },
  set(t, k, v) { log.push(`${name}.${String(k)}=`); t[k] = v; return true; },
  getPrototypeOf(t) { log.push(`proto of ${name}`); return Reflect.getPrototypeOf(t); },
});

const names = (o) => Reflect.ownKeys(o).map(String).join();
const t = new EventTarget();
print(names(t), names(EventTarget), names(EventTarget.prototype));
print(Object.getOwnPropertySymbols(t).map((s) => String(t[s])).join());

// The options: each getter once, in this order.
const f = () => {};
t.addEventListener('a', f, watch('options', { once: 1, passive: 0 }));
flush('add');
t.removeEventListener('a', f, watch('options', {}));
flush('remove');
for (const o of [null, undefined, true, false, {}, { capture: 1 }, () => {}, []]) {
  t.addEventListener('b', f, o);
  print('options', typeof o, getEventListeners(t, 'b').length);
}
for (const o of [1, 'x', Symbol('s')]) show('bad options', () => t.addEventListener('b', f, o));
t.removeEventListener('b', f, true);
print(getEventListeners(t, 'b').length);
t.removeEventListener('b', f, { capture: true });
t.removeEventListener('b', f);
print(getEventListeners(t, 'b').length);

// The type and the listener.
const text = { toString() { log.push('type'); return 'c'; } };
t.addEventListener(text, { get handleEvent() { log.push('handleEvent'); return f; } });
flush('object listener');
print(getEventListeners(t, 'c').length);
show('symbol type', () => t.addEventListener(Symbol('s'), f));
show('symbol type', () => t.removeEventListener(Symbol('s'), f));
for (const l of [1, 'x', true, {}, Symbol('l')]) show('listener', () => t.addEventListener('d', l));
for (const l of [null, undefined, 1]) show('remove', () => t.removeEventListener('d', l));
show('one argument', () => t.addEventListener('d'));
show('one argument', () => t.removeEventListener('d'));
show('no argument', () => t.dispatchEvent());

// The receiver.
for (const v of [undefined, null, 1, {}, { constructor: EventTarget }, EventTarget.prototype, watch('target', new EventTarget())]) {
  show('receiver', () => EventTarget.prototype.addEventListener.call(v, 'x', f));
  flush(' ');
  show('dispatch', () => EventTarget.prototype.dispatchEvent.call(v, new Event('x')));
  flush(' ');
}
show('no new', () => EventTarget());

// The event.
for (const v of [undefined, null, 1, 'x', {}, Object.create(Event.prototype)]) show('event', () => t.dispatchEvent(v));
const loop = new Proxy({}, {});
Object.setPrototypeOf(loop, loop);
show('its own prototype', () => t.dispatchEvent(loop));
class Sub extends Event {
  get type() { log.push('type'); return super.type; }
  get defaultPrevented() { log.push('defaultPrevented'); return 'yes'; }
}
t.addEventListener('sub', (e) => { log.push(`listener ${e.constructor.name}`); });
print(t.dispatchEvent(new Sub('sub')));
flush('sub');
t.addEventListener('proxy', function(e) { log.push(`this ${this === t} ${e.eventPhase}`); });
print(t.dispatchEvent(watch('event', new CustomEvent('proxy'))));
flush('proxy');
Object.defineProperty(Event, Symbol.hasInstance, { value(v) { log.push('hasInstance'); return v?.like === 1; }, configurable: true });
show('not an event', () => t.dispatchEvent(new Event('x')));
show('like an event', () => t.dispatchEvent({ like: 1, type: 'like' }));
flush('hasInstance');
delete Event[Symbol.hasInstance];
print(t.dispatchEvent(new Event('x')));

// The list changes while it runs.
const u = new EventTarget();
const add = (name, o, then) => {
  const l = (e) => { log.push(name); then?.(e, l); };
  u.addEventListener('e', l, o);
  return l;
};
add('1', {}, (e, l) => { u.removeEventListener('e', l); add('late'); });
const second = add('2', { once: true }, () => { show('again', () => u.dispatchEvent(new Event('e'))); });
add('3', {}, () => { u.removeEventListener('e', fourth); });
const fourth = add('4');
add('5', { passive: true }, (e) => { e.preventDefault(); log.push(e.defaultPrevented); });
add('6', {}, (e) => { e.preventDefault(); log.push(e.defaultPrevented); });
print(u.dispatchEvent(new Event('e', { cancelable: true })));
flush('first');
print(u.dispatchEvent(new Event('e')));
flush('second');
print(second !== undefined, getEventListeners(u, 'e').length);
const v = new EventTarget();
v.addEventListener('e', (e) => { log.push('a'); e.stopImmediatePropagation(); });
v.addEventListener('e', () => { log.push('b'); });
v.dispatchEvent(new Event('e'));
flush('stopped');
const event = new Event('e');
show('the same event', () => { v.addEventListener('n', () => v.dispatchEvent(event)); v.dispatchEvent(event); return event.eventPhase; });
const same = new Event('again');
v.addEventListener('again', () => { show('in itself', () => v.dispatchEvent(same)); });
v.dispatchEvent(same);

// The members that the class calls by a symbol or by name.
const [create, added, removed, hybrid, weak] = ['[kCreateEvent]', '[kNewListener]', '[kRemoveListener]',
                                               '[nodejs.internal.kHybridDispatch]', '[kRemoveWeakListenerHelper]']
  .map((n) => Object.getOwnPropertySymbols(EventTarget.prototype).find((s) => EventTarget.prototype[s].name === n));
print([create, added, removed, hybrid, weak].map(String).join());
class Hooked extends EventTarget {
  [added](...a) { log.push(`added ${a.length} ${a.map((x) => typeof x === 'function' ? 'f' : String(x))}`); return super[added](...a); }
  [removed](...a) { log.push(`removed ${a.length} ${a.map((x) => typeof x === 'function' ? 'f' : String(x))}`); }
  [hybrid](...a) { log.push(`dispatch ${a.length} ${a[1]}`); return super[hybrid](...a); }
}
const h = new Hooked();
h.addEventListener('x', f, { once: true });
h.addEventListener('x', { handleEvent: f }, { capture: true, passive: true });
h.dispatchEvent(new Event('x'));
h.removeEventListener('x', f);
flush('hooks');
print(EventTarget.prototype[create].call(null, 5, 'made').detail, EventTarget.prototype[create].call(null, undefined, 'made').detail);
print(EventTarget.prototype[hybrid].call(new EventTarget(), 1, 'none'), String(EventTarget.prototype[hybrid].call(t, 1, 'sub')));
flush('direct');

// The state is in properties that a program can write.
const [events, max, warned] = Object.getOwnPropertySymbols(t);
const w = new EventTarget();
w[max] = 1;
print(getMaxListeners(w), w[warned]);
setMaxListeners(3, w);
print(getMaxListeners(w), w[warned], w[events]);
w.addEventListener('z', f);
const root = w[events].get('z');
print(names(root), names(root.next), root.next.constructor.name, root.next.callback === f, root.next.previous === root);
print(['once', 'capture', 'passive', 'isNodeStyleListener', 'weak', 'resistStopPropagation', 'removed'].map((k) => root.next[k]).join());
print(names(Object.getPrototypeOf(root.next)), root.next.same(f, false), root.next.same(f, true));
root.next.remove();
print(String(root.next), root.size);
class Holder extends EventTarget { get [events]() { return this.map; } set [events](m) { log.push(`events ${m?.size}`); this.map = m; } }
const holder = new Holder();
holder.addEventListener('x', () => log.push('held'));
holder.dispatchEvent(new Event('x'));
flush('accessor');
print(names(holder));

// A deep recursion is a RangeError, not a crash.
const deep = new EventTarget();
let depth = 0, error;
process.on('uncaughtException', (e) => { if (!(e instanceof RangeError)) print('uncaught', e); });
deep.addEventListener('d', () => { depth++; try { deep.dispatchEvent(new Event('d')); } catch (e) { error ??= e; } });
deep.dispatchEvent(new Event('d'));
print(depth > 100, error === undefined || error instanceof RangeError);

// An event of a subclass has the fields of an event, but `type` and `defaultPrevented` are read by their names.
new CustomEvent('first');
for (const make of [
  () => new (class extends Event { get type() { return 'outer'; } get defaultPrevented() { return true; } })('inner'),
  () => new (class extends CustomEvent { get type() { return 'outer'; } get defaultPrevented() { return true; } })('inner'),
  () => Object.defineProperties(new Event('inner'), { type: { value: 'outer' }, defaultPrevented: { value: true } }),
  () => Object.defineProperties(new CustomEvent('inner'), { type: { value: 'outer' }, defaultPrevented: { value: true } }),
  () => new (class extends Event { more = 1; })('inner'),
]) {
  const named = new EventTarget();
  for (const type of ['inner', 'outer']) named.addEventListener(type, (ev) => log.push(type, ev.type, ev.eventPhase, ev.target === named));
  print(named.dispatchEvent(make()));
  flush('names');
}

// The text of a warning keeps each unit of the type.
process.on('warning', (w) => print(w.name, JSON.stringify(w.message), JSON.stringify(w.type), w.count, Object.keys(w).join()));
for (const type of ['\ud800', 'x\udc00y', '\u{1f600}', '\xe9', '']) {
  const full = new EventTarget();
  setMaxListeners(1, full);
  for (let i = 0; i < 3; i++) full.addEventListener(type, () => i);
}
new EventTarget().addEventListener('\ud800', null);

// The listener of the weak helper is looked at only when the type has a list.
const helper = Object.getOwnPropertySymbols(EventTarget.prototype).find((s) => s.description === 'kRemoveWeakListenerHelper');
const held = new EventTarget();
show('no list', () => held[helper]('a', undefined));
held.addEventListener('a', f);
show('a list', () => held[helper]('a', undefined));
show('another listener', () => held[helper]('a', watch('listener', { capture: true })));
flush('weak');

// For the options `null` node takes a frozen empty object, so the new `capture` is undefined: no listener is the same as
// this one, and a second one is no duplicate. (The listener itself has `capture` false, so it can be removed.)
const twice = [[null, null], [undefined, null], [null, undefined], [{}, null], [null, false], [true, null], [null, true]];
const shown = (o) => o === undefined ? 'none' : JSON.stringify(o);
for (const [one, two] of twice) {
  for (const [name, make] of [
    ['target', () => { const x = new EventTarget(); return [x, 'n', () => x.dispatchEvent(new Event('n'))]; }],
    ['signal', () => { const c = new AbortController(); return [c.signal, 'abort', () => c.abort()]; }],
    ['followed', () => { const c = new AbortController(); return [AbortSignal.any([c.signal]), 'abort', () => c.abort()]; }],
  ]) {
    const counts = [];
    for (const gone of [[], [undefined], [null], [true], [null, null], [null, null, null]]) {
      const [x, type, run] = make();
      let n = 0;
      const l = () => { n++; };
      x.addEventListener(type, l, one);
      x.addEventListener(type, l, two);
      for (const o of gone) x.removeEventListener(type, l, o);
      const { length } = getEventListeners(x, type);
      run();
      counts.push(`${length}:${n}`);
    }
    print(name, shown(one), shown(two), counts.join());
  }
}
const nulls = new Hooked();
nulls.addEventListener('x', f, null);
nulls.addEventListener('x', f, null);
nulls.addEventListener('x', f);
nulls.removeEventListener('x', f, null);
flush('null');
const kept = nulls[events].get('x').next;
print(kept.capture, kept.flags, [undefined, null, false, 0, true].map((c) => kept.same(f, c)).join(), kept.same(f));

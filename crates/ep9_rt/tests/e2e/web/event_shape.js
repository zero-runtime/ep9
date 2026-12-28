// The classes Event and CustomEvent: what an event is made of, each way out of the short path (a subclass, an
// object with one property more, a frozen one, an object that inherits from an event, a prototype that has a key of
// an event), the order in which the options are read, and the errors of a wrong receiver.
'use strict';
const show = (label, f) => {
  try {
    const v = f();
    print(label, typeof v === 'object' && v !== null ? v.constructor?.name : String(v));
  } catch (e) {
    print(label, 'throws', e?.name, e?.code, e?.message);
  }
};
const keysOf = (o) => Reflect.ownKeys(o).map((k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  const v = 'value' in d ? (typeof d.value === 'function' ? `fn ${d.value.name} ${d.value.length}` : String(d.value)) :
    `get ${d.get?.name} set ${d.set?.name}`;
  return `${String(k)}: ${v} ${+!!d.writable}${+d.enumerable}${+d.configurable}`;
}).join('\n  ');

const e = new Event('a', { cancelable: true });
print(keysOf(e));
print(keysOf(new CustomEvent('b', { detail: 5 })));
print(keysOf(Event));
print(keysOf(Event.prototype));
print(keysOf(CustomEvent));
print(keysOf(CustomEvent.prototype));
print(Object.prototype.toString.call(e), Object.prototype.toString.call(new CustomEvent('b')));

const members = (o) => ['type', 'target', 'currentTarget', 'srcElement', 'cancelable', 'defaultPrevented', 'returnValue',
                        'bubbles', 'composed', 'eventPhase', 'cancelBubble', 'isTrusted'].map((k) => String(o[k])).join(' ');
print(members(e), typeof e.timeStamp, e.composedPath().length);
e.preventDefault();
e.stopPropagation();
print(members(e));
e.returnValue = true;
e.cancelBubble = false;
print(members(e));

// One property more, a frozen event, a subclass: the same answers by the long path.
const more = new Event('more', { bubbles: true, cancelable: true });
more.extra = 1;
more.preventDefault();
more.cancelBubble = true;
print(members(more), more.extra);
const frozen = Object.freeze(new Event('frozen', { cancelable: true }));
show('prevent on a frozen event', () => { frozen.preventDefault(); return frozen.defaultPrevented; });
show('init of a frozen event', () => { frozen.initEvent('x'); return frozen.type; });
show('stop of a frozen event', () => { frozen.stopImmediatePropagation(); return frozen.cancelBubble; });
class Sub extends Event {
  constructor(type, options) { super(type, options); this.own = type; }
  get type() { return `sub ${super.type}`; }
}
print(members(new Sub('s', { composed: true })), keysOf(new Sub('s')));
const other = Reflect.construct(Event, ['r'], class Other { static x = 1; });
print(Object.getPrototypeOf(other).constructor.name, other.type, Object.getOwnPropertyDescriptor(Event.prototype, 'type').get.call(other));

// initEvent has no check of its receiver but the private fields.
const init = new Event('first', { bubbles: true });
init.initEvent('second', false, 1);
print(members(init));
init.initEvent({ toString: () => 'text' });
print(members(init));
show('init with no type', () => init.initEvent());

// An object that inherits from an event passes the check and has no private field.
const child = Object.create(new Event('child', { cancelable: true }));
for (const k of ['type', 'target', 'eventPhase', 'cancelable', 'bubbles', 'composed', 'defaultPrevented', 'returnValue',
                 'cancelBubble', 'timeStamp', 'isTrusted'])
  show(`child.${k}`, () => child[k]);
for (const k of ['preventDefault', 'stopPropagation', 'stopImmediatePropagation', 'composedPath', 'initEvent'])
  show(`child.${k}()`, () => child[k]('t'));
show('child.returnValue = false', () => { child.returnValue = false; });
show('child.cancelBubble = true', () => { child.cancelBubble = true; });
show('child.cancelBubble = false', () => { child.cancelBubble = false; });

// Other receivers.
for (const k of ['type', 'timeStamp', 'isTrusted', 'cancelable', 'target']) {
  const { get } = Object.getOwnPropertyDescriptor(k === 'isTrusted' ? e : Event.prototype, k) ??
    Object.getOwnPropertyDescriptor(Event.prototype, k);
  for (const v of [undefined, null, 1, {}, Event.prototype, new Proxy(e, {})]) show(`get ${k}`, () => get.call(v));
}
const { get: detail } = Object.getOwnPropertyDescriptor(CustomEvent.prototype, 'detail');
for (const v of [undefined, {}, e, new CustomEvent('x'), new CustomEvent('x', { detail: undefined }), new CustomEvent('x', { detail: 0 })])
  show('get detail', () => detail.call(v));

// The order of the reads.
const log = [];
const watch = (o) => new Proxy(o, { get(t, k) { log.push(String(k)); return t[k]; }, has(t, k) { log.push(`has ${String(k)}`); return k in t; } });
new Event({ toString() { log.push('type'); return 't'; } }, watch({ bubbles: 1 }));
print(log.splice(0).join());
new CustomEvent({ toString() { log.push('type'); return 't'; } }, watch({ detail: 1 }));
print(log.splice(0).join());

// The arguments.
show('no type', () => new Event());
show('no new', () => Event('x'));
show('no new', () => CustomEvent('x'));
show('custom with no type', () => new CustomEvent());
show('symbol', () => new Event(Symbol('s')));
for (const o of [null, undefined, 1, 'x', true, [], () => {}, new Date(0)]) show('options', () => new Event('x', o).type);
for (const o of [null, undefined, 1, [], () => {}]) show('custom options', () => new CustomEvent('x', o).detail);

// A program finds the symbols: a prototype with one of them, and a write of one.
const [type, target, dispatched, passive] = Object.getOwnPropertySymbols(new Event('x'));
const seen = [];
class Watched extends Event {
  set [target](v) { seen.push(`target ${v}`); }
  get [target]() { return 'mine'; }
}
print(new Watched('w').target, seen.join(), keysOf(new Watched('w')));
Object.defineProperty(Event.prototype, passive, { set(v) { seen.push(`passive ${v}`); }, configurable: true });
print(Object.getOwnPropertySymbols(new Event('x')).length, seen.pop());
print(Object.getOwnPropertySymbols(new CustomEvent('x')).length, seen.pop());
delete Event.prototype[passive];
const written = new Event('x');
written[type] = 5;
show('a type that is no string', () => written.type);
written[type] = 'again';
show('a type that is a string', () => written.type);
written[dispatched] = true;
written[target] = 'somebody';
print(written.eventPhase, written.currentTarget, written.composedPath().join(), written.target);
written.initEvent('nothing');
print(written.type);

// Literals of the library inherit from Object.prototype.
Object.prototype.bubbles = true;
print(new Event('x').bubbles, new Event('x', {}).bubbles, new Event('x', { __proto__: null }).bubbles);
delete Object.prototype.bubbles;

// The parent of CustomEvent can change.
Object.setPrototypeOf(CustomEvent, class { constructor(...a) { this.got = a.length; } });
const strange = new CustomEvent('x', { detail: 7 });
print(strange.got, keysOf(strange));
Object.setPrototypeOf(CustomEvent, Event);
print(new CustomEvent('x', { detail: 7 }).detail);

const stop = new Event('x');
stop.stopPropagation = () => { print('replaced'); };
stop.stopImmediatePropagation();
print(stop.cancelBubble);

// The getters and methods of an event of a subclass with properties of its own, before and after a write to the event.
class Grown extends Event { constructor(kind, options, data) { super(kind, options); this.data = data; } }
class GrownCustom extends CustomEvent { constructor(kind, options) { super(kind, options); this.data = 1; } }
for (const g of [new Grown('g', { cancelable: true, composed: true }, 1), new GrownCustom('g', { cancelable: true, detail: 'd' })]) {
  const read = () => print(members(g), g.detail, typeof g.timeStamp, g.composedPath().length);
  read();
  g.stopPropagation();
  g.preventDefault();
  read();
  g[target] = 'somebody';
  g[dispatched] = true;
  read();
  g[type] = 5;
  show('type', () => g.type);
  show('target', () => g.target);
  show('detail', () => g.detail);
  delete g[type];
  show('type', () => g.type);
}

// The options must be no array, and IsArray looks through a Proxy, before anything else.
const gone = (o) => { const { proxy, revoke } = Proxy.revocable(o, {}); revoke(); return proxy; };
for (const [label, options] of [
  ['an array', []], ['a proxy of an array', new Proxy([], {})], ['a proxy of a proxy', new Proxy(new Proxy([], {}), {})],
  ['a proxy of an object', new Proxy({ bubbles: true }, {})], ['a revoked one', gone({})], ['a revoked function', gone(f => f)],
]) {
  show(label, () => new Event('x', options).bubbles);
  show(label, () => new CustomEvent('x', options).bubbles);
}

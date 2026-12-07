// Event and CustomEvent (map M4 W6 piece P2 EVT): defaults, options, the flags, the statics and
// the property forms of node's lib/internal/event_target.js.
const ev = new Event('foo');
print(ev.type, ev.cancelable, ev.defaultPrevented, typeof ev.timeStamp, ev.timeStamp >= 0);
print(ev.bubbles, ev.composed, ev.isTrusted, ev.eventPhase, ev.cancelBubble, ev.returnValue);
print(ev.target, ev.currentTarget, ev.srcElement, ev.composedPath().length);
ev.preventDefault();
print('not cancelable', ev.defaultPrevented, ev.returnValue);

const c = new Event('bar', { cancelable: true, bubbles: 1, composed: 'yes' });
print(c.cancelable, c.bubbles, c.composed);
c.preventDefault();
print('cancelable', c.defaultPrevented, c.returnValue);
const r = new Event('r', { cancelable: true });
r.returnValue = false;
print('returnValue false', r.defaultPrevented);
r.returnValue = true;
print('returnValue true keeps', r.defaultPrevented);

const s = new Event('s');
s.cancelBubble = 0;
print('cancelBubble 0', s.cancelBubble);
s.cancelBubble = 'x';
print('cancelBubble x', s.cancelBubble);
s.cancelBubble = false;
print('cancelBubble stays', s.cancelBubble);
const s2 = new Event('s2');
s2.stopImmediatePropagation();
print('stopImmediatePropagation', s2.cancelBubble);

const i = new Event('i');
i.initEvent('j', true, true);
print('initEvent', i.type, i.bubbles, i.cancelable);
print('coerce', new Event(1).type, new Event(false).type, new Event({}).type, new Event(null).type, new Event(undefined).type);
print('extra args', new Event('foo', {}, {}).type, new Event('', null).type === '', new Event('', undefined).type === '');

print('statics', Event.NONE, Event.CAPTURING_PHASE, Event.AT_TARGET, Event.BUBBLING_PHASE, Event.length);
const d = Object.getOwnPropertyDescriptor(Event, 'AT_TARGET');
print('static desc', d.writable, d.enumerable, d.configurable);
print('tags', String(ev), Object.prototype.toString.call(new CustomEvent('x')), Event.prototype[Symbol.toStringTag]);
print('proto keys', Object.keys(Event.prototype).join(','));
print('own keys', Object.keys(ev).length, Object.getOwnPropertyNames(ev).length);
const t = Object.getOwnPropertyDescriptor(Event.prototype, 'isTrusted');
print('isTrusted desc', typeof t.get, t.set, t.enumerable, t.configurable, t.get.name);
for (const v of [undefined, null, 1, 'foo', Symbol('foo'), {}, () => {}, { __proto__: Event.prototype }, new Event('x'), new CustomEvent('y')]) {
  print('isTrusted of', typeof v, t.get.call(v));
}
const td = Object.getOwnPropertyDescriptor(Event.prototype, 'type');
print('type desc', typeof td.get, td.set, td.enumerable, td.configurable);

const ce = new CustomEvent('ce');
print('custom default', ce.detail, ce instanceof Event, Object.getPrototypeOf(CustomEvent) === Event);
const ce2 = new CustomEvent('ce2', { detail: { a: 1 }, cancelable: true });
print('custom detail', ce2.detail.a, ce2.cancelable, CustomEvent.length);
print('custom undefined detail', new CustomEvent('x', { detail: undefined }).detail);
print('custom keys', Object.keys(CustomEvent.prototype).join(','));

class Sub extends Event {
  constructor(type) {
    super(type);
    this.extra = 1;
  }
}
const sub = new Sub('sub');
print('subclass', sub.type, sub.extra, sub instanceof Event, sub.constructor.name);
for (const name of ['type', 'target', 'defaultPrevented', 'cancelBubble']) {
  try {
    print(Reflect.get(Event.prototype, name));
  } catch (e) {
    print('brand', name, e.name, e.code, e.message);
  }
}
try {
  Event.prototype.preventDefault.call({});
} catch (e) {
  print('brand call', e.code, e.message);
}
try {
  Object.getOwnPropertyDescriptor(CustomEvent.prototype, 'detail').get.call(new Event('x'));
} catch (e) {
  print('brand detail', e.code, e.message);
}

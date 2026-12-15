// EventTarget listeners (map M4 W6 piece P2 EVT): order, duplicates, capture as part of the key,
// once, passive, handleEvent objects, removal and adds during dispatch, stopImmediatePropagation,
// target and currentTarget, the return value of dispatchEvent.
const { listenerCount } = require('events');
const t = new EventTarget();
const log = [];
const a = (e) => log.push(`a:${e.type}:${e.eventPhase}`);
const b = function (e) {
  log.push(`b:${this === t}:${e.currentTarget === t}:${e.target === t}`);
};
t.addEventListener('x', a);
t.addEventListener('x', b);
t.addEventListener('x', a);
t.addEventListener('x', a, false);
t.addEventListener('x', a, { capture: true });
print('count', listenerCount(t, 'x'));
// node 24 and 26 end the dispatch flag of the event after the first listener that is called:
// the later listeners see currentTarget null and eventPhase 0.
print('dispatch', t.dispatchEvent(new Event('x')));
print(log.join(' '));
log.length = 0;
t.removeEventListener('x', a, { capture: true });
print('count after capture remove', listenerCount(t, 'x'));
t.removeEventListener('x', a, { capture: false });
t.dispatchEvent(new Event('x'));
print(log.join(' '));
log.length = 0;

// once
const o = new EventTarget();
let n = 0;
o.addEventListener('y', () => n++, { once: true });
o.dispatchEvent(new Event('y'));
o.dispatchEvent(new Event('y'));
print('once', n, listenerCount(o, 'y'));
// once with recursion: the listener is gone before it runs
let depth = 0;
o.addEventListener('r', () => {
  depth++;
  o.dispatchEvent(new Event('r'));
}, { once: true });
o.dispatchEvent(new Event('r'));
print('once recursion', depth);

// passive: preventDefault has no effect inside
const p = new EventTarget();
p.addEventListener('z', (e) => {
  e.preventDefault();
  log.push(`passive:${e.defaultPrevented}`);
}, { passive: true });
p.addEventListener('z', (e) => {
  e.preventDefault();
  log.push(`active:${e.defaultPrevented}`);
});
print('passive dispatch', p.dispatchEvent(new Event('z', { cancelable: true })));
print(log.join(' '));
log.length = 0;

// handleEvent objects: read at dispatch time, `this` is the object
const h = new EventTarget();
const obj = {};
h.addEventListener('h', obj);
obj.handleEvent = function (e) {
  log.push(`handleEvent:${this === obj}:${e.type}`);
};
h.dispatchEvent(new Event('h'));
const obj2 = { handleEvent: () => log.push('first') };
h.addEventListener('h2', obj2);
obj2.handleEvent = () => log.push('second');
h.dispatchEvent(new Event('h2'));
const obj3 = {};
h.addEventListener('h3', obj3);
h.dispatchEvent(new Event('h3'));
const fnWithHandle = () => log.push('function wins');
fnWithHandle.handleEvent = () => log.push('not this');
h.addEventListener('h4', fnWithHandle);
h.dispatchEvent(new Event('h4'));
Promise.resolve().then(() => {
  print('handleEvent runs inside the dispatch:', log.join(' '));
  log.length = 0;
});

// removal during dispatch
const rm = new EventTarget();
const later = () => log.push('later');
rm.addEventListener('q', () => {
  log.push('first');
  rm.removeEventListener('q', later);
});
rm.addEventListener('q', later);
rm.dispatchEvent(new Event('q'));
const self = () => {
  log.push('self');
  rm.removeEventListener('s', self);
};
rm.addEventListener('s', self);
rm.addEventListener('s', () => log.push('after self'));
rm.dispatchEvent(new Event('s'));
rm.dispatchEvent(new Event('s'));
print('removal', log.join(' '));
log.length = 0;

// adds during dispatch: the new listener is reached when the one that adds it is not the last
const ad = new EventTarget();
ad.addEventListener('w', () => {
  log.push('one');
  ad.addEventListener('w', () => log.push('added by one'));
});
ad.addEventListener('w', () => log.push('two'));
ad.dispatchEvent(new Event('w'));
const ad2 = new EventTarget();
ad2.addEventListener('w', () => {
  log.push('only');
  ad2.addEventListener('w', () => log.push('added by only'));
});
ad2.dispatchEvent(new Event('w'));
print('adds', log.join(' '));
log.length = 0;

// stopImmediatePropagation and stopPropagation
const st = new EventTarget();
st.addEventListener('v', (e) => {
  log.push('v1');
  e.stopPropagation();
});
st.addEventListener('v', (e) => {
  log.push('v2');
  e.stopImmediatePropagation();
});
st.addEventListener('v', () => log.push('v3'));
st.dispatchEvent(new Event('v'));
const pre = new Event('v');
pre.stopImmediatePropagation();
st.dispatchEvent(pre);
print('stop', log.join(' '));
log.length = 0;

// target, currentTarget, composedPath and eventPhase during and after dispatch; one event,
// two targets
const e1 = new EventTarget();
const e2 = new EventTarget();
const ev = new Event('foo');
e1.addEventListener('foo', (e) => print('in e1', e.target === e1, e.currentTarget === e1, e.composedPath()[0] === e1, e.eventPhase));
e1.dispatchEvent(ev);
print('after e1', ev.target === e1, ev.currentTarget, ev.composedPath().length, ev.eventPhase);
e2.dispatchEvent(ev);
print('after e2 (no listener)', ev.target === e2);

// dispatchEvent result and a recursion error
const c = new EventTarget();
c.addEventListener('c', (e) => e.preventDefault());
print('cancelable result', c.dispatchEvent(new Event('c', { cancelable: true })), c.dispatchEvent(new Event('c')));
const rec = new Event('rec');
c.addEventListener('rec', (e) => {
  try {
    e2.dispatchEvent(e);
  } catch (err) {
    print('recursion', err.name, err.code, err.message, String(err));
  }
});
c.dispatchEvent(rec);

// dispatch with this = another target, and names that are Object.prototype keys
print('other this', EventTarget.prototype.dispatchEvent.call(e2, new Event('foo')));
for (const name of ['toString', '__proto__', 'constructor']) {
  const nt = new EventTarget();
  nt.addEventListener(name, (e) => log.push(e.type));
  nt.dispatchEvent(new Event(name));
}
print('names', log.join(' '));
log.length = 0;

// a listener of a subclass target; options null and a boolean
class Sub extends EventTarget {}
const sub = new Sub();
sub.addEventListener('k', () => log.push('sub'), null);
sub.addEventListener('k', () => log.push('bool'), true);
sub.dispatchEvent(new Event('k'));
print('sub', log.join(' '), sub instanceof EventTarget, String(sub));
log.length = 0;

// a listener with a signal: an object with `aborted` and addEventListener (AbortSignal comes in
// map M4 W7). An aborted signal adds nothing; its abort event removes the listener.
const sig = new EventTarget();
sig.aborted = false;
const sg = new EventTarget();
sg.addEventListener('g', () => log.push('g'), { signal: sig });
sg.addEventListener('g', () => log.push('g capture'), { signal: sig, capture: true });
sg.dispatchEvent(new Event('g'));
sig.dispatchEvent(new Event('abort'));
sg.dispatchEvent(new Event('g'));
print('signal', log.join(' '), listenerCount(sg, 'g'), listenerCount(sig, 'abort'));
sg.addEventListener('g', () => log.push('never'), { signal: { aborted: true } });
print('aborted signal', listenerCount(sg, 'g'));

// options getters run before the listener check, in node's order
const order = [];
const opts = {};
for (const k of ['once', 'capture', 'passive', 'signal']) {
  Object.defineProperty(opts, k, { get() { order.push(k); return undefined; } });
}
sg.addEventListener('g2', null, opts);
print('option reads', order.join(','));

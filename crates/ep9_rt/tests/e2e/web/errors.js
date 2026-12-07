// The error codes and texts of EventTarget, Event, CustomEvent, MessageEvent and the events
// links (map M4 W6 piece P2 EVT): ERR_INVALID_ARG_TYPE (node's determineSpecificType),
// ERR_INVALID_THIS, ERR_MISSING_ARGS, ERR_OUT_OF_RANGE, the webidl texts; node's error form
// (an own `code`, toString with the code, `constructor` gives the base class).
const t = new EventTarget();
// Each line: name, code, message, toString, own enumerable keys, `constructor` is TypeError,
// the prototype is TypeError.prototype (node's NodeError has its own prototype).
function show(f) {
  try {
    f();
    print('no throw');
  } catch (e) {
    const keys = Object.keys(e).join(',');
    print(e.name, e.code, e.message, String(e), keys, e.constructor === TypeError,
      Object.getPrototypeOf(e) === TypeError.prototype);
  }
}
show(() => t.dispatchEvent(1));
show(() => t.dispatchEvent({}));
show(() => t.dispatchEvent('a'.repeat(40)));
show(() => t.dispatchEvent("it's"));
show(() => t.dispatchEvent(Object.create(null)));
show(() => t.dispatchEvent(Symbol('s')));
show(() => t.dispatchEvent(1n));
show(() => t.dispatchEvent(-0));
show(() => t.dispatchEvent(function foo() {}));
show(() => t.dispatchEvent(class {}));
show(() => t.dispatchEvent([]));
show(() => t.dispatchEvent());
show(() => t.addEventListener('x'));
show(() => t.addEventListener());
show(() => t.addEventListener('x', 1));
show(() => t.addEventListener(Symbol(), () => {}));
show(() => EventTarget.prototype.addEventListener.call({}, 'x', () => {}));
show(() => new Event());
show(() => new Event('x', 1));
show(() => new Event('x', null));
show(() => new Event('x', []));
show(() => Event.prototype.type);
show(() => new CustomEvent());
show(() => CustomEvent.prototype.detail);
show(() => new MessageEvent());
show(() => new MessageEvent(Symbol()));
show(() => new MessageEvent('x', 5));
show(() => new MessageEvent('x', { ports: 5 }));
show(() => new MessageEvent('x', { ports: [1] }));
show(() => new MessageEvent('x', { source: {} }));
show(() => new MessageEvent('x', { source: 'x' }));
show(() => MessageEvent.prototype.data);
show(() => t.addEventListener('y', () => {}, { signal: 1 }));
show(() => t.addEventListener('y', () => {}, 5));
show(() => require('events').setMaxListeners(-1, t));
show(() => require('events').setMaxListeners('a', t));
show(() => require('events').setMaxListeners(1, {}));
show(() => require('events').getMaxListeners({}));
show(() => require('events').getEventListeners({}));

// stress-every: 7
// node:events with functions, classes and lists of another vm context, and the same steps in a worker.
const vm = require('vm');
const { Worker, isMainThread, parentPort } = require('worker_threads');
const EventEmitter = require('events');
const out = [];
const say = (name, ...v) => out.push([name, ...v].map(String).join(' '));
const tried = (f) => { try { return f(); } catch (e) { return `${e.name} ${e.code} ${e instanceof Error} ${e.message.split('\n')[0]}`; } };

const context = vm.createContext({ EventEmitter, seen: [] });
const other = vm.runInContext(`({
  Object, Array, Function, TypeError, Promise,
  listener(...a) { seen.push([this instanceof EventEmitter, ...a].join()); },
  Sub: class Sub extends EventEmitter { constructor(o) { super(o); this.own = 1; } },
  Old: function Old() { EventEmitter.call(this); },
  bare: function() {},
  seen, make: () => new EventEmitter(),
})`, context);
const seen = () => { const s = other.seen.join('|'); other.seen.length = 0; return s; };

// An emitter of here with a listener of there: `apply` of the listener is the one of its own context.
for (let i = 0; i < 3; i++) {
  const e = new EventEmitter();
  e.on('a', other.listener).once('a', other.listener).on('a', () => {});
  say('emit', e.emit('a', 1, i), e.emit('a', 2), seen(), e.listenerCount('a', other.listener));
  e.off('a', other.listener);
  say('off', e.listenerCount('a'), e.rawListeners('a') instanceof Array);
  const wrapped = e.once('b', other.listener).rawListeners('b')[0];
  say('wrapper', Object.getPrototypeOf(wrapped) === Function.prototype, wrapped.listener === other.listener, wrapped.name);
}
const { apply } = other.Function.prototype;
other.Function.prototype.apply = function(...a) { other.seen.push('apply of there'); return Reflect.apply(this, ...a); };
const watched = new EventEmitter().on('a', other.listener);
say('apply replaced there', watched.emit('a', 1), seen());
delete other.Function.prototype.apply;
say('no apply there', tried(() => watched.emit('a', 1)), seen());
other.Function.prototype.apply = apply;
say('apply again', watched.emit('a', 1), seen());

// Classes and receivers of there.
const sub = new other.Sub();
say('class', sub instanceof EventEmitter, sub instanceof other.Object, Object.keys(sub), sub.own, sub.emit('x'));
other.Old.prototype = Object.create(EventEmitter.prototype);
const old = new other.Old();
say('function form', Object.keys(old), Object.getPrototypeOf(old) === other.Old.prototype, old.on('a', () => say('ran')).emit('a'));
other.bare.prototype = 1;
const made = Reflect.construct(EventEmitter, [], other.bare);
say('no prototype', Object.getPrototypeOf(made) === other.Object.prototype, Object.keys(made));
say('made there', other.make() instanceof EventEmitter, Object.getPrototypeOf(other.make()._events));

// The errors, arrays and promises are those of here.
say('error', tried(() => vm.runInContext('new EventEmitter().on("a", 1)', context)));
say('error there', vm.runInContext('try { new EventEmitter().on("a", 1) } catch (e) { e instanceof TypeError }', context));
const unhandled = vm.runInContext('new Error("of there")', context);
say('unhandled', tried(() => new EventEmitter().emit('error', unhandled)));
const e = new EventEmitter();
e.on('a', other.listener).on('b', other.listener);
say('arrays', e.eventNames() instanceof Array, e.listeners('a') instanceof Array);
// A list of there in the place of a list of here.
e._events.a = vm.runInContext('[(...a) => seen.push("one " + a), (...a) => seen.push("two " + a)]', context);
say('list of there', e.emit('a', 5), seen(), e.listenerCount('a'), e.listeners('a') instanceof Array);
say('promise', EventEmitter.once(e, 'c') instanceof Promise, vm.runInContext('EventEmitter.once(new EventEmitter(), "c") instanceof Promise', context));
const rejecting = new EventEmitter({ captureRejections: true });
rejecting.on('a', vm.runInContext('async () => { throw new Error("late") }', context));
rejecting.on('error', (error) => {
  say('captured', error.message, error instanceof Error);
  if (!isMainThread) return parentPort.postMessage(out);
  new Worker(__filename).on('message', (inside) => {
    console.log(out.join('\n'));
    console.log('the same in a worker', inside.join('\n') === out.join('\n'));
  });
});
rejecting.emit('a');

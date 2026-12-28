// The functions that node:events gives to code of a program: a `function` of node has a `prototype` of its own and runs
// with `new`, an arrow has neither. An emitter, a signal, a `then` and `process.nextTick` of the program get them here.
'use strict';

const EventEmitter = require('events');

const kind = (f) => {
  const d = Object.getOwnPropertyDescriptor(f, 'prototype');
  const flags = d ? `${d.writable ? 'w' : '-'}${d.enumerable ? 'e' : '-'}${d.configurable ? 'c' : '-'}` : '';
  return `${JSON.stringify(f.name)}/${f.length} ${Reflect.ownKeys(f).join()} ${flags} ` +
    `${d ? d.value.constructor === f && Reflect.ownKeys(d.value).join() : ''}`;
};
function made(f, ...args) {
  try {
    const o = new f(...args);
    return `${o === null ? null : typeof o} ${Object.getPrototypeOf(o) === f.prototype} ${o instanceof Promise}`;
  } catch (e) {
    return `${e.name} ${e.message}`;
  }
}
function subclass(f, ...args) {
  class Sub {}
  try {
    return Object.getPrototypeOf(Reflect.construct(f, args, Sub)) === Sub.prototype;
  } catch (e) {
    return `${e.name} ${e.message}`;
  }
}

/** An emitter or a signal that keeps what it gets. */
function keeper(names, seen) {
  const o = names.includes('addEventListener') ? Object.setPrototypeOf({ aborted: false, reason: 'why' }, AbortSignal.prototype) : {};
  for (const name of names) {
    Object.defineProperty(o, name, { value: (n, f) => { seen.push([`${name} ${String(n)}`, f]); return o; } });
  }
  return o;
}
const show = (title, seen) => { for (const [at, f] of seen) console.log(`${title}, ${at}: ${kind(f)}`); };

// events.on
{
  const seen = [];
  const signal = keeper(['addEventListener', 'removeEventListener'], seen);
  const it = EventEmitter.on(keeper(['on', 'removeListener'], seen), 'x', { close: ['c', 'd'], signal });
  show('on', seen);
  const [list, error, close, , abort] = seen.map(([, f]) => f);
  console.log('new list', made(list, 1, 2), subclass(list, 3), it[Symbol.for('nodejs.watermarkData')].size);
  console.log('new close', made(close), subclass(close));
  console.log('new error', made(error, new Error('one')), subclass(error, new Error('two')));
  console.log('new abort', made(abort), subclass(abort));
  console.log('the same for each name', seen[2][1] === seen[3][1], seen.length);
}
{
  const seen = [];
  EventEmitter.on(keeper(['on', 'removeListener'], seen), 'x');
  EventEmitter.on(keeper(['on', 'removeListener'], seen), 'error');
  show('on with no options', seen);
  console.log('its own', seen[0][1] !== seen[2][1], seen[0][1].prototype !== seen[2][1].prototype);
  seen[0][1].prototype = null;
  console.log('prototype null', Object.getPrototypeOf(new seen[0][1]()) === Object.prototype);
}

// events.once
{
  const seen = [];
  const signal = keeper(['addEventListener', 'removeEventListener'], seen);
  EventEmitter.once(keeper(['on', 'once', 'removeListener'], seen), 'x', { signal }).catch((e) => console.log(e.code, e.cause));
  show('once', seen);
  const abort = seen.at(-1)[1];
  console.log('new abort', made(abort), subclass(abort));
  console.log('new resolver', made(seen[0][1]));
}

// captureRejections
{
  const seen = [];
  const e = new EventEmitter({ captureRejections: true });
  e.on('a', () => ({ then(...args) { seen.push([`then ${args[0]}`, args[1]]); } }));
  e.emit('a', 1, 2);
  e.emit('a', 3);
  show('rejection', seen);
  const old = process.nextTick;
  const ticks = [];
  process.nextTick = (f, ...args) => { ticks.push([`nextTick ${args.length} ${args[2]} ${args[3]}`, f]); };
  console.log('new reaction', made(seen[0][1], 'x'), subclass(seen[1][1], 'y'));
  process.nextTick = old;
  show('rejection', ticks);
  console.log('one for all', ticks[0][1] === ticks[1][1], ticks.length);

  // `ee[kRejection](err, type, ...args)`: the iterator is the one of the program.
  const own = {
    [EventEmitter.captureRejectionSymbol](...args) { got.push(args.join()); },
  };
  const got = [];
  const args = [1, 2];
  ticks[0][1](own, 'err', 'type', args);
  const { iterator } = Symbol;
  const was = Array.prototype[iterator];
  Array.prototype[iterator] = function* () { yield 'mine'; yield* was.call(this); };
  const f = ticks[0][1];
  f(own, 'err', 'type', args);
  Array.prototype[iterator] = was;
  console.log('rejection arguments', got.join(' | '));
  console.log('new', made(f, own, 'err', 'type', args));
}

// `this.emit(errorMonitor, ...args)`: the arguments first, then the check of `emit`.
{
  const log = [];
  const e = new EventEmitter();
  e.on(EventEmitter.errorMonitor, () => {});
  const { emit } = e;
  e.emit = 5;
  const was = Array.prototype[Symbol.iterator];
  Array.prototype[Symbol.iterator] = function() { log.push('iterator'); return was.call(this); };
  try {
    emit.call(e, 'error', 1);
  } catch (x) {
    log.push(`${x.name}: ${x.message}`);
  }
  Array.prototype[Symbol.iterator] = was;
  console.log(log.join('; '));
}

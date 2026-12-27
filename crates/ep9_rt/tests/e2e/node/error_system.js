// stress-every: 1000
// node: 24.22.1
// The errors of system calls, and the places where the errors of node come from: the lines of the stack,
// another realm, a program that writes to the built-in objects.
const { EventEmitter } = require('events');
const fs = require('fs');
const os = require('os');
const path = require('path');
const util = require('util');
const vm = require('vm');

const flags = (o, k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  return `${String(k)}:${d.enumerable ? 'e' : ''}${d.writable ? 'w' : ''}${d.configurable ? 'c' : ''}${d.get ? 'G' : ''}${d.set ? 'S' : ''}`;
};
const caught = (f) => {
  try { f(); } catch (e) { return e; }
  return new Error('no error');
};
const keys = (o) => Reflect.ownKeys(o).map((k) => flags(o, k)).join(' ');

// ERR_SYSTEM_ERROR: the errno and the syscall are those of `info`.
{
  const e = caught(() => os.setPriority(99999999, 1));
  console.log(String(e), '|', keys(e));
  const p = Object.getPrototypeOf(e);
  console.log(keys(p), '|', keys(Object.getPrototypeOf(p)), '|', Object.getPrototypeOf(Object.getPrototypeOf(p)) === Error.prototype);
  console.log(e.constructor.name, Object.getPrototypeOf(e.constructor).name, e.constructor.length, e.name, e.code, e instanceof Error);
  console.log(e.stack.split('\n')[0] === String(e), JSON.stringify(Object.keys(e.info)), e.errno === e.info.errno, e.syscall);
  e.errno = 5;
  e.syscall = 'other';
  console.log(e.info.errno, e.info.syscall, JSON.stringify(e));
  const g = Object.getOwnPropertyDescriptor(e, 'errno');
  console.log(g.get.name, g.set.name, g.get.length, g.set.length);
  console.log(util.inspect(e).split('\n').filter((l) => !l.includes(' at ')).join('\n'));
  console.log(e.toString.call({ name: 'n', code: 'c', message: 'm' }));
  console.log(Object.getPrototypeOf(caught(() => os.setPriority(99999998, 1))) === p);
}

// The classes of ERR_SYSTEM_ERROR: a program finds them by `e.constructor`.
{
  const NodeError = caught(() => os.setPriority(99999999, 1)).constructor;
  const SystemError = Object.getPrototypeOf(NodeError);
  const show = (e) => console.log(String(e), '|', keys(e), '|', e.errno, e.syscall, e.path, e.dest);
  show(new NodeError('again'));
  show(new NodeError({ errno: 5, syscall: 's', code: 'c', message: 'm', path: 'p', dest: Buffer.from('d') }));
  show(new SystemError('ERR_TTY_INIT_FAILED', { syscall: 's', code: 'c', message: 'm' }));
  show(new SystemError('MINE', { syscall: 's', code: 'c', message: 'm' }));
  class Sub extends NodeError {
    constructor(context) { super(context); this.sub = 1; }
  }
  const e = new Sub({ errno: 5, syscall: 's' });
  show(e);
  console.log(e instanceof Sub, e instanceof SystemError, e.constructor === Sub, e.stack.split('\n')[0]);
  for (const f of [() => NodeError({}), () => SystemError('MINE', {}), () => new NodeError()]) console.log(String(caught(f)));
  // `this.code = key` is a write.
  const log = [];
  Object.defineProperty(NodeError.prototype, 'code', { set(v) { log.push(v); }, configurable: true });
  show(new NodeError({ errno: 5 }));
  delete NodeError.prototype.code;
  console.log(log.join());
  // The reads of a context, in the order of node.
  log.length = 0;
  const text = { toString() { log.push('text'); return 't'; } };
  const context = new Proxy({ code: 'c', path: text, dest: 'd' }, { get(o, key) { log.push(key); return o[key]; } });
  const last = new NodeError(context);
  console.log(log.join(), Object.keys(last).join());
  // The accessors: two reads, a call of toString, and a write that keeps bytes.
  log.length = 0;
  console.log(last.path, log.join());
  log.length = 0;
  last.path = { toString() { log.push('own'); return 'new'; }, [Symbol.toPrimitive]() { log.push('primitive'); return 'p'; } };
  console.log(log.join(), Buffer.isBuffer(context.path), last.path);
  for (const v of ['', 0, null, 7]) {
    last.dest = v;
    console.log(context.dest === undefined, String(last.dest));
  }
  for (const v of [null, undefined, 0, { toString: 1 }]) {
    context.path = v;
    try { console.log(last.path); } catch (e) { console.log(String(e)); }
  }
  try { last.path = { toString: 1 }; } catch (e) { console.log(String(e)); }
  // `Buffer.from` is read before the text. (No print while it is replaced: stdout can need it.)
  const { from } = Buffer;
  last.path = { toString() { Buffer.from = () => { throw new Error('replaced'); }; return 'first'; } };
  const first = context.path;
  const second = caught(() => { last.path = 'second'; });
  Buffer.from = from;
  console.log(String(first), Buffer.isBuffer(first), second.message, context.path === first);
  // The stack is made before the context is read.
  const limit = Error.stackTraceLimit;
  const early = new NodeError({ get syscall() { Error.stackTraceLimit = 0; return 's'; } });
  Error.stackTraceLimit = limit;
  console.log(early.stack.split('\n').length > 1);
}

// ErrnoException: process.kill.
{
  const e = caught(() => process.kill(99999999, 'SIGTERM'));
  console.log(String(e), '|', keys(e), '|', keys(Object.getPrototypeOf(e)), e.constructor === Error, e.errno < 0, e.code, e.syscall);
  e.errno = 1;
  console.log(util.inspect(e).split('\n').filter((l) => !l.includes(' at ')).join('\n'));
}
// An error of a binding: no class of a code.
{
  const e = caught(() => process.chdir('/no/such/folder'));
  console.log(e.code, e.syscall, e.path === process.cwd() || e.path === '/no/such/folder', e.dest, Object.getPrototypeOf(e) === Error.prototype,
              e.stack.split('\n')[0] === String(e));
}

// The lines of the stack: that of the function of node, and none of a check.
{
  const lines = (f) => {
    const all = caught(f).stack.split('\n').filter((l) => l.includes('(node:')).map((l) => l.trim().replace(/(:\d+)+\)/, ')'));
    return all.length === 0 ? 'none' : all[0];
  };
  console.log(lines(() => new EventEmitter().setMaxListeners(-1)));
  console.log(lines(() => vm.runInNewContext('1', 5)));
  console.log(lines(() => vm.isContext(5)));
}

// The realm of the error is that of the function.
{
  const names = vm.runInNewContext(`(() => {
    try { join(1); } catch (e) { return [e instanceof TypeError, e instanceof Outer, e.constructor === Outer, String(e)]; }
  })()`, { join: path.join, Outer: TypeError });
  console.log(names.join());
}

// A program that writes to the built-in objects changes no error.
{
  const { TypeError: T, RangeError: R } = globalThis;
  const { includes, slice, indexOf } = String.prototype;
  const { join, push } = Array.prototype;
  const { log } = console;
  const own = Object.getOwnPropertyDescriptor(Error.prototype, 'message');
  const hits = [];
  globalThis.TypeError = class {};
  globalThis.RangeError = class {};
  String.prototype.includes = String.prototype.slice = String.prototype.indexOf = () => { hits.push('string'); return ''; };
  Array.prototype.join = () => { hits.push('join'); return 'x'; };
  Object.defineProperty(Error.prototype, 'code', { set() { hits.push('code'); }, configurable: true });
  const a = caught(() => path.join({}));
  const b = caught(() => new EventEmitter().setMaxListeners(-1));
  const c = caught(() => new EventEmitter().on('a', "it's a long text of more than 28 units"));
  globalThis.TypeError = T;
  globalThis.RangeError = R;
  Object.assign(String.prototype, { includes, slice, indexOf });
  Object.assign(Array.prototype, { join, push });
  delete Error.prototype.code;
  Object.defineProperty(Error.prototype, 'message', own);
  for (const e of [a, b, c]) log(String(e), e.code, e instanceof T, e instanceof R);
  log(hits.length);
}

// Error.stackTraceLimit and Error.prepareStackTrace see the error with its code.
{
  const limit = Error.stackTraceLimit;
  Error.stackTraceLimit = 0;
  console.log(caught(() => path.join(1)).stack);
  Error.stackTraceLimit = limit;
  Error.prepareStackTrace = (e, frames) => `${e.code} ${e.message} ${Array.isArray(frames)}`;
  console.log(caught(() => path.join(1)).stack);
  delete Error.prepareStackTrace;
}
fs.writeSync(1, 'end\n');

// The V8 stack API shim (map M4 W16 S1): Error.prepareStackTrace inside captureStackTrace,
// with CallSite objects, in the forms npm readers use (depd's getStack, the stack-trace
// package's get, bindings' getFileName, a global formatter as source-map-support installs).
// node has frames of its loader below the program's top level and ep9rt has none, so this
// prints the frames of this file only (function name, line, column), plus count bounds.
'use strict';
const path = require('node:path');
const base = (f) => (typeof f === 'string' ? path.basename(f) : String(f));
const mine = (sites) => sites.filter((s) => s.getFileName() === __filename);
const show = (s) => `${s.getFunctionName()}@${s.getLineNumber()}:${s.getColumnNumber()}`;

// depd's form: limit at least 10, prepare returns the CallSite array, slice off the top.
function getStack() {
  const limit = Error.stackTraceLimit;
  const obj = {};
  const prep = Error.prepareStackTrace;
  Error.prepareStackTrace = (o, stack) => stack;
  Error.stackTraceLimit = Math.max(10, limit);
  Error.captureStackTrace(obj);
  const stack = obj.stack.slice(1);
  Error.prepareStackTrace = prep;
  Error.stackTraceLimit = limit;
  return stack;
}
function callSiteLocation(callSite) {
  let file = callSite.getFileName() || '<anonymous>';
  if (callSite.isEval()) file = callSite.getEvalOrigin() + ', ' + file;
  return [base(file), callSite.getLineNumber(), callSite.getColumnNumber(), callSite.getFunctionName()];
}
function depdLike(namespace) {
  const stack = getStack();
  const site = callSiteLocation(stack[1]);
  return `${namespace} ${site.join(' ')}`;
}
function moduleTop() { return depdLike('ns'); }
print('depd', moduleTop());
print('depd is array', Array.isArray(getStack()), getStack().length >= 1);

// The stack-trace package's get(belowFn).
function get(belowFn) {
  const oldLimit = Error.stackTraceLimit;
  Error.stackTraceLimit = Infinity;
  const dummy = {};
  const v8Handler = Error.prepareStackTrace;
  Error.prepareStackTrace = (o, v8StackTrace) => v8StackTrace;
  Error.captureStackTrace(dummy, belowFn || get);
  const v8StackTrace = dummy.stack;
  Error.prepareStackTrace = v8Handler;
  Error.stackTraceLimit = oldLimit;
  return v8StackTrace;
}
function inner() { return get(); }
function outer() { return inner(); }
const t = outer();
print('stack-trace', mine(t).map(show).join(' '), t.length >= 3);
function skipMe() { return get(skipMe); }
function caller() { return skipMe(); }
print('stack-trace below', mine(caller()).map(show).join(' '));

// bindings' getFileName: prepare scans the sites, its return value is not read.
function getFileName() {
  const origPST = Error.prepareStackTrace;
  const origSTL = Error.stackTraceLimit;
  const dummy = {};
  let fileName;
  Error.stackTraceLimit = 10;
  Error.prepareStackTrace = (e, st) => {
    for (let i = 0; i < st.length; i++) {
      fileName = st[i].getFileName();
      if (fileName !== __filename + '.not') return;
    }
  };
  Error.captureStackTrace(dummy);
  dummy.stack;
  Error.prepareStackTrace = origPST;
  Error.stackTraceLimit = origSTL;
  return fileName;
}
print('bindings', base(getFileName()));

// The CallSite methods for a frame of a named function called with no receiver.
function sites() {
  const prep = Error.prepareStackTrace;
  Error.prepareStackTrace = (o, s) => s;
  const o = {};
  Error.captureStackTrace(o);
  const s = o.stack;
  Error.prepareStackTrace = prep;
  return s;
}
function plain() { return sites(); }
const s0 = plain()[0];
print('callsite', [
  s0.getFunctionName(), base(s0.getFileName()), s0.getLineNumber(), s0.getColumnNumber(),
  base(s0.getScriptNameOrSourceURL()), s0.isEval(), s0.isNative(), s0.isConstructor(),
  s0.isAsync(), s0.isPromiseAll(), s0.getPromiseIndex(), s0.getEvalOrigin(), s0.getThis(),
  s0.getFunction(), s0.getMethodName(),
].map(String).join(' '));
print('callsite text', base(String(s0)), Object.keys(s0).length, typeof s0.toString);
print('callsite proto', ['getFileName', 'getLineNumber', 'getColumnNumber', 'getFunctionName', 'getTypeName', 'getMethodName', 'isNative', 'isToplevel', 'isEval', 'isConstructor', 'toString', 'getThis', 'getFunction', 'getEvalOrigin', 'getScriptNameOrSourceURL', 'isAsync', 'isPromiseAll', 'getPromiseIndex'].every((m) => typeof Object.getPrototypeOf(s0)[m] === 'function'));
print('callsite brand', (() => { try { s0.getFileName.call({}); return 'no throw'; } catch (e) { return e.name; } })());

// The prepare policy: read at the first read of obj.stack; called as Error.prepareStackTrace;
// its value is kept, also a non-string; a throw keeps nothing.
const late = {};
Error.captureStackTrace(late);
const saved = Error.prepareStackTrace;
Error.prepareStackTrace = function (err, trace) { return [this === Error, err === late, Array.isArray(trace)].join(' '); };
print('read late', late.stack);
Error.prepareStackTrace = () => 42;
const n42 = {};
Error.captureStackTrace(n42);
print('non-string', typeof n42.stack, n42.stack);
let calls = 0;
Error.prepareStackTrace = () => { calls++; if (calls === 1) throw new RangeError('once'); return 'second'; };
const thr = {};
Error.captureStackTrace(thr);
try { thr.stack; } catch (e) { print('prepare throws', e.name, e.message); }
print('then', thr.stack, thr.stack, calls);
Error.prepareStackTrace = undefined;
const def = {};
Error.captureStackTrace(def);
print('not a function: default', def.stack.split('\n')[0]);
Error.prepareStackTrace = saved;

// node's default Error.prepareStackTrace, called by a program.
const e = new Error('m');
print('default', JSON.stringify(saved(e, [])));
print('default joins', JSON.stringify(saved({ name: 'N', message: 'M' }, ['a', { toString() { return 'b'; } }])));
const wrapped = {};
Error.prepareStackTrace = (err, trace) => 'wrapped: ' + saved(err, trace.slice(0, 1)).split('\n').length;
Error.captureStackTrace(wrapped);
print(wrapped.stack);
Error.prepareStackTrace = saved;

// A global formatter (the source-map-support form) sees the frames of captureStackTrace.
Error.prepareStackTrace = (err, trace) => `${err.name}|${mine(trace).map((c) => base(c.getFileName()) + ':' + c.getLineNumber()).join('|')}`;
class Custom extends Error { constructor(m) { super(m); this.name = 'Custom'; Error.captureStackTrace(this, Custom); } }
function makeCustom() { return new Custom('c'); }
print('formatter', makeCustom().stack);
Error.prepareStackTrace = saved;

// V8's rule: while a prepare function runs, a read of a stack not made yet gives the default
// text (it is kept), and the prepare function is not called again.
let pcalls = 0;
const other = { name: 'Other' };
Error.captureStackTrace(other);
Error.prepareStackTrace = (err) => { pcalls++; return `P(${err.name}) ${err.stack.split('\n')[0]} ${other.stack.split('\n')[0]}`; };
const me = { name: 'Me' };
Error.captureStackTrace(me);
print('read inside prepare', me.stack, pcalls, other.stack.split('\n')[0], me.stack, pcalls);
Error.prepareStackTrace = saved;

// V8's own text while another format runs (no policy step): a head that throws gives
// "<error: X>" (X: the head text of the thrown object), or "<error>" when the thrown value is
// not an object or its head text throws too.
for (const [what, make] of [
  ['RangeError', () => ({ get name() { throw new RangeError('nm'); } })],
  ['number', () => ({ get name() { throw 5; } })],
  ['Symbol message', () => ({ message: Symbol('s') })],
  ['function', () => ({ get name() { throw function thrown() {}; } })],
  ['its text throws', () => ({ get name() { throw { get name() { throw 1; } }; } })],
]) {
  Error.prepareStackTrace = () => {
    const x = make();
    Error.captureStackTrace(x);
    const lines = x.stack.split('\n');
    return `${lines[0]} ${lines.length > 1}`;
  };
  const y = {};
  Error.captureStackTrace(y);
  try {
    print('inner head throws', what, y.stack);
  } catch (err) {
    print('inner head throws', what, 'THROWS', typeof err);
  }
}
Error.prepareStackTrace = saved;

// A capture of the holder inside prepare: V8 puts the result on the holder after the call, so
// the prepare function runs once.
let rcalls = 0;
Error.prepareStackTrace = (err) => { rcalls++; Error.captureStackTrace(err); return `P${rcalls}`; };
const again = {};
Error.captureStackTrace(again);
print('capture inside prepare', again.stack, again.stack, again.stack, rcalls);
Error.prepareStackTrace = saved;

// An index accessor on Array.prototype runs no code in the shim and hides no frame (V8 fills
// its arrays with a define, not a [[Set]]).
let protoSets = 0;
let plainText;
let traceText;
Object.defineProperty(Array.prototype, '0', { get() { return 'FROM PROTO'; }, set(v) { protoSets++; }, configurable: true });
try {
  function withAccessor() { const o = { name: 'A' }; Error.captureStackTrace(o); return o; }
  const lines = withAccessor().stack.split('\n');
  plainText = `${lines[0]} ${String(lines[1]).trim().split(' ').slice(0, 2).join(' ')}`;
  Error.prepareStackTrace = (err, trace) => `${trace.length > 0} ${Object.hasOwn(trace, 0)} ${typeof trace[0] === 'object' ? trace[0].getFunctionName() : trace[0]}`;
  traceText = withAccessor().stack;
} finally {
  Error.prepareStackTrace = saved;
  delete Array.prototype[0];
}
print('Array.prototype[0] accessor', plainText, '|', traceText, '|', protoSets);

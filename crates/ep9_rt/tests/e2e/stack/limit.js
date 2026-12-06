// The V8 stack API shim (map M4 W16 S1): Error.stackTraceLimit as captureStackTrace reads it
// (a data property of Error or its prototypes, read at the capture; not a number: no frames
// and obj.stack is undefined; NaN and values below 1 give 0 frames; a fraction is cut off).
// The capture runs 4 functions deep, so both node and ep9rt have at least 5 frames and the
// counts below 5 are equal (ep9rt has no frames of node's loader; it keeps at most 10).
'use strict';
const lines = (s) => (typeof s === 'string' ? s.split('\n').length - 1 : 'none');
function d4(o) { Error.captureStackTrace(o); }
function d3(o) { d4(o); }
function d2(o) { d3(o); }
function d1(o) { d2(o); }
function frames() { const o = {}; d1(o); return [typeof o.stack, 'stack' in o, lines(o.stack)].join(' '); }

for (const v of [0, -1, 1, 2, 2.7, 4, -0.5, NaN, 'x', '3', undefined, null, true, {}, 3n]) {
  Error.stackTraceLimit = v;
  print('limit', typeof v === 'bigint' ? '3n' : String(v), frames());
}
Error.stackTraceLimit = 10;
print('limit 10 at least 5', Number(frames().split(' ')[2]) >= 5);
Error.stackTraceLimit = Infinity;
print('limit Infinity at least 5', Number(frames().split(' ')[2]) >= 5);
delete Error.stackTraceLimit;
print('deleted', frames());
Object.getPrototypeOf(Error).stackTraceLimit = 2;
print('on the prototype', frames());
delete Object.getPrototypeOf(Error).stackTraceLimit;
Object.defineProperty(Error, 'stackTraceLimit', { get() { print('getter ran'); return 3; }, configurable: true });
print('accessor', frames());
Object.defineProperty(Error, 'stackTraceLimit', { value: 3, writable: true, enumerable: true, configurable: true });
print('data again', frames());
// Read at the capture, not at the first read of obj.stack.
const o = {};
d1(o);
Error.stackTraceLimit = 1;
print('read at the capture', lines(o.stack));
Error.stackTraceLimit = 10;
// A plain `throw new Error()` keeps its own stack (form H in ep9rt): not printed here.
print('typescript form', (Error.stackTraceLimit = 100) === 100, typeof Error.captureStackTrace);

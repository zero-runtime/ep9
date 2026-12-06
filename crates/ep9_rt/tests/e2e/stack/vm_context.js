// The V8 stack API shim (map M4 W16 S1) in a node:vm context: the context's Error has its own
// captureStackTrace and stackTraceLimit (no prepareStackTrace, as in node), made in the
// context's realm; the CallSite objects, the trace array and the accessor pair of `stack`
// belong to the context too. Not printed: a context error with no prepare function of its own
// goes to the main realm's Error.prepareStackTrace in node, to the default text in ep9rt.
'use strict';
const vm = require('node:vm');
const ctx = vm.createContext({});
const run = (src) => vm.runInContext(src, ctx, { filename: 'ctx.js' });
print('names', run('Object.getOwnPropertyNames(Error).sort().join()'));
print('types', run('[typeof Error.captureStackTrace, typeof Error.prepareStackTrace, Error.stackTraceLimit].join()'));
print('own functions', run('Error.captureStackTrace.constructor === Function'), run('Error.captureStackTrace') !== Error.captureStackTrace);
print('capture', run('function f() { const o = {}; Error.captureStackTrace(o); return o.stack; } f()').split('\n').slice(0, 2).join(' / '));
print('pair', run(`
  const o = {};
  Error.captureStackTrace(o);
  const d = Object.getOwnPropertyDescriptor(o, 'stack');
  [d.get.constructor === Function, d.set.constructor === Function, d.enumerable, d.configurable].join()
`));
const mainPair = (() => { const o = {}; Error.captureStackTrace(o); return Object.getOwnPropertyDescriptor(o, 'stack').get; })();
print('pair per realm', run('(() => { const o = {}; Error.captureStackTrace(o); return Object.getOwnPropertyDescriptor(o, "stack").get; })()') !== mainPair);
print('prepare in the context', run(`
  Error.prepareStackTrace = (e, trace) => {
    const cs = trace[0];
    return [
      trace instanceof Array,
      Object.getPrototypeOf(Object.getPrototypeOf(cs)) === Object.prototype,
      cs.getFileName.constructor === Function,
      cs.getFileName(), cs.getFunctionName(), cs.getLineNumber(), trace.length >= 1,
    ].join();
  };
  function g() { const o = {}; Error.captureStackTrace(o); return o.stack; }
  const r = g();
  delete Error.prepareStackTrace;
  r;
`));
print('limit in the context', run('Error.stackTraceLimit = 0; const z = {}; Error.captureStackTrace(z); Error.stackTraceLimit = 10; JSON.stringify(z.stack)'));
print('main limit stays', Error.stackTraceLimit);
const target = {};
vm.runInContext('Error.captureStackTrace(t)', vm.createContext({ t: target }));
print('main object, context capture', typeof target.stack, target.stack.split('\n')[0]);
const t2 = { name: 'T2' };
vm.runInNewContext('Error.captureStackTrace(t)', { t: t2 });
print('runInNewContext', t2.stack.split('\n')[0]);
print('throws', run('try { Error.captureStackTrace(1); } catch (e) { [e instanceof TypeError, e.message].join(); }'));

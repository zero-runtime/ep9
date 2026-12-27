// stress-every: 3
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

// A context that is made while the main realm has a function of its own.
Error.prepareStackTrace = (e, sites) => `main ${e.message} ${sites.length > 0}`;
console.log('new context', vm.runInNewContext('new Error("n")').stack);
const later = vm.createContext({});
console.log('new context', vm.runInContext('new Error("l").stack', later));
Error.prepareStackTrace = undefined;
console.log('no function', vm.runInContext('new Error("u").stack', later).split('\n')[0]);

// The places in the text of compileFunction: line 1 has no wrapper in front of it, and the offsets count.
const place = (e) => e.stack.split('\n').slice(0, 2).join(' / ');
for (const options of [{}, { lineOffset: 5 }, { columnOffset: 7 }, { lineOffset: 2, columnOffset: 7 }]) {
  options.filename = 'body.js';
  console.log(JSON.stringify(options), place(vm.compileFunction('return new Error("b")', [], options)()));
  console.log('  line 2', place(vm.compileFunction('\nreturn new Error("b")', ['a', 'b'], options)()));
  try { vm.compileFunction('return ;;) 1', ['a'], options); } catch (e) { console.log('  bad', e.stack.split('\n').slice(0, 3).join(' / ')); }
}
// The lines in front of the stack of an error that a script throws need no line of a frame in it.
Error.prepareStackTrace = (e) => `T ${e.message}`;
for (const code of ['throw new Error(1)', '\n  (() => { null.x; })()', 'throw new Error(1, { cause: 2 }).message']) {
  try { vm.runInThisContext(code, 'q.js'); } catch (e) { console.log(JSON.stringify(e.stack ?? e)); }
}
Error.prepareStackTrace = undefined;
// The name of a file comes from its comment, if it has one.
console.log('sourceURL', place(vm.runInThisContext('new Error("u")\n//# sourceURL=shown.js', { filename: 'real.js' })));

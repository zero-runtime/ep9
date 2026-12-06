// stderr: refused ERR_INVALID_ARG_VALUE: The property 'options.timeout' is not supported by ep9_rt. Received 20
// stderr: refused ERR_INVALID_ARG_VALUE: The property 'options.microtaskMode' is not supported by ep9_rt. Received 'afterEvaluate'
// stderr: refused ERR_INVALID_ARG_VALUE: The property 'options.codeGeneration.strings' is not supported by ep9_rt. Received false
// stderr: refused ERR_INVALID_ARG_VALUE: The property 'options.contextCodeGeneration.strings' is not supported by ep9_rt. Received false
// stderr: refused ERR_INVALID_ARG_VALUE: The property 'options.breakOnSigint' is not supported by ep9_rt. Received true
// node:vm options that ep9rt does not build (Codex rt-vm finding 2). node gives each its effect;
// ep9rt refuses it before any code runs (ERR_INVALID_ARG_VALUE), never drops it. Each line of
// stdout is the same in node and ep9rt: the effect held, or the call threw. The refusals go to
// stderr; the stderr lines above pin them for ep9rt (node is not checked for them).
const vm = require('node:vm');
const refused = (e) => {
  console.error(`refused ${e.code}: ${e.message}`);
  return e.code === 'ERR_INVALID_ARG_VALUE';
};
// node stops the loop at 20 ms; the loop ends by itself after 2 s, so a dropped timeout returns.
try {
  vm.runInNewContext('const t = Date.now(); while (Date.now() - t < 2000) {}', {}, { timeout: 20 });
  print('timeout', 'returned');
} catch (e) {
  print('timeout', 'threw', e.code === 'ERR_SCRIPT_EXECUTION_TIMEOUT' || refused(e));
}
// afterEvaluate: node runs the context's jobs before the call returns.
const sb = {};
try {
  vm.runInNewContext('Promise.resolve().then(() => { s.done = 1; })', { s: sb }, { microtaskMode: 'afterEvaluate' });
  print('afterEvaluate', sb.done === 1);
} catch (e) {
  print('afterEvaluate', refused(e) && sb.done === undefined);
}
// codeGeneration.strings false: node throws an EvalError for eval and Function in the context.
const strings = [
  ['eval', () => vm.runInContext('eval("1")', vm.createContext({}, { codeGeneration: { strings: false } }))],
  ['Function', () => vm.runInNewContext('new Function("return 1")()', {}, { contextCodeGeneration: { strings: false } })],
];
for (const [label, run] of strings) {
  try {
    print('strings false', label, 'ran', run());
  } catch (e) {
    print('strings false', label, 'threw', e.name === 'EvalError' || refused(e));
  }
}
// wasm false holds as it is (ep9rt has no WebAssembly); strings true runs.
print('wasm false', vm.runInNewContext('1 + 1', {}, { contextCodeGeneration: { wasm: false } }));
print('strings true', vm.runInContext('eval("3")', vm.createContext({}, { codeGeneration: { strings: true } })));
// breakOnSigint: node turns a SIGINT in the run into an error. ep9rt has no process.kill, so this
// line sends no signal: the run gives 4 (node) or is refused (stderr above).
try {
  print('breakOnSigint', vm.runInThisContext('4', { breakOnSigint: true }));
} catch (e) {
  print('breakOnSigint', refused(e) && 4);
}
print('breakOnSigint false', vm.runInThisContext('5', { breakOnSigint: false }));
// runInNewContext: node checks the script and run options after it makes the context, so their
// errors come before ep9rt's refusals of the context options (check N1).
const order = [
  ['strings, filename', () => vm.runInNewContext('1', {}, { contextCodeGeneration: { strings: false }, filename: 5 })],
  ['strings, microtaskMode', () => vm.runInNewContext('1', {}, { contextCodeGeneration: { strings: false }, microtaskMode: 'bad' })],
  ['strings, timeout', () => vm.runInNewContext('1', {}, { contextCodeGeneration: { strings: false }, timeout: 'x' })],
  ['afterEvaluate, filename', () => vm.runInNewContext('1', {}, { microtaskMode: 'afterEvaluate', filename: 5 })],
  ['strings, Script', () => new vm.Script('1').runInNewContext({}, { contextCodeGeneration: { strings: false }, displayErrors: 1 })],
];
for (const [label, run] of order) {
  try {
    print('order', label, 'ran', run());
  } catch (e) {
    print('order', label, e.code, e.message);
  }
}
try {
  vm.runInNewContext('(', {}, { contextCodeGeneration: { strings: false } });
} catch (e) {
  print('order', 'strings, syntax', e.name);
}

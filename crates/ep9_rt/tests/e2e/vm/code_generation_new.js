// codeGeneration.strings of the calls that make a context (code_generation.js has the cases of one
// closed context). A closed context before them changes nothing for an open one.
const vm = require('node:vm');
const say = `[
  () => eval('1 + 1'),
  () => (0, eval)('1 + 2'),
  () => new Function('a', 'return a')(4),
  () => eval(7),
].map((f) => { try { return f(); } catch (e) { return e.name + ': ' + e.message; } }).join()`;
const no = { contextCodeGeneration: { strings: false } };
print('Script runInNewContext', new vm.Script(say).runInNewContext({}, no));
print('no contextify', vm.runInNewContext(say, vm.constants.DONT_CONTEXTIFY, no));
print('strings undefined', vm.runInNewContext(say, {}, { contextCodeGeneration: { strings: undefined } }));
print('strings true', vm.runInContext(say, vm.createContext({}, { codeGeneration: { strings: true, wasm: false } })));

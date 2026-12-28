// codeGeneration.strings of a context (node/vm/mod.rs `compile_strings`): with false, `eval` and the
// function constructors of that realm throw an EvalError of the realm before a parse and after
// ToString of the arguments; other realms, vm itself and compileFunction go on.
// (code_generation_new.js: the calls that make a context. A new realm takes 3 s under GC stress.)
const vm = require('node:vm');
const text = (r) => (typeof r === 'function' ? 'function' : String(r));
function show(name, f) {
  try {
    print(name, 'gives', text(f()));
  } catch (e) {
    const own = e instanceof EvalError || e instanceof TypeError || e instanceof SyntaxError;
    print(name, own ? 'throws here' : 'throws there', e.name, e.code, e.message);
  }
}
const off = vm.createContext({}, { codeGeneration: { strings: false } });
const code = [
  'eval("1+1")',
  '(function () { return eval("1+1"); })()',
  '(function () { "use strict"; return eval("1+1"); })()',
  '(0, eval)("1+1")',
  'eval?.("1+1")',
  'eval(...["1+1"])',
  '["1+1"].map(eval)',
  'eval("")',
  'eval("1+")',
  'eval()',
  'eval(7)',
  '(0, eval)({ a: 1 }).a',
  'new Function("return 1")()',
  'Function("a", "return a")(4)',
  'Function()',
  'Function("}{")',
  'Function.prototype.constructor("return 2")()',
  'new (class extends Function { constructor() { super("return 3"); } })()',
  'Object.getPrototypeOf(function* () {}).constructor("yield 1")().next().value',
  'typeof (async () => {}).constructor("await 1")',
  'typeof Object.getPrototypeOf(async function* () {}).constructor("await 1")',
  'with ({ eval: (x) => x + 1 }) eval(3)',
  '[eval.name, eval.length, String(eval), typeof eval.prototype].join()',
  'Object.keys(globalThis).includes("eval")',
  'new eval("1")',
  'try { eval("1"); } catch (e) { [e instanceof EvalError, e.name, e.message].join(); }',
  'try { Function("1"); } catch (e) { [e instanceof EvalError, e.name, e.message].join(); }',
  'var log = []; try { Function({ toString() { log.push("a"); return "a"; } }, { toString() { log.push("b"); return ""; } }); } catch (e) { log.push(e.name); } log.join()',
  'try { Function({ toString() { throw new RangeError("mine"); } }); } catch (e) { e.message; }',
];
for (const c of code) show(c.slice(0, 60), () => vm.runInContext(c, off));
// The realm of the function decides, not the realm of the call.
show('eval of the context, called here', () => vm.runInContext('eval', off)('1+3'));
show('Function of the context, called here', () => vm.runInContext('Function', off)('return 5')());
show('constructed here', () => Reflect.construct(vm.runInContext('Function', off), ['return 5'])());
off.outerEval = eval;
off.OuterFunction = Function;
show('eval of here, called there', () => vm.runInContext('outerEval("1+2")', off));
show('Function of here, called there', () => vm.runInContext('OuterFunction("return 6")()', off));
show('here', () => eval('1+4') + new Function('return 5')());
// Code of vm is not code from a string of the context.
show('compileFunction', () => vm.compileFunction('return 9', [], { parsingContext: off })());
show('Script', () => new vm.Script('1 + 9').runInContext(off));
// The option of an object that is a context already is not used, and node's checks of the option.
const yes = { contextCodeGeneration: { strings: true } };
show('a context already', () => vm.runInNewContext('eval("1")', off, yes));
show('strings 1', () => vm.createContext({}, { codeGeneration: { strings: 1 } }));
show('strings null', () => vm.createContext({}, { codeGeneration: { strings: null } }));
show('context strings 2', () => vm.runInNewContext('1', {}, { contextCodeGeneration: { strings: 2 } }));

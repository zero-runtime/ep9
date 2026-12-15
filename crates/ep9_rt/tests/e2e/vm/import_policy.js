// node:vm import() in vm code (Codex rt-vm finding 3): node rejects it unless the script gives
// importModuleDynamically: constants.USE_MAIN_CONTEXT_DEFAULT_LOADER (a function needs
// --experimental-vm-modules, so node 24 rejects that too). ep9rt rejects each import() that runs
// while the script runs; an import() of the program's own code that the script calls loads. Until
// HH-9 gives an import error a code property, ep9rt has the code at the end of the message.
const vm = require('node:vm');
const code = (e) => e.code ?? e.message.slice(e.message.lastIndexOf('[') + 1, -1);
const show = async (label, p) => {
  try {
    const m = await p;
    print(label, 'loaded', typeof m.join);
  } catch (e) {
    print(label, code(e));
  }
};
const loader = vm.constants.USE_MAIN_CONTEXT_DEFAULT_LOADER;
(async () => {
  await show('this', vm.runInThisContext('import("node:path")'));
  await show('new context', vm.runInNewContext('import("node:path")'));
  await show('script', new vm.Script('import("node:path")', { filename: 'imp.js' }).runInThisContext());
  await show('eval in vm', vm.runInThisContext('eval(\'import("node:path")\')'));
  await show('function', vm.runInThisContext('import("node:path")', { importModuleDynamically: () => {} }));
  await show('loader', vm.runInThisContext('import("node:path")', { importModuleDynamically: loader }));
  await show('program code', vm.runInNewContext('load()', { load: () => import('node:path') }));
})();

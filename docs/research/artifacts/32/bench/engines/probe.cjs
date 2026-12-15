const vm = require('node:vm');
const out = {};
out.runtime = typeof Bun !== 'undefined' ? 'bun ' + Bun.version : (typeof Deno !== 'undefined' ? 'deno ' + Deno.version.deno : 'node ' + process.version);
out.DONT_CONTEXTIFY = typeof vm.constants?.DONT_CONTEXTIFY;
try { const c = vm.createContext(vm.constants.DONT_CONTEXTIFY); out.dontRun = vm.runInContext('typeof globalThis.Array', c); out.dontIsGlobal = vm.runInContext('globalThis', c) === c; } catch (e) { out.dontErr = String(e); }
out.ShadowRealm = typeof ShadowRealm;
try { const s = new vm.Script('function f(){return 1}; f()', {filename: 'a.js'}); s.runInThisContext(); const cd = s.createCachedData(); out.cachedDataLen = cd.length;
  const s2 = new vm.Script('function f(){return 1}; f()', {filename: 'a.js', cachedData: cd}); out.cachedDataRejected = s2.cachedDataRejected; } catch (e) { out.cdErr = String(e); }
try { const c = vm.createContext({}); vm.runInContext('var x = 1; y = 2', c); out.sandboxSees = [c.x, c.y]; } catch (e) { out.ctxErr = String(e); }
try { out.measureMemory = typeof vm.measureMemory; out.SourceTextModule = typeof vm.SourceTextModule; out.compileFunction = typeof vm.compileFunction; } catch(e){}
try { const c = vm.createContext({}); out.ctxArrayIsMain = vm.runInContext('Array', c) === Array; } catch(e) { out.e2 = String(e); }
console.log(JSON.stringify(out));

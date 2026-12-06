// Evaluate the same mid-size module source (lodash 4.17.21, 544 KB, CommonJS/UMD)
// in N fresh vm contexts, and split the cost into: create context, compile, run.
// usage: module.cjs <coldsrc|cold|samefile|reuse|cached|hdo> <ctx|dont> [N] [retain]
//   coldsrc  : new vm.Script per context, unique source text (a trailing comment) -> no cache can hit, in any engine
//   cold     : new vm.Script per context, unique filename  -> V8 isolate compile cache miss (JSC code cache keys on text, may still hit)
//   samefile : new vm.Script per context, same filename    -> V8 isolate compile cache hit
//   reuse    : one vm.Script, script.runInContext(newCtx)  -> one compile, shared bytecode
//   cached   : new vm.Script per context, unique filename, cachedData from a warm run
//   hdo      : like samefile but with importModuleDynamically (node needs --experimental-vm-modules)
const vm = require('node:vm');
const fs = require('node:fs');
const path = require('node:path');
const { now, out, median, gc, mem, argv } = require('./lib.cjs');
const mode = argv[0]; const kind = argv[1] || 'ctx'; const N = +(argv[2] || 30); const retain = argv[3] === 'retain';
const file = path.join(__dirname, 'node_modules/lodash/lodash.js');
const code = fs.readFileSync(file, 'utf8');
// Wrap as CommonJS like a test runner does, then use the library a little so that
// lazily compiled inner functions also run.
const src = `(function (module, exports) {\n${code}\n})(globalThis.module = { exports: {} }, globalThis.module.exports);
var _ = globalThis.module.exports;
var r = _.sortBy(_.range(2000).map(x => (x * 7919) % 1000));
var g = _.groupBy(r, x => x % 10);
var m = _.merge({}, { a: [1, 2, { b: 3 }] }, { a: [4] });
_.uniq(r).length + Object.keys(g).length + _.chunk(r, 7).length + m.a.length;`;
const mkCtx = () => kind === 'dont' ? vm.createContext(vm.constants.DONT_CONTEXTIFY) : vm.createContext({});
let shared = null, cachedData = null;
if (mode === 'reuse') shared = new vm.Script(src, { filename: file });
if (mode === 'cached') {
  const warm = new vm.Script(src, { filename: file + '#warm' });
  warm.runInContext(mkCtx());
  cachedData = warm.createCachedData();
}
const imd = () => { throw new Error('no import'); };
let seq = 0;
function compile() {
  switch (mode) {
    case 'coldsrc': return new vm.Script(src + `\n//${seq++}`, { filename: file });
    case 'cold': return new vm.Script(src, { filename: `${file}?${seq++}` });
    case 'samefile': return new vm.Script(src, { filename: file });
    case 'reuse': return shared;
    case 'cached': {
      const s = new vm.Script(src, { filename: `${file}?${seq++}`, cachedData });
      if (s.cachedDataRejected) throw new Error('cachedData rejected');
      return s;
    }
    case 'hdo': return new vm.Script(src, { filename: file, importModuleDynamically: imd });
  }
  throw new Error('bad mode ' + mode);
}
const tc = [], tp = [], tr = [], tt = [];
const keep = [];
let m0;
const WARM = 3;
for (let i = 0; i < N + WARM; i++) {
  if (i === WARM && retain) { gc(); m0 = mem(); }
  const a = now(); const c = mkCtx();
  const b = now(); const s = compile();
  const d = now(); const res = s.runInContext(c);
  const e = now();
  if (res !== 1299) throw new Error('unexpected result ' + res);
  if (i >= WARM) { tc.push(b - a); tp.push(d - b); tr.push(e - d); tt.push(e - a); }
  if (retain) keep.push(c);
}
const o = { bench: 'module', mode, kind, N, srcKB: Math.round(src.length / 1024),
  ctxMs: +median(tc).toFixed(3), compileMs: +median(tp).toFixed(3), runMs: +median(tr).toFixed(3), totalMs: +median(tt).toFixed(3),
  cachedDataKB: cachedData ? Math.round(cachedData.length / 1024) : undefined };
if (retain) { gc(); const m1 = mem(); o.heapKBPerCtx = +((m1.heap - m0.heap) / N / 1024).toFixed(1); o.rssKBPerCtx = +((m1.rss - m0.rss) / N / 1024).toFixed(1); }
out(o);

// vm.compileFunction of the same source: does V8's isolate compile cache hit? (ms per call)
const vm = require('node:vm'); const fs = require('node:fs'); const path = require('node:path');
const { now, out, median, argv } = require('./lib.cjs');
const code = fs.readFileSync(path.join(__dirname, 'node_modules/lodash/lodash.js'), 'utf8');
const unique = argv[0] === 'unique';
const ts = [];
for (let i = 0; i < 12; i++) {
  const t0 = now();
  vm.compileFunction(code, ['exports', 'require', 'module'], { filename: unique ? `l${i}.js` : 'l.js' });
  ts.push(now() - t0);
}
out({ bench: 'compileFunction', unique, firstMs: +ts[0].toFixed(3), restMedianMs: +median(ts.slice(2)).toFixed(3) });

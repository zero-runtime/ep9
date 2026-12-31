'use strict';
// Reads files that only its setup function makes (as module/module-require.js), and starts a child by process.execPath.
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');
const file = path.join(process.env.NODE_TEST_DIR, 'made-by-setup');
const bench = require('../common.js').createBenchmark(main, { n: [2000] }, { setup() { fs.writeFileSync(file, 'x'); } });
function main({ n }) {
  const flags = execFileSync(process.execPath, ['-p', 'process.execArgv.join(" ")'], { encoding: 'utf8' });
  if (!flags.includes('--require')) throw new Error(`the child runs without the flags of the engine: ${flags}`);
  bench.start();
  for (let i = 0; i < n; i++) fs.readFileSync(file);
  bench.end(n);
}

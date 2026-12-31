'use strict';
// node list.cjs <benchmark/common.js> <benchmark file>: prints the configurations of the file and runs nothing.
// With NB_SETUP=<configurations as JSON> it runs the setup function of the file instead (node's harness calls it once,
// before the first child, so a program that is started alone has no files to read).
const [, , commonFile, file] = process.argv;
const common = require(commonFile);
const { Benchmark } = common;
process.argv.splice(1, 2);
const setup = process.env.NB_SETUP;

Benchmark.prototype._run = function() {
  if (setup) this.originalOptions.setup(JSON.parse(setup));
  process.stdout.write('\nNBSETUP ok\n');
  // The exit handler of test/common/tmpdir.js would remove what setup made.
  process.kill(process.pid, 'SIGKILL');
};

common.createBenchmark = (fn, configs, options) => {
  const b = new Benchmark(fn, configs, options);
  if (setup) return b;
  let all = 1;
  for (const v of Object.values(configs)) all *= Array.isArray(v) ? v.length : 1;
  process.stdout.write(`\nNBLIST ${JSON.stringify({ queue: b.queue, all, flags: b.flags, setup: typeof options?.setup === 'function' })}\n`);
  process.exit(0);
};
require(file);

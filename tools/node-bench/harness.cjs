'use strict';
// ep9 node-bench harness: run.mjs puts this file in the place of benchmark/common.js of a node checkout and keeps
// node's own file beside it as common.node.js. The programs stay as they are. What it adds to node's harness:
//   - one report line that a machine reads: the rate, the length of the timed part, and the CPU time of the process in it;
//   - the filter of a program does not see the amount of work that run.mjs chose (some filters accept one n only, and
//     then node's harness ends with no output);
//   - children that a program starts through process.execPath run the engine under test with its flags (NB_EXEC).
const common = require('./common.node.js');
const { Benchmark } = common;

if (process.env.NB_EXEC) process.execPath = process.argv[0] = process.env.NB_EXEC;

if (process.env.NODE_RUN_BENCHMARK_FN !== undefined) {
  common.createBenchmark = (fn, configs, options) => new Benchmark(fn, configs, { ...options, combinationFilter: undefined });
}

const { start, end } = Benchmark.prototype;
const cpuNow = () => { const c = process.cpuUsage(); return (c.user + c.system) * 1000; };
let cpu0 = 0;
let cpu1 = 0;
Benchmark.prototype.start = function() {
  cpu0 = cpuNow();
  start.call(this);
};
Benchmark.prototype.end = function(operations) {
  cpu1 = cpuNow();
  end.call(this, operations);
};
Benchmark.prototype.report = function(rate, elapsed) {
  process.stdout.write(`\nNBENCH ${JSON.stringify({ rate, ns: Number(elapsed), cpu: cpu1 - cpu0 })}\n`);
};

module.exports = common;

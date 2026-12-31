'use strict';
// A stand-in for node's benchmark/common.js with the parts that harness.cjs, list.cjs and the planted programs use.
class Benchmark {
  constructor(fn, configs, options = {}) {
    this.flags = options.flags ?? [];
    this.originalOptions = options;
    this.name = 'planted';
    const given = {};
    for (const a of process.argv.slice(2)) {
      const [, k, v] = /^(.+?)=([\s\S]*)$/.exec(a);
      const t = typeof [configs[k]].flat()[0];
      given[k] = [t === 'number' ? +v : t === 'boolean' ? v === 'true' : v];
    }
    this.queue = [{}];
    for (const [k, v] of Object.entries({ ...configs, ...given })) this.queue = this.queue.flatMap((c) => [v].flat().map((x) => ({ ...c, [k]: x })));
    if (options.combinationFilter) this.queue = this.queue.filter((c) => options.combinationFilter(c));
    if (this.queue.length === 0) return;
    this.config = this.queue[0];
    process.nextTick(() => (process.env.NODE_RUN_BENCHMARK_FN !== undefined ? fn(this.config) : this._run()));
  }
  _run() { throw new Error('the runner starts each configuration by itself'); }
  start() { this.time = process.hrtime.bigint(); }
  end(operations) {
    const ns = process.hrtime.bigint() - this.time;
    this.report(operations / (Number(ns) / 1e9), ns);
  }
  report(rate) { process.stdout.write(`${this.name}: ${rate}\n`); }
}
module.exports = { Benchmark, createBenchmark: (fn, configs, options) => new Benchmark(fn, configs, options) };

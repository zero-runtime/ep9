// Ported for ep9 from Node.js lib/internal/test_runner/reporter/ (v24.22.1, MIT:
// THIRD-PARTY-LICENSE, "Node.js").
//
// R2 (plans/STD-RUST.md section 4): stays TypeScript because an async generator
// host form requires a new VM object kind (~25 KB + ~11 KB body vs ~9 KB removed)
// for under 2% speed gain. Only the loops are here: the texts are made in Rust
// (test_runner/report.rs, test_runner/wire.rs). Loaded lazily at the first use of
// one of these reporters via run_lib_ts.
(function (h: Ep9TestReportersHost): Ep9TestReporters { // ep9: host bridge
  'use strict';

  async function* dot(source: AsyncIterable<object>): AsyncGenerator<unknown, void, undefined> {
    const state = h.begin('dot');
    for await (const event of source) {
      for (const text of h.step(state, event)) yield text;
    }
    for (const text of h.end(state)) yield text;
  }

  async function* junitReporter(source: AsyncIterable<object>): AsyncGenerator<unknown, void, undefined> {
    const state = h.begin('junit');
    yield '<?xml version="1.0" encoding="utf-8"?>\n';
    yield '<testsuites>\n';
    for await (const event of source) h.step(state, event);
    for (const text of h.end(state)) yield text;
  }

  async function* tapReporter(source: AsyncIterable<object>): AsyncGenerator<unknown, void, undefined> {
    const state = h.begin('tap');
    yield 'TAP version 13\n';
    for await (const event of source) {
      for (const text of h.step(state, event)) yield text;
    }
  }

  async function* v8Reporter(source: AsyncIterable<object>): AsyncGenerator<unknown, void, undefined> {
    for await (const event of source) yield h.message(event);
  }

  return { dot, junit: junitReporter, tap: tapReporter, v8: v8Reporter };
})

// Ported for ep9 from Node.js lib/internal/streams/pipeline.js (v24.22.1, MIT:
// THIRD-PARTY-LICENSE, "Node.js").
//
// R2 (plans/STD-RUST.md section 4): stays TypeScript because an async generator
// host form requires a new VM object kind (~25 KB + ~11 KB body vs ~9 KB removed)
// for under 2% speed gain. Loaded lazily at first legacy-stream pipeline stage
// via run_lib_ts.
(function (h: Ep9StreamFromHost): Ep9FromReadable { // ep9: host bridge
  'use strict';
  const { Readable } = h; // ep9: host Readable constructor

  async function* fromReadable(val: unknown): AsyncGenerator<unknown, void, undefined> {
    yield* Readable.prototype[Symbol.asyncIterator].call(val);
  }

  return fromReadable;
})

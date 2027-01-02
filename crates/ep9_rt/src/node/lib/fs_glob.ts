// Ported for ep9 from Node.js lib/internal/fs/glob.js and lib/internal/fs/promises.js (v24.22.1, MIT:
// THIRD-PARTY-LICENSE, "Node.js").
//
// R2 (plans/STD-RUST.md section 4): stays TypeScript because an async generator host form requires a new VM
// object kind (~25 KB + ~11 KB body, see stream_iter.ts) vs 0.8 KB here. Speed, names per second against node with
// the same kind of engine (linux-x64): 8.7 (T0) and 7.1 (T1). The walk is Rust (node/fs/glob/walk.rs). Loaded
// lazily at the first use via run_lib_ts.
(function (h: Ep9FsGlobHost): Ep9FsGlob { // ep9: host bridge
  'use strict';
  const { start } = h; // ep9: host helpers

  return async function* glob(
    pattern: unknown,
    options: unknown,
  ): AsyncGenerator<unknown, void, undefined> {
    const more = start(pattern, options);
    let found = await more();
    while (found !== undefined) {
      for (let i = 0; i < found.length; i++) {
        yield found[i];
      }
      found = await more();
    }
  };
})

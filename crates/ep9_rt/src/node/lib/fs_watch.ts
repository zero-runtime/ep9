// Ported for ep9 from Node.js lib/internal/fs/watchers.js and lib/internal/fs/promises.js (v24.22.1, MIT:
// THIRD-PARTY-LICENSE, "Node.js").
//
// R2 (plans/STD-RUST.md section 4): stays TypeScript because an async generator host form requires a new VM
// object kind (~25 KB + ~11 KB body vs 1.3 KB here) for under 2% speed gain (the numbers are those of
// stream_iter.ts, for all generators of this folder). Its checks, its list of events and its promises are Rust
// (`node/fs/watcher/queue.rs`). Loaded lazily by the first call of fs.promises.watch.
(function (h: Ep9FsWatchHost): Ep9FsWatch { // ep9: host bridge
  'use strict';
  const { open, wait, take, end, aborted, tree } = h; // ep9: host helpers

  return async function* _watch(filename: unknown, options?: object): AsyncGenerator<unknown, void, undefined> {
    const watcher = tree(filename, options); // ep9: a whole tree on Linux
    if (watcher !== undefined) {
      yield* watcher;
      return;
    }
    const state = open(filename, options); // ep9: the checks and the start
    try {
      while (!aborted(state)) {
        await wait(state);
        for (let item = take(state); item !== undefined; item = take(state)) {
          yield item;
        }
      }
      aborted(state, true); // ep9: throws the AbortError
    } finally {
      end(state);
    }
  };
})

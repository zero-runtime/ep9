// Ported for ep9 from Node.js lib/internal/streams/readable.js (v24.22.1, MIT:
// THIRD-PARTY-LICENSE, "Node.js").
//
// R2 (plans/STD-RUST.md section 4): stays TypeScript because an async generator
// host form requires a new VM object kind (~25 KB + ~11 KB body vs ~9 KB removed)
// for under 2% speed gain. Loaded lazily at first async iteration via run_lib_ts.
(function (h: Ep9StreamIterHost): Ep9CreateAsyncIterator { // ep9: host bridge
  'use strict';
  const { nop, eos, aggregateTwoErrors, destroyer } = h; // ep9: host helpers

  async function* createAsyncIterator(
    stream: Ep9AsyncIterStream,
    options?: Ep9StreamIterOptions,
  ): AsyncGenerator<unknown, void, undefined> {
    let callback: (value: void | PromiseLike<void>) => void = nop; // ep9: typed callback

    function next(this: unknown, resolve?: (value: void | PromiseLike<void>) => void): void {
      if (this === stream) {
        callback(undefined); // ep9: explicit void arg for strict typing
        callback = nop;
      } else if (resolve !== undefined) { // ep9: guard optional resolve for strict typing
        callback = resolve;
      }
    }

    stream.on('readable', next);

    let error: unknown;
    const cleanup = eos(stream, { writable: false }, (err?: unknown): void => {
      error = err ? aggregateTwoErrors(error, err) : null;
      callback(undefined); // ep9: explicit void arg for strict typing
      callback = nop;
    });

    try {
      while (true) {
        const chunk = stream.destroyed ? null : stream.read();
        if (chunk !== null) {
          yield chunk;
        } else if (error) {
          throw error;
        } else if (error === null) {
          return;
        } else {
          await new Promise<void>(next);
        }
      }
    } catch (err) {
      error = aggregateTwoErrors(error, err);
      throw error;
    } finally {
      const preserveHalfOpenDuplex =
        error === null &&
        stream.allowHalfOpen === true &&
        stream.writable === true &&
        stream.writableEnded !== true;

      if (
        (error || options?.destroyOnReturn !== false) &&
        (error === undefined || stream._readableState.autoDestroy) &&
        !preserveHalfOpenDuplex
      ) {
        destroyer(stream, null);
      } else {
        stream.off('readable', next);
        cleanup();
      }
    }
  }

  return createAsyncIterator;
})

// Ported for ep9 from Node.js lib/internal/fs/promises.js (v24.22.1, MIT:
// THIRD-PARTY-LICENSE, "Node.js").
//
// R2 (plans/STD-RUST.md section 4): stays TypeScript because FileHandle.prototype.readLines()
// returns an async iterable powered by an async generator; a host AsyncGenerator kind would
// exceed the 8 KB size rule for negligible gain. Loaded lazily on first readLines iteration
// via run_lib_ts.
(function (h: Ep9FsLinesHost): Ep9CreateLinesIterator { // ep9: host bridge
  'use strict';
  const { createDecoder, splitLines } = h; // ep9: host helpers

  async function* readLinesIterator(
    input: Ep9AsyncIterableChunkSource,
  ): AsyncGenerator<string, void, undefined> {
    const decoder: Ep9LinesDecoder = createDecoder(); // ep9: UTF-8 StringDecoder
    let rest = '';
    for await (const chunk of input) {
      const parts: string[] = splitLines(rest + decoder.write(chunk)); // ep9: no regex
      const last = parts.pop();
      rest = last !== undefined ? last : '';
      yield* parts;
    }
    rest += decoder.end();
    if (rest.endsWith('\r')) {
      rest = rest.slice(0, -1);
    } else if (rest === '') {
      return;
    }
    yield rest;
  }

  return readLinesIterator;
})

// Ported for ep9 from Node.js lib/internal/streams/operators.js and duplexify.js (v24.22.1, MIT:
// THIRD-PARTY-LICENSE, "Node.js").
//
// R2 (plans/STD-RUST.md section 4): stays TypeScript because an async generator host form requires a new VM
// object kind (~25 KB + ~11 KB body, see stream_iter.ts) vs 6 KB here. Speed, items per second against node with
// the same kind of engine (linux-x64, 200,000 items): map 2.9 (T0) and 2.0 (T1), filter 2.3 and 1.6, flatMap 2.6
// and 2.0, take 3.3 and 2.3, drop 3.0 and 2.3. In the profile of map the largest parts of the interpreter are 2.5,
// 2.3 and 2.2%: most of the time is in the stream and in the jobs, which are Rust. The checks of the arguments and
// all other operators are Rust too (node/stream/operators.rs). Loaded lazily at the first use via run_lib_ts.
(function (h: Ep9StreamOperatorsHost): Ep9StreamGenerators { // ep9: host bridge
  'use strict';
  const { kEmpty, AbortController, AbortSignal, AbortError, nextTick } = h; // ep9: host helpers
  const kEof = Symbol('kEof');

  async function* map(
    stream: AsyncIterable<unknown>, // ep9: an argument, not `this`
    fn: Ep9StreamMapper,
    options: Ep9StreamOperatorOptions | null | undefined,
    concurrency: number,
    highWaterMark: number,
  ): AsyncGenerator<unknown, void, undefined> {
    const signal = AbortSignal.any([options?.signal].filter(Boolean));
    const queue: unknown[] = [];
    const signalOpt = { signal };

    let next: (() => void) | null | undefined;
    let resume: (() => void) | null | undefined;
    let done = false;
    let cnt = 0;

    function onCatch(): void {
      done = true;
      afterItemProcessed();
    }

    function afterItemProcessed(): void {
      cnt -= 1;
      maybeResume();
    }

    function maybeResume(): void {
      if (resume && !done && cnt < concurrency && queue.length < highWaterMark) {
        resume();
        resume = null;
      }
    }

    async function pump(): Promise<void> {
      try {
        for await (const item of stream) {
          if (done) {
            return;
          }

          if (signal.aborted) {
            throw new AbortError();
          }

          let val: Promise<unknown>; // ep9: its own variable, for the type
          try {
            const result = fn(item, signalOpt);

            if (result === kEmpty) {
              continue;
            }

            val = Promise.resolve(result);
          } catch (err) {
            val = Promise.reject(err);
          }

          cnt += 1;

          val.then(afterItemProcessed, onCatch);

          queue.push(val);
          if (next) {
            next();
            next = null;
          }

          if (!done && (queue.length >= highWaterMark || cnt >= concurrency)) {
            await new Promise<void>((resolve) => {
              resume = resolve;
            });
          }
        }
        queue.push(kEof);
      } catch (err) {
        const val = Promise.reject(err);
        val.then(afterItemProcessed, onCatch);
        queue.push(val);
      } finally {
        done = true;
        if (next) {
          next();
          next = null;
        }
      }
    }

    pump();

    try {
      while (true) {
        while (queue.length > 0) {
          const val = await queue[0];

          if (val === kEof) {
            return;
          }

          if (signal.aborted) {
            throw new AbortError();
          }

          if (val !== kEmpty) {
            yield val;
          }

          queue.shift();
          maybeResume();
        }

        await new Promise<void>((resolve) => {
          next = resolve;
        });
      }
    } finally {
      done = true;
      if (resume) {
        resume();
        resume = null;
      }
    }
  }

  async function* flatMap(
    values: AsyncIterable<unknown>,
  ): AsyncGenerator<unknown, void, undefined> {
    for await (const val of values) {
      yield* val as AsyncIterable<unknown>; // ep9: the program gives it
    }
  }

  async function* drop(
    stream: AsyncIterable<unknown>,
    number: number,
    options: Ep9StreamOperatorOptions | null | undefined,
  ): AsyncGenerator<unknown, void, undefined> {
    if (options?.signal?.aborted) {
      throw new AbortError();
    }
    for await (const val of stream) {
      if (options?.signal?.aborted) {
        throw new AbortError();
      }
      if (number-- <= 0) {
        yield val;
      }
    }
  }

  async function* take(
    stream: AsyncIterable<unknown>,
    number: number,
    options: Ep9StreamOperatorOptions | null | undefined,
  ): AsyncGenerator<unknown, void, undefined> {
    if (options?.signal?.aborted) {
      throw new AbortError();
    }
    for await (const val of stream) {
      if (options?.signal?.aborted) {
        throw new AbortError();
      }
      if (number-- > 0) {
        yield val;
      }

      // Don't get another item from iterator in case we reached the end
      if (number <= 0) {
        return;
      }
    }
  }

  function fromAsyncGen(fn: Ep9DuplexBody): Ep9DuplexParts {
    let resolve: ((item: Ep9DuplexItem) => void) | null = null;
    const wait = (): Promise<Ep9DuplexItem> =>
      new Promise((done) => { // ep9: in place of PromiseWithResolvers
        resolve = done;
      });
    let promise: Promise<Ep9DuplexItem> | null = wait();
    const ac = new AbortController();
    const signal = ac.signal;
    const give = (item: Ep9DuplexItem): void => {
      const _resolve = resolve;
      resolve = null;
      _resolve!(item);
    };
    const value = fn(async function* (): AsyncGenerator<unknown, void, undefined> {
      while (true) {
        const _promise = promise;
        promise = null;
        const { chunk, done, cb } = await _promise!;
        nextTick(cb);
        if (done) return;
        if (signal.aborted) {
          throw new AbortError(undefined, { cause: signal.reason });
        }
        promise = wait();
        yield chunk;
      }
    }(), { signal });

    return {
      value,
      write(chunk, encoding, cb) {
        give({ chunk, done: false, cb });
      },
      final(cb) {
        give({ done: true, cb });
      },
      destroy(err, cb) {
        ac.abort(err);

        // If the source async iterator is waiting for the next write/final signal, unblock it so the
        // readable side can observe the abort and finish destroying.
        if (resolve !== null) {
          give({ done: true, cb() {} });
        }

        cb(err);
      },
    };
  }

  return { map, flatMap, drop, take, fromAsyncGen };
})

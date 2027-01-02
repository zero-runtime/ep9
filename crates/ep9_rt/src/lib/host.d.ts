// Typed host bindings for the embedded TypeScript files of `crates/ep9_rt/src/**/lib/`.
// Checked by `cargo xtask lib-types` (`crates/ep9_rt/src/tsconfig.lib.json`).

declare const EP9_RT_KEY: unique symbol;

/** The keep table `K` installed on `globalThis[Symbol.for("ep9.rt")]` (`src/keep.rs`). */
interface Ep9Keep {
  readonly serveMain: (ns: object) => void;
}

/** `globalThis` with the runtime keep-table slot (`src/keep.rs`). */
type Ep9Global = typeof globalThis & {
  readonly [EP9_RT_KEY]: Ep9Keep;
};

/**
 * Virtual specifier resolved by `ep9_rt::module::Loader` (`ENTRY_TOKEN`) to the program's
 * entry module when running `module/lib/entry.mts` or `module/lib/entry_serve.mts`.
 */
declare module "[ep9rt entry]" {
  export {};
}

/** Readable stream surface inspected by `node/lib/stream_iter.ts`. */
interface Ep9AsyncIterReadableState {
  readonly autoDestroy: boolean;
}

/** Stream passed into `createAsyncIterator` (`node/lib/stream_iter.ts`). */
interface Ep9AsyncIterStream {
  readonly destroyed?: boolean;
  readonly allowHalfOpen?: boolean;
  readonly writable?: boolean;
  readonly writableEnded?: boolean;
  readonly _readableState: Ep9AsyncIterReadableState;
  on(event: string, listener: (this: unknown) => void): unknown;
  off(event: string, listener: (this: unknown) => void): unknown;
  read(): unknown;
}

/** Options accepted by `Readable.prototype.iterator(options)` (`node/lib/stream_iter.ts`). */
interface Ep9StreamIterOptions {
  readonly destroyOnReturn?: boolean;
}

/** Host helpers supplied by `node/stream/readable.rs` to `node/lib/stream_iter.ts`. */
interface Ep9StreamIterHost {
  readonly nop: () => void;
  readonly eos: (
    stream: Ep9AsyncIterStream,
    options: { readonly writable: boolean },
    callback: (err?: unknown) => void,
  ) => () => void;
  readonly aggregateTwoErrors: (inner: unknown, outer: unknown) => unknown;
  readonly destroyer: (stream: Ep9AsyncIterStream, err: null) => void;
}

type Ep9CreateAsyncIterator = (
  stream: Ep9AsyncIterStream,
  options?: Ep9StreamIterOptions,
) => AsyncGenerator<unknown, void, undefined>;

/** UTF-8 string decoder used by `node/lib/fs_lines.ts`. */
interface Ep9LinesDecoder {
  write(chunk: Uint8Array | string): string;
  end(): string;
}

/** Async-iterable chunk source passed to `readLinesIterator` (`node/lib/fs_lines.ts`). */
interface Ep9AsyncIterableChunkSource {
  [Symbol.asyncIterator](): AsyncIterator<Uint8Array | string>;
}

/** Host helpers supplied by `node/fs/handle.rs` to `node/lib/fs_lines.ts`. */
interface Ep9FsLinesHost {
  readonly createDecoder: () => Ep9LinesDecoder;
  readonly splitLines: (text: string) => string[];
}

type Ep9CreateLinesIterator = (
  input: Ep9AsyncIterableChunkSource,
) => AsyncGenerator<string, void, undefined>;

/** Host helpers supplied by `node/fs/glob/walk.rs` to `node/lib/fs_glob.ts`. */
interface Ep9FsGlobHost {
  /** The steps of a walk: the next names (or entries); undefined at the end. */
  readonly start: (pattern: unknown, options: unknown) => Ep9FsGlobStep;
}

type Ep9FsGlobStep = () => Promise<unknown[] | undefined> | unknown[] | undefined;

type Ep9FsGlob = (
  pattern: unknown,
  options: unknown,
) => AsyncGenerator<unknown, void, undefined>;

/** What `open` of `Ep9FsWatchHost` gives: a record of `node/fs/watcher/queue.rs`. */
type Ep9FsWatchState = object;

/** Host helpers supplied by `node/fs/watcher/queue.rs` to `node/lib/fs_watch.ts`. */
interface Ep9FsWatchHost {
  readonly open: (filename: unknown, options: unknown) => Ep9FsWatchState;
  readonly wait: (state: Ep9FsWatchState) => Promise<void>;
  readonly take: (state: Ep9FsWatchState) => unknown;
  readonly end: (state: Ep9FsWatchState) => void;
  readonly aborted: (state: Ep9FsWatchState, throws?: boolean) => boolean;
  readonly tree: (filename: unknown, options: unknown) => AsyncIterable<unknown> | undefined;
}

type Ep9FsWatch = (
  filename: unknown,
  options?: object,
) => AsyncGenerator<unknown, void, undefined>;

/** Readable.prototype surface used by `node/lib/stream_from.ts`. */
interface Ep9ReadableProtoAsyncIter {
  [Symbol.asyncIterator](this: unknown): AsyncIterable<unknown>;
}

/** Host helpers supplied by `node/stream/pipeline.rs` to `node/lib/stream_from.ts`. */
interface Ep9StreamFromHost {
  readonly Readable: {
    readonly prototype: Ep9ReadableProtoAsyncIter;
  };
}

type Ep9FromReadable = (val: unknown) => AsyncGenerator<unknown, void, undefined>;

/** A reporter of `node:test`, for `node/lib/test_reporters.ts`. */
type Ep9TestReporter = (source: AsyncIterable<object>) => AsyncGenerator<unknown, void, undefined>;

interface Ep9TestReporters {
  readonly dot: Ep9TestReporter;
  readonly junit: Ep9TestReporter;
  readonly tap: Ep9TestReporter;
  readonly v8: Ep9TestReporter;
}

/** What `test_runner/report.rs` and `test_runner/wire.rs` do for the loops of the reporters. */
interface Ep9TestReportersHost {
  readonly begin: (reporter: string) => object;
  readonly step: (state: object, event: object) => unknown[];
  readonly end: (state: object) => unknown[];
  readonly message: (event: object) => object;
}

/** An AbortSignal as `node/lib/stream_operators.ts` sees it. */
interface Ep9OperatorSignal {
  readonly aborted: boolean;
  readonly reason: unknown;
}

/** Options of the operators of a Readable. */
interface Ep9StreamOperatorOptions {
  readonly signal?: Ep9OperatorSignal | null;
}

type Ep9StreamMapper = (value: unknown, options: { readonly signal: Ep9OperatorSignal }) => unknown;

/** What `Duplex.from(fn)` gives to `fn`, one for each write. */
interface Ep9DuplexItem {
  readonly chunk?: unknown;
  readonly done: boolean;
  readonly cb: () => void;
}

type Ep9DuplexBody = (
  source: AsyncGenerator<unknown, void, undefined>,
  options: { readonly signal: Ep9OperatorSignal },
) => unknown;

interface Ep9DuplexParts {
  readonly value: unknown;
  write(chunk: unknown, encoding: unknown, cb: () => void): void;
  final(cb: () => void): void;
  destroy(err: unknown, cb: (err: unknown) => void): void;
}

/** Host helpers supplied by `node/stream/operators.rs` to `node/lib/stream_operators.ts`. */
interface Ep9StreamOperatorsHost {
  readonly kEmpty: symbol;
  readonly AbortController: new () => {
    readonly signal: Ep9OperatorSignal;
    abort(reason: unknown): void;
  };
  readonly AbortSignal: { any(signals: readonly unknown[]): Ep9OperatorSignal };
  readonly AbortError: new (message?: undefined, options?: { readonly cause: unknown }) => Error;
  readonly nextTick: (f: () => void) => void;
}

interface Ep9StreamGenerators {
  readonly map: (
    stream: AsyncIterable<unknown>,
    fn: Ep9StreamMapper,
    options: Ep9StreamOperatorOptions | null | undefined,
    concurrency: number,
    highWaterMark: number,
  ) => AsyncGenerator<unknown, void, undefined>;
  readonly flatMap: (
    values: AsyncIterable<unknown>,
  ) => AsyncGenerator<unknown, void, undefined>;
  readonly drop: Ep9StreamCounted;
  readonly take: Ep9StreamCounted;
  readonly fromAsyncGen: (fn: Ep9DuplexBody) => Ep9DuplexParts;
}

type Ep9StreamCounted = (
  stream: AsyncIterable<unknown>,
  number: number,
  options: Ep9StreamOperatorOptions | null | undefined,
) => AsyncGenerator<unknown, void, undefined>;

/** Minimal `%Promise%` constructor surface without `any`, for `node/lib/timers_interval.ts`. */
interface Ep9PromiseCtor {
  new <T>(
    executor: (
      resolve: (value: T | PromiseLike<T>) => void,
      reject: (reason?: unknown) => void,
    ) => void,
  ): Promise<T>;
  reject(reason?: unknown): Promise<never>;
}

/** AbortSignal surface observed by `node/lib/timers_interval.ts`. */
interface Ep9AbortSignalLike {
  readonly aborted: boolean;
  readonly reason: unknown;
  removeEventListener(type: string, listener: (() => void) | undefined): void;
}

/** Options object passed to `timers/promises.setInterval` (`node/lib/timers_interval.ts`). */
interface Ep9TimerOptions {
  readonly signal?: Ep9AbortSignalLike;
  readonly ref?: boolean;
}

/** Host helpers supplied by `node/timers_promises.rs` to `node/lib/timers_interval.ts`. */
interface Ep9TimersIntervalHost {
  readonly startInterval: (callback: () => void, after?: number) => object;
  readonly clearInterval: (timer: object | undefined) => void;
  readonly unref: (timer: object) => void;
  readonly SafePromise: Ep9PromiseCtor;
  readonly kEmptyObject: Ep9TimerOptions;
  readonly validateNumber: (value: unknown, name: string) => void;
  readonly validateObject: (value: unknown, name: string) => void;
  readonly validateAbortSignal: (value: unknown, name: string) => void;
  readonly validateBoolean: (value: unknown, name: string) => void;
  readonly abortError: (cause: unknown) => Error;
  readonly addAbort: (signal: Ep9AbortSignalLike, listener: () => void) => void;
}

type Ep9TimersPromisesSetInterval = (
  after?: number,
  value?: unknown,
  options?: Ep9TimerOptions,
) => AsyncGenerator<unknown, void, undefined>;

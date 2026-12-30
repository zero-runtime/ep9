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

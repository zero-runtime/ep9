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

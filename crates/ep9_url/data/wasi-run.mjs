// ep9 code, not ported from ada-url (R38 section 5.2: the node:wasi runner of the wasm32 twin tests).
//
// The cargo runner of the wasm32 SIMD twin tests (phase U5b): cargo runs
// `node crates/ep9_url/data/wasi-run.mjs <test.wasm> <libtest args>` when
// CARGO_TARGET_WASM32_WASIP1_RUNNER names it (the ep9_url wasm32 step of the rt job in
// .github/workflows/ci.yml, simd128 off and on). It runs the module under node:wasi (WASI
// preview 1) and exits with the module's exit code.
//
//   args      the test binary, then the arguments cargo gives (the filter, --test-threads, ...)
//   env       only EP9_SIMD, EP9_URL_SIMD_TWIN_N and RUST_BACKTRACE pass through
//   files     none: the twin tests read no file (no preopen)
//   memory    a module that imports its memory (wasm32-wasip1-threads) gets a new one with the
//             limits of its import section, and a thread-spawn that fails: on wasm, libtest runs
//             every test on the main thread
//
// Not a test of its own: a module that fails to load or traps exits non-zero, so the CI step
// fails.
import { readFile } from 'node:fs/promises';
import process from 'node:process';
import { WASI } from 'node:wasi';

const PASS_ENV = ['EP9_SIMD', 'EP9_URL_SIMD_TWIN_N', 'RUST_BACKTRACE'];

// The limits of the first memory import of a module (WebAssembly binary format 1.0, section
// 2: the import section), or null when the module imports no memory.
function memoryImport(bytes) {
  let at = 8; // magic and version
  const u32 = () => {
    let value = 0;
    let shift = 0;
    let byte;
    do {
      byte = bytes[at++];
      value |= (byte & 0x7f) << shift;
      shift += 7;
    } while (byte & 0x80);
    return value >>> 0;
  };
  const skipName = () => {
    const len = u32();
    at += len;
  };
  while (at < bytes.length) {
    const id = bytes[at++];
    const size = u32();
    const end = at + size;
    if (id === 2) {
      for (let n = u32(); n > 0; n--) {
        skipName();
        skipName();
        const kind = bytes[at++];
        if (kind === 0) {
          u32(); // a function: its type index
        } else if (kind === 1) {
          at++; // a table: its reference type, then its limits
          const flags = bytes[at++];
          u32();
          if (flags & 1) u32();
        } else if (kind === 2) {
          const flags = bytes[at++];
          const initial = u32();
          const maximum = flags & 1 ? u32() : undefined;
          return { initial, maximum, shared: (flags & 2) !== 0 };
        } else if (kind === 3) {
          at += 2; // a global: its value type and mutability
        } else if (kind === 4) {
          at++; // a tag: its attribute and type index
          u32();
        } else {
          throw new Error(`wasi-run: import kind ${kind} at byte ${at - 1}`);
        }
      }
      return null;
    }
    at = end;
  }
  return null;
}

const [file, ...args] = process.argv.slice(2);
if (!file) {
  console.error('usage: node wasi-run.mjs <module.wasm> [args...]');
  process.exit(2);
}
const env = {};
for (const name of PASS_ENV) {
  if (process.env[name] !== undefined) env[name] = process.env[name];
}
const bytes = await readFile(file);
const wasi = new WASI({ version: 'preview1', args: [file, ...args], env, returnOnExit: true });
const module = await WebAssembly.compile(bytes);
const imports = wasi.getImportObject();
const limits = memoryImport(bytes);
let memory = null;
if (limits) {
  memory = new WebAssembly.Memory(limits);
  imports.env = { memory };
  imports.wasi = { 'thread-spawn': () => -1 };
}
const instance = await WebAssembly.instantiate(module, imports);
const started = memory ? { exports: { memory, _start: instance.exports._start } } : instance;
process.exitCode = wasi.start(started) ?? 0;

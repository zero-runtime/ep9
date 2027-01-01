# rolldown-plugin-ep9

A Rolldown plugin that makes one ep9 bytecode unit (`.ep9u`) for each chunk of an `es` build, with
`ep9c build --bytecode`, and an index `units.json` beside the units. R39 ticket A-4 (TC-5), the
build half. The run half is `ep9 run --unit-dir <build dir>/.ep9u <entry>` (R40 W3-3, "Run" below).

```text
 rolldown build (plugins: [ep9Units()])
   | writeBundle, after Rolldown wrote every file      hook { order: post, sequential: true }
   v
 format es only; for each chunk file of the build directory (at most `jobs` at one time):
   sha256(file) -> ep9c build --bytecode ./<file> --module -o ./.ep9u/<file>.ep9u -> sha256(file) again
 then .ep9u/units.json (version 1), written last, by a temp file and a rename
   v
 <build dir>/.ep9u/<chunk file name>.ep9u   one unit for each chunk   +   units.json   +   .ep9-units
```

- The plugin is plain ESM with no runtime dependency. It needs node `^20.19.0 || >=22.12.0` (the
  Rolldown line) and an `ep9c` binary of the engine build that will run the units.
- It gives `ep9c` only the path of a chunk file that Rolldown wrote, never a text (KR-2). The unit
  holds the file's bytes (its `source` section) and the bytecode.
- It writes only below `<build dir>/<unitDir>`. It starts only `ep9c`, with no shell.

## Use

```js
// rolldown.config.mjs
import ep9Units from "rolldown-plugin-ep9";

export default {
  input: { main: "src/main.js" },
  output: { dir: "dist", format: "es" },
  plugins: [ep9Units({ ep9c: "/path/to/ep9c" })],
};
```

The package is private (not on npm). Import it by path: `tools/rolldown-plugin-ep9/index.mjs`.

## Options

| Option | Default | Check |
|---|---|---|
| `ep9c` | the env `EP9C`, else `ep9c` (found on PATH) | a string that is not empty. A path (it has a `/`, on Windows also a `\`, or is absolute) is made absolute from the process directory when the plugin is made. A bare name is looked up in the absolute folders of PATH at each run, never in the build directory (on Windows with `.com` and `.exe`, as libuv does) |
| `unitDir` | `.ep9u` | a relative folder below the build directory: `/` parts only; no empty, `.` or `..` part; not absolute (also no drive form); no backslash |
| `jobs` | the lower of 4 and `os.availableParallelism()` | an integer 1-64: the most `ep9c` processes at one time |
| `strict` | `true` | `true`: one chunk with no unit fails the build, and the unit folder is removed (no `units.json`). `false`: one warning for each such chunk, and `"unit": null` in its entry |
| `timeoutMs` | 120000 | an integer 1000-3600000: the time limit of each `ep9c` process |
| `baseline` | `false` | `true`: `ep9c build --baseline`, so each unit also has native code for the target of that `ep9c`. An `ep9` that runs with no JIT (`ep9 run --jitless`) runs it, any other one runs the bytecode of the same unit |
| `facts` | none | with `baseline`: a file of `ep9 run --facts-out <file>`. Only the functions that this run needed get native code, so the units are smaller and mostly faster. A relative name is resolved from the process directory. A chunk that is not in the file gets the choice with no facts, and a warning |

Native code for the functions that count takes 2 builds with the same input:

```sh
rolldown -c                                                  # the chunks
ep9 run --facts-out app.facts dist/app.js                    # a typical run, which ends by itself
rolldown -c                                                  # with baseline: true, facts: "app.facts"
ep9 run --jitless --unit-dir dist/.ep9u dist/app.js
```

An unknown option name or a bad value throws when the plugin is made.

The build directory is `output.dir`, else the folder of `output.file`, else `dist` (Rolldown's
default when neither is set). A relative one is resolved from the build's `cwd` option, as
Rolldown does (else from the process directory). Each chunk file must be in the build directory,
else the build fails before anything is removed or written.

At each build the plugin removes the unit folder and makes it again, so the units of chunks that
are gone are gone too. It removes only a unit folder that it made: an existing unit folder that
is not empty and has no `units.json` and no `.ep9-units` mark of this plugin fails the build,
and its files stay (remove it by hand, or set another `unitDir`). When the unit folder, or a
folder on its way, is a link or not a folder, the build fails and nothing is written. These fail
the build before any process starts: a chunk name that is not a safe relative path; a chunk or
an asset in the unit folder (for example `unitDir: "assets"` with Rolldown's default
`assetFileNames`); a unit name that is the folder of another unit (chunks `a.js` and
`a.js.ep9u/b.js`), or a first unit folder named `units.json` or `.ep9-units`. Names are compared
without case.

The stderr lines of `ep9c` (for example its warning in a build from a dirty tree) come to Rolldown
as warnings, each different line once.

## Run

```sh
ep9 run --unit-dir dist/.ep9u dist/main.js                  # each chunk runs from its unit
ep9 run --load-stats --unit-dir dist/.ep9u dist/main.js     # and prints the counts to stderr
```

`ep9` still reads the text of each chunk and compares it with the source text inside the unit. A unit
that does not fit (the chunk changed, another `ep9` build, a damaged or a missing file) gives one
warning line, and that chunk is compiled from its text: the program runs the same. A bad or missing
`units.json` gives one warning, and every chunk is compiled. `--load-stats` ends with
`load-stats: compiles 0` when every file came from its unit.

A unit is code, as a native addon is. `ep9` checks that a unit is whole and belongs to the build and the
text; it cannot check who wrote it or that its bytecode is that of the text. Run only units that you
built, and keep the unit folder as safe as the chunks.

## `units.json`, version 1

```json
{
  "format": "ep9-units",
  "version": 1,
  "goal": "module",
  "root": "..",
  "units": [
    {
      "file": "chunks/shared.js",
      "unit": "chunks/shared.js.ep9u",
      "sha256": "<64 hex: the chunk file bytes>",
      "entry": false,
      "imports": [],
      "dynamicImports": []
    }
  ]
}
```

- `root`: the build directory, relative to the unit folder. `file`: the chunk name, relative to
  the build directory. `unit`: the unit, relative to the unit folder (`null`: no unit, only with
  `strict: false`).
- `sha256`: the SHA-256 of the chunk file bytes. This is the unit's source hash, so a reader can
  see a chunk that changed after the build.
- `entry`: Rolldown's `isEntry`. `imports` and `dynamicImports`: Rolldown's lists in its order,
  with only the names of chunks of this build (an external id is left out).
- `units` is sorted by `file`; the key order is fixed; 2 spaces and one newline at the end. No
  time, no host name and no absolute path: two builds of one input in two folders give equal bytes.
- Version 1 is read by `ep9 run --unit-dir` (`crates/ep9_cli/src/units.rs`): `file` and `unit` by the
  same path rules, `root` of `..` parts only, and no link out of the unit folder; it does not read
  `sha256`. Ticket A-6 (TC-8) can add fields under a new version.

## Limits

| Limit | Why |
|---|---|
| Only `es` output gets units. For `cjs`, `iife` and `umd` the plugin gives one warning and writes nothing | A unit goal is Script, Module or Eval; a CommonJS chunk is not Script goal code |
| One `ep9c` process for each chunk | `ep9c --out-dir` names units by file stem in one flat folder, so `a.js` and `chunks/a.js` would clash. An app with hundreds of chunks pays one process start for each; `jobs` runs them side by side |
| A unit binds to the engine build id and target of the `ep9c` that made it | Another `ep9` build reads the unit's source text and compiles it again |
| A chunk gets no HINTED facts | H37-Q7: v1 joins hints on the original sources, not on chunks. PROFILED facts need no join |
| A module with a top-level `await` can fail in `ep9c` | The front end marks it unsupported in one place; use `strict: false` to keep the build |
| Two `es` outputs into one build directory share the unit folder | The second output removes the units of the first |
| One plugin object in two builds at one time with two `cwd` values | The plugin keeps the `cwd` of the last `buildStart`; make one plugin object for each build |
| `.ep9u` is a dot folder | Some deploy tools skip dot folders: set `unitDir` to a folder that no output file uses (the plugin refuses a unit folder that holds a chunk, an asset or files it did not make) |
| A unit is `<chunk name>.ep9u` | Chunk names where one unit name is the folder of another (`a.js` and `a.js.ep9u/b.js`) fail the build |
| A build stopped while `ep9c` runs, or a `units.json` write that fails, leaves units and no `units.json` | Each build writes the mark `.ep9-units` (`{"format":"ep9-units","version":1}`) in the new unit folder before any unit, so the next build knows the folder as its own and replaces it |

## Tests

| Layer | File | What | Needs |
|---|---|---|---|
| T1 | `test/unit.test.mjs` | 18 tests of the logic with a fake runner in place of `ep9c` | node |
| T2 | `test/e2e.test.mjs` | the pinned app of `test/app` (4 chunks) built by Rolldown 1.5.0 with the real `ep9c`: 4 units, `ep9c inspect` says `outcome: load` for each | the Rolldown pin, an `ep9c` build |
| T3 | `test/run.test.mjs` | the same app on `ep9 run --unit-dir`: node's output with `compiles 0`; a changed chunk gives 1 warning; with `baseline`, the native code of 2 chunks runs under `--jitless`, also when `facts` of a run chose it | as T2, and an `ep9` build |

```sh
bash scripts/rolldown-plugin-test.sh --t1-only     # T1 (node only)
bash scripts/sync-rolldown.sh                      # the Rolldown pin (the only network step)
bash scripts/rolldown-plugin-test.sh               # T1, T2 (debug ep9c), T3 (debug ep9)
bash scripts/rolldown-plugin-test.sh --release     # T1, T2 and T3 with the release builds
```

The builds need `bash scripts/sync-oxc.sh`, `sync-regress.sh` and `sync-icu4x.sh` first. The tests
write only below `target/` (`target/tmp/rolldown-plugin-ep9/`). Time guards: each test (T1 30 s,
T2 and T3 120 s), each child process and Rolldown build, and each whole file (`fileGuard` of
`test/helpers.mjs`: T1 60 s, T2 and T3 180 s; `node --test --test-timeout` limits each test only). The
script runs `node --test --test-force-exit`, so a handle that a test leaves does not hold the run. CI runs T1, T2 and T3 (debug) in the
job `rolldown-plugin` of `.github/workflows/ci.yml`, on the 4 targets.

## The Rolldown pin

`pins.txt` holds 7 lines: `rolldown`, its 2 dependencies and the bindings of the 4 CI hosts, each
with its sha512. `scripts/sync-rolldown.sh` fetches the lines of this host from the npm registry,
checks each sha512, and unpacks them to `third_party/rolldown-npm/node_modules` (git-ignored). No
`npm`, no `package-lock.json` and no `node_modules` in this folder. T2 loads Rolldown by file URL
from there.

### Move the pin

1. `npm info rolldown version`; then `npm info rolldown@<v> dependencies optionalDependencies`.
2. For `rolldown`, each dependency and the 4 bindings (`darwin-arm64`, `linux-arm64-gnu`,
   `linux-x64-gnu`, `win32-x64-msvc`): `npm info <name>@<v> dist.integrity`, into `pins.txt`.
3. `bash scripts/sync-rolldown.sh`; then `bash scripts/rolldown-plugin-test.sh` (on a host with an
   `ep9c` build: the VM queue or CI).
4. Test E1 checks the Rolldown version and the chunk names, sizes and sha256 of
   `test/app/expected.json`: set the new version there, and the new chunk values when Rolldown
   writes other chunk bytes. Set the `peerDependencies` range of `package.json`.

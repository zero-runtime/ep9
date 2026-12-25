# tools/m4-tools

The gate of M4 exit 3 ([07-runtime](../../docs/plan/07-runtime.md) section 6): `tsc` of
typescript 6.0.3 builds hono, and prettier 3.10.2 formats 100 files. The output must be equal to
that of node 24.22.1. The pins are in [research 33](../../docs/research/33-m4-pins.md) (P3, P4).

This page fixes the form of the report, so that the runner (`run.mjs` here) and the reader
(`cargo xtask m4-exit --tools <target>=<report>`, parts 3a and 3b) can be made apart from each
other. One report is one JSON file for one target.

## The report

```json
{
  "tool": "tools/m4-tools/run.mjs",
  "form": 1,
  "target": "linux-x64",
  "commit": "<40 hex digits>",
  "dirty": false,
  "tree": { "crates": "<git id>", "Cargo.lock": "<git id>" },
  "forks": "<the text of fork_attest regress icu4x oxc>",
  "engine": "commit <40 hex digits> clean",
  "build": "features jit,rx1; preset jit",
  "node": "v24.22.1",
  "runs": [
    {
      "gate": "tsc",
      "mode": "T0",
      "flags": [],
      "package": "typescript@6.0.3",
      "integrity": "sha512-...",
      "input": "honojs/hono@5ca49b0720755c585c9a9835f0a479ceea36fb52",
      "shim": false,
      "status": 0,
      "node_status": 0,
      "same_stdout": true,
      "files": 376,
      "same": 376,
      "differ": [],
      "missing": [],
      "extra": [],
      "ms": 11294,
      "node_jitless_ms": 12522
    },
    { "gate": "prettier", "mode": "T0", "package": "prettier@3.10.2", "input": "sha256 6b41f369..." }
  ]
}
```

| Field | What |
|---|---|
| `target` | `linux-x64`, `linux-arm64`, `macos-arm64` or `windows-x64`: the CI matrix name, not a host name |
| `commit`, `dirty` | `git rev-parse HEAD`; true if `git status --porcelain --untracked-files=no` prints a line |
| `tree` | `git rev-parse HEAD:<path>` of each path that `scripts/m4-exit-log.sh --paths` prints (a path that HEAD does not have is left out). A CI run on a merge commit is read by these ids |
| `forks` | one line: `. scripts/sync-lib.sh; root=$PWD; fork_attest regress icu4x oxc` |
| `engine`, `build` | from `ep9 --version`: the text behind `ep9 build: `, and the `features` line. The engine line must say `clean` and name `commit` |
| `runs` | one entry for each gate and mode. `mode` is `T0` (default flags) or `T1` (`--tier=baseline`); a `T0` entry of each gate is needed. Every other entry that is there must hold too |
| `package`, `integrity` | the npm name and version, and the sha512 of the tarball that was unpacked |
| `input` | tsc: `honojs/hono@<commit>`. prettier: `sha256 <hash of the list of 100 paths>` |
| `shim` | true if a script stood in for missing functions of node. Such a run is a trial and never passes |
| `files` | how many files node wrote: 376 for tsc, 100 for prettier. The reader knows both numbers |
| `same` | how many of them ep9 wrote with the same bytes |
| `differ`, `missing`, `extra` | paths, at most 20 of each: other bytes, not written by ep9, written by ep9 only |
| `ms`, `node_jitless_ms` | the wall time of one run each. For the reader's text only; no line of the exit reads a time |

A run that ep9 cannot finish is an entry too: `status` is not 0 (or null if a signal ended it),
`same` counts what was written, and `why` (optional) has the first line of its error.

The reader takes all paths, texts and numbers as data. A report in another `form` reads OPEN.

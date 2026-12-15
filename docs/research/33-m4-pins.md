# R33: the M4 gate pins (2026-12-08)

- **Date.** 2026-12-08 (+0800). The pins of the inputs of the M4 exit items 3, 4 and 8a, and the npm list of the M6 gate: what each gate runs, at which version, commit or hash, and in which pin file.
- **Method.** 2 proposals (`S/m2/m16/fwd/w8/m4pins/pins-a.md`, `S/m2/m16/fwd/w8/m4pins/pins-b.md`; not in the repo) were checked (`S/m2/m16/fwd/w8/m4pins/check.md`), and this file merges them after the check. Every version, commit, hash and count below was read again with public reads. Fixes from the check are marked "(fixed)". No pin file is made by this research: the pin files land with the lane PRs.
- **Decided.** The open questions at the end are answered by the orchestrator in DL row M4-PINS (2026-12-08): the subset rules and the reference rule (plain node 24.22.1 is the one reference).
- **Marks.** M = measured or read today, D = derived, G = guess.

## Table of pins

| # | Exit | Pin | Exact value | Hash or id | Pin file (new) |
|---|---|---|---|---|---|
| P1 | 4 | node/test + node's WPT + runner | node v24.22.1, commit ce7aaf1cee78b8cf0ce17364260535c418d3ed26 | tarball .tar.xz sha256 4f5379796280cdaeb0c2f358fd04b6a16cc4fb7dfa83b5a8c91a9d963b435231; tree test/ 1b3c6aab...; test/parallel 64e2900a... | `third_party/node-test.commit`, `scripts/sync-node-test.sh` |
| P2 | 4 | WPT url + encoding | rides P1 (versions.json: url c23755a1..., encoding 1ac8deee..., resources 6a2f3223..., common dbd64815..., interfaces 3f15e5c0...) | same commit as P1 | none |
| P3 | 3 | tsc | typescript 6.0.3 + honojs/hono at 5ca49b0720755c585c9a9835f0a479ceea36fb52 | sha512-y2TvuxSZ...CxqWcdBw== | `third_party/npm-pins.txt` (+ existing `hint-hono.commit`) |
| P4 | 3 | prettier | prettier 3.10.2 + a 100-file list from the same hono commit | sha512-VQGIFOC0...yHCDNDQ==; list sha256 6b41f369a9f24efdd78e477f6ea75eae956573f46650f263f322d9b5a08050a6 | `third_party/npm-pins.txt`, `tools/m4-pins/prettier-100.txt` |
| P5 | 8a | typescript.js + 1 call | typescript 5.9.3, `lib/typescript.js` 9,112,572 B | file sha256 3ae902c92cc44dace175c0e69e13a4b0899f6983c6121d76b9ab8dd5795e7675; tarball sha512-jl1vZzPD...TgSw== | `third_party/npm-pins.txt` |
| P6 | M6 | npm top 1,000 (not an M4 gate) | npm-high-impact 1.13.0 (2026-06-08), first 1,000 of `topDownload` | sha512-Dngjb2fy...VETA== | `expectations/npm-top1000.txt`, `scripts/sync-npm-top.sh`; make at M6 |

Full integrity strings are in `third_party/npm-pins.txt` (draft below). The line's form is copied: a one-line `.commit` file for git inputs (`third_party/test262.commit`, `tsrs.commit`), and `<name> <version> <sha512>` lines for npm inputs (`tools/hint-set/groups/*/types.txt`). `/third_party/*/` is git-ignored, so the checkouts do not enter the repo; the `.commit` and `.txt` files do.

## P1. node/test (exit 4)

- Source: github.com/nodejs/node. Tag v24.22.1 is an annotated tag (d0128511...); the peeled commit is ce7aaf1c... (M, git ls-remote). I fetched the tag again: `test/` tree 1b3c6aab..., `test/parallel` 64e2900a... (M, equal to pins-a).
- Why 24.22.1: it is the reference node of the runtime lane (RT-S3: `process.version` v24.22.1, "plain node 24.22.1 is the one reference"; CI `setup-node` 24.22.1) (M). (fixed) pins-a cited "DL R5" for the version. R5 says "plain node"; the number is in RT-S3.
- Gap (M): `third_party/shells.toml` still pins node 24.22.0 (commit f14cd3aa...). See open question 1.
- Newest 24.x: v24.23.0 (2026-11-30), commit 77ab9454... (M). Not used: a newer test file can test a feature that 24.22.1 lacks.
- Fetch (D): `scripts/sync-node-test.sh`, a sparse form of `sync_dep`: `git fetch --depth 1 --filter=blob:none origin <sha>`, `sparse-checkout set test/common test/fixtures test/parallel test/wpt`, detached checkout, stamp = commit + patch hash. Reason: `sync_dep` fetches the full tree; a node tree is large (G: hundreds of MB; my size read did not finish).
- Subset rule (D), at the tag, `test/parallel`, `.js` only: `test-<m>-*.js` or `test-<m>.js` for m in process, buffer, events, timers, path, fs, url, util, os, module, assert, console, vm, worker; plus `test-event-emitter-*.js` for events. Counts (M, re-read from the tag tree): 880 by the strict plan words + 7 bare names + 26 event-emitter = 913 before exclusions (D). Whole `test/parallel`: 4,183 `.js` + 456 `.mjs`/`.cjs` test files. `test/sequential`: 112 `test-*.js` (fixed; pins-a said 121).
- Pass rule (D): one file = one process, cwd `test/parallel`, exit 0 inside a timeout (G: 60 s). Gate = passed / (913 - ADR exclusions) >= 0.80. Report both numbers. A file that fails under plain node 24.22.1 in the same harness is out (needs a 4th exclusion reason).
- Risk (M): `test/common/index.js` requires `net` and `worker_threads` at the top (lines 27 and 32), plus `child_process` inside functions. `net` is M6; `worker_threads` is M4 W8 and not merged. Nearly every test starts with `require('../common')`. A patch `third_party/patches/node-test/0001-lazy-net.patch` (the line already applies patches in `sync_dep`) or a harness stub is needed before any count (D). (fixed) pins-a named only `net`.

## P2. WPT url + encoding (exit 4)

- Finding (M): the node tag carries WPT (`test/fixtures/wpt`, `versions.json` has one WPT commit per dir), the runner (`test/common/wpt.js`) and the status files (`test/wpt/status/url.cjs`, `encoding.json`); `test/wpt/test-url.js` and `test-encoding.js` run `url` and `encoding`. So the WPT pin is P1: no new git pin (D). Fallback: WPT HEAD 1badaf6db1df19325ee0c7c1a21c393da18d1936 (M, today); not proposed, since the status files may not match it.
- Gate dirs (D): `url` and `encoding` only (plan: "WPT url and encoding"). Spec files at the pin: url 28, encoding 40 = 68 (M, re-read). Report-only dirs (M): dom/events 16, structured-clone 1, timers 6, console 8, dom/abort 5.
- Subset rule (fixed, D): drop a spec only when node's status file skips it for a DOM reason. In the status files that is 10 files: url 3 (`javascript-urls`, `percent-encoding` need document.body; `url-setters-a-area` "already tested" in `url-setters.any.js`); encoding 7 (`idlharness-shadowrealm`, `replacement-encodings`, `unsupported-encodings`, `invalid-realm`, `realms`, `single-byte-decoder`, `unsupported-labels`). Gate set = 58 files (D). Skips for a node limit stay in: iso-2022-jp, 3 iso-8859-16 files, gbk, gb18030 (6 files).
- Unit (D): a file passes when all its subtests pass. 90% of 58 = 52.2, so 53 must pass: at most 5 fail. (fixed) pins-a said "at most 6 of 68" and ignored its own skip rule. Also report the subtest ratio. File or subtest is a call for the owner.
- Risk (M, README): `TextDecoder` decodes utf-8, utf-16le, utf-16be only; other labels throw. Most legacy-encoding specs fail until more decoders exist. 6 files are node skips that ep9 must pass for real (D).
- Fetch: as P1.

## P3. tsc (exit 3)

- typescript 6.0.3: tarball 4,515,854 B, sha512 matches the registry (M, I downloaded it). `latest` on npm is 7.0.2, the native compiler with no `lib/typescript.js` (M); 6.0.3 is the last JS tsc. Do not move to 7.x. Tag v6.0.3 = 050880ce... = `third_party/hint-typescript.commit` (M).
- Project: hono at `third_party/hint-hono.commit` (5ca49b07..., 2026-10-17, M). Types: @types/node 24.13.6 and undici-types 7.18.2 (sha512 as in `tools/hint-set/groups/hono/types.txt`; I re-computed both tarball hashes: equal, M). Note: the @types/node tarball root dir is named "node v24.13"; unpack with `--strip-components=1` as `sync-hint-set.sh` does.
- Command (M, I ran it, rc 0 twice): `tsc -p tsconfig.pin.json`, a file that extends `tsconfig.build.json` with `typeRoots` at the pinned types, `declaration: true`, `noEmit: false`, `outDir` a new dir. Result on node: 376 files, 1,984 KB, same tree hash twice (M, equal to pins-b). The template is kept as `tools/m4-pins/tsconfig.pin.json`; the run copies it into the checkout (D).
- Compare (D): same sorted path list, same sha256 per file, same exit code (0), same stdout (empty).
- Risk: needs CJS, `fs`, `process`, `path` (RT S2-S3). Open: hono is one project; "2b warm tsc" may want a second, smaller one.

## P4. prettier (exit 3)

- "100" means 100 files (07-runtime line 164; no list in the plan) (M). prettier 3.10.2 = `latest` (M); tarball 3,319,286 B, sha512 matches (M, downloaded). Tag 3.10.2 -> commit 8a71c996... (M). 4.0.0-alpha.13 is `next`; not used.
- List rule (D): in a hono checkout at the pin, `LC_ALL=C`, first 75 `src/*.ts` (no `.test.`, no `.d.ts`), 10 `*.json`, 8 `*.md`, 7 `*.yml`, from `git ls-files`, sorted. I re-ran it: 100 lines, 264,130 B, list sha256 6b41f369... (M, equal to pins-b).
- Run (M, I ran it, rc 0): copy to a new dir; `prettier --no-config --no-editorconfig --write <files>`. 85 of 100 files change, so the test has bite (M, re-run). Compare: sha256 of each file; trees equal.
- Risk: the bin is `.cjs`, the plugins load by dynamic `import()` (G: needs ESM loading). Open: hono has no CSS/HTML/Vue; add them? (owner call).

## P5. typescript.js + 1 call (exit 8a)

- typescript 5.9.3 (the 9.1 MB of `startup-set.txt` and plan 09): tarball 4,377,468 B, sha512 matches the registry and `startup-set.txt` (M). `lib/typescript.js` 9,112,572 B, sha256 3ae902c9... (M, re-computed). Tag v5.9.3 = c63de15a... (M).
- Call (D): load the file, then one `ts.transpileModule` of a fixed 2-line input, ES2022, CommonJS; compare sha256 of `outputText` with node's. pins-b gives output 155 B, sha256 30677446... (not re-run here; G).
- 6.0.3 `lib/typescript.js` is 9,144,216 B, sha256 56917765... (M, re-computed): +0.35%. Either works; keep 5.9.3, the plan value.

## P6. npm top 1,000 (M6 gate; pin now, make later)

- Source: package npm-high-impact 1.13.0, published 2026-06-08 (M); integrity re-computed from the downloaded tarball: equal. `lib/top-download.js` `topDownload`: 15,916 unique names, "sorted by most downloaded first" (M). Top 1,000 = first 1,000 (D); 39 are `@types/*` (M).
- (fixed) Ranks are 1-based: typescript 205, prettier 256, and 5 other sample names were read again (M; pins-a was 0-based).
- File form (D): `expectations/npm-top1000.txt`: `<rank> <name> <version> <sha512> <class>`; header `#` lines with source, integrity, list date, pin day. Fetch: `scripts/sync-npm-top.sh` (loop of `sync-hint-set.sh`; unpack to `third_party/npm-top/`); run on a VM.
- Test (D): `require()` and `import()` of the entry both load, same export names as node 24.22.1; pass% over `pure` packages.

## Draft `third_party/npm-pins.txt` (sha256 88574319789489548d424f22bf0ed4cbe9d1a7dec2b8f412f7e8c369a14aef22)

```
typescript 6.0.3 sha512-y2TvuxSZPDyQakkFRPZHKFm+KKVqIisdg9/CZwm9ftvKXLP8NRWj38/ODjNbr43SsoXqNuAisEf1GdCxqWcdBw==
typescript 5.9.3 sha512-jl1vZzPDinLr9eUt3J/t7V6FgNEw9QjvBPdysz9KfQDD41fQrC2Y4vKQdiaUpFT4bXlb1RHhLpp8wtm6M5TgSw==
prettier 3.10.2 sha512-VQGIFOC0JNYLvfT57+Tre9wvgpc1Njx0JcnTDwRD6IFQGPTfPMghvi2A7gSwa/I0emKTK4KpBIN4mWYHyCDNDQ==
```
`sync-npm-pins.sh` must unpack to `third_party/npm/<name>-<version>`: `typescript` appears twice.

## Open questions

1. Comparator version: `shells.toml` says node 24.22.0, the runtime lane and CI use 24.22.1. Align `shells.toml` to 24.22.1 in its own change (D: yes), or pin P1 at v24.22.0.
2. `test/sequential` (112 files), `.mjs`/`.cjs` (456), `test-whatwg-url-*` (29, fixed from 70), `test-whatwg-encoding-*`: in or out? D: all out of the first count.
3. ADR exclusion list: not made. Needs the `// Flags:` line of each of the 913 files. G: 20 to 40 percent fall out.
4. A 4th exclusion reason: "fails under plain node 24.22.1 in this harness".
5. WPT unit: file or subtest. Node-limit skips (6 files): count for ep9 (D, as proposed) or out.
6. `net` and `worker_threads` for `test/common`: patch or stub (P1 risk).
7. Prettier corpus: hono only, or add CSS/HTML/Vue from another repo.
8. npm list age (2026-06-08, counts transitive installs): accept; classes `types`/`bin` out of the denominator.

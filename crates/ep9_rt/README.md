# ep9_rt

The ep9 runtime: an event loop with the Node phases, the turn, the keep table and a module
loader, on the public `ep9_vm` API. The contract is ADR H40 (`docs/adr/H40-runtime-host-contract.md`).

The crate is a member of the root workspace since the join (stage 6). Two binaries start it with
one command line (`src/cli.rs`): `ep9 run <file>` (`crates/ep9_cli/src/runtime.rs`; its default
port is the env var `PORT`, else 3000) and the dev binary `ep9rt` (no default port).

The command `ep9` raises the soft limit of open files of the process at its start, as node does, with
`ep9_platform::raise_open_file_limit()`. The library does not, and neither does `ep9rt`: a host that
embeds `ep9_rt` calls that function itself if its programs open many files or connections at once
(macOS gives a shell 256, Linux 1,024).

## Commands

Run these from the repo root. Sync the 3 forks first (a missing path fails every cargo command):

```sh
bash scripts/sync-oxc.sh && bash scripts/sync-regress.sh && bash scripts/sync-icu4x.sh
R="--locked -p ep9_rt"
cargo fmt --all --check
cargo clippy $R --all-targets -- -D warnings
cargo test $R                          # debug
cargo test $R --release                # release (panic = "abort", as ep9)
cargo test $R --no-default-features    # jitless
node .github/scripts/rt-guards.mjs     # the join, the deps and the H40 grep rules
cargo xtask gc-lint crates/ep9_rt/src  # no Local or Args in Rust heap memory (H40 rule 3)
cargo run $R --bin ep9rt -- -e 'setTimeout(() => print("done"), 1)'
cargo run $R --bin ep9rt -- --port 0 crates/ep9_rt/tests/hono/serve/bench-app.mjs  # a hono server
cargo run --locked -p ep9_cli -- run crates/ep9_rt/tests/hono/serve/bench-app.mjs  # the same, at PORT or 3000
```

`crates/ep9_cli/tests/run.rs` runs the programs of `tests/e2e` and `tests/hono` through `ep9 run`.

## The command line of node

Programs start `process.execPath` with the arguments of node: `execPath file.js`, `-e`, `-p`, `-c`, `-r`, `--import`, a
text on stdin. But `ep9 file.js` is the shell of the engine, with its own flags, and test262 and the tools use it.

```text
 ep9 file.js      the shell of the engine             (no change)
 ep9 run file.js  a program with the runtime ─► child_process, cluster, process.execve: EP9_AS_NODE=1 in the
                                                environment of each process that it starts
 EP9_AS_NODE is set, or the name of the program is `node` ─► node's command line (src/cli/node.rs)
```

- Why a variable: a shell often stands between the two (`exec('"' + process.execPath + '" -e 1')`, a script of
  package.json, `npx`). It gives the environment on, and nothing else says who started the program. A program does not see the
  variable in `process.env`; a child that is another program does. The name `node` (a link to `ep9`) is for a program
  that looks for `node` in the PATH. `run`, `check` and `snapshot` stay commands of ep9 as the first argument of a child, but
  not behind `fork`, and not under the name `node`.
- `src/cli/flags.rs` has each option of node 24.22.1. Those with a use here work: `-e`, `-p`, `-c`, `-i` (an error: no REPL),
  `-r`, `--import`, `-C`, `--input-type`, `--title`, `--stack-trace-limit`, `--unhandled-rejections`, `--no-warnings` and the other
  options of the warnings, `--enable-source-maps`, `--env-file`, `--max-http-header-size`, `--insecure-http-parser`, `--network-family-autoselection`,
  `--dns-result-order`, `--test` and its flags, `--tls-min-v1.x`, `--tls-max-v1.x`, `--tls-cipher-list`, `--tls-keylog`, `--use-system-ca` and so on.
  The others that node documents are taken and do nothing; of these `--no-experimental-detect-module`,
  `--no-experimental-require-module`, `--trace-exit` and a wrong `--dns-result-order` have an effect in node. The text of `-e`, `-p`
  and stdin can have types, as in node. One that node does not know is node's error
  (`bad option: --x`, status 9), and so is one that `NODE_OPTIONS` may not have. The options of ep9 (`--tier=baseline`)
  are good there too, and `process.execArgv` has them: a `fork()` and the workers of a cluster run in the tier of their parent.
- An uncaught error has node's report: the place of the `throw` with its line, `util.inspect` of the error, the version.
- `require` looks into the folders of `NODE_PATH`, `~/.node_modules`, `~/.node_libraries` and `lib/node` beside the program behind each
  `node_modules`, as node does.
- `tests/e2e/node/command_line.js` and `command_line_place.js` have the forms; `tests/child.rs` and `crates/ep9_cli/tests` the two command lines.

## Stages

| Stage | Content | On the switch path list? |
|---|---|---|
| 1 RT-SKEL | own workspace; the loop core; timers, immediates, `queueMicrotask`; the turn and the drain; the keep table; the loader (`./`, `../`, `/`, `file:`; format by extension; built-in ids); `ep9rt`; the `rt` CI job | no |
| 2 RT-PKG | `oxc_resolver` 11.25.1 (`node_modules`, `exports`, `imports`, conditions); the `package.json` `type`; the CommonJS loader (`require`, `module.exports`, the require cache, JSON); the entry format of node; `-e` with the CommonJS names | no |
| 3 RT-NODE-A | node's syntax detection; `process`, `console`, `node:events`, `node:path`, `node:os`, `node:fs` (sync), `node:module`, `node:timers`; the exit events and node's exit codes | no |
| 4 RT-NODE-B | `node:util`, `node:buffer` (built with M4 exit 3, below), async `fs` (built: the callback and promise forms on the sync calls), the tokio reactor [W4-2: the tokio reactor (made at the first listen) and src/net/ (TCP) are built; DL RT-NET-DEPS] | no |
| 5 RT-HOOKS | the VM hooks HH-1 to HH-9, one PR each [2026-12-16, RT S5: HH-2 built (`Isolate::set_import_meta_hook`); 2026-12-25: HH-4 (`Cx::require_module`), HH-5 (`Cx::run_script_in_wrapper`) and HH-9 (`Isolate::set_module_error_hook`) built; `import.meta` has `dirname`, `filename`, `main`, `resolve`, `url` (node's order; `src/module/meta.rs`)] [2026-12-30: also built: HH-10 (host fast forms, H20:122), HH-11 (`Isolate::attach_debugger`, PR #267), HH-13 (`Isolate::set_import_hook`) and HH-14 (`Isolate::set_module_load_hook`, PR #274), HH-16/HH-17/HH-21 (Node-API, PR #341/#362), and HH-18/HH-19/HH-20 (async host helpers, PR #328)] | yes |
| 6 RT-JOIN | a root member; `ep9 run` (built; DL RT-JOIN) [MVP W3-3 AOT-RUN, not on the list: `src/load.rs`, the host hook for the bytecode units of ES module files (the binary gives the unit loader: `ep9 run --unit-dir`, `crates/ep9_cli/src/units.rs`; `ep9rt` has none), the compile counts, `--load-stats`] | yes |
| M4 W6 P1 CLONE | `structuredClone` and `DOMException` (`src/clone/`, below) | no |
| M4 W6 P2 EVT | EventTarget, Event, CustomEvent, MessageEvent (src/node/event_target.rs, src/node/event_target/) | no |
| M4 W7 P1 ENC | TextEncoder, TextDecoder (src/web/) | no |
| M4 W7 P4a USP | URLSearchParams (src/web/url_params.rs, src/web/url_params/) | no |
| R38 U4 URL | URL (src/web/url.rs, src/web/url/class.rs, on the ada-url port crates/ep9_url) | no |
| R38 U4b node:url | `node:url`, its WHATWG part (src/web/url/node_url.rs) | no |
| R38 U6c URLPattern | URLPattern (src/web/url_pattern.rs, src/web/url_pattern/class.rs, on the URLPattern port of crates/ep9_url) [2026-12-14, a note for this table: also built, with no row here: `node:vm` (map M4 W8; the section "node:vm" below) and the stack trace API of V8 (`Error.captureStackTrace`, `Error.stackTraceLimit`, `Error.prepareStackTrace`; `src/node/stack.rs`)] [2026-12-30: also built, with no row here: TypeScript files (`src/module/typescript.rs`, PR #256), the debugger (`src/inspect/`, PR #267), and Node-API 10 (`ep9_napi`, PR #341/#362)] | no |
| MVP W2-1, W2-2 FETCH | `Headers`, `Request`, `Response` (lazy; src/web/fetch/, in Rust), `atob`, `btoa`, `performance`, `global`; the HONO-SET programs 1-73 (tests/hono/) | no |
| M4 W6 P3 PORT | `node:worker_threads` without the Worker: MessageChannel, MessagePort, BroadcastChannel (`src/port.rs`, `src/node/worker_threads.rs`; the section below) | no |
| M4 W6 WORKER | `new Worker()` of `node:worker_threads` (`src/node/worker.rs`, `src/node/worker/class.rs`; its section below) | no |
| MVP W4-4 SERVE | `Ep9.serve` (lazy; src/serve.rs, src/serve/ep9.rs) on src/net/http.rs and `ep9_http`; `ep9rt --port` (the default-export rule) | no |

## Stage 1 rules

- Only `turn.rs` calls `perform_microtask_checkpoint` (H40 rule 1). Every turn sets the 3-hook
  module host `Cx::with_module_text_host` (rule 10).
- A JS value that lives across turns is in the keep table `K` (`globalThis[Symbol.for("ep9.rt")]`);
  Rust holds `u32` ids (rule 4). User code can reach `K`, so every read of it is checked: a bad
  value throws a `TypeError`, never a panic (rule 9). What Rust code needs and a program must not be able
  to take away is in the private record of the realm (`src/keep.rs`, `Own`).
- Uncaught errors follow node with no `uncaughtException` listener: a throw in a callback or a
  job ends the run with status 1 (or the code that an `exit` listener sets, below). A throw of
  the entry script still runs the jobs it queued (one drain), as the ep9 CLI does. An
  unhandled rejection after a drain ends the run in the same way.
- A module entry runs through `import()` of a small host script, so a top-level `await` can
  wait for a timer.
- An `Atomics.waitAsync` waiter does not keep the loop alive (node's rule; RT call R3).
- No borrow of a cell lives across a call into JS or across a wait (H40 rule 12). A build with debug
  assertions tests the cells of `Shared::held` (`src/state.rs`) each time Rust starts bytecode or T1 code; a
  new cell of `Shared` gets a line there. The cells in its parts (timers, files, streams, servers, workers)
  and the thread-locals of single modules are not tested yet.
- A library function that waits for a value of the program is a flow of steps (`src/flow.rs`, H40 HH-18 and
  HH-19): it makes the same jobs in the same order as an `async` function, and its line stays in
  `error.stack`. A member that node writes as `async` and that never waits takes `flow::promise_of`: a flow
  with no wait costs more than the `async` function of JS (68 against 40 ns on Neoverse-N2), `promise_of`
  less (37 ns).

## URLSearchParams (map M4 W7, piece P4a USP)

- The 3 classes URL, URLSearchParams and URLPattern and the WHATWG part of `node:url` are tables of
  host functions (`ep9_vm::HostTable`; a port of node's files, MIT: `THIRD-PARTY-LICENSE`). No JS file
  runs for them, and each global is a data property from the bootstrap, as node's (writable, not
  enumerable, configurable; owner call OC-W6, no lazy accessor). The classes share one record
  (`src/web/class_data.rs`): the private names of their fields, a model object of each class, and the
  first built-ins that node's files keep. What a program sees that is not as in node:

  | What | node v24.22.1 | ep9 |
  |---|---|---|
  | `Function.prototype.toString` of a class, a method or a function | its JS source | `class URL { [native code] }`, `function get() { [native code] }` |
  | a setter named `href`, `port`, `search_start`, .. on `Object.prototype` | runs in `new URL` (the fields of its URLContext) | does not run: the state is in private fields |
  | the numbers of a URL after an update that failed (`href` is `false` then, in both) | those of the last parse of the process | its own |
  | a stack trace | names `node:internal/url` with a line, and the helpers of the file | the called function alone, with no line |
  | a method that node calls on its own values (`slice`, `replaceAll`, `indexOf`), patched | changes the results | does not |
  | an accessor for an index on `Array.prototype` while `util.inspect` shows a URLSearchParams | its values are in the text (node collects the pairs in an array) | the text has the pairs |

- Errors have node's form (`src/web/class_errors.rs`): the own properties and their order, the code in the
  head of the stack, `input` and `base` (`tests/e2e/web/url_class.js`).
- URLSearchParams: `src/web/url_params.rs` has the parser (that of the URL Standard; decisions-log row
  URL-JS, USP-DECODE-STD), the serializer (`ep9_url::form_urlencode_append`) and the lists of a plain
  object and of an array of arrays. `url_params/class.rs` has the methods, for strings and other
  arguments with no code of the program and a list with no hole. Each other input takes node's steps one
  by one (`url_params/steps.rs`): the order of the reads and of the errors is node's.
- Where node pushes to an array, the steps of push run (ToLength of the length, the
  2**53-1 check, the index writes, then the length), so an index setter on `Array.prototype`
  sees the same writes as in node, and a copy's list from a user species constructor gets its
  length converted as in node. `getAll` pushes as node v24.22.1 does (node v26 writes by index
  there; the e2e reference is v24.22.1; `tests/e2e/web/usp_late_patches.js`). A patch of a built-in does
  not change the steps (owner policy RT-PRIMORDIALS; `tests/e2e/web/usp_primordials.js`).
- Gap (M, RT-PRIMORDIALS): node's `ERR_INVALID_ARG_TYPE` runs the array iterator over its
  expected types (a `for...of`), so after a patch of `%ArrayIteratorPrototype%.next` or
  `Array.prototype[Symbol.iterator]`, `forEach(1)` throws the patch's Error in node v24.22.1;
  ep9 keeps `ERR_INVALID_ARG_TYPE` (no user code).

## URL (research 38 phase U4)

- The class of node v24.22.1's `lib/internal/url.js` (`src/web/url/class.rs`) over `crates/ep9_url`
  (the port of ada-url v4.1.1; node v24.22.1 has ada 4.0.0). A URL has 12 private fields
  (`src/web/url/record.rs`): the href, the URLSearchParams, a flag, 8 offsets and the scheme type. A getter
  gives a part of the href.

  ```text
  new URL(input, base) ─► parse ─► the 12 values ─► a copy of the model object with them | the throw
  url.x = v ─► update(href, action, v) ─► the new values | the URL stays
  ```

  The input string itself is the href when their texts are equal (node's flow). A
  Latin-1 or ASCII string goes to ep9_url with no copy; a UTF-16 string becomes UTF-8 in a
  scratch buffer (a lone surrogate is U+FFFD, as node's `Utf8Value`).
- Errors as node v24.22.1: the constructor's error is node's binding error, a plain TypeError
  "Invalid URL" with the own properties `code` (`ERR_INVALID_URL`), `input` and, with a base,
  `base` (both well-formed, as node makes them from UTF-8); the href setter throws node's
  `ERR_INVALID_URL` NodeError (`input` kept as given); no argument is `ERR_MISSING_ARGS`
  (node's form for a function message: `code`, then `message`). node's URL has no
  `ERR_INVALID_THIS`: a wrong receiver gets the engine's TypeError of a private member
  (`tests/e2e/web/url_errors.js`).
- `url.searchParams` is made at its first read and is the same object after. A change of the
  list reaches the URL at its next read (node's lazy step); a write of `href` or `search` gives
  the list the new search (`tests/e2e/web/url_search_params.js`).
- `structuredClone` refuses a URL and a URLSearchParams, also inside another value, with node's
  `DataCloneError` "Cannot clone object of unsupported type." (code 25). The private names of the classes
  are the brand checks (`web::is_uncloneable`, `src/clone/write.rs`; `tests/e2e/web/url_clone.js`).
- `util.inspect` and `console.log` give node's text for a URL, a URLSearchParams and its
  iterators (node's `[util.inspect.custom]` methods). As in node, the methods call their own
  `util.inspect`, so a direct call with 2 arguments gives the text and a third
  argument is not called (`tests/e2e/web/url_inspect.js`).
- The e2e copies of node's `test-whatwg-url-*` files that need no `node:url` (28 files in
  `tests/e2e/web/`: 26 of the node-test pin and the 2 node v26 files of piece P4a), each with
  its "Rows out" comment, and ep9's own `url_*.js` programs. The 3 files of the pin that load
  `node:url` came with phase U4b (below). The WPT data rows
  (`urltestdata.json`, `setters_tests.json`) run in `crates/ep9_url`'s tests: the rt job has no
  node-test checkout. The 269 failure rows of `urltestdata.json` also run through the
  constructor, as in node's `-custom-parsing` (a copy of the rows:
  `tests/e2e/web/usp/urltestdata-failures.js`).
- Gap: `URL.createObjectURL` and `URL.revokeObjectURL` (they need Blob).
- Gap (engine text): for a set of a property with only a getter, V8 names a URL receiver
  `[object URL]` and ep9_vm `#<Object>`. The e2e copy of `test-whatwg-url-custom-properties.js`
  matches the rest of the text.
- Calls with no host frame (T0): `href`, `searchParams`, the parts that a URL does not have, `toString`,
  `toJSON`, and `size`, an unchanged `toString` and a step of a loop over a list have a short form
  (`ep9_vm::HostForm`, `tests/e2e/web/url_short_calls.js`). T1 code takes the form of a getter, and the host call for a method.
- Startup: the bootstrap of a runtime with all web classes takes 0.28 ms (2026-12-27, a GitHub machine
  each: linux-x64 EPYC 9V74 and linux-arm64 Neoverse-N2), 0.34 to 0.36 ms less than with the classes in
  JS files; a run of an empty file takes 0.88 of the time before.

## node:url (research 38 phase U4b)

- `require('url')`, `require('node:url')` and `import 'node:url'` give one object, made at the
  first use (`make_node_url` of `src/web/url.rs`): `URL`, `URLSearchParams`,
  `domainToASCII`, `domainToUnicode`, `pathToFileURL`, `fileURLToPath` and `urlToHttpOptions`,
  data properties in node's order. `URL` and `URLSearchParams` are the classes of the globals
  even after user code wrote the globals. `src/web/url/node_url.rs` ports the 5 functions from node
  v24.22.1 (`lib/url.js`, `lib/internal/url.js`) with node's error codes, and `src/web/url.rs` node's
  binding (`src/node_url.cc`):

  ```text
  domainToASCII(d)   ─► domain_to(`${d}`): "ws://x" + the hostname setter ─► hostname | ""
  domainToUnicode(d) ─► the same, then idna::to_unicode
  pathToFileURL(p)   ─► path_resolve (posix or win32), a UNC host ─► path_to_file_url
                        ("file://" + p with node's table of 15 escaped ASCII bytes, parsed,
                        then the host set) ─► a URL | BadPath | BadHost
  getURLOrigin(s)    ─► origin_of(s) ─► the origin | the throw of ERR_INVALID_URL
  ```

  `getURLOrigin` is a record entry, not an export (node's one caller is `http2`).
- Errors as node: `ERR_INVALID_ARG_TYPE`, `ERR_INVALID_ARG_VALUE` (a UNC path with no server
  or no share), `ERR_INVALID_URL` (a UNC host that does not parse: `input` and `base`),
  `ERR_INVALID_URL_SCHEME`, `ERR_INVALID_FILE_URL_HOST` (with the platform name),
  `ERR_INVALID_FILE_URL_PATH` (with `input`), `ERR_MISSING_ARGS`.
- The default of `{ windows }` is the platform. The path step calls the resolve
  of `src/node/path.rs` itself (node reads them
  from the path module at each call, so a patch of that module changes node's step, not ep9's).
- e2e: the 3 `test-whatwg-url-*` files of the pin that load `node:url` (`-canparse`,
  `-invalidthis`, `-properties`) and 5 of the 15 `test-url-*` files of the pin, each with its
  "Rows out" comment; ep9's own `url_node_*` programs (domains, file paths, `urlToHttpOptions`,
  the module object, `import`, `getURLOrigin`); the row of all 16-bit chars of
  `test-url-pathtofileurl.js` in `tests/plain/url_path_all_chars.js` (too slow under
  `--gc-stress`). The `test-url-*` files of the pin:

  | File | In? | Why (the older part has its own program, `tests/e2e/rolldown/url_legacy.js`) |
  |---|---|---|
  | test-url-domain-ascii-unicode.js | in | domainToASCII, domainToUnicode (the ASCII part of 5 domains is `example`) |
  | test-url-fileurltopath.js | in | fileURLToPath |
  | test-url-invalid-file-url-path-input.js | in | fileURLToPath |
  | test-url-pathtofileurl.js | in | pathToFileURL (one row in `tests/plain/`) |
  | test-url-urltooptions.js | in | urlToHttpOptions (the host is `foo.bar.invalid`) |
  | test-url-format.js | out | `url.format` |
  | test-url-format-invalid-input.js | out | `url.format` |
  | test-url-format-whatwg.js | out | `url.format` of a URL with its 4 flags |
  | test-url-is-url-internal.js | out | node's internal `isURL` on `url.parse` objects |
  | test-url-parse-deprecation.js | out | `url.parse` |
  | test-url-parse-format.js | out | `url.parse`, `url.format` |
  | test-url-parse-invalid-input.js | out | `url.parse` |
  | test-url-parse-query.js | out | `url.parse` |
  | test-url-relative.js | out | `url.resolve`, `url.resolveObject` |
  | test-url-revokeobjecturl.js | out | `URL.revokeObjectURL` (Blob) |

- Differential run (a) level 2 (`tools/url-ref/level2.js` and `run-level2.py`, research 38
  section 9.4): one script on ep9rt and on node v26.13.1 on the Mac, on the corpora of run (a)
  level 1: 910,675 URLs (`new URL`, `canParse`, the 11 getters), 180,124 setter chains and
  909,740 domains (`domainToASCII`, `domainToUnicode`). Differ: 2,035, 1,800 and 2,560, each
  explained by the rule R-UCD replay; 0 unexplained; ep9rt gave the port's answer on every
  case (`tools/url-ref/README.md`).
- The older part (`url.parse`, `url.format`, `url.resolve`, `url.resolveObject`, `url.Url`) and
  `url.fileURLToPathBuffer` came with Rolldown's plugins (the section below: `node/url_legacy.rs`, in Rust);
  `url.URLPattern` with phase U6c (below).

## URLPattern (research 38 phase U6c)

- A global from the bootstrap, a data property as node's (owner call OC-W6), and an export of
  `node:url` (after `URL`, node's order). `src/web/url_pattern/class.rs` has the class shape of node
  v24.22.1 (`src/node_url_pattern.cc`): the 8 component getters and `hasRegExpGroups`
  (enumerable accessors, not configurable), `exec` and `test`, `@@toStringTag`, `length` 0.
  `src/web/url_pattern.rs` ports node's argument forms and its 4 error codes
  (`ERR_CONSTRUCT_CALL_REQUIRED`, `ERR_INVALID_ARG_TYPE`, `ERR_INVALID_URL_PATTERN`,
  `ERR_OPERATION_FAILED`: TypeErrors with an own `code`), over the URLPattern port of
  `crates/ep9_url` (ada-url v4.1.1):

  ```text
  new URLPattern(a, b, c) ─► make(a, b, c) ─► UrlPattern::new(Engine) ─► state
     state: the id, or [id, RegExp, ..] when a component needs a RegExp object
     Engine (the regex provider): Cx::regexp_create(null, source, "vs" | "vis") ─► list[i]
  p.test(a, b) ─► test(state, a, b)
  p.exec(a, b) ─► exec(state, a, b) ─► null | the result object
  getters ─► get(state, 0..8)    a collected instance ─► FinalizationRegistry ─► free(id)
  ```

- State (research 38 section 7, decision 4): HH-8, the host data slot, is not built, so a
  pattern lives in a slab of the runtime (`Shared::patterns`, Rust data by id, rule G-8); the
  instance keeps its state in one private field: the id, or an array of the id and its RegExp
  objects (most patterns have none: `pattern/steps.rs` of ep9_url). A
  FinalizationRegistry frees the slab entry after a GC collected the instance (RK-13: memory of
  a pattern stays until that callback runs; route URLPATTERN-HOSTDATA moves the state to HH-8).
  The registry is made with the first instance. An object of the realm that no program gets keeps it
  (user code can drop every holder of the class, and a dead registry runs no callback), and a
  constructor that throws after the slab add frees its entry at once. The RegExp objects have a null
  prototype and never reach user code (decision 3).
- The result of `exec` is node's: a null prototype, the keys in node's order, `{ groups, input }`
  per component (`groups` has a new `{}` as its prototype), `inputs` as given. structuredClone
  refuses an instance (node: a BaseObject with no clone step).
- Tests: node's 3 `test-urlpattern*.js` files of the pin (each with its "Rows out" comment; no
  input of a K7 class), ep9's own `url_pattern.js` and `url_pattern_args.js` (an argument that
  is not given is not read), and the 2 small WPT urlpattern files that node runs
  (`wpt-urlpattern-*.js`, with `usp/testharness.js`), plain and gc-stress. The 369
  cases of `urlpatterntestdata.json` (the ada-url checkout) run in `tests/urlpattern.rs`
  (`tests/urlpattern/data.js`, a copy of WPT's checks) in ep9rt, with node checking the same
  cases, and every 37th case under `--gc-stress` (a full gc-stress run: all 369 pass, about 18
  min in a debug build); CI runs it in the release leg after its ada-url sync. With the
  node-test checkout, the test also runs the 4 WPT urlpattern files that node runs with WPT's own
  testharness.js (`tests/urlpattern/wpt.js`, node's worker.js steps): 2, 1, 370 and 370 tests
  pass. The cases of ada's tests that need real match results are unit tests of
  `web/url_pattern.rs`.
- Differences from node (the K7 lines, ada v4.1 changes that node 24.22.1 with ada 4.0.0 does
  not have, hold here too):
  - the keys of a `groups` object with 2 or more names are in the order of the group names
    (node's come from a C++ `unordered_map`);
  - an init input whose search still starts with `?` after the process step (`??x`) keeps that
    `?`, as the standard and ada after v4.1.1 (#1376) do; node cuts it;
  - a patch of `RegExp.prototype.exec` takes no part (node's RegExp objects call it; decision
    3), and a match leaves the legacy RegExp statics as they were (`RegExp.$1` to `$9`,
    `lastMatch`, `input`, `leftContext`, ...; node's matches set them);
  - RX0 only (`ep9_vm` without `rx1`, or with `rx0`; RX1, with `rx1` and without `rx0`, throws
    node's RangeError): RX0 has no backtrack limit, so the probe of the K7 line #1309 gives
    `false` and `null` (`crates/ep9_url/PORT.md`, "The K7 lines"), and its backtrack memory has
    no cap: about 1.25 GB per match (2.47 GB peak RSS for its test and exec; node: 241 MB;
    release, Mac). A match has no time limit, as in node;
  - a regexp group with more than 255 levels of groups nested in it with RX1, 254 with RX0
    (one less in `pathname`), is `ERR_INVALID_URL_PATTERN`: RX1 takes 256 nested groups, RX0
    255, and the source that ada makes adds levels (node takes far deeper);
  - a getter called with `new` throws (in node it makes an object); the class and its getters
    have no own `arguments` and `caller`;
  - a stack trace has a frame of the function, `at new URLPattern (<anonymous>)`; node's has none (a C++
    function).

## fetch classes, atob, btoa, performance, global (R40 MVP W2-1, W2-2)

- `Headers`, `Request` and `Response` are lazy globals in the form of the EventTarget globals:
  accessors (`get X`/`set X`, not enumerable) from the bootstrap, so the boot compiles no JS for
  them. The first read of one of them makes the 3 classes (Rust, no JS) and their record
  `K.mods["ep9:fetch"]`; that global becomes node's data property (writable, not enumerable,
  configurable). A write first keeps the written value (the classes are not made). node has data
  properties from the start (an owner call: row G1 of `docs/plan/notes/mvp-fetch-gaps.md`; the
  switch is one function, `src/web/fetch/mod.rs` `install`).

  ```text
  first read ─► node::get(K, "ep9:fetch") ─► fetch::make ─► fetch::lib: the classes, made once
                                                           (class::make: tables of host functions)
  src/web/fetch/class.rs      the record of the classes, the model objects, the brand check
                webidl.rs     the conversions of undici's webidl and their errors
                init.rs       the reads of an init object; a HeadersInit as a header list
                headers.rs    Headers and its iterator, the checks of a name and of a value
                list.rs       a header list: search, copy, sort and combine
                body.rs       the body of a Request and of a Response, the stream of `.body`
                request.rs, response.rs
  ```

  ```text
  an object        private fields of the object itself (as a class with `#fields`), all made at once
  a member         1 test of the shape is the brand check, then a field is 1 load
  a subclass       its object holds an object of the class in 1 private field
  a changed object (more properties, frozen, another prototype): the private names, one by one
  ```

- The error texts, the order of the reads and of the conversions follow undici 7.30.1 as bundled in
  node v24.22.1 (MIT; THIRD-PARTY-LICENSE, "undici"). A wrong receiver is node's TypeError
  `Illegal invocation` (code `ERR_INVALID_THIS`). `error.stack` has the line of the function that the
  program called, as node (`at new Headers (node:internal/deps/undici/undici)`), and no line of a
  helper. `JSON.parse`, `JSON.stringify` and `Headers.prototype.entries` are read at each use, as
  undici does; a patch of another built-in, or of `TextEncoder`, `TextDecoder` or `URL`, does not
  change a step.
- Rust code takes the classes from the private record of the realm (`src/keep.rs`, `Own`), which no
  program reaches, and never from `K.mods`. So a program that deletes or replaces an export there
  changes nothing for `Ep9.serve` or for a class that it has.
- A header list is an Array that only Rust writes, and no program reaches it: `[name, value, ..]`.
  2 objects can share one; the first change makes a copy.
- Bodies: a string, or a copy of the bytes of a BufferSource (made at construction); a
  URLSearchParams body is what its `toString()` gives, with no conversion: a string, or the bytes of
  a Uint8Array (for any other value the body has no end, as in undici: its promise never settles, and
  `Ep9.serve` answers 500). `text`, `json`, `arrayBuffer` and `bytes` give a settled
  promise (node reads through a stream: its promise settles some jobs later). `res.body` is a
  handle object (`[object ReadableStream]`, `locked`, `cancel`) made at its first read; `new
  Response(res.body, res)` shares its state, as hono does, so a read of one sets `bodyUsed` on
  both. `cancel()` marks the body as used and gives a settled promise.
- Not in this cut (TypeError `ep9_rt: <name> is not in the MVP`): `blob`, `formData` (a
  rejected promise), `Request.prototype.signal` and a `signal` in RequestInit (a Request as the
  init gives no signal), `Response.error`, `Response.redirect`, the stream methods of the handle
  other than `cancel` and an async iterable body; no `fetch()`. The gap ledger:
  `docs/plan/notes/mvp-fetch-gaps.md`.
- `atob`, `btoa` (`src/web/base64.rs`: node's forgiving-base64 and its errors), `performance`
  (`src/web/performance.rs`: node's accessor; `now()` only) and `global` (`=== globalThis`) are
  made at the bootstrap with node's attributes.
- Tests: `src/web/fetch/tests.rs` (plain and GC stress, a watchdog), the twins
  `tests/e2e/web/fetch_*.js`, `base64.js`, `performance.js`, `tests/e2e/node/global.js`,
  `tests/plain/fetch_many.js` (300 of each class kept across collections; plain mode, and under
  `--gc-stress` in release builds only: in a debug run it took 680 s), and the HONO-SET programs `tests/hono/*.mjs` (hono
  5.0.3 vendored in `tests/hono/node_modules/hono`, `tests/hono/VENDOR.md`; `tests/e2e.rs` runs
  them plain, under GC stress (a debug build: a collection before every 16th allocation) and
  against node). `tests/wpt_fetch.rs` is an info run of WPT's fetch tests (`#[ignore]`; `bash
  scripts/sync-wpt-fetch.sh` first).

## Stage 2 rules

- A file runs in node's format (rule R4): `.mjs` an ES module, `.cjs` CommonJS, `.js` by the
  `type` of the nearest `package.json` (`"module"`: an ES module, else CommonJS), `.json` a JSON
  module. `--module` and `--script` force a form. `-e` code is a classic script with node's
  CommonJS names (`require`, `module`, `exports`, `__filename`, `__dirname`). `.mts` is an ES module, `.cts` CommonJS, `.ts` goes by the `package.json`, else by the syntax; `.tsx`, and any of them under `node_modules`, is an error.
- Resolution is `oxc_resolver` with node's conditions (`node`, `import` or `require`, `module-sync`,
  `default`). `import` takes the exact file; `require` searches `.js`, `.json`, `.node` and
  directories, and then the folders of `NODE_PATH` (above). In a `package.json`, `exports` that is null is no `exports`, and a null
  under a condition that fits in `exports` ends the search. Under `import` a Windows path with a drive is a URL with
  an unknown scheme, as in node. The errors of `import`, `import()` and `require` have node's class,
  `code`, text and own properties (`url`, `requireStack`, `path`; `src/module/error.rs`,
  `package.rs`). A text that does not compile has the file, the line and the marks in front of its
  `stack`.
- `require` runs a CommonJS file in the wrapper `(function (exports, require, module,
  __filename, __dirname) { ... })`; the columns of line 1 are those of the file. The require cache is
  `K.cjs`, keyed by file name (`require.cache`); a module that throws leaves it.
- A `require` of an ES module runs it with its graph and gives its namespace, with `__esModule` if it
  has a default export, as in node 24. A top-level `await` in the graph is
  `ERR_REQUIRE_ASYNC_MODULE`, a module of it that runs now `ERR_REQUIRE_CYCLE_MODULE`.
- An `import` of a CommonJS module gets the default export and `"module.exports"`, both
  `module.exports`, and one export for each name that a scan of the text finds, before any code runs
  (`src/module/names.rs`: the rules of the scanner of node 24.22.1; `src/module/facade.rs`). The values
  are copies from the moment when the file ran, as in node. The names of a TypeScript file are those of
  its text without the types.
- `import defer` and `import source`, in both forms, are a `SyntaxError`, as in node 24.
- The root `Cargo.lock` has the `oxc_resolver` graph (the crate has no lock of its own:
  `rt-guards.mjs` MEMBER).
- A `file:` URL with a query or a fragment is a module of its own (`src/module/custom.rs` `name_of`:
  its name is the URL), and `import` takes `data:` URLs of JavaScript and JSON
  (`src/module/data_url.rs`).

## node:module (the class Module, the hooks)

```text
 require("x") ── the same text again? ──► node's relativeResolveCache (cjs.rs `again`)
      │ did the program change a step of the load (Module._load, an extension, a hook, …)?
      ├─ no ──► the loader in Rust (src/module/cjs.rs)
      └─ yes ─► node's own steps in src/node/module/ (`load.rs`, `resolve.rs`), from then on for each module
 import … ───── hooks? ─► HH-13 (`Isolate::set_import_hook`): src/node/module/hooks.rs runs the hooks
                          for the whole graph first and gives the answers and the texts to
                          src/module/custom.rs; then the VM walks the graph and runs no JS (rule G-5)
```

- `src/module/class.rs` holds what each module object needs: `Module.prototype`, `Module._extensions`, the
  symbols, `module.paths`, `module.children`. The class itself (`src/node/module/`, Rust `HostTable` port
  of node's loader, `package.json` resolver, and `Module.registerHooks` in `hooks.rs`) loads when a
  program imports `node:module` or reads a property that only the class has (`module.constructor`,
  `module.require`, ...). `Module.registerHooks` initializes its hook state lazily on first call.
- A CommonJS entry whose code does not name `module` or `require` runs with no module object
  (`src/module/cjs.rs` `run_alone`): the first `require` or `node:module` of another module makes it.
- `Module.registerHooks` runs its hooks for `require`, `import` and `import()`, in node's order. A built-in
  module, a module that the VM has already and the entry of the program see no hook, as in node.
- While a hook is registered, `import()` from a `node:vm` context is a TypeError "not supported yet" (G: node
  runs the hooks; here a context has modules of its own). With no hook a context imports as before.
- What the loader knows of a CommonJS file (its format, its export names) lives as long as its module object
  in `require.cache`, as in node: a file that changed and was deleted there is read again, also by an `import`
  with another query. HH-14 (`Isolate::set_module_load_hook`) asks before each load (`src/module/mod.rs`
  `load_hook`, `src/module/facade.rs` `Loader::settle`). A file that `import` scanned and that never ran is
  read again at the next `import`; node keeps the first scan.
- `createRequire` of a plain path or `file:` URL is one step in Rust (`src/node/module/mod.rs`
  `create_require_steps`).
- `Module.register` and `Module.stripTypeScriptTypes` throw `ERR_METHOD_NOT_IMPLEMENTED`. `findSourceMap` and
  `setSourceMapsSupport`: the section "Source maps".
- `Module.enableCompileCache()`, `getCompileCacheDir()` and `flushCompileCache()` are the front of the code
  cache (the next section). `ep9rt` has none: the status is `DISABLED`.
- Gaps (M, node v24.22.1): `Module._pathCache` has no entry of a load in Rust; the exports of a module in a
  cycle have no prototype that warns; the condition `node-addons` is not set; `require` of a JSON file by
  `import` does not go through `require.cache`; an `import` that failed because a file is missing gives the
  same error again when a hook that supplies the file comes later (node asks the hook; with the hook there
  before the first `import`, or under a URL with a query, it works here too).

## Source maps

`process.setSourceMapsEnabled(true)`, `module.setSourceMapsSupport(true, { nodeModules, generatedCode })` and
`ep9 run --enable-source-maps` (`src/node/source_map/cache.rs`, a port of node's; the class `SourceMap` is
`src/node/source_map.rs`).

```text
 a file is loaded, or eval / new Function ran, while the maps are on
   its last comment `//# sourceMappingURL=x` ─► an entry: URL, x, the lengths of the lines (no file is read)
 error.stack, findSourceMap(name), an uncaught error, util.getCallSites(n, { sourceMap: true })
   the entry of the file ─► reads and parses the map once ─► `f (dist/a.js:1:99)` is `f (/src/a.ts:12:3)`
```

- Off, a load and a `stack` ask one flag, and nothing else happens.
- A worker has the flag of the command line, or what its option `execArgv` says; not what a program switched on.
- The entry of a CommonJS module goes with its module object (a WeakRef), so `delete require.cache[file]` frees the
  map, as in node. Those of ES modules and of `eval` stay.
- `eval` and `new Function` have a map only if their text has both comments, `sourceURL` and `sourceMappingURL`, as
  in node. A `vm.Script` has none, but its `sourceURL` and `sourceMapURL`.
- `Error.prepareStackTrace(error, sites)` of the program gets the places of the generated code, as in node; the
  function that it finds there gives the text with the places of the source.
- Not as in node: the last comment of a file is found by its text, also inside of another comment or on a line of
  its own in a template; one whose value has a quote or `${` does not count. `lineLengths` of a `new Function` counts the lines of its body, without the head that V8 puts in
  front. The report of an uncaught error keeps the form of ep9 (`file:line:column: Uncaught ..`), with the
  place in the source and, in front, the line of the source and the mark. An explicit `constructor` counts from the
  start of its class: with a name in the map at that place, the line has that name, where node has the one of
  the generated code.

## The code cache

The second run of a program does not parse its files: `ep9` can keep the bytecode of each file in a folder.
It is off until somebody switches it on. The first line that says something wins:

| Who | What |
|---|---|
| `--no-code-cache` | off; the program cannot switch it on |
| `--code-cache`, `--code-cache=<dir>` | on, in the cache folder of the user or in `<dir>` |
| `EP9_CODE_CACHE` | `off`, `0`, `no`, `false`, `none`; `on`, `1`, `yes`, `true` (in upper or lower case); else a folder |
| `NODE_DISABLE_COMPILE_CACHE` | off, as in node (`ep9 run` only, as the next 2) |
| `NODE_COMPILE_CACHE=<dir>` | on, as in node |
| `module.enableCompileCache()` | on, by the program (the commands of tsc, prettier, vite and rolldown do this) |

```text
 the text of a file, as the front end gets it (src/load.rs `file_code`)
   ─► key = SHA-256 of { build of ep9, bytecode ABI, kind, strict and TypeScript flags, length, SHA-256 of the text }
   ─► <dir>/cc1/<build>/<2 hex>/<key>.ep9cc is there, and passes every check ─► the unit: no parse
   ─► else: compile ─► a thread writes a file of its own, then renames it
```

- **What is in the key.** All of the input of a compile and nothing else (`crates/ep9_unit/src/cache.rs`,
  KR-1 to KR-7). The build id has the commit of ep9, the target and the Rust compiler. No path and no time is
  in it, so a moved or touched file keeps its entry, and `portable` of node has no meaning. The Cargo features
  of ep9 change no bytecode, so the builds with and without the JIT share entries; no flag of a run changes the
  bytecode of a file (`crates/ep9_cli/tests/code_cache.rs` `inv_f2_flag_ledger` asks each new flag).
- **What is stored.** The text of a regular file with 1,024 bytes or more. Never the text of `eval`, of
  `Function()`, of `node:vm`, of `-e`, of stdin, of a `data:` URL or of a virtual module of a hook. The text that
  a hook gives for a file has its own key: a run without the hook does not find it.
- **Whole units only.** An entry has the code of all functions of a file. With `--lazy-files` a file that goes
  into the folder is compiled whole, so its first run takes as long as without that flag; a file that does not go
  there is compiled function by function as before.
- **Size.** 512 MiB, counted in blocks of 4 KiB. Each run that stores adds 16 bytes to `<dir>/cc1/log`; when
  their sum says that the folder is full, or once a day, one process removes the entries that nobody used for the
  longest time, and the folders of builds that nobody used for 30 days. The end of a run stops this after 50 ms (if
  one call of the system takes longer, the run waits for that call): a folder with very many entries becomes
  smaller in several runs, so it can be larger than the limit for a while. An entry that was stored or used in the
  last minute stays. A run that only reads writes nothing.
- **Errors change nothing.** A folder that cannot be read or written, a full disk, a damaged entry: the program
  runs as with no cache. `--load-stats` shows the counts and the reason.
- **A build of a checkout with changes has no cache** (KR-7): its build id names the commit, not the changes.

**The threat model.** An entry is code, as a native addon is. Who can write into the folder can run code as each
user who reads it, and no check of the content can stop that: the author of an entry makes its hashes right too.
So:

| Who | Can he make ep9 run something else? | Why |
|---|---|---|
| This user, root | yes | they can change the program itself too |
| Another user of the machine | no (Linux, macOS) | the folders are made with mode 0700, the files with 0600. ep9 opens `<dir>`, `cc1` in it and the folder of the build in that one, checks each open folder, and keeps the last two open: every file is reached through them and never by a path. So a folder that somebody puts in their place later is not read and not written before it passed the same checks |
| The program that runs | what it can do without the cache | it runs as this user. A run of code that must not reach other programs of the user needs another user, or `--no-code-cache` for them |
| Damage: a cut file, a changed bit, a file under another name | no | each load checks the key, the build, the hash of the whole unit, the hash of the text, and runs the bytecode verifier |
| Another version of ep9 | no | it has a folder of its own, and the build id is in each entry |

What is checked on Linux and macOS:

- `<dir>`, `cc1` and the folder of the build belong to this user or to root, and nobody else can write into them
  (`<dir>` itself may be as `/tmp`, with its sticky bit). None of them is a link; `<dir>` can be one if this user
  or root made it.
- On macOS their volume keeps the owners of its files. A disk image or an external disk is mounted with them ignored in
  most cases (`noowners` in the list of `mount`), and then the system gives no answer to the question who owns a file.
  On such a volume ep9 has no cache, also if the machine has one user only.
- An entry and the log are regular files of this user, nobody else can write into them, and they have one name:
  a link counts for nothing, also one of this user, and a hard link neither.
- Not checked: the folders above `<dir>`. Do not put it into a folder where others can rename your folders (one
  that they can write and that has no sticky bit). ep9 looks at the owner and the mode, not at access lists. And it
  believes what the file system says: who can change the files on the server of a network folder, or may mount a file
  system of his own for all users (FUSE with `allow_other`, which root has to permit), can write entries there.
- An entry that root made for another user is not read: a cache that is filled as root in an image and used as
  another user gives no hits.

**On Windows ep9 looks at no owner, no rights and no links**, and reaches the files by their paths. The default
folder is in the profile of the user, which the system keeps private. Give another folder only if you know who can
write into it. `enableCompileCache()` with no folder takes one in `TEMP`: for a normal user that is in the profile
too, but for a service it can be a folder that all users can write.

`enableCompileCache()` with no folder takes `node-compile-cache` in the folder for temporary files, as node does. On
a machine with several users the one who comes first owns that folder, and the call of the others gives `FAILED`.
With `NODE_COMPILE_CACHE` node makes the folder at the start; ep9 makes it with the first entry, so
`getCompileCacheDir()` can name a folder that is not there yet. And if a program removes its folder and then loads one more
file, ep9 makes the folder again, with those above it; node leaves it away.

## TextEncoder and TextDecoder (map M4 W7, piece P1 ENC)

- Globals from the bootstrap, as node's: data properties (writable, not enumerable,
  configurable; owner call OC-W6, no lazy accessor). `src/web/encoding/class.rs` is a port of
  node's `lib/internal/encoding.js` (MIT: `THIRD-PARTY-LICENSE`) with node's checks, error
  codes and prototype shape: two host classes (`Cx::new_host_class`), so no JS file runs for
  them. A stack trace names their functions with no line, and `Function.prototype.toString` gives
  `[native code]`; `src/web/encoding.rs` holds the WHATWG label table (all 228 labels) and the byte moves; `src/web/codec.rs` the UTF-8 and UTF-16 decoders (std only:
  `Utf8Chunks`, `char::decode_utf16`).
- `TextDecoder` decodes `utf-8`, `utf-16le` and `utf-16be` with `fatal`, `ignoreBOM` and
  `stream` (one U+FFFD per maximal subpart of bad UTF-8; the BOM only at the start of a
  stream). The label of another encoding of the table throws node's `RangeError`
  `ERR_ENCODING_NOT_SUPPORTED` with the encoding's name; node 24 decodes the single-byte ones
  (`iso-8859-2`, `windows-1252`, ...) and, with ICU, the CJK ones (gap M, node v24.22.1; map
  M4 W7 piece P1b). A fatal error is node's `TypeError` `ERR_ENCODING_INVALID_ENCODED_DATA`.
- After a fatal error in a stream (M, node v24.22.1 and v26.14.0): the standard starts a new
  decoder, so "BOM seen" is false again. ep9 drops the bytes of the failed call as the
  standard does, and keeps "BOM seen" as node does (UTF-8 and UTF-16). Gap: node decodes
  UTF-16 with ICU, and its next calls can keep bytes of the failed call; ep9 does not.
- Gap (M): `console.log` of an encoder or decoder shows its own symbol keys; node calls the
  `util.inspect.custom` method (`node/inspect.rs` does not yet). The method is there and gives
  node's text. [2026-12-14: this gap is closed: `console.log` and `util.inspect` call the `util.inspect.custom` method of an encoder and a decoder (`node/inspect.rs`, map M4 S4 RT-NODE-B).]
- Speed: `encode`, `encodeInto` and `decode` move their bytes in one copy
  (`Cx::read_buffer_bytes`, `Cx::write_buffer_bytes`).

## Stage 3 rules

- Syntax detection (rule R4): a `.js` file with no `type` in its `package.json` (or no
  `package.json`), a file with no extension, and `-e` code run as CommonJS unless the text does
  not compile as CommonJS and compiles as a module; then they run as an ES module. A text that
  compiles as neither gives the error of the module if its first fault is an `import` or an `export`.
- Built-in modules are made at their first use and kept in `K.mods`: all built-in modules and web
  classes are Rust (`HostTable`) — `node:process` and the `process` object (`src/node/process.rs`,
  `src/node/process/`), `node:events` (`src/node/events/`, its own section below), `node:path`
  (posix; win32 on Windows, and `path.win32` everywhere), `node:os`, `console`, `node:module` (its
  own section above), and the modules of M4 exit 3 below — with only 4 lazy strict-TypeScript async
  generators in `src/node/lib/` (see "Library code is Rust"). `node:timers` holds the 6 timer
  globals. Under `import` a built-in module has its default export and one named export per property
  (copies until HH-3). Any other id of the built-in table throws `ERR_UNKNOWN_BUILTIN_MODULE`.
- The globals `process` (an accessor, as node's) and `console` are made at their first read.
- The stack trace API of V8 (`src/node/stack.rs`; the VM side is
  `crates/ep9_vm/src/stack_frames.rs` and `abi/stack.rs`): each error, also one of the engine, and
  each object of `Error.captureStackTrace(obj, fn)` keeps its frames as data (at most
  `Error.stackTraceLimit`, 10; what runs, no text) and gets node's own accessor `stack` (`{ get,
  set }`, not enumerable). The first read of `stack` makes the value:
  `Error.prepareStackTrace(error, callSites)` of the realm's `Error`, then the one of the main
  realm; if there is only node's default function, the text with the first line from `name` and
  `message` AS THEY ARE THEN. A write replaces the value. The class
  `CallSite` of a realm is made at the first call that needs it. In a node:vm context `Error` has no
  `prepareStackTrace`, as in node.
- The name of a function that has none (`o.a = b || function () {}` gives `o.a`) comes from the text in front of
  it, 1,000 bytes at most; in a list or a group the text behind it counts too.
- A text that is read while another one is made has the own `message` of that error as it is then; V8 keeps the
  one that the error was made with.
- What an error keeps alive: 2 words for each frame, the names, and nothing else (no function, no
  receiver, no context). Only while the program has its own `Error.prepareStackTrace` do the
  frames of sloppy code above the first one of strict code keep their function and receiver, for
  `CallSite.getThis` and `getFunction`. V8 keeps both for every frame until the first read.
- The column of a frame is the one that V8 shows (`ep9_frontend::trace_place`): at the read of
  `stack` the text of the function is parsed if only its syntax can tell the place (`(0, f)()`, `a
  + b`; `f()` and `o.f()` need none). An isolate keeps these answers and asks for 4,096 at most,
  about 20 us each. After them, for a function text over 256 KiB, and for texts over 8 KiB after 4
  MiB of them, the column is the one of the position table.
- `ep9 FILE`, the shell with no runtime, has the engine's own form of the text, made with the
  error.
- Gaps (stack traces), lines: node's own files have no frames (its loader, `processTicksAndRejections`), so fewer
  frames count for the limit; the frame below a static block has the place of the class; an error that
  `Reflect.apply`, `Reflect.construct`, `call` or `apply` makes itself has a line for that function, in node none; the
  one of `Promise.any([])` has frames, in node none; the async lines go on through `Promise.try` and the `resolve` of
  a subclass of Promise, where node stops, and have one line less behind `finally` of a subclass, for a promise that
  is resolved with itself, and behind more than 10,000 `then` calls.
- Gaps, names: the class of a receiver comes from the `constructor` of its prototype when the error is made, where
  V8 knows the function that made the object; `Array.prototype` is an `Object`, and two iterators are `Map Iterator` and
  `String Iterator` (V8: `MapIterator`, `StringIterator`); with more than 48 properties in the chain of a receiver,
  or a Proxy in it, `[as x]` is the name in the text of the call, also where V8 shows another one or none; V8 infers the
  name of a function in a few more forms (`x.f || (x.f = function () {})`, a comment in front of `.bind`), and only
  one of the two in `c ? (a) => {} : (b) => {}`.
- Gaps, columns: `yield*` of an object literal, `with (u)`, `delete o[k]`, a value in `${}` that does not convert to a
  string and some class parts have the table's column; the call that closes an iterator has the one of the `for`, in node
  the one of the `break`; `x is not iterable` for an array pattern in the parameters of an arrow function or with a value
  that is no plain name, and `x is not defined` in some long expressions, are a few columns off.
- Gaps, files: a CommonJS file with types has its path, not its URL; `//# sourceURL=` counts in the last 2,048 bytes
  of a file only; for a text of node:vm a negative `lineOffset` or `columnOffset` does not count, `getPosition` counts
  the offsets and `getEnclosingLineNumber` does not, and `toString()` of a function of `vm.compileFunction` shows them as
  empty lines and spaces.
- Gaps, realms: `Error.captureStackTrace(o)` gives `o` the accessor of the realm of that function, so the
  `prepareStackTrace` of that realm makes the text; node takes the realm in which `o` was made.
- Gaps, order of steps: a getter at `Error.prepareStackTrace` or `globalThis.Error` that reads the `stack` which is being
  read takes its frames away. `process.exitCode` that `prepareStackTrace` sets in the report of an error does not count, and
  a job that it queues still runs.
- The report of an uncaught error starts with `file:line:column: Uncaught`, not with node's source lines, and then has the
  `at` lines of `stack`. If the program made that text (`prepareStackTrace`, a write to `stack`), all of it stands there; if it
  made no string, the usual lines.
- Exit codes are node's: `process.exit(n)` gives n (it stores n, then terminates the isolate:
  nothing after the call runs; RT call C1); `process.exitCode` (a safe integer); 1 for an
  uncaught error or an unhandled rejection (an `exit` listener can set `process.exitCode`
  again: then that code); 7 if an `uncaughtException` listener throws; 13 for a top-level
  await of the entry that never settles (with node's warning). A status is the low 8 bits of
  the code.
- The `exit` event runs once (also before the report of an uncaught error); `beforeExit` runs
  each time the loop is empty and can start more work. An `uncaughtException` listener takes a
  throw of a callback, a tick or a job, and the work behind it still runs (H40 rule 2).
- RT call R5: plain node is the one reference of the e2e programs
  (`node --require tests/node_driver.cjs <file>`; the preload adds `print` and `gc` only; a
  program can add `--expose-internals` or `--expose-gc` with a `// node-flag:` line). A
  CommonJS or `-e` entry that throws runs no drain (node's form); a `--script` entry still runs
  one (the ep9 CLI form).
- `node:fs`: a relative path is relative to `process.cwd()` (`RuntimeOptions::cwd`); the rest is in
  the section of M4 exit 3 below.
- A rejection that no handler took in the drain goes to the `unhandledRejection` listeners, else to
  those of `uncaughtException` with the origin `unhandledRejection` (`turn.rs`).
- Signals: `process.on('SIGINT', f)` works as in node (`node/signals.rs`). ep9 takes a signal of the process
  only while a program listens to it (SIGINT and SIGTERM also while a terminal is in raw mode, which gets its mode
  back before the end), and puts back what was there: the last listener goes, or the `Runtime` drops. In a worker a
  listener is never called. Differences: a signal that the parent has switched off (`nohup`) stays off until
  somebody has listened to it (node switches all on at its start); `SIGUSR1` with no listener ends the process
  (node starts its debugger); a crash (a real SIGSEGV) ends the process also with a listener; a listener of
  `SIGCHLD` can run before the event `exit` of the child; with no free file or thread for the way back to the first
  mode, `setRawMode(true)` is an error; at the end of the program a SIGINT, SIGTERM, SIGHUP, SIGQUIT or SIGBREAK for a
  listener makes the 10 seconds of the next point a quarter of one.
- A write to a pipe never waits (Linux, macOS): what does not fit goes to a thread, and the callback comes
  later, as in node. One difference: at the end of the process (`process.exit()`, an uncaught error, the
  event `exit`) ep9 writes what still waits, also in the stream, as long as the reader takes it (it gives up
  after 10 seconds in which the reader takes nothing); node drops it. The callbacks of these writes do not run,
  as in node. The text of an uncaught error and of a warning comes behind what waits; one of `fs.writeSync(1, s)`
  does not (node gives EAGAIN there).
- `process.env.TZ = 'Asia/Tokyo'` changes the zone of `Date`, as in node. Not on Windows: its C library
  does not know such names, so there the zone stays (node reads it from its own data).
- `console` writes to the file at once while nobody can see a difference; if the program has changed the
  stream (its own `write`, a listener, another object in `process.stdout`), through the stream.
- Not in `process`: these throw and name themselves: `binding`,
  `report.reportOnFatalError = true`, `report.reportOnUncaughtException =
  true`. `memoryUsage().heapUsed` is `heapTotal` (ep9 counts the live bytes only in a collection);
  `process.config` has no list of
  node's source files; `process.env` is a Proxy; `getActiveResourcesInfo()` does not count the timer that
  runs.
- `console` (`console.rs`, `console_state.rs`): the output functions, `assert`, `count`, `group`,
  `table`, `time`, `trace`.
- Timers (`src/node/timers.rs`): `setTimeout` and `setInterval` give node's `Timeout`, `setImmediate` its
  `Immediate`, with node's fields, methods, number and `util.inspect` text; `clearTimeout` and
  `clearInterval` take the object, its number (once a program has read it: `+t`) or the text of the number.
  A delay above 2^31-1, below 0 or NaN is 1, with node's warning; one above it in a field is the largest. A
  timer or an immediate with `unref()` does not keep the process alive. A Proxy of a timer, or an object that
  inherits from one, works as the timer. Timers with the same delay are one list, and a due list runs before
  the next one starts. As in node, an error that an `uncaughtException` listener takes queues an empty immediate, and
  after an immediate the next one runs before the ticks and jobs. Not as in node: after a timer they run first, and a
  `refresh()` in them counts for the next timer; a Timeout shows one `TimersList` for all lists, an
  Immediate does not show the next one, and a setter for a field on a prototype does not run when a timer is made.
- Not yet: the event `rejectionHandled` (the VM tells no late
  handler), the `MODULE_TYPELESS_PACKAGE_JSON` warning.

## Library code is Rust

A built-in module or a web class is a table (`fn(&mut HostTable)`) in its own Rust file, made at the first
use. State that node shows is a property; state that node hides is a private field; Rust keeps ids. A
member that node calls by its public name is read at each step. Async work is an answer (F1) or a flow of
steps (F2, `src/flow.rs`). No `.js` or `.mjs` library files remain; the 9 files that stay are strict
TypeScript with 0 `any` (`tsconfig.lib.json`, checked by `cargo xtask lib-types`, compiled with 0 bytecode
overhead): the 6 lazy files of async generators (`src/node/lib/stream_iter.ts`, `stream_from.ts`,
`timers_interval.ts`, `fs_lines.ts`, `fs_watch.ts`, `test_reporters.ts`, R2) and the 3 start lines (`src/module/lib/boot.ts`, `entry.mts`,
`entry_serve.mts`). A new JS/TS file needs the measured number of H40 row 6 at its head. Accepted
host-function differences from node: `Function.prototype.toString` returns `[native code]`, library stack
frames omit internal helpers and line/column positions, and `async` library members are host functions
(F1 / `flow::Flow`) rather than `AsyncFunction`.

## The errors of node

`src/node/errors/` is the one maker of the errors that node makes in its JS part, for `ep9_rt` (ports of
parts of node's `lib/internal/errors.js`, `lib/internal/validators.js` and `lib/internal/error_serdes.js`;
MIT: `THIRD-PARTY-LICENSE`).

| What | Where |
|---|---|
| The codes with their classes and messages (`enum Code`); a test holds that each `ERR_..` of the sources has a row | `codes.rs` |
| The messages that a function makes, with `determineSpecificType` | `messages.rs` |
| The checks (`validateString`, ..), with no line in `error.stack` | `validate.rs` |
| The internal record `ep9:errors`: `new codes.ERR_X(..)`, `makeNodeErrorWithCode`, `AbortError` | `classes.rs` |
| The errors of system calls (`ErrnoException`, `UVException`, `SystemError`) on the numbers of `uv.rs` | `system.rs` |
| An uncaught error on its way out of a worker | `serdes.rs` |

- An error with a code has the own keys `stack`, `message`, `code`, or `stack`, `code`, `message` where a
  function of node makes the message, and the prototype of its code: `constructor` (a getter for the class
  above), `toString`, `Symbol(kIsNodeError)`. Not as in node: an error of a check has no second prototype
  before that one.
- An error of a binding of node is a plain error with a `code` (`throw_code`).
- A new code needs a row in `codes.rs`: from Rust `coded_error(cx, kind, message, "ERR_X")` or
  `errors::throw_with(cx, Code::X, &[..])`.

## The modules that tsc and prettier use (M4 exit 3)

`tsc` 6.0.3 and prettier 3.10.2, as npm gives them, run in ep9 with the output of node 24.22.1:
376 files of a build of hono and 100 formatted files, equal byte by byte. `tools/m4-tools/run.mjs`
checks it (CI: the release legs of the job `rt`, on the 4 targets, T0 and T1). Each module holds what
the two programs load or call, not all of node's; the header comments of each Rust module under
`src/node/` name what is left out. A function that is not here is absent (a call is a TypeError), a
module that is not here throws `ERR_UNKNOWN_BUILTIN_MODULE`.

| Module | Files | What is here |
|---|---|---|
| `node:buffer`, the global `Buffer` | `src/node/buffer/` (Rust only) | `from`, `alloc`, `allocUnsafe`, `concat`, `byteLength`, `isBuffer`, `isEncoding`, `compare`, `equals`, `toString`, `write`, `copy`, `fill`, `slice`, `subarray`, `indexOf`, `lastIndexOf`, `includes`, `toJSON`, `read*` and `write*` for numbers, `swap16` to `swap64`, `asciiSlice` to `utf8Write`, `copyBytesFrom`; `transcode`, `isUtf8`, `isAscii`, `SlowBuffer`, `atob`, `btoa`; utf8, utf16le, latin1, ascii, hex, base64, base64url; node's pool. Not here: `Blob`, `File`, `resolveObjectURL` |
| `node:fs`, `node:fs/promises` | `fs.rs`, `fs/` (Rust), lazy `lib/fs_lines.ts` and `lib/fs_watch.ts`; the section below | all but the functions named below |
| `node:string_decoder` | `string_decoder.rs` (Rust only) | all |
| `node:stream`, `node:stream/consumers` | `stream.rs`, `stream/` (Rust), lazy `lib/stream_iter.ts`, `lib/stream_from.ts`, `lib/stream_operators.ts` | all but what needs `node:stream/web` (`toWeb`, `fromWeb`, `compose` with a web stream) and a Blob (`consumers.blob()`): each throws an error with its name |
| `node:assert`, `node:assert/strict` | `src/node/assert/` (Rust only) | all |
| `node:crypto`, the globals `crypto`, `Crypto`, `CryptoKey`, `SubtleCrypto` | `crypto.rs`, `crypto/` and the crate `ep9_crypto` (Rust; aws-lc below it) | all of node's module, webcrypto too. The section "node:crypto" below has what differs |
| `node:child_process` | `child.rs`, `child/`, `src/net/child.rs` (Rust only); its section below | all |
| `node:cluster` | `cluster/` (Rust only); its section below | all |
| `util.parseEnv`, `process.loadEnvFile` | `dotenv.rs` (Rust only) | all |
| `node:net` | `net/` (Rust only), `src/net/sock.rs`; its section below | all but the transfer of a socket to a worker, and what is named below |
| `node:dgram` | `dgram/` (Rust only), `src/net/udp.rs`; its section below | all |
| `node:dns`, `node:dns/promises` | `dns.rs`, `dns/` (Rust only), `src/net/dns/`; its section below | all |
| `node:readline` | `readline.rs` (Rust only) | `cursorTo`, `moveCursor`, `clearLine`, `clearScreenDown` |
| `node:readline`, `node:readline/promises` | `readline.rs`, `readline/`, `util/width.rs` (Rust only); its section below | all |
| `node:perf_hooks`, `node:v8` | `perf_hooks.rs`, `perf_hooks/`, `v8.rs`, `v8/` (Rust only); their section below | all names; what has no meaning in this engine is named below |
| `console.Console` | `console_class.rs` (Rust only) | all |
| `node:worker_threads` | `worker_threads.rs`, `worker_threads/`, `worker.rs`, `worker/` (Rust only) | all (the sections of the ports and of the Worker below) |
| the globals `AbortController`, `AbortSignal` | `abort.rs` (Rust only) | all but the transfer to another thread |
| `node:tty`, `process.stdin`, `process.stdout`, `process.stderr` | `tty.rs`, `stdio.rs`, `util/colors.rs` (Rust only) | all of `node:tty`; a stream of the class that node gives for a terminal, a file and a pipe. Of `net.Socket` only what these streams use: `connect` and `resetAndDestroy` throw and name themselves |
| `node:os` | `os.rs`, `sys.rs` (Rust only) | all |
| `node:process`, the global `process` | `process.rs`, `process/`, `signals.rs`, `sys.rs`, `errors/system.rs` (Rust only) | all but the parts below |

- Each is made at its first use, so the start of a program does not pay for them.
- Memory of `Buffer`: a number from the script becomes a place only after it is cut to the length
  that the view has at that moment, and the engine checks the range again. A view on a detached or
  shrunk buffer has 0 bytes (`tests/e2e/buffer/memory.js`).
- `node:fs`: the sync, callback, and promise functions and the classes `Stats`, `StatFs`, `Dirent`,
  `Dir`, `FileHandle`, `StatWatcher`, `FSWatcher`, `ReadStream`, `WriteStream`, `createReadStream`/`createWriteStream`,
  and `cp`/`cpSync` are Rust (`fs/front.rs`, `fs/promises.rs`, `fs/promises_iter.rs`, `fs/checks.rs`,
  `fs/stats.rs`, `fs/dir.rs`, `fs/handle.rs`, `fs/cp.rs`, `fs/watch.rs`, `fs/watcher.rs`, `fs/streams.rs`): node's steps,
  one by one, with each read of an option of the program in node's order. Each operation has one Rust core
  and three shells (sync, callback, promise) from the same table; `writeFile` over a sync or async iterable
  and `cp` with an async `filter` run as `flow::Flow`; `FileHandle.prototype.readLines()[Symbol.asyncIterator]`
  and the loop of `fs.promises.watch` stay lazy strict TypeScript (`lib/fs_lines.ts`, `lib/fs_watch.ts`,
  R2). No JS files remain in `node:fs`.
- A step of a sync function that is a function of `fs` in node (`fs.openSync` in `fs.readFileSync`) is one here
  too: the usual call takes it in Rust, and a program that put its own function there sees it called
  (`tests/e2e/fs/sync_replaced.js`).
- A sync function that takes away, moves or overwrites something asks the system what the path is, in the call that
  does it. What a program's own `fs.lstatSync` or `Stats` says never decides it (but in `rmdirSync` with
  `recursive`, as in node): `rm_at` in `fs.rs` looks itself, and without `recursive` it takes no folder
  (`tests/e2e/fs/sync_deletes.js`). A relative path belongs to the folder of that call, also when a getter of an
  option called `process.chdir` (`tests/e2e/fs/sync_order.js`).
- That call comes behind every step of node that can throw or run code of the program: each check, each getter of
  an option, a path or a URL. A short way is only for values that run no code (`tests/e2e/fs/sync_first.js`). Gaps:
  a program's own `Buffer.isEncoding` is not asked; `fs/cp.rs` (`cp` / `cpSync`)
  reads the bytes of a Buffer path before the last getter.
- The async forms check the arguments at the call. Then each step that node gives to a thread (open,
  size, read, close) runs in the calling thread, in the next POLL phase of the loop. There is no thread
  pool. One read takes 512 KB at most, as in node, so timers run and an abort counts between two
  pieces of a long file. The phase of a callback and the places where an `AbortSignal` is asked are node's.
  Two operations that a program starts together end in the order of the calls; in node that is a race.
- A call that would wait for another program (the open of a FIFO, a read of a pipe with no bytes, a write
  to a full one) goes to a helper thread: at most one for the reads and one for the writes of an open
  file (`fs/work.rs`). The others, and all regular files but for a large copy, stay in the calling thread.
- Errors have node's `code`, `errno`, `syscall`, `path` and text on each system (`fs/error.rs`).
- A failed `assert.ok(x)` shows the expression, as node does, from the unit's in-memory source
  (including `eval`) or by reading the file from disk when a unit embeds no source.
- A `Hash` becomes a stream at the first use of a name of a stream (node: LazyTransform). It keeps up to
  1 MiB of the strings, in at most 1,024 pieces, and gives them to the hash in one call. A view goes there
  at once (its owner can write into it before `digest()`), and so do more than 4 KiB of decoded text; a
  string of more than 128 units goes there before a `copy()`.
- Random bytes come from the system (`ep9_os`: getrandom, getentropy, BCryptGenRandom). The small ones
  come from a store of 4 KiB per thread, and each byte leaves it once.
- The hash functions run on the instructions of the processor where it has them: sha1 and sha256 on
  x86-64 (SHA-NI) and aarch64, sha512 on aarch64 (`ep9_platform::digest`, `ep9_bytecode::sha256`).
- `node:child_process`: a blocking call has a thread for each pipe and one for the end of the child. A
  child beside the program has the same threads, which wake a handle of the loop (`child/watch.rs`);
  the thread of the loop alone takes the status, so `kill` hits no other process. The bell of a child
  (`ep9_os::pipe`) ends a read or a write that waits, so nothing stays for a pipe that was closed.
- A write to the stdin of a child never waits: the pipe gets what fits in the call, so the child reads it
  also if the program ends right after it. What does not fit goes to a thread, and the callback comes later,
  as in node. At the end of the process the bytes that still wait there are lost, as in node.
- `ep9_platform::child` starts the child on Linux and macOS: node's rules for the signals, the session,
  the ids and the descriptors (a child gets none that the parent of the program left open for it). On
  Windows it is std's `Command`; the search for the program and the quotes of the command line are
  libuv's (`child/windows.rs`), and a `.bat` or `.cmd` file with no shell is EINVAL.
- Gaps of `node:child_process` to node: on Windows `argv0` is the path of the program, and a child does
  not end with this process; on Linux a stream of a child is a pipe of 64 KB (node: a pair of sockets), so
  a longer `write` gives false.
- The globals `Crypto`, `CryptoKey` and `SubtleCrypto` of node are not there: each lazy global costs
  4,800 instructions at each start. `crypto.constructor` is the class.
- The pool of the small Buffers cannot be transferred away (it has a detach key).
- Gaps: a path of bytes that are no UTF-8 on Windows (it throws); `console.log` of a Buffer above
  1 MiB does not show keys that a program added.

## node:child_process and node:cluster

```text
 spawn ─► process_handle.rs: one Slot for each descriptor ─► ep9_platform::child::start ─► watch.rs: a thread waits for the end
             'pipe', 'overlapped', 'ipc'   one end of a pair of sockets (Windows: a named pipe); the other end is a
                                           net.Socket of this program (src/net/child.rs), at the reactor
             a number, a stream            a copy of that descriptor
 fork  ─► 'ipc' ─► NODE_CHANNEL_FD, NODE_CHANNEL_SERIALIZATION_MODE ─► the child: process.send, 'message', disconnect (channel.rs)
             json      one line for each message
             advanced  4 bytes of length, then the format of v8.serialize (src/clone/channel.rs)
             a handle  beside the bytes: SCM_RIGHTS on unix, WSADuplicateSocket in the frames of libuv on Windows
 cluster ─► fork ─► a worker asks for each server: round robin (the primary accepts) or the listening socket itself
```

- The messages are those of node, byte by byte, so one of the two programs can be node (but not on Windows, if the parent is
  node: libuv opens the channel in its own way there).
- The thread of the loop alone takes the status of a child, so `kill` hits no other process. The end of a child comes behind its
  last bytes, as in node (`loop_/handles.rs`). `spawnSync` has a thread for each pipe and one for the end.
- `ep9_platform::child` starts a child on Linux and macOS: node's rules for the signals, the session, the ids and the
  descriptors (a child gets none that it was not given). On Windows it is `CreateProcessW` with the descriptors in the block
  that the C runtime of the child reads; the search for the program and the quotes of the command line are libuv's
  (`child/windows.rs`), and a `.bat` or `.cmd` file with no shell is EINVAL.
- A descriptor of the parent (3 and up) is good for `fs`, for `new net.Socket({ fd })` and as a stream of a child
  (`node/fs/files.rs`). Any other number of the process (`socket._handle.fd`) is good for one call of `fs`, on unix.
- `node:cluster` is the primary or the worker form, by `NODE_UNIQUE_ID` at the first load, as in node. `net.Server.listen` asks it
  (`node/net/server.rs` `start`), and so do the servers of TLS and https, and `bind` of a UDP socket (`node/dgram/child.rs`).
  Each worker has the one UDP socket of the primary (never round robin, as in node). A TLS server has its connections by
  round robin: the handshake is in the worker.
- Gaps: on Windows a UDP socket goes to no child (ENOTSUP, as in node), and a child does
  not end with this process (node puts it in a job object), and 'wrap' as a stream of a child works for sockets only;
  `process.execve` gives the marker variable to the new program.

## node:readline

A port of `lib/readline.js`, `lib/readline/promises.js` and `lib/internal/readline/` of node (`src/node/readline.rs`
and `src/node/readline/`), all in Rust.

| File | What |
|---|---|
| `readline.rs` | the record of the module, the exports, the methods with a symbol and with a name `_x` |
| `readline/interface.rs` | the class: constructor, events, `question`, `pause`, `close`, lines from a stream, the async iterator |
| `readline/edit.rs` | the line of a terminal: the keys, the kill ring, undo, tab, the drawing |
| `readline/keys.rs` | the bytes of a terminal to `keypress` events, `emitKeypressEvents` |
| `readline/history.rs` | the history and the search in it |
| `readline/callbacks.rs` | `cursorTo`, `moveCursor`, `clearLine`, `clearScreenDown` |
| `readline/legacy.rs` | `readline.Interface` (a function), `createInterface` |
| `readline/promises.rs` | `node:readline/promises`: `Interface`, `Readline`, `createInterface` |

- Each step with a name is asked as in node, so a program can replace it: `rl._writeToOutput`, `rl._ttyWrite`,
  `rl.setPrompt`, `input.on`. Is it still ours, its steps run with no call.
- Not as in node: a step that has only a symbol there (undo, redo, yank, the state for undo) is not asked. `up` and
  `down` in a line of many lines that is wider than the terminal move the cursor, where node throws a TypeError.
  `rl.historyManager` has no `initialize` (the history file of the REPL).
- A paste of more than about 50 KB into one line is slower than in node (the array of the 2,048 states for undo
  loses its first element with each key, and `Array.prototype.shift` of ep9 moves all of them).
- The columns of a text (`src/node/util/width.rs`) come from a table of the answers of node (Unicode 17).
- The 21 programs `test-readline*.js` of node pass, and the prompts of npm (inquirer, clack, prompts, and enquirer up
  to the error that its Ctrl-C ends with) give the same bytes on a terminal as in node.

## The rest of node:fs

```text
fs.Dir, opendir*, cp*, watchFile, promises.open ─► Rust HostTable (`fs/dir.rs`, `fs/handle.rs`, `fs/cp.rs`, `fs/watch.rs`)
  FileHandle.readLines()[Symbol.asyncIterator]  ─► lazy strict TS (`lib/fs_lines.ts`, R2)
fs.watch, promises.watch  fs/watcher.rs ─► src/watch.rs (one watcher: one handle of the loop)
  Linux    one inotify queue at the reactor (`net/eye.rs`); `recursive`: a tree of names (`fs/watcher/tree.rs`)
  macOS    a file: one kqueue at the reactor; a folder: one stream of FSEvents for all
  Windows  ReadDirectoryChangesW, one thread for all     ignore ─► `fs/glob.rs` (minimatch), RegExp, function
  fs/streams.rs      ReadStream, WriteStream    ─► Rust HostTable + lazy Proxy (`fs/more.rs`)
  fs/copy.rs copyFile      fs/remove.rs the removal of a folder      fs/work.rs work of more than one step
fs/ops.rs, fs/cp.rs, .. ─► std, and crates/ep9_os (ep9_rt has no unsafe code)
```

- `ep9_os` has what std does not have (`access`, `statfs`, a clone of a file, junctions and file ids of
  Windows). On Linux it has `rename`, `chmod`, `utimes`, the copy of bytes and their like too, as direct
  calls of the kernel: in std each of them needs one more name of the C library, and the loader looks up
  every name at every start of ep9 (20 names: 13,000 instructions, 0.46% of `ep9 -e 0`).
- Each function has its three forms (sync, callback, promise) from one body, with the names, checks,
  errors and order of events of node 24.22.1 (`tests/e2e/fs/`).
- `fs.watch` has the events, names and errors of node and libuv on each system (`tests/e2e/fs/watch*.js`).
  What differs: with `recursive` on Linux a program that puts its own `fs.watch`, `fs.readdirSync` or
  `fs.statSync` there does not see it called, the watchers of the folders below are one handle of the loop
  (after `unref()` a new folder does not keep the program alive), and `ignore` does not know the drives and the
  `\\server` names of Windows; a tree on Linux also tells of names that are no UTF-8 (node leaves them out), and a
  folder that a file replaces at once is no uncaught `ENOTDIR`; a POLL gives at most 4,096 events, then the timers
  have a turn; macOS and Windows: if 65,536 events of one watcher wait, the next ones are one `change` with no name.
- `glob` in its three forms (`fs/glob/walk.rs`) goes the way of node's: the same order of the names and of the calls
  of `exclude`. The form with a callback and the one of promises read folders on a thread of the pool.
- Not built; each throws an error with its name: `openAsBlob`, `Utf8Stream`, `FileHandle.readableWebStream`, the
  stream option `windowsHandle`.
- There is no thread pool: one call of the system blocks the loop while it runs. The long operations go
  in steps, one for each POLL phase: `cp` of a folder one call of the system, `rm` 2 ms, `copyFile` at most
  16 MB (Linux: the kernel copies) or 1 MB. A large `copyFile` goes to a helper thread as one call on Windows,
  and where it writes over a file (ext4 writes that file to the disk at its close: 3 s for 1 GB).
- At most 16 removals run at once; the others wait, so that many `rm` calls do not use up the open files.
- A `write`, `writev`, `writeFile`, `appendFile` or `ftruncate` with a file number is `EBADF` if that number was
  closed after the call; a read is not checked. `writev` and `readv` keep the list as it is at the call.
- `cpSync` of a folder leaves the old file if it cannot write to it.
- At the end of a program or a worker (`process.exit()`, an uncaught error) the calls that wait for their turn are
  made before the event `exit` runs, as node's threads have made them by then (node can lose those of a worker);
  their callbacks do not run. A copy that runs ends first (in a worker it has 2 seconds when the program ends), and a
  write to a pipe ends after 10 seconds in which its reader takes nothing. ep9 does not wait for an open of a FIFO or
  a read of a pipe that nobody serves (node waits without end). A worker that is stopped from outside
  (`terminate()`, the end of its parent) can lose the calls that still wait for their turn; node makes them.
- `process.chdir` behind an async call with a relative path: on Windows the call keeps the directory that it had, on
  Linux and macOS it uses the new one, as in node. (`fs.realpath` with a callback keeps the old one on each system.)
- The removal of a folder calls `rmdir` first, as node does: a path that `rmdir` refuses (`dir/.`) loses
  nothing. It goes through open folders and not through paths, so a link that another program puts at the
  place of a folder meanwhile is not followed (node follows it).
- ep9 differs from node on purpose in four places. A copy of a folder into itself through a link is an
  error at the start (node copies until a path is too long). A copy with `COPYFILE_FICLONE_FORCE` on a
  system with no clone leaves the target as it is (node deletes it). An async write of a buffer that was
  transferred or cut before its turn is an error (node writes what is in the memory). A `FileHandle` or a
  `Dir` that a program forgets stays open until the end of the process (node closes it at some garbage
  collection).

## The modules that Rolldown and its plugins use

Rolldown 1.6.0, its command line and its official plugins load these too. `tools/rolldown-gate/run.mjs`
checks them: each public entry loads, the hooks of each plugin give the bytes of node.

| Module | Files | What is here |
|---|---|---|
| `node:querystring` | `querystring.rs` (Rust only) | all (reads `exports.unescape` and `exports.escape` at each call; `Function.prototype.toString` shows `[native code]` and host frames have no line number) |
| `node:url` | `url_legacy.rs` (the older functions, `Url` and `fileURLToPathBuffer`, in Rust), `web/url/node_url.rs` | all: `parse`, `format`, `resolve`, `resolveObject`, `Url`, `fileURLToPathBuffer` beside the WHATWG part (`Function.prototype.toString` shows `[native code]` and host frames have no line number) |
| `node:timers/promises` | `timers_promises.rs` (Rust), lazy strict-TS `lib/timers_interval.ts` | all (`setTimeout`, `setImmediate`, and `scheduler.{wait,yield}` are Rust F1 answer promises on `HostTable`; `setInterval` stays `async function*` in lazy strict-TS, R2). `timers.promises` has accessors until the first read or write of one of its 4 properties, because `import 'node:timers'` reads it |
| `node:stream/promises`, `stream.pipeline`, `Readable.from` | `stream/pipeline.rs` (Rust), lazy strict-TS `lib/stream_from.ts` | all (`pipeline`, `Readable.from`, `stream/promises.{finished,pipeline}`, `pumpToNode`, and `pumpToWeb` are Rust on `HostTable` + `crate::flow`; `fromReadable` for legacy streams stays `async function*` in lazy strict-TS, R2) except the parts of a pipeline that need `Duplex.from`, which throw |
| `node:zlib` | `zlib/` (Rust only) on the crate `ep9_zlib`, and the threads of `pool.rs` | everything of node 24: the 11 classes and their `create` functions, the 22 functions that take all data at once, `crc32`, `codes`, `constants`. The section "node:zlib" below has the differences |
| `node:http`, `node:_http_common`, `node:_http_incoming`, `node:_http_outgoing`, `node:_http_server`, `node:_http_client`, `node:_http_agent` | `http/` (Rust only; the parser is `ep9_http::node`) | the server (`http/server/`): `createServer`, `Server`, `ServerResponse`, `_connectionListener`, `setupConnectionsTracking`, `storeHTTPOptions`; the messages: `IncomingMessage`, `OutgoingMessage`, `HTTPParser`, the pool of parsers, `METHODS`, `STATUS_CODES`, `validateHeaderName`, `validateHeaderValue`, `maxHeaderSize`, `setMaxIdleHTTPParsers`; the client: `ClientRequest`, `request`, `get`, `Agent`, `globalAgent`. `WebSocket` and `CloseEvent` are names that throw `ERR_METHOD_NOT_IMPLEMENTED`. `http.MessageEvent` is a getter, as in node, so `require('http')` does not make the class |
| `node:https` | `http/https/` (Rust only), on `node:http` and `node:tls` | all: `createServer`, `Server`, `request`, `get`, `Agent`, `globalAgent` (also with the option `proxyEnv`) |
| `node:tls`, `node:_tls_common`, `node:_tls_wrap` | `tls/` (Rust only) on the crate `ep9_tls` | all names. The section "node:tls and node:https" below has the differences |
| `node:http2` | `net_names.rs` (Rust only) | only the names, so that `vite` loads (the vite plugins import it); each function and class throws `ERR_METHOD_NOT_IMPLEMENTED` with its name; the plain data are real |

`node:http`, from the bytes to the program and back:

```text
 bytes of a socket ─► parser.rs  feed(&[u8]) ─► ep9_http::node::Parser (llhttp's rules: requests, responses, any pieces)
                         │ the 7 functions of a parser object; ours run with no call of JS
                         ▼
                      common.rs  the pool, a table of header names ─► incoming.rs  IncomingMessage ─► the program
 the program ─► outgoing.rs  OutgoingMessage: the head as text, chunks, the queue ─► socket.write
                      ▲
                      server/response.rs  ServerResponse: the status line, 1xx answers

 request(..) ─► client.rs  ClientRequest ─► agent.rs  a free socket, a new one, or the queue ─► req.onSocket ─► the head goes out
                                               ▲ proxy.rs: the option `proxyEnv` (HTTP_PROXY, NO_PROXY)
 end of the response ─► the socket is free ─► the next request of the queue, or `freeSockets` with a guard against bytes
```

A connection of a server (`http/server/connection.rs`) has one record: the server, the socket, the parser, the queue of
requests and the queue of answers.

```text
 the reactor ─► net/handle.rs ─┬─► #parser is set:  parser.rs on_bytes ─► the parser         (no Buffer, no event)
                               └─► else:            socket.push ─► 'data' ─► parser.execute  (the way of a program)
   #parser is unset by: a listener for 'data' or 'readable', pipe, an upgrade, the end of the parser
```

- The bytes of a plain connection go to the parser straight. As in node, `parser._consumed` and `handle._consumed` tell it,
  and the ticks and the jobs run behind each part of a body: the turn ends there and `parser.rs go_on` has the rest.
- Not as in node: a parser has no `getAsyncId`, and
  its `execute()` from inside its own callback for a head is a parse error; a header value with a NUL byte and
  `httpValidation: 'relaxed'` is a parse error (the parser of node 24.22.1 never comes back from it).
- The client, not as in node: `http.WebSocket` and `http.CloseEvent` throw (no undici); `setGlobalProxyFromEnv` throws if there
  is a proxy (`fetch` cannot use one), and there is no `--use-env-proxy`; a proxy with TLS throws;
  no trace events, no output for `NODE_DEBUG=http`.

## node:async_hooks, node:diagnostics_channel, node:constants, node:punycode

```text
 engine (ep9_vm)      the context: one value. `then`, `await` and a job take it with them, and it is back when they run
      ▲                                                   (`jobs.rs`, ASYNC-CONTEXT; the promise hook: `abi/promise_hooks.rs`)
 scope.rs             for each other source of callbacks: { context, id, id of the maker, resource }
      ▲               keep ─► run ─► over      hold ─► run_held ─► let_go      bind
 timers.rs, keep.rs (files, ticks), turn.rs, child/, worker_threads.rs, stream/, addon.rs
```

| Module | Files | What is here |
|---|---|---|
| `node:async_hooks` | `async_hooks.rs`, `async_hooks/` (Rust only): `scope.rs` (ids and contexts), `storage.rs` (`AsyncLocalStorage`), `resource.rs` (`AsyncResource`), `hooks.rs` (`createHook`), `emitter.rs` | all |
| `node:diagnostics_channel` | `diagnostics_channel.rs` (Rust only) | all; the channels of ep9 itself below |
| `node:constants`, `node:punycode` | `constants.rs`, `punycode.rs` (Rust only) | all |

- A program that never loads `node:async_hooks` has no context: each source tests one flag of the thread, the engine one
  bit that its loop tested before. No cell of the engine is larger.
- A context is a Map from each `AsyncLocalStorage` to its store, copied at each change: `AsyncContextFrame` of node.
- The modules tell `child_process`, `tracing:child_process.spawn:*`, `worker_threads`, `console.log`, `info`, `debug`,
  `warn`, `error` and `tracing:module.require:*`. Not told: `tracing:module.import:*`, `process.execve`, the channels of
  web locks, and those of the modules that are not there (`http.client.*`, `net.*`, `udp.*`, `http2.*`).
- Not as in node:
  - The ids at the start are one lower. A worker makes fewer `MESSAGEPORT` resources.
  - `executionAsyncResource()` in a tick or in a callback of `node:fs` is an empty object while no `init` hook is on.
  - The hooks see no resource for a timer of `timers/promises`. The resource that `init` gets for a request of `node:fs`,
    a signal, a worker and the end of a pipe is a plain object; the one of a pipe of a child is its stream.
    The one of `crypto.randomBytes`, `randomFill` and `randomInt` is an Immediate (their type is node's
    `RANDOMBYTESREQUEST`), and the callback of `randomInt` runs in it, where node has a tick behind it.
  - `destroy` for a resource that the collector took comes after the job queue is empty.
  - Promises of node's own JS are not there: `import()` and the async functions of the library make fewer.
  - `console.assert`, `count`, `group`, `table` and `trace` do not tell the channel of `log`, `warn` or `error`.
  - An error in a hook ends the program, as in node. In a hook for promises it does so at the next call or loop of the
    code, not in the middle of a statement.
  - After a `run`, a callback of `queueMicrotask` that was made with no store, calls `enterWith` and throws: the listener of
    `uncaughtException` sees the store of the callback. In node it sees undefined.
  - `v8.promiseHooks` is not there.
- Tests: `tests/e2e/context/` and `tests/e2e/node/{diagnostics_channel,diagnostics_core,punycode}.js` against node;
  `crates/ep9_builtins/tests/async_context.rs` for the engine alone; `crates/ep9_cli/tests/addons.rs` for addons.

## node:test, and `ep9 run --test`

```text
 test(name, options, fn) ─► harness.rs ─► tree.rs ─► run.rs: before hooks ─► fn ─► its subtests ─► its plan ─► after hooks
                                                        │
 events.rs: test:start, test:pass, test:fail, ..  ◄─────┘ in the order of the tests ─► report.rs: spec, tap, dot, junit, lcov
      ▲
 runner.rs: a process for each file (wire.rs: its events as bytes of the V8 format), or `import` in this one (isolation none)
```

| Module | Files | What is here |
|---|---|---|
| `node:test` | `test_runner/` (Rust only) | all but coverage and the watch mode: tests, suites, hooks, plans, snapshots, `run()`, mocks of functions, properties, timers, dates and modules |
| `node:test/reporters` | `test_runner/report.rs`; the loops of `dot`, `tap` and `junit` in `lib/test_reporters.ts` | `spec`, `tap`, `dot`, `junit`, `lcov` |
| `assert.CallTracker` | `assert/call_tracker.rs` | all |

- `ep9 run --test [patterns]` takes node's flags: `--test-only`, `--test-name-pattern`, `--test-skip-pattern`,
  `--test-reporter`, `--test-reporter-destination`, `--test-concurrency`, `--test-timeout`, `--test-isolation`, `--test-shard`,
  `--test-force-exit`, `--test-update-snapshots`, `--test-global-setup`, `--test-rerun-failures`, `--test-randomize`,
  `--test-random-seed`, `--experimental-test-tag-filter` and `--experimental-test-module-mocks`. With no pattern it takes the
  files that have the names of tests.
- The process of a file has the command line of node: the flags of the runner (`config.rs`), its `execArgv`, `--require` and
  `--import`. With `--test-isolation=none` those modules run here, behind the global setup, and their hooks are those of the root.
- The numbers, the flags and the lists of a test are in Rust (`tree::Node`); its values are in one record for each test.
- Not as in node:
  - Coverage: a run that asks for it gives the warning that a node with no inspector gives, and goes on. No `--watch`, and
    `run({ watch: true })` throws.
  - The stack of an error has no frames of node's own files.
  - `mock.method` puts a method back whose name is a symbol. In node such a method is broken after `restore()`.
  - An `AbortError` of a child keeps its name and its text. node shows an empty error.
- Tests: `tests/e2e/node_test/`, `tests/e2e/assert/call_tracker.js` against node; the units in `src/node/test_runner/`.

## node:util (map M4 S4 RT-NODE-B, the util part)

- `node:util`, `node:util/types` and `node:sys` (DEP0025) are made at their first use (no cost
  at startup). `src/node/util.rs`, `src/node/util/` (`colors.rs`, `inspect_glue.rs`,
  `text.rs`, `types.rs`, `wrap.rs`), and `src/node/assert/compare.rs` (`isDeepStrictEqual`,
  loaded lazily on the first deep compare) are Rust host functions on `HostTable` (ports of
  node's `lib/util.js`, `lib/internal/util*.js`, `lib/internal/util/comparisons.js`,
  `lib/internal/tty.js`, MIT: `THIRD-PARTY-LICENSE`). Built-in primordials are taken from
  `ep9_builtins::TABLE` (a later or earlier user patch does not change them).
- `src/node/inspect.rs` is node's `formatValue` in Rust for `util.inspect`, `console.log`,
  `util.format` and the `%o`/`%O`/`%s` directives: all 12 options, `inspect.defaultOptions`,
  `util.inspect.custom` (called as node calls it: depth, node's options object with
  `stylize`, `util.inspect`), getters, prototype properties with `showHidden`, buffers and
  DataViews, cycles (`<ref *1>`), errors with `cause` and `errors`, node's 2 ** 27 budget.
- Built: `_extend`, `callbackify`, `debug`, `debuglog` (`NODE_DEBUG` at the first call),
  `deprecate` (once per code; `process.noDeprecation` as node reads it; ep9rt has no
  `--no-deprecation` or `--throw-deprecation` flags; ep9's `process.emitWarning` reads
  `process.throwDeprecation`, as node's does), `format`,
  `formatWithOptions`, `inherits`, `inspect`, `isArray`, `isDeepStrictEqual`,
  `markPromiseAsHandled`, `parseEnv`, `promisify` (with the custom forms of `setTimeout` and
  `setImmediate`), `stripVTControlCharacters`, `styleText`, `TextDecoder`, `TextEncoder`,
  `toUSVString`, `types` (43 checks).
- Built too: `MIMEType` and `MIMEParams` (`util/mime.rs`), `parseArgs` (`util/parse_args.rs`), `debounce` and
  `throttle` (`util/rate.rs`), `getCallSites` and the names of the system errors (`util/system.rs`), `aborted`,
  `convertProcessSignalToExitCode`, `diff`, `transferableAbortController`, `transferableAbortSignal`,
  `setTraceSigInt`, `_errnoException`, `_exceptionWithHostPort` (`util/more.rs`). With `setTraceSigInt(true)` a
  SIGINT writes node's line and ends the process; the stack of the code that runs is not behind the line. A signal of `transferableAbortSignal` in a message is a DataCloneError (node moves it).
- Gaps (route W6-HOOKS, an ep9_vm hook): `types.isArgumentsObject`, `isGeneratorObject` and
  `isModuleNamespaceObject` are near forms (shape checks); `isAsyncFunction` and
  `isGeneratorFunction` read the source text; a
  null-prototype object has no name of the constructor that made it (V8's map constructor).
- Gaps (inspect, other): node's east Asian width
  table is not used; no Map or Set iterator entries, no `arguments` and no module namespace
  forms; long outputs are built as flat strings (node's V8 ropes: a 135M-unit output takes
  node 46 ms and ep9rt release 39 s).

## node:events (lane SR-EVENTS)

- `src/node/events/` is a port of node v24.22.1's `lib/events.js` (MIT: `THIRD-PARTY-LICENSE`) to Rust: the class
  `EventEmitter`, its static members, the async iterator of `on`. No JS file is left.
- An emitter has node's own properties, and nothing else holds its state: `_events`, `_eventsCount`, `[shapeMode]`,
  `_maxListeners`, `[kCapture]`. So a program that reads, replaces or freezes them sees what it sees in node. Each
  step reads them again after a call into JS.
- A member that node calls by its public name (`this.on`, `target.removeListener`, `EventEmitter.init`) is read at
  that step. If it is still the function of the module, its steps run with no call; if not, it is called. The same
  for the 3 members of the builtins that node reaches in the open: `init.call`, `handler.apply`, `then.call`.
- The speed is in 4 things of `ep9_vm` (`src/abi/host_props.rs`). Each guard has a test for its way out:
  - a read and a write of a property that find its place in the shape lookup cache (`Cx::read_prop`, `Cx::write_prop`);
  - a read site for each read that all calls make (`static INIT: ReadSite`, `Cx::read_site`): the place of the property
    for the last shape, as an inline cache has it. The numbers 0 to 5 of the 32 sites belong to `emitter.rs`;
  - all fields of a new emitter in one store of a shape (`Cx::plan_puts`), when no setter, proxy, read-only or true
    inherited value can tell the difference;
  - the function that `once` adds, as a copy of a model (`Cx::new_closure_like`).
- A library function has the text `function on() { [native code] }`. The stack of an error has the line of the called
  function (`at EventEmitter.on (node:events)`), not the lines of node's helpers (`checkListener`, `_addListener`).
- `EventEmitterAsyncResource` is in `async_hooks/emitter.rs`; a getter makes it, as in node.
- Not there: the second part of the stack of an 'error' event that nobody handles (`Emitted 'error' event at:`).
- Tests: `tests/e2e/node/events_*.js` (against node, also with collections): `ways_out` (each way out of a short form),
  `order` (the order of all reads, puts and traps of 122 operations), `replaced` (which replaced builtins are called),
  `apply`, `statics`, `members`, `own_lists` (lists that a program made, long lists, many names), `given` (the functions
  that a program gets: a `function` of node has a `prototype` and runs with `new`), `once_stack` (deeply nested
  `once` wrappers throw a catchable `RangeError`), `worker_end` (a worker ends in the
  middle of each loop); node's own `test-event-emitter-*.js` and `test-events-*.js` in `tests/e2e/web/`;
  `crates/ep9_vm/src/abi/host_props/tests.rs`.

## EventTarget and the events links (map M4 W6, piece P2 EVT)

- `src/node/event_target.rs` and `src/node/event_target/`: node's `lib/internal/event_target.js` in Rust, as
  host classes (`event.rs`: `Event`, `CustomEvent`; `target.rs`: `EventTarget`, `NodeEventTarget`, the `on..`
  attributes; `listener.rs`: the list of listeners), and `src/node/message_event.rs` (undici's
  `MessageEvent`, which is node's global, in Rust). Both are read from the sources in the node v24.22.1 binary (MIT:
  `THIRD-PARTY-LICENSE`, "Node.js" and "undici"). Each record is made at its first use and kept in `K.mods`
  (`ep9:event_target`, `ep9:message_event`); these ids are not module ids. The errors and checks are those of
  `src/node/errors/` ("The errors of node").
- State that a program can reach in node is the same property here: the 4 symbol keys of a target, the Map of the
  types, the root and the listeners of a type, the 4 symbol keys of an event. The 7 private values of an event are
  2 private fields. A read has a short path for an object whose own data property is in the place that the class gives
  it (also one of a subclass, or with more properties), a write for an object with the shape of the class; node's
  steps run for any other one (a Proxy, a deleted or redefined property). A member that a program can replace is read
  at the step where node reads it.
- The globals `EventTarget`, `Event`, `CustomEvent` and `MessageEvent` are accessors until the
  first read or the first write to the global itself; then node's data property (writable, not
  enumerable, configurable). A write through another receiver (an object that inherits from
  the global, `Reflect.set`) lands on that receiver, as with node's data property.
  The change from accessor to data property is `settle` (`src/node/lazy_global.rs`, also for
  `Headers`, `Request`, `Response`, `console`, `structuredClone`, `DOMException` and a write of
  `process`): it keeps the global object in a fast shape, so the inline caches of global reads
  stay. Some cases still move the global to dictionary mode (correct, slower), for example: a
  symbol is behind the lazy one; more than 256 keys are behind it, or more than 64 and one of
  them is not configurable (`var` of a classic script); the global is not extensible; user code
  changes attributes on it, deletes keys that are not the last one or gives it a new prototype,
  with more than 64 keys behind the changed one or again and again; it has more than 1,020
  properties (the private names of the runtime count too). Each
  first read or write also gives the global a new shape, and the cache of one read in the code
  holds 4 shapes: a read that runs under 5 or more of them has no cache from then on.
- `node:events` takes an EventTarget in `once`, `on`, `getEventListeners`, `listenerCount`,
  `getMaxListeners`, `setMaxListeners` and `addAbortListener` (node v24.22.1's code). The
  MaxListenersExceededWarning of an EventTarget and of an EventEmitter goes through
  `process.emitWarning` (node's, with the `warning` event on the next tick and node's default
  print on stderr).
- Dispatch is node's: the listener order, `once`, `passive`, `capture` as part of the key,
  `handleEvent` objects (read at each dispatch), removal during a dispatch,
  `stopImmediatePropagation`, `ERR_EVENT_RECURSION`. A listener that throws (or returns a
  promise that rejects) is an uncaught exception on the next tick: a process
  `uncaughtException` listener takes it, else exit 1 and the report.
- AbortSignal (`abort.rs`) and MessagePort (`worker_threads/io.rs`) use the steps in Rust, and `create_fast_for_port`
  and `set_port_class` of `src/node/message_event.rs` (until a call gives the class, no value is a
  MessagePort). A `signal` option takes any object with an `aborted` key, as
  node's check does.
- Tests: `tests/e2e/web/` has programs of its own (`event_*.js`, `target_*.js`, `abort_*.js` and others) and 35
  of node's tests (`test-event-*.js`, `test-events-*.js`, `test-eventtarget*.js` of v26.14.0, on the helpers in
  `tests/e2e/web/lib/`). A program with `// node-flag: --expose-internals` reads node's
  internal modules in node and the same `K.mods` records in ep9rt. `tests/plain/` has
  `events_on_rings.js` (`events.on` with more waiting events than one ring of node's FixedQueue holds): a test of
  `tests/e2e.rs` runs it in plain mode only (a `--gc-stress` run of it takes too long).
- Gap (route `node:util`, stage 4): `console.log` of an Event or an EventTarget does not use
  their `util.inspect.custom` method (node/inspect.rs has no custom inspect), so the text
  differs from node's. [2026-12-14: `node/inspect.rs` now calls the `util.inspect.custom` method of an Event and an EventTarget (map M4 S4 RT-NODE-B).]
- Gap: the report of an uncaught listener error has the head `Name: message` (node:
  `Name [CODE]: message`), and its frames of the embedded files differ from node's.
- Gap (route ep9_vm, the GC): a weak listener (`kWeakHandler`) can live after a GC that would
  drop it in node: ep9's GC can keep the newest objects of a turn (a FinalizationRegistry probe
  keeps the last 2 of 4 objects; node drops all 4).
- Not here yet: `captureRejections` of an EventEmitter.

## Native addons (Node-API)

`ep9 run` loads addons that were built for node: `require('./x.node')`, `import` of one (with node's warning),
`module.createRequire`, `process.dlopen`. The C API is in `crates/ep9_napi`; `src/node/addon.rs` is its border here.

```text
 require('./x.node') ─► process.dlopen(module, path) ─► ep9_napi::load ─► dlopen, napi_register_module_v1
                                                                              │ calls back
 a turn of the loop ◄── Signal ◄── a native thread               napi_* ◄─────┘ exported by the program ep9
```

| Works | How it is checked |
|---|---|
| All 161 functions of Node-API version 10 are there | `crates/ep9_napi/tests/exports.rs` |
| node's own tests of Node-API | `node tools/napi-gate/run.mjs --ep9 <ep9> --strict`; those that do not pass are in `known-failures.txt`, each with its reason |
| The native library of Rolldown | `node tools/rolldown-gate/run.mjs --ep9 <ep9> --native`: node and ep9 run the same steps with the same library |
| Addons in workers, thread-safe functions, async work | the two above; `cases/race`, `waits`, `quits` of the gate |
| A wrong call (another thread, a closed scope, a deleted reference, NULL, a pending exception) gives a status | `tools/napi-gate/cases/misuse` |

Who loads addons: only the command `ep9 run`; `--no-addons` switches it off as in node, also in the `execArgv` of a
worker. A program that has ep9_rt as a library sets `RuntimeOptions::addons` (the default is false), and only the
feature `napi` of the crate has the code. When a runtime goes, also by `process.exit()`, the async work of its addons
comes to its end first; work that waits for ever holds the process, as in node.
`ep9 <file>`, the host of the fuzzer, the test262 host and `ep9rt` have no way to a library.

What does not work, or is not as in node:

- An addon that uses V8, nan or libuv is refused: `ERR_DLOPEN_FAILED`, which a program can catch. The text says that the
  addon needs a version for Node-API, or `Module did not self-register`, or names the function that the system does not
  find (`uv_*`). `napi_get_uv_event_loop` gives `napi_generic_failure`.
- `napi_async_init`, async work and thread-safe functions are resources of `node:async_hooks`, with node's ids and
  hooks. Their callbacks run in the context of their maker. node 24.22.1 keeps it for `napi_make_callback` alone: in a
  callback scope, at the end of async work and in a thread-safe function `getStore()` is undefined there.
- The finalizers of an addon run after the garbage collection, in a turn of their own. Those of the experimental API
  version run right behind it.
- `node_api_create_external_string_*` copies the text (`*copied` is false, the finalizer runs later).
- `ArrayBuffer.prototype.transfer` of a buffer that an addon owns throws. A typed array of such a buffer whose address
  does not fit its element size is a RangeError.
- A cleanup hook that is added twice is one hook (node ends the program).
- `process.exit()`, or an uncaught error in `napi_fatal_exception`, below a call of an addon: node ends the process
  there. In ep9 the code of the addon goes on until it returns (its calls that can run JS give `napi_pending_exception`,
  from version 10 `napi_cannot_run_js`), then the process ends with the same exit code.
- An exception of C++ that leaves a function of an addon ends the process. In node one that is thrown below another
  function of an addon, with no JS between them, can reach a handler of that one.
- Calls from a stack that the addon made itself (a coroutine): a garbage collection there ends the process, as in node.
- Windows: an addon that imports `node.exe` itself, without the delay-load of node-gyp, is refused.
- No library is closed before the process ends.
- Small differences (the status of rare calls): [the table of ep9_napi](../ep9_napi/README.md).

## node:worker_threads: the message ports (map M4 W6, piece P3 PORT)

```text
port1.postMessage(v, list) ─► clone::serialize ─► the queue of the other end (port.rs) ─► its Signal
POLL, after the tasks (loop_/handles.rs) ─► one turn for each message (turn.rs `messages`)
CLOSE ─► the end of a closed port leaves; the other end gets a close letter ─► the event 'close'
```

- MessageChannel, MessagePort and BroadcastChannel (also the 3 lazy globals), `receiveMessageOnPort`,
  the marks, the environment data and the constants of the main thread. `worker_threads/io.rs` is node's
  `lib/internal/worker/io.js` in Rust, `worker_threads.rs` the exports of the module and the native part following
  `src/node_messaging.cc` (async members `postMessageToThread`, `locks.request`, `locks.query` and
  `Worker.prototype[Symbol.asyncDispose]` are host functions via `src/flow.rs`, not `AsyncFunction`s).
- The order is node's. On Linux and macOS a POLL looks at the ports in the order of a list: a new port
  goes to its end, and one that a listener makes or gets goes right behind the port of that listener
  (`loop_/handles.rs`). On Windows it is the order of the first message. A POLL takes at most
  max(1000, what waits) messages of one port. A listener or a tick that throws, with a listener of
  `uncaughtException`, leaves the other messages to the next POLL. The CLOSE phase runs after CHECK, the
  last closed port first.
- A port with a `message` listener keeps the loop alive until `close()` or `unref()`. After the last
  timer the program ends, or `beforeExit` comes: what that timer sends to a port with no reference is
  not read before.
- A port moves in a transfer list, also through `structuredClone`; the messages that wait go with it.
  A message holds no object of the isolate that sent it: the bytes of a transferred ArrayBuffer are
  copied out and in again, two copies (`structuredClone` in one isolate copies nothing), a SharedArrayBuffer goes
  as its shared store, a port as its queue.
- `src/port.rs` and `loop_/handles.rs` hold no JS value and work from any thread (the test
  `two_loops_on_two_threads_talk`).
- `moveMessagePortToContext` (`worker_threads/moved.rs`): the object, the messages and the errors of the port are
  of the realm of the context.
- `locks` (`worker_threads/locks.rs`): one table of names for all threads of the program. Not as in node 24.22.1:
  a callback that throws gives its lock back, the end of a worker gives its locks to who waits for them, and a
  `steal` from another thread ends no process.
- `postMessageToThread` (`worker/threads.rs`) goes straight to the thread, not through the main thread, so a main
  thread that is busy does not hold it up.
- Gaps: a closed port in
  `structuredClone` gives a DataCloneError, and `receiveMessageOnPort` of a port that was moved in the
  same tick gives undefined; node 24.22.1 ends with a segmentation fault in both.
- Tests: `loop_/handles_tests.rs`, the unit tests of `port.rs`, `tests/e2e/threads/`.

## node:worker_threads: the Worker

```text
 the thread of the parent                          the thread "ep9-worker-<id>"
 new Worker(entry, options)  worker/class.rs
   n.open()   a loop handle, a Link
   n.start()  the start record, cloned ──────────► a Runtime of its own: isolate, loop, loader
 'online'  ◄── the loop handle ◄── Link ◄───────── before the entry runs
 'message' ◄── the public port ◄────────────────── parentPort.postMessage()
 'error'   ◄── Link: serializeError(e), cloned ◄── an uncaught error
 terminate()  Link::stop ────────────────────────► TerminateHandle + Waker
 'exit'    ◄── Link: the code; the thread is joined
```

- One worker is one OS thread with one `Runtime` (`src/node/worker.rs`). No JS value and no object of
  an isolate crosses: only the queues of the ports, the `Link` (Rust data) and the shared blocks of
  SharedArrayBuffers. A program that loads no `node:worker_threads` runs no code of this file but one
  test at its end.
- The entry is a file (also without its extension), a folder as `require` takes it, a file: or data: URL,
  or a text (`eval: true`). It runs in a callback of the poll phase, as in node: its immediates come
  first, then its timers, then what comes from outside.
  `process` of a worker is node's: no `chdir`, no `abort`, an own copy of `env`, a `stdin` that has
  ended. `process.exit()` ends the worker only. An exit code is any int32.
- The end of a runtime (the last turn, `process.exit()`, an uncaught error, a termination) stops its
  workers and joins them, for at most 2 s: a call into the system that does not return would hold it.
  Then the main thread ends the process beside such a worker (node 24.22.1 on macOS waits without an end
  if a worker reads a pipe that has no writer). A text of a worker that nobody reads is output of the
  program: the end waits for its reader as it does for a text of the main thread, 10 s (node drops it).
- `terminate()` ends JS code, `Atomics.wait`, a RegExp and the wait of a loop at their next look. A
  loop of long calls of builtins ends after the call that runs (`ep9_vm`: `call::host_return`). One long
  step of the engine is finished first: `<` on two strings of 16 MB, a long rope as a key, `toUpperCase`
  of 8 MB, `eval` of a large text, a spread of a large object.
- What the threads of a program share besides the ports: the current folder (`process.chdir()` of the
  main thread is seen by every worker at its next read), the writes that wait for stdout and stderr (one
  queue for each, so a line of one thread is never cut by another one), and on Windows the numbers of
  open files. `process.title` and `process.env.TZ` of a worker change only what the worker itself reads.
- A child process of a worker outlives it, as in node; a blocking call (`spawnSync`) of a worker that is
  terminated kills its child and ends (node waits for the child). One waiting thread stays for each child
  that still runs.
- If a loop comes back late and several events wait, they come in node's order: the ends of workers and
  the ports, the streams of children, the ends of children, then the immediates (`loop_/handles.rs`). One
  thing is not copied: on Linux and macOS what node read in the pass just before keeps its place in front.
- The end of a worker comes in a callback of its own, behind the messages and the error, each of which has
  one too: a promise that waits for a message goes on before `exit`. One case is node's other form: a
  parent that was busy until 100 ms after the end gets the messages, `online`, `error` and `exit` in one
  callback, with no tick and no promise job between them. In node about 1 ms is enough for that, and a slow
  machine too: with 6 busy processes beside it, a program that waits for `message` and then listens for
  `exit` lost the end in 27 of 40 runs on linux-x64 (node 24.22.1).
- `process.hrtime()`, `process.uptime()` and `performance.now()` count from the start of the program in
  every thread. On Windows the threads take the numbers of their files from one set.
- At the end of a worker still run: the promise jobs behind an error, those that an `exit` listener
  queues, and the ticks behind an error of the entry. One difference: an `exit` listener that throws
  in `process.exit()` runs once, in node twice.
- A worker whose parent has no stream for its output writes to the stdout and stderr of the process at once. In node
  the text goes through the parent's loop, so two threads that write can give another order. If the program reads
  `worker.stdout`, or if `process.stdout` of the parent is a stream already, the text goes that way here too. A pipe
  with no reader: in node the main thread gets the error `EPIPE`, which ends the program; here the worker that
  writes gets it (the console drops it, as that of the main thread does).
- glibc: from the first worker on, freed blocks above 128 KB go back to the system
  (`ep9_os::return_big_blocks`): 70 MB in place of 320 after 160 workers, but 1 MiB moved to a worker and
  back takes 0.63 ms in place of 0.14.
- The stack of a worker is `resourceLimits.stackSizeMb` (default: that of the main thread, reserved,
  not used memory). `maxOldGenerationSizeMb` is the limit of its heap (at least 12 MB): a worker that reaches it ends
  with `ERR_WORKER_OUT_OF_MEMORY`. The heap keeps young and old objects in one place, so
  `maxYoungGenerationSizeMb` is shown and has no part of its own, and so is `codeRangeSizeMb`.
- `worker.stdin`, `stdout` and `stderr` are node's streams (`worker/stdio.rs`). They are made when a program asks for
  them: a worker that only logs costs no stream in the parent.
- `env: SHARE_ENV` shares one table of names and texts. `execArgv` and `NODE_OPTIONS` are checked as node checks them
  (`worker/exec_argv.rs`), and the worker has those options in place of its parent's (`cli/node.rs` `of_worker`): `-r`, `--import`,
  `--input-type`, the warnings and so on.
- `getHeapStatistics`, `cpuUsage`, `getHeapSnapshot`, `startCpuProfile` and `startHeapProfile` answer also when the
  worker runs JS with no end; what is in the files: the section of `node:v8` below.
- A file number of one thread is not open in another one.
- Tests: `node/worker/tests.rs`, `tests/e2e/workers/`.

## node:vm (map M4 W8)

- A context is a realm of the isolate (`Cx::create_realm`, `Cx::with_realm`; the public API).
  All of it is Rust (`src/node/vm/`; a port of node's `lib/vm.js`, MIT: `THIRD-PARTY-LICENSE`):
  `mod.rs` the exports and `createContext`, `context.rs` the realm (with V8's `console`, whose
  methods do nothing) and its global object, `script.rs` the classes and the `runIn*`
  functions, `function.rs` `compileFunction`, `compile.rs` the compile, the run and `import()`,
  `arrow.rs` the arrow lines. The order of the checks and of the reads of the options is node's,
  and so are the calls: `vm.runInThisContext` calls `Script.prototype.runInThisContext`, and that
  the `runInContext` of the parent class, if a program replaced them.
- The sandbox object is not the global object of the context, as in node. The global is a guarded object
  (`Cx::guard_global`, `ep9_vm/src/guard.rs`): each of its internal methods is a function of `context.rs`, with the
  steps of node's interceptors. So a name is read from the sandbox at each access, nothing is copied at the entry or
  the exit of a run, and a function of the context that runs later sees the sandbox as it is then. The head of
  `context.rs` has the table of the steps.
- Errors have node's arrow lines (`file:line`, the source line, `^`) before the stack: a
  SyntaxError always; a thrown error when `displayErrors` is true and its first frame is in
  the script's file. node marks the throw, but ep9's stack names where the error was made, so
  `arrow.rs` reads only the source line of that frame. It shows the arrow for the head of a
  `throw` statement (`throw new E()`, `throw E()`; the arrow marks `throw`) and for text that
  looks like the load of a name or a property (`null.x`, a name that is not defined). It shows
  no arrow for `new`, `super(`, a class (its default constructor) and a call whose `(`,
  template, `[` or `?.` comes after the callee on that line (after spaces only): the code can
  throw that error on another line.
- Gap, arrow lines (G; route RT-VM-ORIGIN, ep9_vm: the throw site): no arrow for an error made
  by `new`, `super(`, a class or such a call, and none for an error of the engine at a call
  (`f()` when `f` is not a function); node has one. The arrow is on the line where the error
  was made, not on node's line (the throw), for: a call that looks like a load on that line (a
  parenthesized callee `(a.f)(x)`, a line break or a comment before the call's `(`, a method
  name with `(` on the next line, a tag with its template on the next line); an error that the
  code catches and throws again on another line; an error that a built-in error constructor
  makes as a getter or a Proxy trap (`get: Error`).
- `compileFunction` is a wrapper script; before it runs, `compile.rs` checks the body alone with
  the `Function` constructor's frontend (`compile_function_ctor`), so a body that closes the
  function early is a SyntaxError (`Unexpected token '}'`, no arrow line) and none of its code
  runs.
- Cached data (`cached.rs`): the bytecode of the script, with the version of the format, the build of ep9 and the
  SHA-256 of the text. Not as in node: `cachedDataRejected` is true where V8 finds the source in a cache of its own.
- `measureMemory` (`memory.rs`): the heap is not counted by contexts, so each other context has the estimate 0.
- Gaps (G): `Object.getPrototypeOf(globalThis) === Object.prototype` is true in a context (node: false); `var v;
  delete v` leaves `v` in the sandbox; some orders of the traps of a Proxy as the sandbox; the arrow lines name
  the file of the script, not its `//# sourceURL` (the stack names that, as in node).
- Refused, never dropped (`ERR_INVALID_ARG_VALUE`, "is not supported by ep9_rt", after node's checks of that option
  group and before any code runs): `timeout` and `breakOnSigint: true` (a stop of the isolate cannot be taken back,
  H23), `microtaskMode: 'afterEvaluate'` (one job queue per isolate; a host function runs no checkpoint, H40). In `runInNewContext` the refusal comes before some of node's later checks, so a call with 2 bad
  options can name another option than node does. `codeGeneration.wasm: false` holds as it is (no WebAssembly).
- `codeGeneration.strings: false` (`contextCodeGeneration` of `runInNewContext`): in that realm
  `eval` and the 4 function constructors throw node's EvalError before a parse, also `eval` of a
  value that is not a string (as node; ECMA-262 returns the value). The mark is on the realm
  (`src/node/vm/mod.rs`, `compile_strings`), so a function of the realm that other code calls throws
  too, and an `eval` of another realm works inside it.
- `import()` in vm code goes by the script that it stands in, at any time (also in a job or in a function that is
  called later): `ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING` with no `importModuleDynamically`,
  `ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING_FLAG` for a function (node 24 without `--experimental-vm-modules`), and the
  loader of the program, with the modules of the main context, for `constants.USE_MAIN_CONTEXT_DEFAULT_LOADER`.
  createContext's option is checked, then not used.
- Each run of a vm script adds its unit to the VM's unit list, which only grows (route
  RT-UNIT-FREE, ep9_vm): a loop of `runInThisContext` or of one `Script` grows memory until
  the isolate drops.
- The unit cache (`src/module/units.rs`, route RT-VM-UNIT-CACHE): the vm compiles (`Script`,
  the `runIn*` functions, `compileFunction`), the load hook and the CommonJS loader keep their
  units by the whole compile input: the kind, the file name, the line and column offsets and
  the text. So a source that repeats (a module that each realm imports, a script run in each
  new context, a file that `require` loads again after its `require.cache` entry is deleted)
  compiles at most twice; a changed text compiles again. The import() policy and every realm value are
  not in the key or the value: the cache holds Rust data only and pins no realm. A key's first
  compile keeps only its hash (at most 16384, then the set is cleared), so a program that
  compiles each source once keeps no unit; from the second compile on the unit is kept. Bounds:
  4096 entries and 64 MiB (an estimate of the text and the unit's vectors: about 4 MB of
  source); a unit above 16 MiB is not kept; the entry used longest ago goes first. A bigger
  graph that each realm loads in the same order gets few hits (route RT-UNIT-CACHE-SCAN). An
  error is not kept. A hit still copies the unit, as the VM takes each unit by value (route
  VM-UNIT-SHARE, ep9_vm).
- Not built: the `vm.Module` classes (node has them behind `--experimental-vm-modules`).

## node:perf_hooks and node:v8

- `node:perf_hooks` is node's: marks, measures, `PerformanceObserver`, `timerify`, `nodeTiming`, the histograms
  with their statistics and `export()` (`perf_hooks/`). `uvMetricsInfo` and the idle time are those of the loop of
  ep9 (`loop_/probes.rs`). No entries of the type `resource` for `fetch`.
- `v8.serialize`, `v8.deserialize` and the 4 classes give V8's bytes (`v8/serdes.rs` on `src/clone/`).
- The engine is not V8, so some names answer in the form of node with what this engine has (the table at the head of
  `v8.rs`): the numbers of its heap; a heap snapshot and a CPU profile with no objects or functions in them; zeros for
  the code and the C++ heap of V8; `queryObjects` checks its arguments and throws `ERR_METHOD_NOT_IMPLEMENTED`;
  `setFlagsFromString` keeps the flags and changes nothing but `cachedDataVersionTag()` and the function `gc`.
- Tests: `tests/e2e/node/{perf_hooks,perf_histograms,v8_serdes,v8_module}.js`.

## structuredClone and DOMException (map M4 W6, piece P1 CLONE)

- `src/clone/`: a serializer (`write.rs`) and a deserializer (`read.rs`) of the V8 wire format,
  version 15 (node 24's), for the tags in the table of `src/clone/mod.rs`; the steps are V8's
  (`value-serializer.cc`, BSD: `THIRD-PARTY-LICENSE`). `structuredClone` writes the value, then
  reads it back in the same isolate, as node does. `DOMException` is Rust
  (`src/clone/domexception.rs`, a `HostTable` port of node's, MIT), made at the first read of the global
  or the first DataCloneError, kept as `K.mods["ep9:domexception"]`.
- Both globals are accessors until the first read or write (as `console`); then data properties
  as node's (`structuredClone` enumerable, `DOMException` not).
- A value that cannot be cloned throws a DataCloneError (a DOMException, code 25) with node's
  text (`#<WeakMap> could not be cloned.`, the source of a function, ...). A graph deeper than
  10,000 levels, or one that fills the native stack first, throws node's RangeError `Maximum
  call stack size exceeded` (node stops near 2,217 object levels: M, v24.22.1).
- Transfer: node's checks in node's order; after a write that succeeds each listed ArrayBuffer
  is detached and its store goes to the clone (`array_buffer_copy_and_detach`: no byte copy).
  A SharedArrayBuffer clones to a new object on the same block.
- Bad bytes give the Error `Unable to deserialize cloned data.` (a version other than 13-15:
  V8's version error); unit tests `src/clone/tests.rs`. Byte goldens: `src/clone/goldens.txt`,
  written by `node src/clone/goldens.cjs` (node 24; v26.14.0 gives the same bytes).
- The DOMException tag (`\`, kind 1, an index) is ep9's own (node writes an index into its
  host object list). As node, the name, message and stack of each DOMException come after the
  value: the stack is read after the transferred buffers are detached, and it is cloned as a
  value (an object keeps its identity in the clone).
- Fast forms of the writer (`write.rs`; the ways out: `tests/e2e/clone/fast_forms.js`): an object with
  at most 16 keys, all of them names of data properties (`Writer::fields`), and an extensible Array
  whose elements are a dense store with no hole (`Writer::elements`). After each value that is an
  object the rest is read again, because a getter in it can have changed anything.
- Gaps (G), each needs an API outside the public embedding API (route W6-HOOKS):
  - A generator, an array or string iterator, an `arguments` object and a module namespace
    clone as plain objects; node throws a DataCloneError (no public read of the object kind).
  - A Symbol wrapper whose prototype was changed clones as a plain object (no public read of a
    Symbol wrapper's value but `this_primitive_value`, tried only on `Symbol.prototype`).
  - The text of a Proxy is `[object Array]` or `#<Object>` by IsArray; node describes the
    target (`#<Map>` for a Proxy of a Map; no public read of the target).
- Other gaps (G): `new structuredClone()` throws (a built-in closure is no constructor; node's
  is a JS function); the text of a native function uses its `name` property; a Number is `I`
  when its value is an int32 (V8: when it is a Smi; a V8 double-kind array writes `N`, which
  ep9 does when one element is not an int32). No host objects of node but DOMException and MessagePort.
- Gap (a product call; M, node v24.22.1): a getter that detaches an ArrayBuffer after it is
  written and before a view on it is written gives a DataCloneError in ep9 (the view is out of
  bounds) and no listed buffer is detached; node writes the view's stored offset and length (a
  view on the copy, or, for a listed buffer, a read error after the other listed buffers are
  detached).

## The network reactor (MVP item W4-2)

- Lazy start: `loop_/reactor.rs` makes one tokio current-thread runtime (tokio =1.55.0, the
  features `net`, `rt`, `time`; DL RT-NET-DEPS) at the first listen or connect. Before it, POLL is the
  stage 1 condvar wait. Startup: a run with neither makes no tokio runtime; `ep9rt -e 0`:
  row RT-NET-START-READ. [2026-12-25, PR #261: on macOS a wait with a time limit is a wait on a kqueue of its own (mio), because the condvar ends late there]
- The POLL pass: one `block_on` per POLL wait. It serves only the sockets that tokio woke (the
  ready list), at most 64 accepts and 4 reads per socket per pass; a post, a wake or IO work
  ends it. A 0 timeout still turns the IO driver once; so does the wait after a pass that
  ended before the driver turned (a socket with work in every pass cannot starve the others).
  A wait of t ms ends at t ms, as the condvar wait (macOS: up to 1 ms later). A
  listen that fails keeps no socket and, if it was the first, no tokio runtime.
- `ByteHandler` (src/net/): Rust only, no JS; it runs inside POLL and reaches its connection
  only through `ConnCx` (no `Loop` call: the loop is borrowed then). `ConnCx::push` asks for a
  turn (`Task::Io`; W4-4: the request turn); a pushed task ends the POLL wait, and it is
  dropped if its connection closes in that POLL (ids are given again; `on_close` tells the
  handler). Open sockets keep the loop alive. `on_data` that used none of its bytes gets them
  again only with new bytes, a resume or an empty out buffer. `on_sent`: a write that had to
  wait is complete.
- Backpressure: a connection with bytes left to write, or paused, is not read; its in-buffer
  waits. A paused connection that is watched (`net_watch`) reads up to 64 KiB ahead with no
  `on_data`, so a peer that leaves closes it. `finish` ends the write side after the bytes
  before it (a FIN); the reads go on. The out buffer frees the bytes it sent also while it
  never empties, and an empty one keeps at most 256 KiB. Not built: EMFILE back-off on accept,
  `unref()` of a listener, a close callback.
- Tests: `loop_/tests.rs` K1-K7 (the IO wait), `net/tests.rs` N1-N20 (loopback echo, 16
  clients, a 0-timeout POLL, the W4-4 seam, a port in use, a reset peer, IPv6, a dropped loop,
  70 sockets in one pass, a source with work in every pass, a listener id given again,
  backpressure, a part request, the task of a closed connection, a task with no IO work, a
  steady write backlog, a watched peer that leaves, reads after `finish`, the room of an empty
  out buffer), `runtime.rs` R1-R3 (with the VM turn host). The pass runs with no tokio coop
  budget: before tokio 1.55 a budget stop in a pass that ends Ready lost the wake of that socket.

## node:net and node:dns

```text
 Socket, Server (node/net/)  ─►  TCP, Pipe: socket._handle (handle.rs)  ─►  net/sock.rs: descriptors and bytes
                                          ▲  one turn for each event: Task::Net(id), Task::NetClosed(id)
 dns.lookup (node/dns.rs)    ─►  a thread of node/pool.rs: getaddrinfo  ─►  Task::Completion
```

- The sockets are at the same reactor as those of `Ep9.serve` (above): the first `listen` or `connect` makes the
  tokio runtime. A program that loads no `node:net` runs none of this code.
- The order of the events of a socket is that of libuv: connect, read, write, end of the write side, and the close in
  the CLOSE phase. What no event of the system brings (the end of a write side with nothing left to send, a connect that
  failed in the call) has its turn behind the events of the POLL and before the immediates (`Net::take_fed`, libuv's
  pending queue). A listener gives one connection for each POLL (Windows: 32). A socket that does not read hears
  nothing of its peer.
- The events of a socket run in the async context that made its handle (`Held::Socket`). A connect (`Held::Connect`), and
  a write or an end that must wait (`scope::bind_once`), run in the context of their own call, as in node. The agent of
  `node:http` gives a used socket the context of the next request (`handle.asyncReset`), and asks before if bytes wait
  that no event told yet (`handle.hasPendingRead`: one `recv` with `MSG_PEEK`).
- A write goes to the system in the call. Of what the system does not take, less than 64 KiB is copied and waits;
  more stays in its place, and the runtime keeps a second ArrayBuffer on the same bytes
  (`Cx::second_array_buffer`), because a program may give its buffer away (`transfer()`) before the write is over.
  Parts of a `writev` below 16 KiB go in one call, 1,024 of them for a turn, as in libuv.
- The buffers of the runtime for reads and for the text of a write start in the middle of a page (`net/room.rs`):
  AMD Zen 3 and Zen 4 copy at half the speed from the first 31 bytes of a page, where `malloc` puts large blocks.
- What keeps the process alive: a listener and a socket that reads, if they have a reference, and each request
  (connect, write, end) with or without one. `process.getActiveResourcesInfo()` names them.
- `process.exit()` in the middle of a write: the bytes that wait are lost, as in node. A worker that ends closes
  its sockets; a socket cannot go to another thread. The file of a local listener goes at its close, at the end of a
  worker and at the own end of the program; after `process.exit()` or an uncaught error of the program it stays (node).
- `getaddrinfo` runs in at most 4 threads, which end after 1 second with no work.
  its sockets; a socket cannot go to another thread.
- `getaddrinfo` runs in 2 threads of `node/pool.rs`, which end after 1 second with no work: libuv also lets 2 questions
  wait at a time. The 4 threads of `node:zlib` are others, so a name server with no answer stops no packer.
- Differences from node: a buffer that the program changes while less than 64 KiB of its write wait (node sends
  the new bytes, here the old ones go out); the rules of a `BlockList` are shown in the order of their insertion; no channels of
  `node:diagnostics_channel` and no entries of `node:perf_hooks` for `net` and `dns`; a `BlockList` and a
  `SocketAddress` cannot be cloned to a worker; an empty path of a `BoundSocket` is an error (node on Linux: a name
  that the system picks). Two sockets of one program that have events in the same POLL can come in another order.
- Tests: `tests/e2e/net/` (each program gives the bytes of node), the unit tests of `net/sock.rs`, `node/net/` and
  `node/dns.rs`.

## node:dgram, and the questions of node:dns to a name server

```text
 Socket (node/dgram/)        ─►  UDP: socket[kStateSymbol].handle  ─►  net/udp.rs: a descriptor, the sends that wait
                                          ▲  one turn for each event: Task::Udp(id), Task::NetClosed(id)
 Resolver (node/dns/)        ─►  ChannelWrap: resolver._handle     ─►  net/dns/: a channel
   message.rs   the format of questions and answers                        UDP, one socket for each server
   config.rs    the servers and the times of the system                    TCP after an answer that was cut
   hosts.rs     the file of names, for `reverse`                           Task::Completion(question)
```

- A send goes to the system in the call, in one `sendmsg` with the parts of a list. Only what the system has no room for
  waits. A callback comes in the next turn, as in node.
- A turn reads at most 32 datagrams of one socket, each into the same 64 KiB of the runtime. The program gets a `Buffer`
  of the right size.
- Nobody listens at the peer: Linux tells a connected socket so with an error and with no "readable", so `Inbox`
  (`net/udp.rs`) waits for both. The program gets its `'error'` event, and a question goes to the next server at once.
- A channel does what c-ares 1.34 does with the flags that node gives it: the server with the fewest failures first; a
  time for an answer that follows from the answers before (250 ms at least, 5 times the average), doubled after each
  round, with some chance in it; no EDNS, and no store of answers.
- An answer counts only if it came on the connected socket of its question, with the id and the question that were sent.
  The id is random, and the system picks the port. A message is read to its end before one record of it is used: each
  length is checked, and a pointer must go back.
- The settings: `/etc/resolv.conf` and `RES_OPTIONS`; on macOS those that the system has for all programs
  (`dns_configuration_copy`), on Windows those of its network adapters (`GetAdaptersAddresses`), the cheapest way first
  (`ep9_os::dns`). They are read at the first question.
- `dns.setServers` makes a new default `Resolver` and new functions on both modules, so a function that a program has
  keeps its servers (node).
- A `Resolver` that nobody has ends when its questions have their answers: a FinalizationRegistry frees the channel.
- A name that ends in `.onion` goes to no server: `ENOTFOUND` (RFC 7686).
- Differences from node, `dns`: a time ends when it ends (node looks once in a second, so a question waits up to 1 s
  more); the address of `setLocalAddress` stays when the settings are read again; a server in the form `dns://..` in
  `/etc/resolv.conf` is not read; no entries of `node:perf_hooks`; a connection that ends in the middle of an answer is
  a failure at once (node waits for the time); an answer is good although another record in it has no data, or belongs
  to a name that is no host name (node: `EFORMERR`, `EBADNAME`).
- Differences from node, `dgram`: a list of more than 1,024 buffers is sent (node: `EMSGSIZE`); a view of a detached
  buffer is an empty datagram (node throws); after `bind({ fd })` with the descriptor of another socket that does not
  read yet, only the new socket has it.
- Tests: `tests/e2e/net/dgram.js` and `dns_resolver.js` (a name server in the program itself), the unit tests of
  `net/dns/`, `ep9_os::dns` and `ep9_os::socket::udp`.

## node:tls and node:https

```text
 TLSSocket, Server (node/tls/)      one more net.Socket; its _handle has the methods of TLS too
   │ bytes of the system ─► net/sock/tls.rs ─► ep9_tls::TlsEngine (rustls, aws-lc) ─► plain bytes ─► 'data'
   │ socket.write        ─► the same engine ─► records ─► the system, in the same call
   │ what JS must decide ─► SockEvent::Tls(event) ─► tls/wrap.rs: SNICallback, 'resumeSession', 'OCSPRequest', 'session', ..
   └ a Duplex of the program in the place of a socket: tls/duplex.rs moves the records
 https.Server, https.Agent (node/http/https/) ─► the server and the client of node:http; a connection is a TLSSocket
```

- The protocol is that of rustls: TLS 1.2 with ECDHE and AES-GCM or ChaCha20, and TLS 1.3. Its keys, signatures and the checks of
  certificate chains are aws-lc (C and assembler; its build needs a C compiler, as Rust itself does on Linux).
- A record is opened in the buffer of the read, and its plain bytes go to the program as one chunk, as in node; full records
  (16 KiB) that come together are one chunk of up to 64 KiB. A write is packed and sent in its own call. A connection that waits has
  no buffer: the connections of a loop share them.
- rustls asks no certificate check: the chain is checked after the handshake with the rules of node (`checkServerIdentity`,
  `authorizationError`), and a client holds its last flight back until the program took the server.
- A server with contexts for names (`addContext`, `SNICallback`): the one for the name gives the certificate and its authorities.
  The versions, suites, curves, signature algorithms and tickets stay those of the server, so a name makes no server weaker. The
  curve is the choice of OpenSSL (X25519 where a client has it), not that of rustls.
- While the program of a server thinks (`SNICallback`, 'resumeSession', 'OCSPRequest'), the connection takes 64 KiB, and the rest
  waits in the system.
- The small writes of one turn go out together: the first at once, the next ones as one record.
- The sessions: a server of TLS 1.2 or 1.3 gives tickets (two for TLS 1.3, as in node); `ticketKeys`, `setTicketKeys`,
  `sessionTimeout` and the events 'newSession' and 'resumeSession' are there. The buffer that a client gets from `getSession()` is
  a token of this process (rustls has no bytes for a session): it cannot be stored in a file or sent to another process.
- The certificates that a program trusts with no `ca`: the list of node 24.22.1 (`ep9_tls/data/roots.der`,
  `scripts/sync-node-roots.sh`), with `NODE_EXTRA_CA_CERTS` and `tls.setDefaultCACertificates`. Those of the system
  (`getCACertificates('system')`, `NODE_USE_SYSTEM_CA=1`, `--use-system-ca`) are read only if a program asks. A file of `NODE_EXTRA_CA_CERTS` that cannot be read to its
  end is told when the module is loaded.
- The code and the text of an error are those of a node that is built with BoringSSL, because aws-lc is one
  (`ERR_SSL_TLSV1_ALERT_PROTOCOL_VERSION`, `error:1000042e:SSL routines:OPENSSL_internal:..`).
- What rustls does not have, and what happens then:

| Asked for | Here |
|---|---|
| TLS 1.0 and 1.1 | the handshake fails (`UNSUPPORTED_PROTOCOL`, or the alert of the peer) |
| suites with static RSA, CBC, finite fields, PSK | the names are known. They choose nothing: with TLS 1.3 the connection works, with TLS 1.2 alone the handshake fails (`NO_SHARED_CIPHER`, `NO_CIPHERS_AVAILABLE`) |
| `pskCallback` | no effect and a warning of the process, as node on BoringSSL has no effect |
| `renegotiate()` | false and `ERR_TLS_RENEGOTIATION_UNSUPPORTED`; a peer that asks gets `no_renegotiation` |
| `getFinished()`, `getPeerFinished()`, `getTLSTicket()` | `undefined` |
| `dhparam` | checked (at least 1,024 bits), and not used |
| `@SECLEVEL=0` and `1` in `ciphers` | they let shorter keys and SHA-1 into a chain, as in node (the level is 2 without them). A peer that signs with an RSA key below 2,048 bits is refused at every level. `3` to `5`: `ERR_SSL_INVALID_COMMAND` |
| an engine (`clientCertEngine`, `privateKeyEngine`) | `ERR_CRYPTO_CUSTOM_ENGINE_NOT_SUPPORTED` |
| `certificateCompression` | refused |
| `enableTrace()` | no text |

- Other differences: a name that ends in a number (`sni.0`) or is an address is not sent to the server, and a dot at the end of
  a name is cut off; a client always asks for an OCSP answer, so a server hears 'OCSPRequest' also from a client that did not
  set `requestOCSP`; a client that goes on with a session of TLS 1.2 gets a new 'session' event; a record with no bytes in the
  handshake ends the connection (node allows 32 in a row); after a record that is no record the alert is `decode_error`.
- Tests: `tests/e2e/tls/` and `tests/e2e/https/` (each program gives the bytes of node), `crates/ep9_tls/tests/engine.rs`, the unit
  tests of `net/sock.rs`.

## node:zlib

```text
 new Gzip(), createGzip()      zlib/stream.rs    a Transform; its _handle (zlib/handle.rs) has a number ─► a codec of ep9_zlib
   write(chunk, callback)      the next output is there already? ─► the callback in the next turn
                               else a thread of node/pool.rs ─► Task::Completion ─► push, callback
 gzip(data, callback)          zlib/oneshot.rs   no stream: a thread takes all bytes to the end ─► Task::Completion
 gzipSync(data)                                  no stream: here, in the call
                               (options with `info`, a getter, a name that zlib does not know: node's way, with a stream)
```

- The codecs are in Rust, with no C code and no build script: `zlib-rs` for deflate, gzip and zlib, `brotli` and
  `brotli-decompressor`, `structured-zstd`. `ep9_zlib` gives them one form and the errors of node. The packed bytes are not
  those of node; each program that unpacks reads them.
- A codec that packs zstd stays on the thread where it began (the crate does not let it move): its stream has a seat there.
- A thread works ahead: after the output that JS asked for it fills the next ones of the same chunk, at most 128 KiB, so
  a large answer needs one turn of the loop and not one for each 16 KiB. JS sees the same outputs in the same order,
  also if it changes `_chunkSize` or calls `_handle.writeSync` in between: what waits goes out first (`Early`).
- The events of a stream and its callbacks run in the async context that made it: its `_handle` is the resource `ZLIB`.
- A new stream is made in one step from a template (`stream/duplex.rs`, `new_below`) if the program changed nothing that
  the constructors use and the options have no getter; else by the steps of node. `zlib_create.js` tests each way out.
- The memory of a codec is not in the heap of the VM: it is freed at `close()` and at the end of the stream. For a handle
  that nobody closed: at the next look for dead ones, which a new codec makes once there are 64, and each time that
  their count has doubled.
- Differences from node: some kinds of broken brotli and zstd data give another error number of the same class (a block
  switch where there is one block type; `corruption_detected` for `dstSize_tooSmall`); broken literals of zstd that
  node unpacks to wrong bytes are an error; `params()` changes the level, and the strategy is the default one from then
  on; the brotli parameters `NPOSTFIX` and `NDIRECT` change nothing; for a call with no stream the resource `ZLIB` of
  `node:async_hooks` is a plain object, and functions that a program puts on the prototypes of the streams do not see
  the call; a chunk that the program changes while it is at work gives the old bytes (in node either ones); the classes
  between `Gzip` and `Transform` (`Zlib`, `ZlibBase`) cannot be made alone; a write to a handle that is closed or at
  work throws (node ends the process).
- Tests: `tests/e2e/node/zlib_*.js` (each program gives the bytes of node), `crates/ep9_zlib/tests/codecs.rs`, the unit
  tests of `node/pool.rs` and `node/zlib/`.

## node:crypto

```text
 JS ─► crates/ep9_rt/src/node/crypto/     arguments, errors, classes: the files of node, in Rust
         │  short work: in the call       a callback or a promise has its normal turn; of work that takes 10 to 50 us
         │                                only the first 2 that wait for their turn, so that many run side by side
         │  long work: node/pool.rs       (jobs.rs) ─► Task::Completion ─► callback, promise
         ▼
      crates/ep9_crypto/src/              safe functions on bytes and keys, no JS value
         ├─ digest, mac, kdf, keccak ..   hash functions, HMAC, PBKDF2, HKDF: own Rust (the blocks of MD5 by
         │                                aws-lc, those of SHA by ep9_platform and ep9_bytecode)
         └─ ffi/                          all unsafe code: aws-lc (aws-lc-sys, a fork of BoringSSL)
```

- A key is one `Arc<KeyData>`: `KeyObject`, `CryptoKey`, a copy in a worker and a job on a thread share it, and its secret
  bytes are wiped at the end. The object of JS has a number; the table of the numbers looks for dead objects when it has doubled.
- `process.features.openssl_is_boringssl` is true and `process.versions.openssl` is `0.0.0`, as in a node that is built on
  BoringSSL. node's own library and its tests branch on them.
- What OpenSSL 3 has and aws-lc has not answers as such a node does: no Ed448, X448, SLH-DSA, KMAC (`createMac`), brainpool
  curves, OCB, SIV, ARIA, Camellia, SM4; no engine (`setEngine`), no FIPS mode (`setFips(true)` throws, `getFips()` is 0), no
  secure heap (`secureHeapUsed()` has zeros); `encapsulate` takes ML-KEM keys only.
- More than such a node has: ML-KEM-512, argon2, DSA keys, RSA-PSS keys with limits, RSA keys of any size, `context` for
  Ed25519, SHA-3 in webcrypto, SM3, and all ciphers of `getCiphers()`.
- A private RSA key is read as node reads it: n = p * q is checked, and that `d`, `dp`, `dq`, `qi` belong to them is not. With
  a wrong `dp` node signs by `d`; here such a signature is an error (aws-lc compares each result with its input).
- `privateDecrypt` with `RSA_PKCS1_PADDING` has no error for a wrong padding: it gives the bytes that OpenSSL 3 gives, which
  the key and the input make (`reject.rs`). An RSA-PSS key makes signatures and nothing else, also where aws-lc would let it.
- A key file with a passphrase can ask for 100 million rounds at most, as in aws-lc; OpenSSL has no limit.
- Differences from node with OpenSSL 3: the texts and codes of errors that come from the library are those of BoringSSL
  (`ERR_OSSL_...` with other reasons); SPKAC with MD5 is not verified; names of the kind `otherName` print as `<unsupported>`;
  an RSA key in JWK with more than 2 primes is refused; `sign` with Keccak does not exist; the flag
  `--pending-deprecation` and so DEP0198 do not exist.
- Tests: `tests/e2e/crypto/` (each program gives the output of node), `crates/ep9_crypto/tests/`: the examples of NIST and
  of the RFCs (`nist.rs`), node's sums (`against_node.rs`), chains and files (`pki.rs`), and the vectors of Wycheproof
  (`wycheproof.rs`; `scripts/sync-wycheproof.sh` fetches them).

## The HTTP server (MVP item W4-4)

```text
 POLL   net/http.rs  HttpHandler: ep9_http::Conn parses; 1 complete request ─► Task::Io
 turn   serve/ep9.rs dispatch ─► fetch(req) ─► a Response, or a promise
 drain               a fulfilled promise: the answer now; a pending one: in its own turn
 flush               1 write for all answers of the task (at most 16 pipelined requests, and
                     none starts after 64 KiB of answers)
```

- A request turn looks up no name: the state of the servers is in the private record of the realm
  (`src/keep.rs`, `Own`), which no program reaches. The turn stays in Rust up to the call of `fetch`,
  and it reads the nextTick list only after a `process.nextTick`. So an entry that code writes to
  `K.ticks` itself in a handler runs at the next turn of another kind (`K` is internal: debt KEEP-SYM).
- `Ep9.serve` reads `fetch` of the options once, and each request calls it with the options as `this`.
- `Ep9.serve({ fetch, port, hostname, maxBodyBytes, headerTimeoutMs, idleTimeoutMs })` gives
  `{ port, hostname, stop() }`. Defaults: 127.0.0.1, 1 MiB, 60 s (the head and the body), 5 s.
  `hostname` is an IP address or `localhost`.
- `stop()` closes the listener and the connections with no request. The request that runs, or the
  one that is half read, gets its answer with `Connection: close`; a request behind it gets no
  answer. An answer that was made before `stop()` does not have this line, and its connection
  closes too. A stopped server with no connection left is dropped from the table of
  `serve/ep9.rs` by the next sweep (the timer of the servers), so its options can be collected. A new
  server can have its id: no code of a program runs while the sweep drops the old ones.
- A slow client: the next pipelined request starts only when the answers before it left the
  process, and the idle timer starts then. So a client that does not read holds at most the
  answers of one task. A client that stops reading keeps its connection, and so the process after
  `stop()`; there is no limit and no way to force the end (gap row G43).
- A timer counts to the last look at the sockets: JS work longer than a timeout does not close a
  connection whose bytes wait in its socket.
- A client that leaves while its handler waits is seen: the connection closes. The handler is
  not told.
- A refusal (400, 408, 413, ...) and the last answer of a connection (`Connection: close`,
  `stop()`) end with a FIN. Then the server drops what still comes until the client closes, 2 s
  with no byte, the header timeout in total, or 16 MiB: a close with unread bytes would be a
  reset, and the client could lose the end of the answer.
- The answer to HEAD with a null body has the `Content-Length` of the handler, else no length
  line (the length of the GET answer is not known).
- `ep9rt --port <N> app.mjs`: when the default export has a `fetch` function, it is served on
  127.0.0.1 and one line on stderr names the port. Any other program is a plain run.
- A throw, a rejection or a value that is no Response gives a 500 with the body
  `Internal Server Error` and one report on stderr (the report also when the client left); the
  server goes on.
- The request body is complete before `fetch` runs. `req.headers` is made at its first read; a
  first read after the answer is a `TypeError`.
- The differences from node + `@hono/node-server`: `docs/plan/notes/mvp-fetch-gaps.md`, G30 and up.
- Allocations (done line (e)): 0 Rust allocations per request in ep9_rt, ep9_http, ep9_vm and
  ep9_heap in the steady state, asserted on Linux; the one tokio site (64 bytes, 3 to 4 in 1,000
  requests in release) is accepted and its count is printed. The test is `tests/serve_alloc.rs`.
  The site: `io_wait` calls tokio's `yield_now` after a pass that ended at its first poll. All
  reads on 1 connection (Linux arm64): 0 to 11 in 1,000 requests in a release build, up to 500 in
  a debug build. The test also asserts less than 1 for each request at all sites together.
- Tests: `net/http/tests.rs` H1-H6, `serve/tests.rs` S1-S11, `web/fetch/tests.rs` F1,
  `tests/serve.rs` E1-E22 (a real `ep9rt` and loopback sockets; E20 compares the bench app with
  the answers of node v24.22.1, E22 is GC stress), `scripts/http-bench-check.sh serve <ep9rt>`.

# H42: Node-API contract

| Field | Value |
|---|---|
| Status | Draft (2026-12-27) |
| Fix by | The merge of the lane NODE-API |
| Freeze point | The table of wrong calls and the list of functions at M6 exit; the rest stays open |
| Origin | D4 (Node-API is in v1); 07-runtime; the owner on 2026-12-27: Node-API starts now |
| Crates | `ep9_napi` (new); `ep9_vm` (the public ABI: ids, handle stack, host buffers); `ep9_rt` (feature `napi`); `ep9_cli` (the exported names) |
| Owner (plan role) | Runtime |
| Validated by | `tools/napi-gate`, `tools/rolldown-gate --native`, dep-guards checks 39 to 41 |
| Plan sources | 07-runtime, 08-repo (the crate row), 09-milestones (M6 exit) |

## Context

- Tools of the node world have native parts (Rolldown, the oxc tools, lightningcss). They use Node-API: a C API with a stable ABI.
- Depends on H10 (roots), H12 (values), H20 (public ABI), H22 (one runtime, one thread), H23 (limits), H25 (snapshots), H36 (the FP
  state) and H40 (turns of the loop).

## Decision

```text
 addon.node ──► napi_* (ep9_napi, extern "C", exported by ep9) ──► public ABI of ep9_vm (Cx) ──► heap
     ▲                         │ Host (trait)
     └── call::guarded ◄───────┴──► ep9_rt: loop handle, warning, Buffer, uncaught error
```

1. One crate, `ep9_napi`, has the whole C API. It uses only the public ABI of `ep9_vm`. `ep9_rt` gives it what a runtime has (`Host`).
2. No address of a heap cell goes to an addon as a handle. A `napi_env` is the address of a leaked, never-reused Rust `Env` struct
   validated against the calling thread's active list (`crates/ep9_napi/src/env.rs`, `types.rs`, not a GC heap cell); a `napi_value` is
   the address of a slot of the handle stack (not a GC heap cell); a `napi_callback_info` is the number of one call; every other `napi_*`
   handle (`napi_ref`, `napi_handle_scope`, `napi_escapable_handle_scope`, `napi_deferred`, `napi_async_work`, `napi_async_context`,
   `napi_threadsafe_function`, etc.) is an encoded generational id (index, generation, kind) that `ep9_napi` looks up. The single backing-store
   pointer exception is the shared `Cx::buffer_data` boundary (`buffers::bytes` in `crates/ep9_napi/src/abi/buffers.rs`, backed by
   `crates/ep9_vm/src/array_buffer.rs::data_base`), used by `napi_create_arraybuffer`, `node_api_create_sharedarraybuffer`,
   `napi_get_arraybuffer_info`, `napi_get_typedarray_info`, `napi_get_dataview_info`, `napi_create_buffer`, `napi_create_buffer_copy`,
   and `napi_get_buffer_info`. At the VM boundary `Cx::buffer_data` returns `(ptr, byte_length)`. At the Node-API surface, creation calls
   (`napi_create_arraybuffer`, `node_api_create_sharedarraybuffer`, `napi_create_buffer`, `napi_create_buffer_copy`) take the size in
   bytes as input and output the pointer; `napi_get_arraybuffer_info`, `napi_get_dataview_info`, and `napi_get_buffer_info` output the
   length in bytes; and `napi_get_typedarray_info` outputs an **element** count alongside the element type (byte length is
   `length * element_size`). Callers must always check the span's length (never treat a non-null pointer as non-empty or committed):
   detached buffers and 0-length fixed-length `ArrayBuffer`s have no backing store (`slot::STORE == UNDEFINED`: null pointer, length 0),
   whereas a 0-length resizable `ArrayBuffer` (or a 0-length view on an allocated buffer) returns a non-null reservation/buffer address
   with length 0 and may have 0 committed bytes (`array_buffer.rs`). A returned span is valid only while the buffer is alive, not detached,
   and (for a resizable `ArrayBuffer` or a view on one) not shrunk (`ArrayBuffer.prototype.resize` can decommit pages while the buffer
   remains live and attached, so addons must reacquire both pointer and bounds after any possible shrink; `Cx::buffer_data`). Only a
   non-empty, engine-backed fixed-length `ArrayBuffer` stores its bytes inside a GC-managed `BYTES` cell (kind 85); resizable, growable,
   shared, and host-external buffers use off-heap stores. That is safe today because the heap does not move cells; future S3 evacuation
   must pin/skip exposed `BYTES` cells at the `Cx::buffer_data` exposure boundary (H12:51, `03-gc.md` §4).
3. An env belongs to one runtime thread. Each use looks it up in the list of this thread, so an env of another thread or of a runtime that
   ended is `napi_invalid_arg`.
4. No code of an addon runs inside a collection. Dead objects leave a token; finalizers run in a turn of the loop, those of the experimental
   version right behind the collection, with node's fatal error for a call that needs the heap.
5. Native threads touch only a locked queue of C pointers and a `Signal` of the loop. One `call_js` and one `complete` is one turn.
6. The end of a runtime follows node: cleanup hooks backwards, thread-safe functions closed, references finalized, instance data last.
   Async work comes to its end first, and thread-safe functions take calls until then (at most 999 for each function in one round).
   After `process.exit()` or an uncaught error in the main thread no hook and no finalizer runs, but the async work still ends before the
   destructors of the libraries run. A runtime that a host drops waits for it too, and leaves nothing for the next one of its thread.
7. A library is loaded only with a `Permit`, made in one place. For library hosts (`ep9_rt` `RuntimeOptions::addons`) the option is off by
   default (`false`, and requires feature `napi`). The default `ep9_cli` build includes feature `napi` and enables addons by default for
   `ep9 run` (`--no-addons` disables them); `ep9 <file>`, fuzzer, test262 and non-`napi` builds never construct a `Permit`. A loaded library
   is never closed.

## Rules

| Rule | Check | From |
|---|---|---|
| Fuzzer, test262 and shell hosts have no way to a library | dep-guards 40 and 41; `ep9_cli/tests/no_addons.rs`; the test in `reprl.rs`; the fuzz build has no feature `napi` | the merge |
| ep9 as a library loads nothing unless its host asks | `ep9_rt/tests/addons.rs` | the merge |
| A wrong call gives a status, never undefined behaviour that ep9 can detect | `tools/napi-gate/cases/misuse`, `late`, `twice`, `null-env`, `roots`, `bytes`; `ep9_napi/src/tests.rs` | the merge |
| No thread of an addon uses a runtime that has gone | `tools/napi-gate/cases/waits`, `quits`, `race`; `ep9_cli/tests/addons_library.rs` | the merge |
| No panic and no foreign exception crosses the border: the process ends | `ep9_cli/tests/addons.rs` (2 tests `a_panic_of_...`); `tools/napi-gate/cases/throws`; clippy denies in `ep9_napi/src/abi` | the merge |
| On the runtime thread, the FP state is that of the engine after addon init, callbacks, finalizers and cleanup hooks, and in JS called below an addon (`fp::restore`/`enter`/`leave`). Async-work `execute` callbacks on the process-wide pool (`threads.rs::pool_thread`) run under unwind-only `guarded` with no FP restore, so an `execute` callback that changes FP state must restore it before returning | `tools/napi-gate/cases/fp`; `ep9_napi/src/tests.rs` | the merge |
| `exports.txt` is the exact list of exported Node-API functions consumed by `ep9_cli/build.rs` for the linker export table | `ep9_napi/tests/exports.rs` verifies `exports.txt` matches every `pub unsafe extern "C" fn` in `src/abi` (an omitted name is caught by the test, not the linker); `ep9_cli/build.rs` feeds `exports.txt` to the linker | the merge |
| `ep9_napi` depends on `ep9_vm`, libc, windows-sys; only `ep9_rt` has it, as an option | dep-guards 39 and 40; rt-guards DEPS | the merge |

## Consequences

- **Gains.** The native library of Rolldown runs unchanged; an empty native call takes 0.88x of the time of `node --jitless` on arm64 and 1.07x to 1.17x on x64 (numbers in the PR).
- **Costs.** 162 exported names in the program (161 functions, and `node_module_register`, which refuses an addon for V8); +0.07% (`-e`) and +0.03% (`run -e`) instructions at the start, +0.7% program size.
- **Follow-ups.** The loop of libuv is not there; addons that need it do not work.

## Open questions

| ID | Question | Needed by | Proposed default |
|---|---|---|---|
| H42-Q1 | `uv_*` functions for addons | M6 exit | none: list the packages that need them first |
| H42-Q2 | Async hooks for the async contexts of an addon | with `node:async_hooks` | node's calls at the places marked in `abi/threads.rs` **Filled 2026-12-31 (lane async-context):** `napi_async_init`, `napi_make_callback`, callback scopes, async work and thread-safe functions have an id, call the hooks as node does and run in the async context of their maker (`ep9_napi::Resource`, `Host::{new_resource, enter, leave, resource_ended}`). One difference: for an async work or a thread-safe function node 24.22.1 gives undefined for an `AsyncLocalStorage`; ep9 gives the store of the maker |
| H42-Q3 | Addons in `ep9rt` and in AOT programs | after v1 | no |
| H42-Q4 | Windows on arm64, musl | outside D2 | no |

## Reopens if

- The heap starts to move cells (rule 2: buffer backing-store pointers exposed through `Cx::buffer_data`, including non-empty, engine-backed fixed-length `BYTES` cells, unless pinned/skipped by S3 at that boundary per H12:51).
- A loop of a program that is not `ep9 run` wants addons.

## Change log

| Date | Change kind | Change | By |
|---|---|---|---|
| 2026-12-27 | draft | Written from the plan and the code of the lane NODE-API | Runtime |
| 2026-12-28 | draft | After the second readers: rule 2 (the number of a call), rule 6 (async work at the end), two rows of Rules; the number H42 | Runtime |
| 2026-12-30 | draft | Filed in `docs/adr/` (DOCS-SYNC, M6-ORCH-3642) after PRs #341 (`node-api`) and #362 (`napi-fast`, cached `HandleBlock` direct handle-stack methods in `crates/ep9_vm/src/abi/handles.rs`) merged | DOCS-SYNC records builder (M6-ORCH-3642) |
| 2026-12-31 | draft | ASYNC-CONTEXT: H42-Q2 is filled, and the Follow-ups name only the loop of libuv (H42:81, H42:88) | the builder of the async-context lane, its reviewer and two agents that repaired it (Claude, 4 agents); notes and row text by the last one (Claude, Opus) |

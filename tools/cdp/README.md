# tools/cdp

The scripted CDP session harness (lane L4 item C2-a; [09-milestones](../../docs/plan/09-milestones.md)
M4 exit 5). It drives one CDP endpoint by a script of JSON-RPC messages (the Runtime and
Debugger domains), keeps a transcript of the replies and events that the script names, and
compares the transcript with a golden file. node 24.22.1 (the setup-node pin of ci.yml) is the
reference: its transcripts are the goldens. No crate: the root `Cargo.toml` lists this
directory in `exclude`.

```text
 script.json ──► cdp.mjs ──spawn──► endpoint (node --inspect-brk, ep9 --inspect-brk)
                   │  ◄── stderr: "Debugger listening on ws://..."
                   │  ──WebSocket: send / wait──►
                   ▼
            transcript (normalized, checked parts) ──compare──► script.golden.jsonl (+ variants)
```

| Path | What |
|---|---|
| `cdp.mjs` | The harness (CLI and library) |
| `cdp.test.mjs` | `node --test`: the script checks, references, normalization, check paths, variants, `until` |
| `scripts/session.json` | Exit 5: attach, a breakpoint, step in, over and out, scopes, eval on a frame, console eval |
| `scripts/r18-local-write.json` | Exit 5, R18 probes B28 (`let`) and B28c (`const`): debugger writes to strict locals of frame 0 (T0 by H24) and frame 1 (any tier) |
| `scripts/r18-interrupt-eval.json` | Exit 5, R18 interrupt-poll probe: `Runtime.evaluate` lands at a back edge of a call-free loop that has run with the old value (an `until` read waits for the count that the loop stores), and the loop sees the new value |
| `scripts/attach-running.json` | Exit 5: attach to a program that runs a loop (with `--launch "... --inspect=0 {target}"`), pause in it, read and write its local, step. Its variant `written` is the form of ep9, in T0 and T1; node refuses the write |
| `scripts/busy-builtins.json` | Exit 5: a program that spends its time in builtins or in their callbacks answers and pauses within 1 s each (with `--launch "... --inspect=0 {target}"`) |
| `scripts/*.golden.jsonl` | The node 24.22.1 transcripts |
| `fixtures/*.js` | The target programs |

The test `crates/ep9_inspector/tests/cdp_harness.rs` runs the first three scripts against node and
checks a changed golden and a bad script; CI runs it in the `rt` job on the 4 targets. The test
`crates/ep9_cli/tests/cdp.rs` runs all five against ep9, in T0 and with `--force-tier=baseline`.

## Run

```bash
node tools/cdp/cdp.mjs run tools/cdp/scripts/*.json                  # against node, check the goldens
node tools/cdp/cdp.mjs run --print tools/cdp/scripts/session.json    # also print the transcript
node tools/cdp/cdp.mjs run --bless tools/cdp/scripts/*.json          # remake the goldens (node 24.22.1 only)
node tools/cdp/cdp.mjs run --launch "target/release/ep9 --inspect-brk=0 {target}" tools/cdp/scripts/*.json
node tools/cdp/cdp.mjs run --launch "target/release/ep9 --force-tier=opt --inspect-brk=0 {target}" \
  --variant frame1-refused tools/cdp/scripts/r18-local-write.json  # a run where frame 1 may not be T0
```

Exit 0: every script matched (or was blessed). 1: a script failed or differed (the first
different line is printed). 2: a usage error or a bad script file.

Deadlines: each step (20 s, or the step's `timeout`; for an `until` step, all its sends
together), the "Debugger listening" line, the WebSocket connection and the exit after the
session. On a failure the endpoint gets SIGTERM, then SIGKILL after 5 s, and the harness lets go
of it: a stuck endpoint gives exit 1, not a hang.

## The endpoint contract

The `--launch` command (default: this node with `--inspect-brk=0 {target}`) must:
print `Debugger listening on ws://HOST:PORT/PATH` on stderr; accept one WebSocket client that
speaks CDP JSON-RPC (text frames); hold the target until `Runtime.runIfWaitingForDebugger`;
pause at the first statement with reason `Break on start` when the Debugger domain is on; and
exit after the client closes. `{target}` is the absolute path of the target program. The words
are split on spaces (no quoting).

## Scripts

A script is a JSON object: `name` ([a-z0-9-]+), `target` (path relative to the script), `steps`,
optional `note` and `exit_variant`. A step is one of:

- `{"send": "Domain.method", "params": {...}}`: send a command and wait for its reply.
- `{"send": "Domain.method", "params": {...}, "until": {"dotted.path": value}, "tries": n}`:
  send the command again, with no wait between sends, until a reply has no error and its result
  has those values; at most `tries` sends (default 1000), all within the step's deadline. Only
  that reply goes in the transcript. When no reply has the values, the step fails and names the
  tries and what the last reply had. A saved value can be a value in `until`, not all of it.
- `{"wait": "Domain.event", "where": {"dotted.path": value}}`: wait for the first unused event
  of that method that arrived after the last `send` was sent (the first send of an `until` step),
  and whose params have those values.

Optional step keys: `check` (the parts to keep, below), `save` (a name for the reply result or
the event params), `variant` (below), `note`, `timeout` (ms, default 20000). A value
`{"$": "name.dotted.path"}` in `params`, `where` or `until` is a saved value; `target.url` and
`target.path` are always there.

## Transcript rules

One canonical JSON line per step (sorted keys), then `{"exit": code, "stdout": text}`:

- A reply: `{"i": step, "send": method, "result": ...}`, or `{"i": step, "send": method,
  "error": {"code": n}}`. Error messages are engine text, so only the code is kept.
- An event: `{"i": step, "wait": method, "params": ...}`.
- `check` keeps only the named paths of `result` or `params` (`a.0.b`; `*` maps every array
  element). With no `check`, all of it is kept. A path that the engine does not send reads
  `"<missing>"`. The exit 5 scripts check the parts that the exit names (reasons, hit
  breakpoints, frame function names and positions, scope types, values), not every V8 field.
- Ids become tokens by first use: `scriptId` `<script:N>`, `objectId` `<object:N>`,
  `callFrameId` `<frame:N>`, `breakpointId` and `hitBreakpoints` `<breakpoint:N>`,
  `executionContextId` `<context:N>`, `debuggerId` `<debugger:N>`, `uniqueId` `<unique:N>`.
  `timestamp`, `hash` and `buildId` are fixed tokens. The target's directory reads `<dir>`.

## Variants

M4 exit 5 lets a local write on a frame that does not run in T0 return a protocol error (H24
R3). node writes in every frame, so the golden has only the written form. A step's
`"variant": {"name": entry}` (and `"exit_variant"` for the exit line) gives the other form. A
variant is off unless the run names it with `--variant NAME`, and only a `--launch` run can:
node, the reference, and an ep9 run whose frames are T0 must equal the golden. A run under a
`--force-tier` that can leave frame 1 off T0 names `--variant frame1-refused`; then the write may
land (the frame went to T0, for example at attach) or be refused. All entries of one variant
name switch together: a run passes when it equals the golden with each named variant on or off.
So a refused write followed by a read of the new value (a wrong read) fails.

## Why node's WebSocket client

The root `Cargo.lock` has no WebSocket and no JSON crate, and C2-a adds no Cargo dependency.
node has a WebSocket client (the global `WebSocket`, stable since node 22) and JSON, and node
is the reference anyway. The ep9 CDP server (W9) speaks CDP over WebSocket (plan 07 section 1),
so the same client drives it with `--launch`. node's in-process `node:inspector` session was
not used: it reaches only the node that runs it, not another endpoint.

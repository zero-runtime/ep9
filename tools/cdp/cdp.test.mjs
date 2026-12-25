// node --test tools/cdp/cdp.test.mjs: the logic of cdp.mjs (script checks, references,
// normalization, check paths, variants, usage errors, the entry through a symlink, "until"), its
// deadlines with two stuck endpoints, and live "until" steps on node (one deadline for all the
// sends of a step). The live run of the scripts against the node goldens is the Rust test
// crates/ep9_inspector/tests/cdp_harness.rs.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

import { canon, checkScript, compare, holds, lookup, main, matches, Normalizer, paths, project, refs, runScript, seen, substitute, UNTIL_TRIES, UsageError } from "./cdp.mjs";

/** A new temp dir, removed after the test. */
function tempDir(t) {
  const dir = mkdtempSync(path.join(tmpdir(), "cdp-test-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

/** The process with this pid has ended. */
function assertGone(pid) {
  assert.throws(() => process.kill(pid, 0), (e) => e.code === "ESRCH", `process ${pid} still runs`);
}

const ok = (steps, extra = {}) => checkScript({ name: "t", target: "x.js", steps, ...extra }, "t.json");
const bad = (steps, re, extra = {}) => assert.throws(() => ok(steps, extra), (e) => e instanceof UsageError && re.test(e.message));

test("a script names its target and golden next to the script file", () => {
  const s = checkScript({ name: "a-b", target: "../f/x.js", steps: [{ send: "Runtime.enable" }] }, path.join("d", "s", "a.json"));
  assert.equal(s.golden, path.join("d", "s", "a") + ".golden.jsonl");
  assert.equal(s.target, path.resolve("d", "f", "x.js"));
  assert.deepEqual(s.exitVariant, {});
});

test("each bad script form is refused with its reason", () => {
  bad([], /non-empty/);
  bad([{ send: "Runtime.enable", wait: "Debugger.paused" }], /exactly one/);
  bad([{ check: [] }], /exactly one/);
  bad([{ send: "enable" }], /bad method/);
  bad([{ send: "Runtime.enable", bogus: 1 }], /unknown key "bogus"/);
  bad([{ wait: "Debugger.paused", params: {} }], /"params" is for "send"/);
  bad([{ send: "Runtime.enable", where: {} }], /"where" is for "wait"/);
  bad([{ send: "Runtime.enable", check: "a" }], /array of paths/);
  bad([{ send: "Runtime.enable", check: ["a..b"] }], /bad path/);
  bad([{ send: "Runtime.enable", check: ["a", "a.b"] }], /already checked whole/);
  bad([{ send: "Runtime.enable", check: ["a.b", "a"] }], /covers paths below/);
  bad([{ send: "Runtime.enable", check: ["a.*.b", "a.0.c"] }], /"\*" and an index/);
  bad([{ send: "Runtime.enable", save: "p" }, { send: "Runtime.enable", save: "p" }], /new name/);
  bad([{ send: "Runtime.enable", params: { a: { $: "p.x" } } }], /names no earlier "save"/);
  bad([{ send: "Runtime.enable", save: "p", params: { a: { $: "p.x" } } }], /names no earlier "save"/);
  bad([{ send: "Runtime.enable", variant: {} }], /named entries/);
  bad([{ send: "Runtime.enable", variant: { Bad: {} } }], /variant name/);
  bad([{ send: "Runtime.enable", timeout: 0 }], /positive integer/);
  bad([{ wait: "Debugger.paused", until: { a: 1 } }], /"until" is for "send"/);
  bad([{ send: "Runtime.evaluate", until: {} }], /"until" must be a non-empty object/);
  bad([{ send: "Runtime.evaluate", until: [1] }], /"until" must be a non-empty object/);
  bad([{ send: "Runtime.evaluate", until: { "a..b": 1 } }], /bad path "a\.\.b" in "until"/);
  bad([{ send: "Runtime.evaluate", tries: 3 }], /"tries" is for a step with "until"/);
  bad([{ send: "Runtime.evaluate", until: { a: 1 }, tries: 0 }], /"tries" must be a positive integer/);
  bad([{ send: "Runtime.evaluate", until: { a: 1 }, tries: 1.5 }], /"tries" must be a positive integer/);
  bad([{ send: "Runtime.evaluate", until: { a: { $: "p.x" } } }], /names no earlier "save"/);
  assert.throws(() => checkScript({ name: "t", target: "x.js", steps: [{ send: "Runtime.enable" }], extra: 1 }, "t.json"), /unknown key "extra"/);
  assert.throws(() => checkScript({ name: "T", target: "x.js", steps: [{ send: "Runtime.enable" }] }, "t.json"), /"name"/);
});

test("references read saved values; target is always there", () => {
  const s = ok([
    { send: "Runtime.enable", save: "p" },
    { send: "Runtime.evaluate", params: { a: [{ $: "p.r.0" }], u: { $: "target.url" } } },
  ]);
  assert.deepEqual(refs(s.steps[1].params), ["p.r.0", "target.url"]);
  const env = { p: { r: [{ k: 1 }] }, target: { url: "file:///x" } };
  assert.deepEqual(substitute(s.steps[1].params, env), { a: [{ k: 1 }], u: "file:///x" });
  assert.throws(() => lookup(env, "p.r.1"), /no value at "p\.r\.1"/);
  assert.equal(matches({ args: [{ value: "loop" }] }, { "args.0.value": "loop" }), true);
  assert.equal(matches({ args: [{ value: "x" }] }, { "args.0.value": "loop" }), false);
  assert.equal(matches({}, { "args.0.value": "loop" }), false);
});

test("until holds only on a reply with no error and the named values; seen names what the reply had", () => {
  const s = ok([
    { send: "Runtime.enable", save: "p" },
    { send: "Runtime.evaluate", until: { "result.value": { $: "p.v" } }, tries: 2 },
    { send: "Runtime.evaluate", until: { "result.value": true } },
  ]);
  assert.equal(s.steps[1].tries, 2);
  assert.equal(UNTIL_TRIES, 1000);
  const until = { "result.value": true };
  assert.equal(holds({ result: { result: { type: "boolean", value: true } } }, until), true);
  assert.equal(holds({ result: { result: { type: "boolean", value: false } } }, until), false);
  assert.equal(holds({ result: {} }, until), false);
  assert.equal(holds({ error: { code: -32000, message: "x" } }, until), false);
  assert.deepEqual(seen({ result: { result: { value: false } } }, until), { "result.value": false });
  assert.deepEqual(seen({ result: {} }, until), { "result.value": "<missing>" });
  assert.deepEqual(seen({ error: { code: -32000, message: "x" } }, until), { error: { code: -32000 } });
});

test("until is an object of paths: a value that is not one, or a saved value as all of it, is a usage error", () => {
  // A saved value as all of "until" could resolve to any of these (false or null kept the first
  // reply, even an error; true, 5 or {} had no path, so any reply passed). Each is refused when
  // the script is read, before any send, and so is the same value written in the script.
  const save = { send: "Runtime.evaluate", save: "p" };
  for (const until of [false, null, 0, true, 5, "ab", [], {}, { $: "p.x" }, { $: "p" }]) {
    bad([save, { send: "Runtime.evaluate", until }], /"until" must be a non-empty object of paths \(a saved value can only be a value in it\)/);
  }
  // A saved value as a value in "until" is fine, and the paths stay as written.
  const s = ok([save, { send: "Runtime.evaluate", until: { "result.value": { $: "p.x" }, "result.type": "boolean" } }]);
  assert.deepEqual(refs(s.steps[1].until), ["p.x"]);
});

test("ids become tokens by first use, the same id the same token; the dir reads <dir>", () => {
  const dir = path.resolve("some", "dir");
  const n = new Normalizer(dir);
  const url = pathToFileURL(path.join(dir, "a.js")).href;
  const a = n.normalize({ breakpointId: "7:1:0:x", scriptId: "88", url, timestamp: 12.5, hash: "ab" });
  assert.deepEqual(a, { breakpointId: "<breakpoint:1>", scriptId: "<script:1>", url: "<dir>/a.js", timestamp: "<time>", hash: "<hash>" });
  const b = n.normalize({ hitBreakpoints: ["9:9", "7:1:0:x"], callFrames: [{ location: { scriptId: "88" }, callFrameId: "f1" }] });
  assert.deepEqual(b, { hitBreakpoints: ["<breakpoint:2>", "<breakpoint:1>"], callFrames: [{ location: { scriptId: "<script:1>" }, callFrameId: "<frame:1>" }] });
  assert.equal(n.normalize(`at ${dir}${path.sep}a.js:1`), `at <dir>${path.sep}a.js:1`);
});

test("check paths project the named parts; * maps arrays; a missing part is named", () => {
  const v = { reason: "other", callFrames: [{ functionName: "f", location: { lineNumber: 3, columnNumber: 1 }, scopeChain: [{ type: "local" }, { type: "global" }] }] };
  assert.deepEqual(project(v, paths(["reason", "callFrames.0.location.lineNumber", "callFrames.0.scopeChain.*.type"])), {
    reason: "other",
    callFrames: { 0: { location: { lineNumber: 3 }, scopeChain: [{ type: "local" }, { type: "global" }] } },
  });
  assert.deepEqual(project(v, paths(["hitBreakpoints", "callFrames.1.functionName"])), { hitBreakpoints: "<missing>", callFrames: { 1: "<missing>" } });
  assert.deepEqual(project({ a: 1 }, paths(["a.*"])), { a: "<not an array>" });
  assert.deepEqual(project({ a: 1 }, paths([])), {});
  assert.equal(canon({ b: 1, a: { d: 2, c: 3 } }), '{"a":{"c":3,"d":2},"b":1}');
});

test("compare: a match, the first different line, and named variants that switch together", () => {
  const script = ok(
    [
      { send: "Debugger.setVariableValue", variant: { refused: { error: { code: -32000 } } } },
      { send: "Debugger.evaluateOnCallFrame", variant: { refused: { result: { v: "old" } } } },
    ],
    { exit_variant: { refused: { stdout: "old\n" } } },
  );
  const golden = [
    { i: 1, send: "Debugger.setVariableValue", result: {} },
    { i: 2, send: "Debugger.evaluateOnCallFrame", result: { v: "new" } },
    { exit: 0, stdout: "new\n" },
  ];
  assert.equal(compare(golden, golden, script), null);
  const refused = [
    { i: 1, send: "Debugger.setVariableValue", error: { code: -32000 } },
    { i: 2, send: "Debugger.evaluateOnCallFrame", result: { v: "old" } },
    { exit: 0, stdout: "old\n" },
  ];
  // A variant is off unless named (node and a T0 run are compared strictly).
  assert.deepEqual(compare(refused, golden, script), { line: 1, expected: canon(golden[0]), actual: canon(refused[0]) });
  assert.notEqual(compare(refused, golden, script, ["other"]), null);
  assert.equal(compare(refused, golden, script, ["refused"]), null);
  assert.equal(compare(golden, golden, script, ["refused"]), null);
  // A refused write with a read of the new value is a wrong read: no variant set gives it.
  const mixed = [refused[0], golden[1], golden[2]];
  assert.deepEqual(compare(mixed, golden, script, ["refused"]), { line: 1, expected: canon(golden[0]), actual: canon(refused[0]) });
  // The exit code is not part of a variant.
  const crashed = [refused[0], refused[1], { exit: 1, stdout: "old\n" }];
  assert.notEqual(compare(crashed, golden, script, ["refused"]), null);
  assert.deepEqual(compare(golden.slice(0, 2), golden, script), { line: 3, expected: canon(golden[2]), actual: "<end>" });
});

test("--variant needs --launch and a name that a given script declares (exit 2)", async () => {
  const file = fileURLToPath(new URL("./scripts/r18-local-write.json", import.meta.url));
  assert.equal(await main(["run", "--variant", "frame1-refused", file]), 2);
  assert.equal(await main(["run", "--launch", "ep9 {target}", "--variant", "nope", file]), 2);
  assert.equal(await main(["run", "--launch", "ep9 {target}", "--variant"]), 2);
});

test("an endpoint that never finishes the WebSocket upgrade fails in time and is killed", async (t) => {
  const dir = tempDir(t);
  const fake = path.join(dir, "no-upgrade.mjs");
  writeFileSync(
    fake,
    [
      'import net from "node:net";',
      'import { writeFileSync } from "node:fs";',
      'process.on("SIGTERM", () => {});',
      `writeFileSync(${JSON.stringify(path.join(dir, "pid"))}, String(process.pid));`,
      'const s = net.createServer(() => {}).listen(0, "localhost", () => process.stderr.write(`Debugger listening on ws://localhost:${s.address().port}/x\\n`));',
    ].join("\n"),
  );
  const script = checkScript({ name: "t", target: "x.js", steps: [{ send: "Runtime.enable" }] }, path.join(dir, "t.json"));
  await assert.rejects(runScript(script, [process.execPath, fake], { step: 1000, grace: 500 }), /no WebSocket connection to ws:\/\/localhost:\d+\/x in 1000 ms/);
  assertGone(Number(readFileSync(path.join(dir, "pid"), "utf8")));
});

test("a step that times out ends the target, also one that ignores SIGTERM", async (t) => {
  const dir = tempDir(t);
  // The target spins after "ready": it never ends on its own (a script that ends races the
  // evaluation with node's exit), and its SIGTERM handler cannot run, so SIGTERM does nothing.
  writeFileSync(
    path.join(dir, "stuck.js"),
    [
      `require("node:fs").writeFileSync(${JSON.stringify(path.join(dir, "pid"))}, String(process.pid));`,
      'process.on("SIGTERM", () => {});',
      'console.log("ready");',
      "for (;;) {}",
    ].join("\n"),
  );
  const steps = [
    { send: "Runtime.enable" },
    { send: "Runtime.runIfWaitingForDebugger" },
    { wait: "Runtime.consoleAPICalled" },
    { send: "Runtime.evaluate", params: { expression: "for (;;) {}" }, timeout: 500, note: "lands at a poll of the spin, or never: no reply" },
  ];
  const script = checkScript({ name: "t", target: "stuck.js", steps }, path.join(dir, "t.json"));
  await assert.rejects(runScript(script, [process.execPath, "--inspect-brk=0", "{target}"], { grace: 500 }), /step 4 \(send Runtime\.evaluate\): no reply in 500 ms/);
  assertGone(Number(readFileSync(path.join(dir, "pid"), "utf8")));
});

test("cdp.mjs runs through a symlink: a usage error exits 2", (t) => {
  const link = path.join(tempDir(t), "cdp-link.mjs");
  try {
    symlinkSync(fileURLToPath(new URL("./cdp.mjs", import.meta.url)), link);
  } catch (e) {
    t.skip(`no symlink here (${e.code})`);
    return;
  }
  const r = spawnSync(process.execPath, [link, "run", "--nope", "x.json"], { encoding: "utf8" });
  assert.equal(r.status, 2, r.stdout + r.stderr);
  assert.match(r.stderr, /unknown option --nope/);
});

// Each send adds 1 to a global, so the value of a reply is its send number. node serves
// Runtime.evaluate while the target waits for Runtime.runIfWaitingForDebugger, and in its event loop.
const COUNT = { send: "Runtime.evaluate", params: { expression: "globalThis.c = (globalThis.c ?? 0) + 1" }, check: ["result.value"] };

test("an until step sends again until a reply has the values, and keeps that reply only", async (t) => {
  const dir = tempDir(t);
  writeFileSync(path.join(dir, "idle.js"), "");
  const steps = [
    { send: "Runtime.enable", check: [] },
    { ...COUNT, until: { "result.value": 3 }, tries: 5 },
    { send: "Runtime.evaluate", params: { expression: "globalThis.c" }, check: ["result.value"], note: "3: the step stopped at its first match" },
    { send: "Runtime.runIfWaitingForDebugger", check: [] },
  ];
  const script = checkScript({ name: "t", target: "idle.js", steps }, path.join(dir, "t.json"));
  const transcript = await runScript(script, [process.execPath, "--inspect-brk=0", "{target}"]);
  assert.deepEqual(transcript, [
    { i: 1, send: "Runtime.enable", result: {} },
    { i: 2, send: "Runtime.evaluate", result: { result: { value: 3 } } },
    { i: 3, send: "Runtime.evaluate", result: { result: { value: 3 } } },
    { i: 4, send: "Runtime.runIfWaitingForDebugger", result: {} },
    { exit: 0, stdout: "" },
  ]);
});

test("an until step that never holds fails after its tries, names what the last reply had, and ends the target", async (t) => {
  const dir = tempDir(t);
  // The target writes its pid, says "ready" and stays alive (a timer), so only the harness ends it.
  writeFileSync(
    path.join(dir, "alive.js"),
    [`require("node:fs").writeFileSync(${JSON.stringify(path.join(dir, "pid"))}, String(process.pid));`, 'console.log("ready");', "setInterval(() => {}, 1000);"].join("\n"),
  );
  // `--inspect`, not `--inspect-brk`: in one CI run (macOS, node 24.22.1) no "ready" came in 20 s after
  // Runtime.runIfWaitingForDebugger. A "ready" from before Runtime.enable comes again after it.
  const steps = [
    { send: "Runtime.enable", check: [] },
    { wait: "Runtime.consoleAPICalled" },
    { ...COUNT, until: { "result.value": 99 }, tries: 3 },
  ];
  const script = checkScript({ name: "t", target: "alive.js", steps }, path.join(dir, "t.json"));
  await assert.rejects(
    runScript(script, [process.execPath, "--inspect=0", "{target}"], { grace: 500 }),
    (e) => e.message === 'step 3 (send Runtime.evaluate): "until" {"result.value":99} did not hold in 3 tries; last reply {"result.value":3}',
  );
  assertGone(Number(readFileSync(path.join(dir, "pid"), "utf8")));
});

test("an until step has one deadline for all its sends: a send after the first gets only the time left", async (t) => {
  const dir = tempDir(t);
  writeFileSync(path.join(dir, "idle.js"), "");
  // Each reply comes about 250 ms after its send (the evaluation spins), and it never holds. With
  // a deadline per send, 50 tries took 50 x 250 ms = 12.5 s; with one 600 ms deadline for the
  // step, it ends at send 2 or 3. The value 1 comes from a saved value: only values are replaced.
  const steps = [
    { send: "Runtime.enable", check: [] },
    { send: "Runtime.evaluate", params: { expression: "1" }, save: "one", check: [] },
    {
      send: "Runtime.evaluate",
      params: { expression: "{ const e = Date.now() + 250; while (Date.now() < e); 0 }" },
      until: { "result.value": { $: "one.result.value" } },
      tries: 50,
      timeout: 600,
    },
  ];
  const script = checkScript({ name: "t", target: "idle.js", steps }, path.join(dir, "t.json"));
  const t0 = Date.now();
  // Send 2 or 3 gets no reply in the time left (or, on a slow machine, send 1 in 600 ms).
  const until = '"until" \\{"result\\.value":1\\}';
  const late = `no reply in \\d+ ms at send \\d+ of ${until} \\(600 ms for all its sends\\); last reply \\{"result\\.value":0\\}`;
  const expired = `${until} did not hold in 600 ms \\(\\d+ tries\\); last reply \\{"result\\.value":0\\}`;
  const re = new RegExp(`^step 3 \\(send Runtime\\.evaluate\\): (${late}|${expired}|no reply in 600 ms)$`);
  await assert.rejects(runScript(script, [process.execPath, "--inspect-brk=0", "{target}"], { grace: 500 }), (e) => re.test(e.message) || assert.fail(e.message));
  const took = Date.now() - t0;
  assert.ok(took < 8000, `the run took ${took} ms`);
});

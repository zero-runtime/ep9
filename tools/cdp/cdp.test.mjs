// node --test tools/cdp/cdp.test.mjs: the logic of cdp.mjs (script checks, references,
// normalization, check paths, variants, usage errors, the entry through a symlink) and its
// deadlines with two stuck endpoints. The live run of the scripts against the node goldens is
// the Rust test crates/ep9_inspector/tests/cdp_harness.rs.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

import { canon, checkScript, compare, lookup, main, matches, Normalizer, paths, project, refs, runScript, substitute, UsageError } from "./cdp.mjs";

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

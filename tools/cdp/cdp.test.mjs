// node --test tools/cdp/cdp.test.mjs: the logic of cdp.mjs with no endpoint (script checks,
// references, normalization, check paths, variants). The live run against node is the Rust
// test crates/ep9_inspector/tests/cdp_harness.rs.
import assert from "node:assert/strict";
import path from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";

import { canon, checkScript, compare, lookup, matches, Normalizer, paths, project, refs, substitute, UsageError } from "./cdp.mjs";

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

test("compare: a match, the first different line, and variants that switch together", () => {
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
  assert.equal(compare(refused, golden, script), null);
  // A refused write with a read of the new value is a wrong read: no variant set gives it.
  const mixed = [refused[0], golden[1], golden[2]];
  assert.deepEqual(compare(mixed, golden, script), { line: 1, expected: canon(golden[0]), actual: canon(refused[0]) });
  // The exit code is not part of a variant.
  const crashed = [refused[0], refused[1], { exit: 1, stdout: "old\n" }];
  assert.notEqual(compare(crashed, golden, script), null);
  assert.deepEqual(compare(golden.slice(0, 2), golden, script), { line: 3, expected: canon(golden[2]), actual: "<end>" });
});

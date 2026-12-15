#!/usr/bin/env node
// The scripted CDP session harness (lane L4 item C2-a; plan 09 M4 exit 5). It drives one CDP
// endpoint by a script of JSON-RPC messages (Runtime and Debugger domains), keeps a transcript
// of the replies and events that the script names, and compares it with a golden file. node
// 24.22.1 (the pin of ci.yml) is the reference: its transcript is the golden.
//
//   node tools/cdp/cdp.mjs run [--launch "<cmd ... {target}>"] [--variant NAME]... [--golden FILE]
//                              [--print] [--bless] SCRIPT.json...
//
// --launch   the endpoint command. {target} is the absolute path of the script's target
//            program. Default: this node with --inspect-brk=0 {target}. The command
//            must print "Debugger listening on ws://..." on stderr (node's line), then wait for
//            Runtime.runIfWaitingForDebugger. The words are split on spaces (no quoting).
// --variant  also pass a run that gives this named variant of the golden (README "Variants").
//            Only with --launch: node, the reference, is compared strictly. Off by default.
// --golden   the golden file of the one SCRIPT (default: SCRIPT with .golden.jsonl for .json).
// --print    print each transcript line on stdout.
// --bless    write the golden from this run. Only with the default launch on node 24.22.1.
//
// Deadlines: each step (all the sends of a step with "until" together), the "Debugger listening"
// line, the WebSocket connection and the exit after the session have STEP_TIMEOUT_MS (a step can
// set its own). A step with "until" sends at most "tries" times (UNTIL_TRIES). On a failure the
// endpoint gets SIGTERM, then SIGKILL after KILL_GRACE_MS, and the harness lets go of it, so a
// stuck endpoint cannot keep the harness running.
//
// Exit 0: every script matched its golden (or was blessed). 1: a script failed or differed.
// 2: a usage error or a bad script file.
//
// Transport: the WebSocket client of node (the global `WebSocket`, stable since node 22). The
// ep9 root Cargo.lock has no WebSocket or JSON crate, and this tool adds no Cargo dependency.
// The ep9 CDP server (W9) speaks CDP over WebSocket (plan 07 section 1), so the same client
// drives it. tools/cdp/README.md has the script format and the transcript rules.
import { spawn } from "node:child_process";
import { readFileSync, realpathSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

/** The node version whose transcripts are the goldens (ci.yml setup-node pin). */
export const REFERENCE_NODE = "v24.22.1";
/**
 * Time for one step (a reply, an event, or all the sends of a step with "until"), for the
 * "Debugger listening" line, for the WebSocket connection, and for the target to exit after the
 * session.
 */
export const STEP_TIMEOUT_MS = 20000;
/** Time for the endpoint to exit after SIGTERM, and again after SIGKILL. */
export const KILL_GRACE_MS = 5000;
/** The most sends of a step with "until" when the step gives no "tries". */
export const UNTIL_TRIES = 1000;

const STEP_KEYS = new Set(["send", "wait", "params", "where", "until", "tries", "check", "save", "variant", "note", "timeout"]);
const TOP_KEYS = new Set(["name", "target", "note", "steps", "exit_variant"]);

/** A bad script file or bad arguments (exit 2). */
export class UsageError extends Error {}

function fail(msg) {
  throw new UsageError(msg);
}

/** Reads and checks a script file. Returns { name, file, golden, target, steps, exitVariant }. */
export function loadScript(file) {
  let doc;
  try {
    doc = JSON.parse(readFileSync(file, "utf8"));
  } catch (e) {
    fail(`${file}: ${e.message}`);
  }
  return checkScript(doc, file);
}

/** Checks a parsed script; `file` names it in errors and places its target and golden. */
export function checkScript(doc, file) {
  if (doc === null || typeof doc !== "object" || Array.isArray(doc)) fail(`${file}: not a JSON object`);
  for (const k of Object.keys(doc)) if (!TOP_KEYS.has(k)) fail(`${file}: unknown key "${k}"`);
  if (typeof doc.name !== "string" || !/^[a-z0-9-]+$/.test(doc.name)) fail(`${file}: "name" must match [a-z0-9-]+`);
  if (typeof doc.target !== "string") fail(`${file}: "target" must be a path relative to the script`);
  if (!Array.isArray(doc.steps) || doc.steps.length === 0) fail(`${file}: "steps" must be a non-empty array`);
  const saved = new Set(["target"]);
  doc.steps.forEach((s, i) => {
    const at = `${file}: step ${i + 1}`;
    if (s === null || typeof s !== "object" || Array.isArray(s)) fail(`${at}: not an object`);
    for (const k of Object.keys(s)) if (!STEP_KEYS.has(k)) fail(`${at}: unknown key "${k}"`);
    const kinds = ["send", "wait"].filter((k) => k in s);
    if (kinds.length !== 1) fail(`${at}: needs exactly one of "send" and "wait"`);
    const method = s[kinds[0]];
    if (typeof method !== "string" || !/^[A-Z][A-Za-z]+\.[a-zA-Z]+$/.test(method)) fail(`${at}: bad method "${method}"`);
    if ("params" in s && kinds[0] !== "send") fail(`${at}: "params" is for "send" only`);
    if ("where" in s && kinds[0] !== "wait") fail(`${at}: "where" is for "wait" only`);
    if ("until" in s) {
      if (kinds[0] !== "send") fail(`${at}: "until" is for "send" only`);
      // A saved value can be a value in "until", not all of it: then the paths stay as written.
      const u = s.until;
      if (u === null || typeof u !== "object" || Array.isArray(u) || isRef(u) || Object.keys(u).length === 0) fail(`${at}: "until" must be a non-empty object of paths (a saved value can only be a value in it)`);
      for (const p of Object.keys(u)) if (p.split(".").some((x) => x === "")) fail(`${at}: bad path "${p}" in "until"`);
    }
    if ("tries" in s) {
      if (!("until" in s)) fail(`${at}: "tries" is for a step with "until" only`);
      if (!(Number.isInteger(s.tries) && s.tries > 0)) fail(`${at}: "tries" must be a positive integer`);
    }
    if ("check" in s) {
      if (!Array.isArray(s.check) || !s.check.every((p) => typeof p === "string" && p !== "")) fail(`${at}: "check" must be an array of paths`);
      paths(s.check, at);
    }
    if ("save" in s) {
      if (typeof s.save !== "string" || !/^[a-z][a-z0-9]*$/.test(s.save) || saved.has(s.save)) fail(`${at}: "save" must be a new name [a-z][a-z0-9]*`);
      saved.add(s.save);
    }
    if ("variant" in s) checkVariant(s.variant, at);
    if ("timeout" in s && !(Number.isInteger(s.timeout) && s.timeout > 0)) fail(`${at}: "timeout" must be a positive integer (ms)`);
    for (const ref of refs(s.params).concat(refs(s.where), refs(s.until))) {
      const name = ref.split(".")[0];
      if (!saved.has(name) || (name === s.save && name !== "target")) fail(`${at}: reference "${ref}" names no earlier "save"`);
    }
  });
  if ("exit_variant" in doc) checkVariant(doc.exit_variant, `${file}: exit_variant`);
  const dir = path.dirname(path.resolve(file));
  return {
    name: doc.name,
    file,
    golden: file.replace(/\.json$/, "") + ".golden.jsonl",
    target: path.resolve(dir, doc.target),
    steps: doc.steps,
    exitVariant: doc.exit_variant ?? {},
  };
}

function checkVariant(v, at) {
  if (v === null || typeof v !== "object" || Array.isArray(v) || Object.keys(v).length === 0) fail(`${at}: "variant" must be an object of named entries`);
  for (const k of Object.keys(v)) if (!/^[a-z0-9-]+$/.test(k)) fail(`${at}: variant name "${k}" must match [a-z0-9-]+`);
}

/** The `{"$": "name.path"}` references in a value, in order. */
export function refs(value) {
  const out = [];
  const walk = (v) => {
    if (Array.isArray(v)) v.forEach(walk);
    else if (v !== null && typeof v === "object") {
      if (isRef(v)) out.push(v.$);
      else Object.values(v).forEach(walk);
    }
  };
  walk(value);
  return out;
}

function isRef(v) {
  return v !== null && typeof v === "object" && !Array.isArray(v) && Object.keys(v).length === 1 && typeof v.$ === "string";
}

/** The value at a dotted path ("a.0.b"); throws when a part is missing. */
export function lookup(root, dotted) {
  let v = root;
  for (const part of dotted.split(".")) {
    if (v === null || typeof v !== "object" || !(part in v)) throw new Error(`no value at "${dotted}" (stops at "${part}")`);
    v = v[part];
  }
  return v;
}

/** A deep copy of `value` with each `{"$": "name.path"}` replaced by its value in `env`. */
export function substitute(value, env) {
  if (Array.isArray(value)) return value.map((v) => substitute(v, env));
  if (value !== null && typeof value === "object") {
    if (isRef(value)) return structuredClone(lookup(env, value.$));
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, substitute(v, env)]));
  }
  return value;
}

/** Keys whose values are engine ids: each distinct value becomes `<kind:N>`, N by first use. */
const ID_KEYS = {
  scriptId: "script",
  objectId: "object",
  callFrameId: "frame",
  breakpointId: "breakpoint",
  debuggerId: "debugger",
  uniqueId: "unique",
  executionContextUniqueId: "unique",
  executionContextId: "context",
};
/** Keys whose values change from run to run or from engine to engine: one fixed token. */
const FIXED_KEYS = { timestamp: "<time>", hash: "<hash>", buildId: "<build>" };

/**
 * Makes transcript values engine-neutral and run-neutral. One instance per transcript, so a
 * token names the same id in every line (a breakpoint id in a reply and in `hitBreakpoints`).
 */
export class Normalizer {
  /** `dir`: the real path of the target's directory; it reads as `<dir>` in every string. */
  constructor(dir) {
    const url = pathToFileURL(dir).href;
    this.texts = [...new Set([url, dir, dir.split(path.sep).join("/")])].sort((a, b) => b.length - a.length);
    this.tokens = new Map();
  }

  token(kind, value) {
    let m = this.tokens.get(kind);
    if (!m) this.tokens.set(kind, (m = new Map()));
    const key = JSON.stringify(value);
    if (!m.has(key)) m.set(key, `<${kind}:${m.size + 1}>`);
    return m.get(key);
  }

  normalize(value, key = null) {
    if (key !== null && key in FIXED_KEYS) return FIXED_KEYS[key];
    if (key !== null && key in ID_KEYS && (typeof value === "string" || typeof value === "number")) return this.token(ID_KEYS[key], value);
    if (key === "hitBreakpoints" && Array.isArray(value)) return value.map((v) => this.token("breakpoint", v));
    if (Array.isArray(value)) return value.map((v) => this.normalize(v));
    if (value !== null && typeof value === "object") {
      return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, this.normalize(v, k)]));
    }
    if (typeof value === "string") {
      let s = value;
      for (const t of this.texts) s = s.split(t).join("<dir>");
      return s;
    }
    return value;
  }
}

/** Parses check paths into a tree; a part is a key, an array index or `*` (every element). */
export function paths(list, at = "check") {
  const tree = {};
  for (const p of list) {
    const parts = p.split(".");
    if (parts.some((x) => x === "")) fail(`${at}: bad path "${p}"`);
    let node = tree;
    parts.forEach((part, i) => {
      if (node === true) fail(`${at}: path "${p}" is inside a path that is already checked whole`);
      const last = i === parts.length - 1;
      if (last) {
        if (part in node && node[part] !== true) fail(`${at}: path "${p}" covers paths below it`);
        node[part] = true;
      } else {
        node[part] ??= {};
        node = node[part];
      }
    });
  }
  const walk = (node) => {
    if (node === true) return;
    const keys = Object.keys(node);
    if (keys.includes("*") && keys.some((k) => /^\d+$/.test(k))) fail(`${at}: "*" and an index under one path`);
    Object.values(node).forEach(walk);
  };
  walk(tree);
  return tree;
}

/** The parts of `value` that the check tree names. A missing part reads `"<missing>"`. */
export function project(value, tree) {
  if (tree === true) return value;
  if (value === undefined) return "<missing>";
  if ("*" in tree) {
    if (!Array.isArray(value)) return "<not an array>";
    return value.map((v) => project(v, tree["*"]));
  }
  const out = {};
  for (const [k, sub] of Object.entries(tree)) {
    const v = value !== null && typeof value === "object" ? value[k] : undefined;
    out[k] = v === undefined ? "<missing>" : project(v, sub);
  }
  return out;
}

/** JSON with sorted object keys: one stable line per transcript entry. */
export function canon(value) {
  const sort = (v) => {
    if (Array.isArray(v)) return v.map(sort);
    if (v !== null && typeof v === "object") return Object.fromEntries(Object.keys(v).sort().map((k) => [k, sort(v[k])]));
    return v;
  };
  return JSON.stringify(sort(value));
}

/** The transcript entry of a reply: the checked part of `result`, or the error code only. */
export function replyEntry(i, method, reply, step, norm) {
  if (reply.error) return { i, send: method, error: { code: reply.error.code } };
  const result = norm.normalize(reply.result ?? {});
  return { i, send: method, result: "check" in step ? project(result, paths(step.check)) : result };
}

/** The transcript entry of an event: the checked part of `params`. */
export function eventEntry(i, method, params, step, norm) {
  const p = norm.normalize(params ?? {});
  return { i, wait: method, params: "check" in step ? project(p, paths(step.check)) : p };
}

/** The variant names that a script declares (step `variant` keys and `exit_variant` keys). */
export function variantNames(script) {
  return [...new Set([...script.steps.flatMap((s) => Object.keys(s.variant ?? {})), ...Object.keys(script.exitVariant)])];
}

/**
 * Compares a transcript (array of entries) with a golden (array of entries). A step with
 * `variant` (and the script's `exit_variant`) names other entries that may also pass, but only
 * the names in `variants` (the caller's `--variant` list) are on: with none, the run must equal
 * the golden. The steps of one variant name switch together, so a run passes when it equals the
 * golden with each allowed name on or off. Returns null on a match, else { line, expected,
 * actual } of the first difference against the golden itself.
 */
export function compare(actual, golden, script, variants = []) {
  const names = variantNames(script).filter((n) => variants.includes(n));
  if (names.length > 8) throw new UsageError(`${script.file}: more than 8 variant names`);
  const a = actual.map(canon);
  for (let mask = 0; mask < 1 << names.length; mask++) {
    const on = new Set(names.filter((_, b) => mask & (1 << b)));
    const want = golden.map((g) => {
      if ("exit" in g) {
        const name = Object.keys(script.exitVariant).find((n) => on.has(n));
        return canon(name ? { ...script.exitVariant[name], exit: g.exit } : g);
      }
      const step = script.steps[g.i - 1];
      const name = Object.keys(step?.variant ?? {}).find((n) => on.has(n));
      if (!name) return canon(g);
      const kind = "send" in g ? "send" : "wait";
      return canon({ i: g.i, [kind]: g[kind], ...step.variant[name] });
    });
    if (want.length === a.length && want.every((w, k) => w === a[k])) return null;
  }
  const g = golden.map(canon);
  for (let k = 0; k < Math.max(g.length, a.length); k++) {
    if (g[k] !== a[k]) return { line: k + 1, expected: g[k] ?? "<end>", actual: a[k] ?? "<end>" };
  }
  return { line: 0, expected: "<a variant>", actual: "<no variant matched>" };
}

/** Starts the endpoint and returns { child, url, stdout() }; `ms` bounds the wait for the url. */
function launch(command, target, ms) {
  const words = command.map((w) => w.split("{target}").join(target));
  const child = spawn(words[0], words.slice(1), { stdio: ["ignore", "pipe", "pipe"] });
  let out = "";
  let err = "";
  child.stdout.on("data", (d) => (out += d));
  const url = new Promise((resolve, reject) => {
    const t = setTimeout(() => reject(new Error(`no "Debugger listening on ws://" line in ${ms} ms; stderr: ${err.slice(0, 400)}`)), ms);
    child.stderr.on("data", (d) => {
      err += d;
      const m = /Debugger listening on (ws:\/\/\S+)/.exec(err);
      if (m) {
        clearTimeout(t);
        resolve(m[1]);
      }
    });
    child.on("error", (e) => {
      clearTimeout(t);
      reject(e);
    });
    child.on("exit", (code) => {
      clearTimeout(t);
      reject(new Error(`the endpoint exited (${code}) before it listened; stderr: ${err.slice(0, 400)}`));
    });
  });
  return { child, url, stdout: () => out.replace(/\r\n/g, "\n") };
}

const TIMEOUT = Symbol("timeout");

/** The value of `promise`, or TIMEOUT when it does not settle in `ms`. */
async function within(promise, ms) {
  let timer;
  try {
    return await Promise.race([promise, new Promise((r) => (timer = setTimeout(() => r(TIMEOUT), ms)))]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Ends the endpoint: SIGTERM, then SIGKILL when it has not exited after `graceMs`. Then the
 * harness lets go of the child and its pipes, so a child that still runs cannot keep the
 * harness (and a CI job) alive.
 */
async function stop(child, exited, graceMs) {
  if (child.pid !== undefined && child.exitCode === null && child.signalCode === null) {
    child.kill("SIGTERM");
    if ((await within(exited, graceMs)) === TIMEOUT) {
      child.kill("SIGKILL");
      await within(exited, graceMs);
    }
  }
  child.stdout.destroy();
  child.stderr.destroy();
  child.unref();
}

/** One CDP connection: requests by id, events in arrival order with a sequence number. */
class Connection {
  constructor(ws) {
    this.ws = ws;
    this.nextId = 1;
    this.pending = new Map();
    this.events = [];
    this.seq = 0;
    this.wake = null;
    this.closed = null;
    ws.addEventListener("message", (e) => {
      const m = JSON.parse(typeof e.data === "string" ? e.data : Buffer.from(e.data).toString("utf8"));
      if ("id" in m) {
        const p = this.pending.get(m.id);
        if (p) {
          this.pending.delete(m.id);
          p(m);
        }
      } else {
        this.events.push({ seq: ++this.seq, method: m.method, params: m.params, used: false });
        this.wake?.();
      }
    });
    ws.addEventListener("close", () => {
      this.closed = "the endpoint closed the connection";
      this.wake?.();
      for (const p of this.pending.values()) p({ error: { code: "closed" } });
    });
  }

  /** Sends a request; returns { seq, reply } where seq is the event count at send time. */
  send(method, params, ms) {
    const id = this.nextId++;
    const seq = this.seq;
    const reply = new Promise((resolve, reject) => {
      const t = setTimeout(() => reject(new Error(`no reply in ${ms} ms`)), ms);
      this.pending.set(id, (m) => {
        clearTimeout(t);
        if (m.error?.code === "closed") reject(new Error(this.closed));
        else resolve(m);
      });
    });
    this.ws.send(JSON.stringify({ id, method, params }));
    return { seq, reply };
  }

  /** The first unused event after `since` with this method whose params match `where`. */
  async wait(method, where, since, ms) {
    const deadline = Date.now() + ms;
    for (;;) {
      const e = this.events.find((x) => !x.used && x.seq > since && x.method === method && matches(x.params, where));
      if (e) {
        e.used = true;
        return e.params;
      }
      if (this.closed) throw new Error(this.closed);
      const left = deadline - Date.now();
      if (left <= 0) throw new Error(`no ${method} event in ${ms} ms`);
      await new Promise((r) => {
        const t = setTimeout(r, left);
        this.wake = () => {
          clearTimeout(t);
          r();
        };
      });
      this.wake = null;
    }
  }
}

/** True when each dotted path of `where` has an equal value in `params`. */
export function matches(params, where) {
  if (!where) return true;
  return Object.entries(where).every(([p, want]) => {
    try {
      return canon(lookup(params, p)) === canon(want);
    } catch {
      return false;
    }
  });
}

/** True when a reply has no error and each dotted path of `until` has an equal value in its result. */
export function holds(reply, until) {
  return !reply.error && matches(reply.result ?? {}, until);
}

/** What a reply has at the paths of `until` ("<missing>" for a path it lacks), or its error code. */
export function seen(reply, until) {
  if (reply.error) return { error: { code: reply.error.code } };
  return Object.fromEntries(
    Object.keys(until).map((p) => {
      try {
        return [p, lookup(reply.result ?? {}, p)];
      } catch {
        return [p, "<missing>"];
      }
    }),
  );
}

/**
 * Runs one script against a launched endpoint. Returns the transcript (array of entries). A
 * step that cannot finish throws an Error whose message names the step; the endpoint is ended
 * first (`stop`). `limits`: { step: STEP_TIMEOUT_MS, grace: KILL_GRACE_MS } by default.
 */
export async function runScript(script, command, limits = {}) {
  const ms = limits.step ?? STEP_TIMEOUT_MS;
  const grace = limits.grace ?? KILL_GRACE_MS;
  const dir = realpathSync(path.dirname(script.target));
  const target = path.join(dir, path.basename(script.target));
  const norm = new Normalizer(dir);
  const env = { target: { path: target, url: pathToFileURL(target).href } };
  const ep = launch(command, target, ms);
  const exited = new Promise((r) => ep.child.on("exit", (code, signal) => r(code ?? signal)));
  const transcript = [];
  let ws;
  try {
    const url = await ep.url;
    ws = new WebSocket(url);
    const open = new Promise((resolve, reject) => {
      ws.addEventListener("open", resolve, { once: true });
      ws.addEventListener("error", () => reject(new Error(`cannot connect to ${url}`)), { once: true });
    });
    if ((await within(open, ms)) === TIMEOUT) throw new Error(`no WebSocket connection to ${url} in ${ms} ms`);
    const conn = new Connection(ws);
    let since = 0;
    for (const [k, step] of script.steps.entries()) {
      const i = k + 1;
      const stepMs = step.timeout ?? ms;
      const method = step.send ?? step.wait;
      try {
        if ("send" in step) {
          // With "until", the same command is sent again (no wait between sends) until a reply
          // has the values of "until", at most "tries" times, and all the sends share the step
          // deadline (a send after the first gets only the time that is left). Only that reply
          // is kept. Only the values of "until" are substituted, so its paths stay.
          const params = substitute(step.params ?? {}, env);
          const until = "until" in step ? Object.fromEntries(Object.entries(step.until).map(([p, v]) => [p, substitute(v, env)])) : null;
          const tries = until ? (step.tries ?? UNTIL_TRIES) : 1;
          const deadline = Date.now() + stepMs;
          let reply;
          for (let t = 1; ; t++) {
            // From send 2 on, `reply` is the reply of the send before.
            const last = () => `; last reply ${canon(seen(reply, until))}`;
            const left = t === 1 ? stepMs : deadline - Date.now();
            if (left <= 0) throw new Error(`"until" ${canon(until)} did not hold in ${stepMs} ms (${t - 1} tries)${last()}`);
            const sent = conn.send(method, params, left);
            if (t === 1) since = sent.seq;
            try {
              reply = await sent.reply;
            } catch (e) {
              if (t === 1) throw e;
              throw new Error(`${e.message} at send ${t} of "until" ${canon(until)} (${stepMs} ms for all its sends)${last()}`);
            }
            if (!until || holds(reply, until)) break;
            if (t >= tries) throw new Error(`"until" ${canon(until)} did not hold in ${tries} tries; last reply ${canon(seen(reply, until))}`);
          }
          if (step.save) env[step.save] = reply.error ? { error: reply.error } : reply.result;
          transcript.push(replyEntry(i, method, reply, step, norm));
        } else {
          const params = await conn.wait(method, substitute(step.where, env), since, stepMs);
          if (step.save) env[step.save] = params;
          transcript.push(eventEntry(i, method, params, step, norm));
        }
      } catch (e) {
        throw new Error(`step ${i} (${"send" in step ? "send" : "wait"} ${method}): ${e.message}`);
      }
    }
  } catch (e) {
    // A target that stopped in a loop or a pause, or that does not answer, must not keep this
    // process alive.
    ws?.close();
    await stop(ep.child, exited, grace);
    throw e;
  }
  ws.close();
  const code = await within(exited, ms);
  if (code === TIMEOUT) {
    await stop(ep.child, exited, grace);
    throw new Error(`the target did not exit in ${ms} ms after the session closed`);
  }
  transcript.push({ exit: code, stdout: norm.normalize(ep.stdout()) });
  return transcript;
}

/** Reads a golden file: one canonical JSON entry per line. */
export function readGolden(file) {
  return readFileSync(file, "utf8")
    .split("\n")
    .filter((l) => l !== "")
    .map((l) => JSON.parse(l));
}

function parseArgs(argv) {
  const o = { launch: null, golden: null, print: false, bless: false, variants: [], scripts: [] };
  if (argv[0] !== "run") fail("usage: cdp.mjs run [--launch CMD] [--variant NAME]... [--golden FILE] [--print] [--bless] SCRIPT.json...");
  for (let k = 1; k < argv.length; k++) {
    const a = argv[k];
    if (a === "--launch" || a === "--golden" || a === "--variant") {
      if (k + 1 >= argv.length) fail(`${a} needs a value`);
      if (a === "--variant") o.variants.push(argv[++k]);
      else o[a.slice(2)] = argv[++k];
    } else if (a === "--print") o.print = true;
    else if (a === "--bless") o.bless = true;
    else if (a.startsWith("--")) fail(`unknown option ${a}`);
    else o.scripts.push(a);
  }
  if (o.scripts.length === 0) fail("no SCRIPT.json given");
  if (o.golden && o.scripts.length !== 1) fail("--golden takes one SCRIPT");
  if (o.bless && o.launch) fail("--bless writes node goldens: no --launch");
  if (o.variants.length > 0 && !o.launch) fail("--variant needs --launch: node, the reference, is compared strictly");
  if (o.bless && process.version !== REFERENCE_NODE) fail(`--bless needs node ${REFERENCE_NODE} (the reference), not ${process.version}`);
  return o;
}

export async function main(argv) {
  let o;
  let scripts;
  try {
    o = parseArgs(argv);
    scripts = o.scripts.map(loadScript);
    const declared = new Set(scripts.flatMap(variantNames));
    for (const v of o.variants) if (!declared.has(v)) fail(`--variant ${v}: no given SCRIPT declares it`);
  } catch (e) {
    if (e instanceof UsageError) {
      console.error(e.message);
      return 2;
    }
    throw e;
  }
  const command = o.launch ? o.launch.split(" ").filter((w) => w !== "") : [process.execPath, "--inspect-brk=0", "{target}"];
  let bad = 0;
  for (const s of scripts) {
    let transcript;
    try {
      transcript = await runScript(s, command);
    } catch (e) {
      console.log(`FAIL ${s.name}: ${e.message}`);
      bad++;
      continue;
    }
    const lines = transcript.map(canon);
    if (o.print) for (const l of lines) console.log(l);
    const golden = o.golden ?? s.golden;
    if (o.bless) {
      writeFileSync(golden, lines.join("\n") + "\n");
      console.log(`BLESS ${s.name}: ${path.relative(process.cwd(), golden)} (${lines.length} lines, node ${process.version})`);
      continue;
    }
    let want;
    try {
      want = readGolden(golden);
    } catch (e) {
      console.log(`FAIL ${s.name}: cannot read the golden: ${e.message}`);
      bad++;
      continue;
    }
    let diff;
    try {
      diff = compare(transcript, want, s, o.variants);
    } catch (e) {
      console.log(`FAIL ${s.name}: ${e.message}`);
      bad++;
      continue;
    }
    if (diff) {
      console.log(`FAIL ${s.name}: line ${diff.line}\n  expected ${diff.expected}\n  actual   ${diff.actual}`);
      bad++;
    } else {
      console.log(`PASS ${s.name} (${lines.length} lines)`);
    }
  }
  return bad === 0 ? 0 : 1;
}

/** True when node runs this file as its main script, also through a symlink or a linked dir. */
function isMain() {
  if (!process.argv[1]) return false;
  try {
    return realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}

if (isMain()) {
  process.exitCode = await main(process.argv.slice(2));
}

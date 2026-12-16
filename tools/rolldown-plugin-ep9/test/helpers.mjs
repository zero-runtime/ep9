// Helpers of the rolldown-plugin-ep9 tests (T1 unit.test.mjs, T2 e2e.test.mjs): case folders
// under target/tmp/rolldown-plugin-ep9/<pid>-<n>/ (the tests write nothing else), a tree listing
// with sha256, withTimeout (a guard for each await that could hang) and fileGuard (a time limit
// for the whole file).
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

/** The repo root. */
export const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
/** The folder of the case folders. */
export const TMP = path.join(ROOT, "target", "tmp", "rolldown-plugin-ep9");

export const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

let count = 0;
const made = [];

/** A new, empty case folder of this process. */
export function caseDir() {
  count += 1;
  const dir = path.join(TMP, `${process.pid}-${count}`);
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
  made.push(dir);
  return dir;
}

/** Removes the case folders of this process. */
export function removeCaseDirs() {
  for (const dir of made.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
}

/**
 * Every path below `dir`, sorted, in `/` form: "<path> <sha256>" for a file, "<path>/" for a
 * folder, "<path> -> <target>" for a link (never followed). [] when `dir` is not there.
 */
export function tree(dir) {
  const out = [];
  const walk = (abs, rel) => {
    for (const name of fs.readdirSync(abs).sort()) {
      const a = path.join(abs, name);
      const r = rel === "" ? name : `${rel}/${name}`;
      const st = fs.lstatSync(a);
      if (st.isSymbolicLink()) out.push(`${r} -> ${fs.readlinkSync(a)}`);
      else if (st.isDirectory()) {
        out.push(`${r}/`);
        walk(a, r);
      } else out.push(`${r} ${sha256(fs.readFileSync(a))}`);
    }
  };
  if (fs.existsSync(dir)) walk(dir, "");
  return out.sort();
}

/**
 * A time limit for the whole test file: `node --test --test-timeout` limits each test only, so a
 * hang outside a test (a top-level await) or a handle that a timed-out test leaves would keep the
 * file running. After `ms` ms the process writes `what` and exits with code 1. The timer is
 * unref'd: it never keeps a finished file alive.
 */
export function fileGuard(ms, what) {
  const timer = setTimeout(() => {
    process.stderr.write(`${what}: the test file ran longer than ${ms} ms; stopped\n`);
    process.exit(1);
  }, ms);
  timer.unref();
}

/** `promise`, or a rejection after `ms` ms that names `what`. */
export function withTimeout(promise, ms, what) {
  let timer;
  const guard = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`${what}: no result in ${ms} ms`)), ms);
  });
  return Promise.race([promise, guard]).finally(() => clearTimeout(timer));
}

// The options that make an ep9 binary run in T0 only (the interpreter). A tool that measures or
// compares T0 names the tier: the default tier of ep9 is a choice of the engine and can change.

import { spawnSync } from "node:child_process";

export const T0 = "--tier=interpreter";

const known = new Map();

/**
 * [T0], or [] for an ep9 from before that value: it refuses the flag, and T0 is its default. Each
 * binary is asked once (`<bin> --tier=interpreter --version` runs no program). Any other answer is an
 * error: a tool that went on without the flag could measure another tier.
 */
export function t0Args(bin) {
  if (known.has(bin)) return known.get(bin);
  const r = spawnSync(bin, [T0, "--version"], { encoding: "utf8", timeout: 60_000 });
  const old = r.status === 2 && /bad --tier value|unknown flag "--tier/.test(r.stderr);
  if (r.status !== 0 && !old) {
    const how = r.error?.message ?? (r.signal ? `signal ${r.signal}` : `exit ${r.status}`);
    throw new Error(`${bin} ${T0} --version: ${how}: ${(r.stderr ?? "").trim().split("\n")[0]}`);
  }
  const args = old ? [] : [T0];
  known.set(bin, args);
  return args;
}

/** `args` for an ep9 binary, in T0 when they name no tier themselves. */
export function inT0(bin, args = []) {
  return args.some((a) => /^--(force-)?tier(=|$)/.test(a)) ? args : [...t0Args(bin), ...args];
}

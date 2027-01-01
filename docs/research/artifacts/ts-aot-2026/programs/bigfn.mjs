// Writes ts/bigfn.ts and c/bigfn.c: one generated function with 7,000 cases (433 KB of V8 bytecode) and four hot loops in it.
// By default V8 optimizes no function above 60 KB of bytecode. The two files are 763 KB and 1.1 MB, so this script writes them.
//   node bigfn.mjs [cases]      default 7000 = the measured program
import { writeFileSync } from "node:fs";
const CASES = Number(process.argv[2] ?? 7000);
const right = (k) => 3 + (k % 23);
const left = (k) => 1 + (right(k) % 11);
const plus = (k) => ((k * 2654435761) % 2 ** 27) | 1;
const minus = (k) => (k * 977) % 65536;
let ts = "", c = "";
for (let k = 4; k < CASES; k++) {
  ts += `    case ${k}:\n      x = (x ^ (x >>> ${right(k)})) + ${plus(k)} | 0;\n      x = (x ^ (x << ${left(k)})) - ${minus(k)} | 0;\n      break;\n`;
  c += `    case ${k}: x = (int32_t)((uint32_t)(x ^ (int32_t)((uint32_t)x >> ${right(k)})) + ${plus(k)}u); x = (int32_t)((uint32_t)(x ^ (int32_t)((uint32_t)x << ${left(k)})) - ${minus(k)}u); break;\n`;
}
writeFileSync("ts/bigfn.ts", `// One large generated function (more than 60 KB of V8 bytecode) with hot loops inside: above V8's size limits for its optimizing compilers.
const ROUNDS = 5;
const SIZE = 32768;
const REPEATS = 300;
function big(kind: number, d: Uint8Array, a: Float64Array, b: Float64Array, n: number, seed: number): number {
  let x = seed;
  switch (kind) {
    case 0:
      for (let i = 0; i < n; i++) x ^= d[i];
      break;
    case 1:
      x = 0;
      for (let i = 0; i < n; i++) x += d[i];
      break;
    case 2:
      for (let i = 0; i < n; i++) a[i] = a[i] * 0.999 + b[i];
      x = a[n - 1];
      break;
    case 3:
      for (let i = 1; i < n; i++) x = (Math.imul(x ^ d[i], 16777619) + (x >>> 13)) | 0;
      break;
${ts}  }
  return x;
}
function next(x: number): number {
  return (Math.imul(x, 1103515245) + 12345) & 0x7fffffff;
}
for (let round = 0; round < ROUNDS; round++) {
  const d = new Uint8Array(SIZE);
  const a = new Float64Array(2000);
  const b = new Float64Array(2000);
  let s = 12345 + round;
  for (let i = 0; i < SIZE; i++) {
    s = next(s);
    d[i] = (s >> 8) & 255;
  }
  for (let i = 0; i < 2000; i++) {
    a[i] = i * 0.5 + round;
    b[i] = 1 / (i + 1);
  }
  const t: number[] = [performance.now()];
  const r: number[] = [];
  for (let kind = 0; kind < 4; kind++) {
    let v = round;
    for (let k = 0; k < REPEATS; k++) {
      d[k] = (k * 7 + v) & 255;
      const w = big(kind, d, a, b, kind === 2 ? 2000 : SIZE, kind === 2 ? 0 : v & 255);
      v = kind === 2 ? w : (v * 3 + w) & 0xffffff;
    }
    r.push(v);
    t.push(performance.now());
  }
  let x = round;
  for (let k = 0; k < 20000; k++) x = big(4 + ((k * 7919) % (${CASES} - 4)), d, a, b, SIZE, x);
  r.push(x);
  t.push(performance.now());
  console.log("time " + round + " " + (t[5] - t[0]).toFixed(4));
  console.log("part xor " + round + " " + (t[1] - t[0]).toFixed(4));
  console.log("part sum " + round + " " + (t[2] - t[1]).toFixed(4));
  console.log("part saxpy " + round + " " + (t[3] - t[2]).toFixed(4));
  console.log("part hash " + round + " " + (t[4] - t[3]).toFixed(4));
  console.log("part cases " + round + " " + (t[5] - t[4]).toFixed(4));
  console.log("result " + round + " " + r[0] + " " + r[1] + " " + r[2] + " " + r[3] + " " + r[4]);
}
`);
writeFileSync("c/bigfn.c", `#include "common.h"
#define SIZE 32768
#define REPEATS 300
__attribute__((noinline)) static double big(int kind, const uint8_t *d, double *a, const double *b, int64_t n, int32_t seed) {
  int32_t x = seed;
  switch (kind) {
    case 0: for (int64_t i = 0; i < n; i++) x ^= d[i]; break;
    case 1: x = 0; for (int64_t i = 0; i < n; i++) x += d[i]; break;
    case 2: for (int64_t i = 0; i < n; i++) a[i] = a[i] * 0.999 + b[i]; return a[n - 1];
    case 3: for (int64_t i = 1; i < n; i++) x = (int32_t)((uint32_t)(x ^ d[i]) * 16777619u + ((uint32_t)x >> 13)); break;
${c}  }
  return x;
}
int main(void) {
  for (int round = 0; round < ROUNDS; round++) {
    uint8_t *d = must(malloc(SIZE));
    double *a = must(malloc(2000 * 8)), *b = must(malloc(2000 * 8));
    int32_t s = 12345 + round;
    for (int i = 0; i < SIZE; i++) { s = next_random(s); d[i] = (uint8_t)(s >> 8); }
    for (int i = 0; i < 2000; i++) { a[i] = i * 0.5 + round; b[i] = 1.0 / (i + 1); }
    double t[6], r[5];
    t[0] = now_ms();
    for (int kind = 0; kind < 4; kind++) {
      double v = round;
      for (int k = 0; k < REPEATS; k++) {
        d[k] = kind == 2 ? (uint8_t)(int64_t)(k * 7 + v) : (uint8_t)(k * 7 + (int64_t)v);
        double w = big(kind, d, a, b, kind == 2 ? 2000 : SIZE, kind == 2 ? 0 : (int32_t)((int64_t)v & 255));
        v = kind == 2 ? w : (double)(((int64_t)v * 3 + (int64_t)w) & 0xffffff);
      }
      r[kind] = v;
      t[kind + 1] = now_ms();
    }
    int32_t x = round;
    for (int k = 0; k < 20000; k++) x = (int32_t)big(4 + ((k * 7919) % (${CASES} - 4)), d, a, b, SIZE, x);
    r[4] = x;
    t[5] = now_ms();
    print_time(round, t[5] - t[0]);
    print_part("xor", round, t[1] - t[0]); print_part("sum", round, t[2] - t[1]); print_part("saxpy", round, t[3] - t[2]);
    print_part("hash", round, t[4] - t[3]); print_part("cases", round, t[5] - t[4]);
    RESULT(round, r[0], r[1], r[2], r[3], r[4]);
    free(d); free(a); free(b);
  }
}
`);

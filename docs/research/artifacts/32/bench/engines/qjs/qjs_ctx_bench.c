/* QuickJS reference: cost of JS_NewContext / JS_NewContextRaw, retained memory per
   context, and evaluating lodash in a fresh context (parse+compile each time) vs
   loading precompiled bytecode (JS_ReadObject, the QuickJS analog of V8 cachedData).
   usage: qjs_ctx_bench <new|raw|lodash|lodash-bc> <N> [lodash.js] */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "quickjs.h"
static double now_us(void) { struct timespec ts; clock_gettime(CLOCK_MONOTONIC, &ts); return ts.tv_sec * 1e6 + ts.tv_nsec / 1e3; }
static char *slurp(const char *p, size_t *len) {
  FILE *f = fopen(p, "rb"); if (!f) { perror(p); exit(1); }
  fseek(f, 0, SEEK_END); long n = ftell(f); fseek(f, 0, SEEK_SET);
  char *b = malloc(n + 1); fread(b, 1, n, f); b[n] = 0; fclose(f); *len = n; return b;
}
static int64_t mem_used(JSRuntime *rt) { JSMemoryUsage u; JS_ComputeMemoryUsage(rt, &u); return u.malloc_size; }
static const char *TAIL = "\nvar _ = globalThis.module.exports;\nvar r = _.sortBy(_.range(2000).map(x => (x * 7919) % 1000));\n"
  "var g = _.groupBy(r, x => x % 10);\nvar m = _.merge({}, { a: [1, 2, { b: 3 }] }, { a: [4] });\n"
  "_.uniq(r).length + Object.keys(g).length + _.chunk(r, 7).length + m.a.length;";
int main(int argc, char **argv) {
  const char *mode = argv[1]; int N = atoi(argv[2]);
  JSRuntime *rt = JS_NewRuntime();
  JSContext **keep = calloc(N, sizeof(*keep));
  if (!strcmp(mode, "new") || !strcmp(mode, "raw")) {
    int raw = !strcmp(mode, "raw");
    for (int i = 0; i < 20; i++) { JSContext *c = raw ? JS_NewContextRaw(rt) : JS_NewContext(rt); JS_FreeContext(c); }
    JS_RunGC(rt); int64_t m0 = mem_used(rt);
    double t0 = now_us();
    for (int i = 0; i < N; i++) keep[i] = raw ? JS_NewContextRaw(rt) : JS_NewContext(rt);
    double t1 = now_us();
    JS_RunGC(rt); int64_t m1 = mem_used(rt);
    printf("{\"rt\":\"quickjs-2026-06-04\",\"bench\":\"ctx\",\"mode\":\"%s\",\"N\":%d,\"usPerUnit\":%.2f,\"heapKBPerUnit\":%.1f}\n",
           mode, N, (t1 - t0) / N, (m1 - m0) / 1024.0 / N);
    return 0;
  }
  size_t len; char *lod = slurp(argv[3], &len);
  size_t srclen = len + 4096; char *src = malloc(srclen + strlen(TAIL));
  snprintf(src, srclen, "(function (module, exports) {\n%s\n})(globalThis.module = { exports: {} }, globalThis.module.exports);", lod);
  strcat(src, TAIL);
  uint8_t *bc = NULL; size_t bclen = 0;
  if (!strcmp(mode, "lodash-bc")) {
    JSContext *c = JS_NewContext(rt);
    JSValue f = JS_Eval(c, src, strlen(src), "lodash.js", JS_EVAL_TYPE_GLOBAL | JS_EVAL_FLAG_COMPILE_ONLY);
    bc = JS_WriteObject(c, &bclen, f, JS_WRITE_OBJ_BYTECODE);
    JS_FreeValue(c, f); JS_FreeContext(c);
  }
  double tc = 0, tp = 0, tr = 0; int64_t m0 = 0;
  for (int i = 0; i < N + 3; i++) {
    if (i == 3) { JS_RunGC(rt); m0 = mem_used(rt); }
    double a = now_us(); JSContext *c = JS_NewContext(rt);
    double b = now_us(); JSValue f;
    if (bc) f = JS_ReadObject(c, bc, bclen, JS_READ_OBJ_BYTECODE);
    else f = JS_Eval(c, src, strlen(src), "lodash.js", JS_EVAL_TYPE_GLOBAL | JS_EVAL_FLAG_COMPILE_ONLY);
    double d = now_us(); JSValue r = JS_EvalFunction(c, f);
    double e = now_us();
    int32_t v = -1; JS_ToInt32(c, &v, r); JS_FreeValue(c, r);
    if (v != 1299) { fprintf(stderr, "unexpected %d\n", v); return 1; }
    if (i >= 3) { tc += b - a; tp += d - b; tr += e - d; keep[i - 3] = c; } else JS_FreeContext(c);
  }
  JS_RunGC(rt); int64_t m1 = mem_used(rt);
  printf("{\"rt\":\"quickjs-2026-06-04\",\"bench\":\"module\",\"mode\":\"%s\",\"N\":%d,\"ctxMs\":%.3f,\"compileMs\":%.3f,\"runMs\":%.3f,\"totalMs\":%.3f,\"heapKBPerCtx\":%.1f,\"bytecodeKB\":%zu}\n",
         mode, N, tc / N / 1000, tp / N / 1000, tr / N / 1000, (tc + tp + tr) / N / 1000, (m1 - m0) / 1024.0 / N, bclen / 1024);
  return 0;
}

// FORM 1 "step":  the check of the index, of the length and of the poll is in each step (what a mid tier makes).
// FORM 2 "guess": the checks once before the loop, the loop in blocks of 1,024 steps, the poll between the blocks.
#include "ep9.h"
#define N 2000
#define REPEATS 100000
typedef struct { Word0 w; V slots; V elements; double *data; volatile int64_t length; } View;  // a Float64Array: the length can change by detach
static void step(double *a, const double *b, const volatile int64_t *la, const volatile int64_t *lb, int64_t n, double k, Rw *u) {
  for (int64_t i = 0; i < n; i++) {
    poll(u);
    if (!LIKELY((uint64_t)i < (uint64_t)*la) || !LIKELY((uint64_t)i < (uint64_t)*lb)) leave(a, b, i, n);
    a[i] = a[i] * k + b[i];
  }
}
static void blocks(double *a, const double *b, const volatile int64_t *la, const volatile int64_t *lb, int64_t n, double k, Rw *u) {
  for (int64_t at = 0; at < n;) {
    int64_t end = at + 1024 < n ? at + 1024 : n;
    if (!LIKELY(end <= *la) || !LIKELY(end <= *lb)) leave(a, b, at, n);
    for (int64_t i = at; i < end; i++) a[i] = a[i] * k + b[i];
    at = end;
    poll(u);
  }
}
#if FORM == 1
#define LOOP step
#else
#define LOOP blocks
#endif
__attribute__((noinline)) static void typed(const View *a, const View *b, double k, Rw *u) {
  if (!LIKELY(a->w.shape == u->shape[0]) || !LIKELY(b->w.shape == u->shape[0])) leave(a, b, 0, 0);
  LOOP(a->data, b->data, &a->length, &b->length, a->length, k, u);
}
// number[]: ep9 keeps an array of doubles as bare doubles with a NaN pattern for a hole; "packed" has none.
typedef struct { Word0 w; V slots; V elements; volatile int64_t length; } DArr;
__attribute__((noinline)) static void array(const DArr *a, const DArr *b, double k, Rw *u) {
  if (!LIKELY(a->w.shape == u->darr_shape) || !LIKELY(b->w.shape == u->darr_shape)) leave(a, b, 0, 0);
  LOOP(((DElems *)a->elements)->e, ((DElems *)b->elements)->e, &a->length, &b->length, a->length, k, u);
}
static double *fill(double *a, double seed, double add, bool inverse) {
  for (int i = 0; i < N; i++) a[i] = inverse ? 1 / (i + add) : i * 0.5 + seed + add;
  return a;
}
int main(void) {
  Rw *u = &cells;
  u->shape[0] = 3; u->darr_shape = 4; u->budget = 1 << 30;
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms(), sum1 = 0, sum2 = 0;
    {
      View a = {.w.shape = 3, .data = fill(must(malloc(N * 8)), round, 0, false), .length = N};
      View b = {.w.shape = 3, .data = fill(must(malloc(N * 8)), round, 1, true), .length = N};
      for (int r = 0; r < REPEATS; r++) typed(&a, &b, 0.999, u);
      for (int i = 0; i < N; i++) sum1 += a.data[i];
      free(a.data); free(b.data);
    }
    double middle = now_ms();
    {
      DElems *ea = must(malloc(sizeof(DElems) + N * 8)), *eb = must(malloc(sizeof(DElems) + N * 8));
      fill(ea->e, round, 0.25, false); fill(eb->e, round, 1.5, true);
      DArr a = {.w.shape = 4, .elements = (V)ea, .length = N}, b = {.w.shape = 4, .elements = (V)eb, .length = N};
      for (int r = 0; r < REPEATS; r++) array(&a, &b, 0.999, u);
      for (int i = 0; i < N; i++) sum2 += ea->e[i];
      free(ea); free(eb);
    }
    double end = now_ms();
    print_time(round, end - start);
    print_part("f64", round, middle - start);
    print_part("array", round, end - middle);
    RESULT(round, sum1, sum2);
  }
}

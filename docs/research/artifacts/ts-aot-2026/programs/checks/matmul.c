// Only the part "array" (number[][], row by column): each step loads another row object, so its checks cannot leave the loop.
// FORM 2: a cell, the shape of the row, the index, the hole. FORM 3: as 2, the poll once per 300 steps. FORM 5: no check, the same data form. The two other parts are left out.
#include "ep9.h"
#define N 300
#define REPEATS 2
typedef struct { Word0 w; V slots; V elements; int64_t length; } DArr;
static V make(double seed, bool zero) {
  Elems *e = must(malloc(sizeof(Elems) + N * 8));
  for (int i = 0; i < N; i++) {
    DArr *r = must(malloc(sizeof(DArr)));
    DElems *d = must(malloc(sizeof(DElems) + N * 8));
    r->w.shape = cells.darr_shape; r->elements = (V)d; r->length = N;
    for (int j = 0; j < N; j++) d->e[j] = zero ? 0 : (i * 3 + j * 7 + seed) / 11 + 0.5;
    e->e[i] = (V)r;
  }
  return (V)e;
}
static void drop(V v) {
  Elems *e = (Elems *)v;
  for (int i = 0; i < N; i++) { free((void *)((DArr *)e->e[i])->elements); free((void *)e->e[i]); }
  free(e);
}
static inline double *row(V v, int64_t j, const Rw *u) {
  const DArr *r = (const DArr *)v;
#if FORM != 5
  if (!LIKELY(is_cell(v))) leave(r, u, j, 0);
  if (!LIKELY(r->w.shape == u->darr_shape)) leave(r, u, j, 0);
  if (!LIKELY((uint64_t)j < (uint64_t)r->length)) leave(r, u, j, 0);
#endif
  return ((DElems *)r->elements)->e;
}
__attribute__((noinline)) static void mul(const Elems *a, const Elems *b, const Elems *c, Rw *u) {
  for (int64_t i = 0; i < N; i++) {
    double *row_a = row(a->e[i], N - 1, u), *row_c = row(c->e[i], N - 1, u);
    for (int64_t j = 0; j < N; j++) {
      double sum = 0;
#if FORM == 3
      poll(u);
#endif
      for (int64_t k = 0; k < N; k++) {
#if FORM == 2
        poll(u);
#endif
        sum += row_a[k] * row(b->e[k], j, u)[j];
      }
      row_c[j] = sum;
    }
  }
}
int main(void) {
  Rw *u = &cells;
  u->darr_shape = 4; u->budget = 1 << 30;
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms(), sum = 0;
    V a = make(round, false), b = make(round + 1, false), c = make(0, true);
    for (int r = 0; r < REPEATS; r++) {
      ((DElems *)((DArr *)((Elems *)a)->e[r])->elements)->e[r] += 1;
      mul((Elems *)a, (Elems *)b, (Elems *)c, u);
      for (int i = 0; i < N; i++) sum += ((DElems *)((DArr *)((Elems *)c)->e[i])->elements)->e[(i * 7) % N];
    }
    drop(a); drop(b); drop(c);
    double end = now_ms();
    print_time(round, end - start);
    print_part("array", round, end - start);
    char t[32]; js_number(t, sum); printf("result %d %s\n", round, t);
  }
}

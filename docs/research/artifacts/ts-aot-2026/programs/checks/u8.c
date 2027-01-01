// The byte loops. FORM 1: checks and poll in each step. FORM 2: checks before the loop, blocks of 1,024 steps. The sum is a number of JS:
// int32 with a test of overflow in FORM 1; in FORM 2 a block of 1,024 bytes can not overflow, so one test per block is enough.
#include "ep9.h"
#define SIZE 32768
#define REPEATS 4000
typedef struct { Word0 w; V slots; V elements; uint8_t *data; volatile int64_t length; } View;
typedef struct { Word0 w; V slots; V elements; uint32_t *data; volatile int64_t length; } View32;
static inline void check(const View *a, int64_t i, int64_t n) { if (!LIKELY((uint64_t)i < (uint64_t)a->length)) leave(a, 0, i, n); }
#if FORM == 1
#define EACH(BODY) for (int64_t i = 0; i < n; i++) { poll(u); check(a, i, n); BODY; }
#else
#define EACH(BODY) for (int64_t at = 0; at < n;) { int64_t end = at + 1024 < n ? at + 1024 : n; if (!LIKELY(end <= a->length)) leave(a, 0, at, n); \
    for (int64_t i = at; i < end; i++) { BODY; } at = end; poll(u); }
#endif
__attribute__((noinline)) static int64_t sum_bytes(const View *a, Rw *u) {
  if (!LIKELY(a->w.shape == u->shape[0])) leave(a, 0, 0, 0);
  const uint8_t *d = a->data; int64_t n = a->length; int32_t sum = 0;
#if FORM == 1
  EACH(if (__builtin_add_overflow(sum, d[i], &sum)) leave(a, 0, i, n))
#else
  for (int64_t at = 0; at < n;) {
    int64_t end = at + 1024 < n ? at + 1024 : n; int32_t part = 0;
    if (!LIKELY(end <= a->length)) leave(a, 0, at, n);
    for (int64_t i = at; i < end; i++) part += d[i];
    if (__builtin_add_overflow(sum, part, &sum)) leave(a, 0, at, n);
    at = end; poll(u);
  }
#endif
  return sum;
}
__attribute__((noinline)) static int32_t xor_bytes(const View *a, Rw *u) {
  if (!LIKELY(a->w.shape == u->shape[0])) leave(a, 0, 0, 0);
  const uint8_t *d = a->data; int64_t n = a->length; int32_t x = 0;
  EACH(x ^= d[i])
  return x;
}
__attribute__((noinline)) static void count_bytes(const View *a, const View32 *c, Rw *u) {
  if (!LIKELY(a->w.shape == u->shape[0]) || !LIKELY(c->w.shape == u->shape[1])) leave(a, c, 0, 0);
  const uint8_t *d = a->data; int64_t n = a->length; uint32_t *counts = c->data;
#if FORM == 1
  EACH(if (!LIKELY(d[i] < (uint64_t)c->length)) leave(a, c, i, n); counts[d[i]]++)
#else
  if (!LIKELY(c->length >= 256)) leave(a, c, 0, 0);
  EACH(counts[d[i]]++)
#endif
}
int main(void) {
  Rw *u = &cells;
  u->shape[0] = 3; u->shape[1] = 4; u->budget = 1 << 30;
  for (int round = 0; round < ROUNDS; round++) {
    View a = {.w.shape = 3, .data = must(malloc(SIZE)), .length = SIZE};
    View32 c = {.w.shape = 4, .data = must(calloc(256, 4)), .length = 256};
    int32_t s = 12345 + round;
    for (int i = 0; i < SIZE; i++) { s = next_random(s); a.data[i] = (uint8_t)((s >> 8) & 255); }
    double start = now_ms();
    int64_t sum = 0;
    for (int r = 0; r < REPEATS; r++) { a.data[r] = (uint8_t)r; sum += sum_bytes(&a, u); }
    double t1 = now_ms();
    int32_t x = 0;
    for (int r = 0; r < REPEATS; r++) { a.data[r] = (uint8_t)(r * 7); x = (x * 3 + xor_bytes(&a, u)) & 0xffffff; }
    double t2 = now_ms();
    for (int r = 0; r < REPEATS; r++) { a.data[r] = (uint8_t)(r * 5); count_bytes(&a, &c, u); }
    double end = now_ms();
    int32_t hist = 0;
    for (int i = 0; i < 256; i++) hist = mix(hist, 31, (int32_t)c.data[i]);
    print_time(round, end - start);
    print_part("sum", round, t1 - start); print_part("xor", round, t2 - t1); print_part("histogram", round, end - t2);
    RESULT(round, (double)sum, x, hist);
    free(a.data); free(c.data);
  }
}

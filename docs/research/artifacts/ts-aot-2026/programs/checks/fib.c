// fib with the rules of JS on an int32: test of overflow, test of the stack limit, and
// FORM 2 "guess": the argument is known as an int32 inside (a second entry for calls from this unit), the callee is a word that must be the function;
// FORM 3: as 2, the callee is known for certain (a const function of the module);
// FORM 1 "slow":  the argument comes as a tagged word and is tested in each call, the result too.
#include "ep9.h"
#define N 37
static volatile uint64_t binding; static uint64_t me = 77;
static char *volatile stack_limit;
static inline void stack(void) { char c; if (!LIKELY(&c > stack_limit)) leave(0, 0, 1, 1); }
#if FORM == 3
#define binding me
#endif
#if FORM != 1
static int32_t fib(int32_t n) {
  stack();
  if (n < 2) return n;
  int32_t a, b, r;
  if (binding != me) leave(0, 0, n, 0);
  if (__builtin_sub_overflow(n, 1, &a)) leave(0, 0, n, 0);
  int32_t x = fib(a);
  if (binding != me) leave(0, 0, n, 0);
  if (__builtin_sub_overflow(n, 2, &b)) leave(0, 0, n, 0);
  if (__builtin_add_overflow(x, fib(b), &r)) leave(0, 0, n, x);
  return r;
}
#define CALL(n) fib(n)
#else
static V fib(V v) {
  stack();
  if (v < TAG) leave(0, 0, 0, 0);
  int32_t n = (int32_t)v, a, b, r;
  if (n < 2) return v;
  if (binding != me) leave(0, 0, n, 0);
  if (__builtin_sub_overflow(n, 1, &a)) leave(0, 0, n, 0);
  V x = fib(TAG | (uint32_t)a);
  if (binding != me) leave(0, 0, n, 0);
  if (__builtin_sub_overflow(n, 2, &b)) leave(0, 0, n, 0);
  V y = fib(TAG | (uint32_t)b);
  if (x < TAG || y < TAG) leave(0, 0, n, 0);
  if (__builtin_add_overflow((int32_t)x, (int32_t)y, &r)) leave(0, 0, n, 0);
  return TAG | (uint32_t)r;
}
#define CALL(n) (int32_t)fib(TAG | (uint32_t)(n))
#endif
int main(void) {
  int one = opaque_one();
#if FORM != 3
  binding = me;
#endif
  char c; stack_limit = &c - 4000000;
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    double result = (double)CALL(N - 1 + one) + (double)CALL(20 + round);
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, result);
  }
}

#include "common.h"
#define OUTER 1000
#define INNER 100000

static double loops(NUM u, NUM r) {
  NUM *a = must(malloc(OUTER * sizeof(NUM)));
  for (int i = 0; i < OUTER; i++) a[i] = 0;
  for (int i = 0; i < OUTER; i++) {
    for (NUM j = 0; j < INNER; j++) a[i] = a[i] + REM(j, u);
    a[i] = a[i] + r + i;
  }
  NUM sum = 0;
  for (int i = 0; i < OUTER; i++) sum += a[i];
  free(a);
  return (double)sum;
}

int main(void) {
  int one = opaque_one();
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    double result = loops(39 + one + round, round);
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, result);
  }
}

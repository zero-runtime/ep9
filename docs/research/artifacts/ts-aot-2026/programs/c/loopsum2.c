#include "common.h"
#define N 100000000
#define CALLS 2

static double sum_to(NUM n) {
  NUM sum = 0;
  for (NUM i = 0; i < n; i++) {
    sum += i;
    if (sum > 1000000000000) sum -= 1000000000000;
  }
  return (double)sum;
}

int main(void) {
  int one = opaque_one();
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    double result = 0;
    for (int call = 0; call < CALLS; call++) result = sum_to(N + one + round * 10 + call) - result;
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, result);
  }
}

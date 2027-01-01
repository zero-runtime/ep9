#include "common.h"
#define N 37

static NUM fib(NUM n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }

int main(void) {
  int one = opaque_one();
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    double result = (double)(fib(N - 1 + one) + fib(20 + round));
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, result);
  }
}

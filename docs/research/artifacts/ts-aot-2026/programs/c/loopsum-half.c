#include "common.h"
#define N 100000000
static double sum_to(int64_t n, double step) {
  double sum = 0;
  for (int64_t i = 0; i < n; i++) sum += (double)i * step;
  return sum;
}
int main(void) {
  double half = opaque_one() * 0.3;
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    double result = 0;
    for (int call = 0; call < 2; call++) result = sum_to(N + round * 10 + call, half) - result;
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, result);
  }
}

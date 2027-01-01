#include "common.h"
#define N 100000000
static int32_t sum_to(int32_t n, int32_t seed) {
  int32_t sum = seed;
  for (int32_t i = 0; i < n; i++) sum = (sum + (sum ^ i)) & 0x3fffffff;
  return sum;
}
int main(void) {
  int one = opaque_one();
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    int32_t result = 0;
    for (int call = 0; call < 2; call++) result = sum_to(N + one + round * 10 + call, result + round);
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, result);
  }
}

#include "common.h"
static int32_t sum_to(int32_t n) { uint32_t s = 0; for (int32_t i = 0; i < n; i++) s += (uint32_t)i; return (int32_t)s; }
int main(void) {
  int one = opaque_one();
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    int32_t r = 0;
    for (int call = 0; call < 2; call++) r = (int32_t)((uint32_t)sum_to(100000000 + one + round * 10 + call) - (uint32_t)r);
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, r);
  }
}

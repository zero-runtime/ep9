#include "common.h"
#define SIZE 4096
static int32_t bits(int32_t value) {
  uint32_t x = (uint32_t)value;
  int32_t count = 0;
  while (x != 0) { x &= x - 1; count++; }
  return count;
}
static int32_t count_all(const int32_t *d) {
  uint32_t sum = 0;
  for (int i = 0; i < SIZE; i++) sum += (uint32_t)bits(d[i]);
  return (int32_t)sum;
}
int main(void) {
  static int32_t data[SIZE];
  for (int round = 0; round < ROUNDS; round++) {
    int32_t x = 31 + round;
    for (int i = 0; i < SIZE; i++) { x = next_random(x); data[i] = x; }
    double start = now_ms();
    int32_t sum = 0;
    for (int r = 0; r < 1000; r++) { data[r] = r * 77 + round; sum = mix(sum, 3, count_all(data)); }
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, sum);
  }
}

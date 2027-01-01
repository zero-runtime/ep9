#include "common.h"
#define SIZE 32768
static int32_t sum_bytes(const uint8_t *d) { uint32_t s = 0; for (int i = 0; i < SIZE; i++) s += d[i]; return (int32_t)s; }
int main(void) {
  static uint8_t data[SIZE];
  for (int round = 0; round < ROUNDS; round++) {
    int32_t x = 12345 + round;
    for (int i = 0; i < SIZE; i++) { x = next_random(x); data[i] = (uint8_t)(x >> 8); }
    double start = now_ms();
    int64_t sum = 0;
    for (int r = 0; r < 4000; r++) { data[r] = (uint8_t)r; sum += sum_bytes(data); }
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, (double)sum);
  }
}

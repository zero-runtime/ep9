#include "common.h"
#define SIZE 32768
#define REPEATS 4000

static int64_t sum_bytes(const uint8_t *data, int64_t n) {
  int64_t sum = 0;
  for (int64_t i = 0; i < n; i++) sum += data[i];
  return sum;
}
static int32_t xor_bytes(const uint8_t *data, int64_t n) {
  int32_t x = 0;
  for (int64_t i = 0; i < n; i++) x ^= data[i];
  return x;
}
static void count_bytes(const uint8_t *data, int64_t n, uint32_t *counts) {
  for (int64_t i = 0; i < n; i++) counts[data[i]]++;
}

int main(void) {
  for (int round = 0; round < ROUNDS; round++) {
    uint8_t *data = must(malloc(SIZE));
    int32_t s = 12345 + round;
    for (int i = 0; i < SIZE; i++) {
      s = next_random(s);
      data[i] = (uint8_t)((s >> 8) & 255);
    }
    uint32_t *counts = must(calloc(256, sizeof(uint32_t)));
    double start = now_ms();
    int64_t sum = 0;
    for (int r = 0; r < REPEATS; r++) {
      data[r] = (uint8_t)r;
      sum += sum_bytes(data, SIZE);
    }
    double t1 = now_ms();
    int32_t x = 0;
    for (int r = 0; r < REPEATS; r++) {
      data[r] = (uint8_t)(r * 7);
      x = (x * 3 + xor_bytes(data, SIZE)) & 0xffffff;
    }
    double t2 = now_ms();
    for (int r = 0; r < REPEATS; r++) {
      data[r] = (uint8_t)(r * 5);
      count_bytes(data, SIZE, counts);
    }
    double end = now_ms();
    int32_t hist = 0;
    for (int i = 0; i < 256; i++) hist = mix(hist, 31, (int32_t)counts[i]);
    print_time(round, end - start);
    print_part("sum", round, t1 - start);
    print_part("xor", round, t2 - t1);
    print_part("histogram", round, end - t2);
    RESULT(round, (double)sum, x, hist);
    free(data);
    free(counts);
  }
}

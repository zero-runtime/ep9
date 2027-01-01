#include "common.h"
#define SIZE 4096
#define REPEATS 500

static int32_t count_bits(const int32_t *data, int64_t n) {
  int32_t total = 0;
  for (int64_t i = 0; i < n; i++) {
    uint32_t x = (uint32_t)data[i];
    while (x != 0) {
      x &= x - 1;
      total++;
    }
  }
  return total;
}
static int32_t bit_places(const int32_t *data, int64_t n) {
  int32_t total = 0;
  for (int64_t i = 0; i < n; i++) {
    uint32_t x = (uint32_t)data[i];
    while (x != 0) {
      total = mix(total, 3, (int32_t)(x & -x));
      x &= x - 1;
    }
  }
  return total;
}
static int32_t run(int32_t *data, bool places) {
  int32_t all = 0;
  for (int r = 0; r < REPEATS; r++) {
    data[r] = r * 77;
    all = mix(all, 3, places ? bit_places(data, SIZE) : count_bits(data, SIZE));
  }
  return all;
}
int main(void) {
  int32_t *data = must(malloc(SIZE * sizeof(int32_t)));
  for (int round = 0; round < ROUNDS; round++) {
    int32_t x = 31 + round;
    for (int i = 0; i < SIZE; i++) data[i] = x = next_random(x);
    double start = now_ms();
    int32_t bits = run(data, false);
    double middle = now_ms();
    int32_t places = run(data, true);
    double end = now_ms();
    print_time(round, end - start);
    print_part("bits", round, middle - start);
    print_part("places", round, end - middle);
    RESULT(round, bits, places);
  }
  free(data);
}

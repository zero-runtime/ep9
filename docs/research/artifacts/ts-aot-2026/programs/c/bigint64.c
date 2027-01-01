#include "common.h"
#include <inttypes.h>
#define SIZE 2000000

static uint64_t fnv1a(const uint8_t *data, int64_t n) {
  uint64_t h = 0xcbf29ce484222325u;
  for (int64_t i = 0; i < n; i++) h = (h ^ data[i]) * 0x100000001b3u;
  return h;
}

static uint64_t splitmix(uint64_t state, int64_t turns) {
  uint64_t all = 0;
  for (int64_t i = 0; i < turns; i++) {
    state += 0x9e3779b97f4a7c15u;
    uint64_t z = state;
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9u;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebu;
    all ^= z ^ (z >> 31);
  }
  return all;
}

int main(void) {
  for (int round = 0; round < ROUNDS; round++) {
    uint8_t *data = must(malloc(SIZE));
    int32_t x = 29 + round;
    for (int i = 0; i < SIZE; i++) {
      x = next_random(x);
      data[i] = (uint8_t)(x >> 8);
    }
    double start = now_ms();
    uint64_t a = fnv1a(data, SIZE);
    double middle = now_ms();
    uint64_t b = splitmix((uint64_t)round, SIZE);
    double end = now_ms();
    print_time(round, end - start);
    print_part("fnv1a", round, middle - start);
    print_part("splitmix", round, end - middle);
    printf("result %d %" PRIu64 " %" PRIu64 "\n", round, a, b);
    free(data);
  }
}

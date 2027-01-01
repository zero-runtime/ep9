#include "common.h"
#include <inttypes.h>
#define SIZE 2000000

static uint64_t chained(uint64_t state, int64_t turns) {
  uint64_t all = 0;
  for (int64_t i = 0; i < turns; i++) {
    state = (state ^ all) + 0x9e3779b97f4a7c15u;
    uint64_t z = state;
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9u;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebu;
    all ^= z ^ (z >> 31);
  }
  return all;
}
static uint64_t wide(uint64_t seed, int64_t turns) {
  uint64_t x = seed + 0x9e3779b97f4a7c15u;
  for (int64_t i = 0; i < turns; i++) {
    unsigned __int128 p = (unsigned __int128)x * 0xbf58476d1ce4e5b9u;
    x = (uint64_t)(p >> 64) ^ (uint64_t)p ^ (uint64_t)i;
  }
  return x;
}
int main(void) {
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    uint64_t a = chained((uint64_t)round, SIZE);
    double middle = now_ms();
    uint64_t b = wide((uint64_t)round, SIZE);
    double end = now_ms();
    print_time(round, end - start);
    print_part("chained", round, middle - start);
    print_part("wide", round, end - middle);
    printf("result %d %" PRIu64 " %" PRIu64 "\n", round, a, b);
  }
}

#include "common.h"
#define WIDTH 600
#define HEIGHT 400
#define LIMIT 1000

static int steps(double cr, double ci) {
  double zr = 0, zi = 0;
  int n = 0;
  while (n < LIMIT) {
    double r2 = zr * zr, i2 = zi * zi;
    if (r2 + i2 > 4) break;
    zi = 2 * zr * zi + ci;
    zr = r2 - i2 + cr;
    n++;
  }
  return n;
}

static int32_t picture(double shift) {
  int32_t hash = 0;
  for (int y = 0; y < HEIGHT; y++) {
    double ci = (double)(y * 2) / HEIGHT - 1;
    for (int x = 0; x < WIDTH; x++) {
      double cr = (double)(x * 3) / WIDTH - 2 + shift;
      hash = mix(hash, 31, steps(cr, ci));
    }
  }
  return hash;
}

int main(void) {
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    int32_t result = picture(round * 0.001);
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, result);
  }
}

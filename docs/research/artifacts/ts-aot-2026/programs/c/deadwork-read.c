#include "common.h"
#define N 2000000
#define CALLS 20
typedef struct { double x, y; } Point;
static double *roots(int64_t n, double seed) {
  double *out = must(malloc((size_t)n * sizeof(double)));
  for (int64_t i = 0; i < n; i++) out[i] = sqrt((double)i * 1.5 + seed) * 0.5;
  return out;
}
static double sum_of(const double *a, int64_t n) {
  double sum = 0;
  for (int64_t i = 0; i < n; i++) sum += a[i];
  return sum;
}
static double points(int64_t n, double seed) {
  double sum = 0;
  for (int64_t i = 0; i < n; i++) {
    Point p = {(double)i + seed, (double)i * 0.5};
    Point q = {p.x * p.y, sqrt(p.x + 1) / (p.y + 1)};
    sum += q.x * 0.001 + q.y;
  }
  return sum;
}
int main(void) {
  int one = opaque_one();
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms(), result = 0;
    for (int call = 0; call < CALLS; call++) {
      double *a = roots(N + one + round, call);
      result += sum_of(a, N + one + round);
      free(a);
    }
    double middle = now_ms();
    for (int call = 0; call < CALLS; call++) result += points(N + one + round, call);
    double end = now_ms();
    print_time(round, end - start);
    print_part("array", round, middle - start);
    print_part("objects", round, end - middle);
    RESULT(round, result);
  }
}

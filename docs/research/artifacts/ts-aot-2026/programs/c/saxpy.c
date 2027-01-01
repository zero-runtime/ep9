#include "common.h"
#define N 2000
#define REPEATS 100000

// No "restrict": a JS compiler does not know either that the two arrays are different.
static void saxpy(double *a, const double *b, int64_t n, double k) {
  for (int64_t i = 0; i < n; i++) a[i] = a[i] * k + b[i];
}

static double run(double seed, double add_a, double add_b) {
  double *a = must(malloc(N * sizeof(double)));
  double *b = must(malloc(N * sizeof(double)));
  for (int i = 0; i < N; i++) {
    a[i] = i * 0.5 + seed + add_a;
    b[i] = 1 / (i + add_b);
  }
  for (int r = 0; r < REPEATS; r++) saxpy(a, b, N, 0.999);
  double sum = 0;
  for (int i = 0; i < N; i++) sum += a[i];
  free(a);
  free(b);
  return sum;
}

int main(void) {
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    double typed = run(round, 0, 1);
    double middle = now_ms();
    double array = run(round, 0.25, 1.5);
    double end = now_ms();
    print_time(round, end - start);
    print_part("f64", round, middle - start);
    print_part("array", round, end - middle);
    RESULT(round, typed, array);
  }
}

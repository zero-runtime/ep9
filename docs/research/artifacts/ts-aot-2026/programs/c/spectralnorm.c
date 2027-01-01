#include "common.h"
#define N 1000
#define TURNS 40

static inline double a(int64_t i, int64_t j) {
  return 1 / ((double)((i + j) * (i + j + 1)) / 2 + (double)i + 1);
}
static void mul_av(const double *v, double *out, int n) {
  for (int i = 0; i < n; i++) {
    double sum = 0;
    for (int j = 0; j < n; j++) sum += a(i, j) * v[j];
    out[i] = sum;
  }
}
static void mul_atv(const double *v, double *out, int n) {
  for (int i = 0; i < n; i++) {
    double sum = 0;
    for (int j = 0; j < n; j++) sum += a(j, i) * v[j];
    out[i] = sum;
  }
}

static double norm(int n) {
  double *u = must(malloc((size_t)n * 8)), *v = must(malloc((size_t)n * 8)), *t = must(malloc((size_t)n * 8));
  for (int i = 0; i < n; i++) u[i] = 1, v[i] = 0, t[i] = 0;
  for (int turn = 0; turn < TURNS; turn++) {
    mul_av(u, t, n);
    mul_atv(t, v, n);
    mul_av(v, t, n);
    mul_atv(t, u, n);
  }
  double vbv = 0, vv = 0;
  for (int i = 0; i < n; i++) {
    vbv += u[i] * v[i];
    vv += v[i] * v[i];
  }
  free(u);
  free(v);
  free(t);
  return sqrt(vbv / vv);
}

int main(void) {
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    double result = norm(N + round);
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, result);
  }
}

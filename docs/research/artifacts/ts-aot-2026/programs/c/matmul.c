#include "common.h"
#define N 300
#define REPEATS 2

static double **make_array(double seed, bool zero) {
  double **m = must(malloc(N * sizeof(double *)));
  for (int i = 0; i < N; i++) {
    m[i] = must(malloc(N * sizeof(double)));
    for (int j = 0; j < N; j++) m[i][j] = zero ? 0 : (i * 3 + j * 7 + seed) / 11 + 0.5;
  }
  return m;
}
static void free_array(double **m) {
  for (int i = 0; i < N; i++) free(m[i]);
  free(m);
}

static void mul_array(double **a, double **b, double **c) {
  for (int i = 0; i < N; i++) {
    double *row_a = a[i], *row_c = c[i];
    for (int j = 0; j < N; j++) {
      double sum = 0;
      for (int k = 0; k < N; k++) sum += row_a[k] * b[k][j];
      row_c[j] = sum;
    }
  }
}

static double *make_typed(double seed) {
  double *m = must(malloc(N * N * sizeof(double)));
  for (int i = 0; i < N; i++)
    for (int j = 0; j < N; j++) m[i * N + j] = (i * 3 + j * 7 + seed) / 11 + 0.5;
  return m;
}

static void mul_typed(const double *a, const double *b, double *c) {
  for (int i = 0; i < N; i++)
    for (int j = 0; j < N; j++) {
      double sum = 0;
      for (int k = 0; k < N; k++) sum += a[i * N + k] * b[k * N + j];
      c[i * N + j] = sum;
    }
}

static void mul_typed_row(const double *a, const double *b, double *c) {
  memset(c, 0, N * N * sizeof(double));
  for (int i = 0; i < N; i++)
    for (int k = 0; k < N; k++) {
      double x = a[i * N + k];
      for (int j = 0; j < N; j++) c[i * N + j] += x * b[k * N + j];
    }
}

static double run_array(double seed) {
  double **a = make_array(seed, false), **b = make_array(seed + 1, false), **c = make_array(0, true);
  double sum = 0;
  for (int r = 0; r < REPEATS; r++) {
    a[r][r] += 1;
    mul_array(a, b, c);
    for (int i = 0; i < N; i++) sum += c[i][(i * 7) % N];
  }
  free_array(a);
  free_array(b);
  free_array(c);
  return sum;
}

static double run_typed(double seed, bool by_row) {
  double *a = make_typed(seed), *b = make_typed(seed + 1);
  double *c = must(calloc(N * N, sizeof(double)));
  double sum = 0;
  for (int r = 0; r < REPEATS; r++) {
    a[r * N + r] += 1;
    if (by_row)
      mul_typed_row(a, b, c);
    else
      mul_typed(a, b, c);
    for (int i = 0; i < N; i++) sum += c[i * N + ((i * 7) % N)];
  }
  free(a);
  free(b);
  free(c);
  return sum;
}

int main(void) {
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    double array = run_array(round);
    double t1 = now_ms();
    double typed = run_typed(round, false);
    double t2 = now_ms();
    double typed_row = run_typed(round, true);
    double end = now_ms();
    print_time(round, end - start);
    print_part("array", round, t1 - start);
    print_part("f64", round, t2 - t1);
    print_part("f64row", round, end - t2);
    RESULT(round, array, typed, typed_row);
  }
}

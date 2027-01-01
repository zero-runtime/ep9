#include "common.h"
#define N 100000
#define TURNS 20
typedef double (*Fn)(double k, double x, int i);
typedef bool (*Test)(double k, double x, int i);
static double m0(double k, double x, int i) { (void)i; return x * 3 + k; }
static double m1(double k, double x, int i) { (void)k; return x - i; }
static double m2(double k, double x, int i) { (void)i; return x + k; }
static bool t0(double k, double x, int i) { (void)i; return fmod(x, 4) != fmod(k, 4); }
static bool t1(double k, double x, int i) { (void)i; return fmod(x, 5) != fmod(k, 5); }
static Fn MAPS[3] = {m0, m1, m2};
static Test TESTS[2] = {t0, t1};
static double chain(const double *in, int k, int pick) {
  Fn f = MAPS[(k + pick) % 3], g = MAPS[(k + pick + 1) % 3];
  Test t = TESTS[(k + pick) % 2];
  double *a = must(malloc(N * sizeof(double))), *b = must(malloc(N * sizeof(double)));
  for (int i = 0; i < N; i++) a[i] = f(k, in[i], i);
  int n = 0;
  for (int i = 0; i < N; i++) if (t(k, a[i], i)) b[n++] = a[i];
  double sum = 0;
  for (int i = 0; i < n; i++) a[i] = g(k, b[i], i);
  for (int i = 0; i < n; i++) sum += a[i];
  free(a);
  free(b);
  return sum;
}
int main(void) {
  int one = opaque_one();
  static double in[N];
  for (int round = 0; round < ROUNDS; round++) {
    int32_t x = 19 + round;
    for (int i = 0; i < N; i++) { x = next_random(x); in[i] = (x >> 8) % 1000000; }
    double start = now_ms(), r = 0;
    for (int turn = 0; turn < TURNS; turn++) r += chain(in, turn, one);
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, r);
  }
}

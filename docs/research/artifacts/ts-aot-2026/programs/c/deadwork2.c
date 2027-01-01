#include "common.h"
#define N 2000000
#define CALLS 20

typedef struct {
  double x, y;
} Point;

typedef struct {
  double *data;
  int64_t length;
} Array;

static Array roots(int64_t n, double seed) {
  Array out = {malloc((size_t)n * sizeof(double)), n};
  for (int64_t i = 0; i < n; i++) out.data[i] = sqrt((double)i * 1.5 + seed) * 0.5;
  return out;
}

static double points(int64_t n, double seed) {
  int64_t count = 0;
  for (int64_t i = 0; i < n; i++) {
    Point *p = malloc(sizeof(Point));
    *p = (Point){(double)i + seed, (double)i * 0.5};
    Point *q = malloc(sizeof(Point));
    *q = (Point){p->x * p->y, sqrt(p->x + 1) / (p->y + 1)};
    if (q->y * p->x > p->y + q->x) count++;
    free(p);
    free(q);
  }
  return (double)count;
}

int main(void) {
  int one = opaque_one();
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    double result = 0;
    for (int call = 0; call < CALLS; call++) {
      Array a = roots(N + one + round, call);
      double sum = 0;
      for (int64_t i = 0; i < a.length; i++) sum += a.data[i];
      result += sum;
      free(a.data);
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

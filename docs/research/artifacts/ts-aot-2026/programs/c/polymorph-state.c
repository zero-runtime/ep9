#include "common.h"
#define SHAPES 1200
#define TURNS 10000
#define PI 3.141592653589793

typedef struct Shape Shape;
typedef struct {
  double (*area)(Shape *);
  void (*grow)(Shape *, double);
} Methods;
struct Shape {
  const Methods *methods;
  double p, q, seen;
};

#define TICK do { s->seen += 1; if (fmod(s->seen, 64) == 0) s->methods->grow(s, 0.0625); } while (0)
static double square_area(Shape *s) { TICK; return s->p * s->p; }
static double rect_area(Shape *s) { TICK; return s->p * s->q; }
static double circle_area(Shape *s) { TICK; return PI * s->p * s->p; }
static double triangle_area(Shape *s) { TICK; return 0.5 * s->p * s->q; }
static double ellipse_area(Shape *s) { TICK; return PI * s->p * s->q; }
static double ring_area(Shape *s) { TICK; return PI * (s->p * s->p - s->q * s->q); }
static void grow_p(Shape *s, double k) { s->p += k; }
static void grow_half(Shape *s, double k) { s->p += k * 0.5; }
static void grow_q(Shape *s, double k) { s->q += k; }
static void grow_both(Shape *s, double k) {
  s->p += k;
  s->q += k;
}
static const Methods METHODS[6] = {
    {square_area, grow_p}, {rect_area, grow_p},       {circle_area, grow_half},
    {triangle_area, grow_q}, {ellipse_area, grow_both}, {ring_area, grow_p},
};

static Shape *make_shape(int kind, double size) {
  Shape *s = must(malloc(sizeof(Shape)));
  double p = kind == 5 ? size + 2 : size, q = 0;
  if (kind == 1) q = size * 0.5;
  if (kind == 3) q = size + 1.5;
  if (kind == 4) q = size + 0.5;
  if (kind == 5) q = size;
  *s = (Shape){&METHODS[kind], p, q, 0};
  return s;
}

static double run(int32_t seed) {
  Shape **shapes = must(malloc(SHAPES * sizeof(Shape *)));
  int32_t x = 23 + seed;
  for (int i = 0; i < SHAPES; i++) {
    x = next_random(x);
    shapes[i] = make_shape((x >> 8) % 6, (double)((x >> 12) % 100) / 8 + 1);
  }
  double sum = 0;
  for (int turn = 0; turn < TURNS; turn++) {
    for (int i = 0; i < SHAPES; i++) sum += shapes[i]->methods->area(shapes[i]);
    Shape *s = shapes[turn % SHAPES];
    s->methods->grow(s, 0.125);
  }
  for (int i = 0; i < SHAPES; i++) free(shapes[i]);
  free(shapes);
  return sum;
}

int main(void) {
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    double result = run(round);
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, result);
  }
}

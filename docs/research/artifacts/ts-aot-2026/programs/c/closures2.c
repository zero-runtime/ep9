#include "common.h"
#define N 100000
#define TURNS 20

typedef struct {
  int64_t *data;
  int64_t length;
} Array;
typedef struct {
  int32_t id, age, score;
} Person;

static Array array(int64_t n) { return (Array){must(malloc((size_t)(n ? n : 1) * sizeof(int64_t))), n}; }

// map, filter and reduce are functions that take a function, as in JS. The compiler may join them.
typedef int64_t (*Map)(const void *env, int64_t x, int64_t i);
static Array map(Array in, Map f, const void *env) {
  Array out = array(in.length);
  for (int64_t i = 0; i < in.length; i++) out.data[i] = f(env, in.data[i], i);
  return out;
}
static Array filter(Array in, Map f, const void *env) {
  Array out = array(in.length);
  int64_t n = 0;
  for (int64_t i = 0; i < in.length; i++)
    if (f(env, in.data[i], i)) out.data[n++] = in.data[i];
  out.length = n;
  return out;
}
static int64_t reduce(Array in, int64_t (*f)(int64_t, int64_t), int64_t start) {
  for (int64_t i = 0; i < in.length; i++) start = f(start, in.data[i]);
  return start;
}

static int64_t times3(const void *env, int64_t x, int64_t i) {
  (void)i;
  return x * 3 + *(const int64_t *)env;
}
static int64_t keep(const void *env, int64_t x, int64_t i) {
  (void)i;
  return x % 4 != *(const int64_t *)env % 4;
}
static int64_t minus_index(const void *env, int64_t x, int64_t i) {
  (void)env;
  return x - i;
}
static int64_t plus(int64_t a, int64_t b) { return a + b; }

static double chain(Array input, int64_t k) {
  Array a = map(input, times3, &k);
  Array b = filter(a, keep, &k);
  Array c = map(b, minus_index, NULL);
  double r = (double)reduce(c, plus, 0);
  free(a.data);
  free(b.data);
  free(c.data);
  return r;
}

typedef struct Closure Closure;
struct Closure {
  int64_t (*code)(const Closure *, int64_t);
  const Closure *inner;
  int64_t k;
};
static int64_t adder_code(const Closure *c, int64_t x) { return x + c->k; }
static int64_t twice_code(const Closure *c, int64_t x) { return c->inner->code(c->inner, c->inner->code(c->inner, x)); }

static double calls(Array input, int64_t k) {
  Closure add = {adder_code, NULL, k};
  Closure two = {twice_code, &add, 0};
  Closure f = {twice_code, &two, 0};
  int64_t sum = 0;
  for (int64_t i = 0; i < input.length; i++) sum += f.code(&f, input.data[i]);
  return (double)sum;
}

static int64_t pick0(const void *e, int64_t x, int64_t i) { (void)e; (void)i; return x * 3 + 1; }
static int64_t pick1(const void *e, int64_t x, int64_t i) { (void)e; (void)i; return x * 5 - 2; }
static int64_t pick2(const void *e, int64_t x, int64_t i) { (void)e; (void)i; return x + 7; }
static int64_t pick3(const void *e, int64_t x, int64_t i) { (void)e; (void)i; return 9 - x; }
static const Map PICK[4] = {pick0, pick1, pick2, pick3};
static int64_t not4(const void *env, int64_t x, int64_t i) { return (*(const Map *)env)(NULL, x, i) % 4 != 0; }
static double picked(Array input, int64_t k) {
  Map f = PICK[k % 4], g = PICK[(k >> 2) % 4];
  Array a = map(input, f, NULL);
  Array b = filter(a, not4, &g);
  Array c = map(b, g, NULL);
  double r = (double)reduce(c, plus, 0);
  free(a.data);
  free(b.data);
  free(c.data);
  return r;
}

int main(void) {
  for (int round = 0; round < ROUNDS; round++) {
    Array input = array(N);
    int32_t x = 19 + round;
    for (int i = 0; i < N; i++) {
      x = next_random(x);
      input.data[i] = (x >> 8) % 1000000;
    }
    double start = now_ms();
    double chained = 0, called = 0;
    for (int turn = 0; turn < TURNS; turn++) chained += chain(input, turn);
    double t1 = now_ms();
    for (int turn = 0; turn < TURNS; turn++) called += calls(input, turn);
    double t2 = now_ms();
    double sorted = 0;
    for (int turn = 0; turn < TURNS; turn++) sorted += picked(input, turn + round);
    double end = now_ms();
    print_time(round, end - start);
    print_part("chain", round, t1 - start);
    print_part("calls", round, t2 - t1);
    print_part("picked", round, end - t2);
    RESULT(round, chained, called, sorted);
    free(input.data);
  }
}

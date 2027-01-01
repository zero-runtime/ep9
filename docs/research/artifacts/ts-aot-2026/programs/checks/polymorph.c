// Six classes at one call site. Bodies are in the loop in every form.
// FORM 5 "trust": a class number in the object, a switch, bare doubles, no check (what a closed world allows).
// FORM 3 "unit":  the shape id against 6 words of the unit (code made ahead of time cannot know the ids), one fuse word per loop
//                 entry for the methods on the prototypes, fields are tagged doubles by a fact, poll.
// FORM 2 "guess": as "unit", and each field has the test int32 or double.
// FORM 4 "class": a class number in the object head (a byte that is free for the unit's own classes), then as "unit".
// FORM 6: as "trust" but tagged doubles. FORM 7: as "unit" with bare doubles.
// FORM 1 "slow":  as "guess", but a failed check calls the generic form and joins, and the fuse is tested at each call.
#include "ep9.h"
#define SHAPES 1200
#define TURNS 10000
#define PI 3.141592653589793
#define P 0
#define Q 1
typedef Obj O;
#if FORM == 2
static inline double number(V v) {
  if (LIKELY(v - OFF < TAG - OFF)) return from(v - OFF);
  if (v >= TAG) return (double)(int32_t)v;
  leave(0, 0, 0, 0);
}
#elif FORM == 1
static inline double number(V v) { return LIKELY(v - OFF < TAG - OFF) ? from(v - OFF) : number_slow(v); }
#endif
#if FORM == 5 || FORM == 7
#define GET(o, k) from((o)->f[k])
#define PUT(o, k, d) ((o)->f[k] = bits(d))
#elif FORM == 1 || FORM == 2
#define GET(o, k) number((o)->f[k])
#define PUT(o, k, d) ((o)->f[k] = box(d))
#else
#define GET(o, k) from((o)->f[k] - OFF)
#define PUT(o, k, d) ((o)->f[k] = box(d))
#endif

static inline double body_of(int kind, const O *s) {
  switch (kind) {
    case 0: return GET(s, P) * GET(s, P);
    case 1: return GET(s, P) * GET(s, Q);
    case 2: return PI * GET(s, P) * GET(s, P);
    case 3: return 0.5 * GET(s, P) * GET(s, Q);
    case 4: return PI * GET(s, P) * GET(s, Q);
    default: return PI * (GET(s, P) * GET(s, P) - GET(s, Q) * GET(s, Q));
  }
}
COLD static double call_slow(const O *s) { exits++; __asm__ volatile("" ::: "memory"); return body_of(s->w.kind, s); }

static inline double area(const O *s, const Rw *u) {
#if FORM == 5 || FORM == 6
  switch (s->w.kind) { case 0: return body_of(0, s); case 1: return body_of(1, s); case 2: return body_of(2, s);
    case 3: return body_of(3, s); case 4: return body_of(4, s); case 5: return body_of(5, s); default: __builtin_unreachable(); }
#elif FORM == 4
  switch (s->w.kind) { case 0: return body_of(0, s); case 1: return body_of(1, s); case 2: return body_of(2, s);
    case 3: return body_of(3, s); case 4: return body_of(4, s); case 5: return body_of(5, s); default: leave(s, u, 0, 0); }
#else
  uint32_t id = s->w.shape;
#if FORM == 1
  if (!LIKELY(u->fuse == 1)) return call_slow(s);
#endif
  if (id == u->shape[0]) return body_of(0, s);
  if (id == u->shape[1]) return body_of(1, s);
  if (id == u->shape[2]) return body_of(2, s);
  if (id == u->shape[3]) return body_of(3, s);
  if (id == u->shape[4]) return body_of(4, s);
  if (id == u->shape[5]) return body_of(5, s);
#if FORM == 1
  return call_slow(s);
#else
  leave(s, u, 0, 0);
#endif
#endif
}

static void grow(O *s, double k) {
  switch (s->w.kind) {
    case 0: case 1: case 5: PUT(s, P, GET(s, P) + k); break;
    case 2: PUT(s, P, GET(s, P) + k * 0.5); break;
    case 3: PUT(s, Q, GET(s, Q) + k); break;
    default: PUT(s, P, GET(s, P) + k); PUT(s, Q, GET(s, Q) + k);
  }
}

static V make_shape(int kind, double size) {
  O *s = must(malloc(sizeof(O) + 16));
  double p = kind == 5 ? size + 2 : size, q = 0;
  if (kind == 1) q = size * 0.5;
  if (kind == 3) q = size + 1.5;
  if (kind == 4) q = size + 0.5;
  if (kind == 5) q = size;
  s->w.shape = cells.shape[kind];
  s->w.kind = (uint8_t)kind;
  PUT(s, P, p);
  PUT(s, Q, q);
  return (V)s;
}

__attribute__((noinline)) static double turn_of(const Arr *list, double sum, Rw *u) {
#if FORM != 5 && FORM != 6
  if (!LIKELY(list->w.shape == u->arr_shape) || !LIKELY(u->fuse == 1)) leave(list, u, 0, 0);
#endif
  int64_t n = (int32_t)list->length;
  const Elems *e = (const Elems *)list->elements;
  for (int64_t i = 0; i < n; i++) {
#if FORM != 5 && FORM != 6
    poll(u);
#endif
    V v = e->e[i];
#if FORM != 5 && FORM != 6
    if (!LIKELY(is_cell(v))) leave(list, u, i, n);
#endif
    sum += area((const O *)v, u);
  }
  return sum;
}

static double run(int32_t seed, Rw *u) {
  Elems *e = must(malloc(sizeof(Elems) + SHAPES * 8));
  Arr list = {.elements = (V)e, .length = TAG | SHAPES};
  list.w.shape = u->arr_shape;
  int32_t x = 23 + seed;
  for (int i = 0; i < SHAPES; i++) {
    x = next_random(x);
    e->e[i] = make_shape((x >> 8) % 6, (double)((x >> 12) % 100) / 8 + 1);
  }
  double sum = 0;
  for (int turn = 0; turn < TURNS; turn++) {
    sum = turn_of(&list, sum, u);
    grow((O *)e->e[turn % SHAPES], 0.125);
  }
  for (int i = 0; i < SHAPES; i++) free((void *)e->e[i]);
  free(e);
  return sum;
}

int main(void) {
  Rw *u = &cells;
  int one = opaque_one();
  int ids[6] = {907, 13, 411, 77, 1200, 505};  // ids of a run: no order
  for (int i = 0; i < 6; i++) u->shape[i] = (uint32_t)(ids[i] + one);
  u->arr_shape = 50 + one;
  u->fuse = one;
  u->budget = 1 << 30;
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    double result = run(round, u);
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, result);
  }
}

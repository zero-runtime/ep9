// FORM 1 "slow": each access has its own check, a failed check calls the generic form and joins (the jitless row of H32).
// FORM 2 "guess": one shape check per loaded object, the field fact says "a number" (int32 or double), a failed check leaves for good.
// FORM 3 "fact":  the same, and every writer stores a double, so a load needs no test of the number.
// FORM 4 "raw":   the same with bare doubles in the object.
// FORM 5 "trust": tagged doubles, no check and no poll.
// FORM 6: as 3, but 2^49 is added and taken off in the vector registers (no way through a general register).
// FORM 7: as 5, with the same change.
// FORM 8: bare doubles, but each access has its own check, a failed check calls the generic form and joins (1 with the data form of 4).
#include "ep9.h"
#define STEPS 1000000
static const double PI = 3.141592653589793;
#define SOLAR_MASS (4 * PI * PI)
#define DAYS_PER_YEAR 365.24
// Named members and not an array: a compiler of JS knows that two different fields never overlap, and C knows it only this way.
typedef struct { Word0 w; V slots; V elements; double X, Y, Z, VX, VY, VZ, MASS; } RawBody;
typedef struct { Word0 w; V slots; V elements; V X, Y, Z, VX, VY, VZ, MASS; } TagBody;
#if FORM == 6 || FORM == 7
typedef TagBody O;
#ifdef __aarch64__
#include <arm_neon.h>
static inline double take(V v) { return vget_lane_f64(vreinterpret_f64_u64(vsub_u64(vcreate_u64(v), vdup_n_u64(OFF))), 0); }
static inline V give(double d) { return vget_lane_u64(vadd_u64(vreinterpret_u64_f64(vdup_n_f64(d)), vdup_n_u64(OFF)), 0); }
#else
#include <immintrin.h>
static inline double take(V v) { return _mm_cvtsd_f64(_mm_castsi128_pd(_mm_sub_epi64(_mm_cvtsi64_si128((long long)v), _mm_set1_epi64x((long long)OFF)))); }
static inline V give(double d) { return (V)_mm_cvtsi128_si64(_mm_add_epi64(_mm_castpd_si128(_mm_set_sd(d)), _mm_set1_epi64x((long long)OFF))); }
#endif
#define PUT(o, k, d) ((o)->k = give(d))
#define GET(o, k) take((o)->k)
#elif FORM == 8
typedef RawBody O;
COLD static double raw_slow(const double *p) { exits++; __asm__ volatile("" ::: "memory"); return *p; }
COLD static void raw_put(double *p, double d) { exits++; __asm__ volatile("" ::: "memory"); *p = d; }
#define PUT(o, k, d) do { double d_ = (d); if (LIKELY((o)->w.shape == u->shape[0])) (o)->k = d_; else raw_put(&(o)->k, d_); } while (0)
#define GET(o, k) (LIKELY((o)->w.shape == u->shape[0]) ? (o)->k : raw_slow(&(o)->k))
#elif FORM == 4
typedef RawBody O;
#define PUT(o, k, d) ((o)->k = (d))
#define GET(o, k) ((o)->k)
#elif FORM == 1
typedef TagBody O;
static inline double number(V v) { return LIKELY(v - OFF < TAG - OFF) ? from(v - OFF) : number_slow(v); }
COLD static V tag_slow(const V *p) { exits++; __asm__ volatile("" ::: "memory"); return *p; }
COLD static void tag_put(V *p, V v) { exits++; __asm__ volatile("" ::: "memory"); *p = v; }
#define PUT(o, k, d) do { V v_ = box(d); if (LIKELY((o)->w.shape == u->shape[0])) (o)->k = v_; else tag_put(&(o)->k, v_); } while (0)
#define GET(o, k) number(LIKELY((o)->w.shape == u->shape[0]) ? (o)->k : tag_slow(&(o)->k))
#elif FORM == 2
typedef TagBody O;
static inline double number(V v) {
  if (LIKELY(v - OFF < TAG - OFF)) return from(v - OFF);
  if (v >= TAG) return (double)(int32_t)v;
  leave(0, 0, 0, 0);
}
#define PUT(o, k, d) ((o)->k = box(d))
#define GET(o, k) number((o)->k)
#else
typedef TagBody O;
#define PUT(o, k, d) ((o)->k = box(d))
#define GET(o, k) from((o)->k - OFF)
#endif

static V body(double x, double y, double z, double vx, double vy, double vz, double mass) {
  O *b = must(malloc(sizeof(O)));
  const Rw *u = &cells;
  b->w.shape = cells.shape[0];
  PUT(b, X, x); PUT(b, Y, y); PUT(b, Z, z);
  PUT(b, VX, vx * DAYS_PER_YEAR); PUT(b, VY, vy * DAYS_PER_YEAR); PUT(b, VZ, vz * DAYS_PER_YEAR); PUT(b, MASS, mass * SOLAR_MASS);
  (void)u;
  return (V)b;
}

#if FORM == 5 || FORM == 7
static inline O *item(const Elems *e, int64_t i, int64_t n, const Rw *u) { return (O *)e->e[i]; }
#define POLL(u)
#elif FORM == 1 || FORM == 8
// The element load: a cell, and in range. The shape is checked at each access.
COLD static V item_slow(const Elems *e, int64_t i) { exits++; __asm__ volatile("" ::: "memory"); return e->e[i]; }
static inline O *item(const Elems *e, int64_t i, int64_t n, const Rw *u) {
  V v = LIKELY((uint64_t)i < (uint64_t)n) ? e->e[i] : item_slow(e, i);
  if (!LIKELY(is_cell(v))) leave(e, u, i, n);
  return (O *)v;
}
#define POLL(u) poll(u)
#else
static inline O *item(const Elems *e, int64_t i, int64_t n, const Rw *u) {
  if (!LIKELY((uint64_t)i < (uint64_t)n)) leave(e, u, i, n);
  V v = e->e[i];
  if (!LIKELY(is_cell(v))) leave(e, u, i, n);
  O *o = (O *)v;
  if (!LIKELY(o->w.shape == u->shape[0])) leave(e, u, i, n);
  return o;
}
#define POLL(u) poll(u)
#endif

__attribute__((noinline)) static void advance(const Arr *list, double dt, Rw *u) {
#if FORM != 5 && FORM != 7
  if (!LIKELY(list->w.shape == u->arr_shape)) leave(list, u, 0, 0);
#endif
  int64_t n = (int32_t)list->length;
  const Elems *e = (const Elems *)list->elements;
  for (int64_t i = 0; i < n; i++) {
    POLL(u);
    O *a = item(e, i, n, u);
    for (int64_t j = i + 1; j < n; j++) {
      POLL(u);
      O *b = item(e, j, n, u);
      double dx = GET(a, X) - GET(b, X), dy = GET(a, Y) - GET(b, Y), dz = GET(a, Z) - GET(b, Z);
      double d2 = dx * dx + dy * dy + dz * dz;
      double mag = dt / (d2 * sqrt(d2));
      PUT(a, VX, GET(a, VX) - dx * GET(b, MASS) * mag);
      PUT(a, VY, GET(a, VY) - dy * GET(b, MASS) * mag);
      PUT(a, VZ, GET(a, VZ) - dz * GET(b, MASS) * mag);
      PUT(b, VX, GET(b, VX) + dx * GET(a, MASS) * mag);
      PUT(b, VY, GET(b, VY) + dy * GET(a, MASS) * mag);
      PUT(b, VZ, GET(b, VZ) + dz * GET(a, MASS) * mag);
    }
  }
  for (int64_t i = 0; i < n; i++) {
    POLL(u);
    O *b = item(e, i, n, u);
    PUT(b, X, GET(b, X) + dt * GET(b, VX));
    PUT(b, Y, GET(b, Y) + dt * GET(b, VY));
    PUT(b, Z, GET(b, Z) + dt * GET(b, VZ));
  }
}

static double energy(const Arr *list, Rw *u) {
  double e = 0;
  int64_t n = (int32_t)list->length;
  const Elems *el = (const Elems *)list->elements;
  for (int64_t i = 0; i < n; i++) {
    O *a = (O *)el->e[i];
    e += 0.5 * GET(a, MASS) * (GET(a, VX) * GET(a, VX) + GET(a, VY) * GET(a, VY) + GET(a, VZ) * GET(a, VZ));
    for (int64_t j = i + 1; j < n; j++) {
      O *b = (O *)el->e[j];
      double dx = GET(a, X) - GET(b, X), dy = GET(a, Y) - GET(b, Y), dz = GET(a, Z) - GET(b, Z);
      e -= (GET(a, MASS) * GET(b, MASS)) / sqrt(dx * dx + dy * dy + dz * dz);
    }
  }
  return e;
}

int main(void) {
  Rw *u = &cells;
  int one = opaque_one();
  u->shape[0] = 40 + one;
  u->arr_shape = 50 + one;
  u->budget = 1 << 30;
  int n = 4 + one;
  Elems *e = must(malloc(sizeof(Elems) + 5 * 8));
  Arr *list = must(malloc(sizeof(Arr)));
  list->w.shape = u->arr_shape;
  list->elements = (V)e;
  list->length = TAG | (uint32_t)n;
  e->e[0] = body(0, 0, 0, 0, 0, 0, 1);
  e->e[1] = body(4.84143144246472090, -1.16032004402742839, -0.103622044471123109, 0.00166007664274403694,
                 0.00769901118419740425, -0.0000690460016972063023, 0.000954791938424326609);
  e->e[2] = body(8.34336671824457987, 4.12479856412430479, -0.403523417114321381, -0.00276742510726411831,
                 0.00499852801234917238, 0.0000230417297573763929, 0.000285885980666130812);
  e->e[3] = body(12.8943695621391310, -15.1111514016986312, -0.223307578892655734, 0.00296460137564761618,
                 0.00237847173959480950, -0.0000296589568540237556, 0.0000436624404335156298);
  e->e[4] = body(15.3796971148509165, -25.9193146099879641, 0.179258772950371181, 0.00268067772490389322,
                 0.00162824170038242295, -0.0000951592254519715870, 0.0000515138902046611451);
  double px = 0, py = 0, pz = 0;
  for (int i = 0; i < n; i++) { O *b = (O *)e->e[i]; px += GET(b, VX) * GET(b, MASS); py += GET(b, VY) * GET(b, MASS); pz += GET(b, VZ) * GET(b, MASS); }
  O *sun = (O *)e->e[0];
  PUT(sun, VX, -px / SOLAR_MASS); PUT(sun, VY, -py / SOLAR_MASS); PUT(sun, VZ, -pz / SOLAR_MASS);
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    for (int i = 0; i < STEPS; i++) advance(list, 0.01, u);
    double result = energy(list, u);
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, result);
  }
}

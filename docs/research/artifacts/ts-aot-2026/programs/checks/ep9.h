// The data form of ep9 in C: tagged words (H06), object heads with a shape id (H17), element cells (H18).
#ifndef EP9_H
#define EP9_H
#include "../c/common.h"
#include <unistd.h>
typedef uint64_t V;
#define OFF (1ULL << 49)
#define TAG 0xFFFE000000000000ULL
#define NOTCELL 0xFFFE000000000002ULL
#define HOLE 0x22ULL
#define LIKELY(x) __builtin_expect(!!(x), 1)
#define COLD __attribute__((cold, noinline, preserve_most))
typedef struct { uint32_t shape; uint8_t gc, kind; uint16_t flags; } Word0;
typedef struct { Word0 w; V slots; V elements; V f[]; } Obj;        // fields as tagged words
typedef struct { Word0 w; V slots; V elements; double f[]; } RawObj; // fields as bare doubles
typedef struct { Word0 w; V slots; V elements; V length; } Arr;
typedef struct { Word0 w; uint64_t capacity; V e[]; } Elems;
typedef struct { Word0 w; uint64_t capacity; double e[]; } DElems;
// What a unit has in its own data: shape ids that are known only at run time, one fuse word, the budget of the polls.
typedef struct { uint32_t shape[8]; uint32_t arr_shape, darr_shape, fuse; int32_t budget; } Rw;
static Rw cells;
static volatile int exits;

static inline double from(uint64_t b) { double d; memcpy(&d, &b, 8); return d; }
static inline uint64_t bits(double d) { uint64_t b; memcpy(&b, &d, 8); return b; }

// A failed check that never comes back (deopt, or a jump to another copy of the loop). The arguments stand for the state that must live.
_Noreturn COLD static void leave(const void *a, const void *b, int64_t i, int64_t j) {
  fprintf(stderr, "a check failed %p %p %lld %lld\n", a, b, (long long)i, (long long)j);
  _exit(3);
}
// The generic load of the "slow path and join" form: it can run any code, so nothing is known after it.
COLD static V load_slow(const Obj *o, int k) {
  exits++;
  __asm__ volatile("" ::: "memory");
  return o->f[k];
}
COLD static void store_slow(Obj *o, int k, V v) {
  exits++;
  __asm__ volatile("" ::: "memory");
  o->f[k] = v;
}
COLD static double number_slow(V v) {
  exits++;
  __asm__ volatile("" ::: "memory");
  return (double)(int32_t)v;
}
COLD static void poll_slow(Rw *u) {
  __asm__ volatile("" ::: "memory");
  u->budget = 1 << 30;
}
// The poll of a loop: a budget in memory, as T1 and T2 do it today.
static inline void poll(Rw *u) {
  if (!LIKELY(--u->budget > 0)) poll_slow(u);
}
static inline V box(double d) { return bits(d) + OFF; }
static inline bool is_cell(V v) { return (v & NOTCELL) == 0; }
#endif

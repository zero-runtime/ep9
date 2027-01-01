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

// A stable merge sort with a comparison function: insertion sort for short runs, then merges.
#define SORT(name, T)                                                       \
  static void name(T *a, int64_t n, double (*compare)(const T *, const T *)) { \
    T *b = must(malloc((size_t)n * sizeof(T)));                             \
    for (int64_t s = 0; s < n; s += 16) {                                   \
      int64_t e = s + 16 < n ? s + 16 : n;                                  \
      for (int64_t i = s + 1; i < e; i++) {                                 \
        T v = a[i];                                                         \
        int64_t j = i;                                                      \
        for (; j > s && compare(&a[j - 1], &v) > 0; j--) a[j] = a[j - 1];   \
        a[j] = v;                                                           \
      }                                                                     \
    }                                                                       \
    T *from = a, *to = b;                                                   \
    for (int64_t w = 16; w < n; w *= 2) {                                   \
      for (int64_t s = 0; s < n; s += 2 * w) {                              \
        int64_t m = s + w < n ? s + w : n, e = s + 2 * w < n ? s + 2 * w : n; \
        int64_t i = s, j = m, k = s;                                        \
        while (i < m && j < e) to[k++] = compare(&from[i], &from[j]) <= 0 ? from[i++] : from[j++]; \
        while (i < m) to[k++] = from[i++];                                  \
        while (j < e) to[k++] = from[j++];                                  \
      }                                                                     \
      T *t = from;                                                          \
      from = to;                                                            \
      to = t;                                                               \
    }                                                                       \
    if (from != a) memcpy(a, from, (size_t)n * sizeof(T));                  \
    free(b);                                                                \
  }
typedef Person *PersonRef;
SORT(sort_numbers_by, int64_t)
SORT(sort_people_by, PersonRef)

static double by_value(const int64_t *a, const int64_t *b) { return (double)(*a - *b); }
static double by_age(const PersonRef *a, const PersonRef *b) {
  return (*a)->age != (*b)->age ? (*a)->age - (*b)->age : (*b)->score - (*a)->score;
}

static int32_t sort_numbers(Array input) {
  Array copy = array(input.length);
  memcpy(copy.data, input.data, (size_t)input.length * sizeof(int64_t));
  sort_numbers_by(copy.data, copy.length, by_value);
  int32_t hash = 0;
  for (int64_t i = 0; i < copy.length; i += 97) hash = mix(hash, 31, (int32_t)copy.data[i]);
  free(copy.data);
  return hash;
}

static int32_t sort_people(Array input) {
  PersonRef *people = must(malloc((size_t)input.length * sizeof(PersonRef)));
  for (int64_t i = 0; i < input.length; i++) {
    people[i] = must(malloc(sizeof(Person)));
    *people[i] = (Person){(int32_t)i, (int32_t)(input.data[i] % 90), (int32_t)(input.data[i] % 1000)};
  }
  sort_people_by(people, input.length, by_age);
  int32_t hash = 0;
  for (int64_t i = 0; i < input.length; i += 97) hash = mix(hash, 31, people[i]->id);
  for (int64_t i = 0; i < input.length; i++) free(people[i]);
  free(people);
  return hash;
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
    double sorted = (double)sort_numbers(input) * 3 + sort_people(input);
    double end = now_ms();
    print_time(round, end - start);
    print_part("chain", round, t1 - start);
    print_part("calls", round, t2 - t1);
    print_part("sort", round, end - t2);
    RESULT(round, chained, called, sorted);
    free(input.data);
  }
}

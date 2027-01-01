#include "common.h"
#define STRING_STEPS 400000
#define NUMBER_STEPS 1000000

// A hash table that keeps the order of insertion, as Map and Set do.
// A key is a number, or a text (then `text` is set and `number` is its hash).
typedef struct {
  char *text;
  int32_t length;
  uint32_t number;
  int32_t value;
  bool live;
} Entry;
typedef struct {
  Entry *entries;
  int32_t *slots;  // index of the entry + 1, or 0
  int32_t used, live, room;
  uint32_t mask;
} Table;

static inline uint32_t spread(uint32_t h) {
  h ^= h >> 16;
  h *= 0x45d9f3bu;
  return h ^ (h >> 16);
}

static void place(Table *t, int32_t index) {
  uint32_t s = spread(t->entries[index].number) & t->mask;
  while (t->slots[s]) s = (s + 1) & t->mask;
  t->slots[s] = index + 1;
}

static void grow(Table *t) {
  // Drop the dead entries first; double the room if most entries are alive.
  int32_t room = t->room;
  if (t->live * 2 >= room) room = room ? room * 2 : 16;
  Entry *entries = must(malloc((size_t)room * sizeof(Entry)));
  int32_t n = 0;
  for (int32_t i = 0; i < t->used; i++)
    if (t->entries[i].live) entries[n++] = t->entries[i];
  free(t->entries);
  free(t->slots);
  t->entries = entries;
  t->used = n;
  t->room = room;
  t->mask = (uint32_t)room * 2 - 1;
  t->slots = must(calloc((size_t)room * 2, sizeof(int32_t)));
  for (int32_t i = 0; i < n; i++) place(t, i);
}

static Entry *find(Table *t, const char *text, int32_t length, uint32_t number) {
  if (!t->room) return NULL;
  uint32_t s = spread(number) & t->mask;
  for (int32_t i; (i = t->slots[s]); s = (s + 1) & t->mask) {
    Entry *e = &t->entries[i - 1];
    if (e->number == number && e->live && (!text || (e->length == length && !memcmp(e->text, text, (size_t)length))))
      return e;
  }
  return NULL;
}

static void insert(Table *t, char *text, int32_t length, uint32_t number, int32_t value) {
  if (t->used == t->room) grow(t);
  t->entries[t->used] = (Entry){text, length, number, value, true};
  place(t, t->used++);
  t->live++;
}

static void drop(Table *t) {
  for (int32_t i = 0; i < t->used; i++) free(t->entries[i].text);
  free(t->entries);
  free(t->slots);
}

static uint32_t hash_bytes(const char *s, int32_t n) {
  uint32_t h = 2166136261u;
  for (int32_t i = 0; i < n; i++) h = (h ^ (uint8_t)s[i]) * 16777619u;
  return h;
}

// prefix + number as text; returns the length.
static int32_t make_key(char *out, const char *prefix, int32_t prefix_length, int32_t n) {
  memcpy(out, prefix, (size_t)prefix_length);
  char b[12];
  int k = 0;
  do b[k++] = (char)('0' + n % 10);
  while (n /= 10);
  for (int i = 0; i < k; i++) out[prefix_length + i] = b[k - 1 - i];
  return prefix_length + k;
}
static char *copy(const char *s, int32_t n) { return memcpy(must(malloc((size_t)n)), s, (size_t)n); }

static int32_t count_strings(int32_t seed) {
  Table t = {0};
  int32_t x = 11 + seed;
  for (int i = 0; i < STRING_STEPS; i++) {
    x = next_random(x);
    char key[32];
    int32_t n = make_key(key, "user:", 5, (x >> 8) % 20000);
    uint32_t h = hash_bytes(key, n);
    Entry *e = find(&t, key, n, h);
    if (e)
      e->value++;
    else
      insert(&t, copy(key, n), n, h, 1);
  }
  int32_t hash = t.live;
  for (int32_t i = 0; i < t.used; i++) hash = mix(hash, 31, t.entries[i].length * 7 + t.entries[i].value);
  drop(&t);
  return hash;
}

static int32_t count_numbers(int32_t seed) {
  Table t = {0};
  int32_t x = 13 + seed;
  for (int i = 0; i < NUMBER_STEPS; i++) {
    x = next_random(x);
    uint32_t key = (uint32_t)((x >> 8) % 50000);
    Entry *e = find(&t, NULL, 0, key);
    if (e)
      e->value += i & 15;
    else
      insert(&t, NULL, 0, key, i & 15);
  }
  int32_t hash = t.live;
  for (int32_t i = 0; i < t.used; i++) hash = mix(hash, 31, (int32_t)t.entries[i].number + t.entries[i].value);
  drop(&t);
  return hash;
}

static int32_t use_sets(int32_t seed) {
  Table seen = {0}, names = {0};
  int32_t x = 17 + seed, hits = 0;
  for (int i = 0; i < NUMBER_STEPS; i++) {
    x = next_random(x);
    int32_t key = (x >> 8) % 100000;
    Entry *e = find(&seen, NULL, 0, (uint32_t)key);
    if (e) {
      hits++;
      if (i % 8 == 0) {
        e->live = false;
        seen.live--;
      }
    } else {
      insert(&seen, NULL, 0, (uint32_t)key, 0);
    }
    if (i % 8 == 0) {
      char name[32];
      int32_t n = make_key(name, "n", 1, key % 5000);
      uint32_t h = hash_bytes(name, n);
      if (!find(&names, name, n, h)) insert(&names, copy(name, n), n, h, 0);
    }
  }
  int32_t hash = hits;
  for (int32_t i = 0; i < seen.used; i++)
    if (seen.entries[i].live) hash = mix(hash, 31, (int32_t)seen.entries[i].number);
  for (int32_t i = 0; i < names.used; i++) hash = mix(hash, 31, names.entries[i].length);
  drop(&seen);
  drop(&names);
  return hash;
}

int main(void) {
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    int32_t a = count_strings(round);
    double t1 = now_ms();
    int32_t b = count_numbers(round);
    double t2 = now_ms();
    int32_t c = use_sets(round);
    double end = now_ms();
    print_time(round, end - start);
    print_part("mapstring", round, t1 - start);
    print_part("mapnumber", round, t2 - t1);
    print_part("set", round, end - t2);
    RESULT(round, a, b, c);
  }
}

#include "common.h"
#define WORDS 200000
#define TEXTS 5
#define LIST_LENGTH 30

typedef struct {
  char *data;
  int64_t length, room;
} Text;
typedef struct {
  const char *data;
  int64_t length;
} Slice;

static void append(Text *t, const char *data, int64_t length) {
  if (t->length + length > t->room) {
    t->room = (t->length + length) * 2 + 64;
    t->data = must(realloc(t->data, (size_t)t->room));
  }
  memcpy(t->data + t->length, data, (size_t)length);
  t->length += length;
}

static const char *const WORD[LIST_LENGTH] = {
    "the",    "river", "runs",  "past", "a",     "small", "house",   "where", "nobody",  "lives",
    "in",     "winter", "but",  "every", "summer", "children", "come", "to",   "swim",    "and",
    "their",  "voices", "carry", "over", "water", "until", "evening", "falls", "quietly", "again",
};
static Slice list[LIST_LENGTH];

static int32_t hash_text(const Text *t) {
  int32_t h = 0;
  for (int64_t i = 0; i < t->length; i++) h = mix(h, 31, (uint8_t)t->data[i]);
  return h;
}

static Text build(int32_t seed) {
  Text t = {0};
  int32_t x = 7 + seed;
  for (int i = 0; i < WORDS; i++) {
    x = next_random(x);
    Slice w = list[(x >> 8) % LIST_LENGTH];
    append(&t, w.data, w.length);
    if (i % 16 == 15) {
      char b[16], *p = b + sizeof b;
      int n = i;
      do *--p = (char)('0' + n % 10);
      while (n /= 10);
      *--p = ' ';
      append(&t, p, b + sizeof b - p);
    }
    append(&t, " ", 1);
  }
  return t;
}

// The words are slices of the text, not copies.
static Text split_join(const Text *t) {
  int64_t count = 0, room = 0;
  Slice *kept = NULL;
  const char *at = t->data, *end = t->data + t->length;
  for (;;) {
    const char *space = memchr(at, ' ', (size_t)(end - at));
    int64_t length = (space ? space : end) - at;
    if (length > 3) {
      if (count == room) {
        room = room * 2 + 16;
        kept = must(realloc(kept, (size_t)room * sizeof(Slice)));
      }
      kept[count++] = (Slice){at, length};
    }
    if (!space) break;
    at = space + 1;
  }
  Text out = {0};
  for (int64_t i = 0; i < count; i++) {
    if (i) append(&out, "-", 1);
    append(&out, kept[i].data, kept[i].length);
  }
  free(kept);
  return out;
}

// The first byte with memchr, then the rest: what V8 does for short texts. memmem is slow on some systems.
static const char *find(const char *at, const char *end, const char *needle, int64_t length) {
  const char *last = end - length;
  while (at <= last && (at = memchr(at, needle[0], (size_t)(last - at + 1)))) {
    if (!memcmp(at + 1, needle + 1, (size_t)length - 1)) return at;
    at++;
  }
  return NULL;
}

static int32_t count_of(const Text *t, Slice needle) {
  int32_t count = 0;
  const char *at = t->data, *end = t->data + t->length;
  while ((at = find(at, end, needle.data, needle.length))) {
    count++;
    at++;
  }
  return count;
}

static int32_t search(const Text *t) {
  int32_t total = 0;
  for (int i = 0; i < LIST_LENGTH; i++) total = mix(total, 3, count_of(t, list[i]));
  return total;
}

static Text replace(Text t, const char *from, const char *to, bool all) {
  int64_t from_length = (int64_t)strlen(from), to_length = (int64_t)strlen(to);
  Text out = {0};
  const char *at = t.data, *end = t.data + t.length, *hit;
  while ((hit = find(at, end, from, from_length))) {
    append(&out, at, hit - at);
    append(&out, to, to_length);
    at = hit + from_length;
    if (!all) break;
  }
  append(&out, at, end - at);
  return out;
}

static int32_t replaced_hash(Text t) {
  Text a = replace(t, "river", "lake", true);
  Text b = replace(a, "the", "one", true);
  Text c = replace(b, "children", "people from the town", true);
  Text d = replace(c, "winter", "spring", false);
  int32_t h = hash_text(&d);
  free(a.data);
  free(b.data);
  free(c.data);
  free(d.data);
  return h;
}

int main(void) {
  for (int i = 0; i < LIST_LENGTH; i++) list[i] = (Slice){WORD[i], (int64_t)strlen(WORD[i])};
  for (int round = 0; round < ROUNDS; round++) {
    Text texts[TEXTS];
    double start = now_ms();
    int32_t built = 0, joined = 0, found = 0, replaced = 0;
    for (int i = 0; i < TEXTS; i++) {
      texts[i] = build(round * 5 + i);
      built = mix(built, 7, hash_text(&texts[i]));
    }
    double t1 = now_ms();
    for (int i = 0; i < TEXTS; i++) {
      Text j = split_join(&texts[i]);
      joined = mix(joined, 7, hash_text(&j));
      free(j.data);
    }
    double t2 = now_ms();
    for (int i = 0; i < TEXTS; i++) found = mix(found, 7, search(&texts[i]));
    double t3 = now_ms();
    for (int i = 0; i < TEXTS; i++) replaced = mix(replaced, 7, replaced_hash(texts[i]));
    double end = now_ms();
    print_time(round, end - start);
    print_part("build", round, t1 - start);
    print_part("splitjoin", round, t2 - t1);
    print_part("indexof", round, t3 - t2);
    print_part("replace", round, end - t3);
    RESULT(round, built, joined, found, replaced);
    for (int i = 0; i < TEXTS; i++) free(texts[i].data);
  }
}

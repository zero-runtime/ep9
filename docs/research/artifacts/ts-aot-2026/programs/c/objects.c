#include "common.h"
#define ITEMS 20000
#define TURNS 10

// One heap block per object, as in JS. A missing optional field has its `has_` flag off.
typedef struct {
  int32_t owners, length;
  char data[];
} Name;
typedef struct {
  Name *name;  // shared by copies of the object
  int32_t tag_length;
  const char *tag;  // NULL: missing
  double id, price, count, discount;
  bool has_discount, owns_tag;
} Item;

typedef struct {
  char *data;
  size_t length, room;
} Text;

static const char *const TAGS[4] = {"new", "sale", "old", "rare"};

static void free_items(Item **items) {
  for (int i = 0; i < ITEMS; i++) {
    Item *it = items[i];
    if (--it->name->owners == 0) free(it->name);
    if (it->owns_tag) free((char *)it->tag);
    free(it);
  }
  free(items);
}

static Name *new_name(const char *s, int32_t length) {
  Name *n = must(malloc(sizeof(Name) + (size_t)length));
  n->owners = 1;
  n->length = length;
  memcpy(n->data, s, (size_t)length);
  return n;
}
// Writes the digits before `end` and returns the first.
static char *digits(char *end, int64_t n) {
  do *--end = (char)('0' + n % 10);
  while (n /= 10);
  return end;
}

static Item **make_items(int seed) {
  Item **items = must(malloc(ITEMS * sizeof(Item *)));
  for (int i = 0; i < ITEMS; i++) {
    int n = i + seed;
    char b[24];
    char *end = b + sizeof b, *start = digits(end, n % 1000) - 5;
    memcpy(start, "item ", 5);
    Item *it = must(malloc(sizeof(Item)));
    *it = (Item){.id = n, .price = n % 500 + 0.25, .count = n % 7 + 1};
    it->name = new_name(start, (int32_t)(end - start));
    if (n % 3 == 0) {
      it->tag = TAGS[n % 4];
      it->tag_length = (int32_t)strlen(it->tag);
    }
    if (n % 5 == 0) {
      it->has_discount = true;
      it->discount = 0.5;
    }
    items[i] = it;
  }
  return items;
}

static double total(Item **items) {
  double sum = 0;
  for (int i = 0; i < ITEMS; i++) {
    const Item *it = items[i];
    double discount = it->has_discount ? it->discount : 0;
    sum += it->price * it->count * (1 - discount);
    if (it->tag) sum += it->tag_length;
  }
  return sum;
}

static Item **change_items(Item **items, int turn) {
  Item **out = must(malloc(ITEMS * sizeof(Item *)));
  for (int i = 0; i < ITEMS; i++) {
    Item *it = must(malloc(sizeof(Item)));
    *it = *items[i];
    ++it->name->owners;
    if ((int64_t)it->id % 2 == turn % 2) {
      it->price += 1;
      it->tag = "turn";
      it->tag_length = 4;
      it->owns_tag = false;
    } else {
      it->count += 1;
      if (it->owns_tag) it->tag = memcpy(must(malloc((size_t)it->tag_length)), it->tag, (size_t)it->tag_length);
    }
    out[i] = it;
  }
  return out;
}

static void put(Text *t, const char *data, size_t length) {
  if (t->length + length > t->room) {
    t->room = (t->length + length) * 2 + 64;
    t->data = must(realloc(t->data, t->room));
  }
  memcpy(t->data + t->length, data, length);
  t->length += length;
}
#define PUT(t, s) put((t), (s), sizeof(s) - 1)
static void put_number(Text *t, double v) {
  char b[40];
  int64_t whole = (int64_t)v;
  if (v == (double)whole && whole >= 0) {
    char *end = b + sizeof b, *start = digits(end, whole);
    put(t, start, (size_t)(end - start));
  } else {
    put(t, b, (size_t)js_number(b, v));
  }
}
static void put_string(Text *t, const char *s, int32_t n) {
  PUT(t, "\"");
  int32_t from = 0;
  for (int32_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)s[i];
    if (c != '"' && c != '\\' && c >= 32) continue;
    put(t, s + from, (size_t)(i - from));
    char b[8];
    put(t, b, (size_t)snprintf(b, sizeof b, c < 32 ? "\\u%04x" : "\\%c", c));
    from = i + 1;
  }
  put(t, s + from, (size_t)(n - from));
  PUT(t, "\"");
}

static Text stringify(Item **items) {
  Text t = {0};
  PUT(&t, "[");
  for (int i = 0; i < ITEMS; i++) {
    const Item *it = items[i];
    if (i) PUT(&t, ",");
    PUT(&t, "{\"id\":");
    put_number(&t, it->id);
    PUT(&t, ",\"name\":");
    put_string(&t, it->name->data, it->name->length);
    PUT(&t, ",\"price\":");
    put_number(&t, it->price);
    PUT(&t, ",\"count\":");
    put_number(&t, it->count);
    if (it->tag) {
      PUT(&t, ",\"tag\":");
      put_string(&t, it->tag, it->tag_length);
    }
    if (it->has_discount) {
      PUT(&t, ",\"discount\":");
      put_number(&t, it->discount);
    }
    PUT(&t, "}");
  }
  PUT(&t, "]");
  put(&t, "", 1);  // the end for the parser
  t.length--;
  return t;
}

static void bad(const char *at) {
  fprintf(stderr, "bad JSON at %.20s\n", at);
  exit(1);
}
static const char *skip(const char *p) {
  while (*p == ' ' || *p == '\n' || *p == '\t' || *p == '\r') p++;
  return p;
}
static const char *expect(const char *p, char c) {
  p = skip(p);
  if (*p != c) bad(p);
  return p + 1;
}
// These texts hold no escapes; a real parser has a slow path for them.
static const char *parse_string(const char *p, const char **s, int32_t *n) {
  p = expect(p, '"');
  *s = p;
  while (*p != '"') {
    if (*p == '\\' || !*p) bad(p);
    p++;
  }
  *n = (int32_t)(p - *s);
  return p + 1;
}
static const char *parse_number(const char *p, double *v) {
  p = skip(p);
  const char *s = p;
  int64_t whole = 0;
  while (*p >= '0' && *p <= '9' && p - s < 15) whole = whole * 10 + (*p++ - '0');
  // At most 15 digits: whole / 10^k is the exact answer (one rounding).
  double scale = 1;
  if (p > s && *p == '.')
    for (p++; *p >= '0' && *p <= '9' && p - s < 16; p++) {
      whole = whole * 10 + (*p - '0');
      scale *= 10;
    }
  if (p > s && *p != 'e' && *p != 'E' && !(*p >= '0' && *p <= '9')) {
    *v = (double)whole / scale;
    return p;
  }
  char *end;
  *v = strtod(s, &end);
  if (end == s) bad(s);
  return end;
}

static Item **parse(const char *p) {
  Item **items = must(malloc(ITEMS * sizeof(Item *)));
  int count = 0;
  p = expect(p, '[');
  for (;;) {
    if (count == ITEMS) bad(p);
    Item *it = must(calloc(1, sizeof(Item)));
    p = expect(p, '{');
    for (;;) {
      const char *key, *s;
      int32_t n, length;
      p = expect(parse_string(p, &key, &n), ':');
      if (n == 2 && !memcmp(key, "id", 2)) {
        p = parse_number(p, &it->id);
      } else if (n == 4 && !memcmp(key, "name", 4)) {
        p = parse_string(p, &s, &length);
        it->name = new_name(s, length);
      } else if (n == 5 && !memcmp(key, "price", 5)) {
        p = parse_number(p, &it->price);
      } else if (n == 5 && !memcmp(key, "count", 5)) {
        p = parse_number(p, &it->count);
      } else if (n == 3 && !memcmp(key, "tag", 3)) {
        p = parse_string(p, &s, &length);
        it->tag = memcpy(must(malloc((size_t)length)), s, (size_t)length);
        it->tag_length = length;
        it->owns_tag = true;
      } else if (n == 8 && !memcmp(key, "discount", 8)) {
        p = parse_number(p, &it->discount);
        it->has_discount = true;
      } else {
        bad(key);
      }
      p = skip(p);
      if (*p == ',') {
        p++;
        continue;
      }
      p = expect(p, '}');
      break;
    }
    items[count++] = it;
    p = skip(p);
    if (*p == ',') {
      p++;
      continue;
    }
    expect(p, ']');
    return items;
  }
}

static Item **through_json(Item **items) {
  Text t = stringify(items);
  Item **back = parse(t.data);
  back[0]->count += (double)t.length;
  free(t.data);
  return back;
}

int main(void) {
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    double made = 0, changed = 0, json = 0;
    Item **items = NULL;
    for (int turn = 0; turn < TURNS; turn++) {
      if (items) free_items(items);
      items = make_items(round + turn);
      made += total(items);
    }
    double t1 = now_ms();
    for (int turn = 0; turn < TURNS; turn++) {
      Item **changed_items = change_items(items, turn);
      free_items(items);
      items = changed_items;
      changed += total(items);
    }
    double t2 = now_ms();
    for (int turn = 0; turn < TURNS; turn++) {
      Item **back = through_json(items);
      free_items(items);
      items = back;
      json += total(items);
    }
    double end = now_ms();
    free_items(items);
    print_time(round, end - start);
    print_part("literal", round, t1 - start);
    print_part("spread", round, t2 - t1);
    print_part("json", round, end - t2);
    RESULT(round, made, changed, json);
  }
}

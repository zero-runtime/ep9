// Random calls of the API beside a model of what must be alive. Each fault is counted and named.
#include <node_api.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define N 96
typedef struct item {
  int tag;
  int ended;       // how often its finalizer ran
  int wrapped;     // 1: a wrap that nobody took back, 2: taken back
  unsigned char* bytes;  // an external buffer
  size_t size;
} item;
typedef struct { napi_ref ref; uint32_t count; item* it; int kind; } slot;
enum { OBJECT, FUNCTION, SYMBOL, EXTERNAL, BUFFER, SHARED_KIND };

typedef struct {
  slot slots[N];
  uint32_t seed;
  int next, made, ended, faults, dead, checked, twice;
  napi_ref cb;
  napi_threadsafe_function f;
} state;
static state* g;  // (one env in this process)

static uint32_t rnd(uint32_t n) {
  g->seed ^= g->seed << 13; g->seed ^= g->seed >> 17; g->seed ^= g->seed << 5;
  return g->seed % n;
}
static void fault(const char* what, long a, long b) {
  if (g->faults++ < 20) printf("FAULT %s %ld %ld\n", what, a, b);
}
#define OK(call) do { napi_status s_ = (call); if (s_ != napi_ok) fault(#call, s_, __LINE__); } while (0)

static void end(napi_env env, void* data, void* hint) {
  item* it = data;
  if (hint != (void*)it) fault("hint", it->tag, 0);
  if (it->ended++) { g->twice++; fault("a finalizer ran twice", it->tag, it->ended); }
  if (it->wrapped == 2) fault("the finalizer of a wrap that was taken back", it->tag, 0);
  g->ended++;
  if (it->bytes) {
    for (size_t i = 0; i < it->size; i += 97)
      if (it->bytes[i] != (unsigned char)(it->tag + i)) { fault("bytes", it->tag, (long)i); break; }
    memset(it->bytes, 0xdd, it->size);
    free(it->bytes);
    it->bytes = NULL;
  }
  // A finalizer calls back: values, references, sometimes the end of another reference.
  napi_handle_scope scope;
  napi_value v, w;
  OK(napi_open_handle_scope(env, &scope));
  OK(napi_create_object(env, &v));
  OK(napi_create_double(env, it->tag, &w));
  napi_ref r;
  OK(napi_create_reference(env, v, rnd(2), &r));
  OK(napi_delete_reference(env, r));
  if (rnd(4) == 0) {
    slot* s = &g->slots[rnd(N)];
    if (s->ref && s->count == 0) { OK(napi_delete_reference(env, s->ref)); s->ref = NULL; if (s->kind == OBJECT || s->kind == EXTERNAL) {} }
  }
  OK(napi_close_handle_scope(env, scope));
}

static napi_value call_me(napi_env env, napi_callback_info info) {
  size_t argc = 2; napi_value a[2], self; void* data;
  OK(napi_get_cb_info(env, info, &argc, a, &self, &data));
  return argc > 0 ? a[0] : self;
}

static item* new_item(void) {
  item* it = calloc(1, sizeof(item));
  it->tag = ++g->next;
  return it;
}

// A new value for `s`, with a reference.
static void make(napi_env env, slot* s) {
  napi_value v = NULL, t;
  item* it = new_item();
  s->it = it;
  s->kind = rnd(SHARED_KIND);
  switch (s->kind) {
    case OBJECT:
      OK(napi_create_object(env, &v));
      if (rnd(3)) { OK(napi_wrap(env, v, it, end, it, NULL)); it->wrapped = 1; g->made++; }
      break;
    case FUNCTION:
      OK(napi_create_function(env, "f", 1, call_me, it, &v));
      OK(napi_add_finalizer(env, v, it, end, it, NULL)); g->made++;
      break;
    case SYMBOL: {
      char text[32]; snprintf(text, sizeof text, "s%d", it->tag);
      OK(napi_create_string_utf8(env, text, NAPI_AUTO_LENGTH, &t));
      OK(napi_create_symbol(env, t, &v));
      break;
    }
    case EXTERNAL:
      OK(napi_create_external(env, it, end, it, &v)); g->made++;
      break;
    case BUFFER: {
      it->size = 1 + rnd(5000);
      it->bytes = malloc(it->size);
      for (size_t i = 0; i < it->size; i++) it->bytes[i] = (unsigned char)(it->tag + i);
      // The finalizer gets the bytes as its data, so the item goes in the hint: another function.
      OK(napi_create_external_arraybuffer(env, it->bytes, it->size, NULL, NULL, &v));
      OK(napi_add_finalizer(env, v, it, end, it, NULL)); g->made++;
      break;
    }
  }
  if (s->kind == OBJECT || s->kind == FUNCTION) {
    OK(napi_create_int32(env, it->tag, &t));
    OK(napi_set_named_property(env, v, "tag", t));
  }
  s->count = rnd(3);
  OK(napi_create_reference(env, v, s->count, &s->ref));
}

static void check(napi_env env, slot* s) {
  napi_value v = NULL, t;
  OK(napi_get_reference_value(env, s->ref, &v));
  if (v == NULL) { if (s->count) fault("a strong reference is empty", s->it->tag, s->kind); g->dead++; return; }
  g->checked++;
  int32_t tag = 0;
  void* p = NULL; size_t n = 0;
  switch (s->kind) {
    case OBJECT:
      if (s->it->wrapped == 1) { OK(napi_unwrap(env, v, &p)); if (p != s->it) fault("wrap", s->it->tag, 0); }
      // fall through
    case FUNCTION:
      OK(napi_get_named_property(env, v, "tag", &t));
      OK(napi_get_value_int32(env, t, &tag));
      if (tag != s->it->tag) fault("tag", s->it->tag, tag);
      break;
    case EXTERNAL:
      OK(napi_get_value_external(env, v, &p));
      if (p != s->it) fault("external", s->it->tag, 0);
      break;
    case BUFFER: {
      bool gone;
      OK(napi_is_detached_arraybuffer(env, v, &gone));
      OK(napi_get_arraybuffer_info(env, v, &p, &n));
      if (gone) { if (n) fault("detached", s->it->tag, (long)n); break; }
      if (p != s->it->bytes || n != s->it->size) { fault("buffer", s->it->tag, (long)n); break; }
      for (size_t i = 0; i < n; i += 61)
        if (((unsigned char*)p)[i] != (unsigned char)(s->it->tag + i)) { fault("read", s->it->tag, (long)i); break; }
      if (rnd(8) == 0) OK(napi_detach_arraybuffer(env, v));
      break;
    }
    case SYMBOL: {
      napi_valuetype k; OK(napi_typeof(env, v, &k)); if (k != napi_symbol) fault("symbol", s->it->tag, k);
      break;
    }
  }
  // A call into JS, which allocates and collects.
  if (rnd(6) == 0) {
    napi_value cb, r, global; bool same;
    OK(napi_get_reference_value(env, g->cb, &cb));
    OK(napi_get_global(env, &global));
    OK(napi_call_function(env, global, cb, 1, &v, &r));
    OK(napi_strict_equals(env, v, r, &same));
    if (!same) fault("the value of a call", s->it->tag, s->kind);
  }
}

static void steps(napi_env env, int n, int depth) {
  napi_handle_scope scope; napi_escapable_handle_scope inner;
  OK(napi_open_handle_scope(env, &scope));
  while (n-- > 0) {
    slot* s = &g->slots[rnd(N)];
    if (!s->ref) { make(env, s); continue; }
    switch (rnd(9)) {
      case 0: OK(napi_delete_reference(env, s->ref)); s->ref = NULL; break;
      case 1: case 2: {
        uint32_t c, before = s->count; napi_value v;
        OK(napi_get_reference_value(env, s->ref, &v));
        OK(napi_reference_ref(env, s->ref, &c));
        if (v) { if (c != before + 1) fault("ref", c, before); s->count = c; } else if (c) fault("ref of a dead one", c, 0);
        break;
      }
      case 3: case 4: if (s->count) { uint32_t c; OK(napi_reference_unref(env, s->ref, &c)); if (c != --s->count) fault("unref", c, s->count); } break;
      case 5: if (s->kind == OBJECT && s->it->wrapped == 1 && s->count) {
          napi_value v; void* p; OK(napi_get_reference_value(env, s->ref, &v)); OK(napi_remove_wrap(env, v, &p));
          if (p != s->it) fault("remove_wrap", s->it->tag, 0);
          s->it->wrapped = 2; g->made--;
          if (napi_unwrap(env, v, &p) != napi_invalid_arg) fault("unwrap after remove", s->it->tag, 0);
          if (rnd(2)) { item* it = new_item(); it->tag = s->it->tag; s->it = it; OK(napi_wrap(env, v, it, end, it, NULL)); it->wrapped = 1; g->made++; }
        } break;
      case 6: if (depth < 4) {
          napi_value v, o;
          OK(napi_open_escapable_handle_scope(env, &inner));
          OK(napi_create_object(env, &v));
          steps(env, 6, depth + 1);
          OK(napi_escape_handle(env, inner, v, &o));
          OK(napi_close_escapable_handle_scope(env, inner));
          napi_valuetype k; OK(napi_typeof(env, o, &k)); if (k != napi_object) fault("escaped", k, 0);
        } break;
      default: check(env, s);
    }
  }
  OK(napi_close_handle_scope(env, scope));
}

static napi_value run(napi_env env, napi_callback_info info) {
  size_t argc = 2; napi_value a[2]; int32_t n;
  napi_get_cb_info(env, info, &argc, a, NULL, NULL);
  napi_get_value_uint32(env, a[0], &g->seed);
  if (!g->seed) g->seed = 1;
  napi_get_value_int32(env, a[1], &n);
  steps(env, n, 0);
  return NULL;
}
static napi_value facts(napi_env env, napi_callback_info info) {
  char text[200]; napi_value v; (void)info;
  snprintf(text, sizeof text, "faults %d, twice %d", g->faults, g->twice);
  fprintf(stderr, "made %d ended %d checked %d dead %d\n", g->made, g->ended, g->checked, g->dead);
  napi_create_string_utf8(env, text, NAPI_AUTO_LENGTH, &v);
  return v;
}
static void last(void* p) {
  (void)p;
}
static void instance_end(napi_env env, void* data, void* hint) {
  (void)env; (void)data; (void)hint;
}
static void at_exit_check(void) {
  if (g) printf("at the end: %s, faults %d, twice %d\n", g->made == g->ended ? "each finalizer ran once" : "SOME DID NOT RUN", g->faults, g->twice);
  if (g && g->made != g->ended) printf("made %d ended %d\n", g->made, g->ended);
  fflush(stdout);
}
static napi_value init_cb(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value a; napi_get_cb_info(env, info, &argc, &a, NULL, NULL);
  napi_create_reference(env, a, 1, &g->cb);
  return NULL;
}
NAPI_MODULE_INIT() {
  g = calloc(1, sizeof(state));
  g->seed = 1;
  napi_property_descriptor p[] = {
    { "run", NULL, run, NULL, NULL, NULL, napi_default, NULL },
    { "facts", NULL, facts, NULL, NULL, NULL, napi_default, NULL },
    { "callback", NULL, init_cb, NULL, NULL, NULL, napi_default, NULL } };
  napi_define_properties(env, exports, 3, p);
  napi_add_env_cleanup_hook(env, last, NULL);
  napi_set_instance_data(env, NULL, instance_end, NULL);
  atexit(at_exit_check);
  return exports;
}

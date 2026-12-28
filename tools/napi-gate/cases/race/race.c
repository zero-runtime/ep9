// Threads of the addon call a thread-safe function while the worker that owns it ends.
#include <node_api.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
#define ADD(p, n) InterlockedAdd64(p, n)
#define GET(p) InterlockedAdd64(p, 0)
#define PAUSE(us) Sleep((us) / 1000)
typedef volatile LONG64 count_t;
#else
#include <pthread.h>
#include <unistd.h>
#define ADD(p, n) __atomic_add_fetch(p, n, __ATOMIC_SEQ_CST)
#define GET(p) __atomic_load_n(p, __ATOMIC_SEQ_CST)
#define PAUSE(us) usleep(us)
typedef volatile long long count_t;
#endif
static count_t threads, given, taken, back, ends, wrong;
typedef struct { napi_threadsafe_function f; int number; int way; bool late; } user;
static void work(user* u) {
  unsigned seed = (unsigned)u->number * 2654435761u + 1;
  for (int i = 0;; i++) {
    seed = seed * 1103515245u + 12345u;
    int* data = malloc(sizeof(int));
    *data = i;
    ADD(&given, 1);
    if (u->way && seed % 5 == 0) {
      if (napi_acquire_threadsafe_function(u->f) == napi_ok) {
        napi_status s = napi_release_threadsafe_function(u->f, napi_tsfn_release);
        if (s != napi_ok) ADD(&wrong, 1);
      }
    }
    napi_status s = napi_call_threadsafe_function(u->f, data, seed % 3 ? napi_tsfn_blocking : napi_tsfn_nonblocking);
    if (s == napi_ok) continue;
    free(data);
    ADD(&back, 1);
    if (s == napi_queue_full) { PAUSE(50); continue; }
    if (s != napi_closing) ADD(&wrong, 1);
    break;  // the call counts as the release of this thread
  }
  if (u->late) {  // (the function can be gone: a status in ep9, and freed memory in node)
    void* context;
    napi_get_threadsafe_function_context(u->f, &context);
  }
  free(u);
  ADD(&threads, -1);
}
#ifdef _WIN32
static DWORD WINAPI entry(void* p) { work(p); return 0; }
#else
static void* entry(void* p) { work(p); return NULL; }
#endif
static void call_js(napi_env env, napi_value f, void* context, void* data) {
  (void)context;
  if (env != NULL && f != NULL && *(int*)data % 64 == 0) {
    napi_value u; napi_get_undefined(env, &u); napi_call_function(env, u, f, 0, NULL, NULL);
  }
  free(data);
  ADD(&taken, 1);
}
static void end(napi_env env, void* data, void* hint) { (void)env; (void)data; (void)hint; ADD(&ends, 1); }
static napi_value start(napi_env env, napi_callback_info info) {
  size_t argc = 4; napi_value a[4], name; int32_t n, room; bool late;
  napi_threadsafe_function f;
  napi_get_cb_info(env, info, &argc, a, NULL, NULL);
  napi_get_value_int32(env, a[1], &n);
  napi_get_value_int32(env, a[2], &room);
  napi_get_value_bool(env, a[3], &late);
  napi_create_string_utf8(env, "race", 4, &name);
  if (napi_create_threadsafe_function(env, a[0], NULL, name, (size_t)room, (size_t)n, NULL, end, NULL, call_js, &f) != napi_ok) return NULL;
  for (int i = 0; i < n; i++) {
    user* u = malloc(sizeof(user));
    u->f = f; u->number = i; u->way = i % 2; u->late = late;
    ADD(&threads, 1);
#ifdef _WIN32
    CloseHandle(CreateThread(NULL, 0, entry, u, 0, NULL));
#else
    pthread_t t; pthread_create(&t, NULL, entry, u); pthread_detach(t);
#endif
  }
  return NULL;
}
static napi_value facts(napi_env env, napi_callback_info info) {
  char text[200]; napi_value v; (void)info;
  snprintf(text, sizeof text, "%lld %lld %lld %lld", (long long)GET(&threads),
    (long long)(GET(&given) - GET(&taken) - GET(&back)), (long long)GET(&ends), (long long)GET(&wrong));
  napi_create_string_utf8(env, text, NAPI_AUTO_LENGTH, &v);
  return v;
}
NAPI_MODULE_INIT() {
  napi_property_descriptor p[] = {
    { "start", NULL, start, NULL, NULL, NULL, napi_default, NULL },
    { "facts", NULL, facts, NULL, NULL, NULL, napi_default, NULL } };
  napi_define_properties(env, exports, 2, p);
  return exports;
}

// Async work that waits for a thread-safe function while the runtime ends.
#include <node_api.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef _WIN32
#include <windows.h>
#define PAUSE(ms) Sleep(ms)
#else
#include <unistd.h>
#define PAUSE(ms) usleep((ms) * 1000)
#endif
static void call_js(napi_env env, napi_value f, void* context, void* data) {
  (void)f; (void)context;
  printf("call %d %s\n", (int)(intptr_t)data, env ? "env" : "no env"); fflush(stdout);
}
typedef struct { napi_threadsafe_function f; napi_async_work work; } job;
static void execute(napi_env env, void* data) {
  job* j = data; (void)env;
  PAUSE(100);
  for (int i = 1; i <= 3; i++) {
    napi_status s = napi_call_threadsafe_function(j->f, (void*)(intptr_t)i, napi_tsfn_blocking);
    if (s != napi_ok) { printf("push %d: %d\n", i, s); fflush(stdout); return; }
  }
  printf("pushed\n"); fflush(stdout);
  napi_release_threadsafe_function(j->f, napi_tsfn_release);
}
static void complete(napi_env env, napi_status status, void* data) {
  (void)env; (void)data;
  printf("complete %d\n", status); fflush(stdout);
}
static void end(napi_env env, void* data, void* hint) {
  (void)env; (void)data; (void)hint;
  printf("function ends\n"); fflush(stdout);
}
static napi_value start(napi_env env, napi_callback_info info) {
  job* j = malloc(sizeof(job)); napi_value name; (void)info;
  napi_create_string_utf8(env, "end", 3, &name);
  napi_create_threadsafe_function(env, NULL, NULL, name, 1, 1, NULL, end, NULL, call_js, &j->f);
  napi_unref_threadsafe_function(env, j->f);
  napi_create_async_work(env, NULL, name, execute, complete, j, &j->work);
  napi_queue_async_work(env, j->work);
  return NULL;
}
NAPI_MODULE_INIT() {
  napi_value f;
  napi_create_function(env, "start", NAPI_AUTO_LENGTH, start, NULL, &f);
  napi_set_named_property(env, exports, "start", f);
  return exports;
}

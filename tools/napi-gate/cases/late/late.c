// What an addon hears at the end of its env, and in which order.
#include <node_api.h>
#include <stdint.h>
#include <stdio.h>
#ifdef _WIN32
#include <windows.h>
#define PAUSE(ms) Sleep(ms)
#else
#include <unistd.h>
#define PAUSE(ms) usleep((ms) * 1000)
#endif

static void say(const char* what, const char* name) {
  printf("%s %s\n", what, name);
  fflush(stdout);
}

static void hook(void* name) { say("hook", (const char*)name); }

static void async_hook(napi_async_cleanup_hook_handle handle, void* name) {
  say("async hook", (const char*)name);
  napi_remove_async_cleanup_hook(handle);
}

static void finalize(napi_env env, void* data, void* hint) {
  napi_value v;
  char text[64];
  (void)hint;
  // Values can be made at the end, JS cannot run.
  napi_status made = napi_create_object(env, &v);
  napi_status ran = napi_run_script(env, v, &v);
  snprintf(text, sizeof(text), "%s (object %d, script %d)", (const char*)data, made, ran);
  say("finalizer", text);
}

static void execute(napi_env env, void* data) {
  (void)env;
  (void)data;
  PAUSE(100);
}

static void complete(napi_env env, napi_status status, void* data) {
  (void)env;
  (void)data;
  say("complete", status == napi_ok ? "ok" : "cancelled");
}

static napi_value nothing(napi_env env, napi_callback_info info) {
  (void)env;
  (void)info;
  return NULL;
}

static napi_ref kept;

static napi_value start(napi_env env, napi_callback_info info) {
  napi_value v, name, f;
  napi_threadsafe_function tsfn;
  napi_async_work work;
  (void)info;
  napi_create_string_utf8(env, "late", 4, &name);
  napi_add_env_cleanup_hook(env, hook, "1");
  napi_create_object(env, &v);
  napi_wrap(env, v, "wrap 1", finalize, NULL, NULL);
  napi_create_reference(env, v, 1, &kept);
  napi_create_external(env, "external 2", finalize, NULL, &v);
  napi_create_reference(env, v, 1, &kept);
  napi_add_async_cleanup_hook(env, async_hook, "2", NULL);
  napi_create_function(env, "f", 1, nothing, NULL, &f);
  napi_create_threadsafe_function(env, f, NULL, name, 0, 1, "function 3", finalize, NULL, NULL, &tsfn);
  napi_unref_threadsafe_function(env, tsfn);
  napi_add_env_cleanup_hook(env, hook, "3");
  napi_set_instance_data(env, "instance data 4", finalize, NULL);
  napi_create_async_work(env, NULL, name, execute, complete, NULL, &work);
  napi_queue_async_work(env, work);
  return NULL;
}

NAPI_MODULE_INIT() {
  napi_value f;
  napi_create_function(env, "start", NAPI_AUTO_LENGTH, start, NULL, &f);
  napi_set_named_property(env, exports, "start", f);
  return exports;
}

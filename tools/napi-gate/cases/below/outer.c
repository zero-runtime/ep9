// The addon whose env the constructor of another library uses (inner.c).
#include <node_api.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef _WIN32
#include <windows.h>
#endif

// Puts the env where each library of the process finds it.
static napi_value share(napi_env env, napi_callback_info info) {
  char text[32];
  (void)info;
  snprintf(text, sizeof text, "%p", (void*)env);
#ifdef _WIN32
  SetEnvironmentVariableA("NAPI_GATE_ENV", text);
#else
  setenv("NAPI_GATE_ENV", text, 1);
#endif
  return NULL;
}

// Calls its argument.
static napi_value call(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value f, global, result = NULL;
  napi_get_cb_info(env, info, &argc, &f, NULL, NULL);
  napi_get_global(env, &global);
  napi_call_function(env, global, f, 0, NULL, &result);
  return result;
}

NAPI_MODULE_INIT() {
  napi_value f;
  napi_create_function(env, "share", NAPI_AUTO_LENGTH, share, NULL, &f);
  napi_set_named_property(env, exports, "share", f);
  napi_create_function(env, "call", NAPI_AUTO_LENGTH, call, NULL, &f);
  napi_set_named_property(env, exports, "call", f);
  return exports;
}

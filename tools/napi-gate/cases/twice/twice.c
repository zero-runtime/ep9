// An addon that is loaded more than once: into the same runtime and into workers. Each load has its own data.
#include <node_api.h>
#include <stdint.h>
#include <stdlib.h>

static void end(napi_env env, void* data, void* hint) {
  (void)env;
  (void)hint;
  free(data);
}

static napi_value next(napi_env env, napi_callback_info info) {
  int32_t* count;
  napi_value v;
  (void)info;
  if (napi_get_instance_data(env, (void**)&count) != napi_ok || count == NULL) return NULL;
  napi_create_int32(env, ++*count, &v);
  return v;
}

NAPI_MODULE_INIT() {
  int32_t* count = calloc(1, sizeof(*count));
  napi_value f;
  napi_set_instance_data(env, count, end, NULL);
  napi_create_function(env, "next", NAPI_AUTO_LENGTH, next, NULL, &f);
  napi_set_named_property(env, exports, "next", f);
  return exports;
}

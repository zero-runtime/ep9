// An experimental module: its finalizers run close behind the GC. A NULL env before, in and after one.
#define NAPI_EXPERIMENTAL
#define NODE_API_EXPERIMENTAL_NOGC_ENV_OPT_OUT
#include <node_api.h>
#include <stdio.h>
static int ended, inside = -1;
static void end(napi_env env, void* data, void* hint) {
  (void)env; (void)hint;
  uint32_t v;
  if (data) inside = napi_get_version(NULL, &v);
  ended++;
}
static napi_value make(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value a, v; bool in = false;
  napi_get_cb_info(env, info, &argc, &a, NULL, NULL);
  napi_get_value_bool(env, a, &in);
  napi_create_external(env, in ? &ended : NULL, end, NULL, &v);
  return v;
}
static napi_value state(napi_env env, napi_callback_info info) {
  napi_value v; (void)info;
  napi_create_int32(env, ended > 0 ? (inside == -1 ? 1 : 10 + inside) : 0, &v);
  return v;
}
static napi_value null_env(napi_env env, napi_callback_info info) {
  napi_value v, o; (void)info;
  napi_status s = napi_create_object(NULL, &o);
  napi_create_int32(env, s, &v);
  return v;
}
// The same with no other call of the env before.
static napi_value null_first(napi_env env, napi_callback_info info) {
  uint32_t n; napi_value v; (void)info;
  napi_status s = napi_get_version(NULL, &n);
  napi_create_int32(env, s, &v);
  return v;
}
NAPI_MODULE_INIT() {
  napi_property_descriptor p[] = {
    { "make", NULL, make, NULL, NULL, NULL, napi_default, NULL },
    { "state", NULL, state, NULL, NULL, NULL, napi_default, NULL },
    { "nullEnv", NULL, null_env, NULL, NULL, NULL, napi_default, NULL },
    { "nullFirst", NULL, null_first, NULL, NULL, NULL, napi_default, NULL } };
  napi_define_properties(env, exports, 4, p);
  return exports;
}

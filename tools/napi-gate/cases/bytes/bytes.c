// Bytes of the addon in the hands of JS: a pattern while they live, poison after their finalizer.
#define NAPI_EXPERIMENTAL
#define NODE_API_EXPERIMENTAL_NOGC_ENV_OPT_OUT
#include <node_api.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static int made, ended;
typedef struct { char* block; size_t size; } owner;
static void finish(owner* o) { memset(o->block, 0xdd, o->size); free(o->block); free(o); ended++; }
static void end(napi_env env, void* data, void* hint) { (void)env; (void)data; finish(hint); }
static void end_shared(void* data, void* hint) { (void)data; finish(hint); }
static napi_value make(napi_env env, napi_callback_info info) {
  size_t argc = 3; napi_value a[3], v = NULL; int32_t kind = 0, n = 0, off = 0;
  napi_get_cb_info(env, info, &argc, a, NULL, NULL);
  napi_get_value_int32(env, a[0], &kind); napi_get_value_int32(env, a[1], &n); napi_get_value_int32(env, a[2], &off);
  owner* o = malloc(sizeof(owner));
  o->size = (size_t)n + 64; o->block = malloc(o->size);
  memset(o->block, 0xee, o->size);
  char* p = o->block + off;
  for (int i = 0; i < n; i++) p[i] = (char)(i * 7 + 3);
  made++;
  napi_status s;
  if (kind == 0) s = napi_create_external_arraybuffer(env, p, (size_t)n, end, o, &v);
  else if (kind == 1) s = napi_create_external_buffer(env, (size_t)n, p, end, o, &v);
  else s = node_api_create_external_sharedarraybuffer(env, p, (size_t)n, end_shared, o, &v);
  if (s != napi_ok) { printf("make %d: %d\n", kind, s); return NULL; }
  return v;
}
static napi_value detach(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value a, v; napi_get_cb_info(env, info, &argc, &a, NULL, NULL);
  napi_create_int32(env, napi_detach_arraybuffer(env, a), &v); return v;
}
static napi_value counts(napi_env env, napi_callback_info info) {
  napi_value v; (void)info; napi_create_int32(env, made - ended, &v); return v;
}
NAPI_MODULE_INIT() {
  napi_property_descriptor p[] = {
    { "make", NULL, make, NULL, NULL, NULL, napi_default, NULL },
    { "detach", NULL, detach, NULL, NULL, NULL, napi_default, NULL },
    { "counts", NULL, counts, NULL, NULL, NULL, napi_default, NULL } };
  napi_define_properties(env, exports, 3, p);
  return exports;
}

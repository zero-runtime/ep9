// Bytes that belong to the addon: a Buffer and a SharedArrayBuffer on them, and how often each finalizer ran.
#define NAPI_EXPERIMENTAL
#include <node_api.h>
#include <stdlib.h>
#include <string.h>

static int buffers, shared;

// Ends the bytes at `data`, which must still be the ones of `seven`.
static void end(void* data) {
  if (((char*)data)[0] != 7) abort();
  ((char*)data)[0] = 0;
  free(data);
}

static void end_buffer(node_api_basic_env env, void* data, void* hint) {
  (void)env;
  (void)hint;
  end(data);
  buffers++;
}

static void end_shared(void* data, void* hint) {
  (void)hint;
  end(data);
  shared++;
}

static char* seven(size_t n) {
  char* p = malloc(n);
  if (p != NULL) memset(p, 7, n);
  return p;
}

static napi_value new_buffer(napi_env env, napi_callback_info info) {
  (void)info;
  napi_value v = NULL;
  napi_create_external_buffer(env, 1 << 20, seven(1 << 20), end_buffer, NULL, &v);
  return v;
}

static napi_value new_shared(napi_env env, napi_callback_info info) {
  (void)info;
  napi_value v = NULL;
  node_api_create_external_sharedarraybuffer(env, seven(64), 64, end_shared, NULL, &v);
  return v;
}

static napi_value counts(napi_env env, napi_callback_info info) {
  (void)info;
  napi_value v = NULL;
  napi_create_int32(env, buffers * 100 + shared, &v);
  return v;
}

#define ADD(name)                                                            \
  napi_create_function(env, #name, NAPI_AUTO_LENGTH, name, NULL, &f);        \
  napi_set_named_property(env, exports, #name, f)

NAPI_MODULE_INIT() {
  napi_value f;
  ADD(new_buffer);
  ADD(new_shared);
  ADD(counts);
  return exports;
}

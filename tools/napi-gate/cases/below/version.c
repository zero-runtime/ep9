// An addon that names a version below 1.
#include <node_api.h>

NAPI_MODULE_EXPORT int32_t node_api_module_get_api_version_v1(void) { return OURS; }

NAPI_MODULE_EXPORT napi_value napi_register_module_v1(napi_env env, napi_value exports) {
  napi_value v;
  uint32_t version = 0;
  (void)exports;
  napi_get_version(env, &version);
  napi_create_uint32(env, version, &v);
  return v;
}

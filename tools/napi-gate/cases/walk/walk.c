// The names of an object and of its prototypes, where a proxy says what the chain is.
#include <node_api.h>

// (object, filter): [the status, the names or the exception]
static napi_value names(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value v[2], found, list, n;
  uint32_t filter = 0;
  napi_get_cb_info(env, info, &argc, v, NULL, NULL);
  napi_get_value_uint32(env, v[1], &filter);
  napi_status s = napi_get_all_property_names(env, v[0], napi_key_include_prototypes, (napi_key_filter)filter,
                                              napi_key_numbers_to_strings, &found);
  if (s == napi_pending_exception) napi_get_and_clear_last_exception(env, &found);
  napi_create_array(env, &list);
  napi_create_int32(env, (int32_t)s, &n);
  napi_set_element(env, list, 0, n);
  if (s == napi_ok || s == napi_pending_exception) napi_set_element(env, list, 1, found);
  return list;
}

NAPI_MODULE_INIT() {
  napi_value f;
  napi_create_function(env, "names", NAPI_AUTO_LENGTH, names, NULL, &f);
  return f;
}

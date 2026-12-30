// A wrap and a type tag on objects that take no property any more.
#include <node_api.h>
#include <stdint.h>

static const napi_type_tag tag = { 0x1234567812345678, 0x8765432187654321 };

// (object, number): [the status of the wrap, the status of the tag]
static napi_value wrap(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value v[2], list, n;
  int32_t number = 0;
  napi_get_cb_info(env, info, &argc, v, NULL, NULL);
  napi_get_value_int32(env, v[1], &number);
  napi_status s[2];
  s[0] = napi_wrap(env, v[0], (void*)(intptr_t)number, NULL, NULL, NULL);
  s[1] = napi_type_tag_object(env, v[0], &tag);
  napi_create_array(env, &list);
  for (uint32_t i = 0; i < 2; i++) {
    napi_create_int32(env, (int32_t)s[i], &n);
    napi_set_element(env, list, i, n);
  }
  return list;
}

// (object, remove): the number, or undefined; negative with no tag
static napi_value unwrap(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value v[2], n;
  bool remove = false, tagged = false;
  void* data = NULL;
  napi_get_cb_info(env, info, &argc, v, NULL, NULL);
  napi_get_value_bool(env, v[1], &remove);
  if ((remove ? napi_remove_wrap(env, v[0], &data) : napi_unwrap(env, v[0], &data)) != napi_ok) return NULL;
  napi_check_object_type_tag(env, v[0], &tag, &tagged);
  napi_create_int32(env, (int32_t)(intptr_t)data * (tagged ? 1 : -1), &n);
  return n;
}

// (object, seal): the status
static napi_value lock(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value v[2], n;
  bool seal = false;
  napi_get_cb_info(env, info, &argc, v, NULL, NULL);
  napi_get_value_bool(env, v[1], &seal);
  napi_create_int32(env, (int32_t)(seal ? napi_object_seal(env, v[0]) : napi_object_freeze(env, v[0])), &n);
  return n;
}

NAPI_MODULE_INIT() {
  static const struct {
    const char* name;
    napi_callback f;
  } all[] = { { "wrap", wrap }, { "unwrap", unwrap }, { "lock", lock } };
  for (size_t i = 0; i < sizeof(all) / sizeof(all[0]); i++) {
    napi_value f;
    if (napi_create_function(env, all[i].name, NAPI_AUTO_LENGTH, all[i].f, NULL, &f) != napi_ok) return NULL;
    if (napi_set_named_property(env, exports, all[i].name, f) != napi_ok) return NULL;
  }
  return exports;
}

// What a program sees of externals, prototypes, accessors, large buffers, type tags of no object, scripts and the
// warning of a callback that throws.
#include <node_api.h>
#include <stdint.h>

static napi_value external(napi_env env, napi_callback_info info) {
  napi_value v;
  (void)info;
  return napi_create_external(env, (void*)(uintptr_t)16, NULL, NULL, &v) == napi_ok ? v : NULL;
}

static napi_value prototype(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value v, r;
  napi_get_cb_info(env, info, &argc, &v, NULL, NULL);
  return napi_get_prototype(env, v, &r) == napi_ok ? r : NULL;
}

static napi_value nothing(napi_env env, napi_callback_info info) {
  (void)env;
  (void)info;
  return NULL;
}

static napi_value class_with_accessor(napi_env env, napi_callback_info info) {
  napi_value v;
  (void)info;
  napi_property_descriptor p[] = {
    { "both", NULL, NULL, nothing, nothing, NULL, napi_enumerable, NULL },
    { "method", NULL, nothing, NULL, NULL, NULL, napi_default, NULL },
  };
  return napi_define_class(env, "C", NAPI_AUTO_LENGTH, nothing, NULL, 2, p, &v) == napi_ok ? v : NULL;
}

// The status of a buffer that is too large; its exception stays.
static napi_value too_large(napi_env env, napi_callback_info info) {
  napi_value v, n;
  napi_value global, take;
  (void)info;
  napi_status s = napi_create_buffer(env, SIZE_MAX, NULL, &v);
  napi_get_and_clear_last_exception(env, &v);
  napi_create_int32(env, (int32_t)s, &n);
  napi_get_global(env, &global);
  napi_get_named_property(env, global, "take", &take);
  napi_value args[2] = { n, v };
  napi_call_function(env, global, take, 2, args, &v);
  return NULL;
}

// The statuses of the two functions of a type tag, and whether each one threw.
static napi_value tags(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value v, error, list;
  napi_type_tag tag = { 1, 2 };
  bool same;
  napi_get_cb_info(env, info, &argc, &v, NULL, NULL);
  napi_create_array(env, &list);
  for (uint32_t i = 0; i < 2; i++) {
    napi_status s = i == 0 ? napi_type_tag_object(env, v, &tag) : napi_check_object_type_tag(env, v, &tag, &same);
    bool threw = false;
    napi_is_exception_pending(env, &threw);
    if (threw) napi_get_and_clear_last_exception(env, &error);
    napi_value n;
    napi_create_int32(env, (int32_t)s * 10 + threw, &n);
    napi_set_element(env, list, i, n);
  }
  return list;
}

static napi_value script(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value v, r;
  napi_get_cb_info(env, info, &argc, &v, NULL, NULL);
  return napi_run_script(env, v, &r) == napi_ok ? r : NULL;
}

static napi_value call_later(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value v, name;
  napi_threadsafe_function f;
  napi_get_cb_info(env, info, &argc, &v, NULL, NULL);
  napi_create_string_utf8(env, "later", NAPI_AUTO_LENGTH, &name);
  napi_create_threadsafe_function(env, v, NULL, name, 0, 1, NULL, NULL, NULL, NULL, &f);
  napi_call_threadsafe_function(f, NULL, napi_tsfn_nonblocking);
  napi_release_threadsafe_function(f, napi_tsfn_release);
  return NULL;
}

NAPI_MODULE_INIT() {
  static const struct {
    const char* name;
    napi_callback f;
  } all[] = { { "external", external }, { "prototype", prototype }, { "classWithAccessor", class_with_accessor },
              { "tooLarge", too_large }, { "tags", tags }, { "script", script },
              { "callLater", call_later } };
  for (size_t i = 0; i < sizeof(all) / sizeof(all[0]); i++) {
    napi_value f;
    if (napi_create_function(env, all[i].name, NAPI_AUTO_LENGTH, all[i].f, NULL, &f) != napi_ok) return NULL;
    if (napi_set_named_property(env, exports, all[i].name, f) != napi_ok) return NULL;
  }
  return exports;
}

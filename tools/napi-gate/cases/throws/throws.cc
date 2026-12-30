// Exceptions of C++ that leave a function of an addon.
#include <node_api.h>
#include <cstdio>

static napi_value Throws(napi_env, napi_callback_info) { throw 7; }

static void Finalizer(napi_env, void*, void*) { throw 8; }

static napi_value WithFinalizer(napi_env env, napi_callback_info) {
  napi_value v;
  return napi_create_external(env, nullptr, Finalizer, nullptr, &v) == napi_ok ? v : nullptr;
}

// Calls its argument, and waits for an exception with its own handler.
static napi_value Catches(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value f, global, result = nullptr;
  napi_get_cb_info(env, info, &argc, &f, nullptr, nullptr);
  napi_get_global(env, &global);
  try {
    napi_call_function(env, global, f, 0, nullptr, &result);
  } catch (int n) {
    std::printf("the outer addon has %d\n", n);
    std::fflush(stdout);
  }
  return result;
}

NAPI_MODULE_INIT() {
  napi_property_descriptor p[] = {
    { "throws", nullptr, Throws, nullptr, nullptr, nullptr, napi_default, nullptr },
    { "withFinalizer", nullptr, WithFinalizer, nullptr, nullptr, nullptr, napi_default, nullptr },
    { "catches", nullptr, Catches, nullptr, nullptr, nullptr, napi_default, nullptr },
  };
  napi_define_properties(env, exports, 3, p);
  return exports;
}

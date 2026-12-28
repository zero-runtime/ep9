// An addon that leaves another rounding mode and "flush to zero" behind.
#include <fenv.h>
#include <node_api.h>
#if defined(__x86_64__) || defined(_M_X64)
#include <xmmintrin.h>
#endif

static void spoil(void) {
  fesetround(FE_UPWARD);
#if defined(__x86_64__) || defined(_M_X64)
  _mm_setcsr(_mm_getcsr() | 0x8040);
#elif defined(__aarch64__)
  unsigned long long fpcr;
  __asm__ volatile("mrs %0, fpcr" : "=r"(fpcr));
  fpcr |= 1ull << 24;
  __asm__ volatile("msr fpcr, %0" : : "r"(fpcr));
#endif
}

static napi_value call(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value f, v;
  napi_get_cb_info(env, info, &argc, &f, NULL, NULL);
  spoil();
  // JS that runs below the addon.
  napi_get_undefined(env, &v);
  napi_call_function(env, v, f, 0, NULL, &v);
  spoil();
  return v;
}

NAPI_MODULE_INIT() {
  napi_value f;
  napi_create_function(env, "call", NAPI_AUTO_LENGTH, call, NULL, &f);
  napi_set_named_property(env, exports, "call", f);
  spoil();
  return exports;
}

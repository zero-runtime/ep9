// A library whose constructor calls Node-API with the env of another addon (outer.c).
#include <node_api.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef _WIN32
#include <windows.h>
#endif

static int statuses[6];

static void use(napi_env env) {
  napi_value global, list, n, length;
  size_t i = 0;
  uint32_t count = 0;
  statuses[i++] = napi_get_global(env, &global);
  statuses[i++] = napi_get_named_property(env, global, "loads", &list);
  statuses[i++] = napi_get_array_length(env, list, &count);
  statuses[i++] = napi_create_string_utf8(env, "from a constructor", NAPI_AUTO_LENGTH, &n);
  statuses[i++] = napi_set_element(env, list, count, n);
  statuses[i++] = napi_create_uint32(env, count, &length);
}

static void enter(void) {
  char text[32] = "";
  void* env = NULL;
#ifdef _WIN32
  GetEnvironmentVariableA("NAPI_GATE_ENV", text, sizeof text);
#else
  const char* set = getenv("NAPI_GATE_ENV");
  if (set) snprintf(text, sizeof text, "%s", set);
#endif
  if (sscanf(text, "%p", &env) == 1) use((napi_env)env);
}

#ifdef _MSC_VER
#pragma section(".CRT$XCU", read)
static void __cdecl enter_(void) { enter(); }
__declspec(dllexport, allocate(".CRT$XCU")) void (__cdecl * at_the_load)(void) = enter_;
#else
__attribute__((constructor)) static void at_the_load(void) { enter(); }
#endif

NAPI_MODULE_INIT() {
  char text[64];
  napi_value v;
  int n = snprintf(text, sizeof text, "%d %d %d %d %d %d", statuses[0], statuses[1], statuses[2], statuses[3], statuses[4], statuses[5]);
  napi_create_string_utf8(env, text, (size_t)n, &v);
  return v;
}

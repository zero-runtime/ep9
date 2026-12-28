// An addon for the C++ interface of V8 (nan): its constructor calls a function that only node has.
#include <stdio.h>
struct node_module {
  int nm_version; unsigned nm_flags; void* nm_dso_handle; const char* nm_filename;
  void (*nm_register_func)(void*, void*, void*); void* nm_context_register_func;
  const char* nm_modname; void* nm_priv; struct node_module* nm_link;
};
#ifdef _WIN32
__declspec(dllimport)
#endif
extern void node_module_register(void* m);
static void init(void* exports, void* module, void* priv) { (void)exports; (void)module; (void)priv; }
static struct node_module m = { 137, 0, NULL, "old.c", init, NULL, "old", NULL, NULL };
#ifdef _MSC_VER
#pragma section(".CRT$XCU", read)
static void __cdecl enter(void);
__declspec(dllexport, allocate(".CRT$XCU")) void (__cdecl * enter_)(void) = enter;
static void __cdecl enter(void) { node_module_register(&m); }
#else
__attribute__((constructor)) static void enter(void) { node_module_register(&m); }
#endif

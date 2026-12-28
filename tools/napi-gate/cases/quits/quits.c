// process.exit() and an uncaught error while async work runs: the destructor of the library takes away what the work
// reads (as the one of a static std::vector does), so it may run only behind the work.
#include <node_api.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef _WIN32
#include <windows.h>
#define PAUSE(ms) Sleep(ms)
#define NOW() ((double)GetTickCount64())
#else
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#define PAUSE(ms) usleep((ms) * 1000)
static double NOW(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1e3 + t.tv_nsec / 1e6; }
#endif
#define SIZE (1 << 20)
static volatile char* table;
static void take(void) {
#ifdef _WIN32
  VirtualFree((void*)table, 0, MEM_RELEASE);
#else
  munmap((void*)table, SIZE);
#endif
  PAUSE(20);
}
static void execute(napi_env env, void* data) {
  (void)env; (void)data; long sum = 0;
  for (double t = NOW(); NOW() - t < 100;) for (int i = 0; i < SIZE; i += 64) sum += table[i];
  printf("work %ld\n", sum); fflush(stdout);
}
static void complete(napi_env env, napi_status status, void* data) { (void)env; (void)status; (void)data; }
static napi_value start(napi_env env, napi_callback_info info) {
  napi_value name; napi_async_work work; (void)info;
#ifdef _WIN32
  table = VirtualAlloc(NULL, SIZE, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
#else
  table = mmap(NULL, SIZE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
#endif
  atexit(take);
  napi_create_string_utf8(env, "exit", 4, &name);
  // (more than the pool has threads)
  for (int i = 0; i < 6; i++) {
    napi_create_async_work(env, NULL, name, execute, complete, NULL, &work);
    napi_queue_async_work(env, work);
  }
  return NULL;
}
NAPI_MODULE_INIT() {
  napi_value f; napi_create_function(env, "start", 5, start, NULL, &f); napi_set_named_property(env, exports, "start", f); return exports;
}

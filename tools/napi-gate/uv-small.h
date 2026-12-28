/* The threads, locks and clocks of libuv that some tests of node use to test Node-API. ep9 has no libuv, so the
 * gate (run.mjs) puts this file behind each `#include <uv.h>`: the test has its own copies and asks the program
 * for none. The loop of libuv (uv_loop_t, uv_async_t, uv_queue_work) is not here: a test that needs it fails. */
#ifndef EP9_UV_SMALL_H
#define EP9_UV_SMALL_H

#include <stdint.h>
#include <stdlib.h>

#define uv_sleep small_sleep
#define uv_hrtime small_hrtime
#define uv_thread_create small_thread_create
#define uv_thread_join small_thread_join
#define uv_mutex_init small_mutex_init
#define uv_mutex_lock small_mutex_lock
#define uv_mutex_unlock small_mutex_unlock
#define uv_mutex_destroy small_mutex_destroy

typedef struct {
  void (*entry)(void*);
  void* arg;
} small_start;

#ifdef _WIN32

static __inline void small_sleep(unsigned int ms) { Sleep(ms); }

static __inline uint64_t small_hrtime(void) {
  LARGE_INTEGER now, second;
  QueryPerformanceCounter(&now);
  QueryPerformanceFrequency(&second);
  return (uint64_t)((double)now.QuadPart / (double)second.QuadPart * 1e9);
}

static DWORD WINAPI small_entry(void* p) {
  small_start start = *(small_start*)p;
  free(p);
  start.entry(start.arg);
  return 0;
}

static __inline int small_thread_create(uv_thread_t* thread, void (*entry)(void*), void* arg) {
  small_start* start = (small_start*)malloc(sizeof(*start));
  if (start == NULL) return -1;
  start->entry = entry;
  start->arg = arg;
  *thread = CreateThread(NULL, 0, small_entry, start, 0, NULL);
  return *thread == NULL ? -1 : 0;
}

static __inline int small_thread_join(uv_thread_t* thread) {
  if (WaitForSingleObject(*thread, INFINITE) != WAIT_OBJECT_0) return -1;
  CloseHandle(*thread);
  return 0;
}

static __inline int small_mutex_init(uv_mutex_t* m) {
  InitializeCriticalSection(m);
  return 0;
}
static __inline void small_mutex_lock(uv_mutex_t* m) { EnterCriticalSection(m); }
static __inline void small_mutex_unlock(uv_mutex_t* m) { LeaveCriticalSection(m); }
static __inline void small_mutex_destroy(uv_mutex_t* m) { DeleteCriticalSection(m); }

#else

#include <pthread.h>
#include <time.h>

static inline void small_sleep(unsigned int ms) {
  struct timespec t;
  t.tv_sec = ms / 1000;
  t.tv_nsec = (long)(ms % 1000) * 1000000;
  nanosleep(&t, NULL);
}

static inline uint64_t small_hrtime(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (uint64_t)t.tv_sec * 1000000000u + (uint64_t)t.tv_nsec;
}

static inline void* small_entry(void* p) {
  small_start start = *(small_start*)p;
  free(p);
  start.entry(start.arg);
  return NULL;
}

static inline int small_thread_create(uv_thread_t* thread, void (*entry)(void*), void* arg) {
  small_start* start = (small_start*)malloc(sizeof(*start));
  if (start == NULL) return -1;
  start->entry = entry;
  start->arg = arg;
  return pthread_create(thread, NULL, small_entry, start);
}

static inline int small_thread_join(uv_thread_t* thread) { return pthread_join(*thread, NULL); }

static inline int small_mutex_init(uv_mutex_t* m) { return pthread_mutex_init(m, NULL); }
static inline void small_mutex_lock(uv_mutex_t* m) { pthread_mutex_lock(m); }
static inline void small_mutex_unlock(uv_mutex_t* m) { pthread_mutex_unlock(m); }
static inline void small_mutex_destroy(uv_mutex_t* m) { pthread_mutex_destroy(m); }

#endif

#endif

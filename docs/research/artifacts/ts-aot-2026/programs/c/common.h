// Shared by all C programs: the clock, the output lines, numbers printed the way JS prints them.
#ifndef COMMON_H
#define COMMON_H
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

// NUM is the type of a JS number that only ever holds whole numbers here.
// Default: a 64-bit integer (what a compiler may use when it proves the range).
// Built with -DNUM_DOUBLE: a double, as the language says.
#ifdef NUM_DOUBLE
typedef double NUM;
#define REM(a, b) fmod((a), (b))
#else
typedef int64_t NUM;
#define REM(a, b) ((a) % (b))
#endif

#define ROUNDS 5

static inline double now_ms(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (double)t.tv_sec * 1e3 + (double)t.tv_nsec / 1e6;
}

// 1, but the compiler does not know it.
static inline int opaque_one(void) { return time(NULL) > 0 ? 1 : 0; }

static inline void print_time(int round, double ms) { printf("time %d %.4f\n", round, ms); }
static inline void print_part(const char *name, int round, double ms) {
  printf("part %s %d %.4f\n", name, round, ms);
}

// The shortest digits that give the same double back, in the form of JS Number.prototype.toString.
// Writes to out (at least 32 bytes) and returns the length.
static int js_number(char *out, double v) {
  if (v != v) return snprintf(out, 32, "NaN");
  if (isinf(v)) return snprintf(out, 32, v > 0 ? "Infinity" : "-Infinity");
  if (v == 0) return snprintf(out, 32, "0");
  if (fabs(v) < 1e15 && v == (double)(int64_t)v) return snprintf(out, 32, "%lld", (long long)v);
  // Fast path: at most 4 digits after the point and 15 digits in all.
  if (fabs(v) < 1e11) {
    double scale = 10;
    for (int k = 1; k <= 4; k++, scale *= 10) {
      double whole = v * scale;
      int64_t n = (int64_t)whole;
      if (whole == (double)n && (double)n / scale == v) {
        char *w = out, b[24];
        uint64_t u = n < 0 ? (uint64_t)-n : (uint64_t)n;
        int at = 0, places = k;
        while (u % 10 == 0) {  // v * 10 was not exact, so one place too many was needed
          u /= 10;
          places--;
        }
        while (u || at <= places) {
          if (at == places) b[at++] = '.';
          b[at++] = (char)('0' + u % 10);
          u /= 10;
        }
        if (n < 0) *w++ = '-';
        while (at) *w++ = b[--at];
        *w = 0;
        return (int)(w - out);
      }
    }
  }
  char e[40];
  int p = 0;
  for (; p < 17; p++) {
    snprintf(e, sizeof e, "%.*e", p, v);
    if (strtod(e, NULL) == v) break;
  }
  char digits[24];
  int k = 0;
  const char *s = e;
  char *w = out;
  if (*s == '-') {
    *w++ = '-';
    s++;
  }
  for (; *s && *s != 'e'; s++)
    if (*s != '.') digits[k++] = *s;
  int n = atoi(s + 1) + 1;
  if (k <= n && n <= 21) {
    memcpy(w, digits, (size_t)k);
    w += k;
    for (int i = k; i < n; i++) *w++ = '0';
  } else if (0 < n && n <= 21) {
    memcpy(w, digits, (size_t)n);
    w += n;
    *w++ = '.';
    memcpy(w, digits + n, (size_t)(k - n));
    w += k - n;
  } else if (-6 < n && n <= 0) {
    *w++ = '0';
    *w++ = '.';
    for (int i = n; i < 0; i++) *w++ = '0';
    memcpy(w, digits, (size_t)k);
    w += k;
  } else {
    *w++ = digits[0];
    if (k > 1) {
      *w++ = '.';
      memcpy(w, digits + 1, (size_t)(k - 1));
      w += k - 1;
    }
    w += snprintf(w, 8, "e%c%d", n - 1 < 0 ? '-' : '+', abs(n - 1));
  }
  *w = 0;
  return (int)(w - out);
}

static inline void print_result(int round, int count, const double *values) {
  char b[40];
  printf("result %d", round);
  for (int i = 0; i < count; i++) {
    js_number(b, values[i]);
    printf(" %s", b);
  }
  printf("\n");
}
#define RESULT(round, ...) \
  print_result((round), (int)(sizeof((double[]){__VA_ARGS__}) / sizeof(double)), (double[]){__VA_ARGS__})

// The same random number maker as in the TypeScript programs.
static inline int32_t next_random(int32_t x) {
  return (int32_t)(((uint32_t)x * 1103515245u + 12345u) & 0x7fffffffu);
}

// (h * 31 + v) | 0
static inline int32_t mix(int32_t h, int32_t k, int32_t v) {
  return (int32_t)((uint32_t)h * (uint32_t)k + (uint32_t)v);
}

static inline void *must(void *p) {
  if (!p) {
    fprintf(stderr, "out of memory\n");
    exit(1);
  }
  return p;
}
#endif

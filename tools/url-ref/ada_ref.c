/*
 * ep9 code, not ported from ada-url (R38 section 9.4: the differential tool, ada side).
 *
 * ada_ref: the ada C++ v4.1.1 side of differential run (b) of research 38 section 9.4 (the
 * exact oracle of the port crates/ep9_url). It speaks the protocol of
 * crates/ep9_url/examples/urldiff.rs on ada's C API (include/ada_c.h): hex lines in, one
 * answer line out per input line. Its bench mode is the ada side of the speed read of R38
 * section 10.3 (aim S-A, phase U5c): the loop of crates/ep9_url/examples/urlbench.rs run, on
 * ada C++ 4.0.0 (the ada inside node) and 4.1.1, each built with -O3.
 *
 * Never built in CI and never shipped. Plan 11 D9 allows C only in test and benchmark
 * references that never ship; this file is C, and the ada library it links is a C++ reference
 * build made outside the repo tree from the git-ignored checkout (route URL-REF-ADA; the build
 * lines are in README.md). Nothing of ada is copied here.
 *
 *   ada_ref url | setters [--reparse] | to-ascii | to-unicode < hex lines
 *   ada_ref bench <passes> <warmup> < set lines
 *
 *   input line   lowercase or uppercase hex of the UTF-8 input; in url mode a base may follow
 *                after one space (urldiff --hex writes these lines); setters mode (urldiff
 *                setters --hex): "<input> <base or -> <limit or -> <name>=<value> ...", each
 *                string as hex, the limit in decimal
 *   url          "ok <href> <9 numbers>" or "fail": ada_parse / ada_parse_with_base,
 *                ada_is_valid, ada_get_href, ada_get_components (8 numbers; an omitted one is
 *                4294967295) and ada_get_scheme_type
 *   setters      "fail" (the base or the input does not parse), or the url line before the
 *                first setter, then for each setter a tab, one character and the url words
 *                after it: "ok <href> <9 numbers>\t<r> <href> <9 numbers>...", r = t (true), f
 *                (false) or - (ada_set_search and ada_set_hash give nothing). The limit is
 *                ada_set_max_input_length for that line (then back to UINT32_MAX, ada's
 *                default)
 *   --reparse    setters in node's form (urldiff setters --reparse): each setter runs on
 *                ada_parse of the href; the URL takes that result only when the setter gives
 *                true (search and hash: always); on an href that does not parse again a setter
 *                gives f (search and hash: -) and the URL stays; the same answer form
 *   to-ascii     ada_idna_to_ascii (the result, or "" for a failure)
 *   to-unicode   ada_idna_to_unicode
 *                both printed in quotes; a byte outside 0x21..0x7E, '"' and '\' as \xHH
 *   bench        the lines of a set of urlbench sets (the url input lines: the input as hex, a
 *                space and the base as hex when the entry has one), all read first; one pass
 *                parses every entry (ada_parse, or ada_parse_with_base) and counts the valid
 *                ones and the bytes of their hrefs (ada_get_href), then ada_free. The check
 *                pass, <warmup> passes, then <passes> timed passes (CLOCK_MONOTONIC); every
 *                pass must give the check values. One line out, in urlbench's form:
 *                  URLBENCH impl=ada-<ada_get_version()> urls=N bytes=B passes=P warmup=W
 *                    ok=K hrefbytes=H ns=T
 *                ada_parse of the C API allocates its result object (new ada::result), one
 *                heap allocation per parse more than ada::parse of the C++ API (node's call):
 *                the read names it (R38 section 10.3, S-A and S-C)
 *
 * A line that is not in the form of its mode stops the run (exit 2, its line number on stderr).
 */
#define _POSIX_C_SOURCE 200809L /* getline, ssize_t, clock_gettime under -std=c11 */

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "ada_c.h"

enum mode { MODE_URL, MODE_SETTERS, MODE_TO_ASCII, MODE_TO_UNICODE };

static int hex_value(int c) {
  if (c >= '0' && c <= '9') return c - '0';
  if (c >= 'a' && c <= 'f') return c - 'a' + 10;
  if (c >= 'A' && c <= 'F') return c - 'A' + 10;
  return -1;
}

/* Decodes n hex digits of s into out (n / 2 bytes, then a NUL: ada_c.h asks for a
 * NUL-ended string). Returns 0, or -1 for a digit that is not hex or an odd count. */
static int unhex(const char* s, size_t n, char* out) {
  if (n % 2 != 0) return -1;
  for (size_t i = 0; i < n; i += 2) {
    int hi = hex_value((unsigned char)s[i]);
    int lo = hex_value((unsigned char)s[i + 1]);
    if (hi < 0 || lo < 0) return -1;
    out[i / 2] = (char)(hi * 16 + lo);
  }
  out[n / 2] = '\0';
  return 0;
}

/* The bytes in quotes: 0x21..0x7E as they are except '"' and '\', every other byte as \xHH. */
static void put_quoted(const char* p, size_t n) {
  putchar('"');
  for (size_t i = 0; i < n; i++) {
    unsigned char b = (unsigned char)p[i];
    if (b >= 0x21 && b <= 0x7E && b != '"' && b != '\\') {
      putchar(b);
    } else {
      printf("\\x%02X", b);
    }
  }
  putchar('"');
  putchar('\n');
}

/* "<href> <9 numbers>" of a valid URL, without "ok " and the newline. */
static void put_url_words(ada_url url) {
  ada_string href = ada_get_href(url);
  const ada_url_components* c = ada_get_components(url);
  printf("%.*s %u %u %u %u %u %u %u %u %u", (int)href.length, href.data,
         (unsigned)c->protocol_end, (unsigned)c->username_end, (unsigned)c->host_start,
         (unsigned)c->host_end, (unsigned)c->port, (unsigned)c->pathname_start,
         (unsigned)c->search_start, (unsigned)c->hash_start,
         (unsigned)ada_get_scheme_type(url));
}

static void answer_url(const char* input, size_t input_len, const char* base,
                       size_t base_len, int has_base) {
  ada_url url = has_base ? ada_parse_with_base(input, input_len, base, base_len)
                         : ada_parse(input, input_len);
  if (!ada_is_valid(url)) {
    puts("fail");
  } else {
    fputs("ok ", stdout);
    put_url_words(url);
    putchar('\n');
  }
  ada_free(url);
}

/* The setters of a chain, in the order of urldiff's names. */
static const char* const SETTER_NAMES[] = {"href",     "protocol", "username", "password",
                                           "host",     "hostname", "port",     "pathname",
                                           "search",   "hash"};
enum { SETTER_COUNT = sizeof SETTER_NAMES / sizeof SETTER_NAMES[0] };

/* The next word of a line (up to a space or the end) as [*word, *word + *len); returns 0, or -1
 * at the end of the line. */
static int next_word(const char** at, const char* end, const char** word, size_t* len) {
  if (*at > end) return -1;
  const char* space = memchr(*at, ' ', (size_t)(end - *at));
  const char* stop = space ? space : end;
  *word = *at;
  *len = (size_t)(stop - *at);
  *at = stop + 1;
  return 0;
}

/* A hex word as a new NUL-ended buffer (its byte count in *n), or NULL. */
static char* unhex_word(const char* word, size_t len, size_t* n) {
  char* out = malloc(len / 2 + 1);
  if (out == NULL || unhex(word, len, out) != 0) {
    free(out);
    return NULL;
  }
  *n = len / 2;
  return out;
}

/* A step word "<name>=<hex>": the index of the name in SETTER_NAMES and the hex part; returns
 * 0, or -1 when the name is not a setter or the hex part is not hex. */
static int read_step(const char* w, size_t len, int* which, const char** hex, size_t* hex_len) {
  const char* eq = memchr(w, '=', len);
  if (eq == NULL) return -1;
  size_t name_len = (size_t)(eq - w);
  *which = -1;
  for (int k = 0; k < SETTER_COUNT; k++) {
    if (strlen(SETTER_NAMES[k]) == name_len && memcmp(SETTER_NAMES[k], w, name_len) == 0) {
      *which = k;
    }
  }
  *hex = eq + 1;
  *hex_len = len - name_len - 1;
  if (*which < 0 || *hex_len % 2 != 0) return -1;
  for (size_t i = 0; i < *hex_len; i++) {
    if (hex_value((unsigned char)(*hex)[i]) < 0) return -1;
  }
  return 0;
}

/* One setter of a chain: 't', 'f' or '-' (ada_set_search and ada_set_hash give nothing). */
static char run_step(ada_url url, int which, const char* v, size_t n) {
  switch (which) {
    case 0: return ada_set_href(url, v, n) ? 't' : 'f';
    case 1: return ada_set_protocol(url, v, n) ? 't' : 'f';
    case 2: return ada_set_username(url, v, n) ? 't' : 'f';
    case 3: return ada_set_password(url, v, n) ? 't' : 'f';
    case 4: return ada_set_host(url, v, n) ? 't' : 'f';
    case 5: return ada_set_hostname(url, v, n) ? 't' : 'f';
    case 6: return ada_set_port(url, v, n) ? 't' : 'f';
    case 7: return ada_set_pathname(url, v, n) ? 't' : 'f';
    case 8: ada_set_search(url, v, n); return '-';
    default: ada_set_hash(url, v, n); return '-';
  }
}

/* One setter of a chain in node's form (--reparse, header); *url may change. */
static char run_step_reparsed(ada_url* url, int which, const char* v, size_t n) {
  ada_string href = ada_get_href(*url);
  ada_url again = ada_parse(href.data, href.length);
  if (!ada_is_valid(again)) {
    ada_free(again);
    return which >= 8 ? '-' : 'f';
  }
  char result = run_step(again, which, v, n);
  if (result == 'f') {
    ada_free(again);
  } else {
    ada_free(*url);
    *url = again;
  }
  return result;
}

/* One setters-mode line; returns 0, or -1 when it is not in the form (then nothing is
 * printed). */
static int answer_setters(const char* line, size_t len, int reparse) {
  const char* at = line;
  const char* end = line + len;
  const char *w_input, *w_base, *w_limit, *w, *hex;
  size_t l_input, l_base, l_limit, l, hex_len, n_input, n_base = 0;
  int which;
  if (next_word(&at, end, &w_input, &l_input) != 0 || next_word(&at, end, &w_base, &l_base) != 0 ||
      next_word(&at, end, &w_limit, &l_limit) != 0) {
    return -1;
  }
  uint32_t limit = UINT32_MAX;
  if (!(l_limit == 1 && w_limit[0] == '-')) {
    if (l_limit == 0 || l_limit > 10) return -1;
    uint64_t v = 0;
    for (size_t i = 0; i < l_limit; i++) {
      if (w_limit[i] < '0' || w_limit[i] > '9') return -1;
      v = v * 10 + (uint64_t)(w_limit[i] - '0');
    }
    if (v > UINT32_MAX) return -1;
    limit = (uint32_t)v;
  }
  /* Check every step before any call. */
  for (const char* p = at; next_word(&p, end, &w, &l) == 0;) {
    if (read_step(w, l, &which, &hex, &hex_len) != 0) return -1;
  }
  int has_base = !(l_base == 1 && w_base[0] == '-');
  char* input = unhex_word(w_input, l_input, &n_input);
  char* base = has_base ? unhex_word(w_base, l_base, &n_base) : NULL;
  if (input == NULL || (has_base && base == NULL)) {
    free(input);
    free(base);
    return -1;
  }
  ada_set_max_input_length(limit);
  ada_url url = has_base ? ada_parse_with_base(input, n_input, base, n_base)
                         : ada_parse(input, n_input);
  free(input);
  free(base);
  if (!ada_is_valid(url)) {
    puts("fail");
  } else {
    /* The URL before the first setter, then the URL after each setter (header). */
    fputs("ok ", stdout);
    put_url_words(url);
    for (const char* p = at; next_word(&p, end, &w, &l) == 0;) {
      size_t n;
      (void)read_step(w, l, &which, &hex, &hex_len); /* checked above */
      char* value = unhex_word(hex, hex_len, &n);
      if (value == NULL) {
        fprintf(stderr, "ada_ref: out of memory\n");
        exit(2);
      }
      char result = reparse ? run_step_reparsed(&url, which, value, n)
                            : run_step(url, which, value, n);
      free(value);
      printf("\t%c ", result);
      put_url_words(url);
    }
    putchar('\n');
  }
  ada_free(url);
  ada_set_max_input_length(UINT32_MAX);
  return 0;
}

/* One entry of a bench set: the input, and the base when has_base. */
struct entry {
  char* input;
  size_t input_len;
  char* base;
  size_t base_len;
  int has_base;
};

/* One pass over the set: the valid entries and the bytes of their hrefs. */
static void bench_pass(const struct entry* e, size_t n, unsigned long long* ok,
                       unsigned long long* bytes) {
  unsigned long long k = 0, b = 0;
  for (size_t i = 0; i < n; i++) {
    ada_url url = e[i].has_base
                      ? ada_parse_with_base(e[i].input, e[i].input_len, e[i].base, e[i].base_len)
                      : ada_parse(e[i].input, e[i].input_len);
    if (ada_is_valid(url)) {
      k++;
      b += ada_get_href(url).length;
    }
    ada_free(url);
  }
  *ok = k;
  *bytes = b;
}

static unsigned long long now_ns(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (unsigned long long)ts.tv_sec * 1000000000ULL + (unsigned long long)ts.tv_nsec;
}

/* A count argument: a whole number of at most 9 digits; returns -1 when it is not one. */
static long count_arg(const char* s) {
  if (*s == '\0' || strlen(s) > 9) return -1;
  long v = 0;
  for (; *s; s++) {
    if (*s < '0' || *s > '9') return -1;
    v = v * 10 + (*s - '0');
  }
  return v;
}

/* The bench mode (header). */
static int run_bench(long passes, long warmup) {
  struct entry* e = NULL;
  size_t n = 0, cap = 0;
  unsigned long long set_bytes = 0;
  char* line = NULL;
  size_t line_cap = 0;
  ssize_t got;
  while ((got = getline(&line, &line_cap, stdin)) >= 0) {
    size_t len = (size_t)got;
    while (len > 0 && (line[len - 1] == '\n' || line[len - 1] == '\r')) len--;
    const char* space = memchr(line, ' ', len);
    size_t input_hex = space ? (size_t)(space - line) : len;
    size_t base_hex = space ? len - input_hex - 1 : 0;
    if (n == cap) {
      cap = cap ? cap * 2 : 1024;
      struct entry* grown = realloc(e, cap * sizeof *e);
      if (grown == NULL) {
        fprintf(stderr, "ada_ref: out of memory\n");
        return 2;
      }
      e = grown;
    }
    struct entry* x = &e[n];
    x->input = malloc(input_hex / 2 + 1);
    x->base = malloc(base_hex / 2 + 1);
    if (x->input == NULL || x->base == NULL) {
      fprintf(stderr, "ada_ref: out of memory\n");
      return 2;
    }
    /* An empty input is a case of the set (a URL from its base alone). */
    if (unhex(line, input_hex, x->input) != 0 ||
        (space && (memchr(space + 1, ' ', base_hex) != NULL ||
                   unhex(space + 1, base_hex, x->base) != 0))) {
      fprintf(stderr, "ada_ref: line %zu is not a set line\n", n + 1);
      return 2;
    }
    x->input_len = input_hex / 2;
    x->base_len = base_hex / 2;
    x->has_base = space != NULL;
    set_bytes += x->input_len + x->base_len;
    n++;
  }
  free(line);
  if (ferror(stdin) || n == 0) {
    fprintf(stderr, "ada_ref: %s\n", n == 0 ? "the set is empty" : "stdin read error");
    return 2;
  }
  unsigned long long ok, bytes, k, b;
  bench_pass(e, n, &ok, &bytes);
  for (long i = 0; i < warmup; i++) {
    bench_pass(e, n, &k, &b);
    if (k != ok || b != bytes) {
      fprintf(stderr, "ada_ref: a warm-up pass gave other check values\n");
      return 2;
    }
  }
  unsigned long long* sums = malloc(2 * (size_t)passes * sizeof *sums);
  if (sums == NULL) {
    fprintf(stderr, "ada_ref: out of memory\n");
    return 2;
  }
  unsigned long long start = now_ns();
  for (long i = 0; i < passes; i++) bench_pass(e, n, &sums[2 * i], &sums[2 * i + 1]);
  unsigned long long ns = now_ns() - start;
  for (long i = 0; i < passes; i++) {
    if (sums[2 * i] != ok || sums[2 * i + 1] != bytes) {
      fprintf(stderr, "ada_ref: a timed pass gave other check values\n");
      return 2;
    }
  }
  printf("URLBENCH impl=ada-%s urls=%zu bytes=%llu passes=%ld warmup=%ld ok=%llu hrefbytes=%llu ns=%llu\n",
         ada_get_version(), n, set_bytes, passes, warmup, ok, bytes, ns);
  free(sums);
  for (size_t i = 0; i < n; i++) {
    free(e[i].input);
    free(e[i].base);
  }
  free(e);
  return 0;
}

int main(int argc, char** argv) {
  enum mode mode;
  int reparse = argc == 3 && strcmp(argv[2], "--reparse") == 0;
  if (argc == 4 && strcmp(argv[1], "bench") == 0) {
    long passes = count_arg(argv[2]);
    long warmup = count_arg(argv[3]);
    if (passes < 1 || warmup < 0) {
      fprintf(stderr, "usage: ada_ref bench <passes, >= 1> <warmup> < set lines\n");
      return 2;
    }
    return run_bench(passes, warmup);
  }
  if (argc == 2 && strcmp(argv[1], "url") == 0) {
    mode = MODE_URL;
  } else if ((argc == 2 || reparse) && strcmp(argv[1], "setters") == 0) {
    mode = MODE_SETTERS;
  } else if (argc == 2 && strcmp(argv[1], "to-ascii") == 0) {
    mode = MODE_TO_ASCII;
  } else if (argc == 2 && strcmp(argv[1], "to-unicode") == 0) {
    mode = MODE_TO_UNICODE;
  } else {
    fprintf(stderr,
            "usage: ada_ref url | setters [--reparse] | to-ascii | to-unicode < hex lines | "
            "ada_ref bench <passes> <warmup> < set lines\n");
    return 2;
  }
  char* line = NULL;
  size_t cap = 0;
  ssize_t got;
  unsigned long number = 0;
  while ((got = getline(&line, &cap, stdin)) >= 0) {
    number++;
    size_t len = (size_t)got;
    while (len > 0 && (line[len - 1] == '\n' || line[len - 1] == '\r')) len--;
    if (mode == MODE_SETTERS) {
      if (answer_setters(line, len, reparse) != 0) {
        fprintf(stderr, "ada_ref: line %lu is not a setters line\n", number);
        return 2;
      }
      continue;
    }
    const char* space = memchr(line, ' ', len);
    size_t input_hex = space ? (size_t)(space - line) : len;
    size_t base_hex = space ? len - input_hex - 1 : 0;
    char* input = malloc(input_hex / 2 + 1);
    char* base = malloc(base_hex / 2 + 1);
    if (input == NULL || base == NULL) {
      fprintf(stderr, "ada_ref: out of memory\n");
      return 2;
    }
    if (unhex(line, input_hex, input) != 0 ||
        (space && unhex(space + 1, base_hex, base) != 0) ||
        (space && mode != MODE_URL)) {
      fprintf(stderr, "ada_ref: line %lu is not a hex input line\n", number);
      return 2;
    }
    if (mode == MODE_URL) {
      answer_url(input, input_hex / 2, base, base_hex / 2, space != NULL);
    } else {
      ada_owned_string out = mode == MODE_TO_ASCII
                                 ? ada_idna_to_ascii(input, input_hex / 2)
                                 : ada_idna_to_unicode(input, input_hex / 2);
      put_quoted(out.data, out.length);
      ada_free_owned_string(out);
    }
    free(input);
    free(base);
  }
  free(line);
  return ferror(stdin) ? 2 : 0;
}

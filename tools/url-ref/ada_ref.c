/*
 * ep9 code, not ported from ada-url (R38 section 9.4: the differential tool, ada side).
 *
 * ada_ref: the ada C++ v4.1.1 side of differential run (b) of research 38 section 9.4 (the
 * exact oracle of the port crates/ep9_url). It speaks the protocol of
 * crates/ep9_url/examples/urldiff.rs on ada's C API (include/ada_c.h): hex lines in, one
 * answer line out per input line.
 *
 * Never built in CI and never shipped. Plan 11 D9 allows C only in test and benchmark
 * references that never ship; this file is C, and the ada library it links is a C++ reference
 * build made outside the repo tree from the git-ignored checkout (route URL-REF-ADA; the build
 * lines are in README.md). Nothing of ada is copied here.
 *
 *   ada_ref url | to-ascii | to-unicode < hex lines
 *
 *   input line   lowercase or uppercase hex of the UTF-8 input; in url mode a base may follow
 *                after one space (urldiff --hex writes these lines)
 *   url          "ok <href> <9 numbers>" or "fail": ada_parse / ada_parse_with_base,
 *                ada_is_valid, ada_get_href, ada_get_components (8 numbers; an omitted one is
 *                4294967295) and ada_get_scheme_type
 *   to-ascii     ada_idna_to_ascii (the result, or "" for a failure)
 *   to-unicode   ada_idna_to_unicode
 *                both printed in quotes; a byte outside 0x21..0x7E, '"' and '\' as \xHH
 *
 * A line that is not hex stops the run (exit 2, its line number on stderr).
 */
#define _POSIX_C_SOURCE 200809L /* getline, ssize_t under -std=c11 */

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ada_c.h"

enum mode { MODE_URL, MODE_TO_ASCII, MODE_TO_UNICODE };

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

static void answer_url(const char* input, size_t input_len, const char* base,
                       size_t base_len, int has_base) {
  ada_url url = has_base ? ada_parse_with_base(input, input_len, base, base_len)
                         : ada_parse(input, input_len);
  if (!ada_is_valid(url)) {
    puts("fail");
  } else {
    ada_string href = ada_get_href(url);
    const ada_url_components* c = ada_get_components(url);
    printf("ok %.*s %u %u %u %u %u %u %u %u %u\n", (int)href.length, href.data,
           (unsigned)c->protocol_end, (unsigned)c->username_end,
           (unsigned)c->host_start, (unsigned)c->host_end, (unsigned)c->port,
           (unsigned)c->pathname_start, (unsigned)c->search_start,
           (unsigned)c->hash_start, (unsigned)ada_get_scheme_type(url));
  }
  ada_free(url);
}

int main(int argc, char** argv) {
  enum mode mode;
  if (argc == 2 && strcmp(argv[1], "url") == 0) {
    mode = MODE_URL;
  } else if (argc == 2 && strcmp(argv[1], "to-ascii") == 0) {
    mode = MODE_TO_ASCII;
  } else if (argc == 2 && strcmp(argv[1], "to-unicode") == 0) {
    mode = MODE_TO_UNICODE;
  } else {
    fprintf(stderr, "usage: ada_ref url | to-ascii | to-unicode < hex lines\n");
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

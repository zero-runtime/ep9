#include "common.h"
#define MAX_DEPTH 17

typedef struct Tree {
  struct Tree *left, *right;
} Tree;

// Default: malloc and free for each node. Built with -DARENA: a pointer that moves on, dropped at once
// (the best case for memory that a compiler or a region allocator manages).
#ifdef ARENA
static char *arena, *arena_at;
static Tree *new_tree(Tree *l, Tree *r) {
  Tree *t = (Tree *)arena_at;
  arena_at += sizeof(Tree);
  *t = (Tree){l, r};
  return t;
}
static void drop(Tree *t) { arena_at = (char *)t; }
#else
static Tree *new_tree(Tree *l, Tree *r) {
  Tree *t = must(malloc(sizeof(Tree)));
  *t = (Tree){l, r};
  return t;
}
static void drop(Tree *t) {
  if (t->left) {
    drop(t->left);
    drop(t->right);
  }
  free(t);
}
#endif

static Tree *build(int depth) {
  if (depth == 0) return new_tree(NULL, NULL);
  Tree *l = build(depth - 1);
  return new_tree(l, build(depth - 1));
}
static int32_t count(const Tree *t) {
  if (!t->left || !t->right) return 1;
  return 1 + count(t->left) + count(t->right);
}

static int32_t run(int extra) {
  Tree *long_lived = build(MAX_DEPTH);
  int32_t hash = extra;
  for (int depth = 5; depth <= MAX_DEPTH; depth += 4) {
    int turns = (1 << (MAX_DEPTH - depth + 4)) + extra;
    int32_t nodes = 0;
    for (int i = 0; i < turns; i++) {
#ifdef ARENA
      char *mark = arena_at;
      nodes += count(build(depth));
      drop((Tree *)mark);
#else
      Tree *t = build(depth);
      nodes += count(t);
      drop(t);
#endif
    }
    hash = mix(hash, 31, nodes);
  }
  int32_t kept = count(long_lived);
#ifdef ARENA
  arena_at = arena;
#else
  drop(long_lived);
#endif
  return hash + kept;
}

int main(void) {
#ifdef ARENA
  arena = arena_at = must(malloc((size_t)(4 << MAX_DEPTH) * sizeof(Tree)));
#endif
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    int32_t result = run(round);
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, result);
  }
}

# ep9-typecheck records fixture

A tsconfig project for `tests/records.rs` (H37 A1h, step 5: the record keys and the type queries).

| File | What it tests |
|---|---|
| `src/kinds.ts` | one record per core kind at a value position; no record on a name, a type or a destructuring target; class id, slot, call target, repr |
| `src/traps.ts` | nodes that oxc parses as another kind (`import(x)`, `#x in o`, a comma list): no record on their span |

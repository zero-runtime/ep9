# ep9-typecheck R12 receiver fixture

A tsconfig project for `tests/r12.rs`: the R12 buckets of the class-receiver share (Codex r1
finding 4; `docs/research/12-ts-type-soundness.md:84, :176`).

| File | What it tests |
|---|---|
| `src/r12.ts` | 4 `a.b` accesses in the R12 base; own class: `this.x` and `pt.y`; not own: `p.x` (a type parameter, "generic") and `ext.v` (a `.d.ts` class, "lib") |
| `src/ext.d.ts` | the class `Ext`, declared in a declaration file |

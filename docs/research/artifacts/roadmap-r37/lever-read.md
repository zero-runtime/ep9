# R37 lever read: how a speed lever of the V8 13.8 track is read

- Evidence file of decisions-log row R37-LEVER-READ. Part of [R37](../../37-roadmap-r37.md) section 5.5.
- Date 2026-12-13. ep9 at `origin/m2/m16` = 069903f5. Nothing was built or run for this file.
- Marks: **M** = read at the named source in this round. **D** = derived from M facts. **G** = a guess.
- Short names: DL n = line n of `docs/decisions-log.md`. R-C = the handler-bytes check of FWD-MERGE (M: DL 7029). M6-ORCH-n = an entry of the orchestrator log (scratch).

## 1. The gap

- FWD-MERGE gives the GUARD form to a handler change "with no gain claim" (M: DL 7029).
- FWD-MAIN says "No car 4 and no new interpreter-speed read form" (M: DL 7028).
- So a handler lever with a list gain had no lawful read (D). The R35 levers in that case: E8 PRIVATE-NAME-IC if R-C shows a changed handler, F7 STAR-LOOKAHEAD and F8 SCALED-HANDLERS (M: R35:369-400, ranks 5, 13 and 32).
- The 11 workloads with no known cause hold a bound of +13.5% of the list (D, M: R35:58). Their cost is likely in handler code (G). So the read form must exist before the profile note of step 0b ranks them.

## 2. The read forms

```text
 lever head            class          read                                                        row needed
 R-C 0, alone          E              1 merge = 1 gate read (GR-n)                                 none
 R-C 0, a set          E (one branch) 1 gate read for the set                                      1 amend row per set, in the DL 7091 form,
                                                                                                   before its read: members, R-C 0 each, bisect plan
 changed handler,      C              GUARD form: ticket, R-C member list, guard cells, GR-n,      the ticket of that head
 gain claim on                        revert line; no line M1. The TL-138 cell before and after
 TL-138 only                          is information
 changed handler,      -              not allowed: FWD-MAIN ended cars with a decision cell        an owner word
 gain claim on a
 gate cell
```

- The set form copies W8-LEVERS-BATCH: 7 levers, each R-C 0, one branch, one gate read (M: DL 7091).
- The GUARD form is the FWD-MERGE text, with no word changed (M: DL 7029).
- A TL-138 gain comes from a host that is no gate host. It passes no gate (D).

## 3. The class C slot

- At most 1 class C head is in flight (M: DL 7029 "at most 1 car in flight").
- Lane L3 has the slot first. The T1 CALL car is in the cycle-3 G8 cap (M: M6-ORCH-2768).
- A lever-lane class C head waits for the slot.

## 4. What the row changes, and the fall-back

- It changes: FWD-MERGE class C (the GUARD form was for a handler change with no gain claim). It adds no new form.
- FWD-MAIN stays: no car 4, no new interpreter-speed read form.
- If the reviewer of the R37 PR reads part (b) as a new interpreter-speed read form, the fall-back is: strike part (b); handler levers then wait for an owner word (R37 section 13, limit 6).

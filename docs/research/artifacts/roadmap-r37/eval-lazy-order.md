# R37 eval-lazy order: lazy compile of eval code and the M3 exit read

- Evidence file of decisions-log row R37-EVAL-LAZY-ORDER. Part of [R37](../../37-roadmap-r37.md) section 5.6.
- Date 2026-12-13. ep9 at `origin/m2/m16` = 069903f5. Nothing was built or run for this file.
- Marks: **M** = read at the named source in this round. **D** = derived from M facts. **G** = a guess. Every size and aim date is G.
- Short names: DL n = line n of `docs/decisions-log.md`. Hnn = `docs/adr/Hnn-*.md`. AA = the R35 area A note, [area-a-parse-compile.md](../v8-13-8/area-a-parse-compile.md). M3H = the one head that the M3 exit read reads (R37 section 4). "L1 lazy" = the lazy-compile stage of `docs/plan/01-front-end.md` section 8; "lane L1" = the working lane.

## 1. The problem

```text
 DL 7029, Order clause:  "class E ON (S2b, L1 lazy) and T1 ON wait for the M3 exit read"   (M)
 R35 rank 1:             A1 EVAL-LAZY, +8.94% of the 34-workload list (D from G factors) = L1 lazy for eval code = class E
 M3 exit read:           aim 2027-01-06 (G); one fuzz crash moves it by weeks (D)

 => the top lever would wait for a read that does not test its speed, and for each slip of that read.
```

Note: the verify file found the order rule only in the forward plan (verify.md:170, :229). It is also in DL 7029 itself (M).

## 2. The decision

The eval and `Function()` path of L1 lazy compile goes ON by default, by its own class E read, in 1 of 2 ways. (a) In a head of the M3 exit read: merged by the last class E slot of that head (12-22 for M3H), so its health fuzz night and all M3 inputs see it. (b) At the first batch slot after the M3 exit read row (FWD-MERGE as written). From the tag of a read head to the read row it stays OFF on the line. By the size (below) it is not in M3H, so the plan is (b).

| Term | Value |
|---|---|
| What goes ON | Lazy compile of eval code and `Function()` code only. Realm scripts and modules stay eager (M: AA:447) |
| In M3H or not | In M3H only if it merged at the 12-22 batch slot or before (form (a)); then the 12-28 health fuzz night and all M3 inputs see it. Else by (b): the first slot after the M3 exit read row, aim 01-08 (G). The size (below) says: (b). So M3H holds no new class E default. Why not between the M3H tag and the read row: the read is of M3H alone (a records branch), so no M3 input would see the lazy path; the merge's own evidence is GR-n, its PR CI and the H04 on/off test262 output, with no fuzz (D) |
| Read | Class E: 1 merge = 1 gate read (GR-n: both builds, lines A and R, the 4 caps), node 24.22 `--jitless`; in a batch slot, in ledger order. The slot kind byte is an H14 append (M: H04:78; DL 7029 "Append ledger") |
| If R-C shows a changed handler | Class C under row R37-LEVER-READ |
| Revert | The RD-3 revert line and a revert commit, as written (M: DL 6953) |
| A failure of an M3 item on the lazy path (only when a read head holds the merge) | The read fails at that head. The next read is of a new head with all inputs again. There is no "read that item again" |
| Size | 10-16 agent-days (G). The forward plan sizes lazy compile for scripts alone at 8-14 agent-days (M, the forward plan M4 map). `lazy.rs` is a frame: "the lazy path is not" built (M: `crates/ep9_frontend/src/lazy.rs:1-2`) |
| Size check first | A prototype on the VM, 2 agent-days (G), result by 12-19 (G). **Line fixed now:** first-inspector-code-load reads at least 2.0 times its ratio of today (0.088 -> at least 0.176, D from the 0.088 of M: AA:439). R35's D number is about 0.30 (M: AA:439). Below the line: the lever is sized again before any on-list code |
| Order with the oxc bump | DEPS-BUMP-4 (12-22) first, then the A1 base (the branch is front-end code on the oxc AST, D) |
| H04 (Frozen, M: H04:5) | A design note first: no ADR change, no review record. The fill rows land in the A1 PR with their gate output: the same-bytes test once `compile_lazy` compiles one function alone (M: `lazy.rs:19-21`), and test262 with the path on and off (M: H04:72). The note names H04-Q1 (the "lazy" slot kind, M: H04:78), H04-Q2 (same bytes), H04-Q4 (the context flags for a re-parse; a new scope flag was a "rewrite (ABI bump)", M: H04:100), and the Rules row "Every function of a unit has bytecode" (M: H04:49). The note must say if the verifier check stays (the lazy state lives in the VM slot) or changes (a rewrite) |
| G8 | High reading 0 / +4 for H04: Q1, Q2 and Q4 at 0 / +1 each, the Rules row +1 if the check changes (D). It stands in the cap row of the merge cycle, before the review |
| One more cell in the read | Retained front-end memory with the eval arena against the P3 limit, as information (M: H04:86; `docs/plan/01-front-end.md:170`) |
| What still waits for the M3 exit read | S2b ON; lazy compile for scripts and modules; T1 ON (also the M5a row) |
| Lazy for scripts, when its turn comes | Its class E read also prints Babylon, cdjs and mobx-startup per iteration and the TL-138 cell, eager against lazy (M: AA:447; R35:623). If the list falls: scripts stay eager by default, and M4 exit 7 (P3) reads lazy by a switch. That default is owner item OW-15 |
| Precedent | An amend of FWD-MERGE for one set: DL 7091 (W8-LEVERS-BATCH) |

## 3. The cost of a lazy-path failure (D)

- An M3 exit item that fails on the lazy path fails the read at M3H (form (a) only). The next read needs a new head and all inputs again (R37 section 4).
- All inputs again cost 2,000 counted fuzz CPU-h (M: `docs/plan/09-milestones.md:122`). At 31.6 CPU-h per wall hour (D: 521.17 CPU-h in 59,400 s, M: DL 7000) that is about 63 h of ep9-x64 alone (D).
- So the default keeps the eval-lazy merge out of M3H. It lands at the first slot after the M3 exit read row: aim 01-08 (G), 1 slot (3 days) after the first design (01-05). On a slip with a new read head the orchestrator picks by a row: into that head by (a), or after the read row by (b). On a slip with no new head the lever waits with the read row.

# ep9: how we get moving again (owner summary, 2026-11-30)

```
 M0 ── M1 ── M2 ══ OPEN on 1 cell ══► T1 (M5) ─► T2 (M7) ─► v1        M2 is 3-10% of the work and has used 59% of the days
 the cell      TypeScript workload against node --jitless, Linux x64, gate host ep9-x64 (pass = 1.000)
               jitless build 0.977 / 0.985        jit build 0.951 / 0.975        (measured today, 2 sessions)
 in hand       a gain of 6% on that workload on that host. We read it 2 times. We merged it 0 times

 12-01 car 1 ─► 12-02 car 2 ─► 12-05 car 3 ─► gate read after each merge ─► 12-10 one dated door ─► T1 work by 12-11
 (3 clean       (2 small       (3 new         (a pass must hold 2 times        (M2 stays OPEN if it
  members)       code fixes)    levers)        before any exit word)            opens by debt)
 at the same time: T1 design + JIT infra, the runtime lane, the AOT lane; later the M4 items and the M3 tail
```

**Why we were stuck**
1. The engine is not the block. The read method did not let good code merge: one set a month, all or nothing, a 35-agent check of the merge head, and a guard that one noisy session can trip.
2. The gate host changed. On ep9-x64 the gap is 2-6%, not 0.4-1.7%. The old need table was 3.5 to 4.7 times too small.
3. All other work waited for this one cell by orchestrator rows, not by PLAN. In month 16, 60% of the tokens went to records and 0% to engine code.

**What the orchestrator does now (no question; you can strike each item with one word)**
- **Merge in parts, from tomorrow.** Car 1 is the 3 members that read clean. Car 2 fixes the 2 places that the 2 failed guard cells point at. Car 3 adds 3 new levers.
- **Read the gate after each merge**, on the gate host. A pass must hold in 2 reads. A merge that hurts another gate cell is reverted.
- **Keep the gate true.** The jitless build passes only as written. The jit build is read by option R in its registered words (profiling may cost at most 3% over the jitless build). No status says "parity" for a cell that is below.
- **One date: 2026-12-10 24:00.** If the cell is still open and the floors hold (jitless at 0.980 or more, jit at 0.950 or more, a merge is in), T1 work starts under a named debt. M2 then still reads OPEN: no exit word, no exit tag. The debt is due at M5 exit.
- **Open the lanes now:** the T1 design and JIT infra with no JS (PLAN allows it), the runtime, AOT. They stay under the 2-compile rule by a lease and by VM check jobs.
- **Cut the records:** one ticket and one verdict row per read, each at most 1,500 bytes; the merge-head check becomes a CI job; no plan v22.

**Your 4 items, with the default that runs if you say nothing**
1. T1 work under a named debt from 12-10: **yes**. This is the one change of the hard-gate rule.
2. Option R for the jit build: **yes**, in its registered words.
3. Buy a bare-metal EPYC 7763 gate host: **no purchase now**. The words stay "MARGINAL (no gate host)".
4. MODES-CHECK at each merge tag: **yes**, as your rule says.

**Odds (guesses):** a speed merge by 12-02: about 85%. A true M2 engine pass by 12-10: about 30-40%. T1 code that runs JS by 12-11: about 85-90%.

**Kill rule:** no speed merge by 12-04, or records above 30% of the tokens on 12-07, or no pass and no debt start by 12-14: the orchestrator stops this plan and tells you in line 1 of the status, with the numbers.

Full plan: `redesign.md` (this folder)

# Decisions log (the m4-exit fixture: the 4 rows that parts 8c, 8d and 8e read)

| ID | Decision | Why | Evidence |
|---|---|---|---|
| A1H-D7-REGION-FACTS | (fixture) **Item 6 (SP-RegionCoverage) runs `region-facts` on the HINT-SET groups.** | - | - |
| A1H-HINTSET-PREREG-2 | (fixture) **Gate: PASS only when each pinned group is >= 99.5%. P = 80.** Head: m2m16/a1h-4-6 0123456789abcdef0123456789abcdef01234567. Pins: fixture. | - | - |
| A1H-HINTSET-READ-2 | (fixture) **Item 4: join gate PASS. Item 5: D18 off-ramp not tripped.** | - | - |
| AOT-MERGE | (fixture) **The AOT lane merge.** | - | `docs/measurements/2026-12-03-hint-set.json` sha256 0bace44b3421d29f96cb1479158e165d6d2c35e4c47c20eb657f043781d834f2 |

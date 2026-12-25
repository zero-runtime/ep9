#!/usr/bin/env python3
"""The tables of the SP-RegionCoverage report (README step 8) from the results of run.sh.

usage: python3 -I tools/hint-set/region/summary.py <work>/sr

A share is the hot time in finder-v1 regions, in percent of all samples of a profile: the leaf in a
qualifying function, or in a builtin that such a function called (hotmap.py, `self_plus_builtins_v0`).
`v3` is the wider finder form. The line of K-A5v-cov is 15%; the lower of the two modes counts; the rule trips
when at least 2 of the 3 groups are below the line. A group with 2 workloads counts with the higher
one, so the rule does not trip because of the choice of a workload.
"""
import hashlib
import json
import os
import sys

LINE = 15.0
GROUPS = [("ts-compiler", ["tsc"], "typescript"), ("hono", ["hono-fetch", "hono-routers"], "hono"), ("vscode", ["vscode-diff"], "vscode")]


def load(sr, name):
    with open(os.path.join(sr, "hot/res", name + ".json"), encoding="utf-8") as f:
        return json.load(f)


def shares(j):
    p = j["pct_of_all_samples"]
    return p["self_plus_builtins_v0"], p["self_plus_builtins_v3"]


def cell(sr, w, mode):
    v0, _ = shares(load(sr, f"{w}.{mode}"))
    rounds = [shares(load(sr, f"rounds/{w}.{mode}.{r}"))[0] for r in (1, 2, 3)]
    return v0, f"{v0:.1f} ({min(rounds):.1f} to {max(rounds):.1f})"


def main():
    sr = sys.argv[1]
    print("| Group | Workload | V8 default, % | --jitless, % | Lower, % | Lower with finder v3, % | Samples (default, jitless) |")
    print("|---|---|---|---|---|---|---|")
    below = []
    for group, works, _ in GROUPS:
        lows = []
        for w in works:
            a, ta = cell(sr, w, "v8")
            b, tb = cell(sr, w, "jitless")
            ja, jb = load(sr, f"{w}.v8"), load(sr, f"{w}.jitless")
            lows.append(min(a, b))
            v3 = min(shares(ja)[1], shares(jb)[1])
            print(f"| {group} | {w} | {ta} | {tb} | {min(a, b):.1f} | {v3:.1f} | {ja['samples']}, {jb['samples']} |")
        if max(lows) < LINE:
            below.append(group)
    print()
    print("| Group | Files | Functions that qualify | Classes that qualify | Member accesses in a region, % of the dynamic ones |")
    print("|---|---|---|---|---|")
    for group, _, repo in GROUPS:
        with open(os.path.join(sr, "finder/out", repo + ".summary.json"), encoding="utf-8") as f:
            s = json.load(f)
        print(
            f"| {group} | {s['walked_files']} | {s['functions_qualifying_t2']} of {s['functions_total']} ({s['functions_qualifying_t2_pct']}%)"
            f" | {s['classes_qualifying']} of {s['classes_total']} | {s['member_access_sound_in_region_pct_of_dynamic']} |"
        )
    print()
    word = "TRIPS: no real-app A5v" if len(below) >= 2 else "does not trip"
    print(f"K-A5v-cov: {len(below)} of 3 groups below {LINE:.0f}% ({', '.join(below) or 'none'}): {word}")
    print()
    res = os.path.join(sr, "hot/res")
    for n in sorted(n for n in os.listdir(res) if n.endswith(".json")):
        with open(os.path.join(res, n), "rb") as f:
            print(f"sha256 {hashlib.sha256(f.read()).hexdigest()} {n}")


if __name__ == "__main__":
    main()

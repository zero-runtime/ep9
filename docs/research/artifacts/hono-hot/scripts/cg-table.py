#!/usr/bin/env python3
"""cg-table.py <dir> <out.tsv> (an at sign in a symbol name is written as #): one table from 3 callgrind deltas of HR1 (made by cg-delta.mjs): the self instructions per
request of each function in the whole server (S-*), in the ladder step take and in the ladder step skel (L-*)."""
import glob
import json
import re
import sys


def load(path):
    j, d = json.load(open(path)), {}
    for i, v in j["self"]:
        k = re.sub(r"'\d+$", "", j["fns"][i])
        d[k] = d.get(k, 0) + v
    return d


d, out = sys.argv[1:3]
s, t, k = (load(glob.glob(d + "/" + p)[0]) for p in ("S-*HR1.json", "L-*HR1.take.json", "L-*HR1.skel.json"))
with open(out, "w") as f:
    f.write("function\tserver\ttake\tskel\n")
    for n in sorted(set(s) | set(t) | set(k), key=lambda n: -(s.get(n, 0) - t.get(n, 0) + k.get(n, 0))):
        f.write("\t".join([n.replace("@", "#")] + [str(round(x.get(n, 0), 1)) for x in (s, t, k)]) + "\n")

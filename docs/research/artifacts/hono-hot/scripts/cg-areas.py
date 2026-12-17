#!/usr/bin/env python3
"""cg-areas.py <out.tsv> <run>=<dir>...: the area table of whole server processes from the callgrind deltas of cg-delta.mjs
(files S-*-HRn.json): self instructions per request, by function name. The first rule that fits a name wins."""
import glob
import json
import re
import sys

G = [("T0 handlers", r"^ep9h__|interp::dsl|interp::(ops|scaled|dispatch|run)"),
     ("calls", r"interp::slow::call|^ep9_vm::call|::bound::|interp::slow::runtime|abi::Cx>::call"),
     ("property get, set, define", r"ep9_vm::(props|property|ic|exotic|accessor|key|realm)\b|interp::slow::(property|private)|stub_cache|slot_set|array_set"),
     ("shapes", r"ep9_vm::shape"),
     ("object creation", r"object::|kinds::|ep9_heap::heap::Heap|interp::slow::(literal|object)|arguments|memset|fill_tlab|new_function"),
     ("GC", r"Sweeper|mark|ep9_heap|gc"),
     ("strings, atoms", r"ep9_vm::(string|atoms|strings|symbol)|abi::strings|conv::|number|lookup_atom|utf8|memcpy|memcmp|memmove|rope|flatten"),
     ("promise, jobs, async", r"jobs|promise|rec_get|rec_set|generator|resume|executor|run_job|microtask|settle"),
     ("JSON", r"json"), ("fetch host functions", r"ep9_rt::web"),
     ("server: parse, respond, IO", r"ep9_http|httparse|ep9_rt::serve|mio|polling|libc_|write|read|ep9_rt|reactor|epoll"),
     ("malloc, free", r"alloc|free|realloc")]
with open(sys.argv[1], "w") as f:
    f.write("run\troute\tarea\tinstr_per_request\tpercent\n")
    for a in sys.argv[2:]:
        run, d = a.split("=")
        for p in sorted(glob.glob(d + "/S-*HR?.json")):
            j, t = json.load(open(p)), {}
            for i, v in j["self"]:
                k = next((g for g, r in G if re.search(r, j["fns"][i])), "rest")
                t[k] = t.get(k, 0) + v
            for k in [g for g, _ in G] + ["rest"]:
                f.write("%s\t%s\t%s\t%.0f\t%.1f\n" % (run, p[-8:-5], k, t.get(k, 0), 100 * t.get(k, 0) / j["total"]))

# url-ref

The reference tools of research 38 section 9.4 (L5, the differential runs of the ada-url port
crates/ep9_url) and of its speed read (section 10, phase U5c; "The speed read" below). Plain
files: no cargo member (the root `Cargo.toml` lists `tools/url-ref` in `exclude`), never built in
CI, never shipped.

```text
crates/ep9_url/examples/urldiff.rs   the port side: JSON lines in (\uXXXX escapes; tabs, LF, CR
                                     and lone surrogates survive), one answer line out
                                       url          "ok <href> <9 numbers>" or "fail"
                                       setters      a chain {"input", "base", "limit",
                                                    "setters": [[name, value], ...]}: "fail",
                                                    or the url line before the first setter,
                                                    then per setter a tab, t, f or - and the
                                                    href and 9 numbers after it (phase U3)
                                       to-ascii     idna::to_ascii, quoted ("" for a failure)
                                       to-unicode   idna::to_unicode, quoted
                                       --hex        the input as UTF-8 hex lines (a lone
                                                    surrogate becomes U+FFFD), for ada_ref
                                       --reparse    setters in node's form (below)
tools/url-ref/ada_ref.c              the ada side: the same protocol on ada's C API, hex lines in
tools/url-ref/node_ref.mjs           the node side (phase U3): url and setters mode on node's
                                     `new URL` and its setters; "fail" or {"href": ...}, in
                                     setters mode with "steps": the href before the first
                                     setter and after each setter
tools/url-ref/run-b.py               run (b) on the IDNA inputs (phase U2): the inputs, both
                                     sides, the line compare and the rule R-UCD classifier
tools/url-ref/run-chains.py          run (b) on setter chains and run (a) level 1 (phase U3)
tools/url-ref/compare.mjs            the K classifier of run (a); compare.test.mjs its tests
                                     (node --test tools/url-ref/compare.test.mjs)
tools/url-ref/level2.js              run (a) level 2 (phase U4b): one script for ep9rt and
                                     node; url, setters and domains mode (below)
tools/url-ref/run-level2.py          run (a) level 2: both runtimes, both tools, the classifier
crates/ep9_url/examples/urlbench.rs  the speed read, port side (phase U5c): urlbench sets writes
                                     the data sets, urlbench run times ep9_url::parse on a set
ada_ref bench                        the same loop on ada's C API
tools/url-ref/url-new.js             the JS workload (aim S-B and the boundary workloads)
tools/url-ref/speed.mjs              the paired rounds, the counts and the summary;
                                     speed.test.mjs its tests (node --test
                                     tools/url-ref/speed.test.mjs)
```

The 9 numbers are the 8 offsets of ada's url_components (an omitted one is 4294967295) and the
scheme type. A quoted answer writes a byte outside 0x21..0x7E, `"` and `\` as `\xHH`.

## Run (b): the port against ada C++ v4.1.1

ada is built outside the repo tree, from the git-ignored checkout of
`third_party/ada-url.commit` (scripts/sync-ada-url.sh). Plan 11 D9 allows C only in test and
benchmark references that never ship: ada_ref.c and this build are such a reference.

```sh
S=<scratch dir outside the repo>
mkdir -p "$S" && cp -R third_party/ada-url/include third_party/ada-url/src "$S"/
c++ -std=c++20 -O2 -DNDEBUG -DADA_INCLUDE_URL_PATTERN=0 -I "$S/include" \
    -c "$S/src/ada.cpp" -o "$S/ada.o"           # ada.cpp includes the other .cpp files
cc -std=c11 -O2 -Wall -Wextra -pedantic -I "$S/include" \
    -c tools/url-ref/ada_ref.c -o "$S/ada_ref.o"
c++ "$S/ada.o" "$S/ada_ref.o" -o "$S/ada_ref"
(cd crates/ep9_url && cargo build --locked --release --example urldiff)
python3 -I tools/url-ref/run-b.py --urldiff crates/ep9_url/target/release/examples/urldiff \
    --ada-ref "$S/ada_ref" --repo . --ucd <Unicode 17.0.0 dir> --out "$S/b-run"
python3 -I tools/url-ref/run-chains.py --urldiff crates/ep9_url/target/release/examples/urldiff \
    --ada-ref "$S/ada_ref" --repo . --ucd <Unicode 17.0.0 dir> --out "$S/chains-run" \
    --node <node binary>                        # --node: also run (a) level 1
```

`<Unicode 17.0.0 dir>` holds the files of crates/ep9_url/data/fetch-ucd.sh (run-b.py reads its
IdnaTestV2.txt). The script writes `<out>/report.txt` (every mismatch with its cause) and the
inputs and answers of each mode and of the replays; it exits 0 when its self-test passes and no
mismatch is unexplained.

Rule R-UCD (section 6.3): the port's tables are Unicode 17.0.0, ada v4.1.1's are Unicode 18. A
changed code point is one whose IDNA data differ between the 2 table sets. run-b.py finds them
with the readers of crates/ep9_url/data/check-against-ada.py (the U2 table check): 13,010, that
is the 13,007 that UCD 17 does not assign and U+1B3A, U+1B3C, U+1B42 (Bidi_Class NSM in Unicode
17, L in ada's data). A mismatch is explained only when both of these hold (the script's doc
has the details):

```text
1. the IDNA input holds a changed code point     to-ascii, to-unicode: the domain; url: the host
                                                 that the URL parser cuts out, percent-decoded;
                                                 with its map step, decoded ACE labels and
                                                 decompositions; never the answers or the rest
                                                 of the URL
2. the replay gives both answers                 each changed code point swapped for a twin (a
                                                 code point with the same data in both table
                                                 sets): the port with ada's twins gives ada's
                                                 answer, ada with the port's twins gives the
                                                 port's answer, after the twins are swapped back
                                                 (in url mode only in the host of the href; the
                                                 offsets after it move by its change in length)
```

Every run starts with a classifier self-test (`--self-test` runs only that): a changed code
point only in the path with an offset off by one, an ACE label that decodes to a changed code
point that is not in the input, and a broken ACE label for an input that holds one must stay
unexplained; true R-UCD cases must be explained.

## The U2 run

Seed 0x38B0002, 1,000,000 mutations (the default), on macOS arm64 with Apple clang.

```text
domains          909,750 (8,289 from the data files, 901,461 new from the mutations)
                 data files: IdnaTestV2.json (Unicode 17, node-test pin), IdnaTestV2.json
                 (Unicode 18), IdnaTestV2-removed.json, toascii.json, IdnaTestV2.txt, the
                 hosts of the 4 urltestdata files
urltestdata      935 cases (url mode, with their base)
self-test        12 of 12 cases as expected

mode         inputs    mismatches   explained (R-UCD, replay)   unexplained
to-ascii     909,750        2,310                       2,310             0
to-unicode   909,750        1,223                       1,223             0
url          910,685        2,014                       2,014             0

in the data files: 24 mismatches, all at U+3E8AC, U+3F8CD or U+3F02B (code points of
Unicode 18); the urltestdata cases: 0
explained only by U+1B3A, U+1B3C or U+1B42 (code points assigned in UCD 17): 160
```

The same run with a port side broken on purpose (the url answers whose changed code point is
only after the host get pathname_start + 1; the to-ascii answers of inputs with U+1B42 get a
changed last ACE digit): 684 unexplained, every changed answer (the classifier of the first
U2 run counted all of them as explained).

## Setter chains (phase U3)

run-chains.py builds the chains: each WPT setter case (setters_tests.json and
ada_extra_setters_tests.json: its href, then its setter), then 200,000 seeded chains (seed
0x38B0003): a start that a side parses, 1 to 6 setters, values from the WPT values, run-b.py's
domains and URL inputs and a scheme list; 1 chain in 10 has a length limit (16 to 512). urldiff
and ada_ref answer each chain (the limit is Options::max_input_length on the port,
ada_set_max_input_length on ada) with the URL before the first setter and the URL and the
result after each setter; a line that differs (at any step) is a mismatch.

The rule R-UCD replay of run-b.py, over the IDNA inputs of the chain on the path of one side:
the hosts of the input and the base, of each href value, and of each host and hostname value
where that side's URL before the step is special (its answer gives the scheme of each step).
The port runs with ada's twins on ada's path, ada with the port's twins on the port's path
(each changed code point swapped for the same twin everywhere); each must give the other
side's answer at every step (the twins back in the host of each step's href). A changed code
point that a replay cannot swap (no twin, or in an ACE label the swap does not reach) stays as
it is there; a replay that swaps nothing explains nothing. A chain with a limit: when both
sides give the same answers without it, the replay runs without it; else under the limit,
with the nearest twin of the same UTF-8 length, and every swapped text and every href of the
replay answers must keep its length. The script's doc has the details; its self-test has 20
chains (port answers changed on purpose must stay unexplained).

## Run (a) level 1: the port against node

The cases: run-b.py's url corpus and the chains that have no limit (node has none). urldiff,
ada_ref and node_ref.mjs answer each; the port/ada mismatches that the replay explains are the
`--rucd` lines of compare.mjs (the case and the SHA-256 of the 2 answers the replay explained;
nothing else explains a port/ada difference). Two chain answers are equal when the href of each
step is, and the offsets and setter results where both sides give them. compare.mjs puts each
case in a class (its header has the rules):

```text
equal        port = node, port = ada (or R-UCD)
R-UCD        port != node, node = ada, and the replay explains port != ada
node form    port = ada, node differs; node's binding (src/node_url.cc of node v26.14.0)
             parses the href again before each setter and keeps the URL when a setter gives
             false: urldiff and ada_ref with --reparse do the same and give node's result
K1 .. K6     the node difference ledger of R38 section 2.3 (node differs from ada too); the
             row reads the first step where the port and node differ (K4: a pathname, host
             or hostname setter that node refused and the port applied; the host rows: the
             parse, or an href, host or hostname setter, with other hosts there)
unexplained  every other case (exit 1)
```

## The U3 run

On macOS arm64 with Apple clang (ada_ref) and node v26.13.1 (Homebrew; its ada is 4.0.0,
`process.versions.ada`). Review round 2: each answer holds every step, the replay follows each
side's path, and a port/ada difference needs a replay; the inputs are the same bytes as in the
first U3 run.

```text
run (b), setter chains
chains           200,302 (302 WPT setter cases, 200,000 seeded from 1,664 starts)
setter calls     700,661; 20,178 chains with a limit
start fails      the port 5,493, ada 4,440 (a chain is kept when one side parses its start)
self-test        20 of 20 chains as expected
mismatches       1,941 (the same chains as in the first U3 run): all explained by R-UCD
                 (26 changed code points), 0 unexplained
                   1,800 with no limit (2 with U+058B or U+058C as it is: no twin)
                   127 with a limit that changes neither answer (replay without it)
                   14 under the limit (the nearest twins keep every length)

run (a) level 1, node v26.13.1
corpus           cases     equal   R-UCD   node form   K1..K6   unexplained
url corpus     910,675   908,640   2,035           0        0             0
chains         180,124   178,323   1,800           1        0             0
```

The url corpus has 10 cases fewer than in the U2 run: the IdnaTestV2.json of the node-test pin
(Unicode 17) was not in the checkout of this run. With node v26.13.1 no case needs a K row:
where the port differs from node, node gives ada v4.1.1's result (R-UCD), or the binding form
explains it (1 chain: host "localhost", protocol "file", protocol "https").

Run (b) with a port side broken on purpose (each run as the run above, without the self-test
stop; a changed answer is a chain line that differs from the real port's):

```text
broken port                                        changed answers   caught (unexplained)
the first search of a URL with no query writes          33,132           33,132
one byte more (a later search can write over it)
  the same with the tools before review round 2         25,971           25,971 (7,161 missed:
  (only the URL after the chain)                                          only a middle step)
the host and hostname setters refuse a non-ASCII        14,163           14,156 (7 now equal
value of even length                                                      ada: no mismatch)
```

## Run (a) level 2: ep9rt against node (phase U4b)

`level2.js` runs on ep9rt and on node (`<runtime> tools/url-ref/level2.js <mode> <in.jsonl>`)
and prints one JSON answer per input line:

```text
url       [canParse, href, origin, protocol, username, password, host, hostname, port,
          pathname, search, hash], or [canParse, "fail", name, code, message, input, base]
          (the exception of new URL)
setters   {"steps": [the href before the first setter and after each], "throws": [null or
          [name, code] for each setter], "getters": [...]}
domains   [domainToASCII(d), domainToUnicode(d)] (node:url)
```

```sh
python3 -I tools/url-ref/run-level2.py --ep9rt <ep9rt, release> --node <node binary> \
    --urldiff crates/ep9_url/target/release/examples/urldiff --ada-ref "$S/ada_ref" \
    --repo . --level1 "$S/chains-run" --out "$S/level2-run"
```

The inputs are the corpora of run (a) level 1 (`a-url.jsonl` and `a-chains.jsonl` of
run-chains.py `--node`; the domains are the leading `"https://" + d + "/x"` lines of
`a-url.jsonl`). urldiff and ada_ref run on the same inputs in the forms of node's binding (url
mode; setters, raw and `--reparse`; for a domain the chain `{"input": "ws://x", "setters":
[["hostname", d]]}` and to-unicode of each domainToASCII result). The rules (the module docs of
run-level2.py):

```text
rule 1   every case: ep9rt gives the port's answer (the href or "fail"; each step in node's
         form; the hostname of the chain and to-unicode of it), the last step is the href
         getter, canParse agrees with new URL on both runtimes, and the getters of each
         runtime's URL are the ones node's URL class slices from its reference's url line
         (ep9rt: the port, node: ada) when the hrefs are the same; else unexplained
rule 2   ep9rt != node is explained (R-UCD) only when node gives ada's answer, the port and
         ada differ on it, and the replay of run-b.py (url, to-unicode) or of run-chains.py
         (the chain) explains that difference; the same href (or the same 2 domain results)
         with another getter, canParse, exception of new URL or setter exception is
         unexplained
```

A self-test runs first: planted answers (a getter, canParse, an href on an R-UCD case, a step of
an R-UCD chain, a getter after a chain, a getter of either runtime on an R-UCD case or after an
R-UCD chain, the exception of new URL, the exception of an href setter, a domainToUnicode, a
node answer) must stay unexplained, and the real R-UCD and equal cases must be explained and
equal.

## The U4b run

On macOS arm64: ep9rt (release) of the U4b branch, node v26.13.1 (Homebrew, ada 4.0.0), urldiff
and ada_ref of this tree (Apple clang), the corpora of the U3 run.

```text
corpus     cases     equal (rule 1 holds)   differ   R-UCD   unexplained
url       910,675           908,640          2,035   2,035             0
setters   180,124           178,324          1,800   1,800             0
domains   909,740           907,180          2,560   2,560             0
self-test 21 of 21 cases as expected
```

The url and setters cases that differ are the R-UCD cases of run (a) level 1 (the 1 chain of
the node form there is equal here: lib/url.js ports node's binding). Of the 2,560 domains, 2,012
differ in domainToASCII (each also needs the to-unicode replay where the 2 sides' to-unicode
differ) and 548 only in domainToUnicode (an ACE label that decodes to a changed code point).
The getters were checked on 203,892 ep9rt URLs and 205,801 node URLs of the url corpus and on
179,150 and 180,124 chains; the 704,811 url cases where both runtimes throw give the same
exception (TypeError ERR_INVALID_URL, the same message, input and base), and no chain with the
same steps has other setter exceptions. The whole run took 44 s.

## The U5a run (the fast paths)

The port with the fast paths of phase U5a (`src/fast.rs`) against the same ada build, on the same
inputs: run-b.py as in the U2 run, run-chains.py as in the U3 run. ada runs its own fast paths
on the same inputs (they are in its parser), so both sides take them.

```text
run (b), IDNA inputs (the U2 corpus: 909,750 domains, seed 0x38B0002; 935 urltestdata cases)
mode         inputs    mismatches   explained (R-UCD, replay)   unexplained
to-ascii     909,750        2,310                       2,310             0
to-unicode   909,750        1,223                       1,223             0
url          910,685        2,014                       2,014             0

run (b), setter chains (the U3 corpus: 1,664 starts, 909,740 domains)
chains 200,302; setter calls 700,661; 20,178 with a limit
mismatches 1,941: all explained by R-UCD (26 changed code points), 0 unexplained
```

The counts are those of the U2 and U3 runs. The port side answers every line of both corpora
with the same bytes as the port at the U4 head, which has no fast path (urldiff of both on the
910,685 url lines and the 200,302 chains: 0 lines differ). The U3 corpus has no IdnaTestV2.json
of the node-test pin (the U3 run's checkout had none, so 10 domains fewer and other seeded
chains); run-chains.py on a checkout with that file makes 200,302 chains from 1,671 starts:
1,853 mismatches, 1,850 explained, 3 not explained. Each of the 3 has a length limit and a
code point whose IDNA data differ between the 2 table sets (U+3DDDB, U+3E8AC, U+3F8CD), and its
replay under the limit cannot keep every length; the port answers them as at the U4 head.

`cargo test` in crates/ep9_url with `EP9_URL_FAST_CORPUS=<out>/url.jsonl` runs the compares of
`tests/support/fast_paths.rs` (each fast path against the general parser) on the url corpus:
910,685 lines, 0 failures.

## The U5b run (the SIMD bodies)

The port with the SIMD bodies of phase U5b (`src/simd/`) against the same ada build, on the same
inputs, once per body: `EP9_SIMD` forces a body for every table that has it (urldiff passes the
environment on; `urldiff --simd-report` prints the line that proves the force). ada runs its own
SIMD bodies (the NEON ones on this host).

```text
macOS arm64, urldiff release, each run with EP9_SIMD set:
EP9_SIMD   SIMD-REPORT-URL (after target=aarch64 sse2=no ssse3=no neon=yes simd128=no)
neon       url-tabs=neon   url-delim=neon   url-scan=neon   url-pct=neon
swar       url-tabs=swar   url-delim=neon   url-scan=neon   url-pct=neon
scalar     url-tabs=scalar url-delim=scalar url-scan=scalar url-pct=scalar

run (b), IDNA inputs (the U2 corpus), each of the 3: the counts of the U5a run
mode         inputs    mismatches   explained (R-UCD, replay)   unexplained
to-ascii     909,750        2,310                       2,310             0
to-unicode   909,750        1,223                       1,223             0
url          910,685        2,014                       2,014             0

run (b), setter chains (run-chains.py with this checkout, as in the U5a run), each of the 3:
200,302 chains, 1,853 mismatches, 1,850 explained by R-UCD, 3 not explained (the 3 chains of
the U5a run, which the U4 head answers the same way)
```

With each of the 3 bodies the port writes the same bytes: the `.port` answer files of the 3
run-b.py runs are equal to each other and to those of the U5a run, and so are the 3
`chains.port` files. The x86-64 bodies (sse2, ssse3) are run on the x64 VM by the orchestrator
(the U5b VM job: the twin tests at 1,000,000 buffers and this run, each body forced).

## The speed read (phase U5c)

Research 38 section 10: aims, not gate lines. No rented cloud box is a gate host, so every number
is "provisional (no gate host)", has its interval and names its comparator. The hosts are ep9-x64
and ep9-arm64 (the orchestrator's VM job, never inside a gate window); a number taken on the Mac
is a smoke run and is never a reading. The read row of the decisions log is written from the VM
summary; the prereg row (URL-SPEED-PREREG-2; it replaces URL-SPEED-PREREG, whose job never ran)
fixes the job, the sets, the comparators, the rounds and the rule before any data.

```text
 S-A  ep9_url::parse time per URL / ada C++ 4.0.0 time per URL (the ada inside node)
      aim: geomean over the data sets at most 1.00, no set above 1.10; also reported: / ada 4.1.1
 S-B  ep9rt / node 24.22.1 --jitless, a JS loop of new URL(s).href over a fixed list, with a
      checksum; aim: at most 1.00; also reported: / node with its JIT
 S-C  1 heap allocation per parse of an ASCII-host URL (the buffer), as ada
```

The data sets (R38 section 10.2), written by `urlbench sets` into the job's work dir:

```text
 id   source (read from a git-ignored checkout; never copied)            entries at the pins
 ds1  out.txt of ada-url/url-dataset at third_party/bench-url-dataset.commit   100,025
      (scripts/sync-bench.sh bench-url-dataset), cut as ada's benchmarks
      cut it: split at LF, C isspace trimmed at both ends, empty lines dropped
 ds2  the valid cases of tests/wpt/urltestdata.json of the ada pin (no          634 (280 with
      "failure"); an entry with a base parses the base, then the input           a base)
      against it (ada_parse_with_base)
 ds3  the list url_examples of benchmarks/bbc_bench.cpp                          9
 ds4  the list url_examples_default of benchmarks/bench.cpp                      11
 ds5  node's benchmark/url inputs: not read (R38 reads them only if the
      node-test sparse list adds benchmark/url; it does not)
```

```text
 urlbench run P W < dsN.hex  ─┐   one process per run; the check pass, W warm-up passes, then P
 ada_ref bench P W < dsN.hex ─┤   timed passes; one line: URLBENCH impl= urls= bytes= passes=
   (ada 4.0.0 and 4.1.1, -O3) │   warmup= ok= hrefbytes= ns=
                              v
 speed.mjs sa      paired rounds: a round runs every set on every side, the set order and the
                   side order rotate; every side of a set gets the same P = ceil(parses / entries);
                   pinned to one cpu (taskset); per set the median of t(ep9_url) / t(ada) per
                   round with the 95% interval and the IQR void rule (tools/bench/lib/stats.mjs),
                   against 1.10; the per-round geomean of the sets against 1.00 (the cross/exit2.mjs
                   form)
 speed.mjs counts  valgrind, each set and side at a and 2a passes: (count at 2a - count at a) /
                   (a x entries); cachegrind --cache-sim=no gives Ir per entry and per byte
                   (S-A, next to the wall time; ada reports instructions per URL too), dhat gives
                   heap blocks per entry (S-C)
 speed.mjs sblist  url-new.js dump on node and on ep9rt over the ds1 lines: the S-B list keeps the
                   lines that both parse to the same href; the dropped lines are counted
 speed.mjs cells   url-new.js in paired rounds: S-B (ep9rt, node --jitless, node; mode href) and
                   the boundary workloads (ep9rt; modes loop, canparse, new, href: end-to-end
                   URL-class timings, the steps are API differences); every run must
                   print the expected line of its mode (node's check run; the --expect-stdout
                   rule of ep9-bench), else the cell is refused and has no number
 speed.mjs summary every number with its interval, the comparator versions and the label
```

Where the code and research 38 differ (the code is followed):

- DS4 is "the 18-line list of `benchmarks/bench.cpp`" in R38: the list `url_examples_default`
  holds 11 URLs, written over 18 source lines. urlbench checks the count 11 (and 9 for DS3).
- R38 cites ada v4.1.1 `benchmarks/CMakeLists.txt:39` for the url-dataset commit: at the pin the
  line is 40. The commit is the same (9749b92c).
- The 4 boundary workloads of R38 section 10.3 are (1) a host function that returns its argument,
  (2) + flatten, view and the ASCII scan, (3) + `ep9_url::parse`, (4) + the href string and the 9
  numbers. ep9_rt has no host function for (1) or (2): the URL class has parse, canParse and
  update only. So the read takes the 4 workloads that the URL class gives, on one host, as
  end-to-end URL-class timings: loop (`sum += s.length`: the JS loop and the list), canparse
  (`URL.canParse(s)`), new (`new URL(s)`) and href (`new URL(s).href` with the checksum: S-B). The
  steps between them are API differences, not R38's component costs: canparse - loop (call +
  view + can_parse: the JS wrapper, the host call, flatten, the view and the check path, which
  makes no href buffer and is not a full parse), new - canparse (parse - can_parse + 9 numbers +
  href string + URL object), href - new (getter + checksum). The R38 split of the host call from
  the string view, and of the parse from the href string, stays open.
- `ada_parse` of ada's C API (the only API a C reference can call: plan 11 D9) puts its result
  in a heap object (`new ada::result`, freed by `ada_free`), for a failure too: one heap
  allocation per entry more than `ada::parse` of the C++ API, which node calls (by value).
  `urlbench` mirrors it: each entry's result goes into one `Box` under `black_box`. The harness
  work per entry of the 2 timed loops (the summary prints it next to the S-A ratios):
  - C (`ada_ref.c` bench_pass, through `src/ada_c.cpp`; the 5 functions are the same in ada
    4.0.0 and 4.1.1): `ada_parse` = one `new ada::result` (C++17: allocated before the parse)
    holding `ada::parse(input)`; an entry with a base: `ada_parse_with_base` = `ada::parse(base)`
    by value, then one `new ada::result` holding `ada::parse(input, &base)` (a failed base: one
    `new ada::result` copy of it), the base freed on return; then `ada_is_valid`, `ada_get_href`
    (it checks validity again) and `ada_free` (= `delete`). `ada.o` and `ada_ref.o` are built
    apart (no LTO), so each of these calls is a real call.
  - Rust (`urlbench.rs` parse_entry): `ep9_url::parse(input)` by value; an entry with a base:
    `ep9_url::parse(base)`, then `ep9_url::parse(input, Some(&base))` (a failed base: its `Err`),
    the base dropped before the Box; then one `Box::new(result)` under `black_box` (after the
    parse: the result is moved in), one read of the `Result` (ok, and the href length from
    `as_bytes`), the drop of the Box.

  Harness work is close, not equal; the C side makes 2 more API calls per entry (`ada_is_valid`,
  `ada_get_href`; Rust reads the `Result` once); the read row states it. In S-C each side's
  blocks include the result object: the parse's own count is blocks - 1.
- An S-A word needs equal work: when the 2 sides give other ok/hrefbytes on a set in any
  measured sample, the word is "no word (outputs differ on <set>: <a> vs <b>)". The CHECK block
  reads the same all-sample comparison over every side: "(equal)" only when every measured
  sample of every side gives one value; else each value with its rounds. A refused or failed
  cell, or one without every measured round, has no number (no ns per URL, no ratio, no step).
- The `[profile.release]` copy in `crates/ep9_url/Cargo.toml` and its rt-guards URLCRATE check are
  in the tree since phase U1a (R38 section 4.1 places them there); U5c uses them as they are.

The licence of url-dataset, read at the pin: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE_APACHE`;
`package.json` "MIT"). The data is not copied into the repo, so `THIRD-PARTY-LICENSE` has no
entry for it.

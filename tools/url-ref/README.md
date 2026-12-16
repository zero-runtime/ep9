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
scripts/url-ir.sh                    the dev loop of route URL-PARSE-SPEED (a VM queue job): Ir
                                     and heap blocks per entry of both sides (speed.mjs counts),
                                     the Ir aim per set and the top functions; counts only
crates/ep9_rt/src/web/url/bench.rs   the A-1 split (R39 ticket A-1): the global ep9UrlBench, the
                                     4 steps of R38 10.3 as host functions; only in a build with
                                     the cargo feature url-bench (no shipped build has it)
tools/url-ref/split-smoke.txt        16 made-up URLs: the smoke list of the A-1 split modes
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
summary; the prereg row (URL-SPEED-PREREG-3; it replaces URL-SPEED-PREREG-2 and URL-SPEED-PREREG,
whose jobs never ran) fixes the job, the sets, the comparators, the rounds and the rule before any
data. The read is in the next section.

```text
 S-A  ep9_url::parse time per URL / ada C++ 4.0.0 time per URL (the ada inside node)
      aim: geomean over the data sets at most 1.00, no set above 1.10; also reported: / ada 4.1.1
 S-B  ep9rt / node 24.22.1 --jitless, a JS loop of new URL(s).href over a fixed list, with a
      checksum; aim: at most 1.00; also reported: / node with its JIT
 S-C  1 heap allocation per parse of an ASCII-host URL (the buffer), as ada
 S-A' ep9_url::parse time per URL / ada C++ 4.1.1 (route URL-PARSE-SPEED, the owner bar of
      2026-12-15): every set median and the geomean median at most 1.00 ("bar met"); with the
      S-C ds4 word (ep9_url heap blocks per entry at most ada 4.1.1's: "met") it is the done
      line of the route, on both hosts. The S-A aim against ada 4.0.0 stays, as information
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
  the string view, and of the parse from the href string, stays open. With `--features url-bench`
  ep9_rt has the 4 steps as host functions (`ep9UrlBench`); the A-1 split below reads them.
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

## The A-1 split (R39 ticket A-1)

R39 ticket A-1 (route ARCH-PERF-TOOLCHAIN, RA-2 layer 1: split the cost) closes the open split of
the boundary workloads above: ns per URL for each of the 4 steps of R38 section 10.3 and for 5 JS
twins (R39 section 2.5), on ep9rt and node `--jitless`, paired by round. Every number is
"provisional (no gate host)". The hosts are ep9-x64 and ep9-arm64 (the orchestrator's VM job,
never the Mac, never inside a gate window). The read is in "The A-1 read" at the end.

The bench global. The cargo feature `url-bench` of ep9_rt (`crates/ep9_rt/Cargo.toml`) adds the
global `ep9UrlBench` (`crates/ep9_rt/src/web/url/bench.rs`; writable, not enumerable,
configurable, as `URL`). No shipped build, CI job or script turns the feature on. The default
build has no such global, and the host object of `lib/url.js` keeps its 10 functions in both
builds (the tests of `src/web/url/tests.rs`). The 9 modes of `url-new.js`:

```text
 mode  each URL s                                 holds (a step: over the mode before it)
 s1    ep9UrlBench.echo(s, undefined, out)        step 1: the host call (load, call with 3
                                                  arguments, host frame, return)
 s2    ep9UrlBench.scan(s, undefined, out)        step 2: + the string arguments, flatten, the
                                                  view, the ASCII scan (a string that is not
                                                  ASCII: its UTF-8 copy)
 s3    ep9UrlBench.scanParse(s, undefined, out)   step 3: + ep9_url::parse and the drop of the URL
 s4    ep9UrlBench.parse(s, undefined, out)       step 4: + the reuse compare, the 9 numbers (9
                                                  set_index) and the href string; this is
                                                  host_parse, the function of n.parse
 j1    new A1TwinPrivate(s)                       twin J1: the URL constructor without the host
                                                  call and the new URLContext: 3 private fields,
                                                  a private method (the brand), the #context set
 j2    new A1TwinPublic(s)                        twin J2: j1 with public fields
 j3    ring[i & 15].href + the href checksum      twin J3: the href getter (a private method
                                                  call, 2 private gets) on 16 made objects that
                                                  hold the hrefs of new URL (made untimed)
 j4    new TwinContext(s)                         twin J4: URLContext: a new object, 9 array
                                                  loads, 10 named stores
 j5    twinBinding.echo(s, undefined, out)        twin J5: an empty JS method call (the base of
                                                  step 1)
```

How `new URL(s).href` maps onto the modes:

```text
 the loop, urls[i]                              loop
 JS   new URL: 3 private fields, the brand,     j1   (j1 - j2: the cost of the private names)
      the constructor body, the #context set
 host n.parse(input, base, out): the call       s1 - loop     step 1 (+ the loop-body difference)
      + string args, flatten, view, ASCII scan  s2 - s1       step 2
      + ep9_url::parse                          s3 - s2       step 3
      + the 9 numbers, the href string          s4 - s3       step 4
 JS   new URLContext: 9 loads, 10 stores        j4
 JS   get href + the checksum                   j3
 (the base of step 1: a JS call)                j5   (s1 - j5: a host call over a JS call)
```

The engines and cells, in one `speed.mjs cells` run per host (`--engine-modes`), so every derived
value is paired by round:

```text
 engine         binary                                  modes                      cells
 ep9rt          ep9rt --release --features url-bench    loop, canparse, new,        13
                                                        href, s1-s4, j1-j5
 node-jitless   node v24.22.1 --jitless                 loop, canparse, new,         9
                                                        href, j1-j5
 ep9rt-default  ep9rt --release (default features)      href (the bench build        1
                                                        check: information)
```

node has no bench host function, so it has no number for steps 1 to 4 (url-new.js exits 2 there). In
their place the summary prints the node residual, new - j1 - j4 + loop (D, not measured). It is not
node's host part alone: the twins copy ep9's `lib/url.js`, and node's own URL constructor also calls
`markTransferMode(this)` and fills its URLContext from the binding's Uint32Array with the URL's own
numbers, so the residual holds that JS too. The bound (G): the residual is at least node's host
part, so "ep9rt host part - node residual" is a lower bound of the host gap. The form: the S-B list
(`speed.mjs sblist` with the default ep9rt), 31 measured rounds and 1 warm-up round, the cell order
rotated by one per round, 10 timed passes per run after the check pass, `--expect-from ep9rt` (every
run must print the line of ep9rt's check run of its mode, else the cell is refused and has no
number), no cpu pinning (the S-B form), the statistics of `tools/bench/lib/stats.mjs` (median,
order-statistic 95% interval, the IQR void rule).

The closure check (R39 section 2.5; the 5% bound is a G bound), per host and per round r:

```text
 pred_r = s4_r + (j1_r - loop_r) + (j4_r - loop_r) + (j3_r - loop_r)
        = loop + step 1 + step 2 + step 3 + step 4 + net(j1) + net(j4) + net(j3)
 c_r    = pred_r / href_r          verdict(c, 1.00): median, 95% interval, IQR
 word   holds     the interval is inside [0.95, 1.05] and the IQR is at most 5%
        marginal  the median is inside, an interval end is outside
        fails     the median is outside [0.95, 1.05]
        no word   the IQR is above 5% (void), or fewer than 6 rounds
 residual = href - pred (ns, median and interval), printed with every word
```

Known small biases (each a few interpreter steps): pred counts 3 more `if (...) sum++` and 3 more
loop bodies than href; j3 reads 16 hot objects where href reads a new one; j1 and s1-s4 hold one
compare each that href does not; j4 fills every context from one fixed holder (the numbers of
`https://www.example.com/path`) where new URL fills it with the URL's own numbers. Step 1 (s1 -
loop) and the host part (s4 - loop) hold, besides the host call, the loop-body difference of s1-s4
to loop (a `!== undefined` compare and `sum++` in place of `.length` and `sum +=`); j5 has the body
of s1, so the same difference is in net j5 too, and s1 - j5 holds none of it. The read states the
word and the residual once: no run is repeated to reach "holds". `speed.mjs summary --split` prints
the block: the cells, the steps with their share of href, the twins and their ep9rt - node gap, the
contrasts j1 - j2 and s1 - j5, the API steps, the node residual, the closure (also against new, as
information) and the bench build check.

The job is `vm-a1-job.sh` and its runner `run-a1.sh` (outside the repo, as `vm-speed-job.sh`).
The job builds urlbench, ep9rt (default) and ep9rt `--features url-bench` (release), checks that
`typeof ep9UrlBench` is "undefined" in the first ep9rt and "object" in the second, makes the S-B
list, runs the cells and the summary; its last line is `A1-SPLIT DONE rc=<n>`.

## The U5c read (row URL-SPEED-READ)

The job of row URL-SPEED-PREREG-3 (`vm-speed-job.sh`, sha256
fbeedd42c703e4d3b4e25b1a9c6ec381479e78a3a34fabbb41b6e20cb62389ff) ran once on ep9-x64
(AMD EPYC 9V45, 32 cpus) and once on ep9-arm64 (Neoverse-N2, 16 cpus), both at head
a17c4986143d6df2dd3301825506213c568e1637, both `URL-SPEED DONE rc=0`, and the CHECK block is
`(equal)` on every set. Every number below: provisional (no gate host). The words are those the
summary printed; the aims are words, never a gate. Harness work is close, not equal: the C side
makes 2 more API calls per entry (the lists above). `urlbench.rs` changed after that head (its
`parse_entry` doc comment), so the PREREG-3 job refuses the later heads (rc 2): a new read needs a
new job and a new prereg row.

```text
 host     ep9-x64                            ep9-arm64
 S-A ep9_url / ada 4.0.0 (the aim): median [95% interval], IQR, side of 1.10 (geomean: 1.00)
  ds1      0.7045 [0.6992-0.7135] 2.6% below  0.6980 [0.6972-0.6994] 0.5% below
  ds2      0.9528 [0.9505-0.9560] 0.8% below  1.1123 [1.1104-1.1137] 0.4% above
  ds3      0.5022 [0.4945-0.5059] 2.7% below  0.5599 [0.5588-0.5616] 0.7% below
  ds4      0.9669 [0.9624-0.9709] 1.2% below  0.8925 [0.8884-0.8960] 1.0% below
  geomean  0.7559 [0.7524-0.7588] 1.0% below  0.7893 [0.7884-0.7901] 0.3% below
  word     aim met                            aim not met
 S-A ep9_url / ada 4.1.1 (also reported): the same form
  ds1      1.1830 [1.1722-1.1946] 2.4% above  1.1021 [1.0993-1.1045] 0.6% marginal
  ds2      1.0217 [1.0173-1.0238] 0.9% below  1.1327 [1.1304-1.1353] 0.6% above
  ds3      1.2615 [1.2511-1.2755] 2.6% above  1.0601 [1.0581-1.0642] 0.8% below
  ds4      1.2572 [1.2522-1.2672] 1.6% above  1.1793 [1.1744-1.1822] 0.8% above
  geomean  1.1775 [1.1695-1.1819] 1.1% above  1.1173 [1.1161-1.1193] 0.3% above
  word     aim not met                        aim not met
 S-A ns per entry (median): ep9_url, ada 4.0.0, ada 4.1.1
  ds1      68.0, 96.6, 57.6                   106.6, 152.7, 96.8
  ds2      151.7, 158.8, 148.3                299.9, 269.7, 265.0
  ds3      52.5, 105.0, 41.6                  97.9, 174.8, 92.5
  ds4      91.4, 94.7, 72.5                   154.0, 172.7, 130.8
 Ir per entry (cachegrind): ep9_url, ada 4.0.0, ada 4.1.1
  ds1      1304.8, 1874.8, 1094.8             1177.0, 1969.3, 1074.8
  ds2      3340.8, 2813.3, 2778.7             3229.6, 2862.9, 2773.3
  ds3      1325.0, 2279.4, 1123.3             1181.3, 2354.4, 1096.4
  ds4      1992.5, 2152.4, 1601.2             1879.6, 2242.3, 1582.9
 Ir ratio: ep9_url / ada 4.0.0, ep9_url / ada 4.1.1
  ds1      0.6960, 1.1918                     0.5977, 1.0951
  ds2      1.1875, 1.2023                     1.1281, 1.1646
  ds3      0.5813, 1.1795                     0.5017, 1.0774
  ds4      0.9257, 1.2444                     0.8383, 1.1875
 S-B ep9rt / node, new URL(s).href over 99,999 of the 100,025 DS1 lines
  / node --jitless (the aim): median [95% interval], IQR, side of 1.00
           1.4922 [1.4853-1.5090] 1.7% above  1.1999 [1.1966-1.2109] 1.4% above
  / node (also reported)
           3.8918 [3.8544-3.9239] 2.4% above  3.1020 [3.0925-3.1125] 1.1% above
  word     aim not met                        aim not met
 S-B ns per URL: ep9rt, node --jitless, node
           981.3, 655.6, 252.1                1310.6, 1090.4, 422.1
 boundary (ep9rt, ns per URL, median [95% interval])
  loop     8.8 [8.7-9.0]                      17.4 [16.9-18.4]
  canparse 151.3 [149.6-153.5]                250.1 [247.2-252.7]
  new      785.6 [781.1-790.9]                1052.0 [1048.8-1055.7]
  href     983.6 [978.0-987.7]                1319.3 [1314.4-1323.8]
  canparse - loop  142.3 [140.8-144.8]        233.6 [229.0-235.6]
  new - canparse   633.1 [628.9-638.5]        802.5 [799.5-805.7]
  href - new       199.5 [190.8-205.0]        264.8 [261.4-273.8]
 S-C heap blocks per entry (DHAT; the same on both hosts): ep9_url, ada 4.0.0, ada 4.1.1
  ds1      2.054, 2.018, 2.031
  ds2      4.756, 2.538, 2.524
  ds3      2.000, 2.000, 2.000
  ds4      2.636, 2.091, 2.091
```

S-C has no word in the summary. The read: each count holds the result object, so a parse makes
blocks - 1 (ds3 and ds4 have no base). ds3: 1.000 per parse, as ada: met. ds4: 1.636 per parse (29
blocks per pass of 11 entries), ada 1.091 (23): not met.

The gaps and their next levers (D, from this data only):

- S-A on ep9-arm64 (ds2 above 1.10), S-C on ds4, and S-A against ada 4.1.1 on both hosts: the
  port's own work in `ep9_url::parse`. On ds2 the port makes 4.756 heap blocks per entry against
  ada 4.0.0's 2.538, and 1.19 (x64) and 1.13 (arm64) times its Ir per entry; against ada 4.1.1 the
  port's Ir per entry is 1.08 to 1.24 times, on every set and host. New route URL-PARSE-SPEED
  (owner L5 lane): fewer heap blocks on the ds2 and ds4 paths, fewer instructions per entry.
- S-B on both hosts: the gap to node --jitless (325.7 ns per URL on x64, 220.2 on arm64) is larger
  than the whole S-A parse time of ds1 on the same host (68.0, 106.6 ns). The parse is 7.0% (x64)
  and 8.2% (arm64) of the URL-class time (href - loop), so about 93% and 92% of that time is
  outside `ep9_url::parse`, most of it in new - canparse. With a parse of 0 ns, ep9rt / node
  --jitless would still be 1.39 (x64) and 1.10 (arm64). The lever is the boundary: route
  ARCH-PERF-TOOLCHAIN (the perf architecture round that the U5c merge starts, R38 D-16).
- The 2 levers that R38 takes only if the read shows them: URL-VM-LATIN1 (section 5.1, the 2 extra
  passes of the href string) and the IDNA stack arrays (section 10.4, "only if S-A shows it").
  This read does not show either one apart: the href string is inside new - canparse with the 9
  numbers and the URL object, and the ds2 counts are not split by entry kind.

## The A-1 read (row BOUNDARY-SPLIT-READ)

The job `vm-a1-job.sh` ran once on ep9-x64 and once on ep9-arm64, both at head f618f97c (branch
m3m17/arch-a1), over the S-B list: 31 paired rounds + 1 warm-up, 10 timed passes per run, 99,999
URLs. Both summaries end `A1-SPLIT DONE rc=0`; both run logs end with job rc 0 and the VM stopped.
Each cell below is copied from the 2 summaries (median [95% interval], as printed). Every number:
provisional (no gate host). The DL row cites the sha256 of the seal file of the run (the sha256 of
the job, its run script, the run and wait logs and every output file of both hosts).

| Item | ep9-x64 | ep9-arm64 |
|---|---|---|
| head (40 hex) | f618f97c91aff405a717cee463b4706030e5fae3 | f618f97c91aff405a717cee463b4706030e5fae3 |
| `vm-a1-job.sh` sha256 | 7d93c3487fefea8723e57dbdea0454abe57e9d02a1f8e8e9f1df8c9ab6b43c2b | 7d93c3487fefea8723e57dbdea0454abe57e9d02a1f8e8e9f1df8c9ab6b43c2b |
| cpu model, cpus | AMD EPYC 9V45 96-Core Processor, 32 | Neoverse-N2, 16 |
| the last line of summary.txt (`A1-SPLIT DONE rc=<n>`) | `A1-SPLIT DONE rc=0` | `A1-SPLIT DONE rc=0` |
| the S-B list: lines kept of the 100,025 DS1 lines | 99999 of the 100025 DS1 lines; dropped: 26 fail on node, 0 fail on ep9rt only, 0 parse to other hrefs | 99999 of the 100025 DS1 lines; dropped: 26 fail on node, 0 fail on ep9rt only, 0 parse to other hrefs |

ns per URL, median [95% interval]; "-": no number here (node has no bench host function; a
paired value between the 2 engines is in the ep9rt column); D: derived, not measured.

| Row | x64 ep9rt | x64 node --jitless | arm64 ep9rt | arm64 node --jitless |
|---|---|---|---|---|
| loop | 8.8 [8.8-8.9] | 13.9 [13.8-13.9] | 15.9 [15.2-16.6] | 30.5 [30.4-30.5] |
| canparse | 151.4 [150.3-152.6] | 179.4 [177.8-180.5] | 253.6 [252.2-255.2] | 330.1 [329.2-330.8] |
| new | 751.5 [746.1-753.8] | 561.4 [557.6-564.6] | 1019.7 [1017.2-1021.5] | 921.5 [915.3-928.1] |
| href | 962.8 [958.1-967.8] | 652.5 [650.3-658.4] | 1275.1 [1272.6-1277.0] | 1089.6 [1082.3-1093.5] |
| s1 | 29.1 [29.0-29.3] | - | 60.6 [59.6-61.2] | - |
| s2 | 47.9 [47.5-48.3] | - | 82.7 [82.2-83.8] | - |
| s3 | 88.9 [88.7-89.0] | - | 161.3 [160.7-161.7] | - |
| s4 | 154.4 [154.1-155.4] | - | 272.5 [271.4-272.9] | - |
| j1 | 228.0 [224.9-230.0] | 90.7 [90.0-91.7] | 386.1 [384.4-387.5] | 206.0 [205.8-206.5] |
| j2 | 150.2 [149.4-150.9] | 77.3 [76.8-78.0] | 249.0 [247.0-250.0] | 170.8 [170.3-171.4] |
| j3 | 104.5 [104.2-104.9] | 82.7 [82.1-83.1] | 191.3 [191.0-191.5] | 166.8 [166.7-167.0] |
| j4 | 116.1 [115.5-116.9] | 124.8 [123.1-127.2] | 180.9 [179.6-181.4] | 242.8 [241.8-244.0] |
| j5 | 23.9 [23.8-24.2] | 22.9 [22.5-23.2] | 52.4 [51.2-52.9] | 57.6 [57.5-57.7] |
| step 1 = s1 - loop (share of href; + the loop-body difference) | 20.3 [20.1-20.5], 2.1% | - | 44.8 [43.3-45.3], 3.5% | - |
| step 2 = s2 - s1 (share of href) | 18.7 [18.2-19.1], 1.9% | - | 22.3 [21.7-23.7], 1.7% | - |
| step 3 = s3 - s2 (share of href) | 41.0 [40.6-41.5], 4.3% | - | 78.3 [77.2-79.1], 6.1% | - |
| step 4 = s4 - s3 (share of href) | 65.6 [65.0-66.2], 6.8% | - | 111.0 [110.4-111.7], 8.7% | - |
| host part = s4 - loop (share of href; + the loop-body difference) | 145.5 [145.1-146.5], 15.1% | - | 256.3 [255.5-257.0], 20.1% | - |
| node residual = new - j1 - j4 + loop (D; not node's host part alone) | - | 360.1 [355.1-363.2] | - | 503.5 [497.2-507.6] |
| ep9rt host part - node residual (paired; G: a lower bound of the host gap) | -213.5 [-217.1--208.1] | - | -245.1 [-251.8--240.9] | - |
| net j1 = j1 - loop | 219.2 [216.1-221.0] | 76.9 [76.1-77.8] | 370.3 [369.1-371.2] | 175.6 [175.4-176.0] |
| net j2 = j2 - loop | 140.9 [140.3-142.1] | 63.3 [63.0-63.9] | 232.8 [231.7-234.9] | 140.2 [139.8-140.8] |
| net j3 = j3 - loop | 95.7 [95.1-96.0] | 68.7 [68.3-69.0] | 175.3 [174.5-176.1] | 136.3 [136.2-136.6] |
| net j4 = j4 - loop | 107.4 [106.3-108.0] | 111.0 [109.3-113.2] | 164.5 [163.9-165.7] | 212.2 [211.3-213.6] |
| net j5 = j5 - loop | 15.1 [15.0-15.4] | 8.8 [8.6-9.4] | 35.9 [34.6-37.0] | 27.1 [27.0-27.3] |
| gap j1: net ep9rt - net node (paired) | 142.2 [139.1-143.9] | - | 194.8 [192.8-195.4] | - |
| gap j2 | 77.9 [77.4-79.6] | - | 92.2 [91.8-94.1] | - |
| gap j3 | 27.0 [26.0-27.7] | - | 38.7 [38.1-39.2] | - |
| gap j4 | -3.4 [-6.1--1.5] | - | -47.4 [-49.0--46.5] | - |
| gap j5 | 6.2 [5.9-6.5] | - | 8.7 [7.4-10.0] | - |
| j1 - j2 (the private names) | 76.4 [74.9-79.2] | 13.6 [12.5-15.0] | 136.9 [135.8-137.7] | 35.1 [34.8-36.3] |
| s1 - j5 (a host call over a JS call) | 5.1 [5.0-5.5] | - | 8.6 [7.4-9.3] | - |
| closure: pred / href [interval], IQR | 0.5993 [0.5928-0.6007] IQR 2.2% | - | 0.7704 [0.7685-0.7724] IQR 0.8% | - |
| closure: residual href - pred (ns) | 385.9 [382.3-392.8] | - | 293.1 [290.6-295.7] | - |
| closure: word | fails (the median is outside 0.95-1.05) | - | fails (the median is outside 0.95-1.05) | - |
| closure against new (information) | 0.6414 [0.6362-0.6446] IQR 1.7% | - | 0.7909 [0.7892-0.7936] IQR 1.1% | - |
| bench build check: ep9rt-default href / ep9rt href | 1.0023 [0.9958-1.0082] IQR 1.9% | - | 1.0084 [1.0030-1.0111] IQR 1.1% | - |

The closure, as printed (R39 ticket A-1 asks for "holds" on both hosts): x64 pred / href 0.5993
"fails", arm64 0.7704 "fails" (the median is outside 0.95-1.05 on both hosts). The residual
href - pred is 385.9 [382.3-392.8] ns on x64 and 293.1 [290.6-295.7] ns on arm64. So the
acceptance of A-1 is not met. The word is stated once: no run is repeated to reach "holds". The
parts of the split hold about 60% (x64) and 77% (arm64) of href (D: pred / href); the known small
biases above are each a few interpreter steps (G), far below the residual. What the residual holds
is not measured here: it is the open item of this read. The bench build check (information):
ep9rt-default href / ep9rt href is 1.0023 [0.9958-1.0082] on x64 and 1.0084 [1.0030-1.0111] on
arm64.

What the split shows (D, from this data only; each line names the form of R39 section 2.4 it
feeds: B-1 and B-2 = ticket A-3, B-3 = ticket A-2, B-4 = E8, B-6 only if step 1 shows it; each
pair of numbers is x64, then arm64):

- A-2 (form B-3, the JS class shape; j1 - j2 also feeds B-4 = E8): j1, the construct, is the
  largest twin on ep9rt (net 219.2 and 370.3 ns) and has the largest paired gap to node --jitless
  (142.2 and 194.8 ns). Its private premium j1 - j2 is 76.4 and 136.9 ns on ep9rt, 13.6 and 35.1
  on node. j3, the href getter, has a gap of 27.0 and 38.7 ns. j4, the context copy, costs 107.4
  and 164.5 ns on ep9rt but is under node's j4 (gap -3.4 and -47.4 ns).
- A-3 (forms B-1 and B-2): step 4, the 9 numbers and the href string, is the largest of the 4
  steps on both hosts: 65.6 and 111.0 ns, 6.8% and 8.7% of href. This data does not split it
  between B-1 (the 9 `set_index` calls) and B-2 (the href string).
- B-6: step 1 does not show it. Step 1 is 20.3 and 44.8 ns (2.1% and 3.5% of href, with the
  loop-body difference), and a host call costs 5.1 and 8.6 ns more than an empty JS call (s1 - j5).
- Steps 2 and 3 feed no form of R39 section 2.4: step 2 (flatten, view, ASCII scan) is 18.7 and
  22.3 ns, step 3 (`ep9_url::parse`) 41.0 and 78.3 ns (4.3% and 6.1% of href).
- The host part against node: the node residual (360.1 and 503.5 ns) is at least node's host part
  (G), so ep9rt host part - node residual (-213.5 and -245.1 ns), a lower bound of the host gap, is
  below 0. This data does not show whether ep9rt's host part is slower than node's.

## The URL-PARSE-SPEED read (row URL-SPEED-READ-2)

The job of row URL-SPEED-PREREG-4 (`vm-speed-job.sh`, sha256
357453f787b20940eedf6a95fc4239c71ffc4165631e91920787e34946167c6e) ran once on ep9-x64 and once on
ep9-arm64, both at head fcac3a08 (the m3/m17 line with URL A, B, C, E and F). Both summaries end
`URL-SPEED DONE rc=0`; both run logs end with job rc 0 and the VM stopped. Each cell below is
copied from the 2 summaries, as printed; a script checks that each cell is found at its place in
the summary of its host. Every number: provisional (no gate host). The DL row cites the sha256 of
the seal file of the run (the sha256 of the job, its run script, the run and wait logs and every
output file of both hosts). Harness work is close, not equal: the C side makes 2 more API calls per
entry (the lists in "The speed read (phase U5c)").

The run (CHECK: the entries that parse and the bytes of their hrefs, per set and side, over every
measured sample):

| Item | ep9-x64 | ep9-arm64 |
|---|---|---|
| head (40 hex) | fcac3a08af2917a4f18fa90483df8d428c45be4e | fcac3a08af2917a4f18fa90483df8d428c45be4e |
| `vm-speed-job.sh` sha256 | 357453f787b20940eedf6a95fc4239c71ffc4165631e91920787e34946167c6e | 357453f787b20940eedf6a95fc4239c71ffc4165631e91920787e34946167c6e |
| host: arch, cpus, cpu model | x86_64, 32 cpus, AMD EPYC 9V45 96-Core Processor | aarch64, 16 cpus, Neoverse-N2 |
| rustc | rustc 1.99.1 (58cf8f9c3 2026-10-13) | rustc 1.99.1 (58cf8f9c3 2026-10-13) |
| node (its ada) | node v24.22.1 (process.versions.ada 4.0.0) | node v24.22.1 (process.versions.ada 4.0.0) |
| the last line of summary.txt | `URL-SPEED DONE rc=0` | `URL-SPEED DONE rc=0` |
| ep9_url SIMD (SIMD-REPORT-URL) | target=x86_64 sse2=yes ssse3=yes neon=no simd128=no url-tabs=ssse3 url-delim=ssse3 url-scan=ssse3 url-pct=ssse3 | target=aarch64 sse2=no ssse3=no neon=yes simd128=no url-tabs=neon url-delim=neon url-scan=neon url-pct=neon |
| CHECK ds1 (ok/hrefbytes) | ep9_url 99999/8688500; ada-4.0.0 99999/8688500; ada-4.1.1 99999/8688500  (equal) | ep9_url 99999/8688500; ada-4.0.0 99999/8688500; ada-4.1.1 99999/8688500  (equal) |
| CHECK ds2 (ok/hrefbytes) | ep9_url 634/13566; ada-4.0.0 634/13566; ada-4.1.1 634/13566  (equal) | ep9_url 634/13566; ada-4.0.0 634/13566; ada-4.1.1 634/13566  (equal) |
| CHECK ds3 (ok/hrefbytes) | ep9_url 9/863; ada-4.0.0 9/863; ada-4.1.1 9/863  (equal) | ep9_url 9/863; ada-4.0.0 9/863; ada-4.1.1 9/863  (equal) |
| CHECK ds4 (ok/hrefbytes) | ep9_url 11/810; ada-4.0.0 11/810; ada-4.1.1 11/810  (equal) | ep9_url 11/810; ada-4.0.0 11/810; ada-4.1.1 11/810  (equal) |

The bar (plan section 7 of route URL-PARSE-SPEED, the owner bar of 2026-12-15). S-A' is
ep9_url::parse time per URL / ada C++ 4.1.1 time per URL: 31 paired rounds + 1 warm-up, median [95%
interval] and IQR. "bar met": every set median and the geomean median at most 1.00. The S-C ds4
word "met": ep9_url heap blocks per entry on ds4 at most ada 4.1.1's.

| Item | ep9-x64 | ep9-arm64 |
|---|---|---|
| S-A' ds1 | 0.8935 [0.8855-0.8999] IQR 2.4% | 0.8789 [0.8741-0.8825] IQR 1.6% |
| S-A' ds2 | 0.8438 [0.8419-0.8452] IQR 0.5% | 0.8248 [0.8216-0.8259] IQR 0.5% |
| S-A' ds3 | 1.0238 [1.0144-1.0344] IQR 2.7% | 0.8335 [0.8301-0.8521] IQR 3.0% |
| S-A' ds4 | 0.9550 [0.9481-0.9627] IQR 1.7% | 0.8944 [0.8890-0.8983] IQR 1.1% |
| S-A' geomean (per round, 4 sets) | 0.9282 [0.9257-0.9324] IQR 1.0% | 0.8581 [0.8563-0.8605] IQR 0.7% |
| S-A' geomean of the set medians | 0.9266 | 0.8574 |
| S-A' bar word | bar not met (provisional (no gate host)) | bar met (provisional (no gate host)) |
| S-C ds4 bar word | met (provisional (no gate host)) | met (provisional (no gate host)) |

Per set. S-A times: median ns per entry and ns per byte (31 rounds, cpu 1). Ir: cachegrind
--cache-sim=no (user mode), per entry. S-C: DHAT heap blocks and bytes per entry (the same on both
hosts).

| Item | ep9-x64 | ep9-arm64 |
|---|---|---|
| S-A times ds1 | ep9_url 51.6 ns, 0.594 ns/B; ada-4.0.0 96.4 ns, 1.110 ns/B; ada-4.1.1 57.5 ns, 0.662 ns/B | ep9_url 85.0 ns, 0.979 ns/B; ada-4.0.0 151.8 ns, 1.747 ns/B; ada-4.1.1 96.8 ns, 1.115 ns/B |
| S-A times ds2 | ep9_url 124.0 ns, 4.705 ns/B; ada-4.0.0 158.0 ns, 5.995 ns/B; ada-4.1.1 146.9 ns, 5.576 ns/B | ep9_url 218.9 ns, 8.308 ns/B; ada-4.0.0 270.6 ns, 10.269 ns/B; ada-4.1.1 265.7 ns, 10.082 ns/B |
| S-A times ds3 | ep9_url 42.6 ns, 0.444 ns/B; ada-4.0.0 103.9 ns, 1.084 ns/B; ada-4.1.1 41.7 ns, 0.435 ns/B | ep9_url 76.2 ns, 0.795 ns/B; ada-4.0.0 174.9 ns, 1.824 ns/B; ada-4.1.1 91.4 ns, 0.954 ns/B |
| S-A times ds4 | ep9_url 68.7 ns, 0.935 ns/B; ada-4.0.0 96.2 ns, 1.309 ns/B; ada-4.1.1 72.0 ns, 0.980 ns/B | ep9_url 117.2 ns, 1.595 ns/B; ada-4.0.0 173.6 ns, 2.363 ns/B; ada-4.1.1 131.2 ns, 1.786 ns/B |
| Ir per entry ds1 | ep9_url 897.0 Ir, 10.328 Ir/B; ada-4.0.0 1874.8 Ir, 21.585 Ir/B; ada-4.1.1 1094.8 Ir, 12.604 Ir/B | ep9_url 779.7 Ir, 8.977 Ir/B; ada-4.0.0 1969.3 Ir, 22.672 Ir/B; ada-4.1.1 1074.8 Ir, 12.375 Ir/B |
| Ir per entry ds2 | ep9_url 2560.7 Ir, 97.186 Ir/B; ada-4.0.0 2813.3 Ir, 106.771 Ir/B; ada-4.1.1 2778.7 Ir, 105.459 Ir/B | ep9_url 2294.5 Ir, 87.081 Ir/B; ada-4.0.0 2862.9 Ir, 108.653 Ir/B; ada-4.1.1 2773.3 Ir, 105.253 Ir/B |
| Ir per entry ds3 | ep9_url 913.6 Ir, 9.527 Ir/B; ada-4.0.0 2279.4 Ir, 23.772 Ir/B; ada-4.1.1 1123.3 Ir, 11.715 Ir/B | ep9_url 785.6 Ir, 8.192 Ir/B; ada-4.0.0 2354.4 Ir, 24.554 Ir/B; ada-4.1.1 1096.4 Ir, 11.435 Ir/B |
| Ir per entry ds4 | ep9_url 1430.0 Ir, 19.468 Ir/B; ada-4.0.0 2152.4 Ir, 29.302 Ir/B; ada-4.1.1 1601.2 Ir, 21.798 Ir/B | ep9_url 1270.7 Ir, 17.300 Ir/B; ada-4.0.0 2242.3 Ir, 30.526 Ir/B; ada-4.1.1 1582.9 Ir, 21.550 Ir/B |
| Ir ratio ds1 | ep9_url/ada-4.0.0 0.4785, ep9_url/ada-4.1.1 0.8194 | ep9_url/ada-4.0.0 0.3959, ep9_url/ada-4.1.1 0.7254 |
| Ir ratio ds2 | ep9_url/ada-4.0.0 0.9102, ep9_url/ada-4.1.1 0.9216 | ep9_url/ada-4.0.0 0.8015, ep9_url/ada-4.1.1 0.8274 |
| Ir ratio ds3 | ep9_url/ada-4.0.0 0.4008, ep9_url/ada-4.1.1 0.8133 | ep9_url/ada-4.0.0 0.3336, ep9_url/ada-4.1.1 0.7165 |
| Ir ratio ds4 | ep9_url/ada-4.0.0 0.6644, ep9_url/ada-4.1.1 0.8931 | ep9_url/ada-4.0.0 0.5667, ep9_url/ada-4.1.1 0.8028 |
| S-C ds1 (blocks per entry, bytes) | ep9_url 1.134 blocks, 196.6 B; ada-4.0.0 2.018 blocks, 178.2 B; ada-4.1.1 2.031 blocks, 178.7 B | ep9_url 1.134 blocks, 196.6 B; ada-4.0.0 2.018 blocks, 178.2 B; ada-4.1.1 2.031 blocks, 178.7 B |
| S-C ds2 (blocks per entry, bytes) | ep9_url 1.265 blocks, 172.8 B; ada-4.0.0 2.538 blocks, 144.6 B; ada-4.1.1 2.524 blocks, 143.9 B | ep9_url 1.265 blocks, 172.8 B; ada-4.0.0 2.538 blocks, 144.6 B; ada-4.1.1 2.524 blocks, 143.9 B |
| S-C ds3 (blocks per entry, bytes) | ep9_url 1.111 blocks, 185.0 B; ada-4.0.0 2.000 blocks, 186.7 B; ada-4.1.1 2.000 blocks, 186.7 B | ep9_url 1.111 blocks, 185.0 B; ada-4.0.0 2.000 blocks, 186.7 B; ada-4.1.1 2.000 blocks, 186.7 B |
| S-C ds4 (blocks per entry, bytes) | ep9_url 1.091 blocks, 185.0 B; ada-4.0.0 2.091 blocks, 172.3 B; ada-4.1.1 2.091 blocks, 170.5 B | ep9_url 1.091 blocks, 185.0 B; ada-4.0.0 2.091 blocks, 172.3 B; ada-4.1.1 2.091 blocks, 170.5 B |

Information, not the done line: S-A against ada C++ 4.0.0 (the R38 aim: geomean at most 1.00, no
set above 1.10); S-B (ep9rt / node 24.22.1, new URL(s).href over the S-B list, 31 paired rounds, 10
timed passes); the boundary workloads (ep9rt, the S-B list, 15 rounds, ns per URL, median [95%
interval]; the steps are API differences).

| Item | ep9-x64 | ep9-arm64 |
|---|---|---|
| S-A ds1 (/ ada 4.0.0) | 0.5332 [0.5309-0.5363] IQR 1.6% | 0.5594 [0.5529-0.5620] IQR 1.8% |
| S-A ds2 (/ ada 4.0.0) | 0.7842 [0.7831-0.7854] IQR 0.5% | 0.8088 [0.8076-0.8100] IQR 0.4% |
| S-A ds3 (/ ada 4.0.0) | 0.4075 [0.4063-0.4124] IQR 2.1% | 0.4369 [0.4339-0.4483] IQR 3.7% |
| S-A ds4 (/ ada 4.0.0) | 0.7151 [0.7129-0.7178] IQR 1.1% | 0.6765 [0.6738-0.6774] IQR 0.8% |
| S-A geomean (per round, 4 sets) | 0.5929 [0.5884-0.5949] IQR 1.2% | 0.6050 [0.6034-0.6069] IQR 0.7% |
| S-A word | aim met (provisional (no gate host)) | aim met (provisional (no gate host)) |
| S-B list | 99999 of the 100025 DS1 lines; dropped: 26 fail on node, 0 fail on ep9rt only, 0 parse to other hrefs | 99999 of the 100025 DS1 lines; dropped: 26 fail on node, 0 fail on ep9rt only, 0 parse to other hrefs |
| S-B ep9rt / node-jitless | 1.4803 [1.4738-1.4875] IQR 1.7% | 1.1826 [1.1766-1.1890] IQR 1.4% |
| S-B word | aim not met (provisional (no gate host)) | aim not met (provisional (no gate host)) |
| S-B ep9rt / node | 3.8856 [3.8285-3.9031] IQR 2.2% | 3.0776 [3.0657-3.0898] IQR 1.1% |
| S-B ns per URL | ep9rt 970.3 [965.3-974.5]; node-jitless 656.0 [652.2-659.4]; node 251.0 [248.6-251.9] | ep9rt 1283.4 [1278.7-1286.6]; node-jitless 1086.5 [1076.9-1092.5]; node 415.6 [414.4-419.0] |
| boundary loop | 8.7 [8.7-8.8] | 15.1 [14.7-15.6] |
| boundary canparse | 146.7 [145.4-148.2] | 239.3 [238.7-240.5] |
| boundary new | 760.4 [754.4-763.5] | 1016.1 [1010.4-1018.3] |
| boundary href | 972.4 [967.3-982.1] | 1279.5 [1277.0-1284.8] |
| boundary step canparse - loop (call + view + can_parse) | 137.9 [136.7-139.5] | 224.7 [223.2-225.8] |
| boundary step new - canparse (parse - can_parse + 9 numbers + href string + URL object) | 613.9 [608.3-616.5] | 775.1 [771.4-777.8] |
| boundary step href - new (getter + checksum) | 214.2 [206.9-221.9] | 266.5 [263.4-269.4] |

The words, as printed: S-A' x64 "bar not met", arm64 "bar met"; S-C ds4 "met" on both hosts. So
the done line of plan section 7 (both hosts, one head) is not met. One cell of the bar is above
1.00: x64 ds3, 1.0238 [1.0144-1.0344]. The run has rc 0, so it is the read (plan 7): no run is
repeated, and a new try needs a new head and a new prereg row.

What the read shows (D, from this data only):

- x64 ds3 is a time miss with fewer instructions: ep9_url runs 913.6 Ir per entry against ada
  4.1.1's 1123.3 (Ir ratio 0.8133), but takes 42.6 ns per entry against 41.7. So the miss is the
  cycles per instruction, not the work. On arm64 the same set is 0.8335 (Ir ratio 0.7165). Next:
  PR G of route URL-PARSE-SPEED (x64 ds3 time; a profile first).
- S-C: each count holds the result object of the entry, so a parse makes blocks - 1 (ds3 and ds4
  have no base): ds3 0.111 and ds4 0.091 per parse; ada 4.1.1 1.000 and 1.091 (the inline href
  of row URL-SPEED-HREF).
- S-B and the boundary parts are information: they read the line before ARCH A-2 (their gap is
  the boundary lever of the ARCH round, not this route).

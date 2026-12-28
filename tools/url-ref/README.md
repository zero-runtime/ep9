# url-ref

The reference tools of research 38 section 9.4 (L5, the differential runs of the ada-url port
crates/ep9_url) and of its speed read (section 10, phase U5c; "The speed read" below). Plain
files: no cargo member (the root `Cargo.toml` lists `tools/url-ref` in `exclude`), never built in
CI, never shipped.

Since 2026-12-27 the classes of the URL are Rust code (`crates/ep9_rt/src/web/url/class.rs`, `url_params/`,
`url_pattern/`). Where this file says `lib/url.js` it means the JS form before that day, which is in the
git history: the reads, and the twins j1-j10 of `url-new.js`, are of that form. The modes loop, canparse, new,
href and s1-s4 run on both forms.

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
cargo build --locked --release -p ep9_url --example urldiff
python3 -I tools/url-ref/run-b.py --urldiff target/release/examples/urldiff \
    --ada-ref "$S/ada_ref" --repo . --ucd <Unicode 17.0.0 dir> --out "$S/b-run"
python3 -I tools/url-ref/run-chains.py --urldiff target/release/examples/urldiff \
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
    --urldiff target/release/examples/urldiff --ada-ref "$S/ada_ref" \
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
- U5c ran with the `[profile.release]` copy of `crates/ep9_url/Cargo.toml` (R38 section 4.1, held
  equal to the root one by rt-guards). Since the join (DL RT-JOIN) the root profile is in use.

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
build has no such global. The 9 modes of `url-new.js`:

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

## The A-2 residual and class reads (R39 ticket A-2)

R39 ticket A-2 (route ARCH-PERF-TOOLCHAIN, RA-2 layer 2; R39 section 2.4 form B-3, the JS class
shape of `lib/url.js`) has 2 phases. P1 locates the A-1 residual (href - pred: 385.9 ns on ep9-x64
and 293.1 ns on ep9-arm64, "The A-1 read") by part and gives the twin bound of each class change.
P2 makes the changes that the P1 rule takes, one commit each, and reads them. Every number is
"provisional (no gate host)". The hosts are ep9-x64 and ep9-arm64 (the orchestrator's VM jobs,
never the Mac, never inside a gate window). The reads go in the sections after this one, written
after their data.

What the A-1 twins leave out (read in the code): `lib/url.js` re-defines 14 members of
`URL.prototype` (toString, href, ..., toJSON) and the statics canParse and parse as enumerable,
in the 2 `ObjectDefineProperties` calls after `class URL`. A class member is defined not
enumerable, so each of these is an attribute change of an existing key, and ep9_vm then moves
`URL.prototype` and `URL` to dictionary mode (`own_define` in `crates/ep9_vm/src/props.rs`). A
dictionary-mode constructor never hits the construct IC, so every `new URL` is a cold construct
(U1). An accessor on a dictionary-mode holder takes the SLOW handler of the named-load IC, so every
`.href` is a generic lookup (U2), and `URL.canParse` is a SLOW get too (U5). The A-1 twins j1 and
j3 are fast classes: they hold none of the 3.

The 11 modes of `url-new.js` ("dict": a class after the same 2 moves; j8, j9, j10 and j16 need
`ep9UrlBench`, the others run on ep9rt and node). The dict class of j6, j7 and j9 has the members of
`URL.prototype` in `lib/url.js`'s order (stub bodies off the timed path), so its prototype has 16
keys at the move, as `URL.prototype` does. ep9_vm gives a dictionary of more than 8 keys a hash
index (PROPS_INDEXED) and a smaller one a linear scan, so the `.href` lookup of j7 and j9 is the
one url.js pays (speed.test.mjs NA8 checks the keys against url_basics.out).

```text
 mode  each URL s (u = urls[i])                    isolates
 j6    new A2TwinPrivateDict(s)                    U1 = j6 - j1: a cold construct of a dict class,
                                                   against j1's IC hit
 j7    ringDict[i & 15].href + the checksum        U2 = j7 - j3: a SLOW accessor get on a dict
                                                   prototype, against j3's GETTER hit
 j8    ep9UrlBench.parse(u), new A1TwinPrivate(u), I = j8 - pred: the 4 parts run together in
       new TwinContext(u), ring[i & 15].href +     one loop body
       the checksum
 j9    j8 with A2TwinPrivateDict and ringDict      X = j9 - j8 - U1 - U2: U1 and U2 inside the one
                                                   body, beyond their separate values
 j10   new A2CopyURL(s).href + the checksum: a     N = j10 - j9: what the real path does beyond
       copy of lib/url.js's S-B path (URLContext,  the twins; L = href - j10: the real URL beyond
       setURLContextFromBinding, class URL and     its copy
       both moves; ep9UrlBench.parse as n.parse)
 j11   A2StaticDict.canParse(s)                    with j12, U5 = j11 - j12: the SLOW static get
                                                   that the canparse cell pays
 j12   A2StaticFast.canParse(s)                    the fast base of U5
 j13   new TwinContextInline(s)                    URLContext in the C1 form (it stores its 10
                                                   fields itself): C1 bound = j4 - j13
 j14   new A2TwinMin(s)                            S-MIN construct: 1 private field, no brand, a
                                                   new 12-field state in the C1 form
 j15   ringMin[i & 15].href + the checksum         S-MIN getter: a try-wrapped #context get, an IC
                                                   flag check, the href load
 j16   j8 with ep9UrlBench.echo in place of parse  I0: I without the Rust parse and the href string
```

j8, j9 and j16 write each part in the call form of its own mode. The check lines: j6 and j11-j14
count the URLs; j7 and j15 print j3's line; j8, j9 and j16 count 3 per URL plus j3's sum, with
j3's mix; j10 prints href's sum and mix.

How the residual splits, per round r from the raw ns of the cells of that round (paired by round
id, the A-1 rule; ns per URL only at the end):

```text
 pred_r       = s4 + (j1 - loop) + (j4 - loop) + (j3 - loop)         (the A-1 closure)
 href - pred  = I + U1 + U2 + X + N + L                               exact in each round
   U1 = j6 - j1               the cold construct
   U2 = j7 - j3               the SLOW accessor get
   I  = j8 - pred             the 4 parts run together in one loop body
   X  = j9 - j8 - U1 - U2     U1 and U2 inside that body, beyond their separate values
   N  = j10 - j9              what the copy of the real path does beyond the twins
   L  = href - j10            the real URL beyond its copy
 also U5 = j11 - j12, and I0 = j16 - (s1 + (j1 - loop) + (j4 - loop) + (j3 - loop))
```

The terms telescope, so the identity holds in each round; the medians need not add up. node
--jitless has no bench host function, so it gets U1, U2 and U5 only (information).

The A-2 closure (R39 2.5's check, with the run-together term and the 2 dictionary terms added):

```text
 pred2 = j8 + (j6 - j1) + (j7 - j3)        (= pred + I + U1 + U2, per round)
 word on pred2 / href: holds | marginal | fails | no word   (the A-1 words, the 5% bound)
 left over: href - pred2 = X + N + L
```

The A-1 closure line still prints in the A-1 block. The copy check j10 / href is information.

The twin bounds: the ns that a change should take off each API step, per round (node --jitless's
value is information):

| Change | In lib/url.js | new - canparse | href - new |
|---|---|---|---|
| F-1 | add the URL members once with their final attributes (no re-define): URL and URL.prototype stay fast | U1 - U5 (also: new - loop U1, canparse - loop U5) | U2 |
| C1 | URLContext stores its 10 fields itself (no setURLContextFromBinding call) | j4 - j13 | none |
| S-MIN | 1 private field (#context), no private method; the state holds the URLSearchParams link | j1 + j13 - j14 - loop | j3 - j15 |

F-1 also makes canparse cheaper (the `URL.canParse` load), so new - canparse falls by U1 - U5, not
U1.

The P1 rule (set before the data):

- A change goes into P2 when its word is "in" on both hosts. On one host the word is "in" when one
  of its bounds has a 95% interval whose lower end is above 0; "out" when none has and each bound
  has an interval; "no word" when a bound has no number or no interval (C1 has 1 bound, the
  others 2; a missing bound never gives "out").
- The order stays F-1, C1, S-MIN. A change that is out is left out; the rest keep their order.
- No change in: P2 makes only the tests, and the ticket closes with "not met: no change has a twin
  bound above 0".
- The closure word does not gate P2. If it is not "holds", the read row names the largest median
  of X, N and L as the part still not located; work on it is outside A-2.
- S-MIN without C1 keeps the `setURLContextFromBinding` call and adds its 2 fields after it; its
  bound formula is the same (the context cost cancels in it).

Known small biases (each a few interpreter steps, G), besides the A-1 ones:

- The loop bookkeeping (D; speed.test.mjs NA9 checks it on an additive cost model). A `- loop`
  takes off a whole loop cell: the loop step, the `urls[i]` load and the body
  `sum += urls[i].length` (a `.length` get and an add). pred has 3 of them, and j3 loads no
  `urls[i]`, so pred keeps 1 loop step and no `urls[i]` load, less 3 bodies. j8 keeps 1 loop step
  and 1 `urls[i]` load. So I and I0 are biased up by one `urls[i]` load and 3 x (a `.length` get
  and an add). j9 counts 3 times per URL (`if (...) sum++`) and j10 does not count, so N is biased
  down by 3 count steps. These 2 are the A-1 closure's own bookkeeping: href - pred holds both.
  The S-MIN new - canparse bound keeps 1 count step less 1 loop body (its sign is not known). U1,
  U2, U5, X, L, the F-1 and C1 bounds and the S-MIN href - new bound pair bodies of the same form,
  so the bookkeeping cancels in them.
- j10 reaches its class through `A2CopyURL` and its host function through `copyN`, where the real
  path uses `URL` and `n` (`n` has 11 entries; both are IC hits).
- j15's ring objects get their state by `withContext` after the constructor made one.
- Each ring, as j3's, holds 16 objects that stay hot.

The probe job is `vm-a2-job.sh probe <head>` and its runner `run-a2.sh` (outside the repo, as
`vm-a1-job.sh`). After the A-1 steps (preflight, inputs, the 3 builds, P6, the sets and the S-B
list) it runs one paired cells run of 41 cells:

```text
 engine         modes                                                       cells
 ep9rt          loop, canparse, new, href, s1-s4, j1-j16 (url-bench build)  24
 node-jitless   loop, canparse, new, href, j1-j7, j11-j15                   16
 ep9rt-default  href (the bench build check)                                 1
```

31 measured rounds + 1 warm-up, 10 timed passes per run, `--expect-from ep9rt`, no other azbox
job before or during the cells. `speed.mjs summary --split probe.json --residual probe.json`
prints the A-1 block, then the A-2 block. The last line is `A2-PROBE DONE rc=<n>`.

The classes read (phase P2; its code comes with P2). One ep9rt `--features url-bench` build per
variant: v0 is the url.js of the base, then one variant per kept change in order (F-1, C1,
S-MIN), each built from its own url.js blob. One paired cells run: every variant runs loop,
canparse, new and href; v0 also runs the twins (j1, j3, j4, j6, j7, j11-j15), so each bound pairs
with each fall by round; node --jitless and ep9rt-default as in the probe. Per change k:

- the fall of new - canparse and href - new from v(k-1) to vk, and d = fall - bound: met (median
  at least 0), short (median below 0, the interval's upper end at least 0), not met (the upper end
  below 0), no bound, no word;
- K1: the href cell falls (the fall's interval is above 0);
- K2: no other cell rises past its interval (for loop, canparse, new and href, the median of vk is
  at most the upper end of v(k-1)'s interval);
- the total from v0 to vN with the bounds of the kept kinds summed per round; S-B per variant
  (href against node --jitless); sbFall = href of vN / href of v0, "falls" when the interval's
  upper end is below 1.

Then, untimed and after the cells, WPT `url` with a shim runner (information-grade): per file and
META variant, the PASS names of each variant must equal v0's. The last line is
`A2-CLASSES DONE rc=<n>`.

The keep rule per change, on both hosts: K1, K2, K3 (the WPT url pass names equal v0's) and K4
(the node:url and ep9_rt URL tests end rc 0 on the VM queue). A change that fails is reverted (a
signed `git revert`); then a confirm read of v0 against the head, once.

The ticket words (one each, both hosts): new - canparse and href - new fall by at least the twin
bound (the total d: "met"; "short" is reported as short); S-B falls (sbFall); the WPT url pass
count stays equal; the node:url tests keep their results (the VM queue and the CI rt job); the
visible behaviour of the URL class stays (the e2e programs url_shape, url_basics, url_errors,
url_search_params and url_clone, and the null-receiver Rust test); the R-C job reads 0 changed
handlers.

## The A-2 probe read (row BOUNDARY-JS-PROBE-READ)

The job `vm-a2-job.sh probe` ran once on ep9-x64 and once on ep9-arm64, both at head 77ed7e6e
(branch m3m17/arch-a2), over the S-B list (99999 of the 100025 DS1 lines on both hosts): one paired
cells run of 41 cells, 31 paired rounds + 1 warm-up, 10 timed passes per run, 99,999 URLs. Both
summaries end `A2-PROBE DONE rc=0`; both run logs end with job rc 0 and the VM stopped. Each cell
below is copied from the A-2 block of the 2 summaries (median [95% interval], as printed). Every
number: provisional (no gate host). The DL row cites the sha256 of the seal file of the run (the
sha256 of the job, its run script, the run and wait logs and every output file of both hosts).

| Item | ep9-x64 | ep9-arm64 |
|---|---|---|
| head (40 hex) | 77ed7e6e190309e1b6e99941445571b26e16ea33 | 77ed7e6e190309e1b6e99941445571b26e16ea33 |
| `vm-a2-job.sh` sha256 | f9eab329bdffab1f5ecfbe9c8f7a7767fd8ab7415180feec44623404c54c5013 | f9eab329bdffab1f5ecfbe9c8f7a7767fd8ab7415180feec44623404c54c5013 |
| cpu model, cpus | AMD EPYC 9V45 96-Core Processor, 32 | Neoverse-N2, 16 |
| the last line of summary.txt (`A2-PROBE DONE rc=<n>`) | `A2-PROBE DONE rc=0` | `A2-PROBE DONE rc=0` |

ns per URL, median [95% interval]; node --jitless only where it has the cells.

| Row | x64 ep9rt | x64 node --jitless | arm64 ep9rt | arm64 node --jitless |
|---|---|---|---|---|
| U1 = j6 - j1 | 49.4 [46.9-52.0] | 0.5 [-0.2-1.8] | 85.7 [83.5-86.2] | -0.0 [-0.5-0.6] |
| U2 = j7 - j3 | 6.2 [5.6-6.9] | 0.0 [-0.3-1.6] | 16.8 [16.3-17.9] | 0.0 [-0.2-0.3] |
| U5 = j11 - j12 | 12.5 [12.3-12.6] | 0.3 [-0.1-0.7] | 43.0 [42.6-43.3] | 0.0 [-0.4-0.9] |
| I = j8 - pred | 256.4 [250.3-258.9] | - | 196.5 [194.6-198.0] | - |
| I0 = j16 - pred(s1) | 221.4 [213.9-224.7] | - | 222.9 [219.8-225.8] | - |
| X = j9 - j8 - U1 - U2 | 81.7 [71.7-88.9] | - | 34.4 [31.5-39.4] | - |
| N = j10 - j9 | -18.9 [-26.0--14.6] | - | -39.2 [-41.4--35.2] | - |
| L = href - j10 | 3.0 [-4.1-9.0] | - | -0.9 [-4.6-1.5] | - |
| closure (A-2): pred2 / href [interval], IQR | 0.9338 [0.9223-0.9393] IQR 2.4% | - | 1.0025 [1.0000-1.0053] IQR 0.7% | - |
| closure (A-2): href - pred2 (ns) | 63.2 [57.4-73.7] | - | -3.1 [-6.8--0.0] | - |
| closure (A-2): word | fails (the median is outside 0.95-1.05) | - | holds (within 5%) | - |
| copy check: j10 / href (information) | 0.9968 [0.9904-1.0044] IQR 2.0% | - | 1.0007 [0.9988-1.0036] IQR 0.5% | - |
| F-1 bound new - canparse (U1 - U5) | 37.1 [34.5-39.6] | 0.7 [-0.4-1.5] | 42.4 [40.1-43.1] | -0.4 [-1.0-0.6] |
| F-1 bound href - new (U2) | 6.2 [5.6-6.9] | 0.0 [-0.3-1.6] | 16.8 [16.3-17.9] | 0.0 [-0.2-0.3] |
| C1 bound new - canparse (j4 - j13) | 7.5 [6.6-8.2] | 7.3 [3.8-12.7] | 10.9 [10.0-11.4] | 18.1 [17.6-19.6] |
| S-MIN bound new - canparse (j1 + j13 - j14 - loop) | -8.4 [-10.0--4.5] | -9.4 [-11.8--5.8] | 4.1 [0.9-6.5] | 11.6 [9.9-12.6] |
| S-MIN bound href - new (j3 - j15) | 24.2 [23.3-24.7] | 16.8 [16.4-17.9] | 35.2 [34.7-36.2] | 29.0 [28.8-29.2] |
| P2 word F-1 | in | - | in | - |
| P2 word C1 | in | - | in | - |
| P2 word S-MIN | in | - | in | - |

P2 takes (the P1 rule: "in" on both hosts): F-1, C1 and S-MIN, all 3, in the plan order. Each pair
of numbers is x64 / arm64, ns per URL, median [95% interval]:

- F-1: in by both bounds on both hosts: new - canparse (U1 - U5) 37.1 [34.5-39.6] / 42.4
  [40.1-43.1]; href - new (U2) 6.2 [5.6-6.9] / 16.8 [16.3-17.9].
- C1: in by its one bound on both hosts: new - canparse (j4 - j13) 7.5 [6.6-8.2] / 10.9
  [10.0-11.4].
- S-MIN: in by its href - new bound (j3 - j15) on both hosts: 24.2 [23.3-24.7] / 35.2
  [34.7-36.2]. Its new - canparse bound (j1 + j13 - j14 - loop) is -8.4 [-10.0--4.5] / 4.1
  [0.9-6.5]: below 0 on x64, so on x64 only the href - new bound puts S-MIN in (the rule needs
  one bound above 0). That bound keeps 1 count step less 1 loop body (the known biases above).

The A-2 closure, as printed: x64 pred2 / href 0.9338 [0.9223-0.9393] "fails" (the median is
outside 0.95-1.05), arm64 1.0025 [1.0000-1.0053] "holds" (within 5%). The residual href - pred2
(= X + N + L per round) is 63.2 [57.4-73.7] ns on x64 and -3.1 [-6.8--0.0] ns on arm64. The word
is stated once: no run is repeated to reach "holds". The closure word does not gate P2. On x64
the largest median of X, N and L is X, 81.7 [71.7-88.9] ns (N -18.9, L 3.0): by the P1 rule it is
the part still not located there, and work on it is outside A-2.

I, the 4 parts run together in one loop body, is the largest term of href - pred on both hosts:
256.4 [250.3-258.9] ns on x64 and 196.5 [194.6-198.0] ns on arm64. No A-2 class change has a twin
bound that holds it, so I is out of A-2: the orchestrator routes it as ARCH-INTERACT-I. I0 (the
same body with `bench.echo`: no Rust parse, no href string) is 221.4 / 222.9 ns (D, from the
medians: 86% / 113% of I, so most of I is there without the parse and the href string).

What else the read shows (D, from this data only):

- L, the real URL beyond its copy, is 3.0 [-4.1-9.0] / -0.9 [-4.6-1.5] ns: its interval holds 0
  on both hosts, so j10, the copy of the S-B path, costs what `new URL(s).href` costs (the copy
  check j10 / href 0.9968 / 1.0007, information).
- node --jitless's U1, U2 and U5 have intervals that hold 0 on both hosts (the largest median is
  0.5 ns): in node --jitless the 2 moves to enumerable show no cost on these paths.

## The A-2 class read (row BOUNDARY-JS-READ)

The job `vm-a2-job.sh classes` ran once on ep9-x64 and once on ep9-arm64, both at head 6491a960
(branch m3m17/arch-a2), over the S-B list (99999 of the 100025 DS1 lines on both hosts), with one
kit of 4 url.js variants (below): one paired cells run of 31 cells, 31 paired rounds + 1 warm-up,
10 timed passes per run, 99,999 URLs; then WPT url, untimed, after the cells. Both summaries end
`A2-CLASSES DONE rc=0`; both run logs end with job rc 0 and the VM stopped. Each cell below is
copied from the 2 summaries (median [95% interval], as printed). Every number: provisional (no
gate host). The DL row cites the sha256 of the seal file of the run (the sha256 of the job, its
run script, the kit, the run and wait logs and every output file of both hosts).

| Item | ep9-x64 | ep9-arm64 |
|---|---|---|
| head (40 hex) | 6491a9602afd4c65836eb78f13265fc3c4696041 | 6491a9602afd4c65836eb78f13265fc3c4696041 |
| `vm-a2-job.sh` sha256 | f0ba7a62e03acae80dc07b0ad61780755d590c1750c730221ca70e3c4915bbf6 | f0ba7a62e03acae80dc07b0ad61780755d590c1750c730221ca70e3c4915bbf6 |
| kit sha256 (variants.txt, url-v0.js..url-v3.js, run-one.cjs, wpt.tgz) | 4fd808d951b5bee1992d7f54cd659d372aa5adec36e1139431a01ae07b2f17bf | 4fd808d951b5bee1992d7f54cd659d372aa5adec36e1139431a01ae07b2f17bf |
| cpu model, cpus | AMD EPYC 9V45 96-Core Processor, 32 | Neoverse-N2, 16 |
| comparator | node v24.22.1 --jitless | node v24.22.1 --jitless |
| form | 31 rounds + 1 warm-up, 10 timed passes per run | 31 rounds + 1 warm-up, 10 timed passes per run |
| the last line of summary.txt (`A2-CLASSES DONE rc=<n>`) | `A2-CLASSES DONE rc=0` | `A2-CLASSES DONE rc=0` |

The variants (the kit's variants.txt; one ep9rt `--features url-bench` build per url.js blob, 4
distinct sha256 on both hosts; P6: `ep9UrlBench` is an object in each of v0..v3 and undefined in
ep9rt-default):

| Variant | url.js blob (as printed) | commit | kind |
|---|---|---|---|
| v0 | 2166b93164de | 2eb090a3 (P2-C0, tests only: the base url.js) | base |
| v1 | 01d612f92c0b | b8d3db14 (P2-C1) | F-1 |
| v2 | 2421da980cb5 | 56b61f9a (P2-C2) | C1 |
| v3 | eb394f794879 | 8930fab6 (P2-C3 9e328b5a and its 3 review fixes; the head's url.js) | S-MIN |

The cells, ns per URL, ep9-x64:

| Engine | loop | canparse | new | href |
|---|---|---|---|---|
| v0 | 8.7 [8.7-8.8] | 144.6 [144.1-144.8] | 734.9 [730.8-737.5] | 946.0 [943.4-951.7] |
| v1 | 8.7 [8.7-8.8] | 131.7 [131.1-132.2] | 622.7 [621.3-627.6] | 813.9 [811.2-816.5] |
| v2 | 8.7 [8.7-8.8] | 131.9 [131.6-133.2] | 611.5 [606.5-617.4] | 816.0 [811.8-823.2] |
| v3 | 8.7 [8.7-8.8] | 133.0 [132.3-133.5] | 558.9 [557.1-570.5] | 719.6 [714.8-728.5] |
| node-jitless | 13.9 [13.9-14.0] | 180.8 [179.7-182.6] | 555.5 [553.4-559.6] | 654.8 [648.2-660.2] |
| ep9rt-default | - | - | - | 716.9 [715.4-718.8] |

The cells, ns per URL, ep9-arm64:

| Engine | loop | canparse | new | href |
|---|---|---|---|---|
| v0 | 15.4 [15.0-15.6] | 242.1 [240.9-243.4] | 997.6 [995.0-1001.0] | 1248.0 [1243.2-1249.1] |
| v1 | 15.3 [14.8-15.6] | 206.5 [205.0-207.2] | 887.0 [884.8-888.5] | 1103.4 [1100.1-1105.8] |
| v2 | 15.3 [15.0-15.6] | 205.6 [204.0-207.6] | 869.4 [867.2-872.3] | 1083.3 [1079.0-1085.8] |
| v3 | 15.7 [15.3-16.1] | 207.4 [205.6-208.7] | 803.9 [801.4-806.7] | 968.0 [963.7-971.8] |
| node-jitless | 30.5 [30.5-30.6] | 330.1 [328.2-331.2] | 916.3 [913.9-923.7] | 1089.2 [1083.7-1096.6] |
| ep9rt-default | - | - | - | 985.1 [982.9-990.9] |

The twins on v0 (the same rounds), ns per URL:

| Twin | ep9-x64 | ep9-arm64 |
|---|---|---|
| j1 | 223.8 [222.1-225.0] | 394.5 [392.9-395.5] |
| j3 | 103.9 [103.2-104.4] | 196.4 [196.1-197.1] |
| j4 | 114.8 [114.1-115.2] | 176.6 [176.1-178.0] |
| j6 | 279.6 [277.2-281.8] | 479.4 [477.7-480.9] |
| j7 | 114.3 [114.0-114.5] | 214.3 [213.7-214.8] |
| j11 | 33.1 [32.9-33.3] | 78.2 [77.6-78.6] |
| j12 | 20.5 [20.5-20.6] | 35.0 [34.9-35.2] |
| j13 | 105.8 [105.6-106.3] | 165.8 [164.6-167.2] |
| j14 | 332.4 [331.5-333.8] | 544.2 [542.4-547.6] |
| j15 | 83.3 [82.7-83.7] | 161.9 [161.5-162.4] |

The steps per variant, ns per URL:

| Step | Variant | ep9-x64 | ep9-arm64 |
|---|---|---|---|
| new - canparse | v0 | 590.5 [586.0-593.6] | 756.3 [753.3-759.2] |
| new - canparse | v1 | 490.9 [489.5-495.8] | 680.3 [679.1-682.2] |
| new - canparse | v2 | 479.6 [473.7-485.1] | 664.3 [662.0-666.2] |
| new - canparse | v3 | 426.2 [424.4-434.2] | 596.4 [594.1-599.6] |
| href - new | v0 | 212.2 [209.4-217.9] | 248.6 [243.2-252.0] |
| href - new | v1 | 188.2 [184.1-195.8] | 215.5 [211.1-220.4] |
| href - new | v2 | 201.8 [195.5-210.0] | 214.1 [209.7-216.2] |
| href - new | v3 | 157.3 [153.2-164.5] | 164.3 [158.9-166.4] |
| new - loop | v0 | 726.1 [722.0-728.5] | 981.6 [979.6-985.9] |
| new - loop | v1 | 614.0 [612.5-618.8] | 871.3 [869.8-873.1] |
| new - loop | v2 | 602.8 [597.8-608.3] | 853.5 [851.9-857.1] |
| new - loop | v3 | 550.2 [548.4-561.1] | 787.9 [786.4-790.7] |
| canparse - loop | v0 | 135.8 [135.3-136.1] | 226.5 [225.6-227.4] |
| canparse - loop | v1 | 122.8 [122.4-123.4] | 191.2 [189.6-191.8] |
| canparse - loop | v2 | 123.1 [122.6-124.2] | 189.9 [188.9-191.5] |
| canparse - loop | v3 | 124.0 [123.6-124.8] | 191.6 [190.3-193.6] |

Per change, v(k-1) -> vk, as printed: the fall of each step against the change's twin bound (d =
fall - bound, and its word), the paired fall of each cell, K1, K2 and the keep word of the job.

| Change | Row | ep9-x64 | ep9-arm64 |
|---|---|---|---|
| F-1 (v0 -> v1) | new - canparse | fall 97.8 [93.7-100.2] vs bound U1 - U5 = 42.8 [41.6-46.8]; d = fall - bound 53.6 [46.1-58.3]: met | fall 74.4 [72.3-79.2] vs bound U1 - U5 = 42.3 [40.7-43.1]; d = fall - bound 32.7 [28.9-37.2]: met |
| F-1 (v0 -> v1) | href - new | fall 26.0 [19.7-29.0] vs bound U2 = 10.7 [9.9-11.0]; d = fall - bound 16.0 [7.9-21.8]: met | fall 33.0 [27.0-37.5] vs bound U2 = 17.9 [17.3-18.3]; d = fall - bound 16.2 [8.1-21.9]: met |
| F-1 (v0 -> v1) | cell falls | loop 0.0 [-0.0-0.0]; canparse 13.0 [12.0-13.6]; new 111.1 [104.4-113.1]; href 132.6 [127.8-139.0] | loop 0.2 [-0.1-0.5]; canparse 36.1 [34.7-37.5]; new 109.8 [107.3-114.2]; href 145.9 [138.9-148.4] |
| F-1 (v0 -> v1) | K1; K2 | yes; yes | yes; yes |
| F-1 (v0 -> v1) | keep word | keep (K1, K2) | keep (K1, K2) |
| C1 (v1 -> v2) | new - canparse | fall 10.4 [5.1-18.1] vs bound j4 - j13 = 8.7 [7.8-9.2]; d = fall - bound 2.2 [-3.0-7.6]: met | fall 15.3 [13.4-18.7] vs bound j4 - j13 = 11.0 [9.9-11.6]; d = fall - bound 3.6 [1.9-9.0]: met |
| C1 (v1 -> v2) | href - new | fall -12.4 [-24.7--4.2] vs no bound; d = fall - bound -: no bound | fall 1.0 [-1.4-7.0] vs no bound; d = fall - bound -: no bound |
| C1 (v1 -> v2) | cell falls | loop -0.0 [-0.0-0.0]; canparse -0.8 [-1.5-0.1]; new 10.6 [4.4-15.4]; href -0.1 [-9.2-3.0] | loop -0.0 [-0.5-0.5]; canparse 0.2 [-1.0-2.8]; new 15.7 [13.9-19.2]; href 19.7 [16.5-23.1] |
| C1 (v1 -> v2) | K1; K2 | no; yes | yes; yes |
| C1 (v1 -> v2) | keep word | revert (K1 or K2 failed: K1: the href fall's interval is not above 0) | keep (K1, K2) |
| S-MIN (v2 -> v3) | new - canparse | fall 51.0 [38.1-60.0] vs bound j1 + j13 - j14 - loop = -11.8 [-12.9--9.4]; d = fall - bound 62.3 [47.5-74.3]: met | fall 66.1 [64.5-69.6] vs bound j1 + j13 - j14 - loop = 1.3 [-1.0-2.8]; d = fall - bound 67.9 [62.9-69.6]: met |
| S-MIN (v2 -> v3) | href - new | fall 46.3 [35.2-59.9] vs bound j3 - j15 = 21.0 [19.9-21.4]; d = fall - bound 26.0 [14.0-37.4]: met | fall 50.0 [45.2-56.0] vs bound j3 - j15 = 34.9 [34.2-35.4]; d = fall - bound 14.4 [12.2-20.9]: met |
| S-MIN (v2 -> v3) | cell falls | loop 0.0 [-0.0-0.0]; canparse -0.2 [-1.6-0.5]; new 49.5 [35.8-59.8]; href 95.1 [88.8-103.7] | loop -0.4 [-0.9-0.2]; canparse -1.9 [-2.7--0.6]; new 64.6 [62.2-69.0]; href 116.5 [114.7-118.6] |
| S-MIN (v2 -> v3) | K1; K2 | yes; yes | yes; no (loop) |
| S-MIN (v2 -> v3) | keep word | keep (K1, K2) | revert (K1 or K2 failed: K2: loop rose past v(k-1)'s interval) |

The total, v0 -> v3 (F-1+C1+S-MIN; the bounds summed per round), as printed:

| Row | ep9-x64 | ep9-arm64 |
|---|---|---|
| new - canparse | fall 159.5 [154.4-166.7] vs bound U1 - U5 + j4 - j13 + j1 + j13 - j14 - loop = 42.0 [37.2-44.1]; d = fall - bound 121.4 [108.7-125.5]: met | fall 157.4 [155.1-162.9] vs bound U1 - U5 + j4 - j13 + j1 + j13 - j14 - loop = 52.7 [50.8-54.0]; d = fall - bound 105.0 [100.8-109.7]: met |
| href - new | fall 55.4 [49.4-60.4] vs bound U2 + j3 - j15 = 31.1 [30.6-31.9]; d = fall - bound 24.0 [16.7-31.5]: met | fall 86.4 [81.4-90.2] vs bound U2 + j3 - j15 = 52.5 [51.6-53.1]; d = fall - bound 33.8 [29.3-37.6]: met |
| cell falls (v0 - v3) | loop 0.0 [-0.0-0.0]; canparse 11.8 [11.3-12.4]; new 171.4 [166.2-178.5]; href 223.6 [220.0-231.0] | loop -0.1 [-0.9-0.3]; canparse 35.0 [32.7-36.3]; new 192.0 [187.9-196.1]; href 277.7 [273.2-283.8] |
| K1; K2 | yes; yes | yes; no (loop) |

S-B (href against node --jitless) per variant, the S-B fall and the bench build check, as printed:

| Row | ep9-x64 | ep9-arm64 |
|---|---|---|
| S-B v0 / node-jitless | 1.4500 [1.4373-1.4645] IQR 2.3% | 1.1438 [1.1381-1.1521] IQR 1.6% |
| S-B v1 / node-jitless | 1.2428 [1.2313-1.2531] IQR 2.6% | 1.0118 [1.0080-1.0190] IQR 1.6% |
| S-B v2 / node-jitless | 1.2512 [1.2296-1.2659] IQR 3.4% | 0.9940 [0.9902-1.0008] IQR 1.5% |
| S-B v3 / node-jitless | 1.0951 [1.0909-1.1157] IQR 2.5% | 0.8882 [0.8844-0.8940] IQR 1.5% |
| S-B fall: href v3 / href v0 | 0.7612 [0.7555-0.7664] IQR 1.9%; word: falls | 0.7761 [0.7732-0.7801] IQR 1.1%; word: falls |
| bench build check: ep9rt-default href / v3 href (information) | 0.9942 [0.9872-1.0036] IQR 2.1% | 1.0181 [1.0149-1.0228] IQR 1.0% |

WPT url (untimed, after the cells; the shim runner is information-grade). The 30 WPT lines are
byte-equal on both hosts; each is copied as printed:

| File (META variant) | ep9-x64 and ep9-arm64 |
|---|---|
| IdnaTestV2-removed | v0 PASS 21 of 21; v1 PASS 21 of 21 (equal); v2 PASS 21 of 21 (equal); v3 PASS 21 of 21 (equal) |
| IdnaTestV2 | v0 PASS 2671 of 2671; v1 PASS 2671 of 2671 (equal); v2 PASS 2671 of 2671 (equal); v3 PASS 2671 of 2671 (equal) |
| historical | v0 PASS 7 of 7; v1 PASS 7 of 7 (equal); v2 PASS 7 of 7 (equal); v3 PASS 7 of 7 (equal) |
| idlharness | v0 PASS 77 of 77; v1 PASS 77 of 77 (equal); v2 PASS 77 of 77 (equal); v3 PASS 77 of 77 (equal) |
| url-constructor_include=file | v0 PASS 137 of 137; v1 PASS 137 of 137 (equal); v2 PASS 137 of 137 (equal); v3 PASS 137 of 137 (equal) |
| url-constructor_include=javascript | v0 PASS 13 of 13; v1 PASS 13 of 13 (equal); v2 PASS 13 of 13 (equal); v3 PASS 13 of 13 (equal) |
| url-constructor_include=mailto | v0 PASS 14 of 14; v1 PASS 14 of 14 (equal); v2 PASS 14 of 14 (equal); v3 PASS 14 of 14 (equal) |
| url-constructor_exclude=_file_javascript_mailto_ | v0 PASS 740 of 740; v1 PASS 740 of 740 (equal); v2 PASS 740 of 740 (equal); v3 PASS 740 of 740 (equal) |
| url-origin | v0 PASS 416 of 416; v1 PASS 416 of 416 (equal); v2 PASS 416 of 416 (equal); v3 PASS 416 of 416 (equal) |
| url-searchparams | v0 PASS 4 of 4; v1 PASS 4 of 4 (equal); v2 PASS 4 of 4 (equal); v3 PASS 4 of 4 (equal) |
| url-setters-stripping | v0 PASS 260 of 260; v1 PASS 260 of 260 (equal); v2 PASS 260 of 260 (equal); v3 PASS 260 of 260 (equal) |
| url-setters_include=file | v0 PASS 22 of 22; v1 PASS 22 of 22 (equal); v2 PASS 22 of 22 (equal); v3 PASS 22 of 22 (equal) |
| url-setters_include=javascript | v0 PASS 7 of 7; v1 PASS 7 of 7 (equal); v2 PASS 7 of 7 (equal); v3 PASS 7 of 7 (equal) |
| url-setters_include=mailto | v0 PASS 7 of 7; v1 PASS 7 of 7 (equal); v2 PASS 7 of 7 (equal); v3 PASS 7 of 7 (equal) |
| url-setters_exclude=_file_javascript_mailto_ | v0 PASS 246 of 246; v1 PASS 246 of 246 (equal); v2 PASS 246 of 246 (equal); v3 PASS 246 of 246 (equal) |
| url-statics-canparse | v0 PASS 8 of 8; v1 PASS 8 of 8 (equal); v2 PASS 8 of 8 (equal); v3 PASS 8 of 8 (equal) |
| url-statics-parse | v0 PASS 8 of 8; v1 PASS 8 of 8 (equal); v2 PASS 8 of 8 (equal); v3 PASS 8 of 8 (equal) |
| url-tojson | v0 PASS 1 of 1; v1 PASS 1 of 1 (equal); v2 PASS 1 of 1 (equal); v3 PASS 1 of 1 (equal) |
| urlencoded-parser | v0 PASS 35 of 105; v1 PASS 35 of 105 (equal); v2 PASS 35 of 105 (equal); v3 PASS 35 of 105 (equal) |
| urlsearchparams-append | v0 PASS 4 of 4; v1 PASS 4 of 4 (equal); v2 PASS 4 of 4 (equal); v3 PASS 4 of 4 (equal) |
| urlsearchparams-constructor | v0 PASS 26 of 27; v1 PASS 26 of 27 (equal); v2 PASS 26 of 27 (equal); v3 PASS 26 of 27 (equal) |
| urlsearchparams-delete | v0 PASS 8 of 8; v1 PASS 8 of 8 (equal); v2 PASS 8 of 8 (equal); v3 PASS 8 of 8 (equal) |
| urlsearchparams-foreach | v0 PASS 6 of 6; v1 PASS 6 of 6 (equal); v2 PASS 6 of 6 (equal); v3 PASS 6 of 6 (equal) |
| urlsearchparams-get | v0 PASS 2 of 2; v1 PASS 2 of 2 (equal); v2 PASS 2 of 2 (equal); v3 PASS 2 of 2 (equal) |
| urlsearchparams-getall | v0 PASS 2 of 2; v1 PASS 2 of 2 (equal); v2 PASS 2 of 2 (equal); v3 PASS 2 of 2 (equal) |
| urlsearchparams-has | v0 PASS 4 of 4; v1 PASS 4 of 4 (equal); v2 PASS 4 of 4 (equal); v3 PASS 4 of 4 (equal) |
| urlsearchparams-set | v0 PASS 2 of 2; v1 PASS 2 of 2 (equal); v2 PASS 2 of 2 (equal); v3 PASS 2 of 2 (equal) |
| urlsearchparams-size | v0 PASS 4 of 4; v1 PASS 4 of 4 (equal); v2 PASS 4 of 4 (equal); v3 PASS 4 of 4 (equal) |
| urlsearchparams-sort | v0 PASS 17 of 17; v1 PASS 17 of 17 (equal); v2 PASS 17 of 17 (equal); v3 PASS 17 of 17 (equal) |
| urlsearchparams-stringifier | v0 PASS 14 of 14; v1 PASS 14 of 14 (equal); v2 PASS 14 of 14 (equal); v3 PASS 14 of 14 (equal) |
| total: url (fixture node v26.14.0, shim run-one.cjs; information-grade runner; 30 runs per binary) | v0 PASS 4783 of 4854; v1 PASS 4783 of 4854; v2 PASS 4783 of 4854; v3 PASS 4783 of 4854; word: equal |

The keep words, by the rule of "The A-2 residual and class reads" (K1 and K2 from the classes
block, K3 from the WPT lines, K4 from the VM queue at 8930fab6, the last url.js commit of the
read):

| Change | K3 (WPT url), both hosts | ep9-x64 | ep9-arm64 |
|---|---|---|---|
| F-1 | equal | keep | keep |
| C1 | equal | revert (K1: the href fall from v1 to v2 is -0.1 [-9.2-3.0]) | keep |
| S-MIN | equal | keep | revert (K2: the loop cell 15.7 is above v2's upper end 15.6) |

The decisions on these words (the orchestrator's; final):

- D1. C1 is reverted, by the rule: its miss is on its own target cell (K1 on ep9-x64). There the
  cost moved from new to the href - new step: that step's fall from v1 to v2 is -12.4
  [-24.7--4.2]. The revert is a signed `git revert` of 56b61f9a; a confirm read of v0 against the
  new head comes after it (row BOUNDARY-JS-CONFIRM-READ), once.
- D2. S-MIN stays: a stated deviation from the letter of K2 (the rule text does not change). The
  loop mode runs no URL code (`url-new.js`, function `pass`: `sum += urls[i].length`). The paired
  loop fall from v2 to v3 on ep9-arm64 is -0.4 [-0.9-0.2], and that interval holds 0; v3's median
  is 0.1 ns past v2's interval. S-MIN's target cell (href) fell 95.1 [88.8-103.7] on ep9-x64 and
  116.5 [114.7-118.6] on ep9-arm64. So the K2 miss is a false positive of the median-against-
  interval test, not cost that S-MIN moved.
- D3. C4 (open after the P2 review): a showHidden inspect whose options getter edits the same URL
  shows, in the hidden URLContext, the URL state from before the edit; node shows it after.
  S-MIN's showHidden view stays a copy of the state's 10 fields: a live view costs a wrapper
  object per URL, or the S-MID form (2 private fields).

The ticket words (one each, both hosts) come from the confirm read, after the revert. This read's
total (C1 in) is above: d met for both steps on both hosts, S-B "falls" on both hosts, WPT url
equal in every variant on both hosts.

## The A-2 confirm read (row BOUNDARY-JS-CONFIRM-READ)

After the C1 revert (D1 above), the job `vm-a2-job.sh confirm` ran once on ep9-x64 and once on
ep9-arm64, both at head 58a9b092 (branch m3m17/arch-a2), over the S-B list (99999 of the 100025
DS1 lines on both hosts), with one kit of 2 url.js variants (below): one paired cells run of 23
cells, 31 paired rounds + 1 warm-up, 10 timed passes per run, 99,999 URLs; then WPT url, untimed,
after the cells. Both summaries end `A2-CLASSES DONE rc=0`; both run logs end with job rc 0 and the
VM stopped. Each cell below is copied from the 2 summaries (median [95% interval], as printed).
Every number: provisional (no gate host). The DL row cites the sha256 of the seal file of the run
(the sha256 of the job, its run script, the kit, the run and wait logs and every output file of
both hosts).

| Item | ep9-x64 | ep9-arm64 |
|---|---|---|
| head (40 hex) | 58a9b092d9f8ab24435eb104c641e28b8ddc46b1 | 58a9b092d9f8ab24435eb104c641e28b8ddc46b1 |
| `vm-a2-job.sh` sha256 | f0ba7a62e03acae80dc07b0ad61780755d590c1750c730221ca70e3c4915bbf6 | f0ba7a62e03acae80dc07b0ad61780755d590c1750c730221ca70e3c4915bbf6 |
| kit sha256 (variants.txt, url-v0.js..url-v1.js, run-one.cjs, wpt.tgz) | 114302c4eb6fb0de3f1949d267136c700dedbc536e3967374f8b1a05f7ee14db | 114302c4eb6fb0de3f1949d267136c700dedbc536e3967374f8b1a05f7ee14db |
| cpu model, cpus | AMD EPYC 9V45 96-Core Processor, 32 | Neoverse-N2, 16 |
| comparator | node v24.22.1 --jitless | node v24.22.1 --jitless |
| form | 31 rounds + 1 warm-up, 10 timed passes per run | 31 rounds + 1 warm-up, 10 timed passes per run |
| the last line of summary.txt (`A2-CLASSES DONE rc=<n>`) | `A2-CLASSES DONE rc=0` | `A2-CLASSES DONE rc=0` |

The variants (the kit's variants.txt; one ep9rt `--features url-bench` build per url.js blob, 2
distinct sha256 on both hosts; P6: `ep9UrlBench` is an object in each of v0..v1 and undefined in
ep9rt-default):

| Variant | url.js blob (as printed) | commit | kind |
|---|---|---|---|
| v0 | 2166b93164de | 2eb090a3 (P2-C0, tests only: the base url.js) | base |
| v1 | 873daff8a373 | 58a9b092 (P2-R, the C1 revert: the head's url.js) | F-1+S-MIN |

The cells, ns per URL, ep9-x64:

| Engine | loop | canparse | new | href |
|---|---|---|---|---|
| v0 | 8.8 [8.8-9.0] | 146.2 [145.6-149.7] | 750.9 [747.0-779.4] | 968.9 [962.0-979.4] |
| v1 | 9.0 [8.8-9.3] | 134.6 [132.9-138.1] | 598.1 [594.4-612.4] | 742.3 [737.5-747.3] |
| node-jitless | 14.1 [14.0-14.5] | 182.2 [180.3-187.0] | 566.9 [562.7-582.1] | 663.0 [657.5-676.7] |
| ep9rt-default | - | - | - | 760.5 [750.5-775.1] |

The cells, ns per URL, ep9-arm64:

| Engine | loop | canparse | new | href |
|---|---|---|---|---|
| v0 | 15.0 [14.6-15.3] | 239.5 [237.9-240.2] | 992.9 [990.2-997.4] | 1239.4 [1237.2-1241.1] |
| v1 | 15.1 [14.8-15.3] | 204.5 [203.9-205.6] | 822.3 [818.5-824.7] | 984.6 [982.2-987.1] |
| node-jitless | 30.6 [30.5-30.6] | 329.4 [327.5-330.9] | 918.0 [913.5-924.6] | 1080.0 [1075.1-1088.9] |
| ep9rt-default | - | - | - | 1001.2 [995.9-1003.5] |

The twins on v0 (the same rounds), ns per URL:

| Twin | ep9-x64 | ep9-arm64 |
|---|---|---|
| j1 | 226.7 [224.2-233.3] | 391.3 [390.1-392.2] |
| j3 | 106.8 [106.3-112.1] | 196.6 [196.3-196.9] |
| j4 | 116.7 [114.9-120.0] | 174.7 [174.0-175.8] |
| j6 | 284.3 [282.3-292.5] | 475.7 [474.5-477.4] |
| j7 | 116.7 [114.7-119.8] | 214.1 [213.3-215.1] |
| j11 | 33.9 [33.3-35.4] | 77.7 [77.5-77.8] |
| j12 | 21.0 [20.7-22.0] | 35.0 [34.8-35.1] |
| j13 | 109.2 [106.9-112.6] | 164.2 [163.0-165.2] |
| j14 | 340.9 [336.4-346.3] | 540.8 [538.2-542.8] |
| j15 | 84.6 [83.3-87.6] | 161.6 [160.9-162.0] |

The steps per variant, ns per URL:

| Step | Variant | ep9-x64 | ep9-arm64 |
|---|---|---|---|
| new - canparse | v0 | 604.8 [601.3-623.6] | 753.4 [750.9-757.9] |
| new - canparse | v1 | 465.5 [460.0-477.5] | 617.4 [614.6-619.9] |
| href - new | v0 | 220.3 [208.8-228.2] | 247.9 [245.2-250.3] |
| href - new | v1 | 143.1 [137.4-153.6] | 163.0 [160.1-166.1] |
| new - loop | v0 | 742.1 [738.2-770.2] | 978.3 [974.6-982.4] |
| new - loop | v1 | 589.3 [585.7-603.3] | 807.5 [803.7-809.8] |
| canparse - loop | v0 | 137.4 [136.8-141.0] | 223.9 [222.9-224.9] |
| canparse - loop | v1 | 125.7 [123.7-128.9] | 189.3 [189.1-190.5] |

The one change, v0 -> v1 (F-1+S-MIN; its bounds summed per round), as printed: the fall of each
step against the twin bound (d = fall - bound, and its word), the paired fall of each cell, K1, K2
and the keep word of the job.

| Change | Row | ep9-x64 | ep9-arm64 |
|---|---|---|---|
| F-1+S-MIN (v0 -> v1) | new - canparse | fall 139.1 [132.1-143.9] vs bound U1 - U5 + j1 + j13 - j14 - loop = 33.8 [27.1-38.7]; d = fall - bound 106.0 [96.2-121.0]: met | fall 137.5 [134.9-141.5] vs bound U1 - U5 + j1 + j13 - j14 - loop = 41.4 [39.3-44.7]; d = fall - bound 93.7 [89.6-99.3]: met |
| F-1+S-MIN (v0 -> v1) | href - new | fall 74.4 [63.0-85.2] vs bound U2 + j3 - j15 = 32.1 [30.9-33.0]; d = fall - bound 40.7 [32.1-52.3]: met | fall 85.7 [79.6-87.2] vs bound U2 + j3 - j15 = 52.5 [52.0-53.7]; d = fall - bound 32.4 [25.3-35.5]: met |
| F-1+S-MIN (v0 -> v1) | cell falls | loop -0.1 [-0.3-0.0]; canparse 13.0 [11.8-14.8]; new 152.4 [142.9-157.8]; href 228.0 [217.6-236.2] | loop -0.1 [-0.4-0.2]; canparse 34.5 [32.6-35.3]; new 172.4 [167.2-176.1]; href 255.7 [249.7-258.5] |
| F-1+S-MIN (v0 -> v1) | K1; K2 | yes; no (loop) | yes; yes |
| F-1+S-MIN (v0 -> v1) | keep word | revert (K1 or K2 failed: K2: loop rose past v(k-1)'s interval) | keep (K1, K2) |

K1 and K2 are not read again after the confirm read (the keep rule: no loop). For information
only: the ep9-x64 K2 again names the loop cell (v1's median 9.0 against v0's upper end 9.0, as
printed; the paired loop fall is -0.1 [-0.3-0.0]). That is the same reading as D2: the loop mode
runs no URL code.

The total, v0 -> v1 (F-1+S-MIN; the bounds summed per round; the ticket word), as printed. With
one change, these lines are the change's lines above, byte for byte:

| Row | ep9-x64 | ep9-arm64 |
|---|---|---|
| new - canparse | fall 139.1 [132.1-143.9] vs bound U1 - U5 + j1 + j13 - j14 - loop = 33.8 [27.1-38.7]; d = fall - bound 106.0 [96.2-121.0]: met | fall 137.5 [134.9-141.5] vs bound U1 - U5 + j1 + j13 - j14 - loop = 41.4 [39.3-44.7]; d = fall - bound 93.7 [89.6-99.3]: met |
| href - new | fall 74.4 [63.0-85.2] vs bound U2 + j3 - j15 = 32.1 [30.9-33.0]; d = fall - bound 40.7 [32.1-52.3]: met | fall 85.7 [79.6-87.2] vs bound U2 + j3 - j15 = 52.5 [52.0-53.7]; d = fall - bound 32.4 [25.3-35.5]: met |
| cell falls (v0 - v1) | loop -0.1 [-0.3-0.0]; canparse 13.0 [11.8-14.8]; new 152.4 [142.9-157.8]; href 228.0 [217.6-236.2] | loop -0.1 [-0.4-0.2]; canparse 34.5 [32.6-35.3]; new 172.4 [167.2-176.1]; href 255.7 [249.7-258.5] |
| K1; K2 | yes; no (loop) | yes; yes |

S-B (href against node --jitless) per variant, the S-B fall and the bench build check, as printed:

| Row | ep9-x64 | ep9-arm64 |
|---|---|---|
| S-B v0 / node-jitless | 1.4634 [1.4407-1.4848] IQR 3.9% | 1.1474 [1.1407-1.1521] IQR 1.2% |
| S-B v1 / node-jitless | 1.1237 [1.1115-1.1374] IQR 3.0% | 0.9116 [0.9024-0.9167] IQR 1.7% |
| S-B fall: href v1 / href v0 | 0.7698 [0.7615-0.7723] IQR 2.0%; word: falls | 0.7937 [0.7917-0.7984] IQR 1.0%; word: falls |
| bench build check: ep9rt-default href / v1 href (information) | 1.0194 [1.0127-1.0318] IQR 2.3% | 1.0151 [1.0127-1.0197] IQR 1.1% |

WPT url (untimed, after the cells; the shim runner is information-grade). The 30 WPT lines are
byte-equal on both hosts; each is copied as printed:

| File (META variant) | ep9-x64 and ep9-arm64 |
|---|---|
| IdnaTestV2-removed | v0 PASS 21 of 21; v1 PASS 21 of 21 (equal) |
| IdnaTestV2 | v0 PASS 2671 of 2671; v1 PASS 2671 of 2671 (equal) |
| historical | v0 PASS 7 of 7; v1 PASS 7 of 7 (equal) |
| idlharness | v0 PASS 77 of 77; v1 PASS 77 of 77 (equal) |
| url-constructor_include=file | v0 PASS 137 of 137; v1 PASS 137 of 137 (equal) |
| url-constructor_include=javascript | v0 PASS 13 of 13; v1 PASS 13 of 13 (equal) |
| url-constructor_include=mailto | v0 PASS 14 of 14; v1 PASS 14 of 14 (equal) |
| url-constructor_exclude=_file_javascript_mailto_ | v0 PASS 740 of 740; v1 PASS 740 of 740 (equal) |
| url-origin | v0 PASS 416 of 416; v1 PASS 416 of 416 (equal) |
| url-searchparams | v0 PASS 4 of 4; v1 PASS 4 of 4 (equal) |
| url-setters-stripping | v0 PASS 260 of 260; v1 PASS 260 of 260 (equal) |
| url-setters_include=file | v0 PASS 22 of 22; v1 PASS 22 of 22 (equal) |
| url-setters_include=javascript | v0 PASS 7 of 7; v1 PASS 7 of 7 (equal) |
| url-setters_include=mailto | v0 PASS 7 of 7; v1 PASS 7 of 7 (equal) |
| url-setters_exclude=_file_javascript_mailto_ | v0 PASS 246 of 246; v1 PASS 246 of 246 (equal) |
| url-statics-canparse | v0 PASS 8 of 8; v1 PASS 8 of 8 (equal) |
| url-statics-parse | v0 PASS 8 of 8; v1 PASS 8 of 8 (equal) |
| url-tojson | v0 PASS 1 of 1; v1 PASS 1 of 1 (equal) |
| urlencoded-parser | v0 PASS 35 of 105; v1 PASS 35 of 105 (equal) |
| urlsearchparams-append | v0 PASS 4 of 4; v1 PASS 4 of 4 (equal) |
| urlsearchparams-constructor | v0 PASS 26 of 27; v1 PASS 26 of 27 (equal) |
| urlsearchparams-delete | v0 PASS 8 of 8; v1 PASS 8 of 8 (equal) |
| urlsearchparams-foreach | v0 PASS 6 of 6; v1 PASS 6 of 6 (equal) |
| urlsearchparams-get | v0 PASS 2 of 2; v1 PASS 2 of 2 (equal) |
| urlsearchparams-getall | v0 PASS 2 of 2; v1 PASS 2 of 2 (equal) |
| urlsearchparams-has | v0 PASS 4 of 4; v1 PASS 4 of 4 (equal) |
| urlsearchparams-set | v0 PASS 2 of 2; v1 PASS 2 of 2 (equal) |
| urlsearchparams-size | v0 PASS 4 of 4; v1 PASS 4 of 4 (equal) |
| urlsearchparams-sort | v0 PASS 17 of 17; v1 PASS 17 of 17 (equal) |
| urlsearchparams-stringifier | v0 PASS 14 of 14; v1 PASS 14 of 14 (equal) |
| total: url (fixture node v26.14.0, shim run-one.cjs; information-grade runner; 30 runs per binary) | v0 PASS 4783 of 4854; v1 PASS 4783 of 4854; word: equal |

Where A-2 leaves the S-B cell (href, ns per URL; ep9rt with url-bench, v1): ep9-x64 742.3 against
node --jitless 663.0 (S-B 1.1237); ep9-arm64 984.6 against 1080.0 (S-B 0.9116). The ep9-x64 rest
is outside A-2: the I term (the 4 parts run together in one loop body), routed ARCH-INTERACT-I,
and X, the part the A-2 closure did not locate on ep9-x64 (both from the probe read above).

The ticket words (plan 3.7; one each, both hosts; the orchestrator's reading, final):

| Acceptance | Word, ep9-x64 / ep9-arm64 | From |
|---|---|---|
| new - canparse falls by at least the twin bound | met / met (d = 106.0 [96.2-121.0] / 93.7 [89.6-99.3]) | the total of this read (`total.d`) |
| href - new falls by at least the twin bound | met / met (d = 40.7 [32.1-52.3] / 32.4 [25.3-35.5]) | the total of this read (`total.d`) |
| S-B falls | falls / falls (href v1 / href v0 0.7698 [0.7615-0.7723] / 0.7937 [0.7917-0.7984]) | `sbFall` of this read |
| WPT `url` pass count is equal | equal / equal (every file; v0 and v1 PASS 4783 of 4854) | the 30 WPT lines and the total line of this read |
| the `node:url` tests keep their results | rc 0 (K4 at 58a9b092: a2-k-rel, a2-k-dbg and a2-k-node; node v24.22.1 agrees with all 253 expectations) | the VM queue on the ep9-arm64 lanes; the CI rt job runs on the PR |
| the visible behaviour of the URL class | pass at the head (url_shape, url_basics, url_errors, url_search_params, url_clone, url_search_params_owner, url_state_names; the Rust test `wrong_receiver_texts_of_null_and_undefined`) | e2e and `--lib web::url::` in a2-k-rel and a2-k-dbg at 58a9b092 (the url.js of the head) |
| R-C reads 0 changed handlers | 0 / 0 | the path proof: `git diff --name-only 5d3e49cf..HEAD` touches no path of ep9_vm, ep9_bytecode, ep9_frontend, ep9_heap, ep9_builtins or ep9_platform, and no Cargo.lock or Cargo.toml; the handler tables live in ep9_vm |

So A-2 is met on both hosts.

The known node differences of S-MIN's form (the orchestrator's decisions; final):

- D3 (C4, the class read above): a showHidden inspect whose options getter edits the same URL
  shows the URL state from before the edit; node shows it after. The view stays a copy.
- F1 (the Codex review of the keep step): during `new URL`, a setter on Object.prototype for one
  of node's 10 URLContext field names (for example `protocol_end`) gets the URL state as `this`
  and can keep it (url_state_names pins that these writes reach Object.prototype, as in node).
  With S-MIN that state also holds the URLSearchParams link and its flag (`searchParams`,
  `searchParamsModified`), so code that kept the state can change them, and the URL then shows a
  wrong search. node v26 exposes its own URLContext the same way (10 keys caught), and an edit
  of the caught state breaks node's URL too. Decision O1: S-MIN stays; F1 is a known difference
  of the same kind as node's own exposure. A fix needs the link and the flag in private fields
  (the S-MID form) or one more object per URL: the forms D3 turned down.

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

## The PR G variant read (row URL-SPEED-SLOT)

The variant job of route URL-PARSE-SPEED PR G (`vm-g-variants.sh`, sha256
777106a1ec24d83abc93a1669ee7d1ad785f743a5313b4967f4368b271378dba; kit sha256
0096e6ba8a8a14d1777c0389da773267e8568ed68c878efc496a37c9b9de0755) ran once on ep9-x64 and once
on ep9-arm64, at head 9d9ea8d0. Both summaries end `V-READ DONE rc=0`. One paired run per host
times 5 builds of `crates/ep9_url` (v0-v3, and v3 again from the repo path as the layout control)
beside ada C++ 4.1.1 (31 paired rounds + 1 warm-up, 2000000 parses per run, cpu 1; median
[95% interval]). It is not the bar's read: that is row URL-SPEED-PREREG-5. Every number:
provisional (no gate host).

| Variant | Commit | Lever |
|---|---|---|
| v0 | fcac3a08 | the base (the head of row URL-SPEED-READ-2) |
| v1 | 395980b6 | + UP-30: the fast entry and the general parser return into the parse's result |
| v2 | f7c5c755 | + UP-31: a hit whose href is the input is made in that result |
| v3 | 9d9ea8d0 | + UP-32: `Href::from_slice` from 16-byte words (and the review fixes, no release change) |

The keep rule (G plan section 8, fixed before the data): K1, the upper end of x64 ds3
v(k)/v(k-1) is below 1; K2, no set median of v(k)/v(k-1) is above 1.005 on either host; K3,
outputs equal and ds4 heap blocks per entry at most ada 4.1.1's.

| Step median, ds1, ds2, ds3, ds4 | ep9-x64 | ep9-arm64 | Word |
|---|---|---|---|
| UP-30 v1/v0 | 0.9575, 0.9674, 0.8964 [0.8935-0.9058], 0.9741 | 0.9860, 1.0026, 0.9905, 0.9903 | keep |
| UP-31 v2/v1 | 0.9145, 0.9767, 0.8893 [0.8724-0.8984], 0.9303 | 0.9352, 0.9949, 0.9294, 0.9527 | keep |
| UP-32 v3/v2 | 1.0535, 1.0196, 1.0505 [1.0440-1.0646], 1.0408 | 0.9837, 1.0109, 0.9559, 0.9704 | drop |

UP-32 fails K1 (1.0646) and K2 (x64 ds1-ds4, arm64 ds2); K3 holds at every step. FINAL: v2.
Commit 6ce135be reverts UP-32 (406aa751) alone; `crates/ep9_url/src` is then v2 plus the 2 fix
commits (a test, a debug-only check, comments).

Information (not the bar; the tool words per variant: x64 v0 "bar not met", v1-v3 "bar met";
arm64 "bar met" at each variant):

| v0, v1, v2, v3 / ada 4.1.1 | ep9-x64 | ep9-arm64 |
|---|---|---|
| ds1 | 0.8951, 0.8611, 0.7831, 0.8264 | 0.8765, 0.8631, 0.8073, 0.7943 |
| ds2 | 0.8404, 0.8108, 0.7940, 0.8090 | 0.8252, 0.8270, 0.8225, 0.8330 |
| ds3 | 1.0323, 0.9284, 0.8254, 0.8667 | 0.8358, 0.8269, 0.7709, 0.7351 |
| ds4 | 0.9542, 0.9272, 0.8620, 0.8985 | 0.8960, 0.8877, 0.8448, 0.8200 |
| geomean (per round, 4 sets) | 0.9359, 0.8811, 0.8155, 0.8512 | 0.8593, 0.8506, 0.8104, 0.7941 |
| layout control (v3 built from the repo path / v3), ds1-ds4 | 1.0009, 0.9798, 1.0288, 1.0009 | 1.0016, 0.9993, 1.0008, 1.0000 |
| ds4 heap blocks per entry | 1.091 at each variant (ada 4.1.1 2.091) | 1.091 at each variant (ada 4.1.1 2.091) |
| outputs | urldiff v1-v3 = v0 on ds1-ds4; sa CHECK equal | urldiff v1-v3 = v0 on ds1-ds4; sa CHECK equal |

What the read shows (D, from this data only):

- UP-30 and UP-31 take x64 ds3 from 1.0323 to 0.8254 of ada 4.1.1 (v2/v0 0.7995); no set rises
  on either host by more than 0.3% at either step.
- UP-32 makes more instructions (Ir per entry v3 vs v2, ds3: x64 945.3 vs 855.0, arm64 868.8 vs
  762.6) and is slower on every x64 set: building the inline array from 16-byte words costs
  more there than the zeroed copy it removes.
- The UP-31 spot of the G profile (17.46% of the samples of `fast_entry_ssse3`, which held 42.72%)
  is about 7.5% of all samples, about 3 ns of 42.6. The store-forwarding stalls named in the G
  plan are an inference from the code and the Zen 5 rule (cpu-clock samples, no PMU), not a
  counter.
- The seal file `S/m3/m17/url-speed-g/vread/read.sha256` (the DL row cites its sha256) holds the
  sha256 of 125 files: the job, its runner and helpers, the kit, the keep words, the run and wait
  logs and every output file of both hosts.

## The bar read (row URL-SPEED-READ-3)

The job of row URL-SPEED-PREREG-5 (`vm-speed-job.sh`, sha256
baa04d1624f20fb2419169a860be0a03da84c52169e91ba2d848fbcc06098dc7) ran once on ep9-x64 and once on
ep9-arm64, both at head 5679be6d (the merge commit of PR G into the m3/m17 line; its 2nd parent is
the PR G tip c2c78172). Both summaries end `URL-SPEED DONE rc=0`; both run logs end with job rc 0
and the VM stopped. There was 1 try on each host. A smoke of the job on ep9-x64 (6 rounds, marked
NOT-PREREG) ran before at the same head; it is no read and gives no number here. Each cell below is
copied from the 2 summaries, as printed; a script checks that each cell is found at its place in
the summary of its host. Every number: provisional (no gate host). Harness work is close, not
equal: the C side makes 2 more API calls per entry (the lists in "The speed read (phase U5c)").

The run (CHECK: the entries that parse and the bytes of their hrefs, per set and side, over every
measured sample):

| Item | ep9-x64 | ep9-arm64 |
|---|---|---|
| head (40 hex) | 5679be6ddcd26fc39ef4fa66ab8922e99c125b68 | 5679be6ddcd26fc39ef4fa66ab8922e99c125b68 |
| `vm-speed-job.sh` sha256 | baa04d1624f20fb2419169a860be0a03da84c52169e91ba2d848fbcc06098dc7 | baa04d1624f20fb2419169a860be0a03da84c52169e91ba2d848fbcc06098dc7 |
| host: arch, cpus, cpu model | x86_64, 32 cpus, AMD EPYC 9V45 96-Core Processor | aarch64, 16 cpus, Neoverse-N2 |
| rustc | rustc 1.99.1 (58cf8f9c3 2026-10-13) | rustc 1.99.1 (58cf8f9c3 2026-10-13) |
| node (its ada) | node v24.22.1 (process.versions.ada 4.0.0) | node v24.22.1 (process.versions.ada 4.0.0) |
| the last line of summary.txt | `URL-SPEED DONE rc=0` | `URL-SPEED DONE rc=0` |
| ep9_url SIMD (SIMD-REPORT-URL) | target=x86_64 sse2=yes ssse3=yes neon=no simd128=no url-tabs=ssse3 url-delim=ssse3 url-scan=ssse3 url-pct=ssse3 | target=aarch64 sse2=no ssse3=no neon=yes simd128=no url-tabs=neon url-delim=neon url-scan=neon url-pct=neon |
| CHECK ds1 (ok/hrefbytes) | ep9_url 99999/8688500; ada-4.0.0 99999/8688500; ada-4.1.1 99999/8688500  (equal) | ep9_url 99999/8688500; ada-4.0.0 99999/8688500; ada-4.1.1 99999/8688500  (equal) |
| CHECK ds2 (ok/hrefbytes) | ep9_url 634/13566; ada-4.0.0 634/13566; ada-4.1.1 634/13566  (equal) | ep9_url 634/13566; ada-4.0.0 634/13566; ada-4.1.1 634/13566  (equal) |
| CHECK ds3 (ok/hrefbytes) | ep9_url 9/863; ada-4.0.0 9/863; ada-4.1.1 9/863  (equal) | ep9_url 9/863; ada-4.0.0 9/863; ada-4.1.1 9/863  (equal) |
| CHECK ds4 (ok/hrefbytes) | ep9_url 11/810; ada-4.0.0 11/810; ada-4.1.1 11/810  (equal) | ep9_url 11/810; ada-4.0.0 11/810; ada-4.1.1 11/810  (equal) |

The bar (the owner bar of 2026-12-15, row OWNER-URL-BAR; the done line of row URL-SPEED-PREREG-5).
S-A' is ep9_url::parse time per URL / ada C++ 4.1.1 time per URL: 31 paired rounds + 1 warm-up,
median [95% interval] and IQR. "bar met": every set median and the geomean median at most 1.00. The
S-C ds4 word "met": ep9_url heap blocks per entry on ds4 at most ada 4.1.1's.

| Item | ep9-x64 | ep9-arm64 |
|---|---|---|
| S-A' ds1 | 0.7833 [0.7773-0.7912] IQR 2.3% | 0.8077 [0.8036-0.8106] IQR 1.0% |
| S-A' ds2 | 0.8055 [0.8032-0.8100] IQR 1.1% | 0.8236 [0.8220-0.8250] IQR 0.4% |
| S-A' ds3 | 0.8330 [0.8219-0.8401] IQR 3.3% | 0.7683 [0.7622-0.7792] IQR 3.0% |
| S-A' ds4 | 0.8620 [0.8584-0.8658] IQR 1.4% | 0.8423 [0.8370-0.8480] IQR 1.6% |
| S-A' geomean (per round, 4 sets) | 0.8192 [0.8172-0.8242] IQR 1.1% | 0.8108 [0.8079-0.8130] IQR 0.7% |
| S-A' geomean of the set medians | 0.8204 | 0.8100 |
| S-A' bar word | bar met (provisional (no gate host)) | bar met (provisional (no gate host)) |
| S-C ds4 bar word | met (provisional (no gate host)) | met (provisional (no gate host)) |

Per set. S-A times: median ns per entry and ns per byte (31 rounds, cpu 1). Ir: cachegrind
--cache-sim=no (user mode), per entry. S-C: DHAT heap blocks and bytes per entry (the same on both
hosts).

| Item | ep9-x64 | ep9-arm64 |
|---|---|---|
| S-A times ds1 | ep9_url 45.8 ns, 0.528 ns/B; ada-4.0.0 100.0 ns, 1.151 ns/B; ada-4.1.1 58.1 ns, 0.669 ns/B | ep9_url 78.2 ns, 0.900 ns/B; ada-4.0.0 151.6 ns, 1.745 ns/B; ada-4.1.1 96.5 ns, 1.110 ns/B |
| S-A times ds2 | ep9_url 118.8 ns, 4.508 ns/B; ada-4.0.0 160.4 ns, 6.089 ns/B; ada-4.1.1 150.9 ns, 5.727 ns/B | ep9_url 218.5 ns, 8.292 ns/B; ada-4.0.0 270.6 ns, 10.271 ns/B; ada-4.1.1 265.1 ns, 10.061 ns/B |
| S-A times ds3 | ep9_url 35.8 ns, 0.373 ns/B; ada-4.0.0 109.0 ns, 1.137 ns/B; ada-4.1.1 43.3 ns, 0.451 ns/B | ep9_url 70.4 ns, 0.734 ns/B; ada-4.0.0 174.8 ns, 1.823 ns/B; ada-4.1.1 91.2 ns, 0.951 ns/B |
| S-A times ds4 | ep9_url 63.0 ns, 0.858 ns/B; ada-4.0.0 97.4 ns, 1.327 ns/B; ada-4.1.1 74.7 ns, 1.017 ns/B | ep9_url 110.7 ns, 1.507 ns/B; ada-4.0.0 173.5 ns, 2.362 ns/B; ada-4.1.1 130.8 ns, 1.781 ns/B |
| Ir per entry ds1 | ep9_url 840.5 Ir, 9.677 Ir/B; ada-4.0.0 1874.8 Ir, 21.585 Ir/B; ada-4.1.1 1094.8 Ir, 12.604 Ir/B | ep9_url 758.1 Ir, 8.728 Ir/B; ada-4.0.0 1969.3 Ir, 22.672 Ir/B; ada-4.1.1 1074.8 Ir, 12.375 Ir/B |
| Ir per entry ds2 | ep9_url 2514.4 Ir, 95.428 Ir/B; ada-4.0.0 2813.3 Ir, 106.771 Ir/B; ada-4.1.1 2778.7 Ir, 105.459 Ir/B | ep9_url 2290.9 Ir, 86.946 Ir/B; ada-4.0.0 2862.9 Ir, 108.653 Ir/B; ada-4.1.1 2773.3 Ir, 105.253 Ir/B |
| Ir per entry ds3 | ep9_url 855.0 Ir, 8.917 Ir/B; ada-4.0.0 2279.4 Ir, 23.772 Ir/B; ada-4.1.1 1123.3 Ir, 11.715 Ir/B | ep9_url 762.6 Ir, 7.952 Ir/B; ada-4.0.0 2354.4 Ir, 24.554 Ir/B; ada-4.1.1 1096.4 Ir, 11.435 Ir/B |
| Ir per entry ds4 | ep9_url 1373.3 Ir, 18.696 Ir/B; ada-4.0.0 2152.4 Ir, 29.302 Ir/B; ada-4.1.1 1601.2 Ir, 21.798 Ir/B | ep9_url 1248.5 Ir, 16.998 Ir/B; ada-4.0.0 2242.3 Ir, 30.526 Ir/B; ada-4.1.1 1582.9 Ir, 21.550 Ir/B |
| Ir ratio ds1 | ep9_url/ada-4.0.0 0.4483, ep9_url/ada-4.1.1 0.7677 | ep9_url/ada-4.0.0 0.3850, ep9_url/ada-4.1.1 0.7054 |
| Ir ratio ds2 | ep9_url/ada-4.0.0 0.8938, ep9_url/ada-4.1.1 0.9049 | ep9_url/ada-4.0.0 0.8002, ep9_url/ada-4.1.1 0.8261 |
| Ir ratio ds3 | ep9_url/ada-4.0.0 0.3751, ep9_url/ada-4.1.1 0.7611 | ep9_url/ada-4.0.0 0.3239, ep9_url/ada-4.1.1 0.6955 |
| Ir ratio ds4 | ep9_url/ada-4.0.0 0.6380, ep9_url/ada-4.1.1 0.8577 | ep9_url/ada-4.0.0 0.5568, ep9_url/ada-4.1.1 0.7888 |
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
| S-A ds1 (/ ada 4.0.0) | 0.4691 [0.4652-0.4746] IQR 2.5% | 0.5142 [0.5091-0.5158] IQR 1.4% |
| S-A ds2 (/ ada 4.0.0) | 0.7489 [0.7441-0.7506] IQR 1.0% | 0.8070 [0.8059-0.8081] IQR 0.3% |
| S-A ds3 (/ ada 4.0.0) | 0.3267 [0.3210-0.3327] IQR 4.2% | 0.4009 [0.3997-0.4095] IQR 2.8% |
| S-A ds4 (/ ada 4.0.0) | 0.6503 [0.6440-0.6572] IQR 2.3% | 0.6383 [0.6323-0.6405] IQR 1.5% |
| S-A geomean (per round, 4 sets) | 0.5214 [0.5188-0.5252] IQR 1.4% | 0.5718 [0.5694-0.5724] IQR 0.6% |
| S-A word | aim met (provisional (no gate host)) | aim met (provisional (no gate host)) |
| S-B list | 99999 of the 100025 DS1 lines; dropped: 26 fail on node, 0 fail on ep9rt only, 0 parse to other hrefs | 99999 of the 100025 DS1 lines; dropped: 26 fail on node, 0 fail on ep9rt only, 0 parse to other hrefs |
| S-B ep9rt / node-jitless | 1.1508 [1.1352-1.1610] IQR 2.8% | 0.9367 [0.9258-0.9425] IQR 2.0% |
| S-B word | aim not met (provisional (no gate host)) | aim met (provisional (no gate host)) |
| S-B ep9rt / node | 2.9856 [2.9695-3.0140] IQR 2.3% | 2.4406 [2.4320-2.4479] IQR 0.9% |
| S-B ns per URL | ep9rt 857.4 [848.8-863.5]; node-jitless 746.2 [740.3-751.7]; node 285.6 [282.3-291.0] | ep9rt 1010.5 [1007.8-1012.7]; node-jitless 1080.9 [1075.5-1087.3]; node 415.0 [413.2-415.6] |
| boundary loop | 9.8 [9.7-10.0] | 14.4 [14.2-15.0] |
| boundary canparse | 147.3 [146.5-149.4] | 199.5 [198.0-201.1] |
| boundary new | 666.7 [663.3-673.7] | 838.1 [837.4-840.9] |
| boundary href | 840.5 [836.2-845.1] | 1009.6 [1005.3-1012.5] |
| boundary step canparse - loop (call + view + can_parse) | 137.6 [136.8-139.5] | 184.8 [183.0-186.3] |
| boundary step new - canparse (parse - can_parse + 9 numbers + href string + URL object) | 518.1 [514.8-527.2] | 639.7 [636.0-641.6] |
| boundary step href - new (getter + checksum) | 175.2 [162.9-181.0] | 171.5 [166.5-178.3] |

The words, as printed: S-A' "bar met" on both hosts; S-C ds4 "met" on both hosts. So the done line
(both hosts, one head) is met, and this read closes route URL-PARSE-SPEED. The runs have rc 0, so
they are the read: no run is repeated.

What the read shows (D, from this data and the READ-2 section above):

- Every set is below 1.00 of ada 4.1.1 with its whole interval, on both hosts. The slowest set is
  ds4 on both: x64 0.8620 [0.8584-0.8658], arm64 0.8423 [0.8370-0.8480].
- x64 ds3, the one miss of READ-2 (1.0238 [1.0144-1.0344]), is 0.8330 [0.8219-0.8401]: 35.8 ns per
  entry against ada 4.1.1's 43.3. In `crates/ep9_url` only PR G is between the 2 heads (UP-30 and
  UP-31, row URL-SPEED-SLOT).
- S-C: each count holds the result object of the entry, so a parse makes blocks - 1 (ds3 and ds4
  have no base): ds3 0.111 and ds4 0.091 per parse; ada 4.1.1 1.000 and 1.091.
- S-B is the loop bar of row URL-BARS (route ARCH-PERF-TOOLCHAIN), not this route. Against
  node --jitless, arm64 is below 1.00 (0.9367 [0.9258-0.9425]; READ-2 1.1826) and x64 stays above
  it (1.1508 [1.1352-1.1610]; READ-2 1.4803). What is left on x64 is work of R39 ticket A-3 (the
  host fast forms) and R37 E8 (the private-name IC). Against node with its JIT both hosts stay
  above 1.00 (2.9856, 2.4406).
- The seal file `S/m3/m17/url-speed-g/dread/read.sha256` (the DL row cites its sha256) holds the
  sha256 of 56 files: the job, its run script, the run and wait logs and every output file of both
  hosts.

## The A-3 boundary VM read (R39 ticket A-3)

R39 ticket A-3 (route ARCH-PERF-TOOLCHAIN, RA-2 layer 2; R39 section 2.4 forms B-1 and B-2, the
H40 hook HH-10 "host fast forms") cuts 2 pieces of host work out of `n.parse` and `n.update`, each
with a new `Cx` method of `ep9_vm` (H20 part 2). Every number is "provisional (no gate host)". The
hosts are ep9-x64 and ep9-arm64 (the orchestrator's VM jobs, never the Mac, never inside a gate
window). The 2 reads are at the end of this section. B-2 failed its keep rule in the first read and is
reverted (f313004b): the B-2 words below describe that read, and `ep9_vm` has no such method now.

```text
 lib/url.js  href = n.parse(input, base, urlComponents)        urlComponents = [0 x 9]
   host_parse: the string arguments, the flattens, the view, ep9_url::parse, the reuse compare
   write_components: 9 x Cx::set_index(out, i, number, true)            <- B-1: one call,
                                                                           Cx::set_index_numbers
     each: property::set_index -> array_store -> object::array_set (in place)
   href_string: the input itself when the href is its ASCII text, else
     Cx::new_string(url.href()): a UTF-8 check, an ASCII scan, a copy   <- B-2: one copy,
                                                                           Cx::new_string_latin1
 n.update runs the same 2 steps; n.pathToFileURL takes B-1 only (its href string is out of the
 ticket's lines)
```

- B-1, `Cx::set_index_numbers(o, from, values)`: the result of the `set_index` loop with throw
  true over the values, in one call. Its fast path (FASTDIFF Switch row `array-dense-set`) writes
  the values into the dense store of an extensible Array that is not a prototype, when each index
  holds an element below `length` and the kind takes each value with no change (the in-place
  branch of `object::array_set`); else the loop runs. lib/url.js's `urlComponents` (an int32
  array that the first omitted value moves to a DOUBLE kind) takes the fast path from then on.
- B-2, `Cx::new_string_latin1(bytes)`: a string of one code unit per byte. The href of `ep9_url`
  is ASCII (its invariant I-1), so its bytes are its code units: no UTF-8 check, no ASCII scan.

The step s4n (`url-new.js` mode s4n, `ep9UrlBench.parseNoNumbers` of a `--features url-bench`
build): `host_parse` statement for statement with no `write_components` (the holder is not
written); it ends with the same `href_string`. So, per round from the raw ns (the A-1 rule):

```text
 share9   = s4 - s4n on v0        the cost of the 9 numbers on the base (A-1 never split step 4)
 hrefStep = s4n - s3 on v0        the reuse compare and the href string (information)
 numbers  = s4 - s4n on vk        the cost of the one call after B-1
```

The variants are by commit, one ep9rt `--features url-bench` build each: v0 the commit of the
step s4n (the base engine: since the A-3 base it changes no engine file but the P0 tests), v1 the
B-1 commit, v2 the B-2 commit, and v3 the head only when a fix commit changed engine code after
B-2 (kind `fix`). The kit holds, per variant, the blob of each engine file (under
`crates/ep9_vm/src` and `crates/ep9_rt/src`) that differs from v0 to the head; the job copies them
into one tree, checks each blob, and builds each variant in turn. The cells (one paired run):

```text
 v0..vN          loop canparse new href s3 s4 s4n     (7 x (N + 1) cells)
 node --jitless  loop canparse new href                the S-B comparator
 ep9rt-default   href                                  the shipped build (information)
```

`speed.mjs summary --vm vm.json --variant-kind v1=B-1 --variant-kind v2=B-2 [...]` prints the
A-3 block (`analyzeVm`; speed.test.mjs NV1-NV6). The keep rule, per change and both hosts:

| | Rule | Read from |
|---|---|---|
| K1 | The target cell falls: B-1 `href` (the S-B cell), B-2 `s4n` (its step cell): the paired fall v(k-1) - vk has its 95% interval above 0. | the A-3 block |
| K2 | No API cell (loop, canparse, new, href) rises: no paired fall has its interval wholly below 0. | the A-3 block |
| K3 | The WPT url pass names stay equal per file and variant to v0 (information-grade shim). | the WPT lines |
| K4 | The VM queue requests of the A-3 plan at the commit and at the head end rc 0. | the impl record |

A change that fails is reverted in the fix phase, then a confirm read (v0 against the head) gives
the words of what is kept. The ticket word "S-B falls by at least the A-1 share of the 9
`set_index` calls" is the total's d: href fall v0 -> vN minus share9, per round; "met" when its
median is at least 0, "short" when the median is below 0 and the interval reaches 0, "not met"
when the whole interval is below 0. net d (href fall minus share9 less the numbers of vN) is
information. The job is `vm-a3-job.sh` and the run script `run-a3.sh` (the orchestrator's, outside
the repo); every number is provisional (no gate host).

### The 2 reads (rows BOUNDARY-VM-READ and BOUNDARY-VM-CONFIRM-READ)

The first read (`vm-a3-job.sh vm`, head 8df89569, 2026-12-16) had v0 base, v1 B-1, v2 B-2 and v3 the
index fix of B-1. The confirm read (`vm-a3-job.sh confirm`, head e24c9990, 2026-12-17) has v0 base
and v1 B-1 with its fix. Each ran once on ep9-x64 and once on ep9-arm64, rc 0. The confirm read,
ns per URL, median [95% interval], 31 paired rounds, copied from the 2 summaries; every number is
provisional (no gate host):

| Item | ep9-x64 | ep9-arm64 |
|---|---|---|
| share9: the 9 numbers on v0 | 61.4 [59.7-63.6] | 100.4 [100.1-100.7] |
| the 9 numbers on v1 (one call) | 32.7 [31.7-33.5] | 39.8 [39.4-40.2] |
| href fall v0 -> v1 | 38.1 [29.6-44.0] | 55.1 [52.1-59.5] |
| the ticket word: d = href fall - share9 | -24.3 [-31.9--18.9]: not met | -45.6 [-48.0--41.2]: not met |
| net d (information) | 8.9 [1.0-12.6]: met | -5.6 [-9.3--1.1]: not met |
| `new URL(s).href`, v1 / v0 | 0.9500 [0.9433-0.9600] | 0.9464 [0.9425-0.9495] |
| ep9rt / node `--jitless`, v0 | 1.1770 [1.1666-1.1857] | 0.9358 [0.9306-0.9455] |
| ep9rt / node `--jitless`, v1 | 1.1199 [1.1075-1.1310] | 0.8914 [0.8806-0.8947] |
| WPT url (information-grade shim), v0 and v1 | 4783 of 4854 PASS, equal | 4783 of 4854 PASS, equal |

- B-1 stays: K1 and K2 hold on both hosts in both reads. B-2 is gone: in the first read its step
  cell s4n did not fall on ep9-x64 (-1.2 [-2.1-0.2]).
- The ticket word is **not met** on both hosts, in both reads: share9 is the whole cost of the 9
  numbers, and one call still writes them. The ticket is closed with that word.

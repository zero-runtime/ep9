#!/usr/bin/env bash
# Dependency guards for the root workspace (docs/plan/08-repo.md section 7). Exit 1 on any failure.
# Guards for crates that do not exist yet pass with a note, so the job stays green until they land.
# Needs: cargo, jq. The xtask pin-leak guard (`cargo xtask`) will cover the same rules later.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
fail=0
ok() { echo "PASS: $*"; }
bad() { echo "FAIL: $*"; fail=1; }

# 0) Every directory that a `members` glob of Cargo.toml matches (hidden ones too) has a
#    Cargo.toml or is under an `exclude` path. Without one, every cargo command fails with
#    "failed to load manifest for workspace member", so this runs first and stops on failure.
# toml_array <key>: the strings of the array `<key> = [...]` in Cargo.toml (one line or several).
toml_array() {
  awk -v k="$1" '$0 ~ "^" k " *= *\\[" { on = 1 } on { sub(/#.*/, ""); print; if (/\]/) exit }' Cargo.toml |
    grep -o '"[^"]*"' | tr -d '"' || true
}
globs="$(toml_array members)"
excludes="$(toml_array exclude)"
if [ -z "$globs" ]; then
  bad "(0) cannot read the members array of Cargo.toml"
  exit 1
fi
shopt -s nullglob dotglob
while IFS= read -r g; do
  for d in $g; do
    [ -d "$d" ] || continue
    [ -f "$d/Cargo.toml" ] && continue
    skip=0
    while IFS= read -r e; do
      if [ -n "$e" ] && { [ "$d" = "$e" ] || [[ "$d" == "$e"/* ]]; }; then skip=1; fi
    done <<< "$excludes"
    [ "$skip" = 1 ] || bad "(0) $d matches the member glob \"$g\" but has no Cargo.toml: add one, or add the directory to exclude in Cargo.toml"
  done
done <<< "$globs"
shopt -u nullglob dotglob
if [ "$fail" = 1 ]; then
  echo "FAIL: (0) later checks need a loadable workspace; stopping"
  exit 1
fi
ok "(0) every directory under the member globs has a Cargo.toml or is excluded"

# absent_from <cargo tree args...>: the last arg must not be in the given graph. cargo tree exits
# 101 with "did not match any packages" when the package is not in the graph.
absent_from() {
  local out
  if out="$(cargo tree --locked --target all "$@" 2>&1)"; then
    echo "$out"
    return 1
  fi
  grep -q "did not match any packages" <<< "$out" || { echo "$out"; return 2; }
}

# features_of <package> <cargo tree args...>: the features that <package> has in that graph, one
# line per package instance, comma-separated (an empty line means no features). No output when
# <package> is not in the graph; exit 2 when cargo tree fails. Dev edges are included, so the
# graph is the one a test build of the selected package resolves; the shipped binary's graph is
# a subset of it.
features_of() {
  local pkg="$1" out
  shift
  out="$(cargo tree --locked --target all "$@" -e normal,build,dev --prefix none -f '{p}|{f}')" ||
    { echo "cargo tree $* failed" >&2; return 2; }
  awk -F'|' -v p="$pkg v" 'index($1, p) == 1 { sub(/ \(\*\)$/, "", $2); print $2 }' <<< "$out" | sort -u
}

# has_feature <features_of output> <feature>
has_feature() {
  local s=",${1//$'\n'/,},"
  [[ "$s" == *",$2,"* ]]
}

# feature_check <check> <package> <feature> <want: on|off> <label> <cargo tree args...>
feature_check() {
  local check="$1" pkg="$2" feat="$3" want="$4" label="$5" f
  shift 5
  if ! f="$(features_of "$pkg" "$@")"; then
    bad "($check) cargo tree $* failed"
  elif has_feature "$f" "$feat"; then
    if [ "$want" = on ]; then ok "($check) $label has $pkg feature $feat"; else bad "($check) $label turns on $pkg feature $feat"; fi
  else
    if [ "$want" = off ]; then ok "($check) $label has no $pkg feature $feat"; else bad "($check) $label does not show $pkg feature $feat"; fi
  fi
}

# 1) No tsrs in the engine graph: `cargo tree -i tsrs_core` is empty for the whole root workspace.
if absent_from --workspace -e normal,build,dev -i tsrs_core; then ok "(1) no tsrs_core in the root workspace"; else bad "(1) tsrs_core is in the root workspace graph (or cargo tree failed)"; fi

meta="$(cargo metadata --locked --format-version 1)" || { bad "cargo metadata --locked failed (is Cargo.lock up to date?)"; exit 1; }
members="$(jq -r '.workspace_members[]' <<< "$meta")"

# member_exists <name>, member_deps <name>: a workspace member and the package names of its
# normal and build dependencies (dev-dependencies are left out), one per line.
member_exists() {
  jq -e --arg n "$1" '.workspace_members as $m | .packages[] | select(.name == $n and (.id as $id | $m | index($id)))' <<< "$meta" > /dev/null
}
member_deps() {
  jq -r --arg n "$1" '.workspace_members as $m | .packages[] | select(.name == $n and (.id as $id | $m | index($id))) | .dependencies[] | select(.kind != "dev") | .name' <<< "$meta" | sort -u
}

# deps_within <check> <crate> <allowed...>: the crate's normal and build dependencies are a
# subset of the allowed names (an empty list allows none).
deps_within() {
  local check="$1" crate="$2" extra
  shift 2
  if ! member_exists "$crate"; then ok "($check) $crate does not exist yet"; return; fi
  extra="$(member_deps "$crate" | grep -vxF -f <(printf '%s\n' "$@") | paste -sd ' ' - || true)"
  if [ -z "$extra" ] && [ $# = 0 ]; then
    ok "($check) $crate has 0 normal/build dependencies"
  elif [ -z "$extra" ]; then
    ok "($check) $crate normal/build dependencies are within {$(IFS=,; echo "$*")}"
  elif [ $# = 0 ]; then
    bad "($check) $crate must have 0 normal/build dependencies; it has: $extra"
  else
    bad "($check) $crate has normal/build dependencies outside {$(IFS=,; echo "$*")}: $extra"
  fi
}

# 2) Unicode pin: every unicode-id-start in the graph is >= 1.5.0 (Unicode 17).
vers="$(jq -r '.packages[] | select(.name == "unicode-id-start") | .version' <<< "$meta")"
if [ -z "$vers" ]; then
  ok "(2) unicode-id-start not in the graph yet"
else
  for v in $vers; do
    if [ "$(printf '%s\n' 1.5.0 "$v" | sort -V | head -1)" = 1.5.0 ]; then ok "(2) unicode-id-start $v >= 1.5.0"; else bad "(2) unicode-id-start $v < 1.5.0"; fi
  done
fi

# 3) ep9_hints has 0 normal and build dependencies (H37).
deps_within 3 ep9_hints

# 4) The `object` crate has an exact `=` pin in every workspace member that uses it (H35).
reqs="$(jq -r --argjson m "$(jq -c '.workspace_members' <<< "$meta")" \
  '.packages[] | select(.id as $id | $m | index($id)) | .name as $p | .dependencies[] | select(.name == "object") | "\($p) \(.req)"' <<< "$meta")"
if [ -z "$reqs" ]; then
  ok "(4) no member uses the object crate yet"
else
  while read -r p req; do
    if [[ "$req" == =* ]]; then ok "(4) $p pins object $req"; else bad "(4) $p uses object $req (needs an exact = pin)"; fi
  done <<< "$reqs"
fi

# 5) The jitless ep9 (ep9_cli without default features) links no JIT crate (H27).
if grep -q "ep9_cli" <<< "$members"; then
  for c in ep9_masm ep9_baseline ep9_opt ep9_rx2; do
    if absent_from -p ep9_cli --no-default-features -e normal,build -i "$c"; then ok "(5) jitless ep9 has no $c"; else bad "(5) jitless ep9 links $c"; fi
  done
fi

# 6) ep9_math has 0 normal and build dependencies (H36).
deps_within 6 ep9_math

# 7) ep9_facts depends on ep9_bytecode only (H16: a fact holds no VM or heap type), and ep9_bytecode on ep9_mem
#    only (H2, H41: the memory of the tables of a unit).
deps_within 7 ep9_facts ep9_bytecode
deps_within 7 ep9_bytecode ep9_mem

# 8) ep9_builtins reaches the engine only through ep9_vm, plus ep9_math (Math, H20), ep9_temporal
#    (Temporal; SPEC-T-D11, check 18 keeps its edges) and ep9_intl (Intl; INTL-I1-D1, check 24).
deps_within 8 ep9_builtins ep9_vm ep9_math ep9_temporal ep9_intl

# 9) The jitless ep9 has no `jit` feature anywhere in its graph (H27): no ep9_platform "jit".
#    Control: the default ep9 must show it, so a broken jit chain or a cargo output change that
#    hides features fails here instead of passing silently.
if grep -q "ep9_cli" <<< "$members"; then
  feature_check 9 ep9_platform jit on "control: the default ep9 (-p ep9_cli)" -p ep9_cli
  feature_check 9 ep9_platform jit off "the jitless ep9 (-p ep9_cli --no-default-features)" -p ep9_cli --no-default-features
fi

# 10) ep9_unit's `aot` feature (the unit writer) is never in the ep9 graph, default or jitless
#     (H27). Control: `-p ep9_unit --features aot` must show it.
if member_exists ep9_unit; then
  feature_check 10 ep9_unit aot on "control: -p ep9_unit --features aot" -p ep9_unit --features aot
  if grep -q "ep9_cli" <<< "$members"; then
    feature_check 10 ep9_unit aot off "the default ep9 (-p ep9_cli)" -p ep9_cli
    feature_check 10 ep9_unit aot off "the jitless ep9 (-p ep9_cli --no-default-features)" -p ep9_cli --no-default-features
  fi
else
  ok "(10) ep9_unit does not exist yet"
fi

# 11) The ep9_vm features `spike-native` (Spike B's native entry) and `ic-stats` (IC counters)
#     and `fastdiff-hits` (FASTDIFF hit counts), `tier-stats` (T1 report counts) and `tier-stress` (tests) are never in
#     the ep9 graph, default or jitless (plan M0 month 2, rule 11; H27). Control: -p ep9_vm, all 4.
if grep -q "ep9_cli" <<< "$members" && member_exists ep9_vm; then
  for feat in spike-native ic-stats fastdiff-hits tier-stats tier-stress; do
    feature_check 11 ep9_vm "$feat" on "control: -p ep9_vm --features spike-native,ic-stats,fastdiff-hits,tier-stats,tier-stress" -p ep9_vm --features spike-native,ic-stats,fastdiff-hits,tier-stats,tier-stress
    feature_check 11 ep9_vm "$feat" off "the default ep9 (-p ep9_cli)" -p ep9_cli
    feature_check 11 ep9_vm "$feat" off "the jitless ep9 (-p ep9_cli --no-default-features)" -p ep9_cli --no-default-features
  done
fi

# 12) H5: the bytecode compiler is always linked. ep9 (the runtime crate, ep9_cli for now) has
#     ep9_frontend in its normal graph, default and jitless; eval reaches it through the
#     IsolateConfig::compiler hook. Control: ep9_vm's graph must not show ep9_frontend (ep9_vm
#     has no edge to it), so a query that always matches fails here instead of passing.
# present_in <package> <cargo tree args... -i <dep>>: <package> reaches <dep> in the given graph.
# cargo tree must exit 0, and its stdout (the inverted tree, one node per line with
# --prefix none) must hold a "<package> v" node. Only stdout is read: for a graph without <dep>
# on those edges cargo tree exits 0 with "warning: nothing to print." on stderr and no stdout.
present_in() {
  local pkg="$1" out
  shift
  out="$(cargo tree --locked --target all --prefix none -p "$pkg" "$@")" || return 1
  grep -q "^$pkg v" <<< "$out"
}
if grep -q "ep9_cli" <<< "$members"; then
  if absent_from -p ep9_vm -e normal,build -i ep9_frontend; then ok "(12) control: ep9_vm has no ep9_frontend"; else bad "(12) control: ep9_vm reaches ep9_frontend (or cargo tree failed)"; fi
  # Control for present_in: ep9_builtins has ep9_frontend only as a dev-dependency (check 8
  # keeps its normal edges to ep9_vm and ep9_math), so on normal edges cargo tree prints
  # nothing and present_in must say no.
  if present_in ep9_builtins -e normal -i ep9_frontend 2>/dev/null; then bad "(12) control: present_in accepts ep9_builtins -> ep9_frontend on normal edges (a dev-only edge)"; else ok "(12) control: present_in rejects a dev-only edge (ep9_builtins -e normal -i ep9_frontend)"; fi
  if present_in ep9_cli -e normal -i ep9_frontend; then ok "(12) the default ep9 (-p ep9_cli) links ep9_frontend"; else bad "(12) the default ep9 (-p ep9_cli) does not link ep9_frontend"; fi
  if present_in ep9_cli --no-default-features -e normal -i ep9_frontend; then ok "(12) the jitless ep9 (-p ep9_cli --no-default-features) links ep9_frontend"; else bad "(12) the jitless ep9 does not link ep9_frontend"; fi
fi

# 13) H23: release builds abort on a panic, so no panic unwinds through a JIT or AOT frame.
#     [profile.release] of Cargo.toml has `panic = "abort"` (dev-opt inherits it), and no other
#     profile table and no .cargo/config.toml (or legacy .cargo/config) sets `panic`. cargo tree
#     and cargo metadata do not show profiles, so this reads the files. TOML can spell the key in
#     many ways (`"panic" =`, `'panic' =`, `release.panic =`, `release = { panic = ... }`, a
#     \u escape in a quoted key), so the scan flags every line where `panic` can be a key, and a
#     line with a quoted key that holds an escape; it may flag more than cargo reads, never less.
#     Controls: the scan must flag each spelling in a sample, must not flag `panic_x` or
#     `no-panic` keys or a comment line, and the Cargo.toml rule must accept only the one line.
# panic_keys <file>: "<table> <line>" for every such line; the table is the last [header] seen.
panic_keys() {
  awk 'BEGIN {
      q = sprintf("%c", 39)
      key = "(^|[.{,[:space:]\"" q "])panic[\"" q "]?[[:space:]]*="
      esc = "\\\\[uU][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][^\"" q "=]*[\"" q "][[:space:]]*="
    }
    /^[[:space:]]*#/ { next }
    /^[[:space:]]*\[/ { t = $0; sub(/[[:space:]]*#.*/, "", t); gsub(/[[:space:]]/, "", t); next }
    $0 ~ key || $0 ~ esc { l = $0; sub(/^[[:space:]]+/, "", l); sub(/[[:space:]]+$/, "", l); print t " " l }' "$1"
}
# release_abort_only <keys>: the keys of Cargo.toml are exactly [profile.release] panic = "abort".
release_abort_only() {
  [ "$(grep -c . <<< "$1")" = 1 ] &&
    grep -Eq '^\[profile\.release\] panic[[:space:]]*=[[:space:]]*"abort"[[:space:]]*(#.*)?$' <<< "$1"
}
control=""
while IFS= read -r sample; do
  [ -n "$(panic_keys <(printf '%b' "$sample"))" ] || control="$control [$sample]"
done <<'SAMPLES'
[profile.dev] # x\n  panic = "unwind"  # y\n[x]\n
[profile.release]\n"panic" = "unwind"\n
[profile.release]\n'panic' = "unwind"\n
[profile]\nrelease.panic = "unwind"\n
[profile]\nrelease . "panic" = "unwind"\n
[profile]\nrelease = { panic = "unwind" }\n
[profile]\nrelease = { opt-level = 3,panic = "unwind" }\n
[profile]\nrelease = { debug = "#", panic = "unwind" }\n
[profile.release]\n"pan\\u0069c" = "unwind"\n
SAMPLES
if [ -n "$(panic_keys <(printf '[profile.release]\npanic_x = 1\nno-panic = 2\n  # panic = "unwind"\n'))" ]; then
  control="$control [panic_x, no-panic or a comment line flagged]"
fi
release_abort_only "$(panic_keys <(printf '[profile.release] # r\npanic = "abort" # H23\n'))" ||
  control="$control [the Cargo.toml rule rejects the one allowed line]"
release_abort_only "$(panic_keys <(printf '[profile.release]\npanic = "abort"\n[profile.dev]\n"panic" = "unwind"\n'))" &&
  control="$control [the Cargo.toml rule accepts a second panic key]"
if [ -z "$control" ]; then
  keys="$(panic_keys Cargo.toml)"
  if release_abort_only "$keys"; then
    ok "(13) [profile.release] has panic = \"abort\", and no other profile sets panic"
  else
    bad "(13) Cargo.toml must set panic = \"abort\" in [profile.release] and nowhere else, in no other spelling (H23); found: $(if [ -n "$keys" ]; then paste -sd ';' - <<< "$keys"; else echo "no panic key"; fi)"
  fi
  for f in .cargo/config.toml .cargo/config; do
    if [ -f "$f" ] && [ -n "$(panic_keys "$f")" ]; then
      bad "(13) $f sets panic: $(panic_keys "$f" | paste -sd ';' -)"
    else
      ok "(13) $f sets no panic"
    fi
  done
else
  bad "(13) control: the panic scan failed on samples:$control"
fi

# 14) ep9_regexp is reached only from ep9_vm (08-repo section 2; decisions-log M4-PLAN-D15):
#     no other workspace member has an edge to it, of any kind (normal, build or dev), so
#     builtins reach the RegExp backend only through Cx methods. Check 8 keeps ep9_builtins'
#     own edges. Control: the same query on a sample graph with an ep9_builtins -> ep9_regexp
#     edge must name ep9_builtins, so a query that never matches fails here.
# dependents_of <name> <metadata json>: the workspace members with a direct edge to <name>.
dependents_of() {
  jq -r --arg n "$1" '.workspace_members as $m | .packages[] | select(.id as $id | $m | index($id)) | select(any(.dependencies[]; .name == $n)) | .name' <<< "$2" | sort -u
}
sample='{"workspace_members":["b","v","r"],"packages":[{"id":"b","name":"ep9_builtins","dependencies":[{"name":"ep9_vm"},{"name":"ep9_regexp"}]},{"id":"v","name":"ep9_vm","dependencies":[{"name":"ep9_regexp"}]},{"id":"r","name":"ep9_regexp","dependencies":[]}]}'
if [ "$(dependents_of ep9_regexp "$sample" | paste -sd ' ' -)" != "ep9_builtins ep9_vm" ]; then
  bad "(14) control: the query does not find ep9_builtins -> ep9_regexp in a sample graph"
elif ! member_exists ep9_regexp; then
  ok "(14) ep9_regexp does not exist yet"
else
  users="$(dependents_of ep9_regexp "$meta" | paste -sd ' ' -)"
  if [ "$users" = ep9_vm ]; then ok "(14) only ep9_vm depends on ep9_regexp"; else bad "(14) ep9_regexp must have ep9_vm as its only dependent; it has: ${users:-none}"; fi
fi

# 15) ep9_cli: only the modules `reprl` and `snapshot` (it vouches for the image inside the
#     program file) opt out of `#![deny(unsafe_code)]` (plan v9 V9-A3; a
#     crate-level `forbid` cannot be relaxed for one module, so the crate uses `deny`, which any
#     later `allow` would relax). Every line of crates/ep9_cli/src that names `unsafe_code` must be
#     main.rs `#![deny(unsafe_code)]` or main.rs `#[allow(unsafe_code)]` followed by `mod reprl;`
#     or `mod snapshot;`. Controls: the rule accepts those three lines and rejects a sample with one
#     more allow.
# unsafe_code_lines <files...>: "<file>: <line>" per line that names unsafe_code; after an
# allow, expect or warn line, " => <next line>" is added.
unsafe_code_lines() {
  awk '/unsafe_code/ { l = $0; gsub(/^[[:space:]]+|[[:space:]]+$/, "", l); out = FILENAME ": " l
      if (l ~ /allow|expect|warn/ && (getline n) > 0) { gsub(/^[[:space:]]+|[[:space:]]+$/, "", n); out = out " => " n }
      print out }' "$@"
}
cli_unsafe_ok() {
  [ "$1" = "crates/ep9_cli/src/main.rs: #![deny(unsafe_code)]
crates/ep9_cli/src/main.rs: #[allow(unsafe_code)] => mod reprl;
crates/ep9_cli/src/main.rs: #[allow(unsafe_code)] => mod snapshot;" ]
}
good='crates/ep9_cli/src/main.rs: #![deny(unsafe_code)]
crates/ep9_cli/src/main.rs: #[allow(unsafe_code)] => mod reprl;
crates/ep9_cli/src/main.rs: #[allow(unsafe_code)] => mod snapshot;'
sample="$(unsafe_code_lines <(printf '#[allow(dead_code, unsafe_code)]\nfn f() {}\n'))"
if ! cli_unsafe_ok "$good" || cli_unsafe_ok "$good
$sample" || [ "${sample#*: }" != '#[allow(dead_code, unsafe_code)] => fn f() {}' ]; then
  bad "(15) control: the ep9_cli unsafe_code rule does not accept the 3 lines or does not reject one more allow"
else
  lines="$(unsafe_code_lines $(find crates/ep9_cli/src -name '*.rs' | LC_ALL=C sort))"
  if cli_unsafe_ok "$lines"; then
    ok "(15) ep9_cli denies unsafe_code; only mod reprl and mod snapshot allow it"
  else
    bad "(15) ep9_cli: only main.rs '#![deny(unsafe_code)]' and '#[allow(unsafe_code)]' for mod reprl and mod snapshot may name unsafe_code; found: $(paste -sd ';' - <<< "$lines")"
  fi
fi

# 16) The regress fork is live (V9-D15; third_party/patches/regress/README.md). A [patch] table
#     applies only at its own workspace root, so the root, spikes/spike-b, spikes/spike-c, fuzz
#     (RX1-FUZZ-EXEC) each have a `[patch.crates-io] regress` path entry. In each of the 4
#     workspaces `cargo metadata --locked` must show regress, and every regress package must have
#     no source (a path package) and the manifest third_party/regress/Cargo.toml
#     (scripts/sync-regress.sh makes it). Without the entry regress comes from crates.io (or the
#     lock no longer matches) and this fails. Controls: a sample graph with a crates.io regress
#     must fail the rule and a sample with the path package must pass it, so a rule that always
#     (or never) passes fails. The same for icu_calendar (INTL W1 R2; third_party/patches/icu4x)
#     in the root and spikes/spike-c (not in spike-b and fuzz): the path package with the manifest
#     third_party/icu4x/components/calendar/Cargo.toml (scripts/sync-icu4x.sh makes it). The same
#     for oxc_parser (H01 layer 1; third_party/patches/oxc) in all 4 workspaces (each builds
#     ep9_frontend): the path package with the manifest third_party/oxc/crates/oxc_parser/Cargo.toml
#     (scripts/sync-oxc.sh makes it).
# fork_live <metadata json> [<package> <manifest path suffix>]: 0 when the graph has the
# package (default regress) and each copy of it is the path package with that manifest.
fork_live() {
  local name=${2:-regress} suffix=${3:-/third_party/regress/Cargo.toml} rows
  rows="$(jq -r --arg n "$name" '.packages[] | select(.name == $n) | "\(.source // "path")|\(.manifest_path)"' <<< "$1")" || return 1
  [ -n "$rows" ] || return 1
  while IFS='|' read -r src mp; do
    [ "$src" = path ] && [[ "$mp" == *"$suffix" ]] || return 1
  done <<< "$rows"
}
icu_cal=/third_party/icu4x/components/calendar/Cargo.toml
oxc_par=/third_party/oxc/crates/oxc_parser/Cargo.toml
reg='{"packages":[{"name":"memchr","source":"registry+https://github.com/rust-lang/crates.io-index","manifest_path":"/c/registry/src/memchr-2.8.3/Cargo.toml"},{"name":"regress","source":"registry+https://github.com/rust-lang/crates.io-index","manifest_path":"/c/registry/src/regress-0.12.0/Cargo.toml"}]}'
fork='{"packages":[{"name":"regress","source":null,"manifest_path":"/w/third_party/regress/Cargo.toml"}]}'
icu_reg='{"packages":[{"name":"icu_calendar","source":"registry+https://github.com/rust-lang/crates.io-index","manifest_path":"/c/registry/src/icu_calendar-2.3.0/Cargo.toml"}]}'
icu_fork='{"packages":[{"name":"icu_calendar","source":null,"manifest_path":"/w/third_party/icu4x/components/calendar/Cargo.toml"}]}'
oxc_reg='{"packages":[{"name":"oxc_parser","source":"registry+https://github.com/rust-lang/crates.io-index","manifest_path":"/c/registry/src/oxc_parser-0.158.0/Cargo.toml"}]}'
oxc_fork='{"packages":[{"name":"oxc_parser","source":null,"manifest_path":"/w/third_party/oxc/crates/oxc_parser/Cargo.toml"}]}'
if fork_live "$reg" || ! fork_live "$fork" || fork_live '{"packages":[]}' \
  || fork_live "$icu_reg" icu_calendar "$icu_cal" || ! fork_live "$icu_fork" icu_calendar "$icu_cal" \
  || fork_live "$fork" icu_calendar "$icu_cal" \
  || fork_live "$oxc_reg" oxc_parser "$oxc_par" || ! fork_live "$oxc_fork" oxc_parser "$oxc_par"; then
  bad "(16) control: the fork rule passes a crates.io regress, icu_calendar or oxc_parser or an empty graph, or fails the path package, in a sample graph"
else
  for m in Cargo.toml spikes/spike-b/Cargo.toml spikes/spike-c/Cargo.toml fuzz/Cargo.toml; do
    if ! wmeta="$(cargo metadata --locked --format-version 1 --manifest-path "$m")"; then
      bad "(16) cargo metadata --locked --manifest-path $m failed (run scripts/sync-regress.sh first; is the lock up to date?)"
    elif fork_live "$wmeta"; then
      ok "(16) $m: regress is the fork checkout third_party/regress (path package, no registry source)"
    else
      found="$(jq -r '.packages[] | select(.name == "regress") | "\(.source // "path") \(.manifest_path)"' <<< "$wmeta" | paste -sd ';' -)"
      bad "(16) $m: regress must be only the third_party/regress path package; found: ${found:-no regress}"
    fi
    if [ -z "$wmeta" ]; then
      :
    elif fork_live "$wmeta" oxc_parser "$oxc_par"; then
      ok "(16) $m: oxc_parser is the patched checkout third_party/oxc/crates/oxc_parser (path package, no registry source)"
    else
      found="$(jq -r '.packages[] | select(.name == "oxc_parser") | "\(.source // "path") \(.manifest_path)"' <<< "$wmeta" | paste -sd ';' -)"
      bad "(16) $m: oxc_parser must be only the third_party/oxc/crates/oxc_parser path package (run scripts/sync-oxc.sh); found: ${found:-no oxc_parser}"
    fi
    [ "$m" = spikes/spike-b/Cargo.toml ] || [ "$m" = fuzz/Cargo.toml ] && continue
    if [ -z "$wmeta" ]; then
      :
    elif fork_live "$wmeta" icu_calendar "$icu_cal"; then
      ok "(16) $m: icu_calendar is the patched checkout third_party/icu4x/components/calendar (path package, no registry source)"
    else
      found="$(jq -r '.packages[] | select(.name == "icu_calendar") | "\(.source // "path") \(.manifest_path)"' <<< "$wmeta" | paste -sd ';' -)"
      bad "(16) $m: icu_calendar must be only the third_party/icu4x/components/calendar path package (run scripts/sync-icu4x.sh); found: ${found:-no icu_calendar}"
    fi
  done
fi

# 17) ep9_bigint (BigInt digits on dashu; design SPEC-T-D3) is reached only from ep9_vm, as
#     ep9_regexp in check 14: no other workspace member has an edge to it, of any kind, so
#     builtins and ep9_temporal reach BigInt only through Cx methods. dashu-int has ep9_bigint as
#     its only workspace dependent. Control: check 14's query on its sample graph (above).
if ! member_exists ep9_bigint; then
  ok "(17) ep9_bigint does not exist yet"
else
  users="$(dependents_of ep9_bigint "$meta" | paste -sd ' ' -)"
  if [ "$users" = ep9_vm ] || [ -z "$users" ]; then ok "(17) ep9_bigint has no dependent but ep9_vm (${users:-none yet})"; else bad "(17) ep9_bigint must have ep9_vm as its only dependent; it has: $users"; fi
  users="$(dependents_of dashu-int "$meta" | paste -sd ' ' -)"
  if [ "$users" = ep9_bigint ]; then ok "(17) only ep9_bigint depends on dashu-int"; else bad "(17) dashu-int must have ep9_bigint as its only dependent; it has: ${users:-none}"; fi
fi

# 18) ep9_temporal (design SPEC-T-D11, D12, D19) reaches the engine only through ep9_vm's Cx;
#     its other normal edges are temporal, its time-zone provider and data reader, and libm
#     (for `force-soft-floats` only).
deps_within 18 ep9_temporal ep9_vm temporal timezone_provider zoneinfo64 libm

# 19) temporal, timezone_provider and zoneinfo64 have ep9_temporal as their only workspace
#     dependent, so builtins reach Temporal only through ep9_temporal's modules. temporal_rs has
#     none: that package is only `pub use temporal::*` since 1.0, a second way in (our alias
#     `temporal_rs` is the package temporal). Control: check 14's query on its sample graph
#     (above) must find a second dependent.
if ! member_exists ep9_temporal; then
  ok "(19) ep9_temporal does not exist yet"
else
  for c in temporal timezone_provider zoneinfo64; do
    users="$(dependents_of "$c" "$meta" | paste -sd ' ' -)"
    if [ "$users" = ep9_temporal ]; then ok "(19) only ep9_temporal depends on $c"; else bad "(19) $c must have ep9_temporal as its only dependent; it has: ${users:-none}"; fi
  done
  users="$(dependents_of temporal_rs "$meta" | paste -sd ' ' -)"
  if [ -z "$users" ]; then ok "(19) no workspace crate depends on the old package temporal_rs"; else bad "(19) no workspace crate may depend on the old package temporal_rs; it has: $users"; fi
fi

# 20) Features in the shipped graph (-p ep9_cli, default and jitless): temporal has no `sys`,
#     `sys-local`, `compiled_data` or `tzdb` (no host clock or zone outside ep9_platform, C20;
#     no tzif provider, wrong at 0.2.6); timezone_provider has no `tzif` and has `zoneinfo64`
#     (the control: a query that sees no features fails here); libm has `force-soft-floats`
#     (H36: no hardware FMA). Before ep9_temporal is in the ep9 graph the check reads
#     -p ep9_temporal.
if member_exists ep9_temporal; then
  if present_in ep9_cli -e normal -i ep9_temporal 2>/dev/null; then
    graphs=("-p ep9_cli" "-p ep9_cli --no-default-features")
  else
    graphs=("-p ep9_temporal")
  fi
  for g in "${graphs[@]}"; do
    # shellcheck disable=SC2086
    {
      for feat in sys sys-local compiled_data tzdb; do
        feature_check 20 temporal "$feat" off "$g" $g
      done
      feature_check 20 timezone_provider tzif off "$g" $g
      feature_check 20 timezone_provider zoneinfo64 on "control: $g" $g
      feature_check 20 libm force-soft-floats on "$g" $g
    }
  done
else
  ok "(20) ep9_temporal does not exist yet"
fi

# 21) ep9_masm has 0 normal and build dependencies (H34: one instruction stream for JIT and unit
#     code, no LLVM; an encoder crate, 04-execution section 5, joins this list when T1 needs one).
deps_within 21 ep9_masm

# 22) ep9_rx1 (RX1, the irregexp port; plan v12 section 7.2, decisions-log M6-ORCH-300) is
#     reached only from ep9_vm and from ep9_rx2 (its machine code, RX2), as ep9_regexp in check 14:
#     no other workspace member has an edge to it, of any kind (normal, build or dev). ep9_vm has
#     both as optional dependencies (features `rx1`, `rx2`), and is the only dependent of ep9_rx2;
#     no dependent passes too. Control: check 14's query on its sample graph (above).
if ! member_exists ep9_rx1; then
  ok "(22) ep9_rx1 does not exist yet"
else
  users="$(dependents_of ep9_rx1 "$meta" | paste -sd ' ' -)"
  case $users in
    "ep9_rx2 ep9_vm" | ep9_vm | "") ok "(22) ep9_rx1 has no dependent but ep9_vm and ep9_rx2 (${users:-none yet})" ;;
    *) bad "(22) ep9_rx1 must have no dependent but ep9_vm and ep9_rx2; it has: $users" ;;
  esac
  if member_exists ep9_rx2; then
    users="$(dependents_of ep9_rx2 "$meta" | paste -sd ' ' -)"
    if [ "$users" = ep9_vm ] || [ -z "$users" ]; then ok "(22) ep9_rx2 has no dependent but ep9_vm (${users:-none yet})"; else bad "(22) ep9_rx2 must have ep9_vm as its only dependent; it has: $users"; fi
  fi
fi

# 23) The jitless ep9 has the ep9_platform `unwind` feature, and no `jit` (H27-Q3, H28; DL
#     M6-ORCH-298, MODES-CHECK-w33 MC-w33-2.2): ep9_vm turns `unwind` on in every build, so the
#     jitless ep9 can register the unwind data of loaded AOT unit text. The default ep9 has it
#     too. Control: `-p ep9_platform` alone must not show `unwind` (ep9_platform has no default
#     features), so a query that always sees the feature fails here.
if grep -q "ep9_cli" <<< "$members"; then
  feature_check 23 ep9_platform unwind off "control: -p ep9_platform" -p ep9_platform
  feature_check 23 ep9_platform unwind on "the jitless ep9 (-p ep9_cli --no-default-features)" -p ep9_cli --no-default-features
  feature_check 23 ep9_platform jit off "the jitless ep9 (-p ep9_cli --no-default-features)" -p ep9_cli --no-default-features
  feature_check 23 ep9_platform unwind on "the default ep9 (-p ep9_cli)" -p ep9_cli
fi

# 24) ep9_intl (INTL-I1-D1, layout B) reaches the engine only through ep9_vm's Cx and reads
#     Temporal objects and the tz data through ep9_temporal's pub API; its other normal edges
#     are the ICU4X 2.4 components of INTL-I1-D5 and their base crates, and icu_normalizer (NFD
#     and the ccc for the collator's stream-safe step; icu_collator's own dependency).
deps_within 24 ep9_intl ep9_vm ep9_temporal icu_locale_core icu_locale icu_collator icu_normalizer icu_decimal fixed_decimal icu_plurals icu_list icu_segmenter icu_casemap icu_experimental icu_calendar icu_time icu_datetime icu_provider writeable tinystr zerovec icu_collections

# 25) The ICU4X components that only Intl uses have ep9_intl as their only workspace dependent
#     (any edge kind, as check 19), so builtins and ep9_temporal reach them only through
#     ep9_intl. Not listed: icu_calendar (temporal), icu_segmenter (textwrap, through
#     oxc_diagnostics), icu_locale_core and icu_provider (base crates of every icu graph).
#     Control: check 14's query on its sample graph (above).
if ! member_exists ep9_intl; then
  ok "(25) ep9_intl does not exist yet"
else
  for c in icu_locale icu_collator icu_normalizer icu_decimal fixed_decimal icu_plurals icu_list icu_casemap icu_experimental icu_time icu_datetime; do
    users="$(dependents_of "$c" "$meta" | paste -sd ' ' -)"
    if [ "$users" = ep9_intl ]; then ok "(25) only ep9_intl depends on $c"; else bad "(25) $c must have ep9_intl as its only dependent; it has: ${users:-none}"; fi
  done
fi

# 26) ICU4X features in the shipped graph (-p ep9_cli, default and jitless; INTL-I1-D5):
#     icu_segmenter has no `lstm` and no `auto` (lstm needs core_maths: H36); fixed_decimal,
#     icu_decimal and icu_experimental have no `ryu`; no icu crate has `serde` or `datagen`.
#     Control: icu_collator has `compiled_data` (a query that sees no features fails here).
#     Before ep9_intl is in the ep9 graph the check reads -p ep9_intl.
if member_exists ep9_intl; then
  if present_in ep9_cli -e normal -i ep9_intl 2>/dev/null; then
    graphs=("-p ep9_cli" "-p ep9_cli --no-default-features")
  else
    graphs=("-p ep9_intl")
  fi
  for g in "${graphs[@]}"; do
    # shellcheck disable=SC2086
    {
      for feat in lstm auto; do
        feature_check 26 icu_segmenter "$feat" off "$g" $g
      done
      for c in fixed_decimal icu_decimal icu_experimental; do
        feature_check 26 "$c" ryu off "$g" $g
      done
      for c in icu_locale_core icu_locale icu_collator icu_decimal icu_plurals icu_list icu_segmenter icu_casemap icu_experimental icu_calendar icu_time icu_datetime icu_provider; do
        for feat in serde datagen; do
          feature_check 26 "$c" "$feat" off "$g" $g
        done
      done
      feature_check 26 icu_collator compiled_data on "control: $g" $g
    }
  done
else
  ok "(26) ep9_intl does not exist yet"
fi

# 27) The ep9-typecheck lock is the tsrs lock plus only ep9-typecheck and ep9_hints (H26:42;
#     08 section 7): each other package has the tsrs version, source and checksum. The script
#     prints its own PASS or FAIL lines. In CI this job first syncs tsrs and makes the lock as
#     scripts/sync-tsrs.sh step 2 does (cp, then `cargo update --workspace`: it resolves and
#     builds nothing; the lock does not depend on the OS), so the guard compares on every PR.
#     In CI a lock already on disk is not used (the sync and the cp make both again), and a lock
#     absent FAILs. A lock that git tracks FAILs (in and out of CI): both are made from the pin,
#     never committed (.gitignore). Outside CI the locks on disk are compared (a lock absent: a
#     pass with a note). sp-tsrs-win runs the guard again after its own sync.
tracked27="$(git ls-files -- third_party/tsrs/Cargo.lock tools/ep9-typecheck/Cargo.lock | paste -sd ' ' -)"
if [ -n "$tracked27" ]; then
  bad "(27) a lock is tracked by git; both are made from the pin, never committed (.gitignore): $tracked27"
else
  ok "(27) neither lock is tracked by git"
fi
if [ "${CI:-}" = true ]; then
  # bash -c: sync_dep needs errexit, which an `if` or `||` turns off in the caller's shell.
  # shellcheck disable=SC2016  # the inner bash expands $PWD
  sync27='set -euo pipefail; root="$PWD"; . scripts/sync-lib.sh; sync_dep tsrs https://github.com/oxc-project/tsrs.git'
  if ! { { bash -c "$sync27" || { echo "::warning::the tsrs sync failed; one retry in 20 s"; sleep 20; bash -c "$sync27"; }; } &&
    chan27="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' third_party/tsrs/rust-toolchain.toml)" && [ -n "$chan27" ] &&
    cp third_party/tsrs/Cargo.lock tools/ep9-typecheck/Cargo.lock &&
    (cd tools/ep9-typecheck && CARGO_TARGET_DIR="$PWD/target" cargo "+$chan27" update --workspace); }; then
    bad "(27) cannot make the ep9-typecheck lock in CI (the tsrs sync, then the sync-tsrs.sh step 2 form)"
  fi
fi
bash tools/ep9-typecheck/lock-guard.sh || fail=1

# 28) ep9_baseline (H38) has normal and build dependencies within {ep9_masm, ep9_bytecode,
#     ep9_unit}. The H38 R7 lock ended with DL row T1-UNLOCK, and the S4b translator PR takes the
#     bytecode edge and the site table edge (the T1 S4 design section 12). Since T1 PR 3 (seam
#     S-1) it is the translator only: the code space is in ep9_tier, so it has no ep9_platform
#     edge (the translator places no code).
deps_within 28 ep9_baseline ep9_masm ep9_bytecode ep9_unit

# 29) ep9_tier is the one workspace member that depends on ep9_baseline or on ep9_opt (any edge kind), and
#     only ep9_cli and ep9_test262 depend on ep9_tier, each with `default-features = false` (check
#     9 refuses the default `jit`) and `jit` forwarded (the ep9_tier lines below). The jitless ep9
#     and runner link ep9_tier with no `jit` and no T1 crate (check 5 and the lines below).
#     Control: check 14's query on its sample graph (above).
for c in ep9_baseline ep9_opt ep9_tier; do
  if ! member_exists "$c"; then
    ok "(29) $c does not exist yet"
    continue
  fi
  users="$(dependents_of "$c" "$meta" | paste -sd ' ' -)"
  allowed="ep9_cli ep9_test262"
  [ "$c" = ep9_tier ] || allowed=ep9_tier
  if [ -z "$users" ] || [ "$users" = "$allowed" ]; then
    ok "(29) the dependents of $c are within {${allowed}}"
  else
    bad "(29) $c may have only {${allowed}} as a dependent; it has: $users"
  fi
done
# 29, the T1 edges of the binaries: ep9_masm comes in with `jit` only, never `aot` (H27; control:
# -p ep9_masm, whose defaults have it); ep9_tier has `jit` in the default ep9 and runner; the
# jitless runner has no `jit` and no T1 crate (the check 9 and check 5 forms for ep9_test262).
if member_exists ep9_tier; then
  feature_check 29 ep9_masm aot on "control: -p ep9_masm" -p ep9_masm
  feature_check 29 ep9_masm aot off "the default ep9 (-p ep9_cli)" -p ep9_cli
  feature_check 29 ep9_tier jit on "the default ep9 (-p ep9_cli)" -p ep9_cli
  feature_check 29 ep9_tier jit on "the default runner (-p ep9_test262)" -p ep9_test262
  feature_check 29 ep9_platform jit on "control: the default runner (-p ep9_test262)" -p ep9_test262
  feature_check 29 ep9_platform jit off "the jitless runner (-p ep9_test262 --no-default-features)" -p ep9_test262 --no-default-features
  for c in ep9_masm ep9_baseline ep9_opt; do
    if absent_from -p ep9_test262 --no-default-features -e normal,build -i "$c"; then ok "(29) the jitless runner has no $c"; else bad "(29) the jitless runner links $c"; fi
  done
fi

# 30) The source of ep9_baseline has no feature gate (H38 R5: the finalizer call of A3 is the
#     one allowed gate; it is not built yet): no `feature =` of a cfg, cfg_attr or cfg! in any
#     file of the crate, Cargo.toml included. (The R7 half, no ep9_bytecode path, ended with DL
#     row T1-UNLOCK in the S4b translator PR.)
if ! printf '%s\n' '#[cfg(any(test, feature = "x"))]' 'use ep9_bytecode::Op;' | grep -cE 'feature *=' | grep -qx 1; then
  bad "(30) control: the pattern misses a feature gate in a sample"
elif [ ! -d crates/ep9_baseline ]; then
  ok "(30) ep9_baseline does not exist yet"
else
  hits30="$(grep -rnE 'feature *=' crates/ep9_baseline || true)"
  if [ -z "$hits30" ]; then ok "(30) crates/ep9_baseline has no feature gate"; else bad "(30) crates/ep9_baseline has a feature gate (H38 R5): $hits30"; fi
fi

# 31) ep9_url (the ada-url port; DL URL-CRATE, research 38 section 4.1) is a root member (since the
#     join, lane L5 stage 6; DL RT-JOIN) with 0 normal and build dependencies.
#     .github/scripts/rt-guards.mjs URLCRATE keeps its manifest free of every dependency and
#     target table (dev-dependencies too).
if member_exists ep9_url; then deps_within 31 ep9_url; else bad "(31) ep9_url is no root member"; fi

# 32) ep9_url is reached only from ep9_rt (DL URL-CRATE; the check 22 form): no other root
#     workspace member has an edge to it, of any kind (normal, build or dev), and it is a root
#     member. The edges are read by name, so an edge to an excluded ep9_url is seen too.
#     Controls: a sample graph with ep9_url no member must fail; with ep9_url a member, only
#     ep9_rt may depend on it.
# rt_only_err <crate> <metadata json>: empty if the rule holds for the graph, else the reason.
rt_only_err() {
  local users
  if ! jq -e --arg n "$1" '.workspace_members as $m | .packages[] | select(.name == $n and (.id as $id | $m | index($id)))' <<< "$2" > /dev/null; then
    echo "$1 is no root member"
    return
  fi
  users="$(dependents_of "$1" "$2" | paste -sd ' ' -)"
  if [ -n "$users" ] && [ "$users" != ep9_rt ]; then echo "$1 must have ep9_rt as its only dependent; it has: $users"; fi
}
# rt_only <check> <crate>: the 3 controls on sample graphs, then the rule on the root graph.
rt_only() {
  local check="$1" crate="$2" err users
  local own="{\"id\":\"o\",\"name\":\"$crate\",\"dependencies\":[]}"
  local b="{\"id\":\"b\",\"name\":\"ep9_builtins\",\"dependencies\":[{\"name\":\"$crate\",\"kind\":\"dev\"}]}"
  local r="{\"id\":\"r\",\"name\":\"ep9_rt\",\"dependencies\":[{\"name\":\"$crate\",\"kind\":null}]}"
  if [ -z "$(rt_only_err "$crate" "{\"workspace_members\":[\"r\"],\"packages\":[$r,$own]}")" ]; then
    bad "($check) control: a graph where $crate is not a member passes"
  elif [ -n "$(rt_only_err "$crate" "{\"workspace_members\":[\"r\",\"o\"],\"packages\":[$r,$own]}")" ]; then
    bad "($check) control: ep9_rt -> $crate fails"
  elif [ -z "$(rt_only_err "$crate" "{\"workspace_members\":[\"b\",\"r\",\"o\"],\"packages\":[$b,$r,$own]}")" ]; then
    bad "($check) control: ep9_builtins -> $crate passes"
  else
    err="$(rt_only_err "$crate" "$meta")"
    users="$(dependents_of "$crate" "$meta" | paste -sd ' ' -)"
    if [ -n "$err" ]; then bad "($check) $err"; else ok "($check) $crate has no dependent but ep9_rt (${users:-none})"; fi
  fi
}
rt_only 32 ep9_url

# 33) ep9_http (the HTTP/1.1 request parser; R40 W4-3) is a root member (since the join) with no
#     normal or build dependency but httparse. .github/scripts/rt-guards.mjs HTTPCRATE keeps its
#     manifest at that 1 dependency (its exact pin; no dev or target dependency, no feature).
if member_exists ep9_http; then deps_within 33 ep9_http httparse; else bad "(33) ep9_http is no root member"; fi

# 34) ep9_http is reached only from ep9_rt (R40 section 3.6): the check 32 rule and controls.
rt_only 34 ep9_http

# 35) The ep9_rt feature `url-bench` (the global ep9UrlBench, a bench build only: R39 ticket A-1) is
#     never in the ep9 graph, default or jitless: ep9 links ep9_rt since the join. Control: -p ep9_rt.
if member_exists ep9_rt && grep -q "ep9_cli" <<< "$members"; then
  feature_check 35 ep9_rt url-bench on "control: -p ep9_rt --features url-bench" -p ep9_rt --features url-bench
  feature_check 35 ep9_rt url-bench off "the default ep9 (-p ep9_cli)" -p ep9_cli
  feature_check 35 ep9_rt url-bench off "the jitless ep9 (-p ep9_cli --no-default-features)" -p ep9_cli --no-default-features
else
  bad "(35) ep9_rt or ep9_cli is no root member"
fi

# 22, continued: the ep9_vm feature `rx1` (RX1 as the RegExp backend; RX1 step 5, H27)
#     is on in the default and the jitless ep9, and in the whole workspace with dev edges, since
#     the flip row of H27 (the RX switch: `default = ["rx1"]` in ep9_vm; every dependent keeps
#     the default features). Control: -p ep9_vm --no-default-features, with no `rx1`. At the
#     file end, so no line that an ADR cites moves.
if grep -q "ep9_cli" <<< "$members" && member_exists ep9_vm && member_exists ep9_rx1; then
  feature_check 22 ep9_vm rx1 off "control: -p ep9_vm --no-default-features" -p ep9_vm --no-default-features
  feature_check 22 ep9_vm rx1 on "the default ep9 (-p ep9_cli)" -p ep9_cli
  feature_check 22 ep9_vm rx1 on "the jitless ep9 (-p ep9_cli --no-default-features)" -p ep9_cli --no-default-features
  feature_check 22 ep9_vm rx1 on "the workspace with dev edges (--workspace)" --workspace
fi

# 22, the RX0 override: the ep9_vm feature `rx0` (RX0 as the RegExp backend even with `rx1` on;
#     the RX0 side of the differential checks, H27) is off in the default and the jitless ep9 and
#     in the whole workspace with dev edges: features add up, so one crate with `rx0` would put
#     the whole graph on RX0. Control: -p ep9_vm --features rx0. At the file end, as above.
if grep -q "ep9_cli" <<< "$members" && member_exists ep9_vm && member_exists ep9_rx1; then
  feature_check 22 ep9_vm rx0 on "control: -p ep9_vm --features rx0" -p ep9_vm --features rx0
  feature_check 22 ep9_vm rx0 off "the default ep9 (-p ep9_cli)" -p ep9_cli
  feature_check 22 ep9_vm rx0 off "the jitless ep9 (-p ep9_cli --no-default-features)" -p ep9_cli --no-default-features
  feature_check 22 ep9_vm rx0 off "the workspace with dev edges (--workspace)" --workspace
fi

# 36) ep9_os (the calls of the system: terminals, the facts of node:os, pipes, the random source, files) has
#     no normal or build dependency but libc and windows-sys. .github/scripts/rt-guards.mjs OSCRATE keeps its
#     unsafe code in the files of OS_UNSAFE. At the file end, as above.
if member_exists ep9_os; then deps_within 36 ep9_os libc windows-sys; else bad "(36) ep9_os is no root member"; fi

# 37) ep9_os is reached only from ep9_rt: the check 32 rule and controls.
rt_only 37 ep9_os

# 38) ep9_mem (the memory outside of the GC heap; H41) has no normal or build dependency but ep9_platform, which
#     talks to the system, and the 2 crates for its map. No other member takes those 2 by itself, so 1 crate pins
#     them. Its feature `check` (a build for ASan or valgrind) is never in the ep9 graph; control: -p ep9_mem.
#     No crate sets a global allocator outside of its tests and examples: that is for the host. At the file end,
#     as above.
if member_exists ep9_mem; then
  deps_within 38 ep9_mem ep9_platform allocator-api2 hashbrown
  for dep in allocator-api2 hashbrown; do
    users="$(dependents_of "$dep" "$meta" | paste -sd ' ' -)"
    if [ "$users" = ep9_mem ]; then ok "(38) only ep9_mem depends on $dep"; else bad "(38) $dep must have ep9_mem as its only dependent; it has: ${users:-none}"; fi
  done
  feature_check 38 ep9_mem check on "control: -p ep9_mem --features check" -p ep9_mem --features check
  feature_check 38 ep9_mem check off "the default ep9 (-p ep9_cli)" -p ep9_cli
  feature_check 38 ep9_mem check off "the jitless ep9 (-p ep9_cli --no-default-features)" -p ep9_cli --no-default-features
else
  bad "(38) ep9_mem is no root member"
fi
# global_allocators <dir>: the files below it that set one, without the folders tests and examples.
global_allocators() { grep -rlE '^[[:space:]]*#\[global_allocator\]' "$1" --include='*.rs' | grep -vE '/(tests|examples)/' || true; }
sample38="$(mktemp -d)"
mkdir "$sample38/src" "$sample38/tests"
printf '#[global_allocator]\n' | tee "$sample38/src/a.rs" > "$sample38/tests/b.rs"
if [ "$(global_allocators "$sample38")" != "$sample38/src/a.rs" ]; then bad "(38) control: the search does not find the one global allocator of a sample"; fi
rm -r "$sample38"
hits38="$(global_allocators crates | paste -sd ' ' -)"
if [ -z "$hits38" ]; then ok "(38) no crate sets a global allocator"; else bad "(38) a crate sets a global allocator (H41): $hits38"; fi

# 11, continued: the ep9_tier features `end-stress` and `small-cap` (tests of the end of T1 code) are never
#     in the ep9 graph, default or jitless. Control: -p ep9_tier, both. At the file end, as above.
if grep -q "ep9_cli" <<< "$members" && member_exists ep9_tier; then
  for feat in end-stress small-cap; do
    feature_check 11 ep9_tier "$feat" on "control: -p ep9_tier --features end-stress,small-cap" -p ep9_tier --features end-stress,small-cap
    feature_check 11 ep9_tier "$feat" off "the default ep9 (-p ep9_cli)" -p ep9_cli
    feature_check 11 ep9_tier "$feat" off "the jitless ep9 (-p ep9_cli --no-default-features)" -p ep9_cli --no-default-features
  done
fi

# 39) ep9_napi (native addons in C, C++ and Rust: Node-API on the public ABI of ep9_vm) has no normal or
#     build dependency but ep9_vm, libc and windows-sys, and what ep9_vm brings. At the file end, as above.
# 40) ep9_napi is reached only from ep9_rt: the check 32 rule and controls.
if member_exists ep9_napi; then
  napi_deps="$(jq -r '.packages[] | select(.name == "ep9_napi") | .dependencies[].name' <<< "$meta" | sort -u | paste -sd ' ' -)"
  if [ "$napi_deps" = "ep9_vm libc windows-sys" ]; then ok "(39) ep9_napi depends on $napi_deps"; else bad "(39) ep9_napi must depend on ep9_vm, libc and windows-sys; it has: $napi_deps"; fi
else
  bad "(39) ep9_napi is no root member"
fi
rt_only 40 ep9_napi

# 41) Who may load native code. The feature `napi` of ep9_rt is in the default ep9 and not in the jitless
#     one, nor in a build that Fuzzilli runs. In the default ep9 only `ep9 run` asks for it: the right to load
#     (`Permit::host_asked`) is taken at 1 place, behind `RuntimeOptions::addons`, which is off unless
#     crates/ep9_cli/src/runtime.rs turns it on (and one test of ep9 as a library); the hosts of the
#     fuzzer, of test262 and of the shell name neither.
if grep -q "ep9_cli" <<< "$members" && member_exists ep9_napi; then
  feature_check 41 ep9_rt napi on "the default ep9 (-p ep9_cli)" -p ep9_cli
  feature_check 41 ep9_rt napi off "the jitless ep9 (-p ep9_cli --no-default-features)" -p ep9_cli --no-default-features
  # Each build of the fuzzer: what cargo says for each `features=(...)` of the script.
  fuzz_builds="$(sed -nE 's/^ *features=\(([^)]*)\).*/\1/p' infra/fuzz/build-ep9.sh)"
  if [ "$(grep -cE '^[^#]*\bfeatures\+?=' infra/fuzz/build-ep9.sh)" = "$(grep -c . <<< "$fuzz_builds")" ]; then ok "(41) the builds of infra/fuzz/build-ep9.sh: $(grep -c . <<< "$fuzz_builds")"; else bad "(41) a build of infra/fuzz/build-ep9.sh has another form than features=(...)"; fi
  while read -r -a flags; do
    feature_check 41 ep9_rt napi off "the ep9 of the fuzzer (${flags[*]})" -p ep9_cli "${flags[@]}"
  done <<< "$fuzz_builds"
  # places <text> <path>...: the files with <text> in code (no comment line), with the count of each.
  # (No place is an answer: grep then ends with 1, and only a higher status is a fault.)
  found() { grep "$@" || [ $? = 1 ]; }
  places() { found -rnE --include='*.rs' "$1" "${@:2}" | found -vE '^[^:]+:[0-9]+: *//' | cut -d: -f1 | sort | uniq -c | awk '{print $2 ":" $1}' | paste -sd ' ' -; }
  napi_want() { if [ "$2" = "$3" ]; then ok "(41) $1: $3"; else bad "(41) $1 must be: $3; it is: $2"; fi; }
  napi_want "the places that take the right to load" "$(places 'Permit::host_asked' crates tools)" crates/ep9_rt/src/node/addon.rs:1
  napi_want "the places that turn addons on" "$(places '\baddons: (true|cfg!)' crates tools)" "crates/ep9_cli/src/runtime.rs:1 crates/ep9_cli/tests/addons_library.rs:1"
  napi_hosts="$(places 'napi|addons|dlopen' crates/ep9_cli/src/reprl.rs crates/ep9_cli/src/run.rs crates/ep9_cli/src/main.rs tools/test262)"
  if [ -z "$napi_hosts" ]; then ok "(41) no other host names addons"; else bad "(41) a host that must not load native code names it: $napi_hosts"; fi
fi

# 42) ep9_zlib (the codecs of node:zlib) has no normal or build dependency but its 4 codecs, and none of the packages
#     below it has a build script or links a library: no C code. Control: a sample graph with a build script. The pins:
#     .github/scripts/rt-guards.mjs ZLIBCRATE.
# 43) ep9_zlib is reached only from ep9_rt: the check 32 rule and controls.
if member_exists ep9_zlib; then deps_within 42 ep9_zlib brotli brotli-decompressor structured-zstd zlib-rs; else bad "(42) ep9_zlib is no root member"; fi
# built_by_scripts <package name>: the packages below it, itself too, with a build script or a `links` key.
built_by_scripts() {
  jq -r --arg n "$1" '(.packages | map({ key: .id, value: . }) | from_entries) as $p
    | (.resolve.nodes | map({ key: .id, value: [.deps[] | select(any(.dep_kinds[]; .kind != "dev")) | .pkg] }) | from_entries) as $d
    | def below($seen): if ($seen | length) == ([$seen[], $d[$seen[]][]] | unique | length) then $seen else below([$seen[], $d[$seen[]][]] | unique) end;
    below([.packages[] | select(.name == $n) | .id])[] | $p[.] | select(.links != null or any(.targets[]; .kind | index("custom-build"))) | .name'
}
sample42='{"packages":[{"id":"z","name":"ep9_zlib","links":null,"targets":[]},{"id":"c","name":"c","links":null,"targets":[{"kind":["custom-build"]}]}],"resolve":{"nodes":[{"id":"z","deps":[{"pkg":"c","dep_kinds":[{"kind":null}]}]},{"id":"c","deps":[]}]}}'
if [ "$(built_by_scripts ep9_zlib <<< "$sample42")" != c ]; then bad "(42) control: a build script below ep9_zlib passes"; fi
scripts42="$(cargo metadata --format-version 1 --locked | built_by_scripts ep9_zlib | paste -sd ' ' -)"
if [ -z "$scripts42" ]; then ok "(42) no build script and no linked library below ep9_zlib"; else bad "(42) build scripts or linked libraries below ep9_zlib: $scripts42"; fi
rt_only 43 ep9_zlib

# 44) ep9_aot (the step of the AOT build that looks at the whole program) reads bytecode units and writes
#     facts: normal and build dependencies are ep9_bytecode and ep9_facts, and no other one.
if member_exists ep9_aot; then
  aot_deps="$(jq -r '.packages[] | select(.name == "ep9_aot") | .dependencies[] | select(.kind != "dev") | .name' <<< "$meta" | sort -u | paste -sd ' ' -)"
  if [ "$aot_deps" = "ep9_bytecode ep9_facts" ]; then ok "(44) ep9_aot depends on $aot_deps"; else bad "(44) ep9_aot must depend on ep9_bytecode and ep9_facts; it has: $aot_deps"; fi
else
  bad "(44) ep9_aot is no root member"
fi

# 45) ep9_crypto (what is below node:crypto) has no normal or build dependency but aws-lc-sys and the 2 crates of ep9
#     with block functions. One C library is built below the runtime for it, aws-lc: of all packages that link one (`links`
#     in the manifest), only the two of aws-lc are in a build of ep9_crypto and ep9_tls, on any system. `ring` is in the
#     lock file only, as an option of rustls that is off. Control: a crate that has no such package gives an empty list.
#     The pin: .github/scripts/rt-guards.mjs CRYPTOCRATE.
# 46) ep9_crypto is reached only from ep9_rt and from ep9_tls, which is below ep9_rt (checks 47 and 48).
# linked_below <package name>: the packages in a build of it that link a library, without the system crates of Windows.
linked_below() {
  local built
  built="$(cargo tree --locked -p "$1" --target all -e normal,build --prefix none --format '{p}' | cut -d' ' -f1 | sort -u)"
  cargo metadata --format-version 1 --locked | jq -r '.packages[] | select(.links != null) | .name' | sort -u | { grep -vE '^windows' || true; } | { grep -xF -f <(printf '%s\n' "$built") || true; } | paste -sd ' ' -
}
if member_exists ep9_crypto; then
  deps_within 45 ep9_crypto aws-lc-sys ep9_bytecode ep9_platform
  linked45="$(linked_below ep9_crypto)"
  if [ "$linked45" = aws-lc-sys ]; then ok "(45) the C library below ep9_crypto: $linked45"; else bad "(45) the C library below ep9_crypto must be aws-lc-sys alone; they are: ${linked45:-none}"; fi
  if [ -n "$(linked_below ep9_url)" ]; then bad "(45) control: ep9_url links a library"; fi
  cargo_env_val() {
    awk -v k="$1" '
      /^[ \t]*#/ { next }
      /^[ \t]*\[/ { t = $0; sub(/[ \t]*#.*/, "", t); gsub(/[ \t]/, "", t); next }
      t == "[env]" {
        line = $0; sub(/[ \t]*#.*/, "", line)
        if (match(line, "^[ \t]*" k "[ \t]*=[ \t]*\"[^\"]*\"[ \t]*$")) {
          sub(/^[^"]*"/, "", line); sub(/"[^"]*$/, "", line); print line
        }
      }
    ' .cargo/config.toml
  }
  for pair in "AWS_LC_SYS_USE_SYSTEM=0" "AWS_LC_SYS_STATIC=1" "AWS_LC_SYS_NO_JITTER_ENTROPY=1"; do
    k="${pair%%=*}"; want="${pair#*=}"; got="$(cargo_env_val "$k")"
    if [ "$got" = "$want" ]; then
      ok "(45) .cargo/config.toml [env] sets $k = \"$want\""
    else
      bad "(45) .cargo/config.toml [env] must set $k = \"$want\"; found: ${got:-unset}"
    fi
  done
  for dep in aws-lc-sys aws-lc-rs ring; do
    users="$(dependents_of "$dep" "$meta" | grep -vxF -e ep9_crypto -e ep9_tls | paste -sd ' ' - || true)"
    if [ -z "$users" ]; then
      ok "(45) no workspace crate outside {ep9_crypto,ep9_tls} directly depends on $dep"
    else
      bad "(45) workspace crate(s) outside {ep9_crypto,ep9_tls} directly depend on $dep: $users"
    fi
  done
  if grep -q "ep9_cli" <<< "$members"; then
    for g in "-p ep9_cli" "-p ep9_cli --no-default-features"; do
      # shellcheck disable=SC2086
      {
        tree45="$(cargo tree --locked --target all $g -e normal,build --prefix none -f '{p}')" || { bad "(45) cargo tree $g failed"; tree45=""; }
        if [ -n "$tree45" ]; then
          for banned in ring aws-lc-fips-sys; do
            if grep -qE "^${banned} v" <<< "$tree45"; then
              bad "(45) $g links $banned"
            else
              ok "(45) $g has no $banned"
            fi
          done
        fi
        feature_check 45 aws-lc-sys prebuilt-nasm on "control: $g" $g
        for feat in bindgen fips ssl; do
          feature_check 45 aws-lc-sys "$feat" off "$g" $g
        done
      }
    done
  fi
else
  bad "(45) ep9_crypto is no root member"
fi
users46="$(dependents_of ep9_crypto "$meta" | paste -sd ' ' -)"
if [ "$users46" = "ep9_rt ep9_tls" ]; then ok "(46) ep9_crypto has no dependent but ep9_rt and ep9_tls"; else bad "(46) the dependents of ep9_crypto must be ep9_rt and ep9_tls; they are: ${users46:-none}"; fi

# 47) ep9_tls (TLS of node:tls) has no normal or build dependency but its 4 (the pins: .github/scripts/rt-guards.mjs TLSCRATE),
#     and no C library below it but that of check 45. Only ep9_tls directly depends on rustls or rustls-native-certs,
#     and rustls feature `logging` and crate `ring` stay off in -p ep9_cli.
# 48) ep9_tls is reached only from ep9_rt: the check 32 rule and controls.
if member_exists ep9_tls; then deps_within 47 ep9_tls aws-lc-rs ep9_crypto rustls rustls-native-certs; else bad "(47) ep9_tls is no root member"; fi
linked47="$(linked_below ep9_tls)"
if [ "$linked47" = "aws-lc-rs aws-lc-sys" ]; then ok "(47) the C library below ep9_tls: aws-lc"; else bad "(47) the C libraries below ep9_tls must be aws-lc-rs and aws-lc-sys; they are: $linked47"; fi
for c in rustls rustls-native-certs; do
  users47="$(dependents_of "$c" "$meta" | paste -sd ' ' -)"
  if [ "$users47" = ep9_tls ]; then ok "(47) only ep9_tls depends on $c"; else bad "(47) $c must have ep9_tls as its only dependent; it has: ${users47:-none}"; fi
done
if grep -q "ep9_cli" <<< "$members"; then
  tree47="$(cargo tree --locked -p ep9_cli --target all -e normal,build --prefix none -f '{p} [{f}]')" || { bad "(47) cargo tree -p ep9_cli failed"; tree47=""; }
  if [ -n "$tree47" ]; then
    if grep -qE '^rustls v[^ ]+ \[([^]]*,)?aws-lc-rs(,|\])' <<< "$tree47"; then ok "(47) control: -p ep9_cli has rustls feature aws-lc-rs"; else bad "(47) control: -p ep9_cli does not show rustls feature aws-lc-rs"; fi
    if grep -qE '^rustls v[^ ]+ \[([^]]*,)?logging(,|\])' <<< "$tree47"; then bad "(47) -p ep9_cli turns on rustls feature logging"; else ok "(47) -p ep9_cli has no rustls feature logging"; fi
    if grep -qE '^ring v' <<< "$tree47"; then bad "(47) -p ep9_cli enables ring"; else ok "(47) -p ep9_cli has no ring"; fi
  fi
fi
rt_only 48 ep9_tls

exit "$fail"

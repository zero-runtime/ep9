#!/usr/bin/env bash
# shellcheck disable=SC2016  # '$SR' and '$EP9_RESEARCH...' are the literal placeholders
# Makes the SP-RegionCoverage work tree (tools/hint-set/region/README.md, step 2): a copy of
# docs/research/artifacts/sound-regions at <work>/sr with its path placeholders set, the R18 repo
# names linked to the HINT-SET checkouts, and finder/projects/<repo>/roots.txt (absolute paths, as
# the R18 gen_tsconfigs.js wrote them) from tools/hint-set/groups/<id>/roots.txt.
# usage: bash tools/hint-set/region/setup.sh <work>   (from any dir; run the syncs first)
# It runs no build and no profile: the orchestrator runs steps 3-8 of the README.
set -euo pipefail
[ $# -eq 1 ] || { echo "usage: bash tools/hint-set/region/setup.sh <work>" >&2; exit 2; }
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
mkdir -p "$1"
work="$(cd "$1" && pwd)"
sr="$work/sr"
art="$root/docs/research/artifacts/sound-regions"
rm -rf "$sr"
cp -R "$art" "$sr"
mkdir -p "$sr/repos" "$sr/finder/out" "$sr/hot/allfuncs" "$sr/hot/res" "$sr/hot/prof" "$sr/hot/bundles"
# group id -> R18 repo name -> checkout
for row in ts-compiler:typescript:hint-typescript vscode-base-editor:vscode:hint-vscode hono:hono:hint-hono; do
  IFS=: read -r id repo pin <<< "$row"
  co="$root/third_party/$pin"
  [ -d "$co" ] || { echo "setup: no $co (run bash scripts/sync-hint-set.sh)" >&2; exit 1; }
  ln -sfn "$co" "$sr/repos/$repo"
  mkdir -p "$sr/finder/projects/$repo"
  sed "s|^|$co/|" "$root/tools/hint-set/groups/$id/roots.txt" > "$sr/finder/projects/$repo/roots.txt"
  echo "setup: $repo <- $id ($(wc -l < "$sr/finder/projects/$repo/roots.txt") roots, $(tr -d '[:space:]' < "$root/third_party/$pin.commit"))"
done
# The placeholders of the copy (the artifact README "Path placeholders").
grep -rlF '$SR' "$sr" --include='*.py' --include='*.sh' --include='*.cjs' --include='*.js' --include='*.ts' |
  while read -r f; do sed -i.bak "s|\$SR|$sr|g" "$f" && rm -f "$f.bak"; done
grep -rlF '$EP9_RESEARCH_REPOS' "$sr" --include='*.ts' --include='*.js' --include='*.cjs' --include='*.py' |
  while read -r f; do sed -i.bak "s|\$EP9_RESEARCH_REPOS|$sr/repos|g" "$f" && rm -f "$f.bak"; done
# The vscode driver reads the TypeScript parser as repos/TypeScript; the link above is
# repos/typescript (the R18 name), and the VM file system is case-sensitive. Fix the copy only.
f="$sr/hot/drivers/vscode/diff.ts"
sed -i.bak "s|$sr/repos/TypeScript/|$sr/repos/typescript/|g" "$f" && rm -f "$f.bak"
# Every repo path that the hono and vscode drivers name must exist, else a driver stops before
# its profile and K-A5v-cov has no share of that group.
missing=0
while read -r p; do
  [ -e "$p" ] || { echo "setup: driver input $p is missing" >&2; missing=1; }
done < <(grep -ohE "$sr/repos/[^'\"]+" "$sr"/hot/drivers/hono/*.ts "$sr"/hot/drivers/vscode/*.ts | sort -u)
[ "$missing" = 0 ] || exit 1
# region-facts: the tsrs path dependencies point at the repo checkout from the copy.
sed -i.bak "s|path = \"\(\.\./\)*third_party/tsrs/|path = \"$root/third_party/tsrs/|" "$sr/region-facts/Cargo.toml"
rm -f "$sr/region-facts/Cargo.toml.bak"
grep -q "$root/third_party/tsrs/crates/tsrs_core" "$sr/region-facts/Cargo.toml" || { echo "setup: region-facts paths not set" >&2; exit 1; }
left="$(grep -rlF '$EP9_RESEARCH' "$sr" --include='*.py' --include='*.sh' --include='*.ts' --include='*.js' --include='*.cjs' || true)"
echo "setup: work tree $sr"
[ -z "$left" ] || printf 'setup: still a $EP9_RESEARCH placeholder (awfy and typed corpora: not HINT-SET; leave them):\n%s\n' "$left"
echo "setup: next: README steps 3-8 (tools/hint-set/region/README.md)"

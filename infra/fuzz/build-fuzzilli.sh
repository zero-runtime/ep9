#!/usr/bin/env bash
# Builds Fuzzilli (the pin of third_party/fuzzilli.commit plus the ep9 profile) for a Linux host
# with docker, for the shards of fuzz.yml:
#
#   infra/fuzz/build-fuzzilli.sh <out dir>        writes FuzzilliCli, its .resources folder, REPRLRun
#
# ```text
# scripts/sync-lib.sh (the pin, the patch) ─┐
# infra/fuzz/Package.resolved (Swift deps) ─┼─▶ swift build in the swift image ─▶ 2 programs that
# infra/fuzz/Dockerfile (the image, sha256) ┘   (static Swift runtime)            need only glibc
# ```
#
# Everything from the network has a fixed content: the image by the sha256 of its index (docker
# checks each layer against it), Fuzzilli by its commit, the Swift packages by the commits of
# Package.resolved (`--force-resolved-versions`: another one is an error). To move a package:
# `swift package update` in third_party/fuzzilli, then copy its Package.resolved here.
#
# Fuzzilli_Fuzzilli.resources must stay beside FuzzilliCli. Fuzzilli opens it only when a mutator that
# watches a program run sees a crash and there is a node on the PATH; without the folder it then stops
# with a trap (exit 133), and that is in the campaigns that find something.
#
# The image line of the Dockerfile is the only place that names the Swift version. The index has an
# amd64 and an arm64 image; docker takes the one of the host.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
[ $# -eq 1 ] || { echo "usage: infra/fuzz/build-fuzzilli.sh <out dir>" >&2; exit 2; }
mkdir -p "$1"
out="$(cd "$1" && pwd)"
image="$(sed -n 's/^FROM --platform=linux\/amd64 \(docker\.io\/library\/swift:[^ ]*@sha256:[0-9a-f]\{64\}\) AS base$/\1/p' "$root/infra/fuzz/Dockerfile")"
[ -n "$image" ] || { echo "build-fuzzilli: infra/fuzz/Dockerfile names no swift image with a sha256" >&2; exit 2; }
# shellcheck source=scripts/sync-lib.sh
. "$root/scripts/sync-lib.sh"
sync_dep fuzzilli https://github.com/googleprojectzero/fuzzilli.git
cp "$root/infra/fuzz/Package.resolved" "$root/third_party/fuzzilli/Package.resolved"
for try in 1 2 3; do
  docker pull -q "$image" && break
  [ "$try" -lt 3 ] || { echo "build-fuzzilli: docker pull failed 3 times" >&2; exit 1; }
  sleep $((try * 20))
done
docker run --rm -v "$root/third_party/fuzzilli:/fz" -v "$out:/out" -w /fz "$image" bash -eu -o pipefail -c '
  swift --version
  flags="-c release --static-swift-stdlib --force-resolved-versions"
  swift build $flags --product FuzzilliCli 2>&1 | sed "/in statically linked applications requires/d" | tail -n 20
  swift build $flags --product REPRLRun 2>&1 | tail -n 5
  bin="$(swift build $flags --show-bin-path)"
  install -m 755 "$bin/FuzzilliCli" "$bin/REPRLRun" /out/
  rm -rf /out/Fuzzilli_Fuzzilli.resources
  cp -r "$bin/Fuzzilli_Fuzzilli.resources" /out/
  strip --strip-debug /out/FuzzilliCli /out/REPRLRun
  chown -R '"$(id -u):$(id -g)"' /out /fz'
cmp -s "$root/infra/fuzz/Package.resolved" "$root/third_party/fuzzilli/Package.resolved" ||
  { echo "build-fuzzilli: the build changed Package.resolved" >&2; exit 1; }
[ -s "$out/Fuzzilli_Fuzzilli.resources/Parser/parser.js" ] ||
  { echo "build-fuzzilli: Fuzzilli has no resource folder (Parser/parser.js)" >&2; exit 1; }
"$out/FuzzilliCli" --help | grep -q '"ep9"' || { echo "build-fuzzilli: FuzzilliCli has no ep9 profile" >&2; exit 1; }

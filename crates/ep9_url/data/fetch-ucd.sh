#!/usr/bin/env bash
# Fetches the Unicode files of the IDNA tables of crates/ep9_url into <dir> and checks each one
# against its sha256 pin (docs/research/38-ada-url-port.md, R38 section 6.2; a public read of
# https://www.unicode.org/Public/17.0.0/):
#   - the 6 inputs of gen-idna-tables.py (idna/, ucd/ and ucd/extracted/);
#   - IdnaTestV2.txt, the test data of the IdnaTestV2.txt run (R38 section 9.2, oracle 2).
# The files are not in the repo. A file that is already in <dir> with its pinned sha256 is kept,
# so a second run fetches nothing. The same sha256 lines are in THIRD-PARTY-LICENSE (entry
# "Unicode Character Database") and the 6 input lines in the header of
# crates/ep9_url/src/idna/tables.rs (crates/ep9_url/tests/idna_pins.rs keeps the 3 equal).
# UnicodeData.txt, DerivedNormalizationProps.txt and DerivedCoreProperties.txt are the files that
# crates/ep9_rx1 pins too (the same sha256). CI (.github/workflows/ci.yml), each with one retry:
# the "ep9_url IDNA tables check" step of the dependency-guards job, and the step "Fetch the
# Unicode 17.0.0 files of ep9_url" of the release leg, whose folder the IdnaTestV2.txt run of the
# ep9_url tests reads (EP9_URL_UCD_DIR).
#
#   crates/ep9_url/data/fetch-ucd.sh <dir>
set -euo pipefail
[ "$#" -eq 1 ] || { echo "usage: fetch-ucd.sh <dir>" >&2; exit 2; }
dir="$1"
base=https://www.unicode.org/Public/17.0.0
# <path under $base> <sha256>
FILES=(
  "idna/IdnaMappingTable.txt 87f05505dc026fdb2bff16132bdc68a8014675836882a9a2b1844540ad3be382"
  "idna/IdnaTestV2.txt beb5d0be20e896189b03209a82fdc34f06351502bbd4b8e2523583fc2954d9cf"
  "ucd/UnicodeData.txt 2e1efc1dcb59c575eedf5ccae60f95229f706ee6d031835247d843c11d96470c"
  "ucd/DerivedNormalizationProps.txt 71fd6a206a2c0cdd41feb6b7f656aa31091db45e9cedc926985d718397f9e488"
  "ucd/DerivedCoreProperties.txt 24c7fed1195c482faaefd5c1e7eb821c5ee1fb6de07ecdbaa64b56a99da22c08"
  "ucd/extracted/DerivedBidiClass.txt 4867b4b7f0731ed1bfcd34cc6251211ff1542541fce0734b6fbda139ee80b3a4"
  "ucd/extracted/DerivedJoiningType.txt f39ebe974825d6736aee15582250307aa532b2cfab3caf3f86bd23fddc9c5c4d"
)
sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  else
    shasum -a 256 "$1" | cut -d ' ' -f 1
  fi
}
mkdir -p "$dir"
fetched=0
for entry in "${FILES[@]}"; do
  read -r path want <<< "$entry"
  name="${path##*/}"
  if [ -f "$dir/$name" ] && [ "$(sha256 "$dir/$name")" = "$want" ]; then
    continue
  fi
  rm -f "$dir/$name" "$dir/$name.part"
  curl -sSfL --retry 3 -o "$dir/$name.part" "$base/$path"
  got="$(sha256 "$dir/$name.part")"
  if [ "$got" != "$want" ]; then
    rm -f "$dir/$name.part"
    echo "fetch-ucd.sh: $base/$path: sha256 $got, the pin is $want" >&2
    exit 1
  fi
  mv "$dir/$name.part" "$dir/$name"
  fetched=$((fetched + 1))
done
echo "fetch-ucd.sh: the ${#FILES[@]} Unicode 17.0.0 files are in $dir ($fetched fetched)"

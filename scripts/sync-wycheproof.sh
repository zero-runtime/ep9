#!/usr/bin/env bash
# Syncs third_party/wycheproof to the commit in third_party/wycheproof.commit: the test vectors of the C2SP project
# Wycheproof. Nothing builds from this checkout and no file of it is copied into the repo:
# crates/ep9_crypto/tests/wycheproof.rs reads testvectors_v1/*.json. CI runs it before the steps of ep9_crypto.
# A second run with the same pin does nothing.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$root/scripts/sync-lib.sh"
sync_dep wycheproof https://github.com/C2SP/wycheproof.git
echo "wycheproof: $(tr -d '[:space:]' < "$root/third_party/wycheproof.commit") in $root/third_party/wycheproof"

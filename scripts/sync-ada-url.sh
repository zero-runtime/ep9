#!/usr/bin/env bash
# Syncs third_party/ada-url to the commit in third_party/ada-url.commit (ada-url tag v4.1.1, the
# port base of crates/ep9_url; docs/research/38-ada-url-port.md section 2.4, DL URL-PORT-BASE),
# plus third_party/patches/ada-url/*.patch (none). Nothing builds from this checkout: it holds
# the reference source of the port and the test data that the crates/ep9_url tests read
# (tests/wpt); no file of it is copied into the repo. CI runs it before the ep9_url steps.
# A second run with the same pin does nothing.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$root/scripts/sync-lib.sh"
sync_dep ada-url https://github.com/ada-url/ada.git
echo "ada-url: $(tr -d '[:space:]' < "$root/third_party/ada-url.commit") in $root/third_party/ada-url"

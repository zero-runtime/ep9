#!/usr/bin/env bash
# Makes crates/ep9_tls/data/roots.der: the root certificates of node (`tls.rootCertificates`) as DER, each behind its
# length in 4 bytes, big end first. The source is src/node_root_certs.h of node at the pin below; node makes it from
# the list of Mozilla (MPL-2.0; THIRD-PARTY-LICENSE, "Mozilla CA certificates").
# The result is in the repository. Run this only to move the pin: change the two lines, run it, commit the file.
# With a path as the first argument it reads that file instead of the network.
set -euo pipefail
version=v24.22.1
sha256=a7763e3c80a7fa68f7b49174a39213359005f8b8c2320d7baeb59d076bb50745
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
if [ $# -gt 0 ]; then
  cp "$1" "$work/roots.h"
else
  curl -fsSL "https://raw.githubusercontent.com/nodejs/node/$version/src/node_root_certs.h" -o "$work/roots.h"
fi
python3 -I - "$work/roots.h" "$sha256" "$root/crates/ep9_tls/data/roots.der" <<'PY'
import base64, hashlib, re, struct, sys
source, want, to = sys.argv[1:]
data = open(source, "rb").read()
have = hashlib.sha256(data).hexdigest()
if have != want:
    sys.exit(f"node_root_certs.h: sha256 {have}, want {want}")
blocks = re.findall(r"-----BEGIN CERTIFICATE-----(.*?)-----END CERTIFICATE-----", data.decode(), re.S)
out = b""
for block in blocks:
    der = base64.b64decode(re.sub(r'\\n|["\s]', "", block))
    out += struct.pack(">I", len(der)) + der
open(to, "wb").write(out)
print(f"{len(blocks)} certificates, {len(out)} bytes")
PY

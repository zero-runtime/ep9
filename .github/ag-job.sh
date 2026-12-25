set -uo pipefail
mkdir -p kit out
cat > third_party/npm-pins.txt <<'KIT_END_OF_FILE'
# npm package pins (the M4-PINS form, docs/research/33-m4-pins.md): one line per package,
#   <name> <version> <sha512 integrity of the registry tarball>
# The integrity is the npm `dist.integrity` value; each sync script checks the tarball against it
# (openssl dgst -sha512) before it unpacks it. A pin line is the lock of that package: name, exact
# version and the hash of its bytes.
# Users: scripts/sync-http-bench.sh (hono, @hono/node-server; the HTTP bench kit tools/bench/http,
# R40 W4-0 and W4-1). Each user reads only its own names; other lanes add their own lines.
hono 5.0.3 sha512-2xMH6gh8+aX9cAOtx+IflNZIwEHP5tvs7ENACWW07kyAIAdSqKl3XkfcTvZLfIgmAuPvhOSVcCW6toMOMpHANw==
@hono/node-server 2.1.13 sha512-/GunSCimhJKMmv3jREzs5qk1DlWxjETtyxlqsQBSEsG7LUUeVpD2VEwrDsCqU4jdedRodnhJpOHW/64iugnQiw==
# The gate of M4 exit 3 (scripts/sync-npm-pins.sh, tools/m4-tools; research 33, P3 and P4): tsc
# with its types, and prettier.
typescript 6.0.3 sha512-y2TvuxSZPDyQakkFRPZHKFm+KKVqIisdg9/CZwm9ftvKXLP8NRWj38/ODjNbr43SsoXqNuAisEf1GdCxqWcdBw==
prettier 3.10.2 sha512-VQGIFOC0JNYLvfT57+Tre9wvgpc1Njx0JcnTDwRD6IFQGPTfPMghvi2A7gSwa/I0emKTK4KpBIN4mWYHyCDNDQ==
@types/node 24.13.6 sha512-SGrw/h3KPFshy3OE6ZL53LMBG5vGQQ8/gIpiqz/kRZhPJ7HgwCEs8LBuNtWLa8dvGZVpSF7+Bf+c11HUrCb/yg==
undici-types 7.18.2 sha512-AsuCzffGHJybSaRrmr5eHr81mwJU3kjw6M+uprWvCXiNeN9SOGwQ3Jn8jb8m3Z6izVgknn1R0FTCEAP2QrLY/w==
KIT_END_OF_FILE
X=; T=$RUNNER_OS; case "$RUNNER_OS-$(uname -m)" in Windows*) X=.exe; T=windows-x64;; Linux-x86_64) T=linux-x64;; Linux-*) T=linux-arm64;; *) T=macos-arm64;; esac
node -v; E=$PWD/target/release/ep9$X
export EP9_RT_BIN=target/debug/ep9rt
run() { echo "== $*"; "$@" > out/step.txt 2>&1; local rc=$?; cp out/step.txt out/step-$((n=${n:-0}+1)).txt; grep -aE "^test result|FAILED|panicked|^error|failed$|warning: unused|mismatch|MISMATCH|differs|timed out" out/step.txt | cut -c1-400 | head -60; [ $rc = 0 ] || tail -60 out/step.txt | cut -c1-300; echo "rc $rc"; }
C="cargo --config .github/ci-debug-fast.toml"
run $C test --locked --no-fail-fast -p ep9_rt
run $C test --locked --no-fail-fast -p ep9_cli -- --include-ignored
run $C test --locked --no-fail-fast -p ep9_rt --no-default-features --lib --test modules

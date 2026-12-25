PKG=ep9_rt; PROFILE=release
# the whole suites of one package in one profile: PKG and PROFILE are set by the line above this file (mk.sh)
set -u; export CARGO_TERM_COLOR=never; mkdir -p out
if [ "$PROFILE" = debug ]; then C="--config .github/ci-debug-fast.toml"; R=""; else C=""; R="--release"; fi
if [ "$PKG" = ep9_inspector ]; then
  cargo $C test $R --no-fail-fast --manifest-path crates/ep9_inspector/Cargo.toml > out/t.txt 2>&1; echo "$PKG $PROFILE rc $?"
else
  cargo $C test $R --no-fail-fast -p $PKG > out/t.txt 2>&1; echo "$PKG $PROFILE rc $?"
fi
grep -E "^test .*FAILED|panicked at|^error|test result: FAILED" out/t.txt | cut -c1-400 | head -60; grep -c "^test result: ok" out/t.txt; grep "^test result" out/t.txt | awk '{p+=$4; f+=$6; i+=$8} END {print "passed", p, "failed", f, "ignored", i}'
tail -c 200000 out/t.txt > out/tail.txt

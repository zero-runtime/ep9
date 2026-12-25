set -uo pipefail; export CARGO_TERM_COLOR=never RUST_BACKTRACE=1
t() { n=$1; shift; "$@" > $n.log 2>&1; r=$?; echo "rc $n $r"; [ $r = 0 ] || { bad=1; grep -E '^test .*FAILED|^error|panicked at|failed under|failures:|SIG' -A8 $n.log | cut -c1-900 | head -90; }; grep -E '^test result' $n.log | awk '{p+=$4; f+=$6; i+=$8} END {print "passed", p, "failed", f, "ignored", i}'; grep -E "programs passed" $n.log; }
bad=0
t tier cargo test --release --locked -p ep9_baseline -p ep9_tier -p ep9_masm --no-fail-fast
exit $bad

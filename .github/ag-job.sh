MODE=release
export CARGO_TERM_COLOR=never RUST_BACKTRACE=1; R=0
one() { n=$1; shift; "$@" > out/$n.txt 2>&1; rc=$?; echo "rc $n $rc"; grep "^test result\|FAILED\|failed$" out/$n.txt | head -40; [ $rc = 0 ] || { R=1; grep -n "panicked\|stdout differs\|^error" -A25 out/$n.txt | head -200; }; }
B=$(cargo metadata --format-version 1 --no-deps --locked | node -p 'JSON.parse(require("fs").readFileSync(0,"utf8")).target_directory')
export EP9_RT_BIN="$B/debug/ep9rt"; [ $MODE = release ] && export EP9_RT_BIN="$B/release/ep9rt"
D="--config .github/ci-debug-fast.toml"
case $MODE in
quick) one os cargo $D test --locked -p ep9_os
  one os-release cargo test --locked -p ep9_os --release
  one lib cargo $D test --locked -p ep9_rt --lib
  one e2e cargo $D test --locked -p ep9_rt --test e2e --test modules --test cli
  one platform cargo $D test --locked -p ep9_platform --lib digest
  one bytecode cargo $D test --locked -p ep9_bytecode sha256;;
debug) one rt cargo $D test --locked -p ep9_rt; one cli cargo $D test --locked -p ep9_cli --test run -- --include-ignored;;
jitless) one rt cargo $D test --locked -p ep9_rt --no-default-features; one cli cargo $D test --locked -p ep9_cli --no-default-features --test run -- --include-ignored;;
release) one rt cargo test --locked -p ep9_rt --release; one build cargo build --locked -p ep9_rt --release --bins; one cli cargo test --locked -p ep9_cli --release --test run -- --include-ignored;;
esac
exit $R

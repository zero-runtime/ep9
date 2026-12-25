set -x
mkdir -p out
s() { n=$1; shift; "$@" > $n.txt 2>&1; echo "rc $n $?"; grep -E "^test result|FAILED|panicked|failures:|^error" $n.txt | head -60; tail -400 $n.txt > out/$n.txt; }
s rt cargo test --locked --release --no-fail-fast -p ep9_rt
s build cargo build --locked -p ep9_rt --release --bins
export EP9_RT_BIN=target/release/ep9rt; [ "$RUNNER_OS" = Windows ] && EP9_RT_BIN=target/release/ep9rt.exe
s clirun cargo test --locked -p ep9_cli --release --test run -- --include-ignored
s cli cargo test --locked -p ep9_cli --release

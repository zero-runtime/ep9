set -x
mkdir -p out
s() { n=$1; shift; "$@" > $n.txt 2>&1; echo "rc $n $?"; grep -E "^test result|FAILED|panicked|failures:|^error" $n.txt | head -60; tail -400 $n.txt > out/$n.txt; }
s rt cargo --config .github/ci-debug-fast.toml test --locked --no-fail-fast -p ep9_rt
export EP9_RT_BIN=target/debug/ep9rt; [ "$RUNNER_OS" = Windows ] && EP9_RT_BIN=target/debug/ep9rt.exe
s clirun cargo --config .github/ci-debug-fast.toml test --locked -p ep9_cli --test run -- --include-ignored
s hooks cargo --config .github/ci-debug-fast.toml test --locked -p ep9_builtins --test import_hook --test module_hooks

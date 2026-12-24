set -uo pipefail; mkdir -p out
sec(){ echo "== $*"; }
rustup component add llvm-tools clippy rustfmt > /dev/null 2>&1; rustup toolchain install nightly-2026-10-04 --profile minimal -c rust-docs-json 2>&1 | tail -1
git fetch -q --unshallow --tags origin 2>&1 | tail -2
f() { n=$1; shift; "$@" > out/$n.txt 2>&1; a=$?; sec "$n rc $a"; [ $a = 0 ] || { grep -E "^(error|warning)|^ *--> |FAIL|panicked|differs|DIFF" -A10 out/$n.txt | head -80 | cut -c1-240; tail -5 out/$n.txt | cut -c1-300; }; }
f fmt cargo fmt --all -- --check
f clippy cargo clippy -q --workspace --all-targets --locked -- -D warnings
f nojit cargo clippy -q --locked -p ep9_vm --all-targets --no-default-features -- -D warnings
f icstats cargo check -q --locked -p ep9_vm --features ic-stats
f tierstats cargo check -q --locked -p ep9_vm --features tier-stats,jit
f doc env RUSTDOCFLAGS="-D warnings" cargo doc -q --workspace --no-deps --locked --document-private-items
f extref cargo xtask extref-lint
f gclint cargo xtask gc-lint
f apilist cargo xtask api-list
f adr cargo xtask adr-lint --base m0-exit
f xtask cargo test -q --locked -p xtask --bin xtask
cargo xtask --help 2>&1 | head -60; git status --short | head

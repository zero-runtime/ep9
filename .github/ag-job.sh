set -u; r=0; export CARGO_TERM_COLOR=never
x() { n=$1; shift; "$@" > $n.log 2>&1; c=$?; echo "rc $n $c"; [ $c = 0 ] || { r=1; grep -E "^(error|warning)|FAILED|panicked" -A10 $n.log | head -60; tail -5 $n.log; }; }
x clippy cargo clippy -q --workspace --all-targets --locked -- -D warnings
x fmt cargo fmt --all -- --check
x gclint cargo xtask gc-lint
x extref cargo xtask extref-lint
x oxcsites cargo xtask oxc-sites
x xtask cargo test -q --locked -p xtask --bin xtask
for k in spike-b spike-c; do x $k cargo check -q --locked --all-targets --manifest-path spikes/$k/Cargo.toml --target-dir target/spikes; done
RUSTDOCFLAGS="-D warnings" x doc cargo doc -q --workspace --no-deps --locked --document-private-items
exit $r

export CARGO_TERM_COLOR=never; R=0
one() { n=$1; shift; "$@" > out/$n.txt 2>&1; rc=$?; echo "rc $n $rc"; [ $rc = 0 ] || { R=1; grep -A14 "^error\|^warning" out/$n.txt | head -150; }; }
one fmt cargo fmt -p ep9_os -p ep9_platform -p ep9_bytecode -p ep9_vm -p ep9_rt --check
one clippy cargo clippy --locked -p ep9_os -p ep9_platform -p ep9_bytecode -p ep9_vm -p ep9_rt -p ep9_cli --all-targets -- -D warnings
one clippy-jitless cargo clippy --locked -p ep9_rt -p ep9_cli --no-default-features --all-targets -- -D warnings
one rustdoc cargo rustdoc --locked -p ep9_os --lib -- -D warnings --document-private-items
one rustdoc-rt cargo rustdoc --locked -p ep9_rt --lib -- -D warnings --document-private-items
exit $R

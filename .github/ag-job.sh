set -u; mkdir -p out bin w; rc() { echo "rc $1 $2"; }
t() { local n=$1; shift; "$@" > out/$n.txt 2>&1; rc $? "$n"; grep -E "panicked at|^error|^    [a-z_:0-9]+$|FAILED" out/$n.txt | sort | uniq -c | sort -rn | head -150; echo "$n: $(grep -c "^test .* ok$" out/$n.txt) ok, $(grep -c "^test .* FAILED$" out/$n.txt) failed"; }
t cli cargo --config .github/ci-debug-fast.toml test --locked --no-fail-fast -p ep9_cli
echo END

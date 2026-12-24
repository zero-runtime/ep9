set -uo pipefail; mkdir -p out
cargo xtask feature-matrix --set jitless --set aot --set ep9c --slow skip > out/fm.txt 2>&1; a=$?; echo "== fm rest rc $a"; grep -E "PASS|FAIL|panicked|^error|test result: F" out/fm.txt | tail -60 | cut -c1-240

main() {
set -x
mkdir -p out
s() { n=$1; shift; "$@" > $n.txt 2>&1; echo "rc $n $?"; grep -E "^test result|FAILED|panicked|failures:|^error" $n.txt | head -60; tail -400 $n.txt > out/$n.txt; }
s build cargo build --locked -p ep9_cli --bin ep9
set +x
B=$PWD/target/debug/ep9; O=$PWD/out
cd crates/ep9_rt/tests/e2e/module
for f in *.cjs *.mjs; do for n in 1 $(head -4 $f | sed -n 's/.*stress-every: *//p'); do s=$(date +%s%N); timeout 200 $B run --gc-stress=$n $f > o.txt 2> e.txt; r=$?; e=$(date +%s%N); echo "dev stress $f every $n rc $r ms $(( (e - s) / 1000000 )) $(cmp -s o.txt ${f%.*}.out && echo same || echo DIFFERENT)"; done; done | tee $O/devstress.txt
cd ../../../../..
set -x
export EP9_RT_BIN=$PWD/target/debug/ep9rt
s rt cargo test --locked --no-fail-fast -p ep9_rt
s hooks cargo test --locked -p ep9_builtins --test import_hook --test module_hooks
}
main "$@"

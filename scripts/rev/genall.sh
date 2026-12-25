# genall.sh <bin> <first seed> <count>: exact places and line breakpoints of random programs against node
B=$1; D=gen; mkdir -p $D; node gen.mjs $D $3 $2
for i in $(seq $2 $(($2 + $3 - 1))); do node exact.mjs $B $D/g$i.js 2>&1 | head -1 | cut -c1-200; node bpline.mjs $D/g$i.js node $B 2>&1 | cut -c1-170; done > gen/out.txt
echo "programs $3; exact: $(grep ' places ' gen/out.txt | awk '{p+=$3; w+=$5} END {print p, "places,", w, "wrong"}'); line breakpoints: $(grep 'other column' gen/out.txt | awk '{n+=$2; c+=$5; l+=$8} END {print n, "asked,", c, "other column,", l, "other line"}'); at column 0: $(grep "  | ep9" gen/out.txt | grep -cE "^[0-9]+:0 ->") other line"

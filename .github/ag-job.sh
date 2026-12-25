V=N
T1=t1; set -u; export CARGO_TERM_COLOR=never; mkdir -p out; K=$RUNNER_TEMP/k; mkdir -p $K/p
cat > $K/p/alloc.js <<'EOJ'
let r; for(let i=0;i<1000000;i++){ r=[i,i+1]; r={x:i}; r=()=>i; { let c=i; r=()=>c } } print(typeof r);
EOJ
cat > $K/p/callbacks.js <<'EOJ'
const a=Array.from({length:1000},(_, i)=>i); let s=0; for(let i=0;i<500;i++){ a.forEach(x=>{ s=(s+x)|0 }); s+=a.map(x=>x+1).filter(x=>x&1).length } print(s);
EOJ
cat > $K/p/calls.js <<'EOJ'
function f(a,b){ return a+b } const o={m(x){ return f(x,1) }}; let s=0; for(let i=0;i<3e6;i++) s=(s+o.m(i))|0; print(s);
EOJ
cat > $K/p/construct.js <<'EOJ'
class P{ constructor(x){ this.x=x } } class Q extends P { y=1 } let r; for(let i=0;i<600000;i++){ r=new P(i); r=new Q(i) } print(r.x);
EOJ
cat > $K/p/empty.js <<'EOJ'
0;
EOJ
cat > $K/p/eval_ind_new.js <<'EOJ'
let s=0; for(let i=0;i<40000;i++) s=(s+(0,eval)('(function(){ return '+i+' })()'))|0; print(s);
EOJ
cat > $K/p/eval_new.js <<'EOJ'
let s=0; for(let i=0;i<40000;i++) s=(s+eval('i+'+i))|0; print(s);
EOJ
cat > $K/p/eval_same.js <<'EOJ'
function f(x){ return eval('x+1') } let s=0; for(let i=0;i<300000;i++) s=(s+f(i))|0; print(s);
EOJ
cat > $K/p/json.js <<'EOJ'
let t=JSON.stringify(Array.from({length:2000},(_, i)=>({a:i,b:'x'+i,c:[i]}))); let n=0; for(let i=0;i<40;i++) n+=JSON.stringify(JSON.parse(t)).length; print(n);
EOJ
cat > $K/p/newfn_new.js <<'EOJ'
let s=0; for(let i=0;i<30000;i++) s=(s+new Function('a','return a+'+i)(i))|0; print(s);
EOJ
cat > $K/p/newfn_same.js <<'EOJ'
let s=0; for(let i=0;i<60000;i++) s=(s+new Function('a','return a+1')(i))|0; print(s);
EOJ
cat > $K/p/run_calls.js <<'EOJ'
function f(a,b){ return a+b } const o={m(x){ return f(x,1) }}; let s=0; for(let i=0;i<3e6;i++) s=(s+o.m(i))|0; console.log(s);
EOJ
cat > $K/p/run_empty.js <<'EOJ'
0;
EOJ
cat > $K/p/run_eval_new.js <<'EOJ'
let s=0; for(let i=0;i<40000;i++) s=(s+eval('i+'+i))|0; console.log(s);
EOJ
cat > $K/p/run_eval_same.js <<'EOJ'
function f(x){ return eval('x+1') } let s=0; for(let i=0;i<300000;i++) s=(s+f(i))|0; console.log(s);
EOJ
cat > $K/p/run_inspect.js <<'EOJ'
const u=require('util'); const o={a:[1,2,{b:'x',c:new Map([[1,{d:2}]])}],e:{f:{g:1}}}; let n=0; for(let i=0;i<20000;i++) n+=u.inspect(o,{depth:6}).length; console.log(n);
EOJ
cat > $K/p/run_newfn_new.js <<'EOJ'
let s=0; for(let i=0;i<30000;i++) s=(s+new Function('a','return a+'+i)(i))|0; console.log(s);
EOJ
cat > $K/p/run_newfn_same.js <<'EOJ'
let s=0; for(let i=0;i<60000;i++) s=(s+new Function('a','return a+1')(i))|0; console.log(s);
EOJ
cat > $K/p/run_vm.js <<'EOJ'
const vm=require('vm'); const c=vm.createContext({x:1}); let n=0; for(let i=0;i<20000;i++) n+=vm.runInContext('x+'+i,c); for(let i=0;i<30;i++) vm.createContext({}); console.log(n);
EOJ
cat > $K/p/objects.js <<'EOJ'
class P { constructor(x, y) { this.x = x; this.y = y; } add(o) { return new P(this.x + o.x, this.y + o.y); } } let r = new P(0, 0); const one = new P(1, 2); for (let i = 0; i < 500000; i++) r = r.add(one); print(r.x);
EOJ
cat > $K/p/generators.js <<'EOJ'
function* g(n) { for (let i = 0; i < n; i++) yield i; } let r = 0; for (let k = 0; k < 100; k++) for (const x of g(2000)) r += x; print(r);
EOJ
cat > $K/p/throws.js <<'EOJ'
function t(i) { throw i; } let r = 0; for (let i = 0; i < 200000; i++) { try { t(i); } catch (e) { r = (r + e) | 0; } } print(r);
EOJ
cat > $K/p/run_async.js <<'EOJ'
async function f(x) { await null; return x + 1; } (async () => { let r = 0; for (let i = 0; i < 200000; i++) r = await f(r); console.log(r); })();
EOJ
cat > $K/p/getters.js <<'EOJ'
const o = { get x() { return 1; }, set x(v) { this.y = v; }, y: 0 }; let r = 0; for (let i = 0; i < 1000000; i++) { r += o.x; o.x = r; } print(o.y);
EOJ
b() { cargo build --release --locked -p ep9_cli > out/build-$1.log 2>&1 || { grep -A12 "^error" out/build-$1.log | head -60; exit 1; }; cp target/release/ep9 $K/$1; echo "built $1"; }
b new
git stash -q
git fetch -q --depth 1 origin b124bf29165b9161f2fea42d6053c09d9ddc9123 && git checkout -q FETCH_HEAD -- crates Cargo.lock && git diff --name-only --diff-filter=A FETCH_HEAD HEAD -- crates | xargs -r rm -f; b base
sudo apt-get -qq update > /dev/null 2>&1; sudo apt-get -qq install -y valgrind > /dev/null 2>&1
echo "function f(x){ return eval('x+1') } let s=0; for(let i=0;i<20000;i++) s=(s+f(i))|0; print(s);" > $K/p/es.js
echo "let s=0; for(let i=0;i<10000;i++) s=(s+new Function('a','return a+1')(i))|0; print(s);" > $K/p/nf.js
echo "function t(i) { throw i; } let r = 0; for (let i = 0; i < 20000; i++) { try { t(i); } catch (e) { r = (r + e) | 0; } } print(r);" > $K/p/th.js
echo "async function f(x) { await null; return x + 1; } (async () => { let r = 0; for (let i = 0; i < 20000; i++) r = await f(r); console.log(r); })();" > $K/p/as.js
for p in es nf th as; do R=""; [ $p = as ] && R=run; for v in base new; do valgrind --tool=callgrind --callgrind-out-file=$K/$p.$v.cg $K/$v $R $K/p/$p.js > /dev/null 2> out/$p.$v.err; callgrind_annotate --threshold=100 --auto=no $K/$p.$v.cg > out/$p.$v.txt 2>/dev/null; gzip -c $K/$p.$v.cg > out/$p.$v.cg.gz; echo "$p $v $(grep 'Collected' out/$p.$v.err)"; done
python3 - $p <<'P'
import sys,re
def r(f):
    d={}
    for l in open(f):
        m=re.match(r'\s*([\d,]+) \([^)]*\)\s+\S*?:(.*)',l)
        if m:
            k=re.sub(r"::h[0-9a-f]{16}|\s*\[.*\]$|'2$|\.\d+$",'',m.group(2)).strip(); d[k]=d.get(k,0)+int(m.group(1).replace(',',''))
    return d
a,b=r(f'out/{sys.argv[1]}.base.txt'),r(f'out/{sys.argv[1]}.new.txt')
print('==',sys.argv[1],sum(a.values()),sum(b.values()))
for k in sorted(set(a)|set(b),key=lambda k:-abs(b.get(k,0)-a.get(k,0)))[:40]: print(f'{(b.get(k,0)-a.get(k,0)):+12d}  {a.get(k,0):12d} {b.get(k,0):12d}  {k[:150]}')
P
done

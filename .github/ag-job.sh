set -u; export CARGO_TERM_COLOR=never; mkdir -p ../bin w out; X=""
cat > w/ops.py <<'QEOF'
import subprocess,sys,re,concurrent.futures as cf
V=['base','new']; N=100000
O=[('0.5 ++ (dyadic)','x++;','x = 0.5'),('0.5 -- ','x--;','x = 0.5'),('-0.5','r = -x;','x = 0.5'),('-int','r = -a;','a = 7'),('-0 int','r = -a;','a = 0'),('int++','a++;','a = 0'),('int++ overflow','r = ++a; a = 2147483647;','a = 2147483647'),
('0.5 + 0.25','r = x + y;','x = 0.5, y = 0.25'),('0.5 * 0.25','r = x * y;','x = 0.5, y = 0.25'),('0.5 / 4 smi','r = x / 4;','x = 0.5'),('0.5 * 3 smi','r = x * 3;','x = 0.5'),('0.5 - 1 smi','r = x - 1;','x = 0.5'),('3 * 0.5 (int, double)','r = a * x;','a = 3, x = 0.5'),('4 * 0.5 = int','r = a * x;','a = 4, x = 0.5'),('2^33 + 1','r = x + 1;','x = 8589934592'),('2^33 + 2^33','r = x + y;','x = 8589934592, y = 8589934599'),('2^45+1','r = x + 1;','x = 35184372088833'),('NaN + 1','r = x + 1;','x = NaN'),('NaN * NaN','r = x * y;','x = NaN, y = NaN'),('Inf - 1','r = x - y;','x = Infinity, y = 1'),
('int / 2 = .5','r = a / 2;','a = 7'),('int / 2 = int','r = a / 2;','a = 8'),('int / 3','r = a / 3;','a = 7'),('0 / -5','r = a / b;','a = 0, b = -5'),('int % int','r = i % a;','a = 7'),('int % smi','r = i % 7;','a = 7'),('-int % int','r = b % a;','b = -13, a = 7'),('0 * -5','r = a * b;','a = 0, b = -5'),('0 * 5','r = a * b;','a = 0, b = 5'),('int * int over','r = a * b;','a = 100000, b = 100000'),
('double | double','r = x | y;','x = 12.5, y = 7.1'),('int << int','r = i << a;','a = 3'),('int >> smi','r = i >> 3;','a = 3'),('int >>> smi','r = i >>> 3;','a = 3'),('-1 >>> 0','r = a >>> 0;','a = -1'),('2^32-1 | 0','r = x | 0;','x = 4294967295'),('~double','r = ~x;','x = 12.5'),('~int','r = ~i;','a = 1'),('2^64 | 0 (cold)','r = x | 0;','x = 18446744073709551616'),
('int < 0.5','r = a < x;','a = 3, x = 0.5'),('0.5 < int','r = x < a;','a = 3, x = 0.5'),('if (x < y)','if (x < y) r = 1;','x = 0.1, y = 0.2'),('if (i < a)','if (i < a) r = 1;','a = 50'),('NaN < 1','r = x < 1;','x = NaN'),
('D[0.5]','r = D[i & 3];','D = [0.5, 1.5, 2.5, 3.25]'),('D[int]','r = D[i & 3];','D = [1, 2, 3, 0.5]'),('D[2^33]','r = D[i & 3];','D = [8589934592, 8589934593, 0.5, 8589934599]'),('U32 >= 2^31','r = D[i & 3];','D = new Uint32Array([4294967295, 4294967294, 3000000000, 2147483648])'),('U32 small','r = D[i & 3];','D = new Uint32Array(4)'),('F32 dyadic','r = D[i & 3];','D = new Float32Array([0.5, 1.5, 0.25, 0.75])'),('F64 int','r = D[i & 3];','D = new Float64Array([1, 2, 3, 4])'),('D[i]=int','D[i & 3] = i;','D = [0.5, 1.5, 2.5, 3.25]'),
('Math.floor(.5)','r = Math.floor(x);','x = 123.5'),('Math.round','r = Math.round(x);','x = 123.7'),('Math.max(d,d)','r = Math.max(x, 0.3);','x = 0.1'),('Math.max(i,i)','r = Math.max(i, 5);','x = 0.1'),('Math.abs(-i)','r = Math.abs(a);','a = -5'),('"a".length','r = s.length;','s = "abcdef"'),('+"1.5"','r = +s;','s = "1.5"'),('parseInt','r = parseInt(s, 10);','s = "15"'),('charCodeAt','r = s.charCodeAt(1);','s = "15"'),('str + num','r = "a" + 1;','s = 1'),('str + str','r = s + "b";','s = "a"')]
def run(v,src,n,k):
    f=f'w/op-{v}-{k}-{n}.js'; open(f,'w').write(src.replace('NN',str(n))); r=subprocess.run(['valgrind','--tool=cachegrind','--cache-sim=no','--cachegrind-out-file=/dev/null',f'../bin/{v}',f],capture_output=True,text=True)
    m=re.search(r'I +refs: +([\d,]+)',r.stderr); assert r.returncode==0 and m,(v,src,r.stderr[-300:]); return int(m[1].replace(',',''))
def one(a):
    v,(i,(nm,st,dc))=a; s=lambda b:f'function f(n) {{ let r = 0, {dc}; for (let i = 0; i < n; i++) {{ {b} }} return r; }} f(NN);'
    t=[run(v,s(b),N,f'{i}{int(bool(b))}')-run(v,s(b),N//2,f'{i}{int(bool(b))}') for b in (st*8,'')]
    return nm,v,(t[0]-t[1])/(N//2)/8
R={}
with cf.ThreadPoolExecutor(4) as ex:
    for nm,v,c in ex.map(one,[(v,o) for o in enumerate(O) for v in V]): R.setdefault(nm,{})[v]=c
for nm,d in R.items(): print(f'OP {nm:26} base {d["base"]:7.1f} new {d["new"]:7.1f} {d["new"]-d["base"]:+6.1f}{"  MORE" if d["new"]>d["base"]+0.4 else ""}',flush=True)
QEOF
sudo apt-get update -q > /dev/null 2>&1; sudo apt-get install -y -q valgrind > /dev/null 2>&1; valgrind --version || exit 6
b() { cargo build --release --locked -p ep9_cli > out/build-$1.log 2>&1; rc=$?; echo "build $1 rc $rc $(date +%H:%M:%S)"; [ $rc = 0 ] || { grep -E "^error" -A14 out/build-$1.log | head -60; exit 1; }; cp target/release/ep9$X ../bin/$1$X; }
b new
git fetch -q --depth 1 origin b124bf29165b9161f2fea42d6053c09d9ddc9123 && git checkout -q FETCH_HEAD -- crates || exit 9
rm -f crates/ep9_vm/src/interp/num.rs crates/ep9_cli/tests/e2e/arith/number-forms.*; git status --short crates | head
b base
python3 w/ops.py | tee out/ops.txt; echo "rc ops ${PIPESTATUS[0]}"

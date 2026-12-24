export PROGS='Sunspider.1,Sunspider.2,Sunspider.3,Sunspider.4,Sunspider.5,Sunspider.6,Sunspider.7,Sunspider.8,Sunspider.9,Sunspider.10,Sunspider.11,Sunspider.12' ROUNDS=7 BASEC=158f2c4bd8bccd54b1f2702e8eb99ac61202deb8 T0=
set -eu
mkdir -p ../work
cat > ../work/common.sh <<'EOFX'
# common part of the jobs: programs, realm files
ROOT=$PWD; J=$ROOT/third_party/bench-jetstream; T=$ROOT/tools/bench/jetstream; N=$(which node); W=$ROOT/../work; mkdir -p "$W/keep"
sync_bench() { bash scripts/sync-bench.sh bench-jetstream > /dev/null 2>&1; }
realm() { # realm <ep9> <row>: writes the realm file, prints its path
  mkdir -p "$W/keep/$2"; (cd "$J" && node "$T/ep9-host.mjs" --ep9 "$1" --keep "$W/keep/$2" "$J" "--test=$2" > "$W/keep/$2.host.txt" 2>&1); ls "$W/keep/$2"/*.js | sort | head -1; }
base_tree() { # base_tree <commit>: ../base with a copy of the target folder
  git fetch -q --depth 1 origin "$1" && git worktree add -q ../base FETCH_HEAD && for d in icu4x regress oxc ada-url; do [ -d third_party/$d ] && { rm -rf ../base/third_party/$d; cp -a third_party/$d ../base/third_party/$d; }; done; cp -a target ../base/target 2>/dev/null; true; }
realms() { # realms <ep9> <row>: all realm files of the row (Sunspider has 12)
  realm "$1" "$2" > /dev/null; ls "$W/keep/$2"/*.js | sort -V; }

EOFX
cat > ../work/run.mjs <<'EOFX'
// usage: node run.mjs <rounds> <row,row..> <name=cmd|args>...  whole runs of one realm file, all configs in turn (the order rotates)
// env: PERF=1 instructions and cycles; FILES=a.js,b.js run these files and not rows; OUT=json
import {spawnSync} from "node:child_process";import fs from "node:fs";import os from "node:os";
const [rounds,rows]=[+process.argv[2],process.argv[3].split(",").filter(Boolean)];
const cf=process.argv.slice(4).map(a=>{const i=a.indexOf("=");return [a.slice(0,i),a.slice(i+1).split("|")]});
const perf=process.env.PERF==="1",R=process.env.ROOT,J=R+"/third_party/bench-jetstream",H=R+"/tools/bench/jetstream/ep9-host.mjs",W=process.env.WORK;
console.log("cpu:",os.cpus()[0].model);
const med=a=>[...a].sort((x,y)=>x-y)[a.length>>1],out={};
for(const t of rows){
 let f;const [base,part]=t.split(/\.(?=\d+$)/);
 if(t.endsWith(".js"))f=t;else{const k=`${W}/keep/${base}`;fs.mkdirSync(k,{recursive:true});
  if(!fs.readdirSync(k).some(x=>x.endsWith(".js")))spawnSync("node",[H,"--ep9",(fs.existsSync(W+"/new")?W+"/new":cf.find(c=>c[1][0]!=="node")[1][0]),"--keep",k,J,"--test="+base],{cwd:J,stdio:"ignore"});
  f=k+"/"+fs.readdirSync(k).filter(x=>x.endsWith(".js")).sort((a,b)=>a.localeCompare(b,"en",{numeric:true}))[(part??1)-1];}
 const r=out[t]={};
 for(let i=0;i<rounds;i++)for(let j=0;j<cf.length;j++){const [n,cmd]=cf[(i+j)%cf.length];
  const a=cmd[0]==="node"?["node",...cmd.slice(1),W+"/noderun.cjs",f]:[...cmd,f];
  const b=perf?["perf","stat","-x,","-e","instructions:u,cycles:u,branch-misses:u,page-faults,stall_frontend:u",...a]:a;
  const s=process.hrtime.bigint();const p=spawnSync(b[0],b.slice(1),{encoding:"utf8",maxBuffer:1<<28});const e=Number(process.hrtime.bigint()-s)/1e6;
  const m=/"resolve":\[([^\]]*)\]/.exec(p.stdout);if(p.status!==0||(!m&&!t.endsWith(".js"))){console.log("BAD",t,n,p.status,p.stderr.slice(-300));continue}
  const it=m?m[1].split(",").map(Number):[0,0];const g=x=>+(p.stderr.split("\n").find(l=>l.includes(x))||"NaN").split(",")[0];
  (r[n]??=[]).push([e,it[0],med(it.slice(1)),...(perf?["instructions","cycles","branch-misses","page-faults","stall_frontend"].map(g):[])]);}
 const L=[];for(const [n] of cf){if(!r[n])continue;const m=r[n][0].map((_,i)=>med(r[n].map(v=>v[i])));L.push(`${n}: ${m[0].toFixed(0)}ms med ${m[2].toFixed(2)}`+(perf?` ${(m[3]/1e9).toFixed(3)}Gi ${(m[4]/1e9).toFixed(3)}Gc ${(m[5]/1e6).toFixed(1)}Mmiss ${(m[6]/1e3).toFixed(1)}kpf ${(m[7]/1e9).toFixed(3)}Gfe`:""))}
 console.log(t.replace(/.*\//,"").padEnd(30),L.join(" | "));fs.writeFileSync(R+"/out/"+(process.env.OUT||"rows.json"),JSON.stringify(out));
}

EOFX
cat > ../work/noderun.cjs <<'EOFX'
// usage: node [flags] noderun.cjs <realm.js>: runs a realm script of the ep9 host in this node, with the same prelude, as one script.
// Temporal.Now is a stub on the monotonic clock, so that the iteration times have the same resolution as in ep9.
const fs=require("node:fs"),vm=require("node:vm");
globalThis.print=(...a)=>process.stdout.write(a.join(" ")+"\n"); globalThis.gc??=()=>{};
globalThis.Temporal={Now:{instant(){return {epochNanoseconds:process.hrtime.bigint()}}}};
vm.runInThisContext(fs.readFileSync(process.argv[2],"utf8"),{filename:"realm-1.js"});

EOFX
export CARGO_TERM_COLOR=never
. ../work/common.sh; sync_bench &
cargo build --release --locked -p ep9_cli > b.log 2>&1 || { grep -E "^error" -A12 b.log | head -80; tail -5 b.log ../base/b.log; ls .. ../base | head -40; exit 1; }
cp target/release/ep9 $W/new
base_tree ${BASEC}
(cd ../base && cargo build --release --locked -p ep9_cli > b.log 2>&1) || { grep -E "^error" -A12 ../base/b.log | head -80; tail -5 b.log ../base/b.log; ls .. ../base | head -40; exit 1; }
wait; cp ../base/target/release/ep9 $W/old; lscpu | grep "Model name"
export ROOT WORK=$W
sudo sysctl -w kernel.perf_event_paranoid=-1 > /dev/null 2>&1 || true
P=0; perf stat -x, -e instructions:u true 2>&1 | grep -q '^[0-9]' && P=1
A=("base=$W/old|--tier=baseline" "new=$W/new|--tier=baseline"); [ -n "$T0" ] && A+=("t0b=$W/old" "t0n=$W/new")
PERF=$P node $W/run.mjs ${ROUNDS:-5} $PROGS "${A[@]}"

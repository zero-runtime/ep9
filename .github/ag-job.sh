set -u
mkdir -p ../work/micro ../work/ord out
cat > ../work/micro/empty.js <<'EOFM'

function run(n){let r=0;for(let i=0;i<n;i++){r=i;}return r;}

EOFM
cat > ../work/micro/exec_fresh.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/([a-z])([b-z])/;const U='abcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdef';
function run(n){let r=0;for(let i=0;i<n;i++){r=R.exec(U.substring(i&31,(i&31)+14));}return r;}

EOFM
cat > ../work/micro/exec_miss.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/^[0-9]+$/;
function run(n){let r=0;for(let i=0;i<n;i++){r=R.exec(T[i&3]);}return r;}

EOFM
cat > ../work/micro/exec_named.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/(?<a>[a-z])(?<b>[b-z])/;
function run(n){let r=0;for(let i=0;i<n;i++){r=R.exec(T[i&1]);}return r;}

EOFM
cat > ../work/micro/exec0.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/[a-z][b-z]/;
function run(n){let r=0;for(let i=0;i<n;i++){r=R.exec(T[i&1]);}return r;}

EOFM
cat > ../work/micro/exec2.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/([a-z])([b-z])/;
function run(n){let r=0;for(let i=0;i<n;i++){r=R.exec(T[i&1]);}return r;}

EOFM
cat > ../work/micro/exec6.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/([a-z])([a-z])([a-z])([a-z])([a-z])([a-z])/;
function run(n){let r=0;for(let i=0;i<n;i++){r=R.exec(T[i&1]);}return r;}

EOFM
cat > ../work/micro/global_loop.js <<'EOFM'
const X='let a = b + c1 ; foo ( bar ) , x ; y = 12 ; q = ( a , b ) ; end = 77 ; z ;';const R=/([a-z]+)|([0-9]+)/g;
function run(n){let r=0;for(let i=0;i<n;i++){const m=R.exec(X);if(m)r+=m.index;}return r;}

EOFM
cat > ../work/micro/match_g.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/[a-c]/g;
function run(n){let r=0;for(let i=0;i<n;i++){r=T[i&1].match(R);}return r;}

EOFM
cat > ../work/micro/match_miss.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/^[0-9]+$/;
function run(n){let r=0;for(let i=0;i<n;i++){r=T[i&3].match(R);}return r;}

EOFM
cat > ../work/micro/match.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/([a-z])([b-z])/;
function run(n){let r=0;for(let i=0;i<n;i++){r=T[i&1].match(R);}return r;}

EOFM
cat > ../work/micro/replace_dollar.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/([a-c])(d)/;
function run(n){let r=0;for(let i=0;i<n;i++){r=T[i&1].replace(R,'$2$1');}return r;}

EOFM
cat > ../work/micro/replace_fn.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/[a-c]d/;const F=(m)=>'x';
function run(n){let r=0;for(let i=0;i<n;i++){r=T[i&1].replace(R,F);}return r;}

EOFM
cat > ../work/micro/replace_fresh.js <<'EOFM'
const R=/[a-c]d/;const U='abcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdef';
function run(n){let r=0;for(let i=0;i<n;i++){r=U.substring(i&31,(i&31)+14).replace(R,'x');}return r;}

EOFM
cat > ../work/micro/replace_g_fn.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/[a-c]/g;const F=(m)=>'x';
function run(n){let r=0;for(let i=0;i<n;i++){r=T[i&1].replace(R,F);}return r;}

EOFM
cat > ../work/micro/replace_g_miss.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/[0-9][a-z]/g;
function run(n){let r=0;for(let i=0;i<n;i++){r=T[i&3].replace(R,'x');}return r;}

EOFM
cat > ../work/micro/replace_g_str.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/[a-c]/g;
function run(n){let r=0;for(let i=0;i<n;i++){r=T[i&1].replace(R,'x');}return r;}

EOFM
cat > ../work/micro/replace_miss.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/^[0-9]+/;
function run(n){let r=0;for(let i=0;i<n;i++){r=T[i&3].replace(R,'x');}return r;}

EOFM
cat > ../work/micro/replace_str.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/[a-c]d/;
function run(n){let r=0;for(let i=0;i<n;i++){r=T[i&1].replace(R,'x');}return r;}

EOFM
cat > ../work/micro/search.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/[c-f][e-f]/;
function run(n){let r=0;for(let i=0;i<n;i++){r+=T[i&1].search(R);}return r;}

EOFM
cat > ../work/micro/split_miss.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/[0-9][a-z]/;
function run(n){let r=0;for(let i=0;i<n;i++){r=T[i&3].split(R);}return r;}

EOFM
cat > ../work/micro/split.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/[ce]/;
function run(n){let r=0;for(let i=0;i<n;i++){r=T[i&1].split(R);}return r;}

EOFM
cat > ../work/micro/sticky_loop.js <<'EOFM'
const X='let a = b + c1 ; foo ( bar ) , x ; y = 12 ; q = ( a , b ) ; end = 77 ; z ;';const R=/[a-z]+[0-9]*|[0-9]+|[=+;(),]|\s+/y;let p=0;
function run(n){let r=0;for(let i=0;i<n;i++){R.lastIndex=p;const m=R.exec(X);if(m){p=R.lastIndex;r+=m[0].length}else p=0;}return r;}

EOFM
cat > ../work/micro/sticky_miss.js <<'EOFM'
const X='let a = b + c1 ; foo ( bar ) , x ; y = 12 ; q = ( a , b ) ; end = 77 ; z ;';const R=/\d+/y;let p=0;
function run(n){let r=0;for(let i=0;i<n;i++){R.lastIndex=1+(i&1);const m=R.exec(X);if(m)r++;}return r;}

EOFM
cat > ../work/micro/substr.js <<'EOFM'
const U='abcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdef';
function run(n){let r=0;for(let i=0;i<n;i++){r=U.substring(i&31,(i&31)+14);}return r;}

EOFM
cat > ../work/micro/test_atom.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/b/;
function run(n){let r=0;for(let i=0;i<n;i++){if(R.test(T[i&3]))r++;}return r;}

EOFM
cat > ../work/micro/test_hit.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/[a-z][b-z]/;
function run(n){let r=0;for(let i=0;i<n;i++){if(R.test(T[i&1]))r++;}return r;}

EOFM
cat > ../work/micro/test_literal.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];
function run(n){let r=0;for(let i=0;i<n;i++){if(/[a-z][b-z]/.test(T[i&1]))r++;}return r;}

EOFM
cat > ../work/micro/test_miss_scan.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/[0-9][a-z]/;
function run(n){let r=0;for(let i=0;i<n;i++){if(R.test(T[i&3]))r++;}return r;}

EOFM
cat > ../work/micro/test_miss.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/^[0-9]+$/;
function run(n){let r=0;for(let i=0;i<n;i++){if(R.test(T[i&3]))r++;}return r;}

EOFM
cat > ../work/micro/test_u16.js <<'EOFM'
const T=["abcdef","bcdefa","cdefab","xyzxyz"];const R=/[a-z][b-z]/;const V=['ab\u4e00d','cd\u4e00e'];
function run(n){let r=0;for(let i=0;i<n;i++){if(R.test(V[i&1]))r++;}return r;}

EOFM
cat > ../work/micro/text.js <<'EOFM'
const T=['abcdef','bcdefa','cdefab','xyzxyz'];
function run(n){let r=0;for(let i=0;i<n;i++){r=T[i&3];}return r;}

EOFM
cat > ../work/ord/back_stack.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var s='ab'.repeat(3000000),n=0;for(var k=0;k<3;k++)for(var f of [function(r){return r.test(s)},function(r){return s.replace(r,'').length},function(r){return s.split(r).length},function(r){return s.match(r)}])try{n+=String(f(/(?:(a)|(b))*c/)).length}catch(e){n+=1000}print(n)

EOFM
cat > ../work/ord/back_time.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var s='a'.repeat(24)+'b',n=0;for(var k=0;k<3;k++){n+=/^(a+)+$/.test(s)+s.search(/^(a+)+$/)+s.replace(/^(a+)+$/,'').length}print(n)

EOFM
cat > ../work/ord/big_match.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var s='ab\u0100 cd '.repeat(100000),n=0;for(var k=0;k<6;k++)n+=s.match(/\S+/g).length+s.split(/\s/).length+s.match(/(?:)/gu).length;print(n)

EOFM
cat > ../work/ord/big_replace.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var s='abc def '.repeat(150000),n=0;for(var k=0;k<6;k++)n+=s.replace(/[a-z]/g,'').length+s.replace(/ /g,'__').length+s.replace(/$/g,'x').length;print(n)

EOFM
cat > ../work/ord/changed.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var e=RegExp.prototype.exec,c=0;RegExp.prototype.exec=function(s){c++;return e.call(this,s)};var n=0;for(var k=0;k<100000;k++){n+=/b/.test('abc')+'abc'.replace(/b/g,'').length+'a,b'.split(/,/).length}print(n,c)

EOFM
cat > ../work/ord/dindex.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var n=0;for(var k=0;k<200000;k++){var m=/(b)(c)?/d.exec('abc');n+=m.indices[1][0]}print(n)

EOFM
cat > ../work/ord/dollar.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var n=0;for(var k=0;k<300000;k++)n+='john smith'.replace(/(\w+) (\w+)/,'$2, $1').length;print(n)

EOFM
cat > ../work/ord/dollar2.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var n=0,s='key_one: some_value, other_key: more_values and_text';for(var k=0;k<60000;k++)n+=s.replace(/_([a-z])/g,'-$1').length+s.replace(/(\w+): (\w+)/g,'"$1": "$2"').length+s.replace(/^k/,'[$&]').length;print(n)

EOFM
cat > ../work/ord/escape.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var s='a <b> & "c" d '.repeat(8),n=0;for(var k=0;k<150000;k++){n+=s.replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;').length}print(n)

EOFM
cat > ../work/ord/gctext.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var n=0,keep=[];for(var k=0;k<300000;k++){var m=/(\d+)-(\d+)/.exec('x'+k+'-'+(k*7)+'y');n+=m[1].length+m[2].length;if(k%16===0)keep.push(m)}print(n,keep.length)

EOFM
cat > ../work/ord/h_groups.js <<'EOFM'
var p='';for(var i=0;i<150;i++)p+='(a)?';var r=new RegExp(p+'b'),s='a'.repeat(100)+'b',n=0;for(var k=0;k<20000;k++){var m=r.exec(s);n+=m.length+(m[1]?1:0)}
var say=typeof print==='function'?print:console.log;say(n);

EOFM
cat > ../work/ord/h_keep.js <<'EOFM'
var keep=[],n=0;for(var k=0;k<400000;k++){var m=/(\w+)=(\d+)/.exec('name'+(k&255)+'='+k);keep.push(m);if(keep.length>50000)keep=keep.slice(25000);n+=m[2].length}
var say=typeof print==='function'?print:console.log;say(n,keep.length);

EOFM
cat > ../work/ord/h_matchall.js <<'EOFM'
var s='word1 word2, x9 '.repeat(20000),n=0;for(var k=0;k<20000;k++)for(var m of s.matchAll(/[a-z]+(\d)/g)){n+=m.index+m[1].length;if(m.index>10)break}
for(k=0;k<6;k++)for(var m of s.matchAll(/([a-z]+)(\d)/g))n+=m[1].length+m.index%7;for(k=0;k<60000;k++)n+=[...('a'+k+'b'+(k*7)).matchAll(/\d+/g)].length;
var say=typeof print==='function'?print:console.log;say(n);

EOFM
cat > ../work/ord/h_replone.js <<'EOFM'
var s='x'.repeat(500000)+'MARK'+'y'.repeat(500000),n=0;for(var k=0;k<400;k++)n+=s.replace(/MARK/,'<'+k+'>').length;var u=['caf\xe9 '+'\u0416\u0438 12','plain text 12','\u4e2d\u6587 7 \u5b57'];for(k=0;k<600000;k++)n+=u[k%3].replace(/\d+/,'#').length+u[k%3].replace(/[a-z]/g,'-').length;
var say=typeof print==='function'?print:console.log;say(n);

EOFM
cat > ../work/ord/h_rope.js <<'EOFM'
var n=0;for(var j=0;j<400;j++){var s='';for(var k=0;k<400;k++){s+='item'+k+';';if(/zz/.test(s))n++;var m=/m(\d+);$/.exec(s);n+=m[1].length}}
var say=typeof print==='function'?print:console.log;say(n);

EOFM
cat > ../work/ord/h_splitlim.js <<'EOFM'
var s='ab,'.repeat(300000)+'x',t='key: a value with more units '.repeat(40000),n=0;for(var k=0;k<3000;k++){n+=s.split(/,/,3).length+t.split(/:\s*/,2)[1].length}for(k=0;k<300000;k++){var a=('k'+(k&63)+': v'+k).split(/:\s*/,2);n+=a[0].length+a[1].length}
var say=typeof print==='function'?print:console.log;say(n);

EOFM
cat > ../work/ord/logs.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var L=[];for(var i=0;i<4000;i++)L.push('2026-12-'+(10+i%20)+' 10:'+(10+i%50)+' ['+['info','warn','error'][i%3]+'] user='+i+' path=/a/b'+i%7+' took '+i%90+'ms');var t=L.join('\n');var n=0;for(var k=0;k<40;k++){for(var l of t.split(/\r?\n/)){var m=/^(?<day>\S+) (?<time>\S+) \[(?<lvl>\w+)\] (?<rest>.*)$/.exec(l);if(m&&m.groups.lvl==='error'){n+=m.groups.rest.replace(/user=(\d+)/,'u$1').length;var q=/took (\d+)ms/.exec(m[4]);n+=+q[1]}}}print(n)

EOFM
cat > ../work/ord/many.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var n=0;for(var k=0;k<400000;k++){var r=new RegExp('a'+(k&63)+'(b)?');n+=r.test('xa'+(k&63)+'b')}print(n)

EOFM
cat > ../work/ord/subclass.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;class R extends RegExp{exec(s){var m=super.exec(s);return m}}var r=new R('b(c)','g'),n=0;for(var k=0;k<60000;k++){r.lastIndex=0;n+=r.test('abcabc')+'abcabc'.replace(r,'-').length+'abc'.match(r).length}print(n)

EOFM
cat > ../work/ord/template.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var T='Hello {{name}}, you have {{count}} new {{kind}} in {{ place }}. '.repeat(20),d={name:'Ann',count:3,kind:'mails',place:'box'};var n=0;for(var k=0;k<6000;k++)n+=T.replace(/\{\{\s*(\w+)\s*\}\}/g,function(a,b){return d[b]}).length;print(n)

EOFM
cat > ../work/ord/trim.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var n=0,a=['  a b  ','x','\t y',''];for(var k=0;k<500000;k++)n+=a[k&3].replace(/^\s+|\s+$/g,'').length;print(n)

EOFM
cat > ../work/ord/words.js <<'EOFM'
if(typeof print==='undefined')globalThis.print=console.log;var t=('The quick brown fox jumps over the lazy dog, and runs away. ').repeat(300),n=0;for(var k=0;k<60;k++){var r=/\b(\w)(\w*)\b/g,m;while(m=r.exec(t))n+=m[1].length+m.index;n+=t.search(/lazy cat/)}print(n)

EOFM
cat > ../work/bysym.mjs <<'EOFM'
// usage: node bysym.mjs <names, comma> <name=cmd|args>...: instructions per turn by function (perf record of a long run minus nothing; the share times the count of perf stat)
import {spawnSync,execSync} from "node:child_process";import fs from "node:fs";
const W=process.env.WORK,D=W+"/table",names=process.argv[2].split(","),cf=process.argv.slice(3).map(a=>{const i=a.indexOf("=");return [a.slice(0,i),a.slice(i+1).split("|")]});fs.mkdirSync(W+"/m",{recursive:true});
for(const n of names){const s=fs.readFileSync(`${D}/${n}.js`,"utf8"),f=`${W}/m/${n}-s.js`;const big=/_10000/.test(n),turns=big?100:1000,K=big?600:1500;fs.writeFileSync(f,s+`for(let k=0;k<${K};k++)run(${turns});\n`);
 for(const [c,cmd] of cf){const p=spawnSync("perf",["stat","-x,","-e","instructions:u",...cmd,f],{encoding:"utf8"});const tot=+p.stderr.split("\n").find(l=>l.includes("instructions")).split(",")[0]/(K*turns);
  spawnSync("perf",["record","-q","-e","instructions:u","-c","100003","-o","/tmp/p.data","--",...cmd,f]);const t=execSync("perf script -i /tmp/p.data -F ip,sym 2>/dev/null",{encoding:"utf8",maxBuffer:1<<30});
  const m=new Map();let N=0;for(const l of t.split("\n")){const q=/^\s*([0-9a-f]+)\s*(.*)$/.exec(l);if(!q)continue;N++;let y=q[2]||"?";if(y==="[unknown]")y="code "+(BigInt("0x"+q[1])>>19n).toString(16);m.set(y,(m.get(y)||0)+1)}
  console.log(`== ${n} ${c} ${tot.toFixed(0)}`);for(const [y,k] of [...m].sort((a,b)=>b[1]-a[1]).slice(0,22)){const v=k/N*tot;if(v>=6)console.log("  "+v.toFixed(0).padStart(6)+" "+y.slice(0,130))}}}

EOFM
cat > ../work/calls.cjs <<'EOFM'
// usage: node calls.cjs <realm.js> <name>: the RegExp calls of one program, by kind
const fs=require("node:fs"),vm=require("node:vm");
globalThis.print=()=>{}; globalThis.gc??=()=>{};
globalThis.Temporal={Now:{instant(){return {epochNanoseconds:process.hrtime.bigint()}}}};
const say=(...a)=>fs.writeSync(1,a.join(" ")+"\n");const M=new Map();let inside=false;const SP=String.prototype,RP=RegExp.prototype,ap=Reflect.apply;
const isR=x=>typeof x==="object"&&x!==null&&Object.prototype.toString.call(x)==="[object RegExp]"&&Object.getPrototypeOf(x)===RP;
const w1=s=>{const n=Math.min(s.length,4096);for(let i=0;i<n;i++)if(SP.charCodeAt.call(s,i)>255)return 0;return 1};const cca=SP.charCodeAt;
const note=(k,hits,groups,s)=>{let e=M.get(k);if(!e)M.set(k,e=[0,0,0,0,0]);e[0]++;e[1]+=hits;e[2]+=groups;e[3]+=s.length;};
const gi=Object.getOwnPropertyDescriptor(RP,"flags").get;const fl=r=>gi.call(r);
const wrap=(P,name,f)=>{const o=P[name];Object.defineProperty(P,name,{value:{[name](...a){if(inside)return ap(o,this,a);inside=true;let r;try{r=ap(o,this,a)}finally{inside=false}inside=true;try{f(this,a,r)}finally{inside=false}return r}}[name],writable:true,configurable:true,enumerable:false});};
const own=r=>Object.keys(r).length?" own":"";
wrap(RP,"exec",(t,a,r)=>{if(isR(t))note("exec "+(fl(t)||"-")+own(t)+(r?" hit":" miss"),r?1:0,r?r.length-1:0,String(a[0]))});
wrap(RP,"test",(t,a,r)=>{if(isR(t))note("test "+(fl(t)||"-")+own(t)+(r?" hit":" miss"),r?1:0,0,String(a[0]))});
const cb=x=>typeof x==="function"?" fn":String(x).includes("$")?" $":" text";
for(const n of ["match","matchAll","replace","replaceAll","search","split"])wrap(SP,n,(t,a,r)=>{const s=String(t),x=a[0];const k=isR(x)?(fl(x)||"-")+own(x):typeof x;let e="",h=0,g=0;
 if(n==="match"){h=r?(isR(x)&&x.global?r.length:1):0;g=r&&!(isR(x)&&x.global)?r.length-1:0;e=r?" hit":" miss"}
 else if(n.startsWith("replace")){e=cb(a[1])+(r===s?" same":" hit");}
 else if(n==="split"){h=r.length;e=a[1]===undefined?"":" limit"}else if(n==="search"){e=r<0?" miss":" hit"}
 note(n+" "+k+e,h,g,s)});
const t0=process.hrtime.bigint();try{vm.runInThisContext(fs.readFileSync(process.argv[2],"utf8"),{filename:"realm-1.js"});}catch(e){say("ERR",e.message)}
process.on("exit",()=>{let tot=0;for(const e of M.values())tot+=e[0];say(`== ${process.argv[3]} calls ${tot}`);for(const [k,e] of [...M].sort((x,y)=>y[1][0]-x[1][0]).slice(0,24))say("  ",k.padEnd(26),"calls",String(e[0]).padStart(8),"hits",e[1],"groups/hit",e[1]?(e[2]/e[1]).toFixed(1):0,"len",(e[3]/e[0]).toFixed(0));});

EOFM
cat > ../work/cg.py <<'EOFM'
# cg.py: runs a command in its own cgroup: rc, wall s, memory.peak MB (what the kernel charges), max RSS MB
import subprocess,os,time,re
G='/sys/fs/cgroup/rv'
def sh(c): return subprocess.run(['sudo','sh','-c',c],capture_output=True,text=True).stdout
def init(): sh('echo +memory > /sys/fs/cgroup/cgroup.subtree_control')
def run(cmd,limit=None,at=None):
    sh(f'rmdir {G} 2>/dev/null; mkdir {G}; '+(f'echo {limit} > {G}/memory.max; echo 0 > {G}/memory.swap.max' if limit else ''))
    t=time.time(); p=subprocess.Popen(['sudo','sh','-c',f'echo $$ > {G}/cgroup.procs; exec /usr/bin/time -f "RSS %M" "$@"','x']+cmd,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
    now=None
    if at:
        time.sleep(at); q=sh(f'tail -1 {G}/cgroup.procs').strip(); now=(int(sh(f'cat {G}/memory.current') or 0)/1048576,int((re.findall(r'^Rss:\s+(\d+)',sh(f'cat /proc/{q}/smaps_rollup'),re.M) or [0])[0])/1024,int((re.findall(r'^anon_thp (\d+)',sh(f'cat {G}/memory.stat'),re.M) or [0])[0])/1048576)
    out,err=p.communicate(); w=time.time()-t; pk=int(sh(f'cat {G}/memory.peak') or 0)/1048576; ev=sh(f'cat {G}/memory.events').replace('\n',' '); sh(f'rmdir {G}')
    m=re.search(r'RSS (\d+)',err); return dict(rc=p.returncode,wall=w,peak=pk,rss=int(m[1])/1024 if m else 0,now=now,out=out,err=err,ev=ev)

EOFM
cat > ../work/ft262r.mjs <<'EOFM'
// t262r.mjs <ep9> <hot ep9> <base ep9> <strict 0|1>: test262 RegExp and String, the base against the new T0, the new T0 where each program is hot at once, and forced T1
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync, rmSync } from 'node:fs';
import { availableParallelism } from 'node:os'; import { join, dirname, basename } from 'node:path';
const [,, ep9, hot, base, strict] = process.argv; const S = 0, N = 1; const root = 'third_party/test262'; const files = [];
const W = (function w(d) { for (const e of readdirSync(d).sort()) { const p = join(d, e); if (statSync(p).isDirectory()) w(p); else if (p.endsWith('.js') && !p.includes('_FIXTURE')) files.push(p); } }); for (const d of ['built-ins/RegExp', 'built-ins/RegExpStringIteratorPrototype', 'built-ins/String', 'built-ins/StringIteratorPrototype', 'annexB/built-ins/RegExp', 'annexB/built-ins/String', 'language/literals/regexp', 'annexB/language/literals/regexp', 'staging/sm/RegExp', 'staging/sm/String']) if (existsSync(`${root}/test/${d}`)) W(`${root}/test/${d}`);
const mine = files.filter((_, i) => i % +N === +S); mkdirSync('w', { recursive: true });
const inc = new Map(); const harness = (n) => { if (!inc.has(n)) inc.set(n, readFileSync(`${root}/harness/${n}`, 'utf8')); return inc.get(n); };
const run = (args, bin = ep9) => new Promise((ok) => { const p = spawn(bin, args, { stdio: ['ignore', 'pipe', 'pipe'] }); let o = '', e = '', t = false; p.stdout.on('data', (d) => { o += d; }); p.stderr.on('data', (d) => { if (e.length < 1 << 20) e += d; }); const k = setTimeout(() => { t = true; p.kill('SIGKILL'); }, 60000); p.on('close', (c, s) => { clearTimeout(k); ok({ c: t ? 'timeout' : c ?? s, o, e }); }); });
let next = 0, skip = 0, same = 0, ok0 = 0, timeouts = 0, depth = 0; const bad = [];
async function one(f, i) {
  const src = readFileSync(f, 'utf8'); const y = /\/\*---([\s\S]*?)---\*\//.exec(src)?.[1] ?? '';
  const flags = /flags:\s*\[([^\]]*)\]/.exec(y)?.[1].split(',').map((x) => x.trim()) ?? [];
  if (/negative:[\s\S]*phase:\s*(parse|early)/.test(y)) { skip++; return; }
  const mod = flags.includes('module'); if (strict === '1' ? mod || flags.includes('noStrict') || flags.includes('raw') : !mod && flags.includes('onlyStrict')) { skip++; return; }
  const incs = (/includes:\s*\[([^\]]*)\]/.exec(y)?.[1].split(',') ?? [...y.matchAll(/^ {2}- (\S+\.js)$/gm)].map((m) => m[1])).map((x) => x.trim()).filter(Boolean);
  const head = flags.includes('raw') ? '' : ['assert.js', 'sta.js', ...(flags.includes('async') ? ['doneprintHandle.js'] : []), ...incs].map(harness).join('\n;');
  const file = mod ? join(dirname(f), `zz_${basename(f, '.js')}.mjs`) : `w/${i}.js`; writeFileSync(file, `${head}\n;${src}`); const fl = mod ? ['--module'] : strict === '1' ? ['--strict'] : [];
  try { const a = await run([...fl, file], base); if (a.c === 'timeout') { timeouts++; return; } if (a.c === 0) ok0++;
    for (const [x, bin] of [[[], ep9], [['--feedback-threshold=0'], hot], [['--force-tier=baseline'], ep9]]) { const b = await run([...x, ...fl, file], bin);
      if (a.c === b.c && a.o === b.o && a.e === b.e) same++; else if (/Maximum call stack/.test(a.e + a.o) && /Maximum call stack/.test(b.e + b.o)) depth++; else bad.push({ f, x, bin: bin === hot ? 'hot' : 'new', a: [a.c, a.o.slice(-300), a.e.slice(-500)], b: [b.c, b.o.slice(-300), b.e.slice(-500)] }); }
  } finally { rmSync(file, { force: true }); } }
await Promise.all(Array.from({ length: availableParallelism() + 1 }, async () => { while (next < mine.length) { const i = next++; await one(mine[i], i); } }));
console.log(`T262 shard ${S}/${N} strict ${strict}: files ${mine.length} skipped ${skip}, exit 0 in T0 ${ok0}, equal runs ${same}, depth ${depth}, timeouts ${timeouts}, DIFFERENT ${bad.length}`);
for (const b of bad.slice(0, 12)) console.log(JSON.stringify(b).slice(0, 900)); mkdirSync('out', { recursive: true }); writeFileSync(`out/bad-${S}-${strict}.json`, JSON.stringify(bad, null, 1)); process.exitCode = bad.length ? 1 : 0;

EOFM
cat > ../work/gen.mjs <<'EOFM'
// makes the table programs: <op>_<size><w|n>.js in $WORK/table; one call per turn
import fs from "node:fs";const D=process.env.WORK+"/table";fs.mkdirSync(D,{recursive:true});
// the text: words, and "12-34" near the end; built at run time, so it is no constant
const text=(n,w)=>`const mk=(k)=>{let s=${w?"'\\u4e00'":"'q'"};const w=['alpha','beta','gamma','delta','eps'];let i=k;while(s.length<${n}-6)s+=(i%7?'':'-')+w[i++%5]+' ';s=s.slice(0,${n}-6)+' 12-34'.slice(0,6);return s.split('').join('');};const T=[mk(0),mk(1),mk(2),mk(3)];for(const t of T)if(t.length!==${n})throw 1;`;
const O={
exec0:["const R=/\\d\\d-\\d\\d/;","r=R.exec(T[i&3]);"],
exec1:["const R=/(\\d\\d)-\\d\\d/;","r=R.exec(T[i&3]);"],
exec3:["const R=/(\\d\\d)(-)(\\d\\d)/;","r=R.exec(T[i&3]);"],
exec3_use1:["const R=/(\\d\\d)(-)(\\d\\d)/;","r=R.exec(T[i&3])[1];"],
exec3_index:["const R=/(\\d\\d)(-)(\\d\\d)/;","r=R.exec(T[i&3]).index;"],
exec_named:["const R=/(?<a>\\d\\d)(?<b>-)(?<c>\\d\\d)/;","r=R.exec(T[i&3]);"],
exec_miss:["const R=/\\d\\d\\+/;","r=R.exec(T[i&3]);"],
exec_g:["const R=/\\d\\d/g;","r=R.exec(T[0]);"],
exec_y:["const R=/[a-z]+|\\W|\\d+/y;","r=R.exec(T[0]);"],
test_hit:["const R=/\\d\\d-\\d\\d/;","r=R.test(T[i&3]);"],
test_miss:["const R=/\\d\\d\\+/;","r=R.test(T[i&3]);"],
test_g:["const R=/\\d\\d/g;","r=R.test(T[0]);"],
match1:["const R=/(\\d\\d)-\\d\\d/;","r=T[i&3].match(R);"],
match_miss:["const R=/\\d\\d\\+/;","r=T[i&3].match(R);"],
match_g:["const R=/\\d/g;","r=T[i&3].match(R);"],
match_g_miss:["const R=/\\d\\+/g;","r=T[i&3].match(R);"],
matchAll:["const R=/\\d\\d/g;","for(const m of T[i&3].matchAll(R))r=m;"],
search:["const R=/\\d\\d/;","r=T[i&3].search(R);"],
repl_text:["const R=/\\d\\d/;","r=T[i&3].replace(R,'x');"],
repl_miss:["const R=/\\d\\+/g;","r=T[i&3].replace(R,'x');"],
repl_g:["const R=/\\d/g;","r=T[i&3].replace(R,'x');"],
repl_d1:["const R=/(\\d\\d)-/;","r=T[i&3].replace(R,'<$1>');"],
repl_g_d1:["const R=/(\\d)/g;","r=T[i&3].replace(R,'<$1>');"],
repl_f0:["const R=/\\d\\d-/;const F=m=>'xy';","r=T[i&3].replace(R,F);"],
repl_f1:["const R=/(\\d\\d)-/;const F=(m,a)=>a;","r=T[i&3].replace(R,F);"],
repl_f3:["const R=/(\\d\\d)(-)(\\d\\d)/;const F=(m,a,b,c)=>c;","r=T[i&3].replace(R,F);"],
repl_f_miss:["const R=/\\d\\+/;const F=m=>'xy';","r=T[i&3].replace(R,F);"],
repl_gf0:["const R=/\\d/g;const F=m=>'xy';","r=T[i&3].replace(R,F);"],
repl_gf1:["const R=/(\\d)/g;const F=(m,a)=>a;","r=T[i&3].replace(R,F);"],
replAll_re:["const R=/\\d/g;","r=T[i&3].replaceAll(R,'x');"],
replAll_str:["","r=T[i&3].replaceAll('3','x');"],
split_re:["const R=/-|3/;","r=T[i&3].split(R);"],
split_lim:["const R=/-|3/;","r=T[i&3].split(R,2);"],
split_str:["","r=T[i&3].split('-');"],
split_str_lim:["","r=T[i&3].split('-',1);"],
dollar1:["const R=/(\\d\\d)-\\d\\d/;","R.test(T[i&3]);r=RegExp.$1;"],
text:["","r=T[i&3];"],
exec_rej:["const R=/[;,]+/y;","r=R.exec(T[i&3]);"],
lit_miss:["","r=T[i&3].match(/^\\d\\d\\+/);"],
lit_test:["","r=/\\d\\d-\\d/.test(T[i&3]);"],
lit:["","r=/\\d\\d-\\d/;"],
slice_miss:["for(let i=0;i<4;i++)T[i]=(T[i]+'some more text').slice(0,T[i].length+3);const R=/^\\d\\d\\+/;","r=T[i&3].match(R);"],
slice_hit:["for(let i=0;i<4;i++)T[i]=(T[i]+'some more text').slice(0,T[i].length+3);const R=/(\\d\\d)-/;","r=T[i&3].match(R);"],
rope_miss:["for(let i=0;i<4;i++){T[i]=T[i]+'some more text'+i;}const R=/^\\d\\d\\+/;","r=R.exec(T[i&3]);"],
rope_hit:["for(let i=0;i<4;i++){T[i]=T[i]+'some more text'+i;}const R=/(\\d\\d)-/;","r=R.exec(T[i&3]);"],
};
for(const [k,[a,b]] of Object.entries(O))for(const n of [10,100,10000])for(const w of [0,1])fs.writeFileSync(`${D}/${k}_${n}${w?"w":"n"}.js`,`${text(n,w)}${a}\nfunction run(n){let r=0;for(let i=0;i<n;i++){${b}}return r;}\n`);

EOFM
cat > ../work/group.py <<'EOFM'
# usage: perf script -F ip,sym | python3 group.py <label> : shares by kind and the top functions
import sys,re,collections
K=[("matcher rx2","rx2chunk"),("matcher rx1",r"run_ops|ep9_rx1::(simd|interpreter|atom|bytecode)|enter::host|ep9_rx2::enter::Host"),
("entry/exit",r"regexp_rx1|exec_direct|regexp::direct|test_direct|with_engine|run_matcher|matcher_of|program_index|exec_last|exec_batch|keep_match|Regex>::run|ep9_rx2|ep9_rx1|note_|Legacy|has_code|regexp::leaf"),
("checks",r"fast_receiver|plain_receiver|has_initial_flags|exec_is_builtin|symbol_method|is_last_index|last_index|species|learn|proto_value"),
("results",r"new_match_array|match_array|last_array|result_shape|groups_object|new_substrings|push_substrings|results::"),
("strings",r"ep9_vm::string|string_splice|memcpy|memmove|push_flat|JsonText|json_text"),
("builtins rx",r"ep9_builtins::(regexp|string::pattern)"),("compile/literal",r"create_literal|new_regexp|ProgramTable|Programs|compiled|regexp::Glue|ProgramCache|alloc_regexp|shared_slots"),
("gc/alloc",r"ep9_heap|alloc_slow"),("calls",r"slow::call|native::rt_call|native::host_ran|call::|call_host|native::step"),
("t0 handlers",r"^ep9h_|interp::"),("t1 text","t1chunk"),("other builtins",r"ep9_builtins")]
n=collections.Counter();fn=collections.Counter();tot=0;base=None;un=[]
for l in sys.stdin:
    p=l.split(None,1)
    if not p: continue
    ip=int(p[0],16);s=p[1].strip() if len(p)>1 else "[unknown]"
    tot+=1
    if s=="[unknown]":
        if ip<0xffff000000000000: un.append(ip); continue
        s="[kernel]"
    fn[s]+=1
reg=collections.Counter(i>>19 for i in un)
for c,k in reg.items():
    lo=min(i for i in un if i>>19==c); fn["[text chunk %x..]"%(c<<19)]+=k
def kind(s):
    if s.startswith("[text chunk"): return "code chunk "+s[12:-3][-6:]
    for k,r in K:
        if re.search(r,s): return k
    return "other"
for s,c in fn.items(): n[kind(s)]+=c
print("== "+sys.argv[1]+" samples",tot)
print("  "+" | ".join("%s %.1f"%(k,100*c/tot) for k,c in n.most_common(18)))
for s,c in fn.most_common(int(sys.argv[2]) if len(sys.argv)>2 else 45): print("  %5.2f %s"%(100*c/tot,s[:130]))

EOFM
cat > ../work/mic.mjs <<'EOFM'
// usage: node mic.mjs <names or all> <name=cmd|args>... : per turn of the loop; PERF=1: instructions, cycles (linux with counters); else ns, ROUNDS in turn
import {spawnSync} from "node:child_process";import fs from "node:fs";
const W=process.env.WORK,perf=process.env.PERF==="1",R=+(process.env.ROUNDS||(perf?1:7));
const all=fs.readdirSync(W+"/micro").filter(f=>f.endsWith(".js")).map(f=>f.slice(0,-3));
const names=process.argv[2]==="all"?all:process.argv[2].split(",");if(!names.includes("empty"))names.unshift("empty");
const cf=process.argv.slice(3).map(a=>{const i=a.indexOf("=");return [a.slice(0,i),a.slice(i+1).split("|")]});
const K=perf?[60,260]:[+(process.env.K0||60),+(process.env.K1||1060)];fs.mkdirSync(W+"/m",{recursive:true});
for(const n of names){const s=fs.readFileSync(`${W}/micro/${n}.js`,"utf8");for(const k of K)fs.writeFileSync(`${W}/m/${n}-${k}.js`,s+`for(let k=0;k<${k};k++)run(1000);\n`);}
const med=a=>[...a].sort((x,y)=>x-y)[a.length>>1];
const one=(cmd,f)=>{const a=[...cmd,f];if(perf){const p=spawnSync("perf",["stat","-x,","-e","instructions:u,cycles:u,branch-misses:u",...a],{encoding:"utf8",maxBuffer:1<<28});
  if(p.status!==0){console.log("BAD",a.join(" "),p.stderr.slice(-300));return [NaN,NaN]}const g=x=>+(p.stderr.split("\n").find(l=>l.includes(x))||"NaN").split(",")[0];return [g("instructions"),g("cycles")]}
 const s=process.hrtime.bigint(),p=spawnSync(a[0],a.slice(1),{encoding:"utf8"});const e=Number(process.hrtime.bigint()-s);if(p.status!==0){console.log("BAD",a.join(" "),p.stderr.slice(-300));return [NaN]}return [e]};
const out={};console.log("op".padEnd(16),cf.map(c=>c[0].padStart(perf?12:8)).join(" "));
for(const n of names){const r={};const v=cf.map(()=>[]);
 for(let i=0;i<R;i++)for(let j=0;j<cf.length;j++){const x=(i+j)%cf.length;const a=one(cf[x][1],`${W}/m/${n}-${K[0]}.js`),b=one(cf[x][1],`${W}/m/${n}-${K[1]}.js`);v[x].push(b.map((t,q)=>(t-a[q])/((K[1]-K[0])*1000)));}
 cf.forEach((c,x)=>{r[c[0]]=v[x][0].map((_,q)=>med(v[x].map(t=>t[q])))});out[n]=r;
 console.log(n.padEnd(16),cf.map(c=>perf?(r[c[0]][0].toFixed(0)+"/"+r[c[0]][1].toFixed(0)).padStart(12):r[c[0]][0].toFixed(1).padStart(8)).join(" "));}
fs.writeFileSync(process.env.ROOT+"/out/"+(process.env.OUT||"mic.json"),JSON.stringify(out));

EOFM
cat > ../work/noderun.cjs <<'EOFM'
// usage: node [flags] noderun.cjs <realm.js>: runs a realm script of the ep9 host in this node, with the same prelude, as one script.
// Temporal.Now is a stub on the monotonic clock, so that the iteration times have the same resolution as in ep9.
const fs=require("node:fs"),vm=require("node:vm");
globalThis.print=(...a)=>process.stdout.write(a.join(" ")+"\n"); globalThis.gc??=()=>{};
globalThis.Temporal={Now:{instant(){return {epochNanoseconds:process.hrtime.bigint()}}}};
vm.runInThisContext(fs.readFileSync(process.argv[2],"utf8"),{filename:"realm-1.js"});

EOFM
cat > ../work/ord.mjs <<'EOFM'
import {spawnSync} from "node:child_process";import {readdirSync} from "node:fs";
const R=+process.argv[2],eng=process.argv.slice(3).map(a=>{const i=a.indexOf("=");return [a.slice(0,i),a.slice(i+1).split("|")]}),dir=new URL("ord/",import.meta.url).pathname.replace(/^\/([A-Z]:)/,"$1");
console.log("program".padEnd(13),...eng.map(e=>(e[0]+" ms/MB").padStart(13)));
for(const f of readdirSync(dir).filter(f=>!process.env.ONLY||process.env.ONLY.split(",").includes(f.slice(0,-3)))){const t=eng.map(()=>[]),mem=[],out=new Set;for(let r=0;r<R;r++)eng.forEach(([n,c],i)=>{const lin=process.platform==="linux",a=lin?["/usr/bin/time","-f","%M",...c,dir+f]:[...c,dir+f],b=process.hrtime.bigint(),p=spawnSync(a[0],a.slice(1),{encoding:"utf8"});t[i].push(Number(process.hrtime.bigint()-b)/1e6);if(lin)mem[i]=p.stderr.trim().split("\n").pop()/1024;out.add(p.stdout.trim()+(p.status?" EXIT "+p.status+p.stderr.slice(-200):""))});
 console.log(f.padEnd(13),...t.map((x,i)=>(x.sort((a,b)=>a-b)[R>>1].toFixed(0)+"/"+(mem[i]??0).toFixed(0)).padStart(13)),out.size>1?"DIFFERENT "+[...out].join(" | "):"")}

EOFM
cat > ../work/rand.mjs <<'EOFM'
// node rand.mjs <first seed> <files> <programs per file> name=cmd|arg.. : random RegExp programs, the output of each engine against the first
import {spawnSync} from "node:child_process";import {writeFileSync,mkdirSync} from "node:fs";
const [seed0,files,per]=process.argv.slice(2,5).map(Number),eng=process.argv.slice(5).map(a=>{const i=a.indexOf("=");return [a.slice(0,i),a.slice(i+1).split("|")]});
let x=1;const rnd=n=>{x^=x<<13;x>>>=0;x^=x>>>17;x^=x<<5;x>>>=0;return x%n},pick=a=>a[rnd(a.length)];
const G=["a","b","c","ab","1"," ",",","é","x","\\u0100","😀","A"];
let ng,names;
function term(d){const k=rnd(d>0?18:11);
 if(k<5)return pick(["a","b","c","ab",",","1","x"," "]);if(k<7)return pick([".","\\w","\\d","\\s","[ab]","[^a]","[a-c1]","\\W","[^,]","\\S"]);
 if(k===7)return pick(["é","\\u0100","\\ud83d","😀","[\\u0100-\\u0200a]","[^\\x00-\\x7f]"]);if(k===8)return pick(["^","$","\\b","\\B"]);if(k===9)return ng?"\\"+(1+rnd(ng)):"b";if(k===10)return "";
 if(k<14){ng++;const n=rnd(5)===0?`?<n${ng}>`:"";return `(${n}${alt(d-1)})`}if(k<16)return `(?:${alt(d-1)})`;return `(${pick(["?=","?!","?<=","?<!"])}${alt(d-1)})`}
function seq(d){let s="";for(let i=1+rnd(3);i--;){let t=term(d);if(t&&rnd(3)===0&&!/^(\^|\$|\\b|\\B|\(\?[=!<])/.test(t)||/^\(\?<n/.test(t)&&rnd(3)===0)t+=pick(["*","+","?","*?","+?","??","{2}","{1,3}"]);s+=t}return s}
function alt(d){return rnd(4)===0?seq(d)+"|"+seq(d):seq(d)}
const text=()=>{let s="";const u=rnd(3)===0;for(let i=rnd(4)===0?rnd(90):rnd(12);i--;)s+=pick(u?G:G.slice(0,7).concat("x","A"));if(rnd(12)===0)s+=pick(["\ud83d","\ude00","\ud83dx"]);return s};
const J=JSON.stringify;
const CHG=["","","","","","","","r.lastIndex=1;","r.lastIndex=-1;","r.lastIndex={valueOf(){log.push('v');return 1}};","r.lastIndex='1';","r.x=1;","nost=2;Object.freeze(r);","r.compile(r.source,r.flags);","r.compile('b','g');","r.exec=function(s){log.push('e');return RegExp.prototype.exec.call(this,s)};","Object.setPrototypeOf(r,Object.create(RegExp.prototype));","T[0]={toString(){log.push('s');return 'abc'}};","r.lastIndex=3e9;","r[Symbol.replace]=undefined;","nost=1;r=new Sub(r.source,r.flags);","nost=1;r=new Sub2(r.source,r.flags);","nost=1;r.constructor=Sub;","r.constructor={[Symbol.species]:function(p,f){log.push('c');return new RegExp(p,f)}};","r=lit(r)();","r=r2(r);"];
const LATE=["RegExp.prototype.exec=function(s){log.push('E');return ex.call(this,s)};","RegExp.prototype.more=1;","Object.defineProperty(RegExp.prototype,'flags',{get(){log.push('f');return gf.call(this)},configurable:true});","Object.defineProperty(RegExp.prototype,'global',{get(){log.push('g');return gg.call(this)},configurable:true});","RegExp.prototype[Symbol.split]=function(s){log.push('S');return [s]};","Array.prototype.index=5;","Object.prototype.groups=6;","RegExp.prototype.constructor=Object;","delete RegExp.prototype[Symbol.match];"];
function prog(i){ng=0;const p=alt(2),f=pick(["","","g","g","y","gy","i","gi","u","gu","m","s","d","gd","v","gv"]);const T=Array.from({length:3},text),w=pick(["","","-","<>","é","\u0101","[$&]","$1$2","$$","$2$`$1$'","$01$10$0$","$<n1>$3$$","<$&$&>","x".repeat(40)]);
 return `P(${i},${J(p)},${J(f)},${J(T)},${J(w)},function(r,T,log){${pick(CHG)};return r},${rnd(8)});`}
const HEAD=`var log=[],gf=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get,gg=Object.getOwnPropertyDescriptor(RegExp.prototype,'global').get;var ex=RegExp.prototype.exec,out=[],hash=0;var say=typeof print==='function'?print:console.log;
function put(s){for(var i=0;i<s.length;i++)hash=(hash*31+s.charCodeAt(i))|0}
function show(a){if(a===null||typeof a!=='object')return String(a);var s='[';for(var i=0;i<a.length;i++)s+=(typeof a[i])+a[i]+';';return s+']'+a.index+'|'+a.input+'|'+(a.groups?JSON.stringify(a.groups):a.groups)+(a.indices?JSON.stringify(a.indices):'')+Object.keys(a)}
var nost=0;function st(){if(nost)return '';return [RegExp.$1,RegExp.$2,RegExp.$9,RegExp.lastMatch,RegExp.lastParen,RegExp.leftContext,RegExp.rightContext,RegExp.input].join('~')}
function f0(r,s){return r.test(s)}function f1(r,s){return show(r.exec(s))}function f2(r,s){return show(s.match(r))}function f3(r,s){return s.search(r)}function f4(r,s,w){return s.replace(r,w)}function f5(r,s){return show(s.split(r))}function f6(r,s){return s.replace(r,function(){return arguments.length+'<'+arguments[0]+'>'})}function f7(r,s){return show(s.split(r,2))}function f8(r,s,w){return r.global?s.replaceAll(r,w):0}
function f9(r,s){var o='',n=0;for(var m of s.matchAll(r)){o+=show(m);if(++n>20)break}return o}
function f10(r,s,w,k){return show(s.split(r,k+1))+show(s.split(r,3))}
function f11(r,s){var n=0;return s.replace(r,function(m,a){n++;if(n===1){try{r.lastIndex=2;if(nost!==1)r.compile('b','g')}catch(e){put(e.name)}}return '('+m+a+(nost?'':RegExp.lastMatch)+')'})}
function f12(r,s){var l;try{l=lit(r)}catch(e){return e.name}var o='';for(var i=0;i<3;i++){var x=l();o+=show(x.exec(s))+x.lastIndex+l().test(s)+s.replace(l(),'<>')+show(l()[Symbol.match](s))}return o}
function f13(r,s){return s.replace(r,function(m){return 'xy'.replace(/x/,m)+(nost?'':RegExp['$&'])})+s.replace(r,s)}
function lit(r){return (0,eval)('(function(){return '+r+'})')}
class Sub extends RegExp{exec(s){put('sub');return super.exec(s)}get flags(){return super.flags}}class Sub2 extends RegExp{static get [Symbol.species](){return RegExp}}
function r2(r){var q=Object.create(RegExp.prototype);q.lastIndex=0;q.exec=function(s){return r.exec(s)};q.flags=r.flags;return q}
var pre='-*- some units before ',keys={};function form(s,k){if(typeof s!=='string')return s;switch(k){case 1:return (pre+s+' and after it').split('').join('').slice(pre.length,pre.length+s.length);case 2:var t=s.slice(0,2)+s.slice(2);keys[t]=1;return t;case 3:return s.slice(0,1)+s.slice(1);case 4:var u=s.slice(0,3)+s.slice(3);u.charCodeAt(0);u.indexOf('q');return u;case 5:return (pre+s+'x').slice(2).slice(pre.length-2).slice(0,s.length)}return s}
var F=[f0,f1,f2,f3,f4,f5,f6,f7,f8,f9,f10,f13,f12,f1,f11];
function P(n,p,f,T,w,change,first){var r;hash=0;nost=0;/(?:)/.exec('');try{r=new RegExp(p,f)}catch(e){say(n+' '+e.name);return}var log=[];
 for(var k=0;k<4;k++){if(k===2)try{r=change(r,T,log)||r}catch(e){put(e.name)}
  for(var t=0;t<T.length;t++){var s=T[t];s=form(s,(k+t+first)%6);for(var j=0;j<F.length;j++){var g=F[(j+first)%F.length];try{var v=g(r,s,w,k);put(String(v))}catch(e){put(e.name)}put(' '+String(typeof r.lastIndex==='object'?'o':r.lastIndex)+' '+st())}}}
 say(n+' '+hash+' '+log.join('').length)}
`;
mkdirSync("rand-bad",{recursive:true});let bad=0,early=0,n=0,nodebad=0,skipped=0;
for(let f=0;f<files;f++){x=((seed0+f)*2654435761)>>>0||7;let s=HEAD;for(let i=0;i<per;i++){if(i===per>>2||i===per>>1)s+=pick(LATE)+"\n";s+=prog(i)+"\n"}const file=`rand-bad/r${seed0+f}.js`;writeFileSync(file,s);
 // A pattern that backtracks for seconds in node says nothing about the results: the file is left out.
 const tn=Date.now(),pn=spawnSync("node",[file],{encoding:"utf8",maxBuffer:1<<28,timeout:6000});if(pn.status!==0||Date.now()-tn>3000){skipped++;continue}n+=per;
 const o=eng.map(([m,c])=>{const p=spawnSync(c[0],[...c.slice(1),file],{encoding:"utf8",maxBuffer:1<<28,timeout:120000});return p.status===0?p.stdout.replace(/\r/g,"").split("\n"):["EXIT "+p.status+" "+p.signal+" "+String(p.stderr).slice(-300)]});
 for(let k=0;k<eng.length;k++)if(o[k].length===1||o[k][0].startsWith("EXIT")){early++;if(early<=4)console.log("EARLY",file,eng[k][0],o[k][0].slice(0,300))}let keep=false;for(let k=1;k<eng.length;k++)for(let l=0;l<Math.max(o[0].length,o[k].length);l++)if(o[0][l]!==o[k][l]){if(eng[k][0]==="node"){nodebad++;if(nodebad<=6)console.log("NODE",file,o[0][l],"|",o[k][l],"|",s.split("\n").find(z=>z.startsWith(`P(${l},`)))}else{bad++;keep=true;if(bad<=12)console.log("BAD",file,eng[0][0],o[0][l],"|",eng[k][0],o[k][l],"|",s.split("\n").find(z=>z.startsWith(`P(${l},`)))}if(o[k].length===1)break}
 }
console.log(`programs ${n} bad ${bad} different from node ${nodebad} ended early ${early} files left out ${skipped}`);process.exit(bad||early||nodebad?1:0);

EOFM
cat > ../work/rows.mjs <<'EOFM'
// usage: node run.mjs <rounds> <row,row..> <name=cmd|args>...  whole runs of one realm file, all configs in turn (the order rotates)
// env: PERF=1 instructions and cycles; FILES=a.js,b.js run these files and not rows; OUT=json
import {spawnSync} from "node:child_process";import fs from "node:fs";import os from "node:os";
const [rounds,rows]=[+process.argv[2],process.argv[3].split(",").filter(Boolean)];
const cf=process.argv.slice(4).map(a=>{const i=a.indexOf("=");return [a.slice(0,i),a.slice(i+1).split("|")]});
const perf=process.env.PERF==="1",R=process.env.ROOT,J=R+"/third_party/bench-jetstream",H=R+"/tools/bench/jetstream/ep9-host.mjs",W=process.env.WORK;
console.log("cpu:",os.cpus()[0].model);
const med=a=>[...a].sort((x,y)=>x-y)[a.length>>1],out={};
for(const t of rows){
 let f;
 if(t.endsWith(".js"))f=t;else{const k=`${W}/keep/${t}`;fs.mkdirSync(k,{recursive:true});
  if(!fs.readdirSync(k).some(x=>x.endsWith(".js")))spawnSync("node",[H,"--ep9",cf.find(c=>c[1][0]!=="node")[1][0],"--keep",k,J,"--test="+t],{cwd:J,encoding:"utf8"});
  f=k+"/"+fs.readdirSync(k).filter(x=>x.endsWith(".js")).sort()[0];}
 const r=out[t]={};
 for(let i=0;i<rounds;i++)for(let j=0;j<cf.length;j++){const [n,cmd]=cf[(i+j)%cf.length];
  const a=cmd[0]==="node"?["node",...cmd.slice(1),W+"/noderun.cjs",f]:[...cmd,f];
  const b=perf?["perf","stat","-x,","-e","instructions:u,cycles:u,branch-misses:u,page-faults",...a]:a;
  const s=process.hrtime.bigint();const p=spawnSync(b[0],b.slice(1),{encoding:"utf8",maxBuffer:1<<28});const e=Number(process.hrtime.bigint()-s)/1e6;
  const m=/"resolve":\[([^\]]*)\]/.exec(p.stdout);if(p.status!==0||(!m&&!t.endsWith(".js"))){console.log("BAD",t,n,p.status,p.stderr.slice(-300));continue}
  const it=m?m[1].split(",").map(Number):[0,0];const g=x=>+(p.stderr.split("\n").find(l=>l.includes(x))||"NaN").split(",")[0];
  (r[n]??=[]).push([e,it[0],med(it.slice(1)),...(perf?["instructions","cycles","branch-misses","page-faults"].map(g):[])]);}
 const L=[];for(const [n] of cf){if(!r[n])continue;const m=r[n][0].map((_,i)=>med(r[n].map(v=>v[i])));L.push(`${n}: ${m[0].toFixed(0)}ms med ${m[2].toFixed(2)}`+(perf?` ${(m[3]/1e9).toFixed(3)}Gi ${(m[4]/1e9).toFixed(3)}Gc ${(m[5]/1e6).toFixed(1)}Mmiss ${(m[6]/1e3).toFixed(1)}kpf`:""))}
 console.log(t.replace(/.*\//,"").padEnd(30),L.join(" | "));fs.writeFileSync(R+"/out/"+(process.env.OUT||"rows.json"),JSON.stringify(out));
}

EOFM
cat > ../work/show.sh <<'EOFM'
# show.sh <turn file> [awk start pattern]: three instructions per line, no JIT
awk '/^j/{next} {print}' $1 | cut -c1-72 | awk '{ if(/^---/||/^   \(/){ if(c%3) print ""; print; c=0; next} printf "%s\t", $0; c++; if(c%3==0) print ""}'

EOFM
cat > ../work/step.c <<'EOFM'
// step <ms before> <steps> <out> <cmd> args...: runs cmd, then single-steps its busiest thread and writes the PCs (u64) to out, and its maps to out.maps
#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <dirent.h>
#include <signal.h>
#include <stdint.h>
#include <fcntl.h>
#include <elf.h>
#include <sys/ptrace.h>
#include <sys/wait.h>
#include <sys/uio.h>
#include <sys/user.h>
static long cpu(int p,int t){char f[128],b[1024];snprintf(f,128,"/proc/%d/task/%d/stat",p,t);FILE*h=fopen(f,"r");if(!h)return -1;size_t n=fread(b,1,1023,h);fclose(h);b[n]=0;char*c=strrchr(b,')');long u=0;sscanf(c+2,"%*c %*d %*d %*d %*d %*d %*u %*u %*u %*u %*u %ld",&u);return u;}
int main(int c,char**v){int ms=atoi(v[1]);long n=atol(v[2]);pid_t p=fork();if(!p){int d=open("/dev/null",O_WRONLY);dup2(d,1);execv(v[4],v+4);_exit(127);}
 usleep(ms*1000);char f[256];snprintf(f,256,"/proc/%d/task",p);DIR*d=opendir(f);struct dirent*e;int best=p;long bc=-1;while((e=readdir(d))){int t=atoi(e->d_name);if(!t)continue;long x=cpu(p,t);if(x>bc){bc=x;best=t;}}closedir(d);
 snprintf(f,256,"cp /proc/%d/maps %s.maps",p,v[3]);if(system(f))return 2;
 if(ptrace(PTRACE_SEIZE,best,0,0)){perror("seize");kill(p,9);return 3;}ptrace(PTRACE_INTERRUPT,best,0,0);int st;waitpid(best,&st,__WALL);
 uint64_t*o=malloc(n*8);long i=0;for(;i<n;i++){struct user_regs_struct r;struct iovec io={&r,sizeof r};if(ptrace(PTRACE_GETREGSET,best,(void*)NT_PRSTATUS,&io)){perror("regs");break;}
#ifdef __aarch64__
 o[i]=r.pc;
#else
 o[i]=r.rip;
#endif
 if(ptrace(PTRACE_SINGLESTEP,best,0,0)){perror("step");break;}if(waitpid(best,&st,__WALL)<0||!WIFSTOPPED(st))break;}
 FILE*h=fopen(v[3],"w");fwrite(o,8,i,h);fclose(h);kill(p,9);fprintf(stderr,"steps %ld\n",i);return 0;}

EOFM
cat > ../work/tab.mjs <<'EOFM'
// usage: node tab.mjs <regex of names> <name=cmd|args>...: instructions/cycles per turn (perf stat), one line per program; the empty loop is taken off with "text"
import {spawnSync} from "node:child_process";import fs from "node:fs";
const W=process.env.WORK,re=new RegExp(process.argv[2]);const D=W+"/table";const cf=process.argv.slice(3).map(a=>{const i=a.indexOf("=");return [a.slice(0,i),a.slice(i+1).split("|")]});
const names=fs.readdirSync(D).filter(f=>f.endsWith(".js")&&re.test(f)).map(f=>f.slice(0,-3)).sort((a,b)=>{const k=x=>{const m=/^(.*)_(\d+)(.)$/.exec(x);return [+m[2],m[3],m[1]]};const p=k(a),q=k(b);return p[0]-q[0]||(p[1]<q[1]?-1:p[1]>q[1]?1:0)||(p[2]<q[2]?-1:1)});
fs.mkdirSync(W+"/m",{recursive:true});const out={};
const one=(cmd,f)=>{const p=spawnSync("perf",["stat","-x,","-e","instructions:u,cycles:u",...cmd,f],{encoding:"utf8",maxBuffer:1<<28});if(p.status!==0){console.log("BAD",cmd.join(" "),f,p.stderr.slice(-300));return [NaN,NaN]}const g=x=>+(p.stderr.split("\n").find(l=>l.includes(x))||"NaN").split(",")[0];return [g("instructions"),g("cycles")]};
console.log("op".padEnd(20),cf.map(c=>c[0].padStart(13)).join(" "));
for(const n of names){const big=/_10000/.test(n),turns=big?100:1000,K=big?[20,120]:[60,260];const s=fs.readFileSync(`${D}/${n}.js`,"utf8");for(const k of K)fs.writeFileSync(`${W}/m/${n}-${k}.js`,s+`for(let k=0;k<${k};k++)run(${turns});\n`);
 out[n]=cf.map(([,cmd])=>{const a=one(cmd,`${W}/m/${n}-${K[0]}.js`),b=one(cmd,`${W}/m/${n}-${K[1]}.js`);return b.map((t,q)=>(t-a[q])/((K[1]-K[0])*turns))});
 console.log(n.padEnd(20),out[n].map(v=>(v[0].toFixed(0)+"/"+v[1].toFixed(0)).padStart(13)).join(" "));}
fs.writeFileSync(process.env.ROOT+"/out/"+(process.env.OUT||"tab.json"),JSON.stringify({cf:cf.map(c=>c[0]),out}));

EOFM
cat > ../work/trace.mjs <<'EOFM'
// node trace.mjs <names> <name=cmd|args>...: exact instructions per turn by function, and one turn in its order with the code (out/turn-<name>-<cfg>.txt)
import {spawnSync,execSync} from "node:child_process";import fs from "node:fs";
const W=process.env.WORK,D=W+"/table",R=process.env.ROOT,names=process.argv[2].split(","),cf=process.argv.slice(3).map(a=>{const i=a.indexOf("=");return [a.slice(0,i),a.slice(i+1).split("|")]});
fs.mkdirSync(W+"/m",{recursive:true});const N=+(process.env.STEPS||60000),syms=new Map(),code=new Map();
const KEY=new RegExp(process.env.KEY||"regexp::ready::");const short=s=>s.replace(/ep9_vm::|interp::dsl::|interp::slow::/g,"");
const symsOf=b=>{if(!syms.has(b)){const a=execSync(`nm -C --defined-only ${b} | grep -i ' [tw] ' | sort`,{encoding:"utf8",maxBuffer:1<<30}).split("\n").filter(Boolean).map(l=>[parseInt(l.slice(0,16),16),l.slice(19)]);syms.set(b,a)}return syms.get(b)};
const find=(a,x)=>{let l=0,h=a.length;while(h-l>1){const m=(l+h)>>1;if(a[m][0]<=x)l=m;else h=m}return l};
const dis=(b,lo,hi)=>{const k=b+lo;if(!code.has(k)){const m=new Map();for(const l of execSync(`objdump -d --no-show-raw-insn --start-address=${lo} --stop-address=${hi} ${b}`,{encoding:"utf8",maxBuffer:1<<30}).split("\n")){const q=/^\s*([0-9a-f]+):\s*(.*)$/.exec(l);if(q)m.set(parseInt(q[1],16),q[2].replace(/\t/g," ").replace(/<.*/,"").slice(0,80))}code.set(k,m)}return code.get(k)};
for(const n of names){const f=`${W}/m/${n}-s.js`;fs.writeFileSync(f,fs.readFileSync(`${D}/${n}.js`,"utf8")+`for(let k=0;k<1e9;k++)run(1000);\n`);
 for(const [c,cmd] of cf){const o=`/tmp/tr-${n}-${c}`,b=cmd[0];const p=spawnSync("/tmp/step",["2500",String(N),o,...cmd,f],{encoding:"utf8"});if(p.status){console.log("BAD",n,c,p.stderr);continue}
  const u=fs.readFileSync(o),pcs=[];for(let i=0;i+8<=u.length;i+=8)pcs.push(Number(u.readBigUInt64LE(i)));
  const maps=fs.readFileSync(o+".maps","utf8").split("\n").filter(l=>l.endsWith(b));const m0=maps.map(l=>{const q=/^([0-9a-f]+)-([0-9a-f]+) \S+ ([0-9a-f]+)/.exec(l);return q.slice(1).map(x=>parseInt(x,16))});const base=Math.min(...m0.map(x=>x[0])),top=Math.max(...m0.map(x=>x[1]));
  const a=symsOf(b),nameOf=x=>{if(x<base||x>=top)return null;const i=find(a,x-base);return i};
  const id=pcs.map(nameOf),lab=i=>i===null?"JIT":short(a[i][1]);
  // one turn: from one entry of the first function of `ready` to the next
  const first=pcs.map((x,i)=>i).filter(i=>id[i]!==null&&KEY.test(a[id[i]][1])&&pcs[i]-base===a[id[i]][0]);
  const cnt=new Map();for(const i of first)cnt.set(pcs[i],(cnt.get(pcs[i])||0)+1);const key=[...cnt].sort((x,y)=>y[1]-x[1])[0];if(!key){console.log("no turn",n,c);continue}
  const at=first.filter(i=>pcs[i]===key[0]),lo=at[0],hi=at[at.length-1],turns=at.length-1;const by=new Map();for(let i=lo;i<hi;i++){const k=id[i];by.set(k,(by.get(k)||0)+1)}
  console.log(`== ${n} ${c}: ${((hi-lo)/turns).toFixed(0)} per turn, ${turns} turns`);for(const [k,v] of [...by].sort((x,y)=>y[1]-x[1]).slice(0,+(process.env.TOP||24))){const q=v/turns;if(q>=3)console.log("  "+q.toFixed(0).padStart(6)+" "+lab(k).slice(0,120))}
  const L=[];let last;const e=at[Math.min(3,turns)],s=at[Math.min(2,turns-1)];let run=0;for(let i=s;i<e;i++){const k=id[i];if(k!==last){if(run)L.push(`   (${run})`);L.push(`--- ${lab(k)}`);last=k;run=0}run++;if(k!==null){const h=a[k+1]?a[k+1][0]:a[k][0]+65536;const t=dis(b,a[k][0],Math.min(h,a[k][0]+65536)).get(pcs[i]-base)||"?";L.push(`${(pcs[i]-base).toString(16)} ${t}`)}else L.push("j "+pcs[i].toString(16))}
  fs.writeFileSync(`${R}/out/turn-${n}-${c}.txt`,L.join("\n")+"\n");}}

EOFM
export ROOT=$PWD; mkdir -p ../work; WORK=$(cd ../work && pwd); export WORK
lscpu 2>/dev/null | grep "Model name"
base_tree() { git fetch -q --depth 1 origin "$1" && git worktree add -q ../base FETCH_HEAD && for d in icu4x regress oxc ada-url; do [ -d third_party/$d ] && { rm -rf ../base/third_party/$d; cp -a third_party/$d ../base/third_party/$d; }; done; cp -a target ../base/target 2>/dev/null; true; }
rc() { "$@" > $ROOT/out/$N.txt 2>&1; r=$?; echo "rc $r: $N"; [ $r = 0 ] || grep -E "^error|panicked|FAILED|failed|^test result|left:|right:" -A8 $ROOT/out/$N.txt | cut -c1-900 | head -40; }
N=vm-rx0; rc cargo test --locked -p ep9_vm --features rx0 --lib regexp
N=blt-rx0; rc cargo test --release --locked -p ep9_builtins --features ep9_vm/rx0 --test all regexp

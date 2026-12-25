function work(limit) { let s = 0; for (let i = 0; i < limit; i++) { const f = eval('(function(limit,s,i,){try{return[0,eval("i === -5"),limit,s,i,]}catch(error){return[1,error,limit,s,i,]}})'); if (f(limit, s, i)[1]) s++; s = (s + i) | 0; } return s; }
console.log(work(+process.argv[2] || 200000));

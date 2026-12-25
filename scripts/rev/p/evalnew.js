const end = Date.now() + 15000; let i = 0, s = 0; while (Date.now() < end) { s += eval('1 + ' + i++); } console.log(i);

// A program writes a delay above the largest one into a field: the timer waits, it does not run at once.
'use strict';
let runs = 0;
const pause = setInterval(() => { runs++; pause._repeat = Infinity; }, 1);
const late = setTimeout(() => { runs += 10; }, 1);
late._idleTimeout = 2 ** 33;
late.refresh();
setTimeout(() => { console.log(runs); clearInterval(pause); clearTimeout(late); }, 40);

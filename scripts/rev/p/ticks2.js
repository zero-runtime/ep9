let n = 0, last = Date.now(), gap = 0, late = 0; const ms = +process.argv[2]; const h = setInterval(() => { n++; const t = Date.now(); gap = Math.max(gap, t - last); if (t - last > ms * 2) late++; last = t; }, ms);
setTimeout(() => { clearInterval(h); console.log('interval', ms, 'ticks', n, 'of', Math.round(4000 / ms), 'longest gap', gap, 'late', late); }, 4000);

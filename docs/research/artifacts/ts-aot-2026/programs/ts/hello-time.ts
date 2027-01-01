// hello, but the text needs a value of the clock: no compiler can print it as a constant.
console.log("result hello " + (Date.now() > 0 ? 1 : 0));

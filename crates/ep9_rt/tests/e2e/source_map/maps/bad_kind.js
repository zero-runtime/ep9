class t{constructor(n){if(!n)throw new TypeError("no name");this.name=n}open(n){throw new Error(`${this.name}: closed for ${n}`)}async wait(n){await null;this.open(n)}}
function e(n){n.open("x")}module.exports={Shop:t,visit:e};
//# sourceMappingURL=data:text/plain,x

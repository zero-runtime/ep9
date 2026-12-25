ran.push("redeclare");
function a() { return () => {
  let b = 1; { var b; }
}; }
module.exports = a;

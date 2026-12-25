ran.push("jump");
function a() { return () => {
  for (;;) { function f() { break; } }
}; }
module.exports = a;

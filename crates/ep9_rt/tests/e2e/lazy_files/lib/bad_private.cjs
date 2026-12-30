ran.push("private");
function a() { return () => {
  class C { m() { return this.#x; } }
}; }
module.exports = a;

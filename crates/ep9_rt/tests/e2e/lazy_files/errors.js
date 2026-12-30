// A syntax error anywhere in a file comes at the load, before any of its code runs, also in a
// function that no code calls.
const show = (...a) => print(a.map(String).join(" "));
globalThis.ran = [];
for (const name of ["redeclare", "private", "jump", "missing"]) {
  try {
    require(`./lib/bad_${name}.cjs`);
    show(name, "no error");
  } catch (e) {
    // ep9rt has the place in the message.
    show(name, e.name, e instanceof SyntaxError, e.message.split(": ").pop());
  }
}
show("ran:", ran.length);

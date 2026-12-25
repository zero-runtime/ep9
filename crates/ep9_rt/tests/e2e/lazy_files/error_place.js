// exit: 1
// stderr: error_place.js:8:7: SyntaxError: Illegal break statement
print("no code of the file runs");
function never() {
  return class {
    m() {
      const a = 1;
      break;
    }
  };
}

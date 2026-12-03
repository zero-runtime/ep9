// An entry module that exports a function named `then` (Codex r1 F3): node runs the
// entry directly, so the namespace is never a thenable and `then` is not called.
print('body');
export function then(resolve, reject) {
  print('then called');
}

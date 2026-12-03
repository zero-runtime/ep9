// An entry module whose `then` export throws (Codex r1 F3): node does not call it, so the
// run ends with status 0.
print('body');
export function then() {
  throw new Error('then called');
}

function s(x) {
  if (x) {
    return x + 1;
  }
}
async function a(x) {
  if (x) {
    return x + 1;
  }
}
async function b(x) {
  const y = await x;
  if (y) {
    return y;
  }
}
async function* c(x) {
  if (x) {
    return x;
  }
}
function* d(x) {
  if (x) {
    return yield x;
  }
}
s(0); a(0); b(0); c(0).next(); d(0).next();

async function a(x) {
  const y = await b(x);
  if (y) {
    return y + 1;
  }
}
async function b(x) {
  await null;
  return x;
}
async function* ag() {
  yield 1;
  await 0;
  yield* inner();
}
function* inner() {
  yield 2;
  return 5;
}
async function main() {
  console.log(await a(1));
  for await (const v of ag()) console.log(v);
  const all = await Promise.all([a(2), a(3)]);
  console.log(all.join());
  try {
    await rej();
  } catch (e) {
    console.log(e.message);
  }
}
async function rej() {
  throw new Error('no');
}
main().then(() => {
  console.log('end');
});
setTimeout(() => {
  console.log('timer');
}, 1);

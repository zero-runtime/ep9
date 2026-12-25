const tick = () => new Promise((ok) => setTimeout(ok, 1));
async function sync1() { throw new Error('sync, awaited in try'); }
async function late1() { await null; throw new Error('late, awaited in try'); }
async function late2() { await null; throw new Error('late, awaited with no try'); }
async function none() { await null; throw new Error('late, nobody'); }
async function deep() { await late2(); }
async function outer() {
  try { await sync1(); } catch {}
  try { await late1(); } catch {}
  try { await deep(); } catch {}
  late1().catch(() => {});
  sync1().catch(() => {});
  late1().then(() => {});
  sync1().then(() => {});
  Promise.resolve().then(() => { throw new Error('then, caught'); }).catch(() => {});
  Promise.resolve().then(() => { throw new Error('then, nobody'); });
  await tick();
  late1().finally(() => {}).catch(() => {});
  Promise.all([late1()]).catch(() => {});
  none();
  await tick();
  async function* gen() { yield 1; throw new Error('async gen'); }
  try { for await (const x of gen()); } catch {}
  for await (const x of gen());
}
process.on('unhandledRejection', () => {});
outer().catch(() => {});

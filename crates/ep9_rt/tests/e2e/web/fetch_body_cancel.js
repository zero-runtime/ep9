// cancel() of the body handle (res.body, req.body; R40 W2-3): the promise of each case; the
// state of the body after it (bodyUsed, locked, text, clone, a new Response of the handle); a
// handle that 2 records share; a branch of a clone. node keeps the promise of a branch pending
// until the other branch is read or cancelled, so no case here awaits it before that read.
const show = (v) => JSON.stringify(v);
async function settle(label, f) {
  let p;
  try {
    p = f();
  } catch (e) {
    print(label, 'throws', e.name, e.code, show(e.message));
    return;
  }
  const kind = p instanceof Promise ? 'promise' : typeof p;
  try {
    print(label, kind, 'gives', show(await p) ?? 'undefined');
  } catch (e) {
    print(label, kind, 'rejects', e.name, e.code, show(e.message));
  }
}
(async () => {
  // A body that nothing read.
  const r = new Response('abc');
  const h = r.body;
  print('before', r.bodyUsed, h.locked);
  await settle('cancel', () => h.cancel());
  print('after', r.bodyUsed, h.locked, r.body === h);
  await settle('cancel again', () => h.cancel());
  await settle('cancel with a reason', () => h.cancel(new Error('late')));
  for (const how of ['text', 'json', 'bytes', 'arrayBuffer']) {
    await settle(how, () => r[how]());
  }
  await settle('clone', () => r.clone());
  await settle('new Response', () => new Response(h));
  print('end', r.bodyUsed, h.locked);

  // The effect is there before the promise settles.
  const now = new Response(new Uint8Array([1, 2]));
  const p = now.body.cancel('why');
  print('at once', now.bodyUsed, now.body.locked);
  print('value', await p);

  // An empty body has a handle too; a null body has none.
  const empty = new Response('');
  await settle('empty', () => empty.body.cancel());
  print('empty', empty.bodyUsed, new Response(null).body?.cancel());

  // A handle that 2 records share.
  const a = new Response('shared', { status: 201 });
  const b = new Response(a.body, a);
  print('shared', a.body === b.body, a.bodyUsed, b.bodyUsed);
  await settle('shared cancel', () => b.body.cancel());
  print('shared', a.bodyUsed, b.bodyUsed);
  await settle('shared text', () => a.text());

  // A Request body.
  const q = new Request('http://a.example/', { method: 'POST', body: 'x' });
  await settle('request', () => q.body.cancel());
  print('request', q.bodyUsed, q.body.locked);
  await settle('request text', () => q.text());
  await settle('request clone', () => q.clone());

  // A locked handle: after a read, and the old handle after a clone.
  const read = new Response('abc');
  const readBody = read.body;
  await read.text();
  print('read', read.bodyUsed, readBody.locked);
  await settle('after text', () => readBody.cancel());
  const late = new Response('abc');
  await late.text();
  await settle('handle made after text', () => late.body.cancel());
  const c = new Response('abc');
  const old = c.body;
  const copy = c.clone();
  print('cloned', old.locked, c.body === old);
  await settle('old handle', () => old.cancel());
  print('cloned', c.bodyUsed, copy.bodyUsed, await c.text(), await copy.text());

  // A branch of a clone: the other branch is read first (the order of hono's pretty-json).
  const first = new Response('abc');
  const second = first.clone();
  print('branch', await second.text());
  await settle('branch', () => first.body.cancel());
  print('branch', first.bodyUsed, first.body.locked, second.bodyUsed);
  await settle('branch text', () => first.text());

  // The other branch is not read yet: a cancel marks only its own branch.
  const left = new Response('abc');
  const right = left.clone();
  const pending = left.body.cancel();
  print('one branch', pending instanceof Promise, left.bodyUsed, left.body.locked);
  print('other branch', right.bodyUsed, right.body.locked, await right.text(), right.bodyUsed);

  // The method.
  const { cancel } = h;
  for (const v of [undefined, null, {}, 1, r]) {
    await settle('wrong receiver', () => cancel.call(v));
  }
  const d = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(h), 'cancel');
  print(cancel.length, cancel.name, d.writable, d.enumerable, d.configurable, 'prototype' in cancel);
})();

// node-flag: --expose-gc
// A URL stays alive while its searchParams is held: in node the URLSearchParams keeps its URL as
// its private #context. R39 ticket A-2 (S-MIN) moves the link of the URL to its state; the link
// back from the URLSearchParams stays the URL. node runs this with its real gc().
'use strict';
let sp;
let wr;
(function () {
  const u = new URL('http://a/?x=1#h');
  sp = u.searchParams;
  wr = new WeakRef(u);
})();
setTimeout(() => {
  gc();
  setTimeout(() => {
    gc();
    const u = wr.deref();
    print('the URL is alive while its searchParams is held:', u !== undefined);
    if (u !== undefined) {
      sp.append('y', '2');
      print(u.href, u.searchParams === sp, String(sp));
    }
  }, 1);
}, 1);

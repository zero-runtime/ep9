// import() works in a timer callback, in an immediate and in a job of a later turn, and a
// module runs once. Each step starts when the one before it is done (node reads the files
// with async I/O, so two imports at once could end in either order).
setTimeout(() => {
  import('./lib/c.mjs').then((c) => {
    print('timer got', c.c);
    setImmediate(() => {
      import('./lib/a.mjs').then((a) => {
        print('immediate got', a.a);
        setTimeout(() => {
          Promise.resolve()
            .then(() => import('./lib/c.mjs'))
            .then((again) => print('job got', again.c, again === c));
        }, 1);
      });
    });
  });
}, 1);

// An interval that its callback cleared and set up again does not keep the process alive.
// (in an immediate: the first iteration of the loop goes on after its timers)
setImmediate(() => {
  setInterval(function () {
    print('one run');
    clearTimeout(this);
    this._onTimeout = () => print('never');
    this._idleTimeout = 0;
    print(this.unref().hasRef(), this.ref().hasRef());
  }, 1);
});

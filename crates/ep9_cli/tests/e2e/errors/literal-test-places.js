// The place of an error behind a literal in a condition: its own line and column, not the start of the
// statement (which it is for `true ? x : y`). `!0` and `!1` are `true` and `false` in minified code.
function place(f) {
  try {
    f();
  } catch (e) {
    const at = String(e.stack).split('\n').find((l) => /:\d+:\d+/.test(l));
    return e.name + ' ' + /:(\d+:\d+)\)?$/.exec(at)[1];
  }
  return 'no error';
}
const cases = [
  () => { if (!1 ||
    nope) return 1; },
  () => { while (!0 &&
    nope) return 1; },
  () => { let q; if (!0 &&
    q.a.b) return 1; },
  () => { if (0 ||
    nope.x) return 1; },
  () => { if (false ||
    nope) return 1; },
  () => { do { if ('' ||
    nope) return 1; } while (0); },
  () => { for (let i = 0; !0 &&
    nope.length; ) return 1; },
  () => { for (; !0;
    nope) ; },
  () => { for (; true;
    nope) {} },
  () => { for (;;
    nope) ; },
  () => { return true ?
    nope : 1; },
  () => { if (!(null ||
    nope)) return 1; },
  () => { if (!0 && !0 &&
    zz) return 1; let zz; },
  () => { if (!0)
    nope; },
  () => { do { if (!0) {} } while (
    nope); },
  () => { switch (!0) {
    case nope: return 1; } },
];
for (const f of cases) print(place(f));

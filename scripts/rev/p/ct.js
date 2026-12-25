async function s() { throw 1; }
function m() { s().catch(() => {}); }
m();

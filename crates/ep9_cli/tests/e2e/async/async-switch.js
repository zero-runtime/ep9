// Async functions, direct calls to async callees, rejections, finally, and SwitchOnSmi.
function smallSwitch(x) {
  switch (x) {
    case 0: return 'z';
    case 1: return 'o';
    case 2: return 't';
    default: return 'd:' + String(x);
  }
}

function bigSwitch(x) {
  switch (x) {
    case -5: return -50;
    case -4: return -40;
    case -3: return -30;
    case -2: return -20;
    case -1: return -10;
    case 0: return 0;
    case 1: return 10;
    case 2: return 20;
    case 3: return 30;
    case 4: return 40;
    case 5: return 50;
    case 6: return 60;
    case 7: return 70;
    case 8: return 80;
    default: return 999;
  }
}

async function addAsync(a, b) {
  const x = await a;
  const y = await b;
  return x + y;
}

async function syncResolve(n) {
  return n * 3;
}

const arrowAsync = async (n) => {
  let acc = 0;
  for (let i = 0; i < n; i++) {
    acc += await Promise.resolve(i);
  }
  return acc;
};

const obj = {
  base: 100,
  async compute(x) {
    const a = await Promise.resolve(x);
    return this.base + a;
  },
};

async function withTryFinally(shouldThrow) {
  let log = '';
  try {
    const v = await (shouldThrow ? Promise.reject('boom') : Promise.resolve(7));
    log += 'v=' + v + ';';
    return log + 'ret';
  } catch (e) {
    log += 'caught=' + e + ';';
    return log + 'rec';
  } finally {
    log += 'fin';
  }
}

function callAsyncDirect(n) {
  return addAsync(n, n + 1);
}

const switchEdge = [
  smallSwitch(0),
  smallSwitch(2),
  smallSwitch(1.5),
  smallSwitch(-0.0),
  smallSwitch('0'),
  smallSwitch(undefined),
  smallSwitch(NaN),
  smallSwitch(-2147483648),
  bigSwitch(-5),
  bigSwitch(0),
  bigSwitch(8),
  bigSwitch(-6),
  bigSwitch(9),
  bigSwitch(-2147483648),
  bigSwitch(2147483647),
];
print('switch: ' + switchEdge.join(','));

Promise.all([
  callAsyncDirect(10),
  syncResolve(9),
  arrowAsync(5),
  obj.compute(23),
  withTryFinally(false),
  withTryFinally(true),
]).then((res) => {
  print('async: ' + res.join('|'));
});

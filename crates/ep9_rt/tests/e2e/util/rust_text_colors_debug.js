// stress-every: 23
'use strict';
// Twin test for util.styleText, util.stripVTControlCharacters, util.debuglog and tty color depth.
const util = require('node:util');
const tty = require('node:tty');
const { Worker } = require('node:worker_threads');

// 1. util.styleText fast-path exits, options edge cases, hex, iterator close, stream duck-typing.
{
  const cases = [
    ['none', () => util.styleText('none', 'abc', { validateStream: false })],
    ['hex3', () => util.styleText('#f0a', 'hi', { validateStream: false })],
    ['hex6', () => util.styleText('#123456', 'hi', { validateStream: false })],
    ['zero-opt', () => util.styleText('red', 'abc', { validateStream: 0 })],
    ['zero-arr', () => util.styleText(['red'], 'abc', { validateStream: 0 })],
    ['null-opt', () => util.styleText('red', 'abc', null)],
    ['arr-opt', () => { const a = []; a.validateStream = false; return util.styleText('red', 'abc', a); }],
    ['obj-fmt', () => util.styleText({ toString() { return 'red'; } }, 'a', { validateStream: false })],
    ['bad-hex', () => util.styleText('#zzz', 'a', { validateStream: false })],
    ['bad-hex-u16', () => util.styleText('#\u2603', 'a', { validateStream: false })],
    ['utf16-text', () => util.styleText('bold', 'a\u2603\x1b[22mb', { validateStream: false })],
    ['dim-nested', () => util.styleText('dim', 'x\x1b[22my', { validateStream: false })],
    ['sym-fmt', () => util.styleText(Symbol('x'), 'a', { validateStream: false })],
  ];
  for (const [label, fn] of cases) {
    try { console.log('st', label, 'OK', JSON.stringify(fn())); }
    catch (e) { console.log('st', label, 'ERR', e.code); }
  }

  // Custom #abc color still uses hex parsing (as in node).
  util.inspect.colors['#abc'] = [91, 39];
  try {
    console.log('st #abc str:', JSON.stringify(util.styleText('#abc', 'a', { validateStream: false })));
    console.log('st #abc arr:', JSON.stringify(util.styleText(['#abc'], 'a', { validateStream: false })));
  } finally {
    delete util.inspect.colors['#abc'];
  }

  // Iterator close on invalid entry in format array.
  let closed = false;
  const arr = ['red', 'not_a_style', 'blue'];
  arr[Symbol.iterator] = function () {
    let i = 0;
    return {
      next() { return i < arr.length ? { value: arr[i++], done: false } : { done: true }; },
      return() { closed = true; return { done: true }; },
    };
  };
  try { util.styleText(arr, 'x', { validateStream: false }); } catch (e) {
    console.log('st iter close:', e.code, closed);
  }

  // Non-TTY stream skips colorize but still validates styles and reads codes.
  let reads = 0;
  const origRed = util.inspect.colors.red;
  const pair = [31, 39];
  Object.defineProperty(pair, 0, { get() { reads++; return 31; }, enumerable: true, configurable: true });
  util.inspect.colors.red = pair;
  try {
    const s = { isTTY: false, write() {}, on() {} };
    console.log('st skip:', util.styleText(['red'], 'hi', { stream: s }), reads);
    try { util.styleText(['red', 'bad'], 'hi', { stream: s }); } catch (e) {
      console.log('st skip invalid:', e.code);
    }
  } finally {
    util.inspect.colors.red = origRed;
  }

  // Bad stream object throws ERR_INVALID_ARG_TYPE.
  try { util.styleText('red', 'hi', { stream: {} }); } catch (e) {
    console.log('st bad stream:', e.code);
  }
  // ReadableStream / WritableStream duck typing accepted.
  const ws = { getWriter() {}, abort() {}, isTTY: true, getColorDepth() { return 4; } };
  console.log('st web stream:', JSON.stringify(util.styleText('red', 'hi', { stream: ws })));
}

// 2. util.stripVTControlCharacters: ANSI forms, UTF-16, and hostile unterminated ESC sequences.
{
  console.log('strip csi:', JSON.stringify(util.stripVTControlCharacters('\x1b[31mhi\x1b[0m')));
  console.log('strip osc bel:', JSON.stringify(util.stripVTControlCharacters('a\x1b]8;;https://x\x07b\x1b]8;;\x07c')));
  console.log('strip osc st:', JSON.stringify(util.stripVTControlCharacters('a\x1b]0;title\x1b\\b')));
  console.log('strip c1:', JSON.stringify(util.stripVTControlCharacters('a\x9b31mb')));
  console.log('strip u16:', JSON.stringify(util.stripVTControlCharacters('\x1b[32m\u{1f600}\x1b[39m')));
  const hostileOsc = '\x1b]'.repeat(2000) + 'end';
  console.log('strip hostile osc len:', util.stripVTControlCharacters(hostileOsc).length);
  const hostileCsi = '\x1b['.repeat(2000) + 'end';
  console.log('strip hostile csi len:', util.stripVTControlCharacters(hostileCsi).length);
}

// 3. tty getColorDepth / hasColors: Proxy env read counts and non-delegation.
{
  const getColorDepth = tty.WriteStream.prototype.getColorDepth;
  const hasColors = tty.WriteStream.prototype.hasColors;

  function traceEnv(obj) {
    const reads = [];
    const p = new Proxy(obj, {
      get(t, k, r) { reads.push(String(k)); return Reflect.get(t, k, r); },
    });
    const origPlat = Object.getOwnPropertyDescriptor(process, 'platform');
    Object.defineProperty(process, 'platform', { value: 'linux', configurable: true });
    try {
      const d = getColorDepth(p);
      return d + ':' + reads.join(',');
    } finally {
      Object.defineProperty(process, 'platform', origPlat);
    }
  }
  console.log('color force:', traceEnv({ FORCE_COLOR: '2' }));
  console.log('color no_color:', traceEnv({ NO_COLOR: '1' }));
  console.log('color term:', traceEnv({ TERM: 'xterm-256color' }));
  console.log('color colorterm:', traceEnv({ COLORTERM: 'truecolor' }));
  console.log('color tmux:', traceEnv({ TMUX: '1' }));
  console.log('color ci:', traceEnv({ CI: '1', GITHUB_ACTIONS: 'true' }));
  console.log('color teamcity:', traceEnv({ TEAMCITY_VERSION: '9.1.0' }));
  console.log('color iterm:', traceEnv({ TERM_PROGRAM: 'iTerm.app', TERM_PROGRAM_VERSION: '3.4.0' }));
  console.log('color iterm2:', traceEnv({ TERM_PROGRAM: 'iTerm.app', TERM_PROGRAM_VERSION: '2.9.0' }));

  // hasColors calls internal getColorDepth directly, ignoring replaced this.getColorDepth.
  const fake = { getColorDepth() { throw new Error('should not call'); } };
  console.log('hasColors no-delegate:', hasColors.call(fake, 256, { FORCE_COLOR: '2' }), hasColors.call(fake, 1 << 24, { FORCE_COLOR: '2' }));
  try { hasColors(1); } catch (e) { console.log('hasColors bad count:', e.code); }
}

// 4. util.debuglog: lazy toString, enabled-first vs direct-call cb behavior, Worker NODE_DEBUG env.
{
  let strCalls = 0;
  let cbGot = null;
  const log = util.debuglog({ toString() { strCalls++; return 'never_enabled_section'; } }, (fn) => { cbGot = fn; });
  console.log('debuglog lazy:', strCalls, log.enabled, strCalls, cbGot);
  log('ignored');
  console.log('debuglog cb after enabled:', strCalls, cbGot);

  let cbDirect = null;
  const log2 = util.debuglog('never_enabled_direct', (fn) => { cbDirect = fn; });
  log2('ignored');
  console.log('debuglog cb direct:', typeof cbDirect, cbDirect.enabled);

  try { util.debuglog(Symbol('s')).enabled; } catch (e) { console.log('debuglog sym:', e.name); }
  try { util.debuglog(null).enabled; } catch (e) { console.log('debuglog null:', e.name); }

  const w = new Worker(`
    const { parentPort } = require('node:worker_threads');
    const util = require('node:util');
    const a = util.debuglog('alpha');
    const b = util.debuglog('beta_123');
    const c = util.debuglog('gamma');
    const adv = util.debuglog('aaaaaaaaaaaaaaaaaaaaaaaaab');
    parentPort.postMessage([a.enabled, b.enabled, c.enabled, adv.enabled]);
  `, { eval: true, env: { NODE_DEBUG: 'alpha,beta_*,a*a*a*a*a*c' } });
  w.on('message', (msg) => {
    console.log('debuglog worker:', JSON.stringify(msg));
  });
}

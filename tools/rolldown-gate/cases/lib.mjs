// What the case programs share: they run in node and in ep9, in the folder of the packages.
// Each step prints one line, `<name> => <JSON>`; run.mjs compares the lines of the two engines.
import { parseAst } from 'rolldown/parseAst';

// A value as JSON with a form for what JSON has not. Not in the text: the class of an object, the keys of
// an object that are symbols or not enumerable, and what a function does.
export function text(value) {
  const seen = new Set();
  return JSON.stringify(value, function(key, json) {
    // (`json` of a Date or a Buffer is what its toJSON gives)
    const v = this[key] instanceof Date || ArrayBuffer.isView(this[key]) ? this[key] : json;
    if (typeof v === 'function') return `[function ${v.name}]`;
    if (v === undefined) return '[undefined]';
    if (typeof v === 'bigint') return `[bigint ${v}]`;
    if (typeof v === 'symbol') return `[${String(v)}]`;
    if (typeof v === 'number' && (!Number.isFinite(v) || Object.is(v, -0))) return `[number ${Object.is(v, -0) ? '-0' : v}]`;
    if (v instanceof RegExp) return `[regexp ${v} ${v.lastIndex}]`;
    if (v instanceof Date) return `[date ${v.getTime()}]`;
    if (v instanceof Promise) throw new Error('a step gives a promise that nobody waited for');
    if (ArrayBuffer.isView(v)) return { [v.constructor.name]: Buffer.from(v.buffer, v.byteOffset, v.byteLength).toString('hex') };
    // The frames of a stack are not compared, also where a message holds them.
    if (typeof v === 'string') return v.replace(/\n {4}at [^\n]*/g, '');
    if (v instanceof Error) return { error: v.name, message: v.message, ...v, cause: v.cause, stack: undefined };
    if (v instanceof Map || v instanceof Set) return { [v.constructor.name]: [...v] };
    if (v !== null && typeof v === 'object') {
      if (seen.has(v) && !Array.isArray(v) && Object.values(v).includes(this)) return '[cycle]';
      seen.add(v);
    }
    return v;
  });
}

export const counts = { steps: 0 };

// Runs `fn` and prints what it gives or throws. A step never ends the program.
export async function step(name, fn) {
  counts.steps++;
  let line;
  try {
    line = text(await fn());
  } catch (e) {
    line = `throws ${text(e instanceof Error ? e : { thrown: e })}`;
  }
  console.log(`${name} => ${line}`);
}

// The `this` of a hook, as Rolldown makes it, with the parts that the official plugins use.
export function context(more = {}) {
  const logs = [];
  return {
    logs,
    meta: { rollupVersion: '4.23.0', rolldownVersion: '1.6.0', watchMode: false },
    parse: parseAst,
    error(e) {
      const error = e instanceof Error ? e : Object.assign(new Error(typeof e === 'string' ? e : e.message), typeof e === 'string' ? {} : e);
      throw error;
    },
    warn(e) { logs.push(['warn', typeof e === 'string' ? e : e.message]); },
    info(e) { logs.push(['info', typeof e === 'string' ? e : e.message]); },
    debug(e) { logs.push(['debug', typeof e === 'string' ? e : e.message]); },
    addWatchFile(f) { logs.push(['watch', f]); },
    emitFile(f) { logs.push(['emit', f.fileName ?? f.name]); return 'ref'; },
    async resolve(id) { return { id }; },
    ...more,
  };
}

// Calls a hook (a function, or an object with a handler), whatever its filter says: the filters are part
// of the plugin objects, which the programs print.
export async function hook(plugin, name, ctx, ...args) {
  const h = plugin[name];
  if (h === undefined) return '[no hook]';
  const result = await (typeof h === 'function' ? h : h.handler).apply(ctx, args);
  return result;
}

// The result of a transform in full: the code and the map (a map can be a getter that makes it).
export function output(result) {
  if (result === undefined || result === null || typeof result !== 'object') return result;
  const code = result.code;
  const native = code !== null && typeof code === 'object';
  return {
    code: native ? code.toString() : code,
    map: native ? JSON.parse(code.generateMap({ hires: true, source: 'x', includeContent: true }).toString()) : result.map,
    ...(result.meta ? { meta: result.meta } : {}),
  };
}

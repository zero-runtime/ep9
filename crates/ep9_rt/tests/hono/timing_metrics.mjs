// HONO-SET 61: hono/timing: setMetric in each form, startTime and endTime, wrapTime, the total,
// autoEnd, enabled, crossOrigin; a call with no timing() on the route warns. The durations of
// real timers are masked as N (one N for each digit after the point).
import { Hono } from 'hono';
import { endTime, setMetric, startTime, timing, wrapTime } from 'hono/timing';

const app = new Hono();
app.use('/a', timing({ total: false, crossOrigin: 'https://x.example' }));
app.use('/total', timing({ totalDescription: 'All "x"', crossOrigin: true }));
app.use('/enabled', timing({ enabled: (c) => c.req.query('t') === '1', total: false, crossOrigin: () => false }));
app.use('/open', timing({ autoEnd: false, total: false }));
app.use('/twice', timing({ total: false }), timing());
const handler = async (c) => {
  setMetric(c, 'region', 'eu "w\\1"');
  setMetric(c, 'db', 12.345, 'Database', 2);
  setMetric(c, 'n', 5);
  setMetric(c, 'bare');
  startTime(c, 'span', 'Span');
  endTime(c, 'span', 3);
  startTime(c, 'left');
  endTime(c, 'unknown');
  const value = await wrapTime(c, 'wrap', Promise.resolve(7), 'W');
  const error = await wrapTime(c, 'fail', Promise.reject(new RangeError('r'))).catch((e) => e.name);
  return c.text(`${value} ${error}`);
};
for (const path of ['/a', '/total', '/enabled', '/open', '/twice', '/none']) app.get(path, handler);

const warnings = [];
const { warn } = console;
console.warn = (text) => warnings.push(text);
const TIMERS = /(^|,)(span|left|wrap|fail|total);dur=\d+(?:\.(\d+))?/g;
const mask = (text) => text && text.replace(TIMERS, (_, start, name, digits) => `${start}${name};dur=${'N'.repeat((digits ?? '').length)}`);
for (const path of ['/a', '/total', '/enabled', '/enabled?t=1', '/open', '/twice', '/none']) {
  const res = await app.request(path);
  print(path, res.status, mask(res.headers.get('server-timing')), res.headers.get('timing-allow-origin'), await res.text());
  print('warnings', warnings.length, warnings[0]);
  warnings.length = 0;
}
console.warn = warn;

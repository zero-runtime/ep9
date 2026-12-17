// HONO-SET 58: the options of secureHeaders: own values and switches, overwrite, a content
// security policy with a nonce that the app sets, the report-only policy, permissionsPolicy,
// the reporting headers.
import { Hono } from 'hono';
import { NONCE, secureHeaders } from 'hono/secure-headers';
import { show } from './lib/show.mjs';

const app = new Hono();
app.use(
  '/values/*',
  secureHeaders({
    removePoweredBy: false,
    xFrameOptions: false,
    xXssProtection: '1; mode=block',
    strictTransportSecurity: 'max-age=1',
    crossOriginEmbedderPolicy: true,
    overwrite: false,
  }),
);
const all = [
  'crossOriginResourcePolicy',
  'crossOriginOpenerPolicy',
  'originAgentCluster',
  'referrerPolicy',
  'strictTransportSecurity',
  'xContentTypeOptions',
  'xDnsPrefetchControl',
  'xDownloadOptions',
  'xFrameOptions',
  'xPermittedCrossDomainPolicies',
  'xXssProtection',
];
const off = Object.fromEntries(all.map((name) => [name, false]));
app.use('/off/*', secureHeaders(off));
app.use(
  '/csp/*',
  async (c, next) => {
    c.set('secureHeadersNonce', `bm9uY2U${c.req.query('n') ?? ''}=`);
    await next();
  },
  secureHeaders({
    ...off,
    contentSecurityPolicy: {
      defaultSrc: ["'self'"],
      scriptSrc: [NONCE, 'https://x.example'],
      styleSrcElem: NONCE,
      upgradeInsecureRequests: [],
    },
    contentSecurityPolicyReportOnly: { imgSrc: ["'none'"], fontSrc: (c, directive) => `${directive}-${c.req.path}` },
  }),
);
app.use(
  '/policy/*',
  secureHeaders({
    ...off,
    permissionsPolicy: {
      camera: false,
      fullscreen: ['self', 'https://f.example'],
      geolocation: true,
      usb: ['none'],
      displayCapture: [],
      midi: ['*'],
    },
    reportingEndpoints: [
      { name: 'one', url: 'https://r.example/1' },
      { name: 'two', url: 'https://r.example/2' },
    ],
    reportTo: [{ group: 'g', max_age: 1, endpoints: [{ url: 'https://r.example' }] }],
  }),
);
app.get('*', (c) => c.text('x', 200, { 'X-Download-Options': 'mine', 'X-Powered-By': 'handler' }));

for (const path of ['/values/x', '/off/x', '/csp/x', '/csp/x?n=2', '/policy/x', '/open']) await show(app, path);

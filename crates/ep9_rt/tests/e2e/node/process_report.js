// stress-every: 23
// process.report: the form of the report, and its settings.
const { report } = process;
report.excludeNetwork = true;
const r = report.getReport();
const os = require('os');
console.log(Object.keys(r).filter((k) => k !== 'userLimits').join());
const h = r.header;
console.log(h.reportVersion, h.event, h.trigger, h.filename, h.processId === process.pid, h.threadId, h.wordSize);
console.log(h.cwd === process.cwd(), h.nodejsVersion === process.version, h.arch === process.arch, h.platform === process.platform);
console.log(h.osName === os.type(), h.osRelease === os.release(), h.osMachine === os.machine(), h.host === os.hostname(), 'networkInterfaces' in h);
console.log(process.platform !== 'linux' || /^2\.\d+$/.test(h.glibcVersionRuntime));
console.log(Array.isArray(r.sharedObjects), r.sharedObjects.every((s) => typeof s === 'string'), r.environmentVariables.PATH === process.env.PATH);
console.log(r.javascriptStack.message, JSON.stringify(r.javascriptStack.errorProperties));
const e = new RangeError('mine');
e.extra = 5;
const { javascriptStack } = report.getReport(e);
console.log(javascriptStack.message, JSON.stringify(javascriptStack.errorProperties), javascriptStack.stack.length > 0);
report.excludeEnv = true;
console.log('environmentVariables' in report.getReport());
for (const f of [
  () => report.getReport(1),
  () => report.writeReport(1),
  () => (report.directory = 1),
  () => (report.compact = 1),
  () => (report.signal = 'SIGNOTHING'),
  () => (report.signal = 'sigint'),
  () => (report.reportOnSignal = 'yes'),
]) {
  try {
    f();
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
}
console.log(JSON.stringify({ ...report, writeReport: 0, getReport: 0 }));

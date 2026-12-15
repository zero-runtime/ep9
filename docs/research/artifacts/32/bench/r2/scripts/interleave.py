# Interleaved timing: every round runs each (variant, mode) once, so load swings hit all modes alike.
# Usage: python3 -I interleave.py <rounds> <out.json> <variant...>
import subprocess, sys, time, json, os, statistics
V = os.environ['V']  # the r2/v project folder
rounds, out, variants = int(sys.argv[1]), sys.argv[2], sys.argv[3:]
VT, JE = './node_modules/.bin/vitest', './node_modules/.bin/jest'
modes = [
  ('bun default', lambda v: ['bun', 'test', f'./{v}']),
  ('bun --isolate', lambda v: ['bun', 'test', '--isolate', f'./{v}']),
  ('bun --parallel=4', lambda v: ['bun', 'test', '--parallel=4', f'./{v}']),
  ('bun --parallel=4 --no-isolate', lambda v: ['bun', 'test', '--parallel=4', '--no-isolate', f'./{v}']),
  ('vitest forks 4w', lambda v: [VT, 'run', '--maxWorkers=4', f'{v}/']),
  ('vitest forks 4w --no-isolate', lambda v: [VT, 'run', '--maxWorkers=4', '--no-isolate', f'{v}/']),
  ('vitest vmThreads 4w', lambda v: [VT, 'run', '--maxWorkers=4', '--pool=vmThreads', f'{v}/']),
  ('vitest 1w', lambda v: [VT, 'run', '--no-file-parallelism', f'{v}/']),
  ('vitest 1w --no-isolate', lambda v: [VT, 'run', '--no-file-parallelism', '--no-isolate', f'{v}/']),
  ('jest -w 4', lambda v: [JE, '-w', '4', v]),
  ('jest --runInBand', lambda v: [JE, '--runInBand', v]),
]
env = dict(os.environ, PHASE_OUT='/dev/null')
res = {}
loads = []
def run(cmd):
    t0 = time.perf_counter()
    r = subprocess.run(cmd, cwd=V, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return time.perf_counter() - t0, r.returncode
for v in variants:          # warmup once per variant and mode
    for name, f in modes:
        run(f(v))
for i in range(rounds):
    loads.append(os.getloadavg()[0])
    for v in variants:
        for name, f in modes:
            dt, rc = run(f(v))
            res.setdefault(v, {}).setdefault(name, []).append(round(dt * 1000, 1) if rc == 0 else None)
    print(f'round {i+1} done, load1 {loads[-1]:.1f}', flush=True)
json.dump({'loads_at_round_start': loads, 'ms': res}, open(out, 'w'), indent=1)
for v in variants:
    print(f'== {v} (ms, median (min-max) of {rounds})')
    for name, xs in res[v].items():
        ok = [x for x in xs if x is not None]
        print(f'{name:32s} {statistics.median(ok):8.0f} ({min(ok):.0f}-{max(ok):.0f}) fails={xs.count(None)}')

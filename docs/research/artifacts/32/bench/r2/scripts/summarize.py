# Usage: python3 -I summarize.py <results dir> <metric: wall|cpu|rss> <variant...>
import json, sys, os
d, metric, vs = sys.argv[1], sys.argv[2], sys.argv[3:]
key = {'wall': 'time_wall_clock', 'cpu': 'time_cpu', 'rss': 'memory_peak_resident'}[metric]
rows = {}
for v in vs:
    p = os.path.join(d, v + '.json')
    if not os.path.exists(p):
        continue
    for r in json.load(open(p))['results']:
        s = r['summary'][key]
        rows.setdefault(r['name'], {})[v] = (s['median'], s['min'], s['max'], s['count'])
unit = 'MB' if metric == 'rss' else 'ms'
print(f'{metric} median (min-max), {unit}, n per cell shown once:')
print('| mode | ' + ' | '.join(vs) + ' |')
print('|' + '---|' * (len(vs) + 1))
for name, per in rows.items():
    cells = []
    for v in vs:
        if v in per:
            med, lo, hi, n = per[v]
            f = (1 / 1048576) if metric == 'rss' else 1000
            cells.append(f'{med*f:.0f} ({lo*f:.0f}-{hi*f:.0f})' + (f' n={n}' if n != 5 else ''))
        else:
            cells.append('-')
    print(f'| {name} | ' + ' | '.join(cells) + ' |')

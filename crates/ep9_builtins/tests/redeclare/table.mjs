// The results of node for the programs of table.tsv (read its head). Run it with node 24:
//   node --experimental-vm-modules table.mjs > new.tsv && mv new.tsv table.tsv
import { readFileSync } from 'node:fs';
import vm from 'node:vm';

const lines = readFileSync(new URL('./table.tsv', import.meta.url), 'utf8').split('\n');
const kept = lines.filter((l) => l !== '' && !l.startsWith('='));
const list = (kind) => kept.map((l) => l.split('\t')).filter((c) => c[0] === kind).map((c) => c.slice(1));

const [[prelude], [read], [closure]] = ['prelude', 'read', 'closure'].map((name) => list(name)[0]);

/** The text of a program: `redeclare.rs` makes the same one. */
function program(context, outer, inner, name) {
  const body = '# ' + outer.replace('INNER', () => `# ${inner} # %`) + ' # %';
  return context.replace('BODY', () => body).replaceAll('#', read).replaceAll('%', closure).replaceAll('@', name);
}

const results = [];
for (const [outer, outerText] of list('outer')) {
  for (const [inner, innerText] of list('inner')) {
    // Global names stay, so each pair has its own global object.
    const realm = vm.createContext();
    vm.runInContext(prelude, realm);
    const byResult = new Map();
    let letter = 'a'.charCodeAt(0);
    for (const [, kind, context] of list('context')) {
      const text = program(context, outerText, innerText, `f${letter}`);
      let result;
      realm.r.length = 0;
      try {
        if (kind === 'module') {
          const m = new vm.SourceTextModule(text, { context: realm });
          await m.link(() => {});
          await m.evaluate();
        } else {
          vm.runInContext(text, realm);
        }
        result = realm.r.join(' ');
      } catch (e) {
        result = e.name === 'SyntaxError' ? 'SyntaxError' : `${e.name} ${realm.r.join(' ')}`;
      }
      byResult.set(result, (byResult.get(result) ?? '') + String.fromCharCode(letter++));
    }
    for (const [result, contexts] of byResult) results.push(['=', outer, inner, contexts, result].join('\t'));
  }
}
process.stdout.write([...kept, ...results, ''].join('\n'));

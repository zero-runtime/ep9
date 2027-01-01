// The three programs that are real tools. Each function copies its inputs to <work>/src and says how the program
// runs. The pins: third_party/npm-pins.txt and third_party/hint-hono.commit.
//   hono       bash scripts/sync-http-bench.sh npm
//   tsc        bash scripts/sync-npm-pins.sh, bash scripts/sync-rolldown.sh
//   prettier   bash scripts/sync-npm-pins.sh
import { spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { pathToFileURL } from 'node:url';

const need = (path, script, stop) => existsSync(path) || stop(`there is no ${path}: run bash scripts/${script}`);
const npm = (root, name) => join(root, 'third_party', 'npm', name);

export const TOOLS = {
  hono({ root, work, stop }) {
    const from = join(root, 'tools', 'bench', 'http', 'node_modules', 'hono');
    need(from, 'sync-http-bench.sh npm', stop);
    cpSync(from, join(work, 'src', 'programs', 'apps', 'hono', 'node_modules', 'hono'), { recursive: true });
    return {};
  },

  // tsc 6.0.3 compiles the TypeScript programs of the gate, with declarations. npm gives it as CommonJS files, and a
  // CommonJS file has no unit form: so it is one ES module here, made by Rolldown as an app would do it.
  tsc({ root, work, stop }) {
    const lib = join(npm(root, 'typescript-6.0.3'), 'lib');
    const rolldown = join(root, 'third_party', 'rolldown-npm', 'node_modules', 'rolldown', 'dist', 'index.mjs');
    need(lib, 'sync-npm-pins.sh', stop);
    need(rolldown, 'sync-rolldown.sh', stop);
    const dir = join(work, 'src', 'tools', 'tsc');
    cpSync(lib, join(dir, 'lib'), { recursive: true, filter: (f) => !/\.js$|[/\\][a-z]{2}(-[a-z]+)?$/.test(f) });
    writeFileSync(join(dir, 'build.mjs'), `
      const { rolldown } = await import(${JSON.stringify(pathToFileURL(rolldown).href)});
      const define = { __filename: 'import.meta.filename', __dirname: 'import.meta.dirname' };
      const bundle = await rolldown({ input: ${JSON.stringify(join(lib, '_tsc.js'))}, platform: 'node', transform: { define } });
      await bundle.write({ dir: ${JSON.stringify(join(dir, 'lib'))}, format: 'es', entryFileNames: 'tsc.mjs' });`);
    const built = spawnSync(process.execPath, [join(dir, 'build.mjs')], { encoding: 'utf8' });
    if (built.status !== 0) stop(`Rolldown does not build tsc: ${built.stderr}`);
    const project = join(work, 'src', 'tools', 'tsc-project');
    cpSync(join(root, 'tools', 'aot-gate', 'programs'), project, { recursive: true, filter: (f) => !/\.mjs$/.test(f) });
    writeFileSync(join(project, 'tsconfig.json'), JSON.stringify({
      compilerOptions: {
        target: 'esnext', module: 'nodenext', lib: ['esnext', 'dom'], types: [], strict: true, declaration: true, sourceMap: true,
        allowImportingTsExtensions: true, rewriteRelativeImportExtensions: true, noUncheckedIndexedAccess: false,
      },
      include: ['typed', 'apps'],
    }));
    return {
      file: relative(join(work, 'src'), join(dir, 'lib', 'tsc.mjs')),
      files: true, cwd: () => project,
      commandLine: (out) => ['-p', 'tsconfig.json', '--outDir', out],
    };
  },

  // prettier 3.10.2 formats 20 files of hono in place. Its command is a CommonJS file that imports this ES module.
  prettier({ root, work, stop }) {
    const from = npm(root, 'prettier-3.10.2');
    const hono = join(root, 'third_party', 'hint-hono');
    need(from, 'sync-npm-pins.sh', stop);
    need(hono, 'sync-npm-pins.sh', stop);
    const dir = join(work, 'src', 'tools', 'prettier');
    cpSync(from, join(dir, 'node_modules', 'prettier'), { recursive: true });
    writeFileSync(join(dir, 'main.mjs'), "import { run } from './node_modules/prettier/internal/legacy-cli.mjs';\nawait run(process.argv.slice(2));\n");
    // The longest files of the first ones of each folder say more than 20 small ones: every fifth of the list.
    const list = readFileSync(join(root, 'tools', 'm4-tools', 'prettier-100.txt'), 'utf8').trim().split(/\r?\n/).filter((_, i) => i % 5 === 0);
    return {
      file: relative(join(work, 'src'), join(dir, 'main.mjs')),
      files: true, cwd: (out) => out,
      before(out) {
        for (const f of list) {
          mkdirSync(dirname(join(out, f)), { recursive: true });
          cpSync(join(hono, f), join(out, f));
        }
      },
      commandLine: () => ['--no-config', '--no-editorconfig', '--write', ...list],
      // `README.md 40ms (unchanged)`: the time is no part of the output.
      stdout: (text) => text.replace(/ \d+ms/g, ''),
    };
  },
};

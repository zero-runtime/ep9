// The root files of each HINT-SET group (H37 A1h items 4 and 5; expectations/hint-set.txt).
//
// usage: git -C third_party/<pin> ls-files | node tools/hint-set/roots.mjs roots <group>
//        git -C third_party/<pin> ls-files | node tools/hint-set/roots.mjs tsconfig <group>
//
// stdin: the paths of the pinned checkout, relative to its root, one per line ('/' separators).
// `roots` prints the sorted roots of the group: the files that the join gate and the
// SP-HintPrecision tables count. `tsconfig` prints the group config, for a group whose config
// lists its files (vscode-base-editor); the other groups extend the config of the checkout.
//
// The rules are the R12/R18 rules of docs/research/artifacts/sound-regions/finder/gen_tsconfigs.js
// (isSrcTs, walkFiles, the per-group filters), so the group is the corpus that R12, R13 and R18
// measured:
//   ts-compiler         src/compiler/tsconfig.json includes "**/*" of src/compiler; roots are the
//                       isSrcTs files under src/compiler/ that do not end in .generated.ts
//   vscode-base-editor  walkFiles of src/vs/base/common and src/vs/editor/common with isSrcTs;
//                       program inputs (not roots): the .d.ts files of src/typings and of
//                       src/vs/base/common
//   hono                tsconfig.build.json includes src/**/*.ts and src/**/*.mts and excludes
//                       src/**/*.test.ts; roots are the isSrcTs files of that set, no .tsx
// The output is sorted by byte order and ends with a line end. The same input gives the same
// bytes, so scripts/hint-set-run.sh can check the committed files against the checkout.
import { readFileSync } from "node:fs";

// isSrcTs of gen_tsconfigs.js, on "/" + the relative path.
const isSrcTs = (p) => {
  const a = "/" + p;
  return /\.m?ts$/.test(a) && !/\.d\.m?ts$/.test(a) && !/\.(test|spec|bench|tp)\.m?ts$/.test(a) && !/\/(test|tests|benchmark)\.ts$/.test(a);
};

// walkFiles of gen_tsconfigs.js: the files below `dir` whose directories (below `dir`) are not
// skipped, and that pass `pred`.
const SKIP_DIR = /node_modules|__tests__|^tests?$|^dist$|^test-utils$/;
const walk = (paths, dir, pred) =>
  paths.filter((p) => {
    if (!p.startsWith(dir + "/")) return false;
    const parts = p.slice(dir.length + 1).split("/");
    parts.pop();
    return parts.every((d) => !SKIP_DIR.test(d)) && pred(p);
  });

// The extensions that a tsc "**/*" or "*.ts" include pattern takes (no allowJs), and the
// directories that a tsc wildcard never enters.
const TS_EXT = /\.(d\.ts|d\.mts|d\.cts|ts|tsx|mts|cts)$/;
const wildcardOk = (p) => p.split("/").every((d) => !/^(node_modules|bower_components|jspm_packages)$/.test(d) && !d.startsWith("."));

const GROUPS = {
  "ts-compiler": {
    roots: (paths) =>
      paths.filter((p) => p.startsWith("src/compiler/") && TS_EXT.test(p) && wildcardOk(p) && isSrcTs(p) && !p.endsWith(".generated.ts")),
  },
  "vscode-base-editor": {
    roots: (paths) => [...walk(paths, "src/vs/base/common", isSrcTs), ...walk(paths, "src/vs/editor/common", isSrcTs)],
    decls: (paths) => [...walk(paths, "src/typings", (p) => p.endsWith(".d.ts")), ...walk(paths, "src/vs/base/common", (p) => p.endsWith(".d.ts"))],
    // The options of gen_tsconfigs.js `vscode` (R12/R18), as tsconfig.json names them.
    options: {
      target: "ES2022",
      lib: ["es2024", "esnext.disposable", "dom", "dom.iterable"],
      module: "NodeNext",
      moduleResolution: "NodeNext",
      moduleDetection: "legacy",
      experimentalDecorators: true,
      strict: true,
      useUnknownInCatchVariables: false,
      useDefineForClassFields: false,
      types: [],
      skipLibCheck: true,
      noEmit: true,
    },
    checkout: "../../../../third_party/hint-vscode/",
  },
  hono: {
    roots: (paths) =>
      paths.filter(
        (p) => p.startsWith("src/") && /\.(ts|mts)$/.test(p) && wildcardOk(p) && !/\.test\.tsx?$/.test(p) && isSrcTs(p) && !p.endsWith(".tsx"),
      ),
  },
};

const sorted = (list) => [...new Set(list)].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));

const [mode, id] = process.argv.slice(2);
const group = GROUPS[id];
if (!group || !["roots", "tsconfig"].includes(mode) || (mode === "tsconfig" && !group.options)) {
  console.error("usage: node tools/hint-set/roots.mjs roots <group> | tsconfig vscode-base-editor  (groups: " + Object.keys(GROUPS).join(" ") + ")");
  process.exit(2);
}
const paths = readFileSync(0, "utf8").split("\n").map((l) => l.replace(/\r$/, "")).filter(Boolean);
const roots = sorted(group.roots(paths));
if (roots.length === 0) {
  console.error(`roots.mjs: group ${id} has no roots in the input`);
  process.exit(1);
}
if (mode === "roots") {
  process.stdout.write(roots.join("\n") + "\n");
} else {
  const files = [...roots, ...sorted(group.decls(paths))].map((p) => group.checkout + p);
  process.stdout.write(JSON.stringify({ compilerOptions: group.options, files }, null, 1) + "\n");
}

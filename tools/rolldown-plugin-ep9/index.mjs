// rolldown-plugin-ep9: one ep9 bytecode unit (.ep9u) for each chunk of a Rolldown es build, made
// by `ep9c build --bytecode` at the writeBundle hook, and units.json beside the units
// (README.md; R39 ticket A-4, TC-5, the build half).
//
//   import ep9Units from "rolldown-plugin-ep9";
//   export default { input: "src/main.js", output: { dir: "dist" }, plugins: [ep9Units()] };
//   -> dist/.ep9u/<chunk file name>.ep9u for each chunk, and dist/.ep9u/units.json
import path from "node:path";

import { runProcess } from "./lib/run.mjs";
import { checkOptions, makeUnits, PLUGIN_NAME } from "./lib/units.mjs";

/**
 * The plugin. `options` (all optional; README "Options"): ep9c, unitDir, jobs, strict, timeoutMs.
 * A bad option throws here, so the plugin is not made.
 */
export default function ep9Units(options) {
  const opts = checkOptions(options);
  // The build's cwd: Rolldown resolves a relative output dir or file from it.
  let cwd = process.cwd();
  return {
    name: PLUGIN_NAME,
    buildStart(inputOptions) {
      const given = inputOptions?.cwd;
      cwd = path.resolve(typeof given === "string" && given !== "" ? given : ".");
    },
    writeBundle: {
      order: "post",
      sequential: true,
      async handler(outputOptions, bundle) {
        await makeUnits(this, outputOptions, bundle, opts, runProcess, cwd);
      },
    },
  };
}

export { ep9Units };
